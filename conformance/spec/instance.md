# The instance

What one deployment says about itself, and what happens to it as an owner runs it: the identity it answers to, the features and contract version it advertises, how it compresses its answers, backing up, health, a database the build did not write, stopping, the pages it renders, the configuration operations and the settings that stop it from starting. The credential chapters state what a key may reach and the registry chapters state what the data plane holds.

`GET /` answers one of two things. The description is the JSON object with `name`, `version`, `instance_id`, `contract`, `features`, `max_request_bytes` and `unread_types`. A page is the HTML a browser is given instead.

## Needs attention

### `instance/attention-authority`

When a caller holding `instance.read` sends `GET /attention`, the server MUST return an unpaginated `data` array of concerns, each with `kind`, `reference`, `title` and `description`.

**Tests:** `cli/attention.test.ts › shares attention with the private socket and a key holding instance.read, keeps known concerns, and refuses every other credential`, `compliance/owner-tasks.test.ts › lets a key holding each permission do each owner task`.

### `instance/attention-permission`

If a credential without `instance.read` sends `GET /attention`, then the server MUST answer `403 forbidden` with `details.required_scope` `instance.read`.

**Tests:** `cli/attention.test.ts › shares attention with the private socket and a key holding instance.read, keeps known concerns, and refuses every other credential`, `compliance/owner-tasks.test.ts › refuses each owner task to a key that lacks its permission, naming the permission`.

### `instance/attention-session`

When a request that carries no bearer token and arrives by the public listener sends `GET /attention`, the server MUST answer `401 unauthorized`.

**Tests:** `cli/attention.test.ts › shares attention with the private socket and a key holding instance.read, keeps known concerns, and refuses every other credential`.

### `instance/attention-query`

If `GET /attention` carries a query field, then the server MUST answer `400 validation_error`.

**Tests:** `cli/attention.test.ts › shares attention with the private socket and a key holding instance.read, keeps known concerns, and refuses every other credential`.

### `instance/attention-concerns`

When `GET /attention` completes its checks, the server MUST include degraded or down health components, housekeeping jobs whose last run failed, connectors whose last run failed or that report problems or have said nothing for more than 24 hours, as `instance/attention-connector-silence` counts them and except as `instance/attention-connector-unassigned` and `instance/attention-connector-paused` say, connectors that have not started (`instance/attention-connector-not-started`), unhandled faults (`instance/attention-fault`), active folders whose current sign-ins report problems, paused removals or a first sync waiting, live keys expiring within the next seven days inclusive, active webhooks whose every recorded attempt has failed for 24 hours (`instance/attention-webhook-failing`), files whose altered bytes the server keeps while the copy record holds no copy it wrote of them (`instance/attention-file-damaged`), files a check could not read (`instance/attention-file-unreadable`), and a clock more than 7 days later or more than an hour earlier than the trusted time (`housekeeping/clock-ahead-held`, `housekeeping/clock-followed`).

**Reason:** folder totals exclude historical sign-ins and do not claim that a copy is online.

**Tests:** `cli/attention.test.ts › shares attention with the private socket and a key holding instance.read, keeps known concerns, and refuses every other credential`.

### `instance/attention-plain-words`

The server MUST NOT name an operation of its API, a `marfa` command or the key of a stored setting in the `description` of an entry it answers `GET /attention` with, outside the words of a connector's own error or problem.

**Reason:** an app shows the description to the owner as written, and the owner reads what is wrong and what to do, not how a program does it. A path of a file or a folder on the server's machine is not an operation, and the description can name one. Each client says how to act in its own words, from `settings` and `reference`.

**Tests:** `compliance/backups.test.ts › says in attention that no backups are kept and how to set one, and says an interval of 0 differently`, `compliance/secret-settings.test.ts › is reported on a restore, and on the attention list, when the archive's instance had it set and this one holds no value it can read`, `compliance/clock-hold.test.ts › deletes nothing at 2, 31, 61, 91 and 400 days ahead, and cleans up by its rules once the owner confirms the clock`, `compliance/connector-attention.test.ts › lists a connector with no registration by its plugin, once a day has passed since it was last expected to start`, `compliance/destination-settings.test.ts › starts over an emptied blob folder while the stored object store settings cannot make the store's host, names them on the attention list, and takes the store once path style is set again`.

### `instance/attention-settings`

Where an entry's description tells the owner to change a stored setting, when the server answers `GET /attention`, the server MUST list in the entry's `settings` the key of each setting to change, in the order to set them.

**Reason:** a client offers the fix from the keys, without reading the description. The order matters where changing one setting removes another, as an object store's bucket removes its stored secret (`instance/store-secret-removed`).

**Tests:** `compliance/backups.test.ts › says in attention that no backups are kept and how to set one, and says an interval of 0 differently`, `compliance/secret-settings.test.ts › is reported on a restore, and on the attention list, when the archive's instance had it set and this one holds no value it can read`.

### `instance/attention-settings-every-reader`

When a caller that holds `instance.read` and not `config.manage` sends `GET /attention`, the server MUST answer the same `settings` as it answers a caller that holds both.

**Reason:** the keys are no secret, and a person who cannot change a setting can tell the one who can.

**Tests:** `compliance/backups.test.ts › says in attention that no backups are kept and how to set one, and says an interval of 0 differently`.

### `instance/attention-settings-absent`

Where an entry's description tells the owner to change no stored setting, when the server answers `GET /attention`, the server MUST leave `settings` out of the entry.

**Tests:** `compliance/connector-attention.test.ts › lists a connector with no registration by its plugin, once a day has passed since it was last expected to start`.

### `instance/attention-connector-silence`

When `GET /attention` judges how long a connector has said nothing, the server MUST count from the latest of the times its registration was made, a later key last took the registration over, its last heartbeat arrived, one of its runs was reported, it was last assigned to a host that did not have it, and it was last resumed from a pause.

**Reason:** a connector that registers each time its host starts it, and stops before its first heartbeat, has said nothing. A key its host minted and never registered with does not hide the silence either.

**Tests:** `compliance/connector-attention.test.ts › lists a source whose key was replaced once, with its problems, and as quiet only a day after its next key was last heard`, `› goes on listing a silent connector as quiet once its host mints a key that never registers`, `› lists nothing of a connector assigned to no host, and counts its silence from its next assignment`, `› never says a paused connector has gone quiet, still tells its failed run and its problems, and counts its silence from when it is resumed`, `› calls a connector quiet a day after its key first registered, however often that key registers again`.

### `instance/attention-connector-ahead`

When `GET /attention` judges how long a connector has said nothing or has not started, the server MUST leave out of the times it counts from each one more than an hour later than its own clock.

**Reason:** a clock that ran ahead for a moment dates what it stamps in the future, which would hide a silence until then. Setting a clock right moves it back by seconds, and what a connector said just before then still counts.

**Tests:** `compliance/connector-attention.test.ts › takes no time far ahead of the clock as word from a connector, and a clock set back by a minute as no silence`.

### `instance/attention-connector-all-ahead`

While every time the server would count from is left out under `instance/attention-connector-ahead`, the server MUST judge in `GET /attention` that the connector has said nothing for more than 24 hours, or has not started.

**Reason:** nothing then shows that the connector works, and its next heartbeat clears the entry.

**Tests:** `compliance/connector-attention.test.ts › takes no time far ahead of the clock as word from a connector, and a clock set back by a minute as no silence`.

### `instance/attention-connector-not-started`

While a plugin's connector is assigned to a host and is not paused, its source has no registration, and more than 24 hours have passed since the latest of the times it was last assigned to a host that did not have it, it was last resumed from a pause, and its source's registration was last deleted with `DELETE /connectors/{id}`, the server MUST include in `GET /attention` an entry of kind `connector` whose `reference` is the plugin's name and whose `description` names the plugin and the host.

**Reason:** the host never started the connector, or deleted its registration and went away, and there is no registration to name. A plugin's name is never the ID of a registration.

**Tests:** `compliance/connector-attention.test.ts › lists a connector with no registration by its plugin, once a day has passed since it was last expected to start`.

### `instance/attention-connector-unassigned`

While a plugin's connector is assigned to no host, the server MUST NOT include an entry of kind `connector` for it in `GET /attention`.

**Reason:** the owner expects a connector no host has to do nothing, and no key can report a run that would clear its last failure.

**Tests:** `compliance/connector-attention.test.ts › lists nothing of a connector assigned to no host, and counts its silence from its next assignment`.

### `instance/attention-connector-paused`

While a plugin's connector is paused, the server MUST NOT say in `GET /attention` that it has gone quiet.

**Tests:** `compliance/connector-attention.test.ts › never says a paused connector has gone quiet, still tells its failed run and its problems, and counts its silence from when it is resumed`.

### `instance/attention-connector-sentence`

Where the last run of a connector failed with an `error`, when `GET /attention` completes its checks, the server MUST follow the error in the description of that connector's entry, less the white space it ends with, by a full stop, unless it ends with a full stop, a question mark, an exclamation mark or an ellipsis, with or without closing quotation marks and brackets after it.

**Reason:** the connector words its error, and the entry's next sentence follows it.

**Tests:** `compliance/connector-attention.test.ts › ends the error of a connector's last run as a sentence, whatever it ends with`.

### `instance/attention-connector-problems`

Where a connector has problems, when `GET /attention` completes its checks, the server MUST give in the description of that connector's entry the words of each of its first three problems, those of `connectors/problems-type-not-written` first and then its own in the order it stored them, except as `instance/attention-problem-cut` and `instance/attention-problem-no-text` say, and the number of problems past those three.

**Reason:** the owner reads what is wrong from the entry itself, without asking the connector, and three problems keep the entry short enough to read at a glance. The description is a sentence for a person, so the server lays out a problem's white space and final full stop to fit it, and the words are what the entry keeps.

**Tests:** `cli/attention.test.ts › names a connector's problems in its attention entry, up to three, and says how many more`, `compliance/connector-hosts.test.ts › takes a type its plugin brought out of a connector's key when the type is deleted, so neither that key nor the next reaches the owner's type of the same ID`, `› lists a type its plugin brought that a connector's key does not hold, until the owner revokes the key and the host mints another`.

### `instance/attention-problem-no-text`

Where a connector reports a problem whose text holds no letter or digit, that is no character with the Unicode property `Alphabetic` or in a Unicode number category (`Nd`, `Nl` or `No`), when `GET /attention` completes its checks, the server MUST name that problem by its key in the description of that connector's entry.

**Tests:** `cli/attention.test.ts › names a connector's problems in its attention entry, up to three, and says how many more`.

### `instance/attention-problem-cut`

When `GET /attention` completes its checks, if the text of one of a connector's first three problems, with white space trimmed from its ends, each run of white space inside it made one space, and a final full stop that does not follow another dropped, is longer than 200 characters, then, except as `instance/attention-problem-no-text` says, the server MUST give in the description of that connector's entry the first 200 characters of that text, less a space they end with, followed by `…`.

**Reason:** a connector may store up to 500 characters in one problem (`connectors/problems-bounds`), and three of those would make one entry too long to read at a glance.

**Tests:** `cli/attention.test.ts › cuts a connector's problem longer than 200 characters to its first 200 in its attention entry`.

### `instance/attention-no-backup`

Where neither `object_store_bucket` nor `backup_path` is set, when `GET /attention` completes its checks, the server MUST include one entry of kind `backup` with the reference `no_backup_destination`, the title `No backups are kept`, and `settings` that lists `backup_path`, `object_store_bucket`, `object_store_endpoint`, `object_store_access_key_id` and `object_store_secret_access_key`.

**Reason:** an instance with no destination keeps no backup, and an owner who never reads the install output can run for months without knowing it.

**Tests:** `compliance/backups.test.ts › says in attention that no backups are kept and how to set one, and says an interval of 0 differently`, `cli/attention.test.ts › tells the owner in plain words that no backups are kept, and how to set one`.

### `instance/attention-backup-off`

Where a destination is set and `backup_interval_seconds` is 0, when `GET /attention` completes its checks, the server MUST include one entry of kind `backup` with the reference `turned_off`.

**Reason:** an interval of 0 is a choice, and it is told differently from having nowhere to put a backup.

**Tests:** `compliance/backups.test.ts › says in attention that no backups are kept and how to set one, and says an interval of 0 differently`, `compliance/store-address-refused.test.ts › keeps an object store it attached before attached while the address rules refuse it, says why in health, attention and the store list, purges nothing, and uses the store again once its host is public`.

### `instance/attention-backup-destination-set`

Where `object_store_bucket` or `backup_path` is set, the server MUST NOT include an entry with the reference `no_backup_destination` in `GET /attention`.

**Tests:** `compliance/backups.test.ts › says in attention that no backups are kept and how to set one, and says an interval of 0 differently`.

### `instance/attention-backup-store`

While the object store or the backup folder does not take the copies that wait for it, when `GET /attention` completes its checks, the server MUST include one entry of kind `backup` with the reference `store`, whose description gives the reason, worded as `instance/attention-plain-words` says, and, when files wait, how many wait for their second copy.

**Tests:** `compliance/blob-store-silent.test.ts › answers health within its deadline, names the store and the files that wait, and clears once the store answers and replication has caught up`, `compliance/backup-folder.test.ts › says at once in health and attention that the folder's disk is not there, with the files that wait, and clears once it is back and replication has caught up`.

### `instance/attention-backup-store-title`

While the object store or the backup folder does not take the copies that wait for it, when `GET /attention` completes its checks, the server MUST title the entry with the reference `store` `The backup folder is not there` while the disk of the backup folder is not there, `The backup folder is not answering` while a look at it does not answer, and, except where `instance/attention-backup-folder-held`, `instance/attention-backup-folder-access` or `instance/object-store-unmarked-title` names the title, otherwise `Files are waiting for their copy in the object store` or `Files are waiting for their copy in the backup folder`.

**Reason:** a run that copied nothing because one file was refused is not a store that is gone, and the title says what is known.

**Tests:** `compliance/backup-folder.test.ts › says at once in health and attention that the folder's disk is not there, with the files that wait, and clears once it is back and replication has caught up`, `compliance/blob-store-silent.test.ts › answers health within its deadline, names the store and the files that wait, and clears once the store answers and replication has caught up`, `› tells one file the object store refused as files waiting for their copy, not as a store that is gone`.

### `instance/attention-backup-folder-access`

While `backups.folder_access` of `GET /health` is `asking` or `refused`, when `GET /attention` completes its checks, the server MUST title the entry with the reference `store` `macOS may be asking about access to the backup folder` for `asking` and `macOS does not let Marfa use the backup folder` for `refused`.

**Tests:** `compliance/backup-folder.test.ts › says that macOS may be asking about the backup folder, then that it refused it, and takes the folder by itself once it is allowed`.

### `instance/attention-backup-folder-held`

While another Marfa server holds the lock of the backup folder's files area and this server's adopt claim waits there to become the area's marker, when `GET /attention` completes its checks, the server MUST title the entry with the reference `store` `The backup folder is open in another Marfa server`.

**Reason:** the folder is there, so an owner told it is not there goes looking for a missing disk, when the fault is a second server on the same folder. `POST /backups` names the same cause.

**Tests:** `compliance/backup-folder.test.ts › says in health and attention that another server holds the folder, not that it is not there, while an adopt's claim waits on its lock, and clears once that server lets go`.

### `instance/attention-backup-run`

While the last backup run, taken on the schedule or by hand, failed or put a backup that lacks files, and no entry with the reference `store` is listed for a destination that did not answer it, when `GET /attention` completes its checks, the server MUST include one entry of kind `backup` with the reference `run`, whose description gives the reason in `backups.last_error`, worded as `instance/attention-plain-words` says.

**Reason:** a backup taken by hand with `POST /backups` is not a run of the `backup` job, so the housekeeping check does not see it.

**Tests:** `compliance/backup-folder.test.ts › lists in attention a backup run by hand that failed, until a later one is put`, `› puts a backup past a file no store can give, names it lost and in health, and a restore goes ahead without it`.

### `instance/attention-backup-incomplete`

While the copy record holds no copy in the destination of a file the last backup put names, the last backup run did not fail, the destination takes the copies that wait for it and `instance/backup-health-parts-damaged` does not hold, when `GET /attention` completes its checks, the server MUST include one entry of kind `backup` with the reference `incomplete`, whose description says how many of those files wait.

**Reason:** a fresh instance cannot restore the files until replication copies them, and the owner learns it before they need the backup. The server reads the copy record and asks the destination about no file on a backup; `blob-integrity` strikes a copy it finds missing or altered (`stores/integrity-strikes`), and from then the file waits again.

**Tests:** `compliance/backups.test.ts › calls the newest backup incomplete in its answer, health and attention while the object store lacks files it names, refuses a restore from it, and clears once replication copies them`, `› calls the newest backup incomplete again once blob-integrity finds a copy of a file it names gone from the object store, until replication copies the file again`, `› calls the backups failing, not incomplete, in health and attention while files wait for their copy and a part an older backup names is damaged`.

### `instance/attention-backup-told-once`

While an entry of kind `backup` with the reference `store` is listed, the server MUST NOT list an entry with the reference `run` for a last backup run that failed because the destination did not answer.

**Reason:** one fault is one entry. A folder that is gone, or an object store that does not answer, fails the backup run and the copies together, and the owner reads the folder once.

**Tests:** `compliance/backup-folder.test.ts › says at once in health and attention that the folder's disk is not there, with the files that wait, and clears once it is back and replication has caught up`, `› lists in attention a backup run by hand that failed, until a later one is put`.

### `instance/attention-backup-no-job-twice`

While an entry of kind `backup` with the reference `run` or `store` is listed, the server MUST NOT list as a job entry the failed last run of the `backup` job or the `blob-replicate` job that it tells.

**Reason:** one fault is one entry.

**Tests:** `compliance/backup-folder.test.ts › says at once in health and attention that the folder's disk is not there, with the files that wait, and clears once it is back and replication has caught up`, `compliance/blob-store-silent.test.ts › answers health within its deadline, names the store and the files that wait, and clears once the store answers and replication has caught up`.

### `instance/attention-backup-unlocked`

Where `backup_path` is set and the file system that holds `<backup_path>/files/<instance id>/` takes no file locks, when `GET /attention` completes its checks, the server MUST include one entry of kind `backup` with the reference `folder_unlocked`, whose description names that folder.

**Reason:** a copy of this instance started on the same backup folder could remove the files this one is still copying there.

**Tests:** `compliance/backup-folder.test.ts › starts on a backup folder whose file system takes no locks and lists it as unlocked in attention naming its files area, where a server whose folder takes locks lists no such entry`.

### `instance/attention-backup-lock-lost`

Where `backup_path` is set, while the folder at `<backup_path>/files/<instance id>/` holds the marker of the store the server recorded there but is not the folder the server took for that store, or its lease file `.server-lease` holds a token other than the one the server wrote when it took the folder, cannot be read, or is missing in a folder on a network file system, when `GET /attention` completes its checks, the server MUST include one entry of kind `backup` with the reference `folder_lock_lost`.

**Reason:** a folder moved away and another put at its path, a lock file another server holds, or a lease file another server wrote means the folder may be another server's. A network share can drop the server's lock without telling it, and another server that then takes the folder replaces the token (`instance/backup-folder-lease-written`). The server copies nothing into it and writes no backup there (`instance/backup-folder-lock-lost-run`) until it has the folder it took again, and the owner learns why the copies and backups wait. A folder the server found gone, and that is back at its path, stays refused while work that began in it earlier has not ended (`instance/backup-folder-lock-until-end`), and the entry then says that the server waits for that work, not that another server holds the folder.

**Tests:** `compliance/backup-folder.test.ts › lists in attention a files folder put in place of the one the server took, copies no file into it, and copies again once that folder is back`, `› lists in attention a files folder whose lease names another holder, copies no file into it, and copies again once its own token is back`, `› fails a backup and writes no manifest while the lease file cannot be read or is missing on a network share, and puts one once its own token is back`.

### `instance/attention-backup-lock-restored`

Where `backup_path` is set and the folder at `<backup_path>/files/<instance id>/` is on a local file system, if the lock file `.server-lock` was removed or replaced, or the lease file `.server-lease` was removed, while the server held the folder's lock, and the server made it again, then the server MUST include one entry of kind `backup` with the reference `folder_lock_restored` in each later `GET /attention` until it restarts.

**Reason:** the server makes a lock file or a lease file that was removed again under the folder's own lock, so it keeps copying, but something other than the server changed the folder, and the owner should know. A lease replaced by another token (`instance/attention-backup-lock-lost`) and a lock file or lease file removed on a network share are not made again: the folder is then refused as lost, with no such entry.

**Tests:** `compliance/backup-folder.test.ts › makes a removed lock file in the files folder again and says so in attention`, `› makes a removed lease file in the files folder again and says so in attention`.

### `instance/attention-backup-shared`

Where `backup_path` is set and `<backup_path>/files/<instance id>/` is on a network file system, when `GET /attention` completes its checks, the server MUST include one entry of kind `backup` with the reference `folder_shared`, whose description names that folder.

**Reason:** the locks of a network file system may not reach a server on another machine, so a copy of the instance started there could remove the files this one is still copying.

**Tests:** `compliance/backup-folder.test.ts › lists a backup folder on a network file system as shared in attention naming its files area, where a server whose folder is on a local one lists no such entry`.

### `instance/attention-backup-claim-kept`

Where `backup_path` is set, while `<backup_path>/files/<instance id>/` holds a claim the server kept under `instance/backup-folder-unlocked-claim-kept`, when `GET /attention` completes its checks, the server MUST include one entry of kind `backup` with the reference `folder_claim_kept`, whose description names the claim's file.

**Reason:** another server may be using the backup folder. The owner stops it, or removes the claim once no other server uses the folder.

**Tests:** `compliance/backup-folder.test.ts › keeps the claim of an adopt for another store in a files folder that takes no locks and lists it in attention naming the claim's file, where a server whose folder takes locks removes it`.

### `instance/attention-backup-parts-damaged`

While `instance/backup-health-parts-damaged` holds, when `GET /attention` completes its checks, the server MUST include one entry of kind `backup` with the reference `parts_damaged`, whose description says how many parts are damaged.

**Reason:** a restore of a backup that names a damaged part is refused, so the owner learns of it before they need that backup.

**Tests:** `compliance/backup-parts.test.ts › says in health and attention that a part is damaged once a restore of its own backup finds it altered, until a backup stores the part again`.

### `instance/attention-backup-quiet`

Where a destination is set, while it takes copies, no file waits for one, the last backup run was whole, the copy record holds a copy in the destination of each file the last backup put names, `backup_interval_seconds` is above 0, `instance/backup-health-parts-damaged` does not hold and no entry is listed under `instance/attention-backup-unlocked`, `instance/attention-backup-lock-lost`, `instance/attention-backup-lock-restored`, `instance/attention-backup-shared` or `instance/attention-backup-claim-kept`, the server MUST NOT include an entry of kind `backup` in `GET /attention`.

**Tests:** `compliance/backup-folder.test.ts › says nothing in health or attention while the folder answers and no file waits for its copy`, `cli/attention.test.ts › shares attention with the private socket and a key holding instance.read, keeps known concerns, and refuses every other credential`.

### `instance/attention-clock-ahead`

While the server's clock is more than 7 days later than the trusted time (`housekeeping/clock-ahead-held`), the server MUST answer `GET /attention` with a concern of kind `clock` and reference `clock_ahead` whose description says how far ahead the clock is and that the owner can confirm it.

**Reason:** the jobs that delete do nothing while the clock is that far ahead (`housekeeping/clock-ahead-held`), and the owner is the one who can say whether the clock is right.

**Tests:** `compliance/clock-hold.test.ts › deletes nothing at 2, 31, 61, 91 and 400 days ahead, and cleans up by its rules once the owner confirms the clock`.

### `instance/attention-clock-behind`

While the server's clock is more than an hour earlier than the trusted time, the server MUST answer `GET /attention` with a concern of kind `clock` and reference `clock_behind`.

**Reason:** the server stamps writes by its clock (`housekeeping/clock-followed`), so a write can carry an earlier time than writes before it, which an owner should know of.

**Tests:** `compliance/clock-hold.test.ts › stamps by the clock when it is set back, and keeps the trusted time through a crash`.

### `instance/attention-webhook-failing`

While every recorded attempt to deliver to an active webhook subscription since its last success, or since it was created, pointed at another URL or turned on, has failed, and the first of those failures was 24 hours ago or more, the server MUST answer `GET /attention` with a concern of kind `webhook` whose reference is the subscription's `id`.

**Reason:** a day without a success spans several full retry cycles (`events/retry-schedule`). A subscription ID identifies the receiver without exposing a secret in its URL. A delivery sent from memory (`events/attention-memory-unlisted`) is not recorded, so its attempts neither start nor end the failure. A database updated from a release that did not record failures starts each subscription with none, because expired deliveries cannot prove when a failure began.

**Tests:** `compliance/webhook-backlog.test.ts › lists a webhook in attention once every recorded attempt has failed for a day`.

### `instance/attention-webhook-clears`

When a recorded attempt to deliver to a subscription succeeds, or the subscription is pointed at another URL, turned off or deleted, the server MUST NOT include a concern of kind `webhook` for it in `GET /attention`.

**Tests:** `compliance/webhook-backlog.test.ts › clears a listed webhook from attention when it is pointed at another URL, turned off or deleted`, `› drains the backlog once the receiver answers, clears the webhook from attention and queues the next delivery`.

### `instance/attention-file-damaged`

While the server keeps altered bytes under `stores/struck-altered-kept` of a blob of which the copy record holds no copy the server wrote, when `GET /attention` completes its checks, the server MUST include one entry of kind `file` with the reference `damaged`, whose description says how many such blobs there are and names up to three of them, each by its hash and, for each place that keeps its bytes, the store's id, the file or the object's key, and how many bytes it holds.

**Reason:** the server has no copy of its own to serve such a blob from, so only this entry tells the owner its bytes are still there to look at. One entry for every such blob keeps a failing disk from raising thousands. A blob that has a copy the server wrote is not counted: its kept bytes wait for `stores/kept-bytes-replaced`. A store named in the entry can since have been detached or stopped answering.

**Tests:** `compliance/blob-store-folders.test.ts › strikes a copy found altered or missing, counts it, keeps the bytes of the altered one and names them in attention, and removes the file of the missing one`, `compliance/blob-store-bounds.test.ts › keeps the object of an altered copy and names it in attention, and deletes it once an upload records the blob again`.

### `instance/attention-file-unreadable`

While the last try of `blob-integrity` to read a copy in an attached store counted it as `unreadable` (`stores/integrity-unreadable-counted`), when `GET /attention` completes its checks, the server MUST include one entry of kind `file` with the reference `unreadable`, whose description says how many blobs have such a copy and names up to three of them, each by its hash and the id of each store that holds such a copy.

**Reason:** the file can be the only copy, and the owner can act while a disk still answers for the others. A blob that another store still serves is counted too, since the disk under this copy can be failing. The entry is apart from the one of `instance/attention-file-damaged`, so that a damaged file that stays listed does not silence the news of an unreadable one.

**Tests:** `compliance/blob-file-unreadable.test.ts › tells the owner how many files can't be read until each reads, is uploaded again or is gone`, `compliance/blob-file-unreadable.test.ts › tells of a damaged file and of one that can't be read in an entry each`.

### `instance/attention-file-unreadable-path`

The server MUST NOT give the path of a file, or an object's key, for a blob it names under `instance/attention-file-unreadable`.

**Reason:** the hash and the store's id are what a client needs to find the copy.

**Tests:** `compliance/blob-file-unreadable.test.ts › tells the owner how many files can't be read until each reads, is uploaded again or is gone`.

### `instance/attention-file-unreadable-clears`

When a run of `blob-integrity` gets an answer for a copy that did not read, an upload or a restore puts the blob's bytes in its place, or the copy record no longer holds it, the server MUST stop counting that copy under `instance/attention-file-unreadable`.

**Tests:** `compliance/blob-file-unreadable.test.ts › tells the owner how many files can't be read until each reads, is uploaded again or is gone`, `› stops telling of a file that can't be read once a restore puts its bytes back`.

### `instance/attention-file-unreadable-none`

While no copy counts under `instance/attention-file-unreadable`, the server MUST NOT include an entry of kind `file` with the reference `unreadable` in `GET /attention`.

**Tests:** `compliance/blob-file-unreadable.test.ts › tells the owner how many files can't be read until each reads, is uploaded again or is gone`, `› stops telling of a file that can't be read once a restore puts its bytes back`.

### `instance/attention-file-clears`

While the copy record holds a copy the server wrote of every blob whose altered bytes the server keeps under `stores/struck-altered-kept`, the server MUST NOT include an entry of kind `file` with the reference `damaged` in `GET /attention`.

**Tests:** `compliance/blob-store-folders.test.ts › puts an upload of the same file in place of the damaged bytes it kept, and names them in attention no more`, `compliance/blob-store-bounds.test.ts › keeps the object of an altered copy and names it in attention, and deletes it once an upload records the blob again`, `compliance/blob-purge-faults.test.ts › removes the damaged bytes it kept of the blob, and names them in attention no more`, `compliance/blob-store-bounds.test.ts › keeps the object of an altered copy beside a good one, names it not in attention, and deletes it once replication writes a new one`.

### `instance/attention-unavailable`

If a check fails or does not answer within its bounded deadline, then the server MUST answer `GET /attention` with known concerns and an `unavailable` item identifying the check whose state is unknown.

**Tests:** `cli/attention.test.ts › shares attention with the private socket and a key holding instance.read, keeps known concerns, and refuses every other credential`.

### `instance/attention-fault`

When the server reports an unhandled fault (`errors/client-closed-request` says what a report is), the server MUST include in `GET /attention` an entry of kind `fault` whose reference is the fault's kind, `database`, `panic` or `internal`, a colon, and where it happened: the request's method and route template, such as `POST /items/{id}`, `job <name>` for a housekeeping job, or `webhooks schedule`.

**Reason:** a fault shows first where the owner already looks, and the reference names no item, key or other id, so one fault met on many items is one entry.

**Tests:** `compliance/attention-faults.test.ts › lists a fault once for where it happened, with a fixed description, counting each time it happens`.

### `instance/attention-fault-no-room`

When the server answers a request `507 insufficient_storage`, the server MUST NOT include an entry of kind `fault` for it in `GET /attention`.

**Reason:** a volume with no room is the host's condition, not a fault in the server, and the health entry for the disk tells the owner of it (`events/attention-memory`).

**Tests:** `compliance/attention-faults.test.ts › sends the health entry from memory while the database volume is full, and lists no fault for the refused write`.

### `instance/attention-fault-description`

The server MUST give an entry of kind `fault` the description `The server met a fault it did not expect, and the request or job it was doing failed. If this keeps happening, report it to the Marfa project with the server's log from that time.`

**Reason:** the fault's own message can quote what was being written, and the owner needs to know what to do about it, not its detail, which the server's log holds.

**Tests:** `compliance/attention-faults.test.ts › lists a fault once for where it happened, with a fixed description, counting each time it happens`.

### `instance/attention-fault-count`

When the server reports an unhandled fault where an entry of kind `fault` with the same reference is listed, the server MUST keep that one entry and give it a `title` that ends with how many times the fault happened, as `once` or `<n> times`.

**Tests:** `compliance/attention-faults.test.ts › lists a fault once for where it happened, with a fixed description, counting each time it happens`.

### `instance/attention-fault-other`

While 64 entries of kind `fault` other than `other` are listed, if the server reports an unhandled fault with a reference none of them has, then the server MUST count it in one entry of kind `fault` with the reference `other`.

**Reason:** a fault in many places at once must not grow the list, or the memory that holds it, without end.

**Tests:** none, closed in #3325: no route or fault point lets a fixture fail 65 places of the server's own, and the server's own tests hold the bound.

### `instance/attention-fault-day`

When 24 hours have passed since the server last reported an unhandled fault with a reference, the server MUST NOT include the entry of kind `fault` with that reference in `GET /attention`.

**Reason:** a fault that stopped needs no look, and one that comes back is listed and announced again.

**Tests:** `compliance/attention-faults.test.ts › forgets a fault 24 hours after it last happened, and announces it again when it comes back`.

### `instance/attention-fault-restart`

When the server starts, the server MUST include no entry of kind `fault` in `GET /attention`.

**Reason:** the entries are held in memory, so that a database that fails does not lose them.

**Tests:** `compliance/attention-faults.test.ts › lists no fault after a restart`.

### `instance/attention-empty`

When every attention check completes without finding a concern, the server MUST return an empty `data` array from `GET /attention`.

**Tests:** `cli/attention.test.ts › shares attention with the private socket and a key holding instance.read, keeps known concerns, and refuses every other credential`.

## Background work

### `instance/background-request-authority`

When the key that started a housekeeping run, or that made a write that woke a webhook delivery, is revoked while the work is waiting or running, the server MUST finish the work as though the key stood.

**Reason:** housekeeping and webhook deliveries are the server's own work, not the requester's. A bulk-action job is the exception: it rechecks its stored credential under `items/job-credential-lost` and can still record its failure.

**Tests:** `compliance/background-authority.test.ts › background jobs after the requesting key is revoked`, `compliance/background-authority-webhooks.test.ts › sends the delivery a write woke after the key that made the write is revoked`.

## Identity

### `instance/id-at-root`

When `GET /` is answered with the description, the server MUST give it an `instance_id` that is a UUIDv7.

**Tests:** `compliance/instance-identity.test.ts › names itself the same way at the root, at /config and in an archive`, `compliance/instance.test.ts › describes itself at the root`, `compliance/instance-config.test.ts › answers one identity to every caller, keeps it across a restart, and shares it with no other instance`.

### `instance/request-limit-at-root`

When `GET /` is answered with the description, the server MUST give it a `max_request_bytes` equal to the request cap, which is 1048576 unless `max_request_bytes` sets another.

**Reason:** the root needs no credential, so a device can learn the limit before it sends a body the server would close the connection on. A size is no secret.

**Tests:** `compliance/instance.test.ts › describes itself at the root`, `compliance/request-limit.test.ts › names at the root a lowered request cap and refuses a body past it`, `› names at the root a raised request cap and reads a body past the default`.

### `instance/unread-types-at-root`

When `GET /` is answered with the description, the server MUST give it an `unread_types` that names each MIME type it reads no text from for want of a PDF or picture reader.

**Reason:** a build without the readers runs as any other, and a client would otherwise take its unread files for files with no text. A release build names none.

**Tests:** `compliance/enrichment-reading.test.ts › names the types it reads no text from, at the root and in its log`.

### `instance/unread-types-logged`

When a server whose `unread_types` is not empty starts, the server MUST log a line that names each type in it.

**Tests:** `compliance/enrichment-reading.test.ts › names the types it reads no text from, at the root and in its log`.

### `instance/id-at-config`

When a key holding `config.manage` sends `GET /config`, the server MUST answer an `instance_id` equal to the one the root answers.

**Tests:** `compliance/instance-identity.test.ts › names itself the same way at the root, at /config and in an archive`, `compliance/instance-config.test.ts › answers one identity to every caller, keeps it across a restart, and shares it with no other instance`.

### `instance/id-same-every-answer`

The server MUST answer every request for the description with the same `instance_id`.

**Tests:** `compliance/instance-config.test.ts › answers one identity to every caller, keeps it across a restart, and shares it with no other instance`.

### `instance/id-kept-on-restart`

When the server starts again on the database it stopped on, the server MUST answer the `instance_id` it answered before it stopped.

**Reason:** the identity is how a caller pointed at an address tells this instance from another that answers the same shape, so a new one at each start would make every instance look new.

**Tests:** `compliance/instance-config.test.ts › answers one identity to every caller, keeps it across a restart, and shares it with no other instance`.

### `instance/id-per-instance`

When the server starts on a new database, the server MUST answer an `instance_id` that no other instance answers.

**Tests:** `compliance/instance-config.test.ts › answers one identity to every caller, keeps it across a restart, and shares it with no other instance`.

### `instance/id-unchanged-by-put`

When the server answers `PUT /config`, the server MUST go on answering at the root the `instance_id` it answered before, whether it accepted the body or refused it.

**Reason:** the identity is not configuration and no operation sets it.

**Tests:** `compliance/instance-config.test.ts › leaves the identity the root answers as it was after any PUT, refused ones included`.

## A write that names an instance

A client that keeps a copy of one instance names that instance in `X-Marfa-Instance-Id` on what it sends, so a write that reaches another instance at the same address is refused where it lands. In this section a write is a `POST`, `PUT`, `PATCH` or `DELETE` to an operation outside `/auth` and `/oauth`, `POST /items/bulk-get`, `POST /items/lookup` and `POST /items/counts` among them. An inbound webhook address is served ahead of any credential and is not one.

### `instance/write-names-own`

When a write names in `X-Marfa-Instance-Id` the instance's own `instance_id`, the server MUST answer it as it answers the same write without the header.

**Tests:** `compliance/instance-header.test.ts › takes a write naming this instance, and refuses one naming another 409 instance_changed without writing it`, `› keeps no refusal under an Idempotency-Key, and replays the first answer whatever instance the repeat names`, `› refuses another instance on POST /items/bulk-get and POST /items/lookup`, `› takes a narrow and a revoke naming this instance`.

### `instance/write-names-other`

If a write names in `X-Marfa-Instance-Id` a UUIDv7 other than the instance's own `instance_id`, then the server MUST answer `409 instance_changed`.

**Reason:** another instance at the address the client knew holds none of the items its copy was built from, so a write sent there would land on items the client never read.

**Tests:** `compliance/instance-header.test.ts › takes a write naming this instance, and refuses one naming another 409 instance_changed without writing it`, `› refuses another instance on every write operation the document publishes outside /auth and /oauth`, `› refuses a count naming another instance 409 instance_changed, answering no count`, `› refuses a narrow and a revoke naming another instance 409 instance_changed, leaving the grant, its keys and its data as they were`.

### `instance/write-names-other-unwritten`

When the server answers a write `409 instance_changed`, the server MUST leave unchanged everything the write would have changed.

**Tests:** `compliance/instance-header.test.ts › takes a write naming this instance, and refuses one naming another 409 instance_changed without writing it`, `› keeps no refusal under an Idempotency-Key, and replays the first answer whatever instance the repeat names`, `› refuses a narrow and a revoke naming another instance 409 instance_changed, leaving the grant, its keys and its data as they were`.

### `instance/write-instance-optional`

The server MUST NOT refuse a write for naming no `X-Marfa-Instance-Id`.

**Reason:** a caller that holds no copy, such as a connector, a script or an inbound sender, has no instance to name.

**Tests:** `compliance/instance-header.test.ts › takes a write naming this instance, and refuses one naming another 409 instance_changed without writing it`.

### `instance/write-instance-malformed`

If a write names an `X-Marfa-Instance-Id` that is empty, repeated, or not one lowercase UUIDv7, then the server MUST answer `400 validation_error`.

**Tests:** `compliance/instance-header.test.ts › refuses an empty, repeated, uppercase or malformed instance id 400 validation_error`, `› answers 401 before it judges the header, and judges it before the body's depth and text and the write's own refusals`.

### `instance/write-instance-order`

When a write names `X-Marfa-Instance-Id` and meets more than one of the answers this section gives it, the server MUST give the first in this order: no valid credential on an operation that requires one, `401`; a header that is not one lowercase UUIDv7, `400`; another instance's id, `409 instance_changed`; then the answers it gives the same write without the header, a body nested more than 64 levels, a body holding a surrogate escape with no partner and an answer recorded under its `Idempotency-Key` among them.

**Reason:** a write sent to another instance is refused for that alone, so the refusal says nothing about the body, the items it names or the credential's reach there.

**Tests:** `compliance/instance-header.test.ts › answers 401 before it judges the header, and judges it before the body's depth and text and the write's own refusals`, `› keeps no refusal under an Idempotency-Key, and replays the first answer whatever instance the repeat names`, `› refuses another instance on a conditional read before it judges the read's reach`.

### `instance/write-instance-not-recorded`

When the server answers a write that carries an `Idempotency-Key` `409 instance_changed`, the server MUST answer the same write sent again under that key, naming the instance's own id, as a first attempt.

**Reason:** a client that meets the refusal rebuilds its copy from the instance now at the address and sends its queue again under the same keys.

**Tests:** `compliance/instance-header.test.ts › keeps no refusal under an Idempotency-Key, and replays the first answer whatever instance the repeat names`.

### `instance/write-instance-replay`

When a write repeats an `Idempotency-Key` and its body, naming the instance's own id in `X-Marfa-Instance-Id` or naming none, the server MUST replay the first answer, whichever of the two the first attempt sent.

**Tests:** `compliance/instance-header.test.ts › keeps no refusal under an Idempotency-Key, and replays the first answer whatever instance the repeat names`.

### `instance/write-instance-every-operation`

The server MUST judge `X-Marfa-Instance-Id` on every write.

**Tests:** `compliance/instance-header.test.ts › refuses another instance on every write operation the document publishes outside /auth and /oauth`, `› refuses another instance on POST /items/bulk-get and POST /items/lookup`.

### `instance/write-instance-ignored`

When a `GET`, a request to an operation under `/auth` or `/oauth`, or a delivery to an inbound webhook address names `X-Marfa-Instance-Id`, the server MUST answer it as it answers the same request without the header.

**Reason:** a read of a copy is held to the instance by its reach (`reach/conditional-certified`), and the sign-in operations, the OAuth operations and inbound senders hold no copy.

**Tests:** `compliance/instance-header.test.ts › answers a GET, a request under /auth or /oauth and an inbound delivery as it answers one without the header`.

## What it advertises

### `instance/root-no-credential`

When a request that carries no credential sends `GET /`, the server MUST answer `200`.

**Reason:** the identity is read by a caller that holds no key yet.

**Tests:** `compliance/instance-identity.test.ts › names itself the same way at the root, at /config and in an archive`, `compliance/instance.test.ts › answers a browser at the root with a page and a program with the JSON`.

### `instance/root-fields`

When `GET /` is answered with the description, the server MUST give it `name`, `version`, `instance_id`, `contract` and `features`.

**Tests:** `compliance/instance.test.ts › describes itself at the root`.

### `instance/root-name`

When `GET /` is answered with the description, the server MUST answer `name` as the configured display name, or `Marfa` when no name is configured.

**Tests:** `compliance/instance.test.ts › describes itself at the root`, `› answers a browser at the root with a page and a program with the JSON`, `compliance/instance-config.test.ts › sets, trims, persists and clears the name without changing identity`.

### `instance/root-version`

When `GET /` is answered with the description, the server MUST answer `version` as the release the server runs, three dot-separated whole numbers.

**Reason:** a person who is upgrading names a release, and reads it here. A build made from a checkout carries `0.0.0`, which has the same form.

**Tests:** `compliance/instance.test.ts › describes itself at the root`, `› names its version as three whole numbers`.

### `instance/features-array`

When `GET /` is answered with the description, the server MUST answer `features` as an array of strings, each named once.

**Tests:** `compliance/instance.test.ts › advertises its features as an array of strings, each named once`.

### `instance/features-served`

When `GET /` lists a feature in `features`, the server MUST answer a request at some path of that feature with something other than `404 not_found`.

**Reason:** `404 not_found` is what the server gives a path it does not serve, so a feature advertised without a route would answer it.

**Tests:** `compliance/instance.test.ts › serves a route for every feature it advertises`.

### `instance/features-snake-case`

The server MUST write each entry in `features` in lower_snake_case: a lowercase letter first, then lowercase letters and digits, with words joined by single underscores.

**Tests:** `compliance/instance.test.ts › names every advertised feature in one convention`.

## The contract version

### `instance/contract-integer`

When `GET /` is answered with the description, the server MUST answer `contract` as the integer that `info.version` of the contract's `openapi.json` writes.

**Reason:** a client is built for the number its copy of the document names, so the server answers that number whichever build serves it.

**Tests:** `compliance/instance.test.ts › carries one contract version at the root and in its document`, `› describes itself at the root`, `compliance/hook-free-server.test.ts › names the contract of its document at the root, in the document it serves and in a header, as a release build does`.

### `instance/contract-document`

When `GET /openapi.json` is answered, the server MUST answer `info.version` as the text of the number the root answers as `contract`.

**Tests:** `compliance/instance.test.ts › carries one contract version at the root and in its document`.

### `instance/contract-header`

The server MUST send `X-Marfa-Contract`, with the number the root answers as `contract`, on every answer to a request whose request line, headers and `Host` it can parse, whether it is a read, a refusal, a page, a stream, a download, a request the rate limiter refuses or a preflight.

**Reason:** a client checks the answer it is about to read against the contract it was built for, so the header cannot be missing on the answers a layer in front of the routes shapes. A request the server cannot parse is refused by the HTTP layer before anything that knows the contract sees it.

**Tests:** `compliance/instance.test.ts › sends its contract version on every answer, a refusal included`, `› sends its contract version on every kind of answer, not only a JSON body`, `compliance/contract-header.test.ts › sends its contract version on a request the limiter refuses`, `› sends its contract version on a preflight from an origin the instance allows`.

### `instance/contract-request-other`

If a request names `X-Marfa-Contract` with a value other than the digits that write the number the root answers as `contract`, then the server MUST answer `412 contract_mismatch`.

**Reason:** a client built for another contract reads what the server sends in shapes the server does not mean, and a write it sends carries shapes the server does not read as the client meant. The value is refused whatever it is, a number, an empty value, text, a signed number or one with a leading zero.

**Tests:** `compliance/contract-request.test.ts › refuses a request naming another contract, or a value that is not the digits of this one, 412 contract_mismatch`.

### `instance/contract-request-repeated`

If a request names `X-Marfa-Contract` on more than one header line, then the server MUST answer `412 contract_mismatch`, whatever the lines hold.

**Tests:** `compliance/contract-request.test.ts › refuses a request that names its contract on two header lines, though both name this one`.

### `instance/contract-request-unchanged`

When the server answers a request `412 contract_mismatch`, the server MUST leave unchanged everything the request would have changed.

**Tests:** `compliance/contract-request.test.ts › refuses a write naming another contract without writing it`.

### `instance/contract-request-optional`

The server MUST NOT refuse a request for naming no `X-Marfa-Contract`.

**Reason:** a caller built for no contract, such as a script, a connector or an inbound sender, has none to name.

**Tests:** `compliance/contract-request.test.ts › serves a request naming no contract, and one naming this contract, as it serves each other`.

### `instance/contract-request-every-operation`

The server MUST judge `X-Marfa-Contract` on every request, whatever its method, its path and its credential.

**Tests:** `compliance/contract-request.test.ts › refuses another contract on every operation the document publishes, and on a path no operation serves`, `› refuses another contract on HEAD and OPTIONS, the MCP door, the OAuth token door, the device code door, an inbound endpoint, a well-known document and a route over the private socket`.

### `instance/contract-request-first`

When a request names another contract and meets another refusal, such as a missing credential, another instance in `X-Marfa-Instance-Id` or a body that is not JSON, the server MUST answer `412 contract_mismatch`.

**Reason:** a request built for another contract is refused for that alone, so what else the server says of it, such as a refusal of its body, is not a rule the client was built for.

**Tests:** `compliance/contract-request.test.ts › answers 412 before it judges the credential, the instance and the body`.

### `instance/contract-request-not-recorded`

When the server answers a write that carries an `Idempotency-Key` `412 contract_mismatch`, the server MUST answer the same write sent again under that key, naming the contract the root answers, as a first attempt.

**Reason:** a client that meets the refusal is rebuilt for the contract the server speaks, and sends its queue again under the same keys.

**Tests:** `compliance/contract-request.test.ts › keeps no refusal under an Idempotency-Key`.

### `instance/contract-request-cors`

When a preflight from an origin the instance allows names `X-Marfa-Contract` in `Access-Control-Request-Headers`, the server MUST name it in `Access-Control-Allow-Headers`.

**Reason:** a page that names its contract on a request is sent a preflight first, and a browser that is not told the header is allowed does not send the request.

**Tests:** `compliance/contract-header.test.ts › allows a request header naming the contract in a preflight from an origin the instance allows`.

## Compression

### `instance/gzip-json`

When a `GET` request carries an `Authorization` header and an `Accept-Encoding` header that accepts `gzip`, the server MUST send a JSON answer with `Content-Encoding: gzip`.

**Reason:** the pages a hydration reads are mostly item bodies, which compress several times over, and over a slow link their bytes are most of the time a device waits.

**Tests:** `compliance/instance.test.ts › gzips a JSON answer to a GET that carries a credential and accepts gzip, a refusal included`.

### `instance/gzip-needs-authorization`

If a request carries no `Authorization` header, then the server MUST NOT send its JSON answer with a `Content-Encoding`.

**Reason:** a page on another site can make a browser send its session cookie with text of the page's choosing, and the size of a compressed answer that holds that text beside a secret can give the secret away (BREACH). A browser sends no `Authorization` header a page did not give it.

**Tests:** `compliance/instance.test.ts › answers a request without a credential uncompressed, where the same request with one is gzipped`.

### `instance/event-stream-uncompressed`

The server MUST NOT send an event stream with a `Content-Encoding`.

**Reason:** a compressor holds back what it has not filled a block with, so a frame would wait for the frames after it.

**Tests:** `compliance/instance.test.ts › sends an event stream uncompressed to a request that accepts gzip`.

## The reference's groups

### `instance/document-groups`

When `GET /openapi.json` is answered, the server MUST give each operation in `paths` and each request in `webhooks` exactly one tag.

**Tests:** `compliance/instance.test.ts › declares no tag that no operation carries, and no operation without one`, `› lists every operation once, under its own tag, in each tag's x-operation-order`.

### `instance/document-tags`

When `GET /openapi.json` is answered, the server MUST declare in `tags` exactly the tags that its operations carry.

**Tests:** `compliance/instance.test.ts › declares no tag that no operation carries, and no operation without one`.

### `instance/document-operation-order`

When `GET /openapi.json` is answered, the server MUST write on each tag an `x-operation-order` that lists each operation carrying the tag once, by its `operationId`.

**Reason:** the order interleaves paths, so `paths` alone cannot carry it, and a reader of the document needs the order from the server.

**Tests:** `compliance/instance.test.ts › lists every operation once, under its own tag, in each tag's x-operation-order`.

### `instance/document-paths-order`

When `GET /openapi.json` is answered, the server MUST write `paths` in the order of each path's earliest operation in the tags' `x-operation-order` lists.

**Tests:** `compliance/instance.test.ts › lists every operation once, under its own tag, in each tag's x-operation-order`.

## What a credential can reach

`GET /overview` answers a key or an app's token with a short summary of what the instance holds that the credential can reach, so a caller learns the instance before it lists anything.

### `instance/overview-credential-only`

When a request to `GET /overview` carries no key or app token, including one made with the owner's browser session or on the private local command, the server MUST answer `401 unauthorized`.

**Reason:** the answer describes one credential's reach, and the owner's session and the private command are not a credential.

**Tests:** `compliance/overview.test.ts › refuses a request with no credential, the owner's browser session and the private command, and answers a key`.

### `instance/overview-fields`

When `GET /overview` is answered `200`, the server MUST give `instance` with the `name` and `version` and give `credential` with its `kind`.

**Tests:** `compliance/overview.test.ts › answers the instance, the key, and what it reads with counts, tags, edge types, views and folders`.

### `instance/overview-credential-map`

When `GET /overview` or the `marfa_overview` tool is answered for a key or an app's token, the server MUST give in `credential.type_permissions` the type map the key stores, or the one the app's grant's scopes give, with no entry the server derives when it judges what the credential reaches.

**Reason:** what a credential reaches under `app.*` follows its app's grant and who holds each vendor now, so a derived entry would name an app's vendors to the credential. The key endpoints show the stored map the same way (`keys-and-oauth/key-map-as-stored`).

**Tests:** `compliance/app-vendors.test.ts › shows a credential's stored type map in the overview, over the API and MCP, with no derived entry`.

### `instance/overview-no-reach`

When the credential may read no type, the server MUST answer `GET /overview` with `200`, `instance` and `credential`, and no list and no `total`, whatever its edge permissions.

**Tests:** `compliance/overview.test.ts › answers a key that reaches no type with the instance and itself only`.

### `instance/overview-omit-empty`

The server MUST leave an empty list or an absent field out of the `GET /overview` answer, rather than send an empty list or `null`.

**Tests:** `compliance/overview.test.ts › answers the instance, the key, and what it reads with counts, tags, edge types, views and folders`, `› answers a key that reaches no type with the instance and itself only`.

### `instance/overview-types`

When `GET /overview` is answered `200`, the server MUST list in `types` each type that is not a hidden type (`items/hidden-types`) and that the credential may read, including a type registered while the server runs, with its `id`, its `description` when it has one and the `count` of its active items that the credential may read.

**Tests:** `compliance/overview.test.ts › answers the instance, the key, and what it reads with counts, tags, edge types, views and folders`.

### `instance/overview-type-parent`

When `GET /overview` or `marfa_overview` with no arguments lists a type, the server MUST give `parent` as that type's parent id when the type has one and omit `parent` when it has none.

**Tests:** `compliance/overview.test.ts › gives each type its parent and clips descriptions at 200 code points, leaving 200 whole`.

### `instance/overview-total`

When `GET /overview` is answered `200` with `types`, the server MUST give in `total` the number of active items the credential may read across every type `types` would list before its cut.

**Reason:** `types` is cut at its cap, so a caller cannot add up the counts it was sent to learn how much it can reach.

**Tests:** `compliance/overview.test.ts › answers the instance, the key, and what it reads with counts, tags, edge types, views and folders`, `› leaves out a type the key cannot read and everything counted from it`.

### `instance/overview-types-order`

The server MUST order `types` in the `GET /overview` answer from the type with the most active items to the type with the fewest.

**Tests:** `compliance/overview.test.ts › answers the instance, the key, and what it reads with counts, tags, edge types, views and folders`.

### `instance/overview-unreadable`

The server MUST NOT include in the `GET /overview` answer a type the credential may not read, an item of such a type in any count, or a tag that only such items carry.

**Reason:** a summary that named an unreadable type or tag would disclose what the credential is kept from.

**Tests:** `compliance/overview.test.ts › leaves out a type the key cannot read and everything counted from it`.

### `instance/overview-tags`

When `GET /overview` is answered `200`, the server MUST list in `tags` the tags that active items of a type that is not hidden (`items/hidden-types`) and that the credential may read carry, the most used first, each with its `count`.

**Tests:** `compliance/overview.test.ts › answers the instance, the key, and what it reads with counts, tags, edge types, views and folders`, `compliance/hidden-types.test.ts › counts only visible items in the tag counts and the overview, and lists no tag only hidden items carry`.

### `instance/overview-edge-types`

When `GET /overview` is answered `200`, the server MUST list in `edge_types`, sorted by `id`, each edge type the credential's edge permissions let it read, with `access` set to `write` where they let it write and to `read` otherwise.

**Tests:** `compliance/overview.test.ts › answers the instance, the key, and what it reads with counts, tags, edge types, views and folders`, `› holds each list to its cap, says what was cut and keeps the answer small`.

### `instance/overview-edge-counts`

When `GET /overview` or `marfa_overview` with no arguments lists an edge type, the server MUST give as its `count` the number `GET /edge-types?include=counts` gives the credential for it (`edges/types-counts`).

**Tests:** `compliance/overview.test.ts › answers the instance, the key, and what it reads with counts, tags, edge types, views and folders`.

### `instance/overview-edge-reverse`

When `GET /overview` or `marfa_overview` with no arguments lists an edge type, the server MUST give `reverse_name` as that edge type's reverse name when it has one and omit it when it has none.

**Reason:** a Markdown file names an edge at its to item by this name, as a frontmatter key, so a caller needs it beside the id. An edge write takes the id alone.

**Tests:** `compliance/overview.test.ts › answers the instance, the key, and what it reads with counts, tags, edge types, views and folders`.

### `instance/overview-views-folders`

When `GET /overview` is answered `200`, the server MUST list in `views` and in `folders` each view and folder the credential may read, as its `id` and `title`, sorted by title.

**Tests:** `compliance/overview.test.ts › answers the instance, the key, and what it reads with counts, tags, edge types, views and folders`.

### `instance/overview-key`

Where the credential is a key, the server MUST answer `credential` in the `GET /overview` answer with `kind` set to `key`, the key's `label`, its type permissions grouped under `write`, `read` and `none`, and the permissions it holds.

**Tests:** `compliance/overview.test.ts › answers the instance, the key, and what it reads with counts, tags, edge types, views and folders`, `› leaves out a type the key cannot read and everything counted from it`.

### `instance/overview-app`

Where the credential is the token of a signed-in app, the server MUST answer `credential` in the `GET /overview` answer with `kind` set to `app`, no `label`, and the type permissions and permissions its granted scopes give.

**Tests:** `compliance/overview.test.ts › reports a signed-in app as an app with the scopes it was granted`.

### `instance/overview-list-caps`

The server MUST hold `types` and `edge_types` to 50 entries, `tags`, `views` and `folders` to 30 entries, and each level of `credential.type_permissions` to 30 patterns in the `GET /overview` answer.

**Reason:** a caller reads the answer into its context, and an instance can hold hundreds of types and tags.

**Tests:** `compliance/overview.test.ts › holds each list to its cap, says what was cut and keeps the answer small`.

### `instance/overview-truncated`

When the server cuts a list of the `GET /overview` answer at its cap, the server MUST give in `truncated`, under the list's name, how many entries the list held before the cut.

**Tests:** `compliance/overview.test.ts › holds each list to its cap, says what was cut and keeps the answer small`.

### `instance/overview-text-cap`

The server MUST cut each type description and each edge-type description in the `GET /overview` answer, and in `marfa_overview` called with no arguments, at 200 characters, counting the ending ellipsis as one and leaving a description of 200 characters whole.

**Tests:** `compliance/overview.test.ts › holds each list to its cap, says what was cut and keeps the answer small`, `› gives each type its parent and clips descriptions at 200 code points, leaving 200 whole`.

### `instance/overview-title-cap`

The server MUST cut each view title and each folder title in the `GET /overview` answer, and in `marfa_overview` called with no arguments, at 100 characters, counting the ending ellipsis as one.

**Tests:** `compliance/overview.test.ts › holds each list to its cap, says what was cut and keeps the answer small`, `› gives each type its parent and clips descriptions at 200 code points, leaving 200 whole`.

## Backing up

An owner has two backups of an instance. Where `object_store_bucket` is set, the server backs itself up to that object store, and where `backup_path` is set, to that folder: on a schedule, and when the owner asks. With neither set, it keeps no backup. Each backup is a manifest and the parts it names, which together make an archive, as `GET /export?format=archive` writes one, of every item and instance line, the trash included, and of no file's bytes, since the object store, or the backup folder's files area, already keeps a copy of each file as an attached store. Each part is named for its bytes, so a part that a later backup holds unchanged is stored once. And an image of the data directory, such as a machine backup takes, holds everything the instance keeps: the database file, the log beside it that holds the writes not yet moved into the file, and the folder of blob files. Neither holds the setting `MARFA_KEY_SALT`, and a backup holds no credential, so after a backup is restored, sign-in, keys, apps, webhooks, inbound endpoints and connector keys are set up again, the instance's addresses and name are set again, and the audit log and the event log are not restored.

### `instance/backup-object`

Where `object_store_bucket` is set, when the server takes a backup, the server MUST put its manifest in the object store as one object named `<object_store_prefix>/backups/<instance id>/<created>.json`, where `<instance id>` is the instance's id and `<created>` is its manifest's `created_at` in ISO 8601 basic format, such as `20261109T101530.250Z`.

**Reason:** a server that replaces another can start on the same prefix, and the folder keeps each instance's backups apart. The basic format holds no colon, so a copy of the backup lands whole on a FAT or exFAT disk and on Windows, and the names still sort by time.

**Tests:** `compliance/backups.test.ts › puts one manifest in the prefix's backups folder for its instance, named for its created_at, and parts named for their bytes that together hold what an archive export with state any and files false holds for a key that reaches everything`.

### `instance/backup-folder-file`

Where `backup_path` is set, when the server takes a backup, the server MUST write its manifest as one file named `<backup_path>/backups/<instance id>/<created>.json`, where `<instance id>` is the instance's id and `<created>` is its manifest's `created_at` in ISO 8601 basic format, such as `20261109T101530.250Z`.

**Reason:** a server that replaces another, given the same folder, restores its backups, and the folder keeps each instance's backups apart. The basic format holds no colon, which a FAT or exFAT disk refuses in a file's name, and the names still sort by time.

**Tests:** `compliance/backup-folder.test.ts › writes each backup as one manifest named for its created_at in the folder's backups folder for its instance, its parts named for their bytes, and a copy of each file it names in the folder's files area`.

### `instance/backup-part-named`

Where `object_store_bucket` or `backup_path` is set, when the server takes a backup, the server MUST store each part its manifest names as `<root>/backup-parts/<instance id>/<sha256>.ndjson.gz`, where `<root>` is `<object_store_prefix>` or `<backup_path>` and `<sha256>` is the SHA-256 of the part's bytes in lowercase hex.

**Reason:** a part is named for what it holds, so a part that two backups share is stored once, and a restore tells a part that was altered from the one its manifest names.

**Tests:** `compliance/backups.test.ts › puts one manifest in the prefix's backups folder for its instance, named for its created_at, and parts named for their bytes that together hold what an archive export with state any and files false holds for a key that reaches everything`, `compliance/backup-folder.test.ts › writes each backup as one manifest named for its created_at in the folder's backups folder for its instance, its parts named for their bytes, and a copy of each file it names in the folder's files area`.

### `instance/backup-manifest-form`

When the server takes a backup, the server MUST write its manifest as a JSON object that holds `format` `"marfa-backup"`, `version` `1`, in `archive` the manifest an archive of the backup's lines carries, and in `parts` each part in archive order with its `entry`, `sha256`, `size_bytes` and `lines`.

**Tests:** `compliance/backups.test.ts › puts one manifest in the prefix's backups folder for its instance, named for its created_at, and parts named for their bytes that together hold what an archive export with state any and files false holds for a key that reaches everything`, `compliance/backup-folder.test.ts › writes each backup as one manifest named for its created_at in the folder's backups folder for its instance, its parts named for their bytes, and a copy of each file it names in the folder's files area`.

### `instance/backup-parts-archive`

When the server takes a backup, the server MUST name in its manifest, for each entry of the archive, parts whose bytes, joined in the order the manifest names them, are that entry.

**Reason:** each part is a whole gzip file, and gzip files joined end to end read as one, so a restore reads the parts in order as the archive an export writes.

**Tests:** `compliance/backups.test.ts › puts one manifest in the prefix's backups folder for its instance, named for its created_at, and parts named for their bytes that together hold what an archive export with state any and files false holds for a key that reaches everything`, `compliance/backup-folder.test.ts › writes each backup as one manifest named for its created_at in the folder's backups folder for its instance, its parts named for their bytes, and a copy of each file it names in the folder's files area`.

### `instance/backup-folder-copies`

Where `backup_path` is set, the server MUST NOT write a backup's manifest in the folder before `<backup_path>/files/<instance id>/<first four hex digits>/<hex>` holds the bytes of each file the backup names but those its `files.ndjson.gz` names as `lost`, where `<hex>` is the file's SHA-256 in hex.

**Reason:** a backup carries no file's bytes, so the folder alone restores a backup only while it holds a copy of each file. Each file is copied once and kept while a backup names it, so a backup costs what changed since the last.

**Tests:** `compliance/backup-folder.test.ts › writes each backup as one manifest named for its created_at in the folder's backups folder for its instance, its parts named for their bytes, and a copy of each file it names in the folder's files area`, `› refuses to back up into a files folder that lost its marker, names the adopt command, and adopts it afresh, changing no other store`.

### `instance/backup-folder-reserve`

Where `backup_path` names a folder on a volume that also holds the database or the disk store's folder, if a copy of a file there, or a backup, would leave less free on that volume than `disk_reserve_bytes`, then the server MUST leave the file uncopied there, or the backup unwritten.

**Reason:** the reserve keeps room for every other write on the volume the server lives on. A folder on a disk of its own holds back none of it: the copy needs only room for the file.

**Tests:** `compliance/backup-folder.test.ts › leaves a file uncopied that would take the server's own volume below its reserve, says so in health by the setting's name, and copies it once there is room`, `› writes no archive that would take the server's own volume below its reserve, and writes it once there is room`.

### `instance/backup-folder-reserve-said`

Where `backup_path` names a folder on a volume that also holds the database or the disk store's folder, while a file waits because a copy of it there would leave less free on that volume than `disk_reserve_bytes`, the server MUST name `disk_reserve_bytes` in `backups.store_error`.

**Tests:** `compliance/backup-folder.test.ts › leaves a file uncopied that would take the server's own volume below its reserve, says so in health by the setting's name, and copies it once there is room`.

### `instance/backup-folder-whole`

Where `backup_path` is set, if a backup run fails, or the process ends, before the server has written the backup's manifest whole, then the server MUST NOT leave a file directly under `<backup_path>/backups/<instance id>/` whose name reads as that backup.

**Reason:** the server writes the manifest last, under a name that begins with `.`, which no listing reads, and gives it its name only once it is whole and synced to the disk.

**Tests:** `compliance/backup-folder.test.ts › leaves no file a listing reads as a backup when a run fails partway or its process ends, and clears what it left at the next run`.

### `instance/backup-part-whole`

Where `object_store_bucket` or `backup_path` is set, if a backup run fails, or the process ends, while the server stores a part, then the server MUST NOT leave under `<root>/backup-parts/<instance id>/`, where `<root>` is `<object_store_prefix>` or `<backup_path>`, a file or object named as a part that does not hold the bytes whose SHA-256 its name gives.

**Reason:** a part goes to the folder under a name that begins with `.` and takes its name once it is whole and synced to the disk, and to the object store in one put, or a multipart upload that no listing or read sees until it completes.

**Tests:** `compliance/backup-folder.test.ts › leaves no file a listing reads as a backup when a run fails partway or its process ends, and clears what it left at the next run`, `compliance/backup-faults.test.ts › leaves no object and no spool when killed while putting a backup larger than one part`.

### `instance/backup-manifest-last`

Where `object_store_bucket` or `backup_path` is set, the server MUST NOT write a backup's manifest before the destination lists every part the manifest names at the size the manifest gives.

**Reason:** a listed backup is one whose parts are all there. A backup that fails before its manifest is written is never listed, and the next run stores only the parts the destination still lacks.

**Tests:** `compliance/backup-parts.test.ts › lists no backup whose manifest was not written, deletes no part while that manifest may still land, and the next run stores only the parts it lacks`.

### `instance/backup-folder-leftovers`

Where `backup_path` is set, when the server runs a backup, the server MUST first remove what a process that ended left half written under `<backup_path>/backups/<instance id>/`, `<backup_path>/backup-parts/<instance id>/` and `<backup_path>/files/<instance id>/`.

**Tests:** `compliance/backup-folder.test.ts › leaves no file a listing reads as a backup when a run fails partway or its process ends, and clears what it left at the next run`.

### `instance/backup-folder-lock-until-end`

Where the file system takes file locks and keeps them, while a backup the server began to write in a backup folder has not ended, the server MUST keep any other process from taking an exclusive lock on that folder's `files/<instance id>/`, even once `backup_path` names another folder or none.

**Reason:** a server that took the folder meanwhile could find a half-written backup beside its own work. The backup keeps its own handle on the folder's lock to its end, whether it was put, failed or was given up, and the server lets the folder go then. A folder the server found gone, and that came back, is taken by the store again only once that work ends, since the server cannot tell whether a share it lost took its locks with it; it neither looks at the old lock nor lends it again in the meantime. Work that never ends, such as a call stuck on a share that stopped answering, keeps the folder from being taken until that call returns or the server restarts. The server checks that the folder at the path is the one the lock was taken on, and that its lease file still holds the token the server wrote (`instance/backup-folder-lock-lost-run`).

**Tests:** `compliance/backup-folder.test.ts › keeps another process off its files folder until a backup ends, though backup_path was removed while it was written`.

### `instance/backup-folder-lease-written`

Where the file system takes file locks, when the server takes `<backup_path>/files/<instance id>/` into use, the server MUST write a new random token to the file `.server-lease` in that folder, replacing what the file held.

**Reason:** a network share can drop a server's lock without telling it, and a lock cannot be tested again to find out, since a share can refuse a second lock on the file alike when this server holds it and when another server does. The token is what the server reads back before each write. A server that took the folder after the lock was dropped replaced it, so the first server finds the other token and stops writing. The server writes it once, when it takes the folder, and never on a timer, so an idle folder on a share is not written to.

**Tests:** `compliance/backup-folder.test.ts › writes a new token to the lease file each time the server takes its files folder`.

### `instance/backup-folder-lock-lost-run`

Where `backup_path` is set, while the folder at `<backup_path>/files/<instance id>/` holds the marker of the store the server recorded there but is not the folder the server took for that store, or its lease file `.server-lease` holds a token other than the one the server wrote when it took the folder, when the server runs a backup that `instance/backup-unchanged` does not skip, the server MUST fail the run without writing its manifest.

**Reason:** the folder may be another server's, which could find a manifest it did not write, naming files that folder does not hold. This holds when no file is left to copy, and when the folder changes while the backup is written: each write, delete and clean-up in the backup folder, and the placing of each part and manifest, first checks that the folder at the path is the one the backup's lock was taken on, by its device and inode, and that it holds the store's marker. Where the folder is locked, the check also finds the lock file the lock was taken with, or makes it again under the lock on a local disk, so on a local disk it can pass after the lock file was removed or replaced; a folder that takes no locks has no lock file to check. The check also opens the lease file afresh and reads it, which shows that another server took the folder after a network share dropped this server's lock; it does not show that the share still honors the lock. A lease file that is missing on a network share, or cannot be read, shows nothing either way, so the check fails (`instance/backup-folder-lease-unread-lost`); the server makes a missing one again only on a local disk, under the folder's lock. A run that `instance/backup-unchanged` skips writes nothing to the destination, so it does not fail.

**Tests:** `compliance/backup-folder.test.ts › fails a backup and writes no manifest while another folder is in the files folder's place though no file is left to copy, and puts one once that folder is back`, `› lists in attention a files folder whose lease names another holder, copies no file into it, and copies again once its own token is back`.

### `instance/backup-folder-lease-unread-lost`

Where `backup_path` is set and the file system takes file locks, while the lease file `<backup_path>/files/<instance id>/.server-lease` cannot be read, or is missing in a folder on a network file system, when the server runs a backup that `instance/backup-unchanged` does not skip, the server MUST fail the run without writing its manifest.

**Reason:** a lease file that cannot be read, or one gone from a share, does not show that the folder is the server's alone, so the server treats the folder as lost (`instance/attention-backup-lock-lost`) and copies nothing into it until its own token is back. A lease file missing on a local disk is made again under the folder's lock (`instance/attention-backup-lock-restored`).

**Tests:** `compliance/backup-folder.test.ts › fails a backup and writes no manifest while the lease file cannot be read or is missing on a network share, and puts one once its own token is back`.

### `instance/backup-folder-named-again`

If `backup_path` names a folder again while a backup the server began to write there has not ended, then the server MUST take that folder into use, unless the server found that folder gone after that backup began.

**Reason:** the lock the backup holds is the server's own, so no other server has the folder open. The old lock may no longer cover a folder the server found gone, so the server attaches that folder but writes nothing in it until the work that began in it ends (`instance/backup-folder-lock-until-end`). Server tests, not a fixture, hold that exception.

**Tests:** `compliance/backup-folder.test.ts › takes its folder into use again when backup_path names it while a backup begun there is still being written`.

### `instance/backup-folder-not-made`

Where `backup_path` is set, the server MUST NOT create the folder it names.

**Reason:** a folder on a disk that is not mounted is missing, and one made in its place would be on another disk. The server makes only the folders inside it, and only once it holds the instance's store marker, so an empty mount point fails a backup too.

**Tests:** `compliance/backup-folder.test.ts › counts a run while the folder is gone as failed, makes no folder, and puts the next backup once it is back`, `› reports a backup folder that does not exist as unusable, keeps serving files, makes none, and takes it once it exists`, `› refuses a backup folder inside its data directory or its blob folder, judged where links lead, and makes none`, `› refuses to back up into a files folder that lost its marker, names the adopt command, and adopts it afresh, changing no other store`.

### `instance/backup-folder-unmarked`

Where `backup_path` is set, while `<backup_path>/files/<instance id>/` does not hold the marker of the store the server recorded there, the server MUST NOT write into `<backup_path>`.

**Reason:** the folder may be a mount point whose disk is not mounted. A server that first started on an empty mount point on Linux wrote its marker into that mount point, so once the real disk mounts over it the marker is out of sight and each backup fails loudly; `POST /backups/folder/adopt` then starts afresh on the disk, as it does for a disk that replaced the old one.

**Tests:** `compliance/backup-folder.test.ts › refuses to back up into a files folder that lost its marker, names the adopt command, and adopts it afresh, changing no other store`.

### `instance/backup-folder-unmarked-error`

Where `backup_path` is set, if a backup run fails because `<backup_path>/files/<instance id>/` does not hold the marker of the store the server recorded there, then the server MUST name the command `marfa backups folder adopt` in the run's error message.

**Reason:** the message reaches the owner in the answer to `POST /backups` and in `backups.last_error` of `GET /health`, so the owner learns how to go on with a disk that replaced the old one.

**Tests:** `compliance/backup-folder.test.ts › refuses to back up into a files folder that lost its marker, names the adopt command, and adopts it afresh, changing no other store`.

### `instance/backup-folder-adopt`

Where `backup_path` is set, when a caller holding `backups.manage` sends `POST /backups/folder/adopt` while the folder `backup_path` names exists and `<backup_path>/files/<instance id>/` holds no store marker, the server MUST take that files folder as a store of kind `folder` with an id no store had before, which it answers in `store_id`, unless the server does not hold that files folder for the store in use and work that began there earlier still holds its lock.

**Reason:** that work still holds the folder's lock, which the adopt cannot take, such as work that began in a folder the server found gone or in one named again while that work ran, so the server answers `503 blob_store_unavailable` naming the work, and the adopt goes through once that work ends. Work that began in a folder the server found gone is not waited for when the adopt names another folder, since that work writes only where the folder holds its own store's marker. Server tests, not a fixture, hold that exception.

**Tests:** `compliance/backup-folder.test.ts › refuses to back up into a files folder that lost its marker, names the adopt command, and adopts it afresh, changing no other store`, `› backs up after an adopt of the files folder the server still holds, whose marker was removed`.

### `instance/backup-folder-adopt-forgets`

When the server adopts a backup folder under `instance/backup-folder-adopt`, the server MUST list the store it recorded at that files folder before as detached in `GET /blobs/stores`, with no copy in the copy record.

**Reason:** the copies went with the old disk. The next backup copies every file it names to the new store (`instance/backup-folder-copies`).

**Tests:** `compliance/backup-folder.test.ts › refuses to back up into a files folder that lost its marker, names the adopt command, and adopts it afresh, changing no other store`.

### `instance/backup-folder-adopt-others`

When the server adopts a backup folder under `instance/backup-folder-adopt`, the server MUST NOT change a copy the copy record records in any other store.

**Tests:** `compliance/backup-folder.test.ts › refuses to back up into a files folder that lost its marker, names the adopt command, and adopts it afresh, changing no other store`.

### `instance/backup-folder-adopt-backups`

When the server adopts a backup folder under `instance/backup-folder-adopt`, the server MUST answer in `backups_forgotten` how many backups it had recorded in the store it recorded at that files folder before.

**Reason:** those backups went with the old disk, so the server stops holding the files they name under `instance/backup-keeps-files`, and a file only they named is purged as any other unnamed file.

**Tests:** `compliance/backup-folder.test.ts › refuses to back up into a files folder that lost its marker, names the adopt command, and adopts it afresh, changing no other store`.

### `instance/backup-folder-adopt-held`

If a caller holding `backups.manage` sends `POST /backups/folder/adopt` while `<backup_path>/files/<instance id>/` holds the marker of the store the server recorded there, then the server MUST answer `409 conflict`.

**Tests:** `compliance/backup-folder.test.ts › refuses to back up into a files folder that lost its marker, names the adopt command, and adopts it afresh, changing no other store`.

### `instance/backup-folder-adopt-missing`

If a caller holding `backups.manage` sends `POST /backups/folder/adopt` while the folder `backup_path` names does not exist, then the server MUST answer `503 blob_store_unavailable`.

**Tests:** `compliance/backup-folder.test.ts › refuses to back up into a files folder that lost its marker, names the adopt command, and adopts it afresh, changing no other store`.

### `instance/backup-folder-adopt-object-store`

Where `object_store_bucket` is set, if a caller holding `backups.manage` sends `POST /backups/folder/adopt`, then the server MUST answer `409 conflict`.

**Reason:** an instance that backs up to an object store has no backup folder to adopt.

**Tests:** `compliance/backups.test.ts › refuses to adopt a backup folder on an instance that backs up to an object store`.

### `instance/backup-folder-adopt-foreign`

If a caller holding `backups.manage` sends `POST /backups/folder/adopt` while `<backup_path>/files/<instance id>/` holds the marker of a store other than the one the server recorded there, then the server MUST answer `409 conflict`.

**Reason:** the marker may be another instance's or another server's store, and adopting over it would take that store's files as this instance's own. The refusal leaves the marker as it is, and the error message says to remove it to adopt the folder afresh.

**Tests:** `compliance/backup-folder.test.ts › refuses to adopt a files folder that holds another store's marker, and leaves the marker as it is`.

### `instance/backup-folder-adopt-unrecorded`

If the server cannot record an adopt under `instance/backup-folder-adopt`, then the server MUST answer later `GET /blobs/stores` and `GET /backups` as it did before the adopt.

**Reason:** the server claims the files folder before it forgets any record, and takes the claim back when the record fails, so a failed adopt loses no backup and no copy.

**Tests:** `compliance/backup-folder.test.ts › forgets nothing when it cannot record an adopt, and adopts on the next try`.

### `instance/backup-folder-adopt-retry`

When a caller holding `backups.manage` sends `POST /backups/folder/adopt` again after an adopt the server could not record, the server MUST adopt the files folder under `instance/backup-folder-adopt`.

**Reason:** the claim a failed adopt took back leaves nothing in the folder that makes it look held or foreign.

**Tests:** `compliance/backup-folder.test.ts › forgets nothing when it cannot record an adopt, and adopts on the next try`.

### `instance/backup-folder-adopt-claim-late`

If `<backup_path>/files/<instance id>/` does not answer in time once a `POST /backups/folder/adopt` made its claim there, then the server MUST answer `503 blob_store_unavailable` with a message that says the folder may keep the adopt's claim.

**Reason:** the server records nothing before the claim answers, so nothing was adopted, but the claim goes on in the folder after the server stops waiting.

**Tests:** `compliance/mcp-file-acts.test.ts › answers that the folder may keep the claim, not a stale confirmation, when the claim does not answer in time, and so does the adopt door`.

### `instance/backup-folder-adopt-interrupted`

If the server ends after it recorded an adopt and before `<backup_path>/files/<instance id>/` took the new store's marker, and that files folder is there when the server next starts, then the server MUST give it the marker of the store the record names there as it starts.

**Reason:** the adopt leaves its claim beside the marker until the marker is written, and the next start settles the claim against the record, so the folder and the record never name different stores.

**Tests:** `compliance/backup-folder.test.ts › gives the files folder the store an adopt recorded when the server ended before the folder took its marker`.

### `instance/backup-folder-adopt-marker-waits`

If `<backup_path>/files/<instance id>/` did not take the marker of the store an adopt recorded there, then the server MUST give that files folder the marker before it writes a backup to it.

**Reason:** the folder may have refused the write, not answered in time, or been on a disk that was not there when the adopt or the next start reached it. The adopt's claim stays beside the marker, so the server takes it as the marker under the folder's lock once the folder is there and writable, and backups go to the store the record names. Until then each backup fails.

**Tests:** `compliance/backup-folder.test.ts › gives the files folder the store an adopt recorded once its disk is back, when the server ended before the folder took its marker and started without it`.

### `instance/backup-folder-unlocked-claim-kept`

Where the file system that holds `<backup_path>/files/<instance id>/` takes no file locks, if that files folder holds the claim of an adopt for a store other than the one the server recorded there, then the server MUST NOT remove that claim.

**Reason:** without a lock the server cannot tell the claim of its own adopt that did not finish from the claim of an adopt another server is running on the same folder. Removing the other server's claim would leave that server's record naming a folder that never takes its marker. So an adopt that recorded nothing keeps its own claim there, and an adopt does not write its claim over another. The owner learns of the claim under `instance/attention-backup-claim-kept`.

**Tests:** `compliance/backup-folder.test.ts › keeps the claim of an adopt for another store in a files folder that takes no locks and lists it in attention naming the claim's file, where a server whose folder takes locks removes it`.

### `instance/backup-folder-missing-unusable`

If `backup_path` names a folder that does not exist, and the server has not attached a backup folder at that path before, then the server MUST answer `GET /health` with `backups.status` `failing`, `backups.reason` `destination_unusable` and a `backups.store_error` that says the folder does not exist.

**Reason:** the owner learns at once that the folder is wrong, from any app. A folder the server has attached before may be on a disk that is not mounted yet, so each backup fails until it is back, as `instance/backup-folder-unmarked` says.

**Tests:** `compliance/backup-folder.test.ts › reports a backup folder that does not exist as unusable, keeps serving files, makes none, and takes it once it exists`.

### `instance/backup-destination-unusable-serves`

If the backup folder or the object store the settings name cannot be used, then the server MUST keep serving each file from its disk store.

**Reason:** a wrong setting stops the second copy and the backups, never the files the owner already has.

**Tests:** `compliance/backup-folder.test.ts › reports a backup folder that does not exist as unusable, keeps serving files, makes none, and takes it once it exists`, `compliance/destination-settings.test.ts › reports an object store that refuses its secret as unusable, keeps serving files from the disk, and takes the store once the secret is right`.

### `instance/backup-destination-retried`

While the backup folder or the object store the settings name cannot be used, when a backup runs, the server MUST first try again to take that destination into use.

**Reason:** a disk mounted late or a secret mended outside the server is taken without another write to `/config`.

**Tests:** `compliance/backup-folder.test.ts › reports a backup folder that does not exist as unusable, keeps serving files, makes none, and takes it once it exists`.

### `instance/backup-folder-inside-refused`

If a write to `/config` sets `backup_path` to a folder that is inside the data directory or the blob folder as written, or that is found within five seconds to be inside one where symbolic links lead, then the server MUST answer `400 validation_error` naming `backup_path`.

**Reason:** a backup there is lost with what it backs up.

**Tests:** `compliance/backup-folder.test.ts › refuses a backup folder inside its data directory or its blob folder, judged where links lead, and makes none`.

### `instance/backup-folder-silent-write`

If a write to `/config` sets `backup_path` to a folder that is outside the data directory and the blob folder as written, and its disk does not say within five seconds where its symbolic links lead, then the server MUST accept that value.

**Reason:** a disk that is asleep, away on a network or waiting for the owner's permission is not a wrong setting, and `instance/backup-folder-inside-unused` holds once it answers.

**Tests:** `compliance/backup-folder.test.ts › accepts a backup folder that does not say in time where its links lead, and uses none that leads inside its blob folder`.

### `instance/backup-folder-inside-unused`

While `backup_path` names a folder that is inside the data directory or the blob folder where symbolic links lead, the server MUST make nothing in it and report why in `backups.store_error`.

**Reason:** the links may have changed, or been out of reach, since the write that set it.

**Tests:** `compliance/backup-folder.test.ts › accepts a backup folder that does not say in time where its links lead, and uses none that leads inside its blob folder`.

### `instance/backup-folder-unlocked-start`

Where `backup_path` is set and the file system that holds `<backup_path>/files/<instance id>/` takes no file locks, the server MUST NOT refuse to start because it cannot keep another server from that folder.

**Reason:** the server serves without its backup folder, so it starts and tells the owner under `instance/attention-backup-unlocked`. A lock file there that belongs to another account, or has a second link, still refuses the start, since a copy of the instance may be using the folder.

**Tests:** `compliance/backup-folder.test.ts › starts on a backup folder whose file system takes no locks and lists it as unlocked in attention naming its files area, where a server whose folder takes locks lists no such entry`.

### `instance/backup-folder-silent-start`

While the folder `backup_path` names does not answer, when the server starts, the server MUST serve requests after it has waited no more than five seconds for that folder.

**Reason:** the instance's own files and database do not depend on the backup folder, and a network share, or a disk macOS is asking the owner about, can stay silent for ever.

**Tests:** `compliance/backup-folder.test.ts › serves while its backup folder does not answer, stops in time, and takes the folder by itself once it answers`.

### `instance/backup-folder-late-taken`

When the folder `backup_path` names answers after the server started without it, the server MUST take it into use with no write to `/config` and no restart.

**Tests:** `compliance/backup-folder.test.ts › serves while its backup folder does not answer, stops in time, and takes the folder by itself once it answers`.

### `instance/backup-folder-allowed-taken`

When macOS allows the server's access to the folder `backup_path` names after it refused that access, the server MUST take the folder into use with no write to `/config` and no restart.

**Tests:** `compliance/backup-folder.test.ts › says that macOS may be asking about the backup folder, then that it refused it, and takes the folder by itself once it is allowed`.

### `instance/backup-folder-taken-backs-up`

Where `backup_interval_seconds` is above 0, when the server takes into use a backup folder or an object store it did not have in use before, because the folder or the store could not be used or the settings now name another, and the last backup run, taken on the schedule or by hand, failed, the server MUST run the `backup` job without waiting for that interval.

**Reason:** a failed run is told until a backup is put, so the owner would otherwise read about a folder that was since allowed, or wait for a first backup in the one now set, for up to an interval.

**Tests:** `compliance/backup-folder.test.ts › runs the scheduled backup that failed again once macOS allows the folder, without waiting for its interval`, `› says nothing of the backup folder set before while it opens the one set now, and then runs the backup that failed again`, `› stops telling of a backup run by hand that failed once another folder is taken, and runs the scheduled backup there at once`.

### `instance/backup-store-replaced`

When the server takes into use a backup folder or an object store other than the last one it had in use, and the last backup run failed because that one did not take the backup, the server MUST no longer count that run as the last backup run, so `GET /health` answers `backups.failures` as 0.

**Reason:** the fault was the earlier store's, and beside the new one it reads as a fault of a destination that works. While `backup_interval_seconds` is 0 no backup runs by itself, so health and attention say of the new store what they say of any with no backup yet: scheduled backups are turned off. A folder or a store that went away and is taken again keeps its failure until a backup is put.

**Tests:** `compliance/backup-folder.test.ts › stops telling of a backup run by hand that failed once another folder is taken, and runs the scheduled backup there at once`, `› says scheduled backups are off, and nothing of a backup run by hand that failed, once another folder is taken while they are turned off`.

### `instance/backup-store-taken-job`

When the server takes into use a backup folder or an object store it did not have in use before, and the last run of the `backup` job failed, the server MUST answer that job's `last_outcome` and `last_error` as `null` until a run of it finishes.

**Reason:** the run failed with the settings of that time, and may name a folder the settings no longer do. What an earlier run did to the store itself stays in `backups.failures`.

**Tests:** `compliance/backup-folder.test.ts › says nothing of the backup folder set before while it opens the one set now, and then runs the backup that failed again`.

### `instance/backup-folder-access-refusal`

If a backup run ends without a backup while the server's first open of the backup folder waits where macOS asks before a program may use a folder, or because macOS refuses the server's access to it, then the server MUST answer it with `503 blob_store_unavailable` and a message that names macOS, the folder and what the owner does on the Mac the server runs on to allow the access.

**Reason:** "Operation not permitted" and "did not answer in time" send the owner to the disk, which works.

**Tests:** `compliance/backup-folder.test.ts › says that macOS may be asking about the backup folder, then that it refused it, and takes the folder by itself once it is allowed`, `› says that macOS refused a backup folder in use, and that one which stops answering is slow`.

### `instance/backup-one-destination-refused`

If a write to `/config` would leave both `object_store_bucket` and `backup_path` set, then the server MUST answer `400 validation_error` naming the one the write sets.

**Reason:** backups go to one place, so a restore knows where to read them.

**Tests:** `compliance/backup-folder.test.ts › refuses a write to /config that would set both object_store_bucket and backup_path, and keeps what was stored`.

### `instance/backup-holds-export`

When the server takes a backup, the server MUST put in it the items, edges, rows and instance lines that `GET /export?format=archive&state=any&files=false` would send a key that holds every permission and reaches every type at that moment, but for the `source` lines that `archive/archive-sources` gives a backup.

**Tests:** `compliance/backups.test.ts › puts one manifest in the prefix's backups folder for its instance, named for its created_at, and parts named for their bytes that together hold what an archive export with state any and files false holds for a key that reaches everything`.

### `instance/backup-no-file-bytes`

When the server takes a backup, the server MUST name every file its items name in its `files.ndjson.gz`, each as `not_carried` or `lost`, and carry no file's bytes.

**Reason:** the object store or the backup folder already holds a copy of each file the instance has replicated, so a backup that carried them would put every file there again each time. A file that has not been replicated yet leaves the backup incomplete until its copy is made (`instance/backup-health-incomplete`).

**Tests:** `compliance/backups.test.ts › puts one manifest in the prefix's backups folder for its instance, named for its created_at, and parts named for their bytes that together hold what an archive export with state any and files false holds for a key that reaches everything`.

### `instance/backup-lost-files-named`

When the server takes a backup, the server MUST name as `lost` in its `files.ndjson.gz` each file the backup names of which no attached store gives the bytes whole.

**Reason:** a restore then tells a file that was gone before the backup from one taken out of the backup folder after it. Where `backup_path` is set the server learns it as it copies each file to the folder; for the object store, from each store's answer for the copies the copy record names.

**Tests:** `compliance/backup-folder.test.ts › puts a backup past a file no store can give, names it lost and in health, and a restore goes ahead without it`, `compliance/backup-faults.test.ts › puts the backup, names the file lost and in health, and clears health with the next backup that loses none`.

### `instance/backup-lost-files-put`

If a file a backup names is one no attached store gives the bytes of whole, then the server MUST still put the backup.

**Reason:** one lost file stops no backup of every item, edge and setting.

**Tests:** `compliance/backup-folder.test.ts › puts a backup past a file no store can give, names it lost and in health, and a restore goes ahead without it`, `compliance/backup-faults.test.ts › puts the backup, names the file lost and in health, and clears health with the next backup that loses none`.

### `instance/backup-lost-files-answered`

When a caller holding `backups.manage` sends `POST /backups`, the server MUST answer in `blobs_lost` the hash of each file the backup it put names as `lost`.

**Tests:** `compliance/backup-folder.test.ts › puts a backup past a file no store can give, names it lost and in health, and a restore goes ahead without it`, `compliance/backup-faults.test.ts › puts the backup, names the file lost and in health, and clears health with the next backup that loses none`.

### `instance/backup-line-cap`

If an item, an earlier version of an item or an edge a backup would hold takes more than 67108864 bytes on its archive line, then the server MUST answer `POST /backups` with `409 export_entry_unrestorable`, with `details.entry` naming the item or edge, without putting the backup.

**Reason:** a restore reads no line longer (`archive/restore-text-cap`), so such a backup could never be restored, and an owner told at the time can correct the item while the earlier backups still stand.

**Tests:** `compliance/archive-line-cap.test.ts › refuses an export and a backup whose item line is past the limit, naming the item`.

### `instance/backup-refused-advice`

When `POST /backups` answers `409 export_entry_unrestorable`, the server MUST give the `message` and `details` with which `GET /export?format=archive` refuses the same entry.

**Tests:** `compliance/export-refused-advice.test.ts › gives the same advice for a backup, in its answer and in the concerns`.

### `instance/attention-backup-refused`

When the last backup run failed because a restore would refuse or skip an item or an edge, the server MUST give in the `description` of a concern of `GET /attention` the `message` with which `GET /export?format=archive` refuses the same entry.

**Reason:** nobody reads the answer of a scheduled backup, so the concern is where its owner learns what lets the next one through.

**Tests:** `compliance/export-refused-advice.test.ts › gives the same advice for a backup, in its answer and in the concerns`.

### `instance/backup-answer-waiting`

When a caller holding `backups.manage` sends `POST /backups`, the server MUST answer in `blobs_waiting` how many files the backup it put names of which the copy record holds no copy in the destination.

**Reason:** the object store takes a file's copy when replication reaches it, which can be after the backup that names it. The server reads the copy record and asks the destination about no file on a backup; `blob-integrity` strikes a copy it finds missing or altered (`stores/integrity-strikes`), and from then the file waits again.

**Tests:** `compliance/backups.test.ts › calls the newest backup incomplete in its answer, health and attention while the object store lacks files it names, refuses a restore from it, and clears once replication copies them`.

### `instance/backup-part-stored-once`

Where `object_store_bucket` or `backup_path` is set, when the server takes a backup, the server MUST NOT store a part that the destination already holds under its name with the bytes whose SHA-256 that name gives, unless the object store keeps that part archived under `instance/backup-part-in-archive`.

**Reason:** a backup then costs what changed since the last one, not the whole instance. The server takes a part as held while the destination lists it as it was when the server stored or last hashed it: an object store by its ETag, unless it keeps the part archived (`instance/backup-part-in-archive`), and a backup folder by the file's size, modified time, inode and, where the file system records one, birth time. It reads and hashes any other part but an archived one, so a part written since is checked byte for byte.

**Tests:** `compliance/backup-parts.test.ts › stores none of the parts of a backup that holds what the last one held, and not the rows of a large table that did not change, and answers what it sent`.

### `instance/backup-unchanged-parts`

When the server takes a backup that holds the same lines as the last backup it put, the server MUST store none of the backup's parts that the destination holds under their names with the bytes whose SHA-256 those names give, except a part the object store keeps archived under `instance/backup-part-in-archive`.

**Reason:** a backup asked for when nothing has changed costs one manifest, and a part lost or altered in the destination since is stored again (`instance/backup-part-stored-again`).

**Tests:** `compliance/backup-parts.test.ts › stores none of the parts of a backup that holds what the last one held, and not the rows of a large table that did not change, and answers what it sent`, `› stores again a part missing from its instance's parts folder or altered there, sends only those parts, and both backups then restore`.

### `instance/backup-large-table-once`

When the server takes a backup, the server MUST NOT store again the rows of a table whose rows' values take 4194304 bytes or more and have not changed since the last backup it put.

**Reason:** a large table that is not being written to is not stored again because another table changed.

**Tests:** `compliance/backup-parts.test.ts › stores none of the parts of a backup that holds what the last one held, and not the rows of a large table that did not change, and answers what it sent`.

### `instance/backup-answer-sent`

When a caller holding `backups.manage` sends `POST /backups`, the server MUST answer in `sent_bytes` how many bytes of parts the backup stored that the destination did not already hold under their names with the bytes whose SHA-256 those names give, or kept archived under `instance/backup-part-in-archive`.

**Tests:** `compliance/backup-parts.test.ts › stores none of the parts of a backup that holds what the last one held, and not the rows of a large table that did not change, and answers what it sent`, `› stores again a part missing from its instance's parts folder or altered there, sends only those parts, and both backups then restore`.

### `instance/backup-part-stored-again`

Where `object_store_bucket` or `backup_path` is set, if a backup the server takes names a part that `<root>/backup-parts/<instance id>/` lacks, or holds with bytes other than those whose SHA-256 its name gives and lists with another ETag, or in a backup folder another size, modified time, inode or birth time, than it had when the server last stored or hashed that part, or holds in a backup folder that answers but cannot give that part's bytes, or holds in an object store whose answer to the read of it is the error code `InvalidObjectState`, where `<root>` is `<object_store_prefix>` or `<backup_path>`, then the server MUST store that part there again.

**Reason:** each backup restores whole, not only the first one that named a part. A write through the store gives an object another ETag, and a write through the file system gives a file another modified time. An object store that changes an object's bytes and keeps its ETag breaks its own promise of durability, and the server finds that change only when a restore reads the part (`instance/backup-restore-parts-checked`). A disk can change a file's bytes and keep all four, which `instance/backup-folder-part-rehashed` bounds. A part whose read fails on a bad sector or a permission does not fail the backup: the server counts it as damaged and stores it again where the backup names it.

**Tests:** `compliance/backup-parts.test.ts › stores again a part missing from its instance's parts folder or altered there, sends only those parts, and both backups then restore`, `› hashes a due folder part only an older backup names while a manifest does not read, and counts a part it cannot read as damaged, storing it again where a backup names it`.

### `instance/backup-part-archived`

Where `object_store_bucket` is set, if the object store answers the read the server makes of a part under `<object_store_prefix>/backup-parts/<instance id>/` while it takes a backup with the error code `InvalidObjectState`, then the server MUST complete the backup.

**Reason:** the code names the one object, which an object store has moved to an archived storage class, and not the store, which answers every other request. A backup run that failed on it would fail every run and never store the part again. No other code is taken this way (`instance/backup-part-read-fails`).

**Tests:** `compliance/backup-part-reads.test.ts › completes the backup where the read answers InvalidObjectState, stores again the part the backup names, and says in health and attention that a part is damaged`.

### `instance/backup-part-read-fails`

Where `object_store_bucket` is set, if the object store answers the read the server makes of a part under `<object_store_prefix>/backup-parts/<instance id>/` while it takes a backup with any error but `InvalidObjectState` or a missing object, or does not answer in time, then the server MUST answer `POST /backups` with `503 blob_store_unavailable`.

**Reason:** a refused credential, throttling, a network fault or a code the server does not know says the store cannot be used, not that the part is bad, so the run fails as the destination's error.

**Tests:** `compliance/backup-part-reads.test.ts › answers 503 blob_store_unavailable and counts no part damaged where the read answers AccessDenied or SlowDown or does not answer, and backs up once it answers`.

### `instance/backup-part-read-damage-none`

Where `object_store_bucket` is set, if the object store answers the read the server makes of a part under `<object_store_prefix>/backup-parts/<instance id>/` while it takes a backup with any error but `InvalidObjectState` or a missing object, or does not answer in time, then the server MUST NOT count the part as damaged.

**Reason:** a part counted damaged on a refused credential would be stored again and reported to the owner as damage that the store's own fault caused.

**Tests:** `compliance/backup-part-reads.test.ts › answers 503 blob_store_unavailable and counts no part damaged where the read answers AccessDenied or SlowDown or does not answer, and backs up once it answers`.

### `instance/backup-part-in-archive`

Where `object_store_bucket` is set, if a backup the server takes names a part under `<object_store_prefix>/backup-parts/<instance id>/` that the object store keeps archived, listing it in the storage class `GLACIER` or `DEEP_ARCHIVE`, or listing it in `INTELLIGENT_TIERING` and answering a `HEAD` of it with `x-amz-archive-status`, then the server MUST store that part there again.

**Reason:** no read of an archived object answers until the owner restores it, so a restore of a backup that names one is refused, and moving an object to another class keeps its ETag. A temporarily restored object keeps its class and counts as archived, since the restored copy goes again.

**Tests:** `compliance/backup-part-reads.test.ts › stores again the part listed as DEEP_ARCHIVE that it names, reads neither it nor the one listed as GLACIER, and counts that one damaged in health and attention`, `› takes a part in Intelligent-Tiering as held until its HEAD answers an archive tier, and a part in a class that reads at once or in one it does not know as held`.

### `instance/backup-part-in-archive-unread`

Where `object_store_bucket` is set, when the server takes a backup, the server MUST NOT read the bytes of a part that the object store keeps archived under `instance/backup-part-in-archive`.

**Reason:** the listing, or a `HEAD`, already says that no read would answer, and a store bills what is read.

**Tests:** `compliance/backup-part-reads.test.ts › stores again the part listed as DEEP_ARCHIVE that it names, reads neither it nor the one listed as GLACIER, and counts that one damaged in health and attention`, `› takes a part in Intelligent-Tiering as held until its HEAD answers an archive tier, and a part in a class that reads at once or in one it does not know as held`.

### `instance/backup-part-class-read-at-once`

Where `object_store_bucket` is set, if the object store lists a part in any storage class but `GLACIER`, `DEEP_ARCHIVE` or `INTELLIGENT_TIERING`, or in none, then the server MUST NOT store that part again because of its class.

**Reason:** `STANDARD`, `STANDARD_IA`, `ONEZONE_IA` and `GLACIER_IR` read at once, many S3-compatible stores name no class or their own, and a read of a part that is archived after all answers so (`instance/backup-part-archived`).

**Tests:** `compliance/backup-part-reads.test.ts › takes a part in Intelligent-Tiering as held until its HEAD answers an archive tier, and a part in a class that reads at once or in one it does not know as held`.

### `instance/backup-part-head-fails`

Where `object_store_bucket` is set, if the object store answers the `HEAD` the server makes of a part that a backup it takes names, listed in `INTELLIGENT_TIERING`, with any error but a missing object, or does not answer in time, then the server MUST answer `POST /backups` with `503 blob_store_unavailable`.

**Reason:** the server cannot tell whether that part reads, so it neither claims a backup that restores nor stores the part as damaged.

**Tests:** `compliance/backup-part-reads.test.ts › answers 503 blob_store_unavailable and counts no part damaged where the HEAD of an Intelligent-Tiering part is refused or does not answer, and backs up once it answers`.

### `instance/backup-part-head-damage-none`

Where `object_store_bucket` is set, if the object store answers the `HEAD` the server makes of a part listed in `INTELLIGENT_TIERING` with any error but a missing object, or does not answer in time, then the server MUST NOT count the part as damaged.

**Reason:** the failure is the store's, as in `instance/backup-part-read-damage-none`.

**Tests:** `compliance/backup-part-reads.test.ts › answers 503 blob_store_unavailable and counts no part damaged where the HEAD of an Intelligent-Tiering part is refused or does not answer, and backs up once it answers`.

### `instance/backup-folder-part-rehashed`

Where `backup_path` is set, when the server takes a backup, the server MUST read and hash the parts in `<backup_path>/backup-parts/<instance id>/` that it last stored or hashed 7 days or more before, oldest first, until their listed sizes reach 536870912 bytes, and always the oldest one, but for a part that backup's clean-up finds no backup names.

**Reason:** a disk can change a file's bytes and keep its size, modified time, inode and birth time, by decay or by a write in place that sets the time back, and `instance/backup-part-stored-again` does not see that change. The server finds such a change at the first backup 7 days or more after the part's last hash, or once it has read the parts due before it, whichever backups name the part and whether or not every backup's manifest reads. A backup runs only when something changed or the owner asks for one. An object store checks its own objects, and reading them again would be billed.

**Tests:** `compliance/backup-parts.test.ts › takes a folder part as held while its size, modified time, inode and birth time are unchanged, and hashes it again once 7 days have passed since its last hash`, `› hashes a due folder part only an older backup names while a manifest does not read, and counts a part it cannot read as damaged, storing it again where a backup names it`.

### `instance/backup-keeps-files`

While the server has recorded a backup it put in the object store or the backup folder, and has neither thinned that backup nor, while a later backup was recorded, found it missing from three or more consecutive listings of the store, the last of which lists backups of its own such that thinning them together with that backup would delete that backup, the server MUST NOT purge a file that backup names.

**Reason:** Backups contain no file bytes and outlive the orphan grace. The server knows a backup only by its record and the store's listings, and one listing can leave out an object the store holds. So the server takes a backup to be gone only once several listings in a row have left it out and thinning would delete it anyway, and a listing that shows it again starts the count over. Being missing never lets go of a backup that thinning keeps, however the clock has moved. Thinning is judged on the listed backups and that one backup, so another backup the listings leave out cannot push it out of the days thinning keeps.

**Tests:** `compliance/backup-files.test.ts › keeps a file a retained backup names once nothing else names it, across a restart, so a fresh server on the bucket restores it whole`.

### `instance/backup-no-credentials`

When the server takes a backup, the server MUST NOT put in it a key, an app's token, the owner's password or passkeys, the contents of `marfa.secrets`, or the object store's credentials.

**Reason:** a backup that leaked from the bucket gives nobody access to the instance or to the bucket.

**Tests:** `compliance/backups.test.ts › holds no key, token, password, secret or object store credential`.

### `instance/backup-whole`

Where `object_store_bucket` is set, if a backup run fails, or the process ends, before the object store has taken the backup's manifest, then the server MUST NOT leave an object under `<object_store_prefix>/backups/` that names that backup.

**Reason:** the manifest is the last object a backup puts. A part larger than one upload part goes up as a multipart upload, which no listing or read sees until it completes; an upload the process left unfinished still holds its pieces in the bucket until a lifecycle rule or the store's own clean-up removes them.

**Tests:** `compliance/backup-faults.test.ts › leaves no object and no spool when killed while putting a backup larger than one part`.

### `instance/backup-slow-store`

When the object store takes a backup's bytes more slowly than the 30 seconds a client download may stall, the server MUST still put the whole backup.

**Reason:** the 30 seconds bounds a client that stopped reading. A backup's put has a deadline of its own that allows for a slow uplink.

**Tests:** `compliance/backup-faults.test.ts › puts a backup whole when the object store takes it more slowly than a client download may stall`.

### `instance/backup-spool-gone`

When the server starts after a process that ended during a backup, the server MUST hold none of that backup's spool on its disk.

**Tests:** `compliance/backup-faults.test.ts › leaves no object and no spool when killed while putting a backup larger than one part`.

### `instance/backup-interval`

Where `object_store_bucket` or `backup_path` is set and `backup_interval_seconds` is above 0, the server MUST run a backup once that interval has passed since the last run ended.

**Tests:** `compliance/backups.test.ts › backs up on its interval with no request`.

### `instance/backup-off`

Where `backup_interval_seconds` is 0, the server MUST NOT run a backup that no request asked for.

**Tests:** `compliance/backups.test.ts › takes no scheduled backup while backup_interval_seconds is 0, and leaves backup out of the housekeeping listing`.

### `instance/backup-unchanged`

When a scheduled backup run finds that nothing a backup holds has changed since the last backup the server put, and that no backup run since has failed to put one, if no attached store gives whole the bytes of any file that backup names as `lost`, then the server MUST NOT put another.

**Reason:** a backup costs a read of the whole database, and an instance that is not being written to has nothing new to keep. A backup put without a file no store can give holds everything the server has, so putting it again would add nothing. A copy on a disk that answers at the file's size gives the bytes whole only if they hash to its name, so the server reads such a copy before it counts the file back. An object store's copy is taken as it is for a backup, by its size and the store that wrote it, so the server does not read it.

**Tests:** `compliance/backups.test.ts › skips a scheduled run when nothing changed, counts a settings change as a change, and puts one when asked`, `› counts a connector's setting set and cleared, and a mapping rewrite asked for and cleared, as changes a scheduled backup takes`, `compliance/backup-faults.test.ts › puts none while nothing changed, across a restart, health still naming the file, and puts one when asked and once the file's bytes are back`, `› puts one after a write, and once the file is removed, and tries again after a run that failed to put one`, `compliance/backup-folder.test.ts › takes no scheduled backup while the only copy of a lost file is altered to the same size, and takes one once its bytes are whole`.

### `instance/backup-lost-file-back`

When a scheduled backup run finds that an attached store gives whole the bytes of a file the last backup the server put names as `lost`, the server MUST put a backup.

**Reason:** the same bytes uploaded again change nothing a backup counts as a change, so the file would otherwise stay out of every backup until something else was written.

**Tests:** `compliance/backup-faults.test.ts › puts none while nothing changed, across a restart, health still naming the file, and puts one when asked and once the file's bytes are back`.

### `instance/backup-setting-change`

The server MUST count a change to a stored setting as a change a backup holds.

**Tests:** `compliance/backups.test.ts › skips a scheduled run when nothing changed, counts a settings change as a change, and puts one when asked`.

### `instance/backup-app-vendor-change`

The server MUST count giving a vendor to an app, or a vendor coming to be held, as a change a backup holds.

**Reason:** a backup carries who holds each vendor (`archive/archive-app-vendors`), so a restore from an older one would give a vendor back to the app that held it before.

**Tests:** `compliance/backups.test.ts › counts giving a vendor to an app as a change a scheduled backup takes`.

### `instance/backup-run-now`

When a caller holding `backups.manage` sends `POST /backups`, the server MUST put a backup, whether or not anything has changed since the last.

**Tests:** `compliance/backups.test.ts › skips a scheduled run when nothing changed, counts a settings change as a change, and puts one when asked`.

### `instance/backup-asker-gone-early`

If the key that sent `POST /backups` is revoked before the backup sends its first part, then the server MUST answer `401 unauthorized` and put no backup.

**Tests:** `compliance/owner-tasks.test.ts › puts no backup for a key revoked before the backup's upload begins`.

### `instance/backup-asker-gone-late`

If the key that sent `POST /backups` is revoked while the backup is put, then the server MUST answer `401 unauthorized`.

**Tests:** `compliance/owner-tasks.test.ts › records no backup for a key revoked while its backup uploads`.

### `instance/backup-asker-gone-late-unlisted`

If the key that sent `POST /backups` is revoked while the backup is put, then the server MUST NOT list that backup in `GET /backups`, either when it answers or after a later backup run.

**Reason:** a backup put for a caller whose access ended is not one the owner can count on or restore from, so the server deletes what it wrote of it rather than keep it.

**Tests:** `compliance/owner-tasks.test.ts › records no backup for a key revoked while its backup uploads`.

### `instance/backup-asker-gone-late-unrecorded`

If the key that sent `POST /backups` is revoked while the backup is put, then the server MUST leave `backups.last_backup` of `GET /health` as it was.

**Tests:** `compliance/owner-tasks.test.ts › records no backup for a key revoked while its backup uploads`.

### `instance/backup-asker-gone-store-failed`

If the key that sent `POST /backups` is revoked while the backup is put and the object store or the backup folder does not take the backup, then the server MUST count the failed run in `backups.failures` of `GET /health`.

**Tests:** `compliance/owner-tasks.test.ts › counts the failed run when the backup folder fails a backup whose key was revoked while it uploads`.

### `instance/backup-one-at-a-time`

While a backup run is under way, when a caller holding `backups.manage` sends `POST /backups`, the server MUST answer `409 housekeeping_job_running` and start no second run.

**Tests:** `compliance/backup-faults.test.ts › runs one backup at a time, answering a second ask with 409 housekeeping_job_running`.

### `instance/backup-unreachable`

If the object store or the backup folder does not take a backup, so that the run puts none, then the server MUST count the failed run and run again at the next interval.

**Reason:** the run again puts a backup whether or not anything changed. A run that put a backup without a lost file is not such a failure (`instance/backup-unchanged`).

**Tests:** `compliance/backup-faults.test.ts › counts a backup the object store cannot take, shows it in health, and clears it with the next backup that is put`, `› runs the next scheduled backup after a failed one when nothing has changed since the last backup put`, `› puts one after a write, and once the file is removed, and tries again after a run that failed to put one`, `compliance/backup-folder.test.ts › counts a run while the folder is gone as failed, makes no folder, and puts the next backup once it is back`.

### `instance/backup-health-failing`

While the last backup run failed, the server MUST answer `GET /health` with `backups.status` `failing` and an overall `status` no better than `degraded`.

**Reason:** a backup that stops working is the failure an owner learns of only when they need the backup. A backup run by hand that failed is failing while scheduled backups are turned off too.

**Tests:** `compliance/backup-faults.test.ts › counts a backup the object store cannot take, shows it in health, and clears it with the next backup that is put`, `compliance/backup-folder.test.ts › counts a run while the folder is gone as failed, makes no folder, and puts the next backup once it is back`, `› says a backup run by hand that failed as failing in health while scheduled backups are turned off, and off once one is put`.

### `instance/backup-health-lost`

While the last backup run put a backup that names a file as `lost`, the server MUST answer `GET /health` with `backups.status` `failing`.

**Reason:** a lost file is a failure the owner learns of at once, and the run counts among `backups.failures`. A scheduled run that puts nothing under `instance/backup-unchanged` leaves it said.

**Tests:** `compliance/backup-folder.test.ts › puts a backup past a file no store can give, names it lost and in health, and a restore goes ahead without it`, `compliance/backup-faults.test.ts › puts the backup, names the file lost and in health, and clears health with the next backup that loses none`.

### `instance/backup-health-lost-named`

While the last backup run put a backup that names files as `lost`, when a request authorized by `instance.read` or local authority sends `GET /health`, the server MUST name the first ten of those files in `backups.last_error`.

**Tests:** `compliance/backup-folder.test.ts › puts a backup past a file no store can give, names it lost and in health, and a restore goes ahead without it`, `compliance/backup-faults.test.ts › puts the backup, names the file lost and in health, and clears health with the next backup that loses none`.

### `instance/backup-health-incomplete`

Where `backup_interval_seconds` is above 0, while the copy record holds no copy in the destination of a file the last backup put names, the last backup run did not fail, the destination takes the copies that wait for it and `instance/backup-health-parts-damaged` does not hold, the server MUST answer `GET /health` with `backups.status` `incomplete`.

**Reason:** a backup is complete once the copy record holds a copy in its destination of every file it names, so a fresh instance can restore them. The server reads the copy record and asks the destination about no file on a backup; `blob-integrity` strikes a copy it finds missing or altered (`stores/integrity-strikes`), and from then the file waits again. Replication copies the files without the owner, so the overall `status` stays as it was.

**Tests:** `compliance/backups.test.ts › calls the newest backup incomplete in its answer, health and attention while the object store lacks files it names, refuses a restore from it, and clears once replication copies them`, `› calls the newest backup incomplete again once blob-integrity finds a copy of a file it names gone from the object store, until replication copies the file again`, `› calls the backups failing, not incomplete, in health and attention while files wait for their copy and a part an older backup names is damaged`.

### `instance/backup-health-parts-damaged`

Where `object_store_bucket` or `backup_path` is set, while a part under `<root>/backup-parts/<instance id>/`, where `<root>` is `<object_store_prefix>` or `<backup_path>`, that the server found holding bytes other than those whose SHA-256 its name gives, or in a backup folder that answers could not read, or in an object store whose answer to the read of it is the error code `InvalidObjectState`, or that the object store kept archived under `instance/backup-part-in-archive`, is named by a backup it keeps, and the server has neither stored that part again nor found it whole since, the server MUST answer `GET /health` with `backups.status` `failing` and an overall `status` no better than `degraded`.

**Reason:** a restore of a backup that names such a part is refused. The server finds a part damaged when a restore of one of its own backups reads it, and when a backup checks each part a backup it keeps names, as `instance/backup-part-stored-again`, `instance/backup-part-in-archive` and `instance/backup-folder-part-rehashed` say. An instance nothing changes in takes no scheduled backup (`instance/backup-unchanged`), so a part archived meanwhile is found by the next backup that runs.

**Tests:** `compliance/backup-parts.test.ts › says in health and attention that a part is damaged once a restore of its own backup finds it altered, until a backup stores the part again`, `› hashes a due folder part only an older backup names while a manifest does not read, and counts a part it cannot read as damaged, storing it again where a backup names it`, `compliance/backup-part-reads.test.ts › stores again the part listed as DEEP_ARCHIVE that it names, reads neither it nor the one listed as GLACIER, and counts that one damaged in health and attention`.

### `instance/backup-health-damaged-count`

Where `object_store_bucket` or `backup_path` is set, when a request authorized by `instance.read` or local authority sends `GET /health`, the server MUST answer `backups.damaged_parts` with how many parts `instance/backup-health-parts-damaged` holds for, or `null` when the count could not be read.

**Tests:** `compliance/backup-parts.test.ts › says in health and attention that a part is damaged once a restore of its own backup finds it altered, until a backup stores the part again`.

### `instance/backup-prune-archived-checks-parts`

Where `object_store_bucket` is set, when a backup's clean-up of parts reads a manifest under `<object_store_prefix>/backups/<instance id>/` that the object store answers with the error code `InvalidObjectState` or with any other refusal of that one object, or that is not a manifest, the server MUST check each part that the manifests it reads name.

**Reason:** a manifest that cannot be read, as an archived one cannot until the owner restores it, says nothing about the parts the other backups name, which are no less at risk. A store that does not answer at all ends the clean-up. Checking them finds a damaged part before a restore does (`instance/backup-health-parts-damaged`).

**Tests:** `compliance/backup-archived.test.ts › checks the parts the readable backups name while a manifest is archived, deletes no part, and names the archived backup in health and attention until it reads again`.

### `instance/backup-prune-archived-keeps-parts`

Where `object_store_bucket` is set, while the object store answers the read of a manifest under `<object_store_prefix>/backups/<instance id>/` with the error code `InvalidObjectState` or with any other refusal of that one object, or the manifest is not one, the server MUST NOT delete any part under `<object_store_prefix>/backup-parts/<instance id>/`.

**Reason:** the manifest may name a part no readable manifest names.

**Tests:** `compliance/backup-archived.test.ts › checks the parts the readable backups name while a manifest is archived, deletes no part, and names the archived backup in health and attention until it reads again`.

### `instance/backup-health-archived-backups`

Where `object_store_bucket` is set, when a request authorized by `instance.read` or local authority sends `GET /health`, the server MUST answer `backups.archived_backups` with the name of each backup whose manifest the last clean-up of parts found archived under `instance/backup-prune-archived-keeps-parts`.

**Reason:** no part is deleted while a manifest cannot be read, so the owner must know which backup to restore in the object store.

**Tests:** `compliance/backup-archived.test.ts › checks the parts the readable backups name while a manifest is archived, deletes no part, and names the archived backup in health and attention until it reads again`.

### `instance/backup-health-archived-files`

Where `object_store_bucket` is set, when a request authorized by `instance.read` or local authority sends `GET /health`, the server MUST answer `backups.archived_files` with how many file copies in the object store the last check found archived under `stores/integrity-archived-kept`.

**Reason:** a restore of a backup that names such a file is refused (`instance/backup-restore-archived-file`).

**Tests:** `compliance/backup-archived.test.ts › reports a file copy it keeps archived in health and attention without striking it, refuses a restore that needs it and says it is archived, and counts it intact once it reads at once`.

### `instance/backup-attention-archived-backups`

Where `object_store_bucket` is set, while `backups.archived_backups` names a backup, the server MUST list an attention entry of kind `backup` with the reference `manifests_archived`.

**Reason:** the owner finds what needs restoring in the object store from the list of what needs attention.

**Tests:** `compliance/backup-archived.test.ts › checks the parts the readable backups name while a manifest is archived, deletes no part, and names the archived backup in health and attention until it reads again`.

### `instance/backup-health-archived-files-failing`

Where `object_store_bucket` is set, while `backups.archived_files` is above 0, the server MUST answer `GET /health` with `backups.status` `failing`.

**Reason:** a restore of a backup that names such a file is refused (`instance/backup-restore-archived-file`), as it is for a damaged part (`instance/backup-health-parts-damaged`).

**Tests:** `compliance/backup-archived.test.ts › reports a file copy it keeps archived in health and attention without striking it, refuses a restore that needs it and says it is archived, and counts it intact once it reads at once`.

### `instance/backup-attention-archived-files`

Where `object_store_bucket` is set, while `backups.archived_files` is above 0, the server MUST list an attention entry of kind `backup` with the reference `files_archived`.

**Reason:** the owner finds what needs restoring in the object store from the list of what needs attention.

**Tests:** `compliance/backup-archived.test.ts › reports a file copy it keeps archived in health and attention without striking it, refuses a restore that needs it and says it is archived, and counts it intact once it reads at once`.

### `instance/backup-restore-archived-file`

Where `object_store_bucket` is set, when a restore of a backup names a file whose only copies in the object store are archived, the server MUST refuse the restore with 409 `backup_files_missing`, name the file in `details.archived_blobs`, and say in the message that it is archived and must be restored in the object store first.

**Reason:** the answer 503 `blob_store_unavailable` would say the store did not answer, when it did.

**Tests:** `compliance/backup-archived.test.ts › reports a file copy it keeps archived in health and attention without striking it, refuses a restore that needs it and says it is archived, and counts it intact once it reads at once`.

### `instance/backup-health-files-waiting`

Where `object_store_bucket` or `backup_path` is set, when a request authorized by `instance.read` or local authority sends `GET /health`, the server MUST answer `backups.last_backup_files_waiting` with how many files the last backup put names of which the copy record holds no copy in the destination, or `null` when no backup was put or the count could not be read.

**Tests:** `compliance/backups.test.ts › calls the newest backup incomplete in its answer, health and attention while the object store lacks files it names, refuses a restore from it, and clears once replication copies them`.

### `instance/backup-health-detail`

When a request authorized by `instance.read` or local authority sends `GET /health`, the server MUST include in `backups` the last backup put, how many runs in a row have failed, and the last failure.

**Tests:** `compliance/backup-faults.test.ts › counts a backup the object store cannot take, shows it in health, and clears it with the next backup that is put`.

### `instance/backup-health-destination`

Where `object_store_bucket` or `backup_path` is set or its stored value does not read, when a request authorized by `instance.read` or local authority sends `GET /health`, the server MUST answer `backups.destination` as `bucket` or `folder`, for that setting.

**Tests:** `compliance/backup-faults.test.ts › counts a backup the object store cannot take, shows it in health, and clears it with the next backup that is put`, `compliance/backup-folder.test.ts › says in health that backups go to a folder`, `compliance/destination-settings.test.ts › starts, attaches no object store, purges nothing and names the setting without its value while a stored object store setting does not read, and takes the store once it is set again`, `› starts over a missing or empty blob folder while a stored backup_path does not read, leaves the folder and its store alone, and serves the files once the folder returns`.

### `instance/backup-health-off`

Where neither `object_store_bucket` nor `backup_path` is set, the server MUST answer `GET /health` with `backups.status` `off` and `backups.reason` `no_backup_destination`.

**Tests:** `compliance/backups.test.ts › says in health that backups are off on an instance with nowhere to put them, and answers 409 no_backup_destination at each door`.

### `instance/backup-health-turned-off`

Where a destination is set and `backup_interval_seconds` is 0, while a backup folder or an object store is in use as the destination and `instance/object-store-refused-unusable` does not hold, the server MUST answer `GET /health` with `backups.reason` `turned_off`.

**Reason:** the reason stays while a failure or a damaged part makes `backups.status` `failing`, so an owner reads both. While no destination is in use, or the address rules refuse the one in use, the reason is `destination_unusable` wherever the server can say why, or `destination_opening` (`instance/backup-health-opening`, `instance/backup-health-unusable`, `instance/backup-folder-missing-unusable`, `instance/object-store-private-unusable`, `instance/object-store-refused-unusable`), since that is what the owner must fix first.

**Tests:** `compliance/backups.test.ts › takes no scheduled backup while backup_interval_seconds is 0, and leaves backup out of the housekeeping listing`, `compliance/backup-folder.test.ts › says a backup run by hand that failed as failing in health while scheduled backups are turned off, and off once one is put`, `› says a backup folder that takes no copies as failing in health while scheduled backups are turned off, and off once it takes them`, `compliance/store-address-refused.test.ts › keeps an object store it attached before attached while the address rules refuse it, says why in health, attention and the store list, purges nothing, and uses the store again once its host is public`.

### `instance/backup-health-turned-off-status`

Where a destination is set and `backup_interval_seconds` is 0, while the last backup run did not fail, the destination takes the copies that wait for it and `instance/backup-health-parts-damaged` does not hold, the server MUST answer `GET /health` with `backups.status` `off`.

**Tests:** `compliance/backups.test.ts › takes no scheduled backup while backup_interval_seconds is 0, and leaves backup out of the housekeeping listing`, `compliance/backup-folder.test.ts › says a backup run by hand that failed as failing in health while scheduled backups are turned off, and off once one is put`, `› says a backup folder that takes no copies as failing in health while scheduled backups are turned off, and off once it takes them`.

### `instance/backup-health-store-failing`

While the object store or the backup folder does not take the copies that wait for it, the server MUST answer `GET /health` with `backups.status` `failing` and an overall `status` no better than `degraded`, whether or not `backup_interval_seconds` is 0.

**Reason:** a store that stops answering is the failure an owner learns of only when the next backup fails or a restore needs the files, and an interval of 0 does not stop files waiting for their second copy.

**Tests:** `compliance/blob-store-silent.test.ts › answers health within its deadline, names the store and the files that wait, and clears once the store answers and replication has caught up`, `compliance/backup-folder.test.ts › says at once in health and attention that the folder's disk is not there, with the files that wait, and clears once it is back and replication has caught up`, `› says a backup folder that takes no copies as failing in health while scheduled backups are turned off, and off once it takes them`.

### `instance/backup-health-store-named`

While the object store or the backup folder does not take the copies that wait for it, when a request authorized by `instance.read` or local authority sends `GET /health`, the server MUST answer `backups.store_error` with the reason as text.

**Tests:** `compliance/blob-store-silent.test.ts › answers health within its deadline, names the store and the files that wait, and clears once the store answers and replication has caught up`, `compliance/backup-folder.test.ts › says at once in health and attention that the folder's disk is not there, with the files that wait, and clears once it is back and replication has caught up`.

### `instance/backup-health-copies-waiting`

Where `object_store_bucket` or `backup_path` is set, when a request authorized by `instance.read` or local authority sends `GET /health`, the server MUST answer `backups.copies_waiting` with the number of files that waited for their copy in the destination when `blob-replicate` last ran.

**Tests:** `compliance/blob-store-silent.test.ts › answers health within its deadline, names the store and the files that wait, and clears once the store answers and replication has caught up`, `compliance/backup-folder.test.ts › says nothing in health or attention while the folder answers and no file waits for its copy`.

### `instance/backup-health-folder-disk`

While the disk of the backup folder is not there, the server MUST answer `GET /health` with `backups.status` `failing` without waiting for a backup run or a run of `blob-replicate`.

**Reason:** a disk that was unplugged or did not mount is the commonest way a folder backup stops, and the owner should hear of it when they look, not at the next run.

**Tests:** `compliance/backup-folder.test.ts › says at once in health and attention that the folder's disk is not there, with the files that wait, and clears once it is back and replication has caught up`.

### `instance/backup-health-store-answers-in-time`

While an attached store leaves the questions of `blob-replicate` unanswered, the server MUST answer `GET /health` within three seconds.

**Reason:** health reads what the last run found and never asks the object store itself, so a store that hangs cannot make the report that names it hang too.

**Tests:** `compliance/blob-store-silent.test.ts › answers health within its deadline, names the store and the files that wait, and clears once the store answers and replication has caught up`.

### `instance/backup-health-folder-held`

While another Marfa server holds the lock of the backup folder's files area and this server's adopt claim waits there to become the area's marker, the server MUST answer `GET /health` with a `backups.store_error` that says another Marfa server has the folder open.

**Reason:** the folder is there, so a `backups.store_error` that says it is not there sends the owner looking for a missing disk, when the fault is a second server on the same folder (`instance/attention-backup-folder-held`).

**Tests:** `compliance/backup-folder.test.ts › says in health and attention that another server holds the folder, not that it is not there, while an adopt's claim waits on its lock, and clears once that server lets go`.

### `instance/backup-health-folder-answers-in-time`

While a look at the backup folder's disk does not answer, the server MUST answer `GET /health` within three seconds with `backups.status` `failing` and, except where `instance/backup-health-folder-access-said` gives the reason, a `backups.store_error` that says the folder did not answer in time.

**Reason:** a mount that hangs holds the look for as long as it likes, and the report that names it must not hang with it.

**Tests:** `compliance/backup-folder.test.ts › answers health within three seconds and says the folder is not answering while a look at its mount hangs`, `› says that a folder macOS allowed does not answer in time, not that macOS may be asking, while it is slow to open`, `› says that macOS refused a backup folder in use, and that one which stops answering is slow`.

### `instance/backup-health-folder-access`

Where `backup_path` is set, when a request authorized by `instance.read` or local authority sends `GET /health`, the server MUST answer `backups.folder_access` as `asking` while the first open of the backup folder since the server started has not returned and the folder is where macOS asks before a program may use it, `refused` while macOS refuses the server's access to it, and `null` otherwise.

**Reason:** no program can read that macOS is asking, only that an open waits. Once one has returned, macOS has answered, so an open that waits after it waits for the disk.

**Tests:** `compliance/backup-folder.test.ts › says that macOS may be asking about the backup folder, then that it refused it, and takes the folder by itself once it is allowed`, `› says that macOS refused a backup folder in use, and that one which stops answering is slow`, `› says that a folder macOS allowed does not answer in time, not that macOS may be asking, while it is slow to open`, `› answers a write of backup_path with a folder macOS is asking about, and says so in health`.

### `instance/backup-health-folder-access-said`

While `backups.folder_access` is `asking` or `refused`, when a request authorized by `instance.read` or local authority sends `GET /health`, the server MUST answer a `backups.store_error` that names macOS, the folder and what the owner does on the Mac the server runs on to allow the access.

**Tests:** `compliance/backup-folder.test.ts › says that macOS may be asking about the backup folder, then that it refused it, and takes the folder by itself once it is allowed`.

### `instance/backup-health-store-clears`

When the object store or the backup folder takes copies again and a run of `blob-replicate` has ended `succeeded`, the server MUST answer `backups.store_error` as `null`.

**Tests:** `compliance/blob-store-silent.test.ts › answers health within its deadline, names the store and the files that wait, and clears once the store answers and replication has caught up`, `compliance/backup-folder.test.ts › says at once in health and attention that the folder's disk is not there, with the files that wait, and clears once it is back and replication has caught up`.

### `instance/backup-health-quiet`

Where a destination is set and `backup_interval_seconds` is above 0, while it takes copies, no file waits for one, the last backup run was whole, the copy record holds a copy in the destination of each file the last backup put names and `instance/backup-health-parts-damaged` does not hold, the server MUST answer `GET /health` with `backups.status` `ok`, `backups.store_error` `null` and `backups.damaged_parts` `0`.

**Reason:** a report that is never empty is not read.

**Tests:** `compliance/backup-folder.test.ts › says nothing in health or attention while the folder answers and no file waits for its copy`.

### `instance/backup-no-bucket`

Where neither `object_store_bucket` nor `backup_path` is set, when a caller the operation admits sends `GET /backups`, `POST /backups`, `POST /backups/folder/adopt` or `POST /backups/{instance_id}/{name}/restore`, the server MUST answer `409 no_backup_destination`.

**Tests:** `compliance/backups.test.ts › says in health that backups are off on an instance with nowhere to put them, and answers 409 no_backup_destination at each door`.

### `instance/backup-destination-set-list`

When a write to `/config` sets `object_store_bucket` or `backup_path` and returns `200`, the server MUST answer the next `GET /backups` from a caller holding `backups.manage` with the backups the destination that write set holds.

**Reason:** a script can set the destination and use it in its next request.

**Tests:** `compliance/backup-destination.test.ts › is the one the next GET /backups lists, whether it is an object store or a backup folder, with a backup in each destination to tell them apart`.

### `instance/backup-destination-set-take`

When a write to `/config` sets `object_store_bucket` or `backup_path` and returns `200`, the server MUST put the backup the next `POST /backups` from a caller holding `backups.manage` takes in the destination that write set.

**Tests:** `compliance/backup-destination.test.ts › is the one the next POST /backups writes to, whether it is an object store or a backup folder`.

### `instance/backup-destination-set-restore`

When a write to `/config` sets `object_store_bucket` or `backup_path` and returns `200`, the server MUST read the backup that the next `POST /backups/{instance_id}/{name}/restore` names from the destination that write set, for a caller the operation admits.

**Tests:** `compliance/backup-destination.test.ts › is the one the next restore reads from, whether it is an object store or a backup folder, with a backup in each destination to tell them apart`.

### `instance/backup-destination-unset`

When a write to `/config` leaves both `object_store_bucket` and `backup_path` unset and returns `200`, the server MUST answer the next `GET /backups`, `POST /backups`, `POST /backups/folder/adopt` or `POST /backups/{instance_id}/{name}/restore` from a caller the operation admits with `409 no_backup_destination`, also when the server could not record that it let the earlier store go.

**Reason:** the settings decide whether there is a destination, and a store the server still holds does not make one.

**Tests:** `compliance/backup-destination.test.ts › is no destination in the next GET /backups, POST /backups, adopt and restore once a write to /config unsets it, even when the server could not record that it let the store go`.

### `instance/backup-destination-unusable`

When a write to `/config` sets `object_store_bucket` to a store the server cannot use and returns `200`, the server MUST answer the next `GET /backups`, `POST /backups` or `POST /backups/{instance_id}/{name}/restore` from a caller the operation admits with `503 blob_store_unavailable`, and with no other status.

**Reason:** the owner needs to know that the configured store needs attention, and a store the settings name is never a missing destination.

**Tests:** `compliance/backup-destination.test.ts › is answered 503 blob_store_unavailable by the next GET /backups, POST /backups and restore when the object store a write to /config names cannot be used, and never 409`.

### `instance/backups-list`

When a caller holding `backups.manage` sends `GET /backups`, the server MUST answer with each backup in an instance's folder under `<object_store_prefix>/backups/` or `<backup_path>/backups/`, this instance's and any other's, newest first, each with its `name`, `instance_id`, `created_at` and `size_bytes`, the bytes of its manifest and of every part the manifest names, or of the manifest alone where it does not read.

**Reason:** a fresh server started on the prefix of an instance it replaces restores that instance's backup.

**Tests:** `compliance/backups.test.ts › lists the backups newest first to the owner, and refuses a key without backups.manage at each door`, `› restores a named backup into a fresh server on the same bucket, files included`, `compliance/backup-folder.test.ts › restores a named backup into a fresh server on another data path from the folder alone, every line and file`.

### `instance/backups-permission`

If a credential without `backups.manage` sends `GET /backups`, `POST /backups` or `POST /backups/folder/adopt`, then the server MUST answer `403 forbidden` with `details.required_scope` `backups.manage`.

**Tests:** `compliance/backups.test.ts › lists the backups newest first to the owner, and refuses a key without backups.manage at each door`, `compliance/backup-folder.test.ts › refuses a key without backups.manage at the adopt door`, `compliance/owner-tasks.test.ts › refuses each owner task to a key that lacks its permission, naming the permission`.

### `instance/backup-restore`

When a caller the operation admits sends `POST /backups/{instance_id}/{name}/restore`, the server MUST restore the backup of that name in that instance's folder from the object store or the backup folder as `POST /restore` restores the archive its manifest and parts make, except where `archive/restore-edge-access-backup`, `archive/restore-edge-type-backup`, `archive/restore-strict-backup` and `blobs/restore-backup` say otherwise.

**Reason:** the server reads the backup itself, so a restore after a move needs no copy of the backup on the owner's computer.

**Tests:** `compliance/backups.test.ts › restores a named backup into a fresh server on the same bucket, files included`, `compliance/backup-folder.test.ts › restores a named backup into a fresh server on another data path from the folder alone, every line and file`.

### `instance/backup-bucket-restore-lacking`

Where `object_store_bucket` is set, if a file the backup names, which the instance that took it held and the manifest does not name in `lost_blobs`, is held whole neither in the object store nor by the restoring instance, then the server MUST answer `POST /backups/{instance_id}/{name}/restore` with `409 backup_files_missing` and each such file's hash in `details.missing_blobs`.

**Reason:** a restore that left a file out would lose it without a word, as `instance/backup-folder-restore-lacking` says for the folder. The refusal restores nothing; a restore asked to leave the files out restores the rest (`instance/backup-restore-allow-missing`).

**Tests:** `compliance/backups.test.ts › calls the newest backup incomplete in its answer, health and attention while the object store lacks files it names, refuses a restore from it, and clears once replication copies them`.

### `instance/backup-folder-restore-files`

Where `backup_path` is set, when a caller the operation admits sends `POST /backups/{instance_id}/{name}/restore`, the server MUST read each file the backup names that the instance does not hold from `<backup_path>/files/<instance_id>/`.

**Tests:** `compliance/backup-folder.test.ts › restores a named backup into a fresh server on another data path from the folder alone, every line and file`.

### `instance/backup-folder-restore-lacking`

Where `backup_path` is set, if a file the backup names, which the instance that took it held and the backup does not name as `lost`, is held whole neither in `<backup_path>/files/<instance_id>/` nor by the restoring instance, then the server MUST answer `POST /backups/{instance_id}/{name}/restore` with `409 backup_files_missing` and each such file's hash in `details.missing_blobs`.

**Reason:** a restore that left a file out would lose it without a word. The refusal restores nothing; a restore asked to leave the files out restores the rest (`instance/backup-restore-allow-missing`).

**Tests:** `compliance/backup-folder.test.ts › refuses a restore with 409 backup_files_missing naming each file the folder does not hold, and restores nothing`, `› refuses a restore that lacks a file before it reads any file from the folder`, `› refuses a restore that meets a copy altered to the same size, names it, and places no file`.

### `instance/backup-folder-restore-first`

Where `backup_path` is set, if the server answers `POST /backups/{instance_id}/{name}/restore` with `409 backup_files_missing`, then the server MUST NOT hold in its blob folder a file it read from the backup folder for that restore.

**Reason:** the server works out which files it lacks before it reads any, so a refused restore costs neither the reading nor the room. A copy that proves altered or gone only when it is read refuses the restore before any file is placed.

**Tests:** `compliance/backup-folder.test.ts › refuses a restore that lacks a file before it reads any file from the folder`, `› refuses a restore that meets a copy altered to the same size, names it, and places no file`.

### `instance/backup-folder-restore-held`

Where `backup_path` is set, when a caller the operation admits sends `POST /backups/{instance_id}/{name}/restore`, the server MUST NOT read from the backup folder a file of which an attached store of the restoring instance holds a copy whole.

**Reason:** a restore over the instance that took the backup then needs room only for the files it lacks.

**Tests:** `compliance/backup-folder.test.ts › restores a backup over the instance that took it with room for none of the files it already holds`.

### `instance/backup-folder-restore-lost`

Where `backup_path` is set, if a file the backup names as `lost` is held whole neither in `<backup_path>/files/<instance_id>/` nor by the restoring instance, then the server MUST NOT refuse `POST /backups/{instance_id}/{name}/restore` for that file.

**Reason:** the file was gone before the backup was taken, so no folder could restore it. The restore names it in `blobs_missing`, as a restore of the same archive through `POST /restore` does.

**Tests:** `compliance/backup-folder.test.ts › puts a backup past a file no store can give, names it lost and in health, and a restore goes ahead without it`.

### `instance/backup-restore-unknown`

If `POST /backups/{instance_id}/{name}/restore` names no backup the object store holds directly under `<object_store_prefix>/backups/<instance_id>/`, or the backup folder holds directly under `<backup_path>/backups/<instance_id>/`, then the server MUST answer `404 backup_not_found`.

**Tests:** `compliance/backups.test.ts › answers 404 backup_not_found for a name the object store does not hold, or one that is not a backup's`.

### `instance/backup-restore-allow-missing`

When a caller the operation admits sends `POST /backups/{instance_id}/{name}/restore` with `allow_missing_files` `true`, the server MUST restore the backup without each file that `instance/backup-bucket-restore-lacking` or `instance/backup-folder-restore-lacking` would refuse it for, and name each such file in `blobs_missing`.

**Reason:** an owner whose destination lost some files restores every item, edge and setting the backup holds, and learns which files are gone.

**Tests:** `compliance/backup-parts.test.ts › restores a backup without the files no store holds when asked to, naming them in blobs_missing`.

### `instance/backup-restore-flag-spelled`

If `POST /backups/{instance_id}/{name}/restore` gives `allow_missing_files` a value other than `true` or `false`, then the server MUST answer `400 validation_error` and change nothing the instance holds.

**Reason:** a query boolean has one spelling for each value, so a value a client misspells never decides whether files are left out.

**Tests:** `compliance/backup-parts.test.ts › refuses allow_missing_files given as anything but true or false with 400 validation_error, and restores nothing`.

### `instance/backup-restore-parts-checked`

If a part the manifest of the named backup names is missing from `<root>/backup-parts/<instance_id>/`, where `<root>` is `<object_store_prefix>` or `<backup_path>`, or holds bytes whose size or SHA-256 differs from what the manifest gives, then the server MUST answer `POST /backups/{instance_id}/{name}/restore` with `409 backup_parts_missing` and that part's name in `details.missing_parts`.

**Reason:** a restore that read a part another backup or another instance holds, or a part altered on the disk, would restore lines the backup never held.

**Tests:** `compliance/backup-parts.test.ts › refuses a restore with 409 backup_parts_missing naming each part missing from its instance's parts folder or altered there, and changes nothing`.

### `instance/backup-restore-parts-untouched`

If the server answers `POST /backups/{instance_id}/{name}/restore` with `409 backup_parts_missing`, then the server MUST NOT change an item, an edge, a row, a type or a setting the instance holds.

**Reason:** the server checks every part as it reads it, before the restore commits anything, so a refused restore leaves the instance as it was.

**Tests:** `compliance/backup-parts.test.ts › refuses a restore with 409 backup_parts_missing naming each part missing from its instance's parts folder or altered there, and changes nothing`.

### `instance/backup-restore-manifest-unread`

If the manifest of the backup that `POST /backups/{instance_id}/{name}/restore` names does not read as a JSON object of format `marfa-backup` and version `1` that names one part of each entry, in archive order, then the server MUST answer `400 validation_error` with a message that names the backup, and change nothing the instance holds.

**Tests:** `compliance/backup-parts.test.ts › refuses a restore whose manifest does not read, naming the backup, and changes nothing`.

### `instance/backup-thinning-day`

When the server has put a backup, the server MUST keep every backup of its own taken in the 24 hours before that backup was taken, or after it.

**Reason:** the day is counted from when the backup was taken, so a slow put deletes nothing it would otherwise keep. A backup taken later by the clock is one the clock ran ahead for, and is kept.

**Tests:** `compliance/backup-thinning.test.ts › keeps the last day and the newest of each of the 31 older days that hold a backup, and deletes nothing that is not a listed backup of this instance`, `› keeps every backup taken in the day before the one just put, however long the put took`, `› keeps every backup when one is put 40 days after the last, and when the next comes six weeks later`.

### `instance/backup-thinning-daily`

When the server has put a backup, the server MUST keep, of its own backups taken more than 24 hours before that backup, the newest of each of the 31 most recent UTC days that hold one, and delete the others unless `instance/object-store-unmarked` holds.

**Reason:** the days kept are the days that hold a backup, not a span back on the clock. A server that was off for weeks keeps the newest backup of each of its last 31 backup days after its first new one. A clock jump does not add days with no backups to the count.

**Tests:** `compliance/backup-thinning.test.ts › keeps the last day and the newest of each of the 31 older days that hold a backup, and deletes nothing that is not a listed backup of this instance`, `› keeps every backup when one is put 40 days after the last, and when the next comes six weeks later`, `compliance/blob-store-bounds.test.ts › refuses a drop of the bucket's copy, thins no backup and deletes no part while the bucket lost the store's marker, and does each once it is back`.

### `instance/backup-thinning-newest`

When the server has put a backup, the server MUST keep the newest of its own backups.

**Reason:** however wrong the clock, the instance always keeps the backup it took last by the clock.

**Tests:** `compliance/backup-thinning.test.ts › keeps every backup when one is put 40 days after the last, and when the next comes six weeks later`.

### `instance/backup-thinning-only-backups`

When the server thins its backups, the server MUST NOT delete an object or file other than the manifest of a backup it recorded putting, listed directly under `<object_store_prefix>/backups/<instance id>/` or `<backup_path>/backups/<instance id>/`, where `<instance id>` is its own.

**Reason:** the prefix also holds the instance's files, another instance on the same prefix keeps its own backups, and the bucket may hold objects the instance did not write. A backup in its own folder that its database never recorded, such as one put after the image of the data directory the server started on, is kept (`instance/backup-found-keeps-files`). The parts a thinned backup alone named are deleted after thinning, under `instance/backup-parts-removed`.

**Tests:** `compliance/backup-thinning.test.ts › keeps the last day and the newest of each of the 31 older days that hold a backup, and deletes nothing that is not a listed backup of this instance`, `compliance/bucket-sharing.test.ts › keeps the files a backup in its folder names when its database never recorded that backup, and deletes only the backups it recorded`.

### `instance/backup-found-keeps-files`

While a backup that the server did not record putting is listed directly under `<object_store_prefix>/backups/<instance id>/` or `<backup_path>/backups/<instance id>/`, where `<instance id>` is its own, the server MUST NOT purge a file that backup's manifest names.

**Reason:** a server started on an image of its data directory does not record the backups put after the image, and those backups restore their files from the bucket. Such a backup stops holding its files as `instance/backup-keeps-files` lets a recorded one go: once three or more consecutive listings have left it out and thinning the backups the last of them lists together with that backup would delete it. Where the server cannot list or read that folder, a file the object store holds a copy of is not purged.

**Tests:** `compliance/bucket-sharing.test.ts › keeps the files a backup in its folder names when its database never recorded that backup, and deletes only the backups it recorded`.

### `instance/backup-parts-removed`

Where `object_store_bucket` or `backup_path` is set, when the server has put a backup and has read the manifest of each backup listed directly under `<root>/backups/<instance id>/` and of each backup it records putting there, where `<root>` is `<object_store_prefix>` or `<backup_path>` and `<instance id>` is its own, the server MUST delete each part under `<root>/backup-parts/<instance id>/` that none of those manifests names and `instance/backup-parts-found-kept` does not keep, unless `instance/object-store-unmarked` holds.

**Reason:** a part that no backup names restores nothing, and thinning leaves such parts behind.

**Tests:** `compliance/backup-parts.test.ts › deletes the parts no listed backup names once it has read every manifest, and none while one does not read`, `compliance/blob-store-bounds.test.ts › refuses a drop of the bucket's copy, thins no backup and deletes no part while the bucket lost the store's marker, and does each once it is back`.

### `instance/backup-parts-kept`

The server MUST NOT delete a part that the manifest of a backup listed directly under `<object_store_prefix>/backups/<instance id>/` or `<backup_path>/backups/<instance id>/` names.

**Reason:** the server deletes parts only in a backup run, once that run has written its manifest, and runs one backup at a time (`instance/backup-one-at-a-time`), so no run deletes a part that another run is about to name.

**Tests:** `compliance/backup-parts.test.ts › deletes the parts no listed backup names once it has read every manifest, and none while one does not read`.

### `instance/backup-parts-found-kept`

Where `object_store_bucket` or `backup_path` is set, while a backup that the server read under `<root>/backups/<instance id>/`, where `<root>` is `<object_store_prefix>` or `<backup_path>` and `<instance id>` is its own, and did not record putting has not been left out of three or more consecutive listings of that folder, the last of which lists backups of its own such that thinning them together with that backup would delete it, the server MUST NOT delete a part that backup's manifest named when the server read it.

**Reason:** a backup the folder leaves out of one listing may be there still, and a part deleted under it cannot be stored again from this instance. The server lets the parts go as it lets that backup's files go.

**Tests:** `compliance/backup-parts.test.ts › keeps the parts a backup it found in its folder names once the folder stops listing that backup, while it deletes a part no backup names`.

### `instance/backup-parts-unread`

If the manifest of a backup listed directly under `<object_store_prefix>/backups/<instance id>/` or `<backup_path>/backups/<instance id>/`, or of a backup the server records putting there, does not read, or the destination does not answer, then the server MUST NOT delete a part in that run.

**Reason:** the parts such a manifest names are not known, so any part may be one it needs.

**Tests:** `compliance/backup-parts.test.ts › deletes the parts no listed backup names once it has read every manifest, and none while one does not read`.

### `instance/backup-parts-manifest-failed`

While the process that failed to write a backup's manifest runs, and until a listing of `<root>/backups/<instance id>/`, where `<root>` is `<object_store_prefix>` or `<backup_path>`, shows that backup or the server stops holding the files it names under `instance/backup-keeps-files`, the server MUST NOT delete a part.

**Reason:** a write the destination refused may still land, and its manifest then names parts that only it names.

**Tests:** `compliance/backup-parts.test.ts › lists no backup whose manifest was not written, deletes no part while that manifest may still land, and the next run stores only the parts it lacks`.

### `instance/image-starts`

When the server starts on an image of its data directory taken at any one instant, the server MUST open the database and answer `GET /health` with `200`.

**Reason:** a volume snapshot, an APFS snapshot (so Time Machine) and a host's disk snapshot each take an image at one instant, and a crash leaves one.

**Tests:** `compliance/backup-restore.test.ts › answers every write the instance had acknowledged before the copy began, and every blob they name`, `compliance/instance-lifecycle.test.ts › answers every write acknowledged before the process was killed, and every blob they name`.

### `instance/image-keeps-writes`

When the server starts on an image of its data directory taken at any one instant, the server MUST answer every write it had acknowledged before that instant.

**Tests:** `compliance/backup-restore.test.ts › answers every write the instance had acknowledged before the copy began, and every blob they name`, `compliance/instance-lifecycle.test.ts › answers every write acknowledged before the process was killed, and every blob they name`.

### `instance/image-keeps-blobs`

When the server starts on an image of its data directory taken at any one instant, the server MUST serve every blob that a write acknowledged before that instant names, with the bytes that were uploaded.

**Reason:** the server makes a blob's bytes and name durable before it acknowledges the upload, so an image at any instant never holds a row that names a blob whose file is missing or empty.

**Tests:** `compliance/backup-restore.test.ts › answers every write the instance had acknowledged before the copy began, and every blob they name`, `compliance/instance-lifecycle.test.ts › answers every write acknowledged before the process was killed, and every blob they name`.

### `instance/stop-writes-into-file`

When the server is stopped on `SIGTERM` or `SIGINT` while no other process holds a read of the database file open, the server MUST leave the database file holding every write it acknowledged, with none of them left in a file beside it.

**Reason:** an owner who stops the instance and copies the data directory must not lose the writes the log still held.

**Tests:** `compliance/database-file.test.ts › moves every acknowledged write into the database file when stopped on %s`.

### `instance/stop-reader-keeps-writes`

While another process holds open a read of the database file that began before the server's last acknowledged write, when the server is stopped on `SIGTERM` or `SIGINT`, the server MUST keep every write it acknowledged in the database files, so that the next start answers it.

**Reason:** a process that keeps a read open, such as a replicator, can keep the stop from moving every write into the file itself, and the next start finds the rest beside it.

**Tests:** `compliance/database-file.test.ts › leaves the writes in the log while another connection holds a snapshot, and the next start answers every one of them`.

### `instance/copy-under-reader`

When the server starts on a copy of the data directory that read the database file, then the log, then the blobs, one after another, while a read transaction on the database was held from before the first read until after the last, the server MUST open the copy and answer every write it had acknowledged before that transaction began.

**Reason:** a copy that reads the files one after another with no such transaction can take the database file before a checkpoint and the log after it, and so hold a database that is not whole. The blobs are read last so that every blob a copied row names is in the copy.

**Tests:** `compliance/database-file.test.ts › restores every write acknowledged before the first read from a copy taken file by file under a held read transaction, and loses writes from the same copy without one`.

### `instance/salt-refuses-credentials`

When the server starts on a data directory with a `MARFA_KEY_SALT` other than the one its keys were minted under, the server MUST answer `401 unauthorized` to a request that carries an ordinary key or an app's access token, minted under the original salt.

**Reason:** the database holds a hash of each key, made with the salt, and the salt is a setting outside the data directory. A restore without it has every row and no credential that opens one.

**Tests:** `compliance/instance-lifecycle.test.ts › refuses the working key, the management key and an app's access token with 401 unauthorized, and accepts all three again under the original salt`, `compliance/backup-restore.test.ts › refuses a key it holds when started with a different MARFA_KEY_SALT`.

### `instance/salt-original-accepted`

When the server starts again under the `MARFA_KEY_SALT` that an ordinary key or an app's access token was minted under, the server MUST accept that credential as it did before a start under another salt refused it.

**Tests:** `compliance/instance-lifecycle.test.ts › refuses the working key, the management key and an app's access token with 401 unauthorized, and accepts all three again under the original salt`.

### `instance/salt-no-setup-proof`

When the server starts on a claimed database, under a `MARFA_KEY_SALT` other than the one its keys were minted under, the server MUST NOT print a setup code.

**Reason:** the completed claim is independent of key hashes, so an incorrect salt cannot reopen setup.

**Tests:** `compliance/instance-lifecycle.test.ts › keeps the completed claim and offers no setup code or unauthenticated key mint under another MARFA_KEY_SALT`.

### `instance/salt-no-unauthenticated-mint`

When the server starts on a claimed database, under a `MARFA_KEY_SALT` other than the one its keys were minted under, and a request that carries no credential sends `POST /keys`, the server MUST answer `401 unauthorized`.

**Tests:** `compliance/instance-lifecycle.test.ts › keeps the completed claim and offers no setup code or unauthenticated key mint under another MARFA_KEY_SALT`.

### `instance/claim-survives-missing-credentials`

When the server starts on a claimed database file whose owner row or key rows are missing, the server MUST answer the setup status as claimed.

**Reason:** missing credentials do not establish authority to replace the owner.

**Tests:** `compliance/database-file.test.ts › does not reopen setup after deleting %s rows`.

### `instance/claim-missing-no-setup-code`

When the server starts on a claimed database file whose owner row or key rows are missing, the server MUST NOT print a setup code.

**Tests:** `compliance/database-file.test.ts › does not reopen setup after deleting %s rows`.

### `instance/claim-missing-refuses-claim`

When the server starts on a claimed database file whose owner row or key rows are missing, the server MUST refuse every request to claim the instance with `409`, whether it arrives on the private socket or over HTTP.

**Tests:** `compliance/database-file.test.ts › does not reopen setup after deleting %s rows`.

### `instance/claim-missing-owner-recovery`

When a claimed instance's owner account is missing, the server MUST refuse local password recovery with `404 owner_not_found`.

**Tests:** `compliance/database-file.test.ts › does not reopen setup after deleting %s rows`.

## Health

`GET /health` answers without a credential (`keys-and-oauth/health-open`). It reports four components, each probed on its own, and an overall `status`.

### `instance/health-components`

When `GET /health` is answered, the server MUST name in `components` exactly four components, `database`, `database_write`, `disk` and `blob_storage`.

**Tests:** `compliance/instance.test.ts › answers /health without a credential and names its components`, `compliance/health.test.ts › answers 503 with the database down when the database refuses a read, and 200 once it answers`.

### `instance/health-component-status`

When `GET /health` is answered, the server MUST answer each component's `status` as `ok`, `degraded` or `down`.

**Tests:** `compliance/instance.test.ts › answers /health without a credential and names its components`, `compliance/health.test.ts › answers 503 with the database down when the database refuses a read, and 200 once it answers`, `› answers 200 and degraded while the write is refused, and ok once the lock is released`.

### `instance/health-overall`

When `GET /health` is answered, the server MUST answer the overall `status` as `down` when any component is `down`, otherwise as `degraded` when any component is `degraded`, `backups.status` is `failing` or `housekeeping.held` names a hold, otherwise as `ok`.

**Tests:** `compliance/instance.test.ts › answers /health without a credential and names its components`, `compliance/health.test.ts › answers 503 with the database down when the database refuses a read, and 200 once it answers`, `› answers 503 with the database write down when the database refuses a write, and 200 once it takes one`, `› answers 503 with blob storage down when the disk store refuses, and 200 once it answers`, `› answers 200 and degraded while the write is refused, and ok once the lock is released`.

### `instance/health-down-unavailable`

When any component is `down`, the server MUST answer `GET /health` with `503`.

**Reason:** a container's health check and a deploy gate read the status code, and an instance whose database, disk or blob folder refuses is not serving.

**Tests:** `compliance/health.test.ts › answers 503 with the database down when the database refuses a read, and 200 once it answers`, `› answers 503 with the database write down when the database refuses a write, and 200 once it takes one`, `› answers 503 with blob storage down when the disk store refuses, and 200 once it answers`.

### `instance/health-not-down-ok`

When no component is `down`, the server MUST answer `GET /health` with `200`, whether the overall `status` is `ok` or `degraded`.

**Reason:** a `degraded` instance is still serving.

**Tests:** `compliance/instance.test.ts › answers /health without a credential and names its components`, `compliance/health.test.ts › answers 200 and degraded while the write is refused, and ok once the lock is released`.

### `instance/health-database-down`

If the database refuses a read, then the server MUST answer the `database` component of `GET /health` as `down`.

**Tests:** `compliance/health.test.ts › answers 503 with the database down when the database refuses a read, and 200 once it answers`.

### `instance/health-write-down`

If the database refuses the write that the `database_write` probe makes, with any code other than `write_contention`, then the server MUST answer the `database_write` component of `GET /health` as `down`.

**Reason:** a database that reads can still refuse every write, because the volume is read-only or full, and only a committed write shows it.

**Tests:** `compliance/health.test.ts › answers 503 with the database write down when the database refuses a write, and 200 once it takes one`.

### `instance/health-blob-down`

If the disk store refuses to look for a blob, or its folder or its `.marfa-store` marker is missing, or the marker names another store, then the server MUST answer the `blob_storage` component of `GET /health` as `down`.

**Reason:** the server uses the marker to identify its own store. A missing or mismarked folder cannot serve its blobs.

**Tests:** `compliance/health.test.ts › answers 503 with blob storage down when the disk store refuses, and 200 once it answers`, `› answers the disk component degraded, never down, and blob storage down, when the free space cannot be read and the store refuses, and ok once both are cleared`, `compliance/blob-store-folders.test.ts › answers blob storage down while the folder holds another store's marker, and ok when it holds the server's own`.

### `instance/health-contention-degraded`

If the write that the `database_write` probe makes is refused with `write_contention`, then the server MUST answer the `database_write` component as `degraded`, not `down`.

**Reason:** a lock held past the write wait is a busy instance rather than a broken one. An archive restore holds it until it commits, and `instance/health-restore-running` says so.

**Tests:** `compliance/health.test.ts › answers 200 and degraded while the write is refused, and ok once the lock is released`.

### `instance/health-restore-running`

While a restore runs, when a credential with `instance.read` sends `GET /health`, the server MUST answer the `database_write` component as `degraded` with an `error` that says a restore is running.

**Reason:** a bare `degraded` leaves an owner and a monitor guessing at a fault that is the restore doing its work, and a probe that queued behind the restore would only report a refusal.

**Tests:** `compliance/restore-faults.test.ts › refuses each kind of write at once, naming the restore, while reads and the restore itself go on`.

### `instance/health-timeout-degraded`

If a component's probe has given no answer within two seconds, then the server MUST answer that component as `degraded`.

**Reason:** a refusal is known and a silence is not.

**Tests:** `compliance/health.test.ts › answers the write component degraded and the status 200 when the probe has given no answer within two seconds, and ok once the lock is released`, `compliance/health.test.ts › answers the disk and blob storage components degraded within two seconds when the filesystem does not answer, while other requests are served, and ok once it does`, `compliance/blob-folder-silent.test.ts › answers what needs no file while the blob folder does not answer, however many health checks and file reads wait for it, and serves and takes files once it does`.

### `instance/health-disk-down`

If the bytes available on the database's volume and on the disk store's volume can both be read, and the lesser of the two is below 1 MiB, then the server MUST answer the `disk` component of `GET /health` as `down`.

**Tests:** `compliance/disk-space-faults.test.ts › answers the disk component down, and the status 503, when the lesser of the two volumes has under 1 MiB`.

### `instance/health-disk-degraded`

If the bytes available on the database's volume and on the disk store's volume can both be read, and the lesser of the two is at least 1 MiB and below the greater of 64 MiB and the instance's disk reserve (`disk_reserve_bytes`, 128 MiB unless set), then the server MUST answer the `disk` component of `GET /health` as `degraded`.

**Tests:** `compliance/disk-space-faults.test.ts › answers the disk component degraded, and the status 200, when the lesser of the two volumes has 1 MiB or more and under 64 MiB`, `compliance/disk-reserve-health.test.ts › answers the disk component degraded below a reserve above 64 MiB, and ok at it`.

### `instance/health-disk-reserve-unfit`

If `disk_reserve_bytes` is above 0 and not less than the size of the volume that holds the database or the disk store's folder, and the `disk` component of `GET /health` is `degraded`, then the server MUST say in its `error` that the reserve is not less than the volume, and name `disk_reserve_bytes`.

**Reason:** a reserve as large as its volume can never be met, so the component is degraded for as long as the setting stands, and the owner needs to be told to lower it.

**Tests:** `compliance/disk-reserve-health.test.ts › says in the disk component's error that the reserve is not less than the volume, naming the setting, where it is not`.

### `instance/health-disk-unknown`

If the bytes available on either the database's volume or the disk store's volume cannot be read, then the server MUST answer the `disk` component of `GET /health` as `degraded`, never `down`.

**Reason:** only a measured shortage is a failure.

**Tests:** `compliance/health.test.ts › answers the disk component degraded, never down, and blob storage down, when the free space cannot be read and the store refuses, and ok once both are cleared`.

### `instance/health-write-reuse`

When `GET /health` is called while an attempt of the `database_write` probe's write is in progress, or less than ten seconds after the last attempt finished, the server MUST answer the `database_write` component with the outcome of that attempt, a refusal included.

**Reason:** the operation takes no credential, so what a caller can make the server do through it stays small.

**Tests:** `compliance/health.test.ts › answers the calls within ten seconds of its last write with that write's outcome, and writes again after`.

### `instance/health-write-once`

The server MUST attempt the write of the `database_write` probe at most once in ten seconds, however many callers ask.

**Reason:** the operation takes no credential, so the writes a caller can make the server attempt through it stay few.

**Tests:** `compliance/health.test.ts › commits its write once in ten seconds however many callers ask`.

### `instance/health-write-again`

When `GET /health` is called while no attempt of the `database_write` probe's write is in progress, ten seconds or more after the last attempt finished, the server MUST attempt the write again.

**Tests:** `compliance/health.test.ts › answers the calls within ten seconds of its last write with that write's outcome, and writes again after`.

### `instance/health-error-authorized`

While a component is `degraded` or `down` and the database can read the table of keys, when a credential holding `instance.read` sends `GET /health`, the server MUST answer that component with an `error` that says why.

**Tests:** `compliance/health.test.ts › is given to a key with instance.read and withheld without that permission`.

### `instance/health-error-others`

When a request without local authority or `instance.read` sends `GET /health`, the server MUST NOT answer an `error` on any component.

**Reason:** the text is the database's or the operating system's own and carries paths and driver detail.

**Tests:** `compliance/health.test.ts › is given to a key with instance.read and withheld without that permission`.

### `instance/health-claimed`

When `GET /health` is answered and the database answers a read, the server MUST answer `claimed` as `true` if the instance has an owner and `false` if it does not, to every caller, with or without a credential.

**Reason:** an app that finds an instance with no owner can say that it must be claimed before the person signs in, and whether an instance has an owner is not a secret: its sign-in page shows the same thing to anyone.

**Tests:** `compliance/claim-from-app.test.ts › answers claimed false to a caller with no credential, and true once the instance is claimed`, `compliance/health.test.ts › answers claimed true to a caller with no credential, and null while the database refuses a read`.

### `instance/health-claimed-unknown`

If the database refuses the read that `GET /health` makes, then the server MUST answer `claimed` as `null`.

**Reason:** an instance that cannot read its database cannot tell whether it has an owner, and `false` would send an app to claim one that has.

**Tests:** `compliance/health.test.ts › answers claimed true to a caller with no credential, and null while the database refuses a read`.

### `instance/health-error-key-table`

While the database refuses reads, the server MUST NOT answer an `error` on any component of `GET /health` to a request that bears a bearer credential.

**Reason:** the server cannot verify a bearer credential while the database refuses reads, and an unverified credential is not given the text.

**Tests:** `compliance/health.test.ts › is withheld from bearer credentials while the database cannot look keys up`.

### `instance/health-unknown-key`

When a request that carries a credential the instance does not hold sends `GET /health`, the server MUST answer it as it answers a request that carries no credential.

**Tests:** `compliance/instance.test.ts › answers /health to a request that names a key the instance does not hold as it does to one that names none`, `compliance/health.test.ts › is given to a key with instance.read and withheld without that permission`.

### `instance/health-housekeeping`

When a credential holding `instance.read` sends `GET /health`, the server MUST answer a `housekeeping` object with `failed`, the name, finish time and error of each job whose last run failed (`null` when the schedule cannot be read in time), `unreadable_settings`, the keys of the stored settings that no longer read, and `held`, why the jobs that delete are held (`null` while they run).

**Reason:** an owner needs to see that background work has stopped, or that a stored setting no longer reads, without reading every job. A request without `instance.read` is given no such object, as it is given no `error`.

**Tests:** `compliance/health.test.ts › names a job whose last run failed to a key with instance.read, and clears it once the job runs well`, `compliance/health.test.ts › names a stored setting that no longer reads, and the setting stands at its default`.

### `instance/health-housekeeping-withheld`

When a request without `instance.read` sends `GET /health`, the server MUST answer without a `housekeeping` object.

**Tests:** `compliance/health.test.ts › gives no housekeeping object to a request without instance.read, though a job has failed`.

## A database this build did not write

A database records the schema version of the build that wrote it. The server starts on a database that holds its own schema, and upgrades one an earlier build wrote whole, after copying it. It refuses to start, before changing the database file, on one a newer build wrote and on one whose schema is not the one its version declares.

### `instance/upgrade-refuses-newer`

If the server starts on a database that records a schema version later than its own, then the server MUST refuse to start.

**Reason:** an earlier build does not know what a later one changed, so it cannot read the file safely.

**Tests:** `compliance/database-file.test.ts › refuses to start on a database a newer build wrote, and leaves it as it was`.

### `instance/upgrade-refuses-schema`

If the server starts on a database file whose structure is not the one the schema version it records declares, because something the server declares differs, something the server does not declare is added, or something is missing while the database already holds data, then the server MUST refuse to start.

**Reason:** a database of another structure fails with a driver error after the file has been changed, or fails nowhere until a request meets the difference, so the refusal is made before either. A database that lacks parts of what a first start makes and holds no data is completed under `instance/unfinished-completed`.

**Tests:** `compliance/database-file.test.ts › refuses a database holding %s, changes nothing in its files, and opens no port`, `› refuses a database that lacks a table and holds a row in one it creates, and changes nothing`, `› refuses a database that lacks a table and has a column it does not declare, though it holds no rows`.

### `instance/upgrade-migrates-older`

When the server starts on a database an earlier schema version of its own wrote, whose structure is the one that version declares, the server MUST upgrade it before it takes a request, and answer it from then on as at the version it now has.

**Tests:** `compliance/upgrade-from-release.test.ts › upgrades the database v0.0.90 wrote to the schema version this build makes, and answers its type as before but for the origin v0.0.91 renamed`.

### `instance/upgrade-failure-keeps-old`

If upgrading a database fails before it is whole, then the server MUST refuse to start and leave the database answering as it did at the schema version it was at before the start.

**Reason:** an upgrade that stops partway must not leave a database that is neither version.

**Tests:** `compliance/upgrade-from-release.test.ts › refuses to start when a migration fails, and leaves the database at the version it was with its rows`, `› refuses to start when the upgrade would leave a row referring to one the database does not hold, and changes nothing`.

### `instance/upgrade-keeps-references`

If upgrading a database would leave something it holds referring to something it does not hold, then the server MUST refuse to start and leave the database file byte for byte as it found it.

**Reason:** the references between what a database holds are checked once, before the upgrade is kept, because an upgrade can rebuild what holds them.

**Tests:** `compliance/upgrade-from-release.test.ts › refuses to start when the upgrade would leave a row referring to one the database does not hold, and changes nothing`.

### `instance/upgrade-keeps-rows`

When the server upgrades a database, the server MUST answer every read a client could make before the upgrade with the same data after it.

**Reason:** an upgrade that rebuilds what holds the data can lose what refers to it along the way.

**Tests:** `compliance/upgrade-from-release.test.ts › answers the items, the edge and the list after an upgrade as v0.0.90 did`, `› keeps an excerpt out of the bin whose source was there before the upgrade, through a later write, a purge of the source and a restore of an archive`.

### `instance/upgrade-copy-before`

When the server upgrades a database that holds a row, the server MUST write a copy of the database as it stands, to the file `<database file>.before-upgrade` beside it, before it applies any migration.

**Reason:** an upgrade that goes wrong, or a build the owner wants to go back from, leaves the database as the earlier build wrote it.

**Tests:** `compliance/upgrade-from-release.test.ts › leaves a copy of the database as v0.0.90 wrote it beside the file the start upgraded`.

### `instance/upgrade-copy-refused`

If the copy before an upgrade cannot be written, or would leave less free space on the database's volume than `disk_reserve_bytes`, then the server MUST refuse to start and leave the database file byte for byte as it found it.

**Tests:** `compliance/upgrade-from-release.test.ts › refuses to start when the copy would leave less free space than the disk reserve, and changes nothing`, `› refuses to start when the copy cannot be written, and changes nothing`.

### `instance/upgrade-copy-logged`

When the server is about to copy a database it upgrades, the server MUST log a line that gives the size of the database in `bytes` and the path of the copy in `copy`.

**Reason:** the server answers nothing until the upgrade has ended, so its log is all that tells a person that a large database is being copied.

**Tests:** `compliance/upgrade-from-release.test.ts › logs the size and the path of the copy before it, and how far the upgrade is until it ends`.

### `instance/upgrade-progress-logged`

While the copy before an upgrade, the upgrade of the database or the vacuum after it gets further, the server MUST log every 10 seconds a line that gives its release in `release`, the instant the upgrade began in `began_at` and the time since then in `elapsed_ms`.

**Reason:** a line shows work that was done and not only time that passed, so the log tells a slow upgrade from one that hangs (`cli/server-wait-upgrade`). The instant tells one start's upgrade from the next one's (`cli/server-wait-says-again`).

**Tests:** `compliance/upgrade-from-release.test.ts › logs the size and the path of the copy before it, and how far the upgrade is until it ends`.

### `instance/upgrade-copy-last`

When the server has written a copy before an upgrade, the server MUST keep no copy from before an earlier upgrade.

**Reason:** one copy is enough to go back one build, and each copy is as large as the database.

**Tests:** `compliance/upgrade-from-release.test.ts › keeps only the copy from before the last upgrade`.

### `instance/upgrade-names-cause`

When the server refuses to start on a database under `instance/upgrade-refuses-schema` or `instance/upgrade-refuses-newer`, the server MUST name in its log message what it found and the path of the database file.

**Tests:** `compliance/database-file.test.ts › refuses a database holding %s, changes nothing in its files, and opens no port`, `› refuses a database that lacks a table and holds a row in one it creates, and changes nothing`, `› refuses to start on a database a newer build wrote, and leaves it as it was`.

### `instance/upgrade-leaves-file`

If the server refuses to start on a database under `instance/upgrade-refuses-schema` or `instance/upgrade-refuses-newer`, then the server MUST leave the database file byte for byte as it found it.

**Reason:** SQLite may create an empty `-wal` file and a `-shm` file beside a database it opens and then refuses, and neither holds anything the database holds.

**Tests:** `compliance/database-file.test.ts › refuses a database holding %s, changes nothing in its files, and opens no port`, `› refuses a database that lacks a table and holds a row in one it creates, and changes nothing`, `› refuses a database that lacks a table and has a column it does not declare, though it holds no rows`, `› refuses to start on a database a newer build wrote, and leaves it as it was`.

### `instance/upgrade-opens-no-port`

If the server refuses to start on a database under `instance/upgrade-refuses-schema` or `instance/upgrade-refuses-newer`, then the server MUST NOT listen on its port.

**Tests:** `compliance/database-file.test.ts › refuses a database holding %s, changes nothing in its files, and opens no port`, `› refuses a database that lacks a table and holds a row in one it creates, and changes nothing`, `› refuses to start on a database a newer build wrote, and leaves it as it was`.

### `instance/upgrade-way-forward`

When the server refuses to start on a database under `instance/upgrade-refuses-schema`, the server MUST say in its log message that the way forward is to export with the build that wrote the file, start on a fresh file and restore the archive there.

**Reason:** no update reaches such a file, and an owner told only that the file was refused goes looking for the cause in the wrong place.

**Tests:** `compliance/database-file.test.ts › says in its refusal to export with the build that wrote the file, start on a fresh file and restore the archive there, and that the restore can refuse`.

### `instance/upgrade-restore-may-refuse`

When the server refuses to start on a database under `instance/upgrade-refuses-schema`, the server MUST say in its log message that the restore it names can refuse an archive the writing build did not write.

**Reason:** the message does not promise a restore the contract does not.

**Tests:** `compliance/database-file.test.ts › says in its refusal to export with the build that wrote the file, start on a fresh file and restore the archive there, and that the restore can refuse`.

### `instance/upgrade-exit-refusal`

If the server refuses to start on a database under `instance/upgrade-refuses-schema`, `instance/upgrade-refuses-newer` or `instance/upgrade-keeps-references`, then the server MUST exit with status 78.

**Reason:** what supervises the process tells a stop that starting again will not mend from one that it may.

**Tests:** `compliance/database-file.test.ts › exits with status 78, not 1, when it refuses a database this build did not write`, `› refuses a database that lacks a table and holds a row in one it creates, and changes nothing`, `› refuses a database that lacks a table and has a column it does not declare, though it holds no rows`, `› refuses to start on a database a newer build wrote, and leaves it as it was`, `compliance/upgrade-from-release.test.ts › refuses to start when the upgrade would leave a row referring to one the database does not hold, and changes nothing`.

### `instance/upgrade-exit-failure`

If the server stops for a failure to start that is not a refusal under `instance/upgrade-refuses-schema`, `instance/upgrade-refuses-newer` or `instance/upgrade-keeps-references`, then the server MUST exit with status 1.

**Reason:** a failed start that starting again may mend, such as a port in use, is not told apart from a refused database by anything but the status.

**Tests:** `compliance/database-file.test.ts › exits with status 1, not 78, when the database file is not a database at all`, `compliance/instance-lifecycle.test.ts › exits with status 1, not 78, when the port it was given is already taken`.

## Stored times

### `instance/stored-time-form`

The server MUST store every time it keeps as RFC 3339 UTC text with milliseconds, as `YYYY-MM-DDTHH:mm:ss.sssZ`.

**Reason:** text in this form sorts in the order of its instants for the years 0000 to 9999, so the database compares and orders times as instants, and it is the form every time is answered in. A time an RFC fixes as whole seconds on the wire, such as `expires_in`, is still answered that way.

**Tests:** `compliance/stored-times.test.ts › keeps every time in its database as UTC text with milliseconds`.

## Stopping

An instance is stopped by `SIGTERM` or `SIGINT`, and a container runtime follows `SIGTERM` with `SIGKILL` after ten seconds by default.

### `instance/stop-ends-streams`

When the server is stopped, the server MUST end each event stream it has open with a terminal `stream_incomplete` frame.

**Reason:** a stream never ends of its own accord, so the server's close would wait on it until the bound ran out and the stop would end as a failure, and a client cut off with no closing frame cannot tell a stop from a fault. `events/incomplete-cursor` holds the frame.

**Tests:** `compliance/stream-shutdown.test.ts › ends the stream with stream_incomplete and server_stopping, closes it, and stops within ten seconds`, `› names the last event the stream sent as the cursor of its closing frame`, `compliance/stream-bytes.test.ts › end with server_stopping where one waits as the server stops, which it does within its budget`.

### `instance/stop-ends-copy-stream`

When the server is stopped, the server MUST end an open copy stream, `GET /events?edges=all&copy=true`, with a terminal `stream_incomplete` frame.

**Tests:** `compliance/stream-shutdown.test.ts › ends an open copy stream with stream_incomplete when the server is stopped, and exits with status 0`.

### `instance/stop-ends-late-stream`

When the server is stopped, the server MUST answer an event stream that is opened after the stop has begun with a terminal `stream_incomplete` frame.

**Tests:** `compliance/stream-late-stop.test.ts › is answered with stream_incomplete and server_stopping, and closed`, `› is answered the same way when it is a copy stream`.

### `instance/stop-stream-reason`

When the server ends an event stream because it is stopped, the server MUST give the `stream_incomplete` frame the `reason` `server_stopping`.

**Tests:** `compliance/stream-shutdown.test.ts › ends the stream with stream_incomplete and server_stopping, closes it, and stops within ten seconds`, `› names the last event the stream sent as the cursor of its closing frame`.

### `instance/stop-stream-cursor`

When the server ends an event stream because it is stopped, the server MUST give the `stream_incomplete` frame the id of the last event the stream sent as its `cursor`, or `null` when the stream sent none.

**Reason:** every event after the cursor is still in the log, so the client's recovery is the same as for any other `stream_incomplete`: connect again from it.

**Tests:** `compliance/stream-shutdown.test.ts › ends the stream with stream_incomplete and server_stopping, closes it, and stops within ten seconds`, `› names the last event the stream sent as the cursor of its closing frame`.

### `instance/stop-frame-no-id`

When the server ends an event stream because it is stopped, the server MUST NOT give the `stream_incomplete` frame an `id:`.

**Tests:** `compliance/stream-shutdown.test.ts › ends the stream with stream_incomplete and server_stopping, closes it, and stops within ten seconds`, `› names the last event the stream sent as the cursor of its closing frame`.

### `instance/stop-closes-stream`

When the server has sent the `stream_incomplete` frame on a stream because it is stopped, the server MUST close the stream.

**Tests:** `compliance/stream-shutdown.test.ts › ends the stream with stream_incomplete and server_stopping, closes it, and stops within ten seconds`.

### `instance/stop-waits-for-work`

When the server is stopped, the server MUST let the bulk action, the housekeeping runs and the webhook delivery attempts in flight finish before it closes its storage, unless one outlives the stop's wait for it.

**Reason:** a run or an attempt cut off mid-write leaves its record unwritten. An attempt the stop's wait cuts off stays `pending` and is made again after the next start.

**Tests:** `compliance/stop-waits-for-work.test.ts › lets the bulk action and the housekeeping run finish before the storage closes, and exits 0`, `compliance/stop-webhook.test.ts › records a webhook delivery released by shutdown before closing storage`.

### `instance/stop-exit-clean`

When the server is stopped on `SIGTERM` or `SIGINT` and the server and its storage have closed, the server MUST exit with status 0.

**Reason:** a stop that the runtime kills is read as a crash.

**Tests:** `compliance/instance-lifecycle.test.ts › exits with status 0 within nine seconds when stopped on %s`, `› exits with status 0 within nine seconds when stopped with an event stream open`.

### `instance/stop-exits-in-time`

When the server is stopped on `SIGTERM` or `SIGINT`, the server MUST exit within nine seconds of the signal, also while its backup folder does not answer.

**Reason:** the grace a container runtime gives a stopped process is ten seconds by default, and nine leaves one for the runtime.

**Tests:** `compliance/backup-folder.test.ts › serves while its backup folder does not answer, stops in time, and takes the folder by itself once it answers`, `compliance/instance-lifecycle.test.ts › exits with status 0 within nine seconds when stopped on %s`, `› exits with status 0 within nine seconds when stopped with an event stream open`, `compliance/stream-shutdown.test.ts › ends the stream with stream_incomplete and server_stopping, closes it, and stops within ten seconds`.

### `instance/stop-exit-failed-open-request`

If a request that was open at the signal is still open when the server's wait for requests ends, then the server MUST exit with status 1.

**Reason:** a request that never ends cannot be waited for, so the stop is a failure the supervisor can see.

**Tests:** `compliance/instance-lifecycle.test.ts › exits with status 1, not 0, when a request in flight is still open at the end of the stop's wait`.

### `instance/stop-ends-unread-response`

If a client takes nothing more of a response the server was already sending when it was stopped, then the server MUST end that connection before its wait for requests ends.

**Reason:** a client that has stopped reading has nothing left to wait for, so the stop ends as one with no request open does, with status 0.

**Tests:** `compliance/unread-response.test.ts › does not hold back a stop once the client takes nothing: the server exits with status 0`.

### `instance/stop-slow-run-exit-clean`

If a bulk action or a housekeeping run outlives the stop's wait for it while the server and its storage close within theirs, then the server MUST exit with status 0.

**Reason:** the run is resumed at the next start, so it does not make the stop a failure.

**Tests:** `compliance/bulk-job-long.test.ts › exits 0 when a run outlives the stop's wait, and the job is finished once, on the return`, `compliance/stop-webhook.test.ts › exits 0 when an unanswered webhook keeps housekeeping past the stop wait`.

## Long jobs

### `instance/long-job-health`

While the server runs an archive export, an archive restore, an NDJSON export, a bulk action, the blob orphan sweep, version thinning or the retirement of inactive grants, the server MUST answer `GET /health` between two steps of the job, without waiting for the job to end.

**Reason:** a long job that held up other requests would stop every request, `/health` included, for as long as it runs, and a container whose health check waits five seconds restarts a server that is working. The fixture checks the order of the answer and a later step of the job, which the server records, where a time would measure the machine. A restore also holds the write lock, which makes the write probe `degraded` and is not a held process.

**Tests:** `compliance/long-job-health-restore.test.ts › is answered between the first and the last line of an archive restore`, `compliance/long-job-health.test.ts › is answered between two pages of an archive export`, `› is answered between two pages of an NDJSON export`, `› is answered between two chunks of a bulk action`, `› is answered between two pages of the blob orphan sweep`, `› is answered between two pages of version thinning`, `compliance/long-job-health-credentials.test.ts › is answered between two grants of the retirement of inactive grants`.

## Open connections

The public listener holds at most `MARFA_MAX_CONNECTIONS` connections open, and at most `MARFA_MAX_CONNECTIONS_PER_ADDRESS` for one caller address. While a link to Marfa Cloud is linking or linked, the tunnel listener's connections count in the same total (`cloud/tunnel-connections-total`). The private control socket has no bound. Each open connection takes a file descriptor, so at start the server raises its open-file limit as far as the system allows. Where that limit still leaves fewer than 256 descriptors beside `MARFA_MAX_CONNECTIONS`, for the database, blob files, outbound sockets and the connections being turned away, the server lowers both caps to fit and logs the caps it holds. A cap named below is the cap the server holds.

### `instance/connections-listener-cap`

While the public listener holds `MARFA_MAX_CONNECTIONS` connections open, when another connection arrives, the server MUST end it before it reads a request, answering `503 too_many_connections` with a `Retry-After` of 5 unless 64 turned-away connections are already being answered or the answer cannot be written within one second, when it closes the connection with no answer.

**Reason:** A `503` tells a client that the server, and not its request, cannot take the connection now, and a client already retries a `5xx` without counting it against a write (`queue-and-verdicts/environmental-uncounted`). The bound on answers being written keeps a flood of refused connections from holding the descriptors the cap protects.

**Tests:** `compliance/connection-caps.test.ts › turns a connection away past the listener's cap and serves again once one closes`.

### `instance/connections-listener-freed`

When an open connection on the public listener ends, the server MUST serve a new connection that the listener's cap had turned away.

**Tests:** `compliance/connection-caps.test.ts › turns a connection away past the listener's cap and serves again once one closes`.

### `instance/connections-address-cap`

While one caller address holds `MARFA_MAX_CONNECTIONS_PER_ADDRESS` connections open on the public listener, when that address opens another, the server MUST end it before it reads a request, answering `503 too_many_connections` with a `Retry-After` of 5 unless 64 turned-away connections are already being answered or the answer cannot be written within one second, when it closes the connection with no answer.

**Reason:** One caller, or one program that leaks connections, cannot take every place the listener has.

**Tests:** `compliance/connection-caps.test.ts › turns an address away past its share and serves the same address again once one closes`.

### `instance/connections-address-own`

While one caller address is held at its cap of connections, the server MUST serve a connection from another address.

**Tests:** `compliance/connection-caps.test.ts › turns an address away past its share and serves the same address again once one closes`.

### `instance/connections-proxy-total`

Where the server believes the forwarded address of a peer, the server MUST count that peer's connections in the listener's cap alone.

**Reason:** A proxy holds one connection for many callers, and the server cannot tell the callers apart before it reads a request, so a per-address cap would hold back every caller behind the proxy.

**Tests:** `compliance/connection-caps.test.ts › counts a believed proxy's connections in the listener's cap alone`.

### `instance/unread-response-ends`

If a client takes nothing of a response for 30 seconds while the server has more of it to send, then the server MUST end the connection.

**Reason:** a connection, and what its response holds, is kept for a client that is still reading. A client takes bytes when its own system does, which can hold some of a response the program has yet to read.

**Tests:** `compliance/unread-response.test.ts › is given up and its connection ended once the client has taken nothing for 30 seconds`.

### `instance/slow-response-whole`

While the server is not stopping and a client's system goes no longer than 30 seconds without taking more of a response, the server MUST go on sending it, however long the whole response takes.

**Reason:** a large file over a slow link takes as long as it takes. A system with a small buffer can make room in large steps, so a program that reads very little can leave its system taking nothing for that long.

**Tests:** `compliance/unread-response.test.ts › arrives whole when the client takes a little at a time for longer than the limit, with a pause inside it`.

## Bodies on the public listener

The public listener reads most request bodies whole before it answers. `POST /blobs`, `POST /restore`, `PUT /profile/avatar` and a delivery to an inbound endpoint stream their bodies instead, under the idle limits their own chapters give.

### `instance/body-deadline`

If the public listener reads a request body whole, other than one sent to `POST /blobs`, `POST /restore`, `PUT /profile/avatar` or an inbound endpoint, and the body has not arrived whole 180 seconds after the request's head, or after the end of its wait where `instance/request-bytes-wait` had it wait before any of its body was read, then the server MUST answer `408 request_timeout`.

**Reason:** a body at the 16 MiB default of `max_bulk_request_bytes` takes about 134 seconds over a 1 Mbit/s link, and 180 seconds allows for that while a client that stops sending cannot hold the memory its body takes. The deadline does not move with the settings: an owner who raises `max_bulk_request_bytes` or `max_request_bytes` above about 21 MiB gets bodies that cannot arrive in time over a 1 Mbit/s link, and the descriptions of both settings say so.

**Tests:** `compliance/public-body.test.ts › is answered 408 request_timeout with the connection closed when it has not arrived by the deadline, and is taken when it arrives in time`, `› answers 401 unauthorized to a declared body before any of it is sent, when no credential comes with it`.

### `instance/public-body-declared`

If a request to `POST /owner`, `POST /setup/exchange`, `POST /setup/claim`, `POST /auth/sign-in`, `POST /auth/passkeys/sign-in/options`, `POST /auth/passkeys/sign-in`, `POST /auth/consent`, `POST /oauth/token`, `POST /oauth/revoke`, `POST /oauth/device-authorization`, `POST /auth/device`, `POST /auth/device/check` or `POST /auth/device/consent` declares a body longer than 32768 bytes, then the server MUST answer `413 request_too_large` before it reads any of the body.

**Reason:** these operations judge no credential before they read the body, so any caller can send them, and the general cap, which an owner can set up to a terabyte, would let such a caller make the server hold a body for the whole of the deadline in `instance/body-deadline`. The largest real body at these operations is about half a kilobyte, a consent decision that carries an authorization's signed query, so 32768 bytes leaves room for any. Registration, the other operation of this kind, has a smaller cap of its own (`keys-and-oauth/register-body-cap`).

**Tests:** `compliance/public-body.test.ts › answers 413 to a body over 32768 bytes declared to it, before any of it is sent`.

### `instance/public-body-streamed`

If a request to `POST /owner`, `POST /setup/exchange`, `POST /setup/claim`, `POST /auth/sign-in`, `POST /auth/passkeys/sign-in/options`, `POST /auth/passkeys/sign-in`, `POST /auth/consent`, `POST /oauth/token`, `POST /oauth/revoke`, `POST /oauth/device-authorization`, `POST /auth/device`, `POST /auth/device/check` or `POST /auth/device/consent` sends more than 32768 bytes of body without declaring its length, then the server MUST answer `413 request_too_large`.

**Reason:** a body with no declared length cannot be refused at the head, so the server stops reading at the cap.

**Tests:** `compliance/public-body.test.ts › answers 413 to a body that streams past 32768 bytes to it, and takes one just under it`.

### `instance/request-bytes-wait`

When a request's body would take the bodies of its credential's other requests past 67108864 bytes together, and enough of those are finished with within 20 seconds, the server MUST answer the request as it answers one sent then.

**Reason:** the server holds a body in memory until its request is finished, so the bodies of one credential's requests are bounded together. A client that sends a few large bodies at once sees one answered later and not a refusal. An app's sign-ins count as one credential.

**Tests:** `compliance/request-bytes.test.ts › wait past 64 MiB for the earlier ones to be answered, with all of their time still to arrive, while another credential is answered`.

### `instance/request-bytes-refused`

If a request has waited 20 seconds for room for its body or its answer, then the server MUST answer `429 rate_limited` with a `Retry-After` of 5 and do nothing of what the request asks.

**Reason:** 20 seconds is less than a device waits for an answer, so a device learns that nothing was written, where a longer wait would leave it not knowing. A request that waits for both waits 20 seconds in all.

**Tests:** `compliance/request-bytes.test.ts › are refused 429 rate_limited with Retry-After when they have waited too long for room`, `compliance/answer-bytes.test.ts › have the next large read refused 429 rate_limited with Retry-After when it has waited too long`, `› to writes have the next write refused when they have waited too long, and it does nothing`.

### `instance/request-bytes-own`

While a request of one credential waits under `instance/request-bytes-wait`, the server MUST answer another credential's requests.

**Tests:** `compliance/request-bytes.test.ts › wait past 64 MiB for the earlier ones to be answered, with all of their time still to arrive, while another credential is answered`.

### `instance/request-bytes-small`

While a request of a credential waits under `instance/request-bytes-wait`, the server MUST read a body of that credential's of 65536 bytes or fewer without a wait.

**Reason:** all of an app's devices share one credential, so a short save on one would otherwise wait behind a large one on another. A body this small does not count toward the 67108864 bytes either.

**Tests:** `compliance/request-bytes.test.ts › do not count or wait when they are 64 KiB or less, declared or not`.

### `instance/request-bytes-undeclared`

When a body that declares no length passes 65536 bytes, the server MUST count it toward its credential's 67108864 bytes at all that its operation takes, until it has arrived whole.

**Reason:** the server cannot know how much is still to come. A body counted as it grew could hold a part of the room while it waited for the rest, and two such bodies would wait for each other.

**Tests:** `compliance/request-bytes.test.ts › count from their first 64 KiB when they declare no length, at all their operation takes`.

### `instance/request-bytes-returned`

When a request breaks off before its body is whole, is refused or is answered, the server MUST stop counting its body toward its credential's 67108864 bytes.

**Tests:** `compliance/request-bytes.test.ts › give their bytes back when a request breaks off or is refused`.

### `instance/request-bytes-queued`

While a write waits its turn behind other writes, the server MUST count its body toward its credential's 67108864 bytes, though the client has closed the connection.

**Reason:** the write is still to run and holds its body until it has.

**Tests:** `compliance/request-bytes.test.ts › keep their bytes while the write they ask for is still to run, though their clients have left`.

### `instance/request-bytes-alone`

When a body within its operation's cap is larger than 67108864 bytes, and no other body of its credential's counts toward them, the server MUST read it.

**Reason:** an owner can raise `max_request_bytes` past what one credential may have at once.

**Tests:** `compliance/request-bytes.test.ts › are taken one at a time when one alone is larger than 64 MiB and its operation allows it`.

### `instance/request-bytes-streamed`

While a request of a credential waits under `instance/request-bytes-wait`, the server MUST take that credential's `POST /blobs`.

**Reason:** the server writes an upload to disk as it arrives, so it holds none of it in memory.

**Tests:** `compliance/request-bytes.test.ts › leave a blob upload of the same credential to be taken at once`.

### `instance/request-limit-named`

If the body of a request is larger than the cap its operation takes, then the server MUST give the cap in `limit_bytes`, in the error's `details` or, from an MCP endpoint, in the JSON-RPC error's `data`.

**Reason:** most caps are settings, so a client that cuts its request to fit has to be told the size.

**Tests:** `compliance/request-limit.test.ts › names the cap and the setting that sets it where a body is past it, declared or not`, `› answers an MCP request past the cap with a JSON-RPC error for its id naming the cap, and reads a request under the cap`, `› answers an MCP request past the cap that names no id early with 413 and a JSON-RPC error, as it does a batch`, `› takes a configuration up to the default cap over the private socket while the setting is lower, and names no setting past it`, `compliance/bulk-limits.test.ts › refuses a bulk body over 16 MiB with request_too_large, on both bulk item operations`, `compliance/inbound-bounds.test.ts › stores a body of exactly MARFA_INBOUND_MAX_BYTES and refuses one byte more`, `compliance/owner-avatar.test.ts › accepts an avatar of exactly 2097152 bytes and refuses one byte more`.

### `instance/request-limit-setting`

If the body of a request is larger than a cap that a setting decides, then the server MUST name the setting in `setting`, in the error's `details` or, from an MCP endpoint, in the JSON-RPC error's `data`.

**Tests:** `compliance/request-limit.test.ts › names the cap and the setting that sets it where a body is past it, declared or not`, `› answers an MCP request past the cap with a JSON-RPC error for its id naming the cap, and reads a request under the cap`, `› answers an MCP request past the cap that names no id early with 413 and a JSON-RPC error, as it does a batch`, `compliance/bulk-limits.test.ts › refuses a bulk body over 16 MiB with request_too_large, on both bulk item operations`, `compliance/inbound-bounds.test.ts › stores a body of exactly MARFA_INBOUND_MAX_BYTES and refuses one byte more`.

### `instance/request-limit-no-setting`

If the body of a request is larger than a cap that no setting decides, then the server MUST NOT name a setting in the error's `details`.

**Reason:** a person told of a setting raises it, which would change nothing.

**Tests:** `compliance/request-limit.test.ts › takes a configuration up to the default cap over the private socket while the setting is lower, and names no setting past it`.

### `instance/request-values-cap`

If a JSON body holds more than 4194304 values, counting each object and list as one and no name, then the server MUST answer `413 request_too_large`.

**Reason:** a value takes many times the memory it was sent in once it is read. A body within the 16 MiB default of `max_bulk_request_bytes` holds more only where its values take under four bytes each, as a list of one-digit numbers does.

**Tests:** `compliance/request-bytes.test.ts › are refused 413 request_too_large when one holds more than 4194304 values`.

### `instance/request-values-wait`

When a request's JSON body of more than 65536 bytes would take the bodies of its credential's other requests past 4194304 values together, counted as `instance/request-values-cap` counts them, and enough of those are finished with within 20 seconds, the server MUST answer the request as it answers one sent then.

**Reason:** the values of several bodies take as much memory together as those of one. `instance/request-bytes-refused` says what a longer wait comes to.

**Tests:** `compliance/request-bytes.test.ts › wait for the earlier ones to be answered when they would hold more than 4194304 values together`.

### `instance/body-deadline-closes`

When the server answers `408 request_timeout` to a body that has not arrived by the deadline `instance/body-deadline` gives, the server MUST close the connection.

**Reason:** the rest of the body may still be on its way, and a connection kept open would read it as the next request.

**Tests:** `compliance/public-body.test.ts › is answered 408 request_timeout with the connection closed when it has not arrived by the deadline, and is taken when it arrives in time`.

### `instance/body-deadline-streamed`

While bytes of a `POST /blobs` body keep arriving within the upload's idle limit, the server MUST NOT answer `408 request_timeout`, however long the whole body takes.

**Tests:** `compliance/public-body.test.ts › leaves a blob upload whose parts keep arriving to its own idle limit, past the deadline`.

### `instance/credential-before-body`

If a request with a body is sent to an operation that requires a credential and carries no credential, or one that is malformed, unknown, expired or revoked, and neither `connectors/order-cap-before-credential` nor `mcp/foreign-origin` has it answered first, then the server MUST answer `401 unauthorized` before it reads the body.

**Reason:** a caller with no credential cannot make the server hold a body the operation would refuse once it has arrived.

**Tests:** `compliance/public-body.test.ts › answers 401 unauthorized to a declared body before any of it is sent, when no credential comes with it`, `› answers 401 naming the expiry to a key past its expires_at before any of the body is sent`, `compliance/well-formed-text.test.ts › answers a missing credential 401 before it reads a body holding a surrogate escape with no partner`, `compliance/connector-check-order.test.ts › answers a declared body over the cap 413 before a missing credential's 401, and a missing credential 401 before a body nested too deep`.

### `instance/credential-judged-after-body`

If the credential a request carries is revoked, loses the permission its operation needs, or ends, as a revoked key, a revoked app grant or a signed-out owner browser session does, while the public listener reads the request's body whole, other than a body sent to `POST /blobs`, `POST /restore`, `PUT /profile/avatar` or an inbound endpoint, and the body arrives whole within its size and time limits, then the server MUST answer the request as it answers the same request sent after that change.

**Reason:** a credential the server judged when the head arrived proves nothing about the moment the body is whole, and a caller who sends a body slowly must not keep authority the owner has taken away. A body that does not arrive whole is answered under `instance/body-deadline` or its own refusals.

**Tests:** `compliance/public-body.test.ts › is answered 401 once the body is whole when its key was revoked meanwhile`, `› is answered as a fresh request is once the body is whole when its key lost the permission meanwhile`, `› is answered 401 once the body is whole when the app's grant was revoked meanwhile`, `› is answered 401 once the body is whole when the owner's browser session was signed out meanwhile`, `› is answered 401 once the body is whole when its key was revoked meanwhile, with the rate limiter on`.

### `instance/credential-judged-before-streamed-commit`

If the credential a `POST /blobs` or `PUT /profile/avatar` request carries is revoked while the server is reading the request's body, then the server MUST refuse the request with `401 unauthorized` once the body is whole and valid, and store nothing from it.

**Reason:** these bodies stream, so the server does not judge the caller again when the body is whole, but it judges the caller in the step that stores the upload, and a caller whose authority has ended is not given the result.

**Tests:** `compliance/public-body.test.ts › is refused 401 and stores no avatar when the key was revoked while a profile avatar streamed in`, `› is refused 401 when the key was revoked while a blob streamed in`.

### `instance/bodiless-method-body-unread`

If a `GET`, `HEAD`, `DELETE` or `OPTIONS` request carries a body, then the server MUST answer it without reading the body, as it answers the same request with no body.

**Reason:** no operation takes a body under these methods, so a body cannot change the answer, and the server does not wait for one.

**Tests:** `compliance/public-body.test.ts › is not waited for on a GET, HEAD, DELETE or OPTIONS request, which is answered as it is with no body`.

### `instance/unserved-method-before-body`

If a `POST`, `PUT` or `PATCH` request with a body is sent to a path where no operation takes its method, then the server MUST answer `404 not_found` before it reads the body.

**Tests:** `compliance/public-body.test.ts › is answered 404 not_found before the body when no operation at the path takes the method`.

## Answers a credential has yet to read

The server holds an answer in memory until its last byte is written to the connection, so the answers of one credential are bounded together: those to its reads, and apart from them those to its writes and its calls to `/mcp`. An answer the server sends in parts takes only what it holds at once, and what it reads from disk as it sends it takes none.

### `instance/answer-bytes-wait`

When the answer to a read of more than 65536 bytes would take the answers to its credential's reads that are yet to be read past 67108864 bytes together, and enough of those are read or end within 20 seconds, the server MUST answer the read as it answers one sent then.

**Reason:** the server holds an answer until its client has read it, so those of one credential are bounded together. A client that reads as it asks sees some answered a moment later. `instance/request-bytes-refused` says what a longer wait comes to.

**Tests:** `compliance/answer-bytes.test.ts › have the next one wait past 64 MiB until they are read, while another credential is answered`.

### `instance/answer-bytes-write`

When the answers to a credential's writes and its calls to `/mcp` that are yet to be read leave less than 8388608 of their 67108864 bytes, the server MUST wait for that much before it does what the credential's next one asks.

**Reason:** what a write did cannot be undone, so the server makes sure of room for the answer first, and it cannot know then how large the answer is.

**Tests:** `compliance/answer-bytes.test.ts › to writes have the next write refused when they have waited too long, and it does nothing`.

### `instance/answer-bytes-own`

While a request of one credential waits under `instance/answer-bytes-wait`, the server MUST answer another credential's requests.

**Tests:** `compliance/answer-bytes.test.ts › have the next one wait past 64 MiB until they are read, while another credential is answered`.

### `instance/answer-bytes-returned`

When the connection an answer is sent on ends, the server MUST stop counting the answer toward its credential's 67108864 bytes.

**Tests:** `compliance/answer-bytes.test.ts › stop counting when their connection ends`.

### `instance/answer-bytes-small`

While a read of a credential waits under `instance/answer-bytes-wait`, the server MUST answer that credential's writes, its reads whose answers are 65536 bytes or fewer, and its `GET /events`, `GET /export` and `GET /blobs/{hash}`, without a wait.

**Reason:** all of an app's devices share one credential, so a save on one would otherwise wait behind what another is slow to read.

**Tests:** `compliance/answer-bytes.test.ts › leave a save, a small answer, a blob, an export and an event stream to be answered at once`.

## The root in a browser

The one address answers a page or the description by what the caller asks for in `Accept`.

### `instance/root-page`

When the server does not refuse `GET /` and the request carries an `Accept` that names `text/html` and either does not name `application/json` or names it after `text/html`, the server MUST answer `200` with an HTML page.

**Reason:** a person who opens the server's address in a browser was handed the instance's description as raw JSON, with nothing in it to read and nothing to do next.

**Tests:** `compliance/instance.test.ts › answers a browser at the root with a page and a program with the JSON`, `› answers a page when text/html comes before application/json, and the description when it comes after or when the request names neither`.

### `instance/root-description`

When the server does not refuse `GET /` and the request carries no `Accept`, or an `Accept` that does not name `text/html`, or one that names `application/json` before `text/html`, the server MUST answer `200` with the description.

**Reason:** a program asking for the description must never be handed a page, and `*/*`, which is what a program sends by default, is the description.

**Tests:** `compliance/instance.test.ts › answers a browser at the root with a page and a program with the JSON`, `› answers a page when text/html comes before application/json, and the description when it comes after or when the request names neither`.

### `instance/root-vary`

The server MUST send a `Vary` header that names `Accept` on every answer to `GET /` and `HEAD /`, a refusal included.

**Reason:** the one address answers a page or the description by what the caller asks for, and a cache must not hand one the other's, nor a refusal to a caller it was not meant for.

**Tests:** `compliance/instance.test.ts › answers a browser at the root with a page and a program with the JSON`, `› sends Vary: Accept on a refusal at the root as on the answers it varies`.

### `instance/root-page-signed-in`

When the server answers `GET /` with an HTML page to a request that carries the owner's live browser session, the server MUST name the owner's username on the page.

**Reason:** a person who signs in is sent to the root, and a page that still asks them to sign in tells them nothing about what happened.

**Tests:** `compliance/owner-pages.test.ts › names the signed-in owner at the root, with the passkeys page and sign-out, and asks anyone else to sign in`.

### `instance/root-page-signed-in-ways`

When the server answers `GET /` with an HTML page to a request that carries the owner's live browser session, the server MUST put on the page a link to `/auth/owner/passkeys` and a form that posts to `/auth/sign-out`.

**Reason:** Marfa has no owner console, so the passkeys page and signing out are all a signed-in browser can do here.

**Tests:** `compliance/owner-pages.test.ts › names the signed-in owner at the root, with the passkeys page and sign-out, and asks anyone else to sign in`.

### `instance/root-page-session-unused`

When the server answers `GET /` with an HTML page to a request that carries the owner's live browser session, the server MUST NOT send a `Set-Cookie` header.

**Reason:** Looking at the root is not a use of the session, so it neither extends the session nor sends its cookie again.

**Tests:** `compliance/owner-pages.test.ts › sends a signed-in browser no cookie from the root`.

### `instance/root-page-signed-out`

When the server answers `GET /` with an HTML page to a request that carries no live owner browser session, the server MUST put on the page a link to `/auth/sign-in`.

**Tests:** `compliance/owner-pages.test.ts › names the signed-in owner at the root, with the passkeys page and sign-out, and asks anyone else to sign in`.

## Pages

The root is not the only page. The sign-in, consent and device approval pages are pages too, and so is what a refusal or an unserved path renders for a request that accepts `text/html`.

### `instance/page-policy`

When the server answers with an HTML page, a page a refusal renders and one given before any operation has run included, the server MUST send a `Content-Security-Policy`.

**Reason:** the sign-in, consent, device approval and error pages act on the owner's signed-in session, so a policy limits what an injection into one of them can do. A refusal renders a page like any other, so a refusal a middleware makes before any operation has run carries the policy too.

**Tests:** `compliance/page-policy.test.ts › sends a content security policy with every HTML page and a nonce of its own with each`, `compliance/instance.test.ts › sends the page policy on the page a refusal renders, and none on the refusal a program is sent`.

### `instance/page-policy-nonce-only`

The server MUST write the `Content-Security-Policy` of an HTML page so that it allows a script or a style only when it carries the nonce the policy names.

**Reason:** no script or style source is allowed by origin, `'self'` included, because the same origin serves a blob's bytes at its link without a credential and under the type its uploader named, and a source allowed by origin would run them. A blob's bytes are not a page of this server and keep the policy of `blobs/download-sandbox`.

**Tests:** `compliance/page-policy.test.ts › sends a content security policy with every HTML page and a nonce of its own with each`, `compliance/instance.test.ts › names in its policy the one nonce its page carries, a new one on each answer at one address`.

### `instance/page-policy-default-none`

The server MUST write the `Content-Security-Policy` of an HTML page with `default-src 'none'`.

**Tests:** `compliance/page-policy.test.ts › sends a content security policy with every HTML page and a nonce of its own with each`.

### `instance/page-policy-images-other`

When the server writes the `Content-Security-Policy` of an HTML page, the server MUST write the page's `img-src` as `data:`, whether or not the page has a `connect-src`.

**Reason:** no page shows a picture from the server's address, so none has a reason to load an image from it.

**Tests:** `compliance/page-policy.test.ts › sends a content security policy with every HTML page and a nonce of its own with each`.

### `instance/page-policy-json-none`

When the server answers the root or a refusal as JSON, the server MUST NOT send a `Content-Security-Policy` on it.

**Reason:** the policy is the page's, and a JSON answer is not a page.

**Tests:** `compliance/page-policy.test.ts › sends a content security policy with every HTML page and a nonce of its own with each`, `compliance/instance.test.ts › sends the page policy on the page a refusal renders, and none on the refusal a program is sent`.

### `instance/page-nonce-fresh`

The server MUST name in the `Content-Security-Policy` of each HTML page a nonce of its own, different from the nonce of every other page it answers.

**Reason:** a nonce that repeats across responses can be read from one page and carried by an injection into the next.

**Tests:** `compliance/page-policy.test.ts › sends a content security policy with every HTML page and a nonce of its own with each`, `compliance/instance.test.ts › sends the page policy on the page a refusal renders, and none on the refusal a program is sent`, `› names in its policy the one nonce its page carries, a new one on each answer at one address`.

### `instance/page-nonce-carried`

When the server answers with an HTML page, the server MUST carry in the page the nonce its own policy names, and no other.

**Reason:** a page that carries another nonce does not work under its policy.

**Tests:** `compliance/instance.test.ts › names in its policy the one nonce its page carries, a new one on each answer at one address`.

## The page that opens an item in an app

`GET /i/{id}` is the address an item's `https` link names. The page it answers hands the browser over to the item's `marfa://` link, and it is the same page for every item, so it shows nothing of the item, not even whether the item exists. In this section an item's id is well formed when it is a lowercase UUIDv7, the form `GET /items/{id}` accepts, and the item's `marfa://` link is `marfa://<instance_id>/<id>`, where `<instance_id>` is the `instance_id` the description at `GET /` answers.

### `instance/item-page-link`

When `GET /i/{id}` names a well-formed id, the server MUST answer `200` with an HTML page that carries a link to the item's `marfa://` link.

**Reason:** an item's `https` link opens in whichever app the owner chose for `marfa://` links, and a page is how a browser hands a link over to an app.

**Tests:** `compliance/item-page.test.ts › answers a well-formed id with a page that links to marfa://<instance_id>/<id>`.

### `instance/item-page-opens-at-once`

When `GET /i/{id}` names a well-formed id, the server MUST put in the page a refresh with no delay to the item's `marfa://` link.

**Reason:** a person who follows an `https` link expects the app to open without a second click, and a refresh does that with no script.

**Tests:** `compliance/item-page.test.ts › answers a well-formed id with a page that links to marfa://<instance_id>/<id>`.

### `instance/item-page-no-app`

When `GET /i/{id}` names a well-formed id, the server MUST put in the page a line that says what it means when nothing opens: that no app on the device opens Marfa links.

**Reason:** a browser that has no app for `marfa://` shows nothing, and the page is the only place to say why.

**Tests:** `compliance/item-page.test.ts › answers a well-formed id with a page that links to marfa://<instance_id>/<id>`.

### `instance/item-page-same-answer`

When `GET /i/{id}` names a well-formed id, the server MUST answer the same status, headers and page for an item that exists, one in the trash, one that was purged and an id no item has had, apart from the id, the nonce, the request id and the date.

**Reason:** a stranger who can open the address must learn nothing of what the instance holds. The server answers from the text of the address alone and never reads the item.

**Tests:** `compliance/item-page.test.ts › answers an item that exists, a trashed one, a purged one and an id never used with one page`.

### `instance/item-page-same-signed-in`

When `GET /i/{id}` names a well-formed id, the server MUST answer a request that carries the owner's live browser session as it answers one that carries none, apart from the id, the nonce, the request id and the date.

**Reason:** the page shows nothing of the item to anyone, the owner included, because Marfa has no web view of an item and a page that read the session would be one more path to what the instance holds.

**Tests:** `compliance/item-page.test.ts › answers a signed-in browser as it answers a stranger`.

### `instance/item-page-malformed`

If `GET /i/{text}` names text that is not a well-formed id, a trailing slash, another path segment, a percent-encoded id, no id and a very long one included, then the server MUST answer `404` with an HTML page.

**Reason:** the answer is decided by the text alone, so the server never looks anything up for it.

**Tests:** `compliance/item-page.test.ts › answers text that is not a well-formed id with a 404 page`.

### `instance/item-page-malformed-unechoed`

If `GET /i/{text}` names text that is not a well-formed id, then the server MUST answer the same page whatever the text, apart from the nonce.

**Reason:** a page that echoed text from an address would let anyone who can share a link write on it.

**Tests:** `compliance/item-page.test.ts › answers text that is not a well-formed id with a 404 page`.

### `instance/item-page-headers`

When the server answers `GET /i/{text}` with `200` or `404`, the server MUST send `Cache-Control: no-store`, `Referrer-Policy: no-referrer` and `X-Robots-Tag: noindex`.

**Reason:** an item's id is in the address, so the page is kept out of caches and search indexes, and a link on it leaves no referrer.

**Tests:** `compliance/item-page.test.ts › answers a well-formed id with a page that links to marfa://<instance_id>/<id>`, `› answers text that is not a well-formed id with a 404 page`.

### `instance/item-page-query-unread`

When `GET /i/{id}` carries a query string, the server MUST answer as it answers the same address without one, apart from the nonce, the request id and the date.

**Reason:** a query is the one part of an address a sender can fill with anything, and the page reads nothing from it.

**Tests:** `compliance/item-page.test.ts › ignores a query string`.

## An unfinished database

A database file can be left unfinished when a first start stops partway: it holds part of what a first start makes, differs from the server's structure in nothing else, and holds no data.

### `instance/unfinished-completed`

When the server starts on an unfinished database file, the server MUST finish it and start.

**Reason:** nothing is written before a first start has finished, so an unfinished file holds no data, and refusing it would send an owner looking for another build when no other build wrote it.

**Tests:** `compliance/database-file.test.ts › creates the tables it lacks and remains unclaimed until a real claim`.

### `instance/unfinished-ends-fresh`

When the server finishes an unfinished database file, the server MUST then answer as a new instance: unclaimed, with no key, no item and an `instance_id` of its own.

**Tests:** `compliance/database-file.test.ts › creates the tables it lacks and remains unclaimed until a real claim`.

## One server on its files

A database and a blob folder belong to one running server at a time. A second server started on either is refused before it changes anything of the first's, however it names them, and a server that ends, however it ends, leaves nothing that refuses the next.

### `instance/open-database-held`

If the server starts on a database file that another running server has open, then the server MUST refuse to start, whatever control socket, working directory and path to that file it was given.

**Reason:** each server would take the database's blob folder and background work as its own, and the second would empty the uploads the first is receiving. A control socket of its own, a relative path and a path through a symbolic link do not make the file another one, and a control socket both servers share does not make the refusal one about the socket.

**Tests:** `compliance/one-server.test.ts › is refused on the database however its path is written, though it has a control socket of its own, and names the database`, `› is refused on the database, not the control socket, when both have the socket beside the database`, `› is not refused once the running server is killed, and empties the spool it left`.

### `instance/open-blobs-held`

If the server starts on a blob folder that another running server has open, then the server MUST refuse to start, whatever database it was given.

**Reason:** a server empties the files it was receiving when it starts, and those in a folder another server has open are that server's uploads in progress. A server that has only read from a blob folder since it returned does not have it open.

**Tests:** `compliance/one-server.test.ts › is refused on the blob folder though it has a database of its own, and names the folder`.

### `instance/open-database-held-lock-lost`

If the server starts on a database file that another running Marfa server has open, after the file `<database file>.server-lock` beside it was removed or replaced, then the server MUST refuse to start.

**Reason:** a clean-up, a restore by hand or a sync tool can remove the lock file, and SQLite's own mark of an open database still shows the process that has the file, which the server knows as a Marfa server by its program's name. The system reports one process that has the file, so while another program also has it open, the server may be told of that program instead and start.

**Tests:** `compliance/one-server.test.ts › is refused on the database and the blob folder once their lock files are removed or replaced, and leaves the upload in progress, which lands`.

### `instance/open-blobs-held-lock-lost`

If the server starts on a blob folder that another running server has open, after the file `.server-lock` in it was removed or replaced, then the server MUST refuse to start.

**Reason:** the running server locks the folder itself as well as the lock file in it, so a lock file removed or replaced does not set the folder free.

**Tests:** `compliance/one-server.test.ts › is refused on the database and the blob folder once their lock files are removed or replaced, and leaves the upload in progress, which lands`.

### `instance/open-database-other-program`

When the server starts on a database file that a program other than a Marfa server has open, such as a reader holding a snapshot, the server MUST NOT refuse to start for that program.

**Reason:** a backup tool, a `sqlite3` shell or a script may read the database while its server restarts, and a supervisor starts the server again at once. SQLite lets a server and readers share the file through one log.

**Tests:** `compliance/one-server.test.ts › is not refused while another program has the database open, and opens it`, `compliance/database-file.test.ts › leaves the writes in the log while another connection holds a snapshot, and the next start answers every one of them`.

### `instance/open-held-named`

When the server refuses to start under `instance/open-database-held`, `instance/open-blobs-held`, `instance/open-database-held-lock-lost` or `instance/open-blobs-held-lock-lost`, the server MUST name in its log message the database file or the blob folder it was given and say that another server has it open.

**Reason:** the owner stops the other server or gives this one files of its own, and needs to know which.

**Tests:** `compliance/one-server.test.ts › is refused on the database however its path is written, though it has a control socket of its own, and names the database`, `› is refused on the database, not the control socket, when both have the socket beside the database`, `› is refused on the blob folder though it has a database of its own, and names the folder`, `› is refused on the database and the blob folder once their lock files are removed or replaced, and leaves the upload in progress, which lands`.

### `instance/open-database-one-link`

If the server's database file has more than one hard link, then the server MUST refuse to start and say in its log message how many hard links the file has.

**Reason:** a second hard link is a second name for the same file, and SQLite keeps a write-ahead log beside each name it opens a file by. A server started on the other name would write the file through a log of its own while the first writes through its log, and damage it.

**Tests:** `compliance/one-server.test.ts › is refused on a second hard link to the database, and says why`.

### `instance/open-lock-file-mode`

When the server starts and its own account owns the file `<database file>.server-lock` beside its database or the file `.server-lock` in its blob folder, and that file has one hard link and a mode that lets its owner read and write it, the server MUST NOT refuse to start for the rest of the file's mode.

**Reason:** a mount's group setting, such as Kubernetes `fsGroup`, a `chmod -R` or a restore under another mode opens the file to a group, and the server makes it private to its own account again. A lock file that belongs to another account or has a second link still refuses the start, since another server may hold it.

**Tests:** `compliance/one-server.test.ts › is not refused, and makes the lock files private again`.

### `instance/open-held-leaves-files`

If the server refuses to start under `instance/open-database-held`, `instance/open-blobs-held`, `instance/open-database-held-lock-lost` or `instance/open-blobs-held-lock-lost`, then the server MUST leave the running server's database, blob folder and uploads in progress as they were.

**Tests:** `compliance/one-server.test.ts › leaves the running server's upload in progress, which lands once it is let go`, `› is refused on the database and the blob folder once their lock files are removed or replaced, and leaves the upload in progress, which lands`.

### `instance/open-after-end`

When the server starts on a database and a blob folder whose last server has ended, however it ended, the server MUST NOT refuse to start under `instance/open-database-held` or `instance/open-blobs-held`.

**Reason:** a supervisor starts a killed or crashed server again at once, on the same files.

**Tests:** `compliance/one-server.test.ts › is not refused once the running server is killed, and empties the spool it left`.

### `instance/open-needs-log`

If the server's database file cannot keep a write-ahead log, then the server MUST refuse to start and say in its log message that the database cannot keep one.

**Reason:** the server reads while it writes, which SQLite allows only with a write-ahead log, and SQLite keeps the mode a database had when it cannot change it, without an error. A database on a file system that keeps no shared memory, such as some network file systems, cannot keep the log.

**Tests:** `compliance/one-server.test.ts › is refused, saying so, and the same file is opened when it can keep one`.

## Durability

A write the server confirms is one a client may rely on.

### `instance/confirmed-write-durable`

When the server answers a write with a success status, the server MUST have synced that write to stable storage, so that it is present after the machine loses power or the server's process is killed.

**Reason:** a commit that waits for its data to reach the drive, not the operating system's cache, is the only one a power cut or a kernel panic cannot take back. On macOS a plain `fsync` leaves the data in the drive's cache, so the server asks for a full flush there. A page of `POST /items/bulk` or `POST /edges/bulk` is one transaction whatever its `atomic` says, so it pays for one sync.

**Tests:** `compliance/durability.test.ts › syncs each commit in full on every connection`, `› keeps every write it confirmed through kills at random points, and leaves a file that checks out`.

### `instance/announced-write-durable`

The server MUST NOT announce a write, in an event on a stream or in a webhook delivery, before that write is synced to stable storage.

**Reason:** a subscriber acts on what it is told, and a write lost to a power cut after it was announced is one the subscriber holds and the instance does not.

**Tests:** `compliance/durability.test.ts › sends no event for an entry of a best-effort page until the page is answered`.

### `instance/damaged-file-reported`

If a read or a write meets pages of the database file that SQLite cannot read, then the server MUST answer that request `500 internal_error`, report the database `down` in `GET /health` and keep serving.

**Reason:** SQLite keeps no checksum of a page's content, so a changed byte inside a stored value cannot be told from the value. A start does not check the whole file, since `PRAGMA quick_check` reads every page and takes seconds on an instance of 250,000 items; damage to the structure is reported when a request meets it.

**Tests:** `compliance/durability.test.ts › answers 500 for what reads them, reports the database down, and keeps serving`.

## The configuration operations

`GET /config`, `PUT /config` and `PATCH /config` hold the instance's display name, levers and live settings. What a lever does is `types/strict-mode`, `types/source-allowlist` and `types/source-filter`, and the bounds of a retention are `housekeeping/retention-days-range`. That `PUT /config` replaces the configuration whole is `types/config`, and the code a lever missing a member gets is `types/config-lever-missing-field`.

### `instance/config-revision-read`

When a key holding `config.manage` reads or writes `/config`, the server MUST answer an `enforcement_revision` beside the configuration, whether or not `enforcement` is stored.

**Reason:** the three levers are one setting a write replaces whole, so a client that changes one needs to say which `enforcement` it read.

**Tests:** `compliance/enforcement-writes.test.ts › answers an enforcement_revision that changes with the enforcement and not with another setting`.

### `instance/config-revision-equal`

While the `enforcement` the server stores is the same, the server MUST answer the same `enforcement_revision`, whatever other settings change.

**Reason:** a client compares an `enforcement_revision` it read earlier, so equal enforcement that carried another one would refuse a write that loses nothing.

**Tests:** `compliance/enforcement-writes.test.ts › answers an enforcement_revision that changes with the enforcement and not with another setting`.

### `instance/config-revision-changes`

When the stored `enforcement` changes, by `PUT /config`, `PATCH /config` or a restore, the server MUST answer a different `enforcement_revision`.

**Tests:** `compliance/enforcement-writes.test.ts › answers an enforcement_revision that changes with the enforcement and not with another setting`, `› refuses a revision read before a restore added to the enforcement`.

### `instance/config-revision-stale`

If `PUT /config` or `PATCH /config` would change the stored `enforcement` and names an `enforcement_revision` other than the current one, then the server MUST answer `409 version_conflict` with the current one in `details.enforcement_revision`.

**Reason:** the client read the enforcement before another write changed it, and its write would undo an access rule unseen. A `PUT` that leaves `enforcement` out removes it, so it is such a change.

**Tests:** `compliance/enforcement-writes.test.ts › refuses a PATCH naming a revision the enforcement has changed since, and writes nothing of the request`, `› refuses a PUT naming a stale revision, whether it replaces the enforcement or leaves it out`, `› lets one of the writes naming one revision change the enforcement`, `› refuses a revision read before a restore added to the enforcement`.

### `instance/config-revision-stale-unwritten`

If the server refuses a write for a stale `enforcement_revision`, then the server MUST NOT write any setting the body names.

**Tests:** `compliance/enforcement-writes.test.ts › refuses a PATCH naming a revision the enforcement has changed since, and writes nothing of the request`.

### `instance/config-revision-unchanged`

When a `PUT /config` or `PATCH /config` that would leave the stored `enforcement` as it is names an `enforcement_revision` other than the current one, the server MUST NOT refuse it for that.

**Reason:** it can undo nothing, and a body sent back whole carries the `enforcement_revision` it was read with.

**Tests:** `compliance/enforcement-writes.test.ts › takes a write naming a stale revision that leaves the enforcement as it is`.

### `instance/config-revision-optional`

When `PUT /config` or `PATCH /config` names no `enforcement_revision`, the server MUST write the `enforcement` the body asks for, whatever it holds.

**Tests:** `compliance/enforcement-writes.test.ts › takes a write that names no revision, whatever changed since the caller read`.

### `instance/config-revision-invalid`

If `PUT /config` or `PATCH /config` names an `enforcement_revision` that is not a non-empty string, then the server MUST answer `400 validation_error`.

**Tests:** `compliance/enforcement-writes.test.ts › refuses a revision that is not text, writing nothing`.

### `instance/config-name`

When `PUT /config` supplies `name`, the server MUST store it with whitespace at each end removed.

**Tests:** `compliance/instance-config.test.ts › sets, trims, persists and clears the name without changing identity`.

### `instance/config-name-invalid`

If a supplied `name` is empty after trimming, exceeds 200 Unicode code points after trimming, or contains a C0 control, DEL, C1 control or Unicode bidirectional control character, then the server MUST refuse `PUT /config` with `400 validation_error`.

**Tests:** `compliance/instance-config.test.ts › refuses invalid names and keeps the name out of pages on later requests`.

### `instance/config-name-live`

When `PUT /config` has acknowledged a display name, the server MUST use that name in subsequent root descriptions, without requiring a restart.

**Tests:** `compliance/instance-config.test.ts › sets, trims, persists and clears the name without changing identity`, `› refuses invalid names and keeps the name out of pages on later requests`.

### `instance/config-name-durable`

When the server restarts on the same database, the server MUST retain the configured display name.

**Tests:** `compliance/instance-config.test.ts › sets, trims, persists and clears the name without changing identity`.

### `instance/config-name-not-in-pages`

The server MUST NOT include the instance's display name in any HTML page it serves.

**Tests:** `compliance/instance-config.test.ts › refuses invalid names and keeps the name out of pages on later requests`.

### `instance/config-unauthenticated`

If a request that carries no credential, or a credential the instance does not hold, sends `GET /config` or `PUT /config`, then the server MUST answer `401 unauthorized`, whatever a `PUT` body within the request cap holds.

**Tests:** `compliance/instance-config.test.ts › answers 401 unauthorized to both operations for no credential and for a key the instance does not hold`, `› asks for a credential, then config.manage, before it reads the body`.

### `instance/config-management-no-bypass`

If a credential holding `instance.read` but not `config.manage` sends `GET /config` or `PUT /config`, then the server MUST answer `403 forbidden` with `details.required_scope` `config.manage`.

**Reason:** `instance.read` does not imply configuration access; the general permission boundary is `types/config-permission`.

**Tests:** `compliance/instance-config.test.ts › refuses both operations without config.manage and serves them when it is granted`.

### `instance/config-permission-first`

If a key without `config.manage` sends `PUT /config` with a body within the request cap that is also wrong, then the server MUST answer `403 forbidden` rather than refuse the body.

**Tests:** `compliance/instance-config.test.ts › asks for a credential, then config.manage, before it reads the body`.

### `instance/config-takes-back-read`

When a key holding `config.manage` sends `PUT /config` with a body that is otherwise valid and carries the `instance_id` a `GET /config` answered, the server MUST answer `200`.

**Reason:** the use of an operation that replaces the whole is to read the configuration, change one lever and send it back, and an identity that the read hands over must not be refused as an unknown key.

**Tests:** `compliance/schema-enforcement.test.ts › takes a body back as read, and refuses one addressed elsewhere`, `compliance/instance-config.test.ts › leaves the identity the root answers as it was after any PUT, refused ones included`.

### `instance/config-wrong-identity`

If a key holding `config.manage` sends `PUT /config` with a body that is otherwise valid and names an `instance_id` other than the instance's own, then the server MUST answer `400 validation_error` with `details.errors[0].path` `/instance_id`.

**Reason:** a backup script pointed at the wrong host must not be answered `200`.

**Tests:** `compliance/schema-enforcement.test.ts › takes a body back as read, and refuses one addressed elsewhere`, `compliance/instance-config.test.ts › reads the body's shape before the identity, so a body wrong in both is refused for its shape`.

### `instance/config-wrong-identity-keeps`

When the server refuses a `PUT /config` for an `instance_id` other than the instance's own, the server MUST keep the stored configuration as it was.

**Tests:** `compliance/schema-enforcement.test.ts › takes a body back as read, and refuses one addressed elsewhere`, `compliance/instance-config.test.ts › leaves the identity the root answers as it was after any PUT, refused ones included`.

### `instance/config-empty-identity`

If a key holding `config.manage` sends `PUT /config` with an `instance_id` that is the empty string, then the server MUST answer `400 validation_error` with `details.errors[0].path` `/instance_id`, without the instance's own identity in the answer.

**Reason:** the refusal for an identity that names another instance says which instance this is, so an answer without it shows the body was refused for its shape.

**Tests:** `compliance/instance-config.test.ts › refuses an empty identity by the schema, naming instance_id`.

### `instance/config-shape-before-identity`

If a key holding `config.manage` sends `PUT /config` with a body that has a key the server does not know, a retention outside its range or a lever of the wrong shape, and names an `instance_id` other than the instance's own, then the server MUST answer `400 validation_error` for the body's shape, with no error naming `instance_id`.

**Tests:** `compliance/instance-config.test.ts › reads the body's shape before the identity, so a body wrong in both is refused for its shape`.

### `instance/config-missing-field-before-identity`

If a key holding `config.manage` sends `PUT /config` with a lever that lacks a member it requires and an `instance_id` other than the instance's own, then the server MUST answer `400 missing_required_field` with `details.field` naming the member's path.

**Tests:** `compliance/instance-config.test.ts › names a lever's missing field before the identity too`.

### `instance/config-unknown-key-path`

If a key holding `config.manage` sends `PUT /config` with a key at the top level of the body that the server does not know, then the server MUST answer `400 validation_error` naming the key in `details.unknown_body_fields`.

**Reason:** a key one letter wrong, such as `trash_retention_day`, must not be dropped while the answer is `200`, because that would erase every override the instance held.

**Tests:** `compliance/schema-enforcement.test.ts › refuses a configuration key it does not know, and keeps the configuration`, `compliance/instance-config.test.ts › reads the body's shape before the identity, so a body wrong in both is refused for its shape`.

### `instance/config-unknown-key-patch`

If a key holding `config.manage` sends `PATCH /config` with a key at the top level of the body that the server does not know, then the server MUST answer `400 validation_error` naming the key in `details.unknown_body_fields`, and store none of the write.

**Reason:** a setting the server no longer has, or an old name for one, is refused plainly instead of being taken and ignored.

**Tests:** `compliance/settings-seed.test.ts › starts with a row the server has no setting for, leaves it out of the configuration, and refuses it in a write`.

### `instance/stored-setting-unknown`

If the settings table holds a row for a setting the server does not have when the server starts, then the server MUST start, leave the row out of `GET /config` and `GET /config/settings`, and keep the row.

**Reason:** a database that outlives a build must not stop the server over a setting nobody reads, and the row is not the server's to delete.

**Tests:** `compliance/settings-seed.test.ts › starts with a row the server has no setting for, leaves it out of the configuration, and refuses it in a write`.

### `instance/config-clear-keeps-identity`

When a key holding `config.manage` sends `PUT /config` with `{}`, the server MUST go on answering the instance's `instance_id` at `GET /config`.

**Reason:** the identity is not configuration, so the clear does not remove it.

**Tests:** `compliance/schema-enforcement.test.ts › PUT replaces the configuration wholesale and GET reads it back`, `compliance/instance-config.test.ts › reads back each setting that has been set, and no field for one that has not`.

### `instance/config-read-set`

When a key holding `config.manage` sends `GET /config`, the server MUST answer each setting that has been set with the value last written, including `enforcement` with its three levers.

**Tests:** `compliance/instance-config.test.ts › reads back each setting that has been set, and no field for one that has not`.

### `instance/config-read-unset-absent`

When a key holding `config.manage` sends `GET /config`, the server MUST leave out the field of each setting that has not been set.

**Reason:** an instance that has set nothing answers its `instance_id` and `enforcement_revision` alone.

**Tests:** `compliance/instance-config.test.ts › reads back each setting that has been set, and no field for one that has not`.

### `instance/config-omitted-removed`

When a key holding `config.manage` sends `PUT /config` with a body that leaves out a setting an earlier `PUT` set, the server MUST remove that setting, so that `GET /config` answers no field for it.

**Reason:** a setting left out goes back to its default.

**Tests:** `compliance/instance-config.test.ts › takes away each setting a later PUT leaves out`.

### `instance/config-patch-merges`

When a key holding `config.manage` sends `PATCH /config`, the server MUST set each setting the body names to the value sent, leave every setting the body does not name as it was, and answer the configuration as stored beside the instance's identity.

**Reason:** `PUT /config` replaces the whole, so two callers that each read the configuration, change one setting and send it back undo each other. A patch names only what it changes.

**Tests:** `compliance/instance-config.test.ts › changes only the settings a PATCH names, so a second caller's change is not undone`.

### `instance/config-patch-clears`

When a key holding `config.manage` sends `PATCH /config` with a setting set to `null`, the server MUST remove that setting, so that `GET /config` answers no field for it and leaves the other settings as they were.

**Tests:** `compliance/instance-config.test.ts › changes only the settings a PATCH names, so a second caller's change is not undone`.

### `instance/config-patch-refused`

If a key holding `config.manage` sends `PATCH /config` with a key the server does not know, a retention outside its range or an `instance_id` other than the instance's own, then the server MUST answer `400 validation_error` and keep the stored configuration.

**Tests:** `compliance/instance-config.test.ts › refuses a PATCH it would refuse as a PUT, and keeps the configuration`.

### `instance/config-audit`

When the server accepts `PUT /config`, the server MUST record an audit entry with the `action` `config.update`, the `resource_type` `config` and as `key_id` the credential that wrote: the key's id, the sign-in ID `GET /grants` lists for an app, or `local:process` for the private local process.

**Tests:** `compliance/instance-config.test.ts › records a config.update audit entry for the key that wrote, and none for a refused write`.

### `instance/config-refused-no-audit`

When the server refuses `PUT /config`, the server MUST NOT record a `config.update` audit entry.

**Reason:** a refused body wrote nothing, so there is nothing to record.

**Tests:** `compliance/instance-config.test.ts › records a config.update audit entry for the key that wrote, and none for a refused write`.

### `instance/config-query-key`

If a key holding `config.manage` sends `GET /config` or `PUT /config` with a query key, then the server MUST answer `400 validation_error`.

**Tests:** `compliance/instance-config.test.ts › refuses a query key on both operations`.

### `instance/config-query-key-order`

If a request to `GET /config` or `PUT /config` carries a query key, then the server MUST answer `401 unauthorized` to no credential or one it does not hold, and `403 forbidden` to a credential without `config.manage`, before it refuses the query key.

**Tests:** `compliance/instance-config.test.ts › asks for a credential, then config.manage, before it reads the query, so a query key is refused 401, then 403, then 400`.

### `instance/config-cap-refused`

If a key holding `config.manage` sends `PUT /config` with a body larger than the request cap, then the server MUST answer `413 request_too_large`.

**Reason:** no setting bounds its own size, so the lists in a lever are held only by the cap on the body, which is 1048576 bytes unless `max_request_bytes` sets another.

**Tests:** `compliance/instance-config.test.ts › refuses a body past the request cap with 413 request_too_large, and keeps the configuration`.

### `instance/config-cap-keeps`

When the server refuses a `PUT /config` for a body larger than the request cap, the server MUST keep the stored configuration as it was.

**Tests:** `compliance/instance-config.test.ts › refuses a body past the request cap with 413 request_too_large, and keeps the configuration`.

### `instance/config-cap-private-socket`

While `max_request_bytes` is below 1048576, the server MUST NOT answer `413` to a `PATCH /config` of at most 1048576 bytes that arrives over the private control socket.

**Reason:** the cap can be set too small for the body that would raise it.

**Tests:** `compliance/request-limit.test.ts › takes a configuration up to the default cap over the private socket while the setting is lower, and names no setting past it`.

### `instance/config-at-cap-accepted`

When a key holding `config.manage` sends `PUT /config` with an otherwise valid body of exactly the request cap, the server MUST accept it.

**Tests:** `compliance/instance-config.test.ts › refuses a body past the request cap with 413 request_too_large, and keeps the configuration`.

## Private control socket at boot

### `instance/control-stale-restart`

When the configured private control socket path holds a socket that refuses connections, the server MUST replace that socket and start its private control listener.

**Tests:** `compliance/control-socket.test.ts › starts on the same control socket after SIGKILL`.

### `instance/control-live-refused`

When another listener accepts connections at the configured private control socket path, the server MUST refuse to start without disrupting that listener.

**Tests:** `compliance/control-socket.test.ts › refuses a live control socket and preserves its listener`.

### `instance/control-start-concurrent`

When multiple processes concurrently start their private control listeners on the same stale socket path, the server MUST allow at most one process to start successfully.

**Tests:** `compliance/control-socket.test.ts › allows only one concurrent restart on a stale control socket`.

### `instance/control-close-excludes-start`

While another process is closing its private control listener at the configured socket path, the server MUST refuse to start its own private control listener at that path until the closing process finishes its socket cleanup.

**Tests:** `compliance/control-socket-close.test.ts › refuses startup until a closing listener has finished its socket cleanup`.

### `instance/control-nonsocket-refused`

When the configured private control socket path holds a file that is not a socket, the server MUST refuse to start without removing that file.

**Tests:** `compliance/control-socket.test.ts › refuses a non-socket control path and preserves its contents`.

## Test hooks

A test hook is a route on the private control socket that moves the server's clock or sets a fault, or a setting that starts the server at another time or contract version, or with a folder on another kind of file system. The conformance harness drives them through the target interface (`conformance/TARGET-INTERFACE.md`, "The adapter"). They exist only to test the server, so a release build does not contain them, and each rule here keeps them out of an instance that holds data.

### `instance/test-hooks-off`

While `MARFA_TEST_HOOKS` is not true, the server MUST NOT serve a test hook on any listener.

**Reason:** a test hook can move the clock and hold a housekeeping job, which an instance that holds data must never allow.

**Tests:** `compliance/test-hooks.test.ts › serves no test hook on any listener while MARFA_TEST_HOOKS is not true`.

### `instance/test-hooks-http`

The server MUST NOT serve a test hook on its HTTP listener, whatever `MARFA_TEST_HOOKS` holds.

**Tests:** `compliance/test-hooks.test.ts › serves no test hook on the HTTP listener, even with MARFA_TEST_HOOKS true`.

### `instance/test-hooks-not-built`

If `MARFA_TEST_HOOKS` is true when the server starts and the server was built without test hooks, then the server MUST refuse to start and name `MARFA_TEST_HOOKS`.

**Reason:** the fault registry, the clock offset and the test routes are compiled into a server only when it is built with the cargo feature `test-hooks`. A release build leaves them out, so an instance that holds data has no code a hook could reach. A setting that cannot take effect is refused, never ignored.

**Tests:** `compliance/hook-free-server.test.ts › refuses to start with MARFA_TEST_HOOKS true and names the setting`.

### `instance/test-clock-offset-needs-hooks`

If `MARFA_TEST_CLOCK_OFFSET_MS` is greater than 0 and `MARFA_TEST_HOOKS` is not true when the server starts, then the server MUST refuse to start and name `MARFA_TEST_CLOCK_OFFSET_MS`.

**Tests:** `compliance/test-hooks.test.ts › refuses a clock offset without MARFA_TEST_HOOKS, naming the setting`.

### `instance/test-clock-offset`

Where `MARFA_TEST_CLOCK_OFFSET_MS` is set, the server MUST read the time as that many milliseconds later than the system clock.

**Tests:** `compliance/test-hooks.test.ts › reads the time as MARFA_TEST_CLOCK_OFFSET_MS later than the system clock`.

### `instance/test-clock-sign-in`

While `MARFA_TEST_HOOKS` is true, the server MUST answer a sign-in's `created_at` as the time the server reads.

**Reason:** a browser session carries a time the server later compares with its clock. If it kept the system's time, moving the clock would put the two out of step.

**Tests:** `compliance/test-hooks.test.ts › stamps a sign-in with the time the server reads`.

### `instance/test-clock-forward`

If `advance_ms` asks the clock to move back, then the server MUST refuse and keep the time it reads.

**Reason:** an advance is time passing, which never runs back. A clock set back is `jump_ms`.

**Tests:** `compliance/test-hooks.test.ts › refuses to move the clock back, and keeps the time it reads`.

### `instance/test-contract-version-needs-hooks`

If `MARFA_TEST_CONTRACT_VERSION` is set and `MARFA_TEST_HOOKS` is not true when the server starts, then the server MUST refuse to start and name `MARFA_TEST_CONTRACT_VERSION`.

**Tests:** `compliance/test-hooks.test.ts › refuses a contract version without MARFA_TEST_HOOKS, naming the setting`.

### `instance/test-contract-version`

Where `MARFA_TEST_CONTRACT_VERSION` is set, the server MUST name that version as the root's `contract`, in `X-Marfa-Contract` and as the document's `info.version`.

**Reason:** A harness shows what a change of contract does to what the server kept, such as a stored answer to a repeated request, by restarting the server onto the next version.

**Tests:** `compliance/test-hooks.test.ts › names MARFA_TEST_CONTRACT_VERSION as the contract in the root, the header and the document`.

### `instance/test-release-needs-hooks`

If `MARFA_TEST_RELEASE` is set and `MARFA_TEST_HOOKS` is not true when the server starts, then the server MUST refuse to start and name `MARFA_TEST_RELEASE`.

**Tests:** `compliance/test-hooks.test.ts › refuses a release without MARFA_TEST_HOOKS, naming the setting`, `compliance/hook-free-server.test.ts › refuses a release and names the setting, where a hooked server takes it`.

### `instance/test-release-form`

If `MARFA_TEST_RELEASE` is not three whole numbers joined by dots, then the server MUST refuse to start and name `MARFA_TEST_RELEASE`.

**Tests:** `compliance/test-hooks.test.ts › refuses a release that does not read as one, naming the setting`.

### `instance/test-release`

Where test hooks are on and `MARFA_TEST_RELEASE` names a release, the server MUST name that release as the root's `version`, the overview's `instance.version`, the metrics' `process.version`, the `release` of `GET /update` and the version in the MCP `serverInfo`.

**Reason:** every server a harness boots is a development build, which takes any plugin, so a fixture can reach a rule bound to a release, such as a plugin that needs a newer Marfa, only on a server that runs a release.

**Tests:** `compliance/test-hooks.test.ts › names MARFA_TEST_RELEASE as the version everywhere the server names its release, and judges updates against it`.

### `instance/test-release-update`

Where test hooks are on and `MARFA_TEST_RELEASE` names a release, the server MUST read a published release as newer only if it is newer than that release and than the build's.

**Tests:** `compliance/test-hooks.test.ts › names MARFA_TEST_RELEASE as the version everywhere the server names its release, and judges updates against it`.

### `instance/test-no-locks-needs-hooks`

If `MARFA_TEST_NO_LOCKS` is set and `MARFA_TEST_HOOKS` is not true when the server starts, then the server MUST refuse to start and name `MARFA_TEST_NO_LOCKS`.

**Tests:** `compliance/test-hooks.test.ts › refuses a folder with no locks without MARFA_TEST_HOOKS, naming the setting`, `compliance/hook-free-server.test.ts › refuses a folder with no locks, a folder on a network share and a file of macOS's answers, naming each setting`.

### `instance/test-network-share-needs-hooks`

If `MARFA_TEST_NETWORK_SHARE` is set and `MARFA_TEST_HOOKS` is not true when the server starts, then the server MUST refuse to start and name `MARFA_TEST_NETWORK_SHARE`.

**Tests:** `compliance/test-hooks.test.ts › refuses a folder on a network share without MARFA_TEST_HOOKS, naming the setting`, `compliance/hook-free-server.test.ts › refuses a folder with no locks, a folder on a network share and a file of macOS's answers, naming each setting`.

### `instance/test-macos-access-needs-hooks`

If `MARFA_TEST_MACOS_ACCESS` is set and `MARFA_TEST_HOOKS` is not true when the server starts, then the server MUST refuse to start and name `MARFA_TEST_MACOS_ACCESS`.

**Tests:** `compliance/test-hooks.test.ts › refuses a file of macOS's answers without MARFA_TEST_HOOKS, naming the setting`, `compliance/hook-free-server.test.ts › refuses a folder with no locks, a folder on a network share and a file of macOS's answers, naming each setting`.

### `instance/test-release-settles`

Where test hooks are on and `MARFA_TEST_RELEASE` names a release, the server MUST take that release as the one it runs when it settles an update and when it marks the database upgrade of one.

**Reason:** a fixture can run a build as the release an update moves to, which no development build reports.

**Tests:** `cli/server-run-updates.test.ts › settles an update as succeeded once the new release has stayed up, putting the new marfa in place`, `› marks that the database upgrade began before it changes the database, and that it ended`.

### `instance/test-faults-cleared-at-start`

When the server starts, the server MUST hold no fault.

**Tests:** `compliance/test-hooks.test.ts › holds no fault after a restart`, `compliance/write-faults.test.ts › does not outlive it: the write it was aimed at lands, and the fault is not listed`.

## Telemetry

Telemetry has two parts, each set by stored settings and followed without a restart. Traces, log records and metrics go to the OTLP receiver `otel_exporter_otlp_endpoint` names. Exception reports go to PostHog's error tracking while `posthog_host` and `posthog_project_token` are both set. One part being off leaves the other as it was. `telemetry_enabled` set to `false` turns both parts off and keeps every telemetry setting as it is. With none of these set, the server sends nothing about itself. The server reads no `OTEL_*` environment variable, so a platform's variable never overrides what the owner stored.

### `instance/telemetry-exception-report`

When `posthog_host` and `posthog_project_token` are set, `telemetry_enabled` and the effective reporting preference `error_reporting_enabled` are on, and a request ends in an unhandled fault, the server MUST send one exception report, whatever the OTLP settings are.

**Reason:** an operator who wants error tracking should not have to run an OTLP collector for it, and a collector that cannot be reached is the traces' trouble alone. The stored `error_reporting_enabled` choice defaults to on.

**Tests:** `compliance/telemetry-exception-alone.test.ts › are sent with the PostHog host and project token alone, and no trace or log record`.

### `instance/telemetry-exception-live`

When a write to `/config` sets `posthog_host` and `posthog_project_token`, the server MUST send its exception report of each later unhandled fault to that host, without a restart.

**Tests:** `compliance/telemetry-exception-alone.test.ts › are sent from the next fault once the PostHog settings are written, as PostHog's capture v1 takes them`.

### `instance/telemetry-exception-capture`

When the server sends exception reports, the server MUST post them as one batch to `i/v1/analytics/events` under `posthog_host`, in the shape PostHog's capture v1 takes, with `posthog_project_token` as a bearer token in the `Authorization` header and not in the body.

**Reason:** this is PostHog's [capture v1](https://posthog.com/docs/api/capture-v1), which takes a batch and the token in a header, where a log of request bodies does not keep it.

**Tests:** `compliance/telemetry-exception-alone.test.ts › are sent from the next fault once the PostHog settings are written, as PostHog's capture v1 takes them`.

### `instance/telemetry-exception-trace`

Where `otel_exporter_otlp_endpoint` is set and `telemetry_enabled` is on, when the server sends an exception report of a request, the server MUST name the request's trace and span as the properties `$trace_id` and `$span_id`.

**Reason:** error tracking then leads to the trace of the request that failed. A fault outside a request, such as a job's, has no request trace and names none.

**Tests:** `compliance/telemetry-exception-alone.test.ts › name the trace and the span of the request that failed, where traces are exported`.

### `instance/telemetry-exception-reporting-off`

While the effective reporting preference `error_reporting_enabled` is off, the server MUST send no exception report, whatever the PostHog settings are.

**Tests:** `compliance/telemetry-exception-alone.test.ts › are not sent when MARFA_ERROR_REPORTING_ENABLED is false`.

### `instance/telemetry-switch-off`

While `telemetry_enabled` is off, the server MUST export no trace, no log record, no metric and no exception report.

**Reason:** an owner pauses telemetry without clearing the endpoints and headers, which are secrets and are never shown back.

**Tests:** `compliance/telemetry-settings.test.ts › send nothing while telemetry_enabled is false, drop what was queued before it went off, and send again once it is true, with no setting written again`, `compliance/telemetry-metrics.test.ts › export no metric while the base endpoint is unset or telemetry_enabled is false`.

### `instance/telemetry-follows-settings`

When a write to `/config` changes a telemetry setting, the server MUST export each trace and log record that ends after the write is answered as the settings then say, without a restart.

**Reason:** an owner sets telemetry up, moves it to another collector or changes a credential from any app, and sees the next request reach it. The telemetry settings are `telemetry_enabled`, the four OTLP endpoints, the four OTLP header settings, `otel_sample_ratio`, `otel_service_name` and `otel_resource_attributes`.

**Tests:** `compliance/telemetry-settings.test.ts › send the next trace and log record with the endpoint and headers a write to /config just set, with no restart, and drop those queued before it`.

### `instance/telemetry-change-drops-queued`

When a write to `/config` changes a setting that decides whether, where or how the server sends traces, log records or exception reports, the server MUST NOT send a record of those kinds that it held unsent when the write was answered.

**Reason:** a record waits a few seconds in a batch before it is sent. Sent after the change, it would leave after the owner turned telemetry off, go to a receiver the owner moved away from, carry a credential the owner replaced, or reach an address `allow_private_addresses` no longer allows. A change applies to every record not yet sent, so a record queued under the old settings is dropped, not sent under either. The settings are `telemetry_enabled`, the telemetry settings, `posthog_host`, `posthog_project_token`, `error_reporting_enabled` and `allow_private_addresses`. A post already on its way is not called back. When the server stops, its settings have not changed, so it sends what it holds.

**Tests:** `compliance/telemetry-settings.test.ts › send nothing while telemetry_enabled is false, drop what was queued before it went off, and send again once it is true, with no setting written again`, `› send the next trace and log record with the endpoint and headers a write to /config just set, with no restart, and drop those queued before it`.

### `instance/telemetry-headers`

When the server exports a trace, a log record or a metric, the server MUST send it with the headers `otel_exporter_otlp_headers` names, each replaced by the one of the same name that the signal's own header setting, `otel_exporter_otlp_traces_headers`, `otel_exporter_otlp_logs_headers` or `otel_exporter_otlp_metrics_headers`, names.

**Tests:** `compliance/telemetry-settings.test.ts › send the next trace and log record with the endpoint and headers a write to /config just set, with no restart, and drop those queued before it`, `compliance/telemetry-metrics.test.ts › use the metrics endpoint and headers a write to /config sets, and send what follows a change as the settings then say`.

### `instance/telemetry-environment-ignored`

If the server's environment sets an `OTEL_*` variable, then the server MUST export traces, log records, metrics and exception reports as its stored settings say, as it would with the variable unset.

**Reason:** a platform sets the standard variables for its own tools, and the owner's stored choice must not be overridden by one they may not know is there.

**Tests:** `compliance/telemetry-settings.test.ts › send as the stored settings say whatever OTEL_* variables the environment sets, and warn of each by name`, `compliance/telemetry-metrics.test.ts › send metrics as the stored settings say whatever OTEL_* variables the environment sets`.

### `instance/telemetry-environment-warned`

When the server starts with an `OTEL_*` variable set, the server MUST log one warning that names the variable and does not hold its value.

**Reason:** the owner learns that the variable does nothing, and which stored setting does what it was meant to. The value can be a credential.

**Tests:** `compliance/telemetry-settings.test.ts › send as the stored settings say whatever OTEL_* variables the environment sets, and warn of each by name`.

### `instance/telemetry-signal-needs-base`

If a write to `/config` would leave `otel_exporter_otlp_traces_endpoint`, `otel_exporter_otlp_logs_endpoint` or `otel_exporter_otlp_metrics_endpoint` set while `otel_exporter_otlp_endpoint` is not, then the server MUST answer `400 validation_error` naming one of them, without changing the stored configuration.

**Reason:** a signal's own endpoint is used beside the base, so one alone would send nothing, which an owner would take for telemetry that is on.

**Tests:** `compliance/telemetry-settings.test.ts › refuse a signal endpoint without the base, and a value outside its rule, without repeating a secret`.

### `instance/telemetry-setting-refused`

If a write to `/config` sets an OTLP endpoint, an OTLP header setting, `otel_resource_attributes` or `otel_sample_ratio` to a value outside the rule its row gives, then the server MUST answer `400 validation_error` naming the setting, with no part of the value in the refusal.

**Reason:** the endpoints and headers are secrets, and an endpoint can carry a credential in its query.

**Tests:** `compliance/telemetry-settings.test.ts › refuse a signal endpoint without the base, and a value outside its rule, without repeating a secret`.

### `instance/posthog-host-refused`

If a write to `/config` sets `posthog_host` to a value that is not an `https` URL or an `http` URL on this machine, or that has a user name or password, then the server MUST answer `400 validation_error` naming the setting, with no part of the value in the refusal.

**Reason:** the project token travels with every report, so it goes only where it cannot be read on the way. The host is a secret, so the refusal does not repeat it.

**Tests:** `compliance/telemetry-exception-alone.test.ts › refuse a posthog_host the token may not travel to, without repeating it`.

### `instance/posthog-pair`

If a write to `/config` would leave one of `posthog_host` and `posthog_project_token` set and the other not, then the server MUST answer `400 validation_error` naming one of the two, without changing the stored configuration.

**Reason:** one without the other sends nothing, which an owner would take for reports that are on.

**Tests:** `compliance/telemetry-exception-alone.test.ts › refuse one PostHog setting without the other, and take and remove both in one write`.

### `instance/telemetry-quiet-reads`

When a `GET` or `HEAD` request answered with a `2xx` status or `304` in under one second ends, the server MUST NOT export a log record of it.

**Reason:** such requests, health checks and polling clients among them, are most of what a server answers and tell an operator nothing to act on. A failed health check is exported like any other failure. Each request still has its line in the request log on standard output.

**Tests:** `compliance/telemetry-identity.test.ts › exports no log record of a health check or a quick read that went well, and does of a failed read and a write`.

### `instance/telemetry-instance-id`

Where traces and log records are exported, the server MUST carry the instance's `instance_id` as the resource attribute `service.instance.id` of every log record and span it exports, unless `otel_resource_attributes` names `service.instance.id`, which stands in its place.

**Reason:** instances sending to one collector, such as an owner's, a demo and a test, cannot otherwise be told apart. The id is the one the root answers, so an operator finds the instance an export came from by it. The instance's configured `name` is not carried, because it can change while the server runs and can be personal.

**Tests:** `compliance/telemetry-identity.test.ts › names the instance's id on every log record and span it exports`.

### `instance/telemetry-exception-id`

Where exceptions go to error tracking, the server MUST carry the instance's `instance_id` as the property `service.instance.id` of every exception it sends once it has read its id, unless `otel_resource_attributes` names `service.instance.id`, which stands in its place.

**Reason:** the id is in the database, which opens after the server starts, so an exception captured before it opens goes unnamed.

**Tests:** `compliance/telemetry-identity.test.ts › names the instance and the environment in an exception`.

### `instance/telemetry-attributes`

Where anything is exported, the server MUST carry each attribute `otel_resource_attributes` names as a resource attribute of every log record and span it exports and as a property of every exception it sends, in place of its own attribute of the same name.

**Reason:** the operator is the one who knows what the instance is for, and this setting is how an instance marks itself apart, as `deployment.environment=staging` does.

**Tests:** `compliance/telemetry-identity.test.ts › names the attributes and the service name the operator set, in place of its own`, `› names the instance and the environment in an exception`.

### `instance/telemetry-service-name`

Where anything is exported and `otel_service_name` is set, the server MUST carry it as the resource attribute `service.name`, whatever `otel_resource_attributes` names.

**Tests:** `compliance/telemetry-identity.test.ts › names the attributes and the service name the operator set, in place of its own`.

### `instance/telemetry-service-version`

Where anything is exported, the server MUST carry its release version as the resource attribute `service.version` of every log record and span it exports and as a property of every exception it sends, unless `otel_resource_attributes` names `service.version`, which stands in its place.

**Reason:** a fault is read against the release that made it, and an upgrade shows as a new version on what follows.

**Tests:** `compliance/telemetry-identity.test.ts › names its version on every log record, span and exception, unless the operator names one`.

### `instance/telemetry-no-environment`

If `otel_resource_attributes` names neither `deployment.environment` nor `deployment.environment.name`, then the server MUST NOT carry either on anything it exports.

**Reason:** the server cannot tell an owner's instance from a test one, so any value it chose would be wrong for some. A test or development server marks itself with `deployment.environment=test` in `otel_resource_attributes`.

**Tests:** `compliance/telemetry-identity.test.ts › names no environment of its own when the operator names none`.

### `instance/telemetry-metrics-duration`

Where the server exports metrics, when it answers a request, the server MUST record the request's duration in seconds in the histogram `http.server.request.duration`, with the explicit bucket boundaries 0.005, 0.01, 0.025, 0.05, 0.075, 0.1, 0.25, 0.5, 0.75, 1, 2.5, 5, 7.5 and 10.

**Reason:** the log records leave out a quick successful read (`instance/telemetry-quiet-reads`), so a percentile of them is wrong. The histogram counts every request, and its boundaries are the ones the OpenTelemetry HTTP semantic conventions advise.

**Tests:** `compliance/telemetry-metrics.test.ts › export the request duration and the process memory to the base endpoint when the server stops, with the unit, attributes and resource of each`.

### `instance/telemetry-metrics-every-request`

Where the server exports metrics, the server MUST record the duration of every request it answers, whatever `otel_sample_ratio` is and including a request to `/health`.

**Reason:** the sample ratio decides which traces are kept, and a percentile of a sample is not the server's.

**Tests:** `compliance/telemetry-metrics.test.ts › export the request duration and the process memory to the base endpoint when the server stops, with the unit, attributes and resource of each`.

### `instance/telemetry-metrics-attributes`

Where the server exports metrics, the server MUST label each request duration with `http.request.method`, `http.route` as the route's template and `http.response.status_code`, and with no other attribute.

**Reason:** nothing about a person's data is recorded: no path with ids, query, header or content.

**Tests:** `compliance/telemetry-metrics.test.ts › export the request duration and the process memory to the base endpoint when the server stops, with the unit, attributes and resource of each`.

### `instance/telemetry-metrics-unrouted`

Where the server exports metrics, if no route matched a request, then the server MUST record its duration without `http.route`.

**Reason:** the path of a request that matched no route is arbitrary text, and a template does not exist for it.

**Tests:** `compliance/telemetry-metrics.test.ts › export the request duration and the process memory to the base endpoint when the server stops, with the unit, attributes and resource of each`.

### `instance/telemetry-metrics-other-method`

Where the server exports metrics, if a request's method is not GET, HEAD, POST, PUT, PATCH, DELETE, OPTIONS, CONNECT or TRACE, then the server MUST record its `http.request.method` as `_OTHER`.

**Reason:** a caller chooses the method, so an unbounded set of values would otherwise become an unbounded set of series.

**Tests:** `compliance/telemetry-metrics.test.ts › export the request duration and the process memory to the base endpoint when the server stops, with the unit, attributes and resource of each`.

### `instance/telemetry-metrics-streams-left-out`

Where the server exports metrics, when it answers with a stream that stays open until the client closes it, such as the event stream, the server MUST NOT record that answer's duration.

**Reason:** a stream's duration is how long it stayed open, which says nothing about how long the server took.

**Tests:** `compliance/telemetry-metrics.test.ts › export the request duration and the process memory to the base endpoint when the server stops, with the unit, attributes and resource of each`.

### `instance/telemetry-metrics-memory`

Where the server exports metrics, the server MUST report the memory its process holds in physical memory, in bytes, as `process.memory.usage` at each collection.

**Reason:** an owner who watches an instance needs its memory as a number to watch, and no other export carries it.

**Tests:** `compliance/telemetry-metrics.test.ts › export the request duration and the process memory to the base endpoint when the server stops, with the unit, attributes and resource of each`.

### `instance/telemetry-metrics-resource`

Where the server exports metrics, the server MUST carry on them the resource attributes it carries on its spans and log records (`instance/telemetry-instance-id`, `instance/telemetry-attributes`, `instance/telemetry-service-name` and `instance/telemetry-service-version`).

**Reason:** an operator then finds the instance a metric came from by the same id as its traces.

**Tests:** `compliance/telemetry-metrics.test.ts › export the request duration and the process memory to the base endpoint when the server stops, with the unit, attributes and resource of each`.

### `instance/telemetry-metrics-cumulative`

Where the server exports metrics, the server MUST export them with cumulative temporality.

**Reason:** a receiver that adds delta points up or drops them reads cumulative points as they are, told apart by `service.instance.id`.

**Tests:** `compliance/telemetry-metrics.test.ts › export the request duration and the process memory to the base endpoint when the server stops, with the unit, attributes and resource of each`.

### `instance/telemetry-metrics-base`

Where `otel_exporter_otlp_endpoint` is set and `telemetry_enabled` is on, the server MUST export its metrics to `v1/metrics` under that endpoint.

**Tests:** `compliance/telemetry-metrics.test.ts › export the request duration and the process memory to the base endpoint when the server stops, with the unit, attributes and resource of each`.

### `instance/telemetry-metrics-own-endpoint`

Where `otel_exporter_otlp_metrics_endpoint` is set beside `otel_exporter_otlp_endpoint`, the server MUST post its metrics to that URL as written, in place of the one under the base.

**Tests:** `compliance/telemetry-metrics.test.ts › use the metrics endpoint and headers a write to /config sets, and send what follows a change as the settings then say`.

### `instance/telemetry-metrics-flushed-at-stop`

When the server stops while it exports metrics, the server MUST export one last collection of them.

**Reason:** a collection otherwise waits for its interval, so what the server recorded since the last one would be lost.

**Tests:** `compliance/telemetry-metrics.test.ts › export the request duration and the process memory to the base endpoint when the server stops, with the unit, attributes and resource of each`.

### `instance/telemetry-metrics-needs-endpoint`

While `otel_exporter_otlp_endpoint` is not set, the server MUST export no metric.

**Reason:** the server sends nothing about itself until its owner chooses where.

**Tests:** `compliance/telemetry-metrics.test.ts › export no metric while the base endpoint is unset or telemetry_enabled is false`.

### `instance/telemetry-metrics-switch-off`

While `telemetry_enabled` is off, the server MUST export no metric.

**Tests:** `compliance/telemetry-metrics.test.ts › export no metric while the base endpoint is unset or telemetry_enabled is false`.

### `instance/telemetry-metrics-follows-settings`

When a write to `/config` changes a setting that decides where or how the server sends metrics, the server MUST send the metrics it records after the write as the settings then say, without a restart.

**Reason:** the settings are the metrics endpoint, the metrics headers, the base endpoint, the general headers, `allow_private_addresses` and `otel_resource_attributes`.

**Tests:** `compliance/telemetry-metrics.test.ts › use the metrics endpoint and headers a write to /config sets, and send what follows a change as the settings then say`.

### `instance/telemetry-metrics-change-drops`

When a write to `/config` changes a setting that decides whether, where or how the server sends metrics, the server MUST NOT send what the replaced settings held unsent.

**Reason:** a point sent after the change would go to a receiver the owner moved away from, carry a credential the owner replaced, or leave after the owner turned telemetry off. A post already on its way is not called back.

**Tests:** `compliance/telemetry-metrics.test.ts › use the metrics endpoint and headers a write to /config sets, and send what follows a change as the settings then say`.

## Settings refused at boot

The server reads its start-only settings once, when it starts, and the tables under "Settings" give each one's rule. While test hooks are on, it also reads the seed of each stored setting, and refuses one outside the setting's rule in the same way. A client meets a refused setting as a process that exits, so these rules are about the exit status, the log message and the files left behind.

### `instance/settings-edge-accepted`

When every setting is inside its rule, one at the edge of its rule and a pair at the edge of a rule between two settings included, the server MUST start.

**Tests:** `compliance/instance-lifecycle.test.ts › starts with each of those settings one step inside its rule and each cross-field rule at its edge`.

### `instance/settings-refused-exit`

If a setting is outside the rule its table gives it, then the server MUST exit with status 1 instead of starting.

**Reason:** status 78 is for an incompatible database, so a supervisor can tell a stop that editing the settings will mend from one that exporting and restoring will.

**Tests:** `compliance/instance-lifecycle.test.ts › refuses to start with status 1, naming %s and no other setting, when it is %s`, `› names every setting that is outside its rule in one refusal`, `› refuses a secret with whitespace around it without printing it, where it prints the value of a setting that is not one`, `› refuses a MARFA_AUTH_SECRET of 31 characters, without printing it`, `› refuses to start with status 1, naming %s, when each setting is inside its own rule and the two disagree`.

### `instance/settings-refused-no-port`

If the server refuses a setting at boot, then the server MUST NOT listen on its port.

**Tests:** `compliance/instance-lifecycle.test.ts › refuses to start with status 1, naming %s and no other setting, when it is %s`, `› names every setting that is outside its rule in one refusal`.

### `instance/settings-refused-no-files`

If the server refuses a setting at boot, then the server MUST NOT create the database file, nor a log or an index beside it.

**Reason:** the settings are read before the database is opened, so a refused setting leaves a data directory as it was.

**Tests:** `compliance/instance-lifecycle.test.ts › refuses to start with status 1, naming %s and no other setting, when it is %s`, `› names every setting that is outside its rule in one refusal`.

### `instance/settings-refused-names-each`

If more than one setting is outside its own rule, then the server MUST name every one of them, each on a line of its own, in one refusal.

**Reason:** an owner who is told one setting at a time restarts the server once for each.

**Tests:** `compliance/instance-lifecycle.test.ts › names every setting that is outside its rule in one refusal`, `› refuses a secret with whitespace around it without printing it, where it prints the value of a setting that is not one`.

### `instance/settings-refused-only-bad`

If the server refuses a setting at boot, then the server MUST NOT name in its refusal a setting that is inside its rule.

**Tests:** `compliance/instance-lifecycle.test.ts › refuses to start with status 1, naming %s and no other setting, when it is %s`.

### `instance/settings-refused-value-shown`

If a setting that does not hold a secret is outside its rule, then the server MUST show the value it was given in the setting's line of the refusal, as `(got "<value>")`.

**Tests:** `compliance/instance-lifecycle.test.ts › refuses to start with status 1, naming %s and no other setting, when it is %s`, `› refuses a secret with whitespace around it without printing it, where it prints the value of a setting that is not one`.

### `instance/settings-refused-secret-hidden`

If a setting that holds a secret is outside its rule, then the server MUST NOT print its value anywhere in its refusal.

**Reason:** the log is read by more people than the secret is meant for. The settings that hold a secret include `MARFA_KEY_SALT`, `MARFA_AUTH_SECRET`, and under test hooks the seeds of the OTLP endpoints and headers, since an address can carry a credential.

**Tests:** `compliance/instance-lifecycle.test.ts › refuses to start with status 1, naming %s and no other setting, when it is %s`, `› refuses a secret with whitespace around it without printing it, where it prints the value of a setting that is not one`, `› refuses a MARFA_AUTH_SECRET of 31 characters, without printing it`.

### `instance/settings-secret-padded`

If a setting whose allowed values the start-only table gives as text with no whitespace around it has whitespace around its value, then the server MUST refuse to start and name the setting.

**Reason:** a secret is used as written, never trimmed, so the whitespace would be part of it.

**Tests:** `compliance/instance-lifecycle.test.ts › refuses a secret with whitespace around it without printing it, where it prints the value of a setting that is not one`.

### `instance/settings-auth-secret-short`

If `MARFA_AUTH_SECRET` is set to fewer than 32 characters, then the server MUST refuse to start and name the setting.

**Tests:** `compliance/instance-lifecycle.test.ts › refuses a MARFA_AUTH_SECRET of 31 characters, without printing it`.

### `instance/settings-cross-field`

If every setting is inside its own rule and a setting that a rule across settings says must be at least another is lower than it, then the server MUST refuse to start and name the lower setting.

**Tests:** `compliance/instance-lifecycle.test.ts › refuses to start with status 1, naming %s, when each setting is inside its own rule and the two disagree`.

### `instance/settings-cross-field-last`

While any setting is outside its own rule, the server MUST NOT report in the same refusal a rule that compares two settings.

**Reason:** a rule between two settings cannot be read until every setting parses.

**Tests:** `compliance/instance-lifecycle.test.ts › names only the setting outside its rule, and holds back the cross-field rule until every setting parses`.

## Settings

A setting is either stored or start-only. A **stored** setting lives in the database and changes while the server runs, through `PUT /config` and `PATCH /config`, with no restart; its key is the field those operations read and write, and the environment never overrides it. A **start-only** setting is an environment variable the server needs before its database opens, and the server reads it once, when it starts. A blank environment value counts as unset. What a value outside its rule does is under "Settings refused at boot".

## Stored settings

A duration an owner sets is in seconds, or in days or hours for a retention. Each bound is wide enough that no owner meets it and narrow enough that a slip of a digit is refused: a duration to a year (31536000 seconds), a timeout to an hour, a count to a million, a byte count to a terabyte and a retention to a hundred years (36500 days). Where a setting differs, the row says so in its bound: a rate-limit window runs to a day, a retry count to 100 and extracted text to a hundred million characters. The server fixes the other timings and batch sizes it works to, such as how often each housekeeping job runs.

| Key                                   | Default            | Allowed values                                                                                                  | What it sets                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                            |
| ------------------------------------- | ------------------ | --------------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `disk_reserve_bytes`                  | `134217728` bytes  | Whole number of bytes, 0 to 1099511627776                                                                       | The free space on the disk store's volume that uploads, restores, and archive exports must leave. An export's temporary files are included. A request that would take the volume below it is refused `507 insufficient_storage`. A backup folder on a volume the server shares is held to it, and counts as on a disk of its own only when its device and its free space both differ from the server's, so a shared pool whose free space changes between two reads can look separate. Health reports the disk as degraded when the database's or the disk store's volume has less free than the greater of this and 64 MiB. At 0 no write is refused for room, and health still degrades below 64 MiB. |
| `max_request_bytes`                   | `1048576` bytes    | Whole number of bytes, 1 to 1099511627776                                                                       | The largest ordinary JSON request body. A larger body is answered `413 request_too_large`. Bulk writes, connector state, client registration, blob uploads and inbound webhook deliveries have separate limits. The server waits 180 seconds for a body, so a body larger than about 21 MiB can't arrive in time over a 1 Mbit/s link.                                                                                                                                                                                                                                                                                                                                                                  |
| `max_bulk_request_bytes`              | `16777216` bytes   | Whole number of bytes, 1 to 33554432                                                                            | The largest body the bulk operations accept, and the longest the properties of an item or an edge can grow (`items/properties-limit`, `edges/properties-limit`). It may be at most half of the 67108864 bytes a restore reads on one archive line, so that an item written at this limit fits on its line. The server waits 180 seconds for a body, so a body larger than about 21 MiB can't arrive in time over a 1 Mbit/s link.                                                                                                                                                                                                                                                                       |
| `blob_min_copies`                     | `1`                | Whole number, 1 to 1000000                                                                                      | The fewest live copies a blob keeps. A drop that would leave fewer is refused.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                          |
| `blob_cleanup_enabled`                | `true`             | `true` or `false`                                                                                               | Whether the `blob-orphans` job sweeps for unreferenced blobs. When off, no blob is reported or purged.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                  |
| `blob_cleanup_grace_seconds`          | `86400` seconds    | Whole number of seconds, 0 to 31536000                                                                          | How long an unreferenced blob stands in the orphan report before a later run purges it. At 0 the next run purges it.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                    |
| `backup_interval_seconds`             | `3600` seconds     | Whole number of seconds, 0 to 31536000                                                                          | How often the `backup` job puts a backup in the backup folder or the object store when anything it holds has changed. At 0 scheduled backups are off.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                   |
| `backup_path`                         | None               | An absolute path with no `..` in it, or empty                                                                   | The folder the server backs itself up to: each backup under `backups/<instance id>/` and a copy of each file under `files/<instance id>/`. The folder must exist, outside the data directory and the blob folder, and the server never creates it. It cannot be set while `object_store_bucket` is. When neither is set, the server keeps no backup. Changing it needs a sign-in from the last fifteen minutes.                                                                                                                                                                                                                                                                                         |
| `object_store_bucket`                 | None               | A name of 1 to 255 letters, digits, `.`, `:`, `-` and `_`, other than `.` and `..`, or empty                    | The bucket of an S3-compatible object store, which keeps a second copy of each file and the backups. The store is in use while this is set. Changing it needs a sign-in from the last fifteen minutes, and removes `object_store_secret_access_key` unless the same write sets it.                                                                                                                                                                                                                                                                                                                                                                                                                      |
| `object_store_region`                 | `us-east-1`        | A name of 1 to 63 letters, digits, `-` and `_` that can be part of a host name, or empty                        | The region of the object store, such as `us-east-1` or `auto`. Changing it needs a sign-in from the last fifteen minutes.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                               |
| `object_store_endpoint`               | None               | An absolute `http` or `https` URL with no user name or password, or empty                                       | The endpoint of the object store. A `/` that is the whole path is dropped. When empty, the store's provider chooses it. Changing it needs a sign-in from the last fifteen minutes, and removes `object_store_secret_access_key` unless the same write sets it.                                                                                                                                                                                                                                                                                                                                                                                                                                          |
| `object_store_path_style`             | `true`             | `true` or `false`                                                                                               | Whether the object store is addressed by path rather than by virtual host, where the bucket goes before the endpoint's host. Read only while `object_store_endpoint` is set. Changing it needs a sign-in from the last fifteen minutes.                                                                                                                                                                                                                                                                                                                                                                                                                                                                 |
| `object_store_prefix`                 | `marfa`            | `/`-joined segments of letters, digits, `.`, `_` and `-`                                                        | The key prefix the instance keeps everything under in the bucket: its files under `blobs/` and its backups under `backups/`. Each running instance on a bucket needs its own; a server that replaces an instance starts on its prefix. A `/` at either end is dropped; a `.` or `..` segment is refused. Changing it needs a sign-in from the last fifteen minutes.                                                                                                                                                                                                                                                                                                                                     |
| `object_store_access_key_id`          | None               | Text of 1 to 256 characters, or empty                                                                           | The access key ID for the object store. Changing it needs a sign-in from the last fifteen minutes.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                      |
| `object_store_secret_access_key`      | None               | A secret: text of 1 to 4096 characters with no whitespace around it, or empty                                   | The secret access key for the object store. A write that changes `object_store_bucket` or `object_store_endpoint` removes it, unless the write sets it.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                 |
| `posthog_host`                        | None               | A secret: an `https` URL, or an `http` URL on this machine, with no user name or password, or empty             | The PostHog host the server sends a report of each unhandled fault to, at `i/v1/analytics/events` under it, while `error_reporting_enabled` is true. It needs `posthog_project_token` set too, in the same write when its scheme, host or port changes. When empty, no exception report is sent.                                                                                                                                                                                                                                                                                                                                                                                                        |
| `posthog_project_token`               | None               | A secret: 1 to 256 visible ASCII characters with no spaces, or empty                                            | The PostHog project token the server sends its exception reports with. It needs `posthog_host` set too.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                 |
| `telemetry_enabled`                   | `true`             | `true` or `false`                                                                                               | Whether the server sends telemetry about itself: traces, log records and metrics to the OTLP endpoints, and exception reports to `posthog_host`. When `false`, it sends none of them and keeps every telemetry setting as it is.                                                                                                                                                                                                                                                                                                                                                                                                                                                                        |
| `otel_exporter_otlp_endpoint`         | None               | A secret: an absolute `http` or `https` URL, or empty                                                           | The base URL of the OTLP receiver. When set, the server exports traces to `v1/traces`, log records to `v1/logs` and metrics to `v1/metrics` under it, keeping its query. When empty, no trace, log record or metric is exported. Changing its scheme, host or port removes the stored headers that would follow it, unless the same write sets them.                                                                                                                                                                                                                                                                                                                                                    |
| `otel_exporter_otlp_traces_endpoint`  | None               | A secret: an absolute `http` or `https` URL, or empty                                                           | The URL traces are posted to, used as written, in place of the one under `otel_exporter_otlp_endpoint`, which must also be set. Changing its scheme, host or port removes the stored headers that would follow it, unless the same write sets them.                                                                                                                                                                                                                                                                                                                                                                                                                                                     |
| `otel_exporter_otlp_logs_endpoint`    | None               | A secret: an absolute `http` or `https` URL, or empty                                                           | The URL log records are posted to, used as written, in place of the one under `otel_exporter_otlp_endpoint`, which must also be set. Changing its scheme, host or port removes the stored headers that would follow it, unless the same write sets them.                                                                                                                                                                                                                                                                                                                                                                                                                                                |
| `otel_exporter_otlp_metrics_endpoint` | None               | A secret: an absolute `http` or `https` URL, or empty                                                           | The URL metrics are posted to, used as written, in place of the one under `otel_exporter_otlp_endpoint`, which must also be set. Changing its scheme, host or port removes the stored headers that would follow it, unless the same write sets them.                                                                                                                                                                                                                                                                                                                                                                                                                                                    |
| `otel_exporter_otlp_headers`          | None               | A secret: comma-separated `key=value` HTTP headers with percent-encoded values, of at most 8192 bytes, or empty | The headers sent with every OTLP export. A write that would send one to a scheme, host or port it was not sent to before removes this setting, unless the write sets it.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                |
| `otel_exporter_otlp_traces_headers`   | None               | A secret: comma-separated `key=value` HTTP headers with percent-encoded values, of at most 8192 bytes, or empty | The headers sent with trace exports. One here replaces the one of the same name in `otel_exporter_otlp_headers`. A write that would send one to a scheme, host or port it was not sent to before removes this setting, unless the write sets it.                                                                                                                                                                                                                                                                                                                                                                                                                                                        |
| `otel_exporter_otlp_logs_headers`     | None               | A secret: comma-separated `key=value` HTTP headers with percent-encoded values, of at most 8192 bytes, or empty | The headers sent with log exports. One here replaces the one of the same name in `otel_exporter_otlp_headers`. A write that would send one to a scheme, host or port it was not sent to before removes this setting, unless the write sets it.                                                                                                                                                                                                                                                                                                                                                                                                                                                          |
| `otel_exporter_otlp_metrics_headers`  | None               | A secret: comma-separated `key=value` HTTP headers with percent-encoded values, of at most 8192 bytes, or empty | The headers sent with metric exports. One here replaces the one of the same name in `otel_exporter_otlp_headers`. A write that would send one to a scheme, host or port it was not sent to before removes this setting, unless the write sets it.                                                                                                                                                                                                                                                                                                                                                                                                                                                       |
| `otel_sample_ratio`                   | `0.05`             | A number from 0 to 1                                                                                            | The share of traces exported. A trace that contains an error is exported whatever this says: the span that failed, the spans held for the trace (at most 500) and every span after it.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                  |
| `otel_service_name`                   | None               | Text of 1 to 255 characters, or empty                                                                           | The service name on everything exported, in place of a `service.name` in `otel_resource_attributes`. When both are empty, it is `marfa-server`. Kept by this machine and carried by no archive.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                         |
| `otel_resource_attributes`            | None               | Comma-separated `key=value` pairs with percent-encoded values, of at most 4096 bytes, or empty                  | Attributes added to everything exported. One named here replaces the server's own of the same name, such as `service.version`. Kept by this machine and carried by no archive.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                          |
| `heartbeat_url`                       | None               | A secret: an absolute `http` or `https` URL, or empty                                                           | The URL the server requests on a schedule while `heartbeat_enabled` is true, so that something else can notice when the requests stop. When empty, there is no heartbeat.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                               |
| `allow_private_addresses`             | `false`            | `true` or `false`                                                                                               | Whether the server may send to loopback, private and other addresses that are not public, including those in its machine's own IPv6 network: webhooks, `heartbeat_url`, `posthog_host`, the three OTLP endpoints and `object_store_endpoint`. Changing it needs a sign-in from the last fifteen minutes.                                                                                                                                                                                                                                                                                                                                                                                                |
| `enrichment_enabled`                  | `true`             | `true` or `false`                                                                                               | Whether the server extracts text from uploaded files.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                   |
| `enrichment_ocr_enabled`              | `true`             | `true` or `false`                                                                                               | Whether the server reads text from pictures with OCR. When off, a picture's size is written, and a file that needs OCR is left with the reason `ocr`.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                   |
| `enrichment_max_blob_bytes`           | `20971520` bytes   | Whole number of bytes, 1 to 1099511627776                                                                       | The largest blob the server extracts text from. A larger blob gets no extracted text.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                   |
| `enrichment_max_text_chars`           | `100000`           | Whole number, 1 to 100000000                                                                                    | The most Unicode characters of extracted text the server keeps, counted as characters, not UTF-16 code units. Longer text is cut short.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                 |
| `enrichment_max_inflated_bytes`       | `67108864` bytes   | Whole number of bytes, 1 to 1099511627776                                                                       | The most a document may inflate to when the server extracts its text, all of its parts together. A document that inflates past it is skipped.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                           |
| `enrichment_max_memory_bytes`         | `1073741824` bytes | Whole number of bytes, 1 to 1099511627776                                                                       | The most memory reading one file may use. A file that needs more is skipped.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                            |
| `enrichment_max_attempts`             | `3`                | Whole number, 1 to 100                                                                                          | How many times the server tries to extract text from a failing item before it stops.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                    |
| `sign_in_address`                     | None               | An origin with no path, or empty                                                                                | The address people sign in at, which OAuth, cookies and links use. An origin has a scheme, a host and an optional port, with no user name, password, path, query or fragment. Empty uses `http://localhost` with the port the server listens on, whatever `MARFA_LISTEN_HOST` is. It joins `addresses` without being listed there.                                                                                                                                                                                                                                                                                                                                                                      |
| `cors_origins`                        | None               | List of origins, each `scheme://host[:port]` with no path                                                       | The browser origins allowed to call the API across origins with a token, beside the web pages the owner approves.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                       |
| `rate_limit_enabled`                  | `true`             | `true` or `false`                                                                                               | Whether the rate limiter is on for a key's or an app's requests, and for app registration, device code requests, passkey sign-in challenges and deliveries to inbound addresses.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                        |
| `rate_limit_requests`                 | `4000`             | Whole number, 1 to 1000000                                                                                      | The requests one key or app may make to all operations together in each window.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                         |
| `rate_limit_window_seconds`           | `60` seconds       | Whole number of seconds, 1 to 86400                                                                             | The length of a rate-limit window.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                      |
| `rate_limit_keys_requests`            | `200`              | Whole number, 1 to 1000000                                                                                      | The requests one credential may make in each window to the operations under `/keys`.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                    |
| `inbound_max_bytes`                   | `26214400` bytes   | Whole number of bytes, 1 to 1099511627776                                                                       | The largest inbound webhook delivery the server stores.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                 |
| `rate_limit_inbound_requests`         | `600`              | Whole number, 1 to 1000000                                                                                      | The deliveries one inbound endpoint accepts in each rate-limit window.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                  |
| `webhook_backlog_deliveries`          | `10000`            | Whole number, 1 to 1000000                                                                                      | Maximum number of pending deliveries per webhook. The server records a new delivery as `canceled` if adding it would exceed this limit.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                 |
| `webhook_backlog_bytes`               | `67108864` bytes   | Whole number of bytes, 1 to 1099511627776                                                                       | Maximum total payload size in bytes for a webhook's pending deliveries. The server records a new delivery as `canceled` if adding its payload would exceed this total.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                  |
| `inbound_backlog_deliveries`          | `10000`            | Whole number, 1 to 1000000                                                                                      | The unhandled deliveries one registration may hold before the server refuses more deliveries for it.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                    |
| `inbound_backlog_bytes`               | `1073741824` bytes | Whole number of bytes, 1 to 1099511627776                                                                       | The bytes of unhandled deliveries one registration may hold before the server refuses more deliveries for it.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                           |
| `inbound_retained_deliveries`         | `10000`            | Whole number, 1 to 1000000                                                                                      | The most deliveries the server retains across live and retired endpoints.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                               |
| `inbound_retained_bytes`              | `1073741824` bytes | Whole number of bytes, 1 to 1099511627776                                                                       | The most bytes of deliveries the server retains across live and retired endpoints.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                      |
| `inbound_in_flight_bytes`             | `104857600` bytes  | Whole number of bytes, 1 to 1099511627776                                                                       | The most bytes of inbound webhook deliveries the server holds in memory at once.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                        |
| `inbound_handled_retention_days`      | `7` days           | Whole number of days, 0 to 36500                                                                                | How long the server keeps a handled delivery. At 0 age does not expire a delivery.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                      |
| `inbound_pending_retention_days`      | `30` days          | Whole number of days, 0 to 36500                                                                                | How long the server keeps an unhandled delivery. At 0 age does not expire a delivery.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                   |
| `audit_retention_days`                | `90` days          | Whole number of days, 0 to 36500                                                                                | How long the server keeps audit entries and webhook delivery history. At 0 no entry expires by age.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                     |
| `revoked_grant_retention_days`        | `90` days          | Whole number of days, 0 to 36500                                                                                | How long a revoked application grant is kept. At 0 no revoked grant is purged.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                          |
| `grant_inactivity_days`               | `365` days         | Whole number of days, 0 to 36500                                                                                | How long an application grant may go unused before the server retires it. At 0 grants are never retired.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                |
| `event_log_retention_days`            | `30` days          | Whole number of days, 0 to 36500                                                                                | The least time an event stays in the event log, which bounds how far back a stream can replay, and the time the server keeps the answer to a write sent with an `Idempotency-Key`. At 0 neither expires by age.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                         |
| `version_recent_days`                 | `30` days          | Whole number of days, 0 to 36500                                                                                | The window in which the version policy keeps every version of an item.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                  |
| `version_daily_snapshot_days`         | `90` days          | Whole number of days, 0 to 36500                                                                                | The window in which the version policy keeps one version a day. It must be at least `version_recent_days`.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                              |
| `version_weekly_snapshot_days`        | `365` days         | Whole number of days, 0 to 36500                                                                                | The window in which the version policy keeps one version a week. It must be at least `version_daily_snapshot_days`.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                     |
| `version_max_versions`                | `500`              | Whole number, 1 to 1000000                                                                                      | The most versions the version policy keeps for one item.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                |
| `trash_retention_days`                | `60` days          | Whole number of days, 0 to 36500                                                                                | How long an item stays in the trash before the server deletes it. At 0 nothing in the trash expires by age.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                             |
| `row_log_retention_days`              | `30` days          | Whole number of days, 0 to 36500                                                                                | How long a table keeps a batch in its change log, which bounds how far back a batch can be undone. At 0 no batch leaves the log by age.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                 |
| `unapproved_app_retention_hours`      | `1` hour           | Whole number of hours, 0 to 876000                                                                              | How long a dynamically registered client with no grants is kept, counted from its registration or the last time an approval page offered it. At 0 none is removed by age.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                               |
| `event_stream_max_viewers`            | `0`                | Whole number, 0 to 1000000                                                                                      | The most event-stream viewers one server instance serves at once. At 0 there is no limit.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                               |
| `file_fetch_enabled`                  | `true`             | `true` or `false`                                                                                               | Whether the server fetches a file from a web address to save it, for `POST /blobs/fetch` and for the MCP tool that saves an item, a file a chat attached included. When off, a request to fetch one is refused.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                         |
| `file_fetch_max_bytes`                | `52428800` bytes   | Whole number of bytes, 1 to 1099511627776                                                                       | The largest file the server fetches from a web address. A larger file is refused and nothing is stored. An uploaded file has no such limit.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                             |
| `file_fetch_timeout_seconds`          | `60` seconds       | Whole number of seconds, 1 to 3600                                                                              | How long the server's fetch of a file from a web address may take, from the first lookup to the last byte.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                              |
| `error_reporting_enabled`             | `true`             | `true` or `false`                                                                                               | Send exception reports to `posthog_host`.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                               |
| `heartbeat_enabled`                   | `true`             | `true` or `false`                                                                                               | Send scheduled requests to `heartbeat_url`.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                             |
| `update_check_enabled`                | `true`             | `true` or `false`                                                                                               | Whether the server checks GitHub for new Marfa releases every few hours. When off, it makes no request for them and reports no release as newer.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                        |
| `addresses`                           | None               | List of origins, each `scheme://host[:port]` with no path                                                       | The addresses people reach this instance at, such as `https://marfa.example`. Each is an origin: a scheme, a host and an optional port, with no path. Links the server builds come from this list and the sign-in address.                                                                                                                                                                                                                                                                                                                                                                                                                                                                              |

### `instance/settings-listed`

When a caller holding `config.manage` or `instance.read`, or the private local process, sends `GET /config/settings`, the server MUST answer `200` with `data`, an entry for each stored setting holding its `key`, `description`, `value`, `default`, `stored`, `rule`, `secret` and `together`, and `set` for a secret; `rules`, an entry for each rule across settings holding its `name`, `description` and `keys`; and `start_only`, an entry for each start-only setting holding its `name`, `description`, `secret` and `set`.

**Reason:** an app or the command line lists the settings from this one answer, so it keeps no copy of the tables. `value` is the one in force, `stored` the value held in the database or `null`, and `together` the keys of the other settings a rule across settings ties to this one.

**Tests:** `compliance/instance-addresses.test.ts › names every stored setting with its value, default and rule, and every start-only setting by environment name`, `› is read through a private socket as it is through a key`.

### `instance/settings-listed-no-value`

When the server answers `GET /config/settings`, the server MUST NOT include the value of a start-only setting.

**Reason:** some start-only settings hold a secret, and the rest are the machine's own. The entry says only whether the environment sets the setting.

**Tests:** `compliance/instance-addresses.test.ts › shows no value of a start-only setting`.

### `instance/settings-listed-needs-read`

If a caller holding neither `config.manage` nor `instance.read` sends `GET /config/settings`, then the server MUST answer `403 forbidden`.

**Tests:** `compliance/instance-addresses.test.ts › is refused to a key that holds neither config.manage nor instance.read`.

### `instance/settings-seed`

While `MARFA_TEST_HOOKS` is true, the server MUST take the default of a stored setting from the environment variable `MARFA_` plus the setting's key in capitals, and a value stored for the setting stays in force over that variable.

**Reason:** a stored setting has one home, so a change made through `/config` always takes effect. The seed lets a harness start a server with a short retention without a write.

**Tests:** `compliance/settings-seed.test.ts › starts at the value the environment gives, and a value stored for it stays in force over the variable`.

### `instance/tuning-needs-hooks`

If `MARFA_TEST_TUNING` is set and `MARFA_TEST_HOOKS` is not true when the server starts, then the server MUST refuse to start and name `MARFA_TEST_TUNING`.

**Tests:** `compliance/settings-seed.test.ts › refuses a tuning without MARFA_TEST_HOOKS, naming the setting`, `compliance/hook-free-server.test.ts › refuses a tuning and names the setting, where a hooked server takes it`.

### `instance/tuning-names`

If `MARFA_TEST_TUNING` names a timing or a batch size the server does not have, then the server MUST refuse to start and name `MARFA_TEST_TUNING`.

**Tests:** `compliance/settings-seed.test.ts › refuses a tuning that names a timing the server does not have`.

### `instance/tuning-interval`

While `MARFA_TEST_HOOKS` is true, the server MUST run a housekeeping job at the interval `MARFA_TEST_TUNING` gives it, and each other job at its own.

**Reason:** a harness shortens one job's interval, or holds every job back, without any owner having a setting for it.

**Tests:** `compliance/settings-seed.test.ts › lists a job at the interval the tuning gives it, and another at its own`.

### `instance/addresses-origin`

If a write names an address with a path, a query, a fragment, a user name or password, or a scheme other than `http` or `https`, in `addresses`, `cors_origins` or `sign_in_address`, then the server MUST answer `400 validation_error` and store none of the write.

**Reason:** an address is an origin: a scheme, a host and an optional port. Links and browser origins are built from it, so a path would be carried into every one of them.

**Tests:** `compliance/instance-addresses.test.ts › is an origin: one with a path, a query, a fragment, a user name or another scheme is refused`.

### `instance/addresses-plain-spelling`

When the server stores an address, the server MUST store its plainest spelling, with a lowercase host, no default port and no trailing slash.

**Tests:** `compliance/instance-addresses.test.ts › is stored in its plainest spelling, with a lowercase host, no default port and no trailing slash`.

### `instance/addresses-once`

When a write names the same origin in more than one spelling, the server MUST store the origin once, in the place of its first spelling.

**Tests:** `compliance/instance-addresses.test.ts › is stored in its plainest spelling, with a lowercase host, no default port and no trailing slash`.

### `instance/addresses-hold-sign-in`

If a write sets `addresses` to a list that leaves out the sign-in address in force, then the server MUST answer `400 validation_error` naming `addresses` and the sign-in address, and store none of the write.

**Reason:** the sign-in address is always one of the instance's addresses, stored or not. The sign-in address in force is the stored one or, while none is stored, the instance's own address.

**Tests:** `compliance/instance-addresses.test.ts › are refused together when the list leaves out the sign-in address`, `compliance/instance-addresses.test.ts › are refused together when the list leaves out the instance's own address, though no sign-in address is stored`.

### `instance/sign-in-address-joins`

When a write sets `sign_in_address` and does not name `addresses`, the server MUST answer `addresses` at `GET /config` with the sign-in address among them.

**Tests:** `compliance/instance-addresses.test.ts › is always among the addresses, whether or not the list names it`.

### `instance/cors-origins-permission`

When a key holding `config.manage` sends `PATCH /config` that changes `cors_origins`, the server MUST store the change.

**Tests:** `compliance/instance-addresses.test.ts › lets a key holding config.manage change cors_origins`.

### `instance/sign-in-address-authority-unchanged`

If a key sends `PUT /config` or `PATCH /config` that names `sign_in_address` at the value it already has, then the server MUST apply the write as it would for any other setting.

**Reason:** a client that sends the whole configuration back does not move the sign-in address, and refusing it would refuse every key that does so.

**Tests:** `compliance/instance-addresses.test.ts › is refused to a key, which has no sign-in to renew`.

### `instance/sign-in-address-unconfirmed`

If a write moves the sign-in address of a claimed instance, the first sign-in address stored included, without `confirm_sign_in_address_change` set to `true`, then the server MUST answer `409 sign_in_address_change_unconfirmed` with the consequences of the change in `details.consequences`, and store none of the write.

**Reason:** the change signs everyone out and can strand passkeys and apps, so the person is told what it will do before it does it.

**Tests:** `compliance/instance-addresses.test.ts › is not moved, and the answer names the consequences, until a write confirms it`.

### `instance/sign-in-address-confirmed`

When a caller that `keys-and-oauth/step-up-recent` or `keys-and-oauth/step-up-socket` admits sends `confirm_sign_in_address_change` set to `true` with a new sign-in address that passes the check `instance/sign-in-address-check-passed` states, or that `instance/sign-in-address-check-skip` lets through, the server MUST store the address.

**Tests:** `compliance/instance-addresses.test.ts › is not moved, and the answer names the consequences, until a write confirms it`.

### `instance/sign-in-address-check-refused`

If a write moves the sign-in address of a claimed instance with `confirm_sign_in_address_change` set to `true` and without the skip `instance/sign-in-address-check-skip` states, and the new address does not answer `GET /` within 5 seconds with `200` and this instance's `instance_id`, then the server MUST answer `409 sign_in_address_check_failed` and store none of the write.

**Reason:** a mistyped or unready address would end every sign-in, and only the machine the server runs on could put it back. The server asks at a fixed path and follows no redirect, so a redirect answers as another server.

**Tests:** `compliance/step-up.test.ts › refuses a move to an address that answers as another instance, redirects, answers nothing or never answers, with 409 sign_in_address_check_failed, and changes nothing`, `compliance/step-up.test.ts › is skipped for the private local command when the body sets skip_sign_in_address_check, and that field is refused to an app with 403 forbidden`.

### `instance/sign-in-address-check-reason`

When the server names why a new sign-in address failed its check, the server MUST name `unreachable` when nothing answered, `timed_out` when nothing answered within 5 seconds of being asked, and `not_this_instance` when an answer came that was not `200` with this instance's `instance_id`.

**Tests:** `compliance/step-up.test.ts › names why an address failed the check while private addresses are allowed: unreachable, timed_out or not_this_instance`.

### `instance/sign-in-address-check-private`

Where `allow_private_addresses` is `false`, if a new sign-in address leads to an address that is not public and fails its check, then the server MUST name `not_this_instance` as the reason, whatever happened.

**Reason:** the instance's own address is often on the loopback or a private network, so the check of a move reaches such an address whatever `allow_private_addresses` says, and tells no more about it than whether this instance answers there.

**Tests:** `compliance/step-up.test.ts › refuses a move to an address that answers as another instance, redirects, answers nothing or never answers, with 409 sign_in_address_check_failed, and changes nothing`, `compliance/step-up.test.ts › asks a name at every address, those in the machine's own IPv6 network included, for a caller that could make the move, and moves there`.

### `instance/sign-in-address-check-own`

When the server checks a new sign-in address for a caller that `keys-and-oauth/step-up-recent` or `keys-and-oauth/step-up-socket` admits, the server MUST ask it at the addresses `events/address-own-left-out` leaves out as at the others.

**Reason:** an instance is often reached at an address in its own machine's network, where the router may not send its public address back inside, and its owner can still move the sign-in address there.

**Tests:** `compliance/step-up.test.ts › asks a name at every address, those in the machine's own IPv6 network included, for a caller that could make the move, and moves there`.

### `instance/sign-in-address-check-passed`

When a write moves the sign-in address with `confirm_sign_in_address_change` set to `true`, and the new address answers `GET /` with `200` and this instance's `instance_id`, the server MUST store the address, whether or not the address is on the loopback or a private network.

**Tests:** `compliance/step-up.test.ts › is checked beforehand as it is done: an app whose owner signed in just now moves it, every browser session and app sign-in ends after the answer, keys keep working, and the answer names the next steps`, `compliance/step-up.test.ts › is skipped for the private local command when the body sets skip_sign_in_address_check, and that field is refused to an app with 403 forbidden`.

### `instance/sign-in-address-check-skip`

When the private local command sends `skip_sign_in_address_check` set to `true` with a move of the sign-in address that `confirm_sign_in_address_change` confirms, the server MUST store the address without asking it.

**Reason:** a host can be set up to answer only once the instance answers to its name.

**Tests:** `compliance/step-up.test.ts › is skipped for the private local command when the body sets skip_sign_in_address_check, and that field is refused to an app with 403 forbidden`.

### `instance/sign-in-address-check-skip-refused`

If a caller other than the private local command sends `skip_sign_in_address_check` set to `true`, then the server MUST answer `403 forbidden` and store none of the write.

**Tests:** `compliance/step-up.test.ts › is skipped for the private local command when the body sets skip_sign_in_address_check, and that field is refused to an app with 403 forbidden`.

### `instance/sign-in-address-ends-sessions`

When a write moves the sign-in address with `confirm_sign_in_address_change` set to `true`, the server MUST end every browser session in the write that stores the address, so that no session cookie made before it opens anything afterward.

**Reason:** the confirmation tells the person that everyone signed in on a browser is signed out (`browser_sessions_end`). A session's cookie belongs to the old address, so none is kept: the owner signs in again at the new address.

**Tests:** `compliance/instance-addresses.test.ts › ends every browser session, so a session token from before the move opens nothing under either cookie name`.

### `instance/sign-in-address-ends-apps`

When a write moves the sign-in address with `confirm_sign_in_address_change` set to `true`, the server MUST end every app's access tokens and refresh tokens in the write that stores the address, so that none issued before it is accepted afterward, the token that sent the write included.

**Reason:** the confirmation tells the person that apps sign in again (`apps_sign_in_again`): their tokens were issued by the old address, and an app reconnects at the new issuer.

**Tests:** `compliance/step-up.test.ts › is checked beforehand as it is done: an app whose owner signed in just now moves it, every browser session and app sign-in ends after the answer, keys keep working, and the answer names the next steps`.

### `instance/sign-in-address-keeps-grants`

When a write moves the sign-in address, the server MUST keep every app's grant, so that an authorization the grant covers is answered with a code once the person signs in at the new address, without the consent screen.

**Tests:** `compliance/step-up.test.ts › is checked beforehand as it is done: an app whose owner signed in just now moves it, every browser session and app sign-in ends after the answer, keys keep working, and the answer names the next steps`.

### `instance/sign-in-address-keeps-keys`

When a write moves the sign-in address, the server MUST keep every API key working.

**Reason:** a key is not issued by the sign-in address, so moving the address leaves it as it was.

**Tests:** `compliance/step-up.test.ts › is checked beforehand as it is done: an app whose owner signed in just now moves it, every browser session and app sign-in ends after the answer, keys keep working, and the answer names the next steps`.

### `instance/sign-in-address-moved-answer`

When a write moves the sign-in address, the server MUST answer the configuration with `sign_in_moved` holding `consequences`, as `POST /config/address-check` names them for the same change before it, and `next_steps`.

**Reason:** the app that made the move guides the person through what follows from the answer alone, since the move ended the app's own sign-in.

**Tests:** `compliance/step-up.test.ts › is checked beforehand as it is done: an app whose owner signed in just now moves it, every browser session and app sign-in ends after the answer, keys keep working, and the answer names the next steps`.

### `instance/sign-in-address-next-steps`

When the server names the next steps of a move of the sign-in address, the server MUST name `sign_in`, with the sign-in page at the new address as `url`, and then `add_passkey`, with the link `GET /owner/passkeys/add-url` answers at the new address as `url`, each with a `sentence`.

**Reason:** a passkey belongs to the address it was made for, and the server keeps it for that address (`passkeys_unusable` counts those that stop working), so the owner adds one at the new address. A password sign-in works at the new address, so nobody is locked out.

**Tests:** `compliance/step-up.test.ts › is checked beforehand as it is done: an app whose owner signed in just now moves it, every browser session and app sign-in ends after the answer, keys keep working, and the answer names the next steps`.

### `instance/sign-in-address-forgets-devices`

When a write confirms a move of the sign-in address, the server MUST count each later password sign-in that carries a device cookie set before the move as one with no device cookie.

**Reason:** a device cookie is signed for the owner's credentials as they stand, and the move renews them with the browser sessions it ends, so no browser stays known.

**Tests:** `compliance/sign-in-limits.test.ts › counts a device cookie set before a confirmed move of the sign-in address as no device cookie`.

### `instance/sign-in-needs-address`

While no sign-in address is set, if a caller sends `POST /auth/sign-in` over a connection whose own address is not on the loopback, or names through a trusted proxy an address that is not on the loopback, then the server MUST answer `403 forbidden` with `details.setting` `sign_in_address`.

**Reason:** Until the owner says where people reach the instance, the server cannot tell a sign-in through the owner's own proxy from one through anyone else's. A caller is local only by its own connection.

**Tests:** `compliance/sign-in-door-limits.test.ts › refuses a password sign-in from a caller off this machine 403, and answers one from this machine`.

### `instance/address-check`

When a key holding `config.manage` sends `POST /config/address-check` with `sign_in_address`, `addresses` or both, the server MUST answer `200` with the `sign_in_address` and the `addresses` as they would be after the change, `requires_confirmation`, `consequences`, each of them `code`, `sentence` and `count`, `next_steps`, empty unless the sign-in address moves, and `sign_in_address_check` while `requires_confirmation` is `true`.

**Reason:** an app shows the person what a change does before it asks for the write. `requires_confirmation` is `true` when a write of the same change needs `confirm_sign_in_address_change`, and `next_steps` are what `instance/sign-in-address-next-steps` names.

**Tests:** `compliance/instance-addresses.test.ts › writes nothing, and answers the addresses after the change, whether it needs confirming and what it does`, `compliance/step-up.test.ts › is checked beforehand as it is done: an app whose owner signed in just now moves it, every browser session and app sign-in ends after the answer, keys keep working, and the answer names the next steps`.

### `instance/address-check-instance`

When the server asks the new sign-in address in an address check, the server MUST answer `sign_in_address_check` with `passed` set to `true` when the address passes the check `instance/sign-in-address-check-passed` states, and otherwise, unless `instance/address-check-private-reason` gives the answer, `passed` set to `false` with the `reason` that `instance/sign-in-address-check-reason` and `instance/sign-in-address-check-private` give.

**Reason:** an app shows the person whether the address reaches this instance before it asks them to confirm a move that ends every sign-in.

**Tests:** `compliance/step-up.test.ts › is checked beforehand as it is done: an app whose owner signed in just now moves it, every browser session and app sign-in ends after the answer, keys keep working, and the answer names the next steps`, `compliance/step-up.test.ts › refuses a move to an address that answers as another instance, redirects, answers nothing or never answers, with 409 sign_in_address_check_failed, and changes nothing`, `compliance/step-up.test.ts › names why an address failed the check while private addresses are allowed: unreachable, timed_out or not_this_instance`.

### `instance/address-check-private-unasked`

Where `allow_private_addresses` is `false`, if a caller that neither `keys-and-oauth/step-up-recent` nor `keys-and-oauth/step-up-socket` admits sends `POST /config/address-check` with a new sign-in address that leads to an address that is not public, then the server MUST NOT send a request to that address.

**Reason:** the server asks an address on the loopback or a private network only for a caller who could move the sign-in address there.

**Tests:** `compliance/step-up.test.ts › sends no request to an address that is not public for a caller that could not make the move, and answers needs_recent_sign_in, while an app whose owner signed in just now has it asked`, `compliance/step-up.test.ts › asks a name only at its addresses outside the machine's own IPv6 network for a caller that could not make the move, and answers needs_recent_sign_in where none is left or the check does not pass there`.

### `instance/address-check-own-unasked`

Where `allow_private_addresses` is `false`, if a caller that neither `keys-and-oauth/step-up-recent` nor `keys-and-oauth/step-up-socket` admits sends `POST /config/address-check` with a new sign-in address whose name resolves to addresses that `events/address-own-network` counts as not public and to others that are public, then the server MUST send its request to the others alone.

**Reason:** the server asks an address in its machine's own IPv6 network only for a caller who could move the sign-in address there.

**Tests:** `compliance/step-up.test.ts › asks a name only at its addresses outside the machine's own IPv6 network for a caller that could not make the move, and answers needs_recent_sign_in where none is left or the check does not pass there`.

### `instance/address-check-private-reason`

When the server does not ask a new sign-in address in an address check, as `instance/address-check-private-unasked` states, or asks it at some of its addresses alone, as `instance/address-check-own-unasked` states, and it does not pass the check there, the server MUST answer `sign_in_address_check` with `passed` set to `null` and `reason` set to `needs_recent_sign_in`.

**Reason:** the app tells the person to sign in again before the address can be checked, since the move itself would ask the same. An address the server did not ask may be the one where this instance answers, so a failure at the others does not show that the move would fail.

**Tests:** `compliance/step-up.test.ts › sends no request to an address that is not public for a caller that could not make the move, and answers needs_recent_sign_in, while an app whose owner signed in just now has it asked`, `compliance/step-up.test.ts › asks a name only at its addresses outside the machine's own IPv6 network for a caller that could not make the move, and answers needs_recent_sign_in where none is left or the check does not pass there`.

### `instance/address-check-writes-nothing`

When the server answers `POST /config/address-check`, the server MUST store nothing.

**Tests:** `compliance/instance-addresses.test.ts › writes nothing, and answers the addresses after the change, whether it needs confirming and what it does`.

### `instance/address-check-sessions`

When the sign-in address in a check differs from the one in force and a browser session is live, the server MUST list the consequence `browser_sessions_end` with the number of live sessions as its `count`.

**Tests:** `compliance/instance-addresses.test.ts › writes nothing, and answers the addresses after the change, whether it needs confirming and what it does`.

### `instance/address-check-apps-and-passkeys`

When the sign-in address in a check differs from the one in force, the server MUST list the consequence `passkeys_unusable` while a passkey is registered for a host other than the new one and `apps_sign_in_again` while an app is connected, each with its number as its `count` and each left out while its number is 0.

**Tests:** `compliance/address-check-consequences.test.ts › names the passkeys that would stop working, with their number, only while one is registered for another host`, `compliance/address-check-consequences.test.ts › names the apps that would have to sign in again, with their number, only while one is connected`.

### `instance/address-check-removed`

When a check drops an address that is in force, the server MUST list a consequence `address_removed` for each address dropped, with a `count` of `null`, and a check that drops an address and moves nothing else needs no confirmation.

**Reason:** links that use a dropped address stop working, but nobody is signed out.

**Tests:** `compliance/instance-addresses.test.ts › names a dropped address as address_removed with no count, and needs no confirming for it`.

### `instance/address-check-spelling`

If the sign-in address in a check is the one in force spelled another way, then the server MUST answer `requires_confirmation` as `false` and list no consequence for the sign-in address.

**Tests:** `compliance/instance-addresses.test.ts › does not ask for confirming when the sign-in address is only spelled another way`.

### `instance/address-check-refused`

If a check names an address that is not an origin, then the server MUST answer `400 validation_error`.

**Tests:** `compliance/instance-addresses.test.ts › is refused for an address that is not an origin`.

### `instance/live-settings`

When an authorized caller replaces or updates the configuration, the server MUST accept `version_recent_days`, `version_daily_snapshot_days`, `version_weekly_snapshot_days`, `version_max_versions`, `grant_inactivity_days`, `enrichment_enabled`, `enrichment_ocr_enabled`, `error_reporting_enabled` and `heartbeat_enabled` as stored settings.

**Reason:** the owner can change version retention, unused-app retirement, file reading and reporting without restarting the server.

**Tests:** `compliance/instance-config.test.ts › keeps live settings across restart, preserves omitted choices and clears to the default`.

### `instance/live-policy-validation`

If a configuration write would make the effective recent, daily and weekly version windows decrease in that order, set a negative window or inactivity period, set a version count below one, or turn reporting from off to on without a configured receiver, then the server MUST refuse it with `400 validation_error` without changing the stored configuration.

**Reason:** validation includes the defaults exposed by clearing a stored setting. A receiver is `heartbeat_url` for the heartbeat, and `posthog_host` with `posthog_project_token` for error reporting.

**Tests:** `compliance/instance-config.test.ts › keeps live settings across restart, preserves omitted choices and clears to the default`, `compliance/restore-says.test.ts › restores a reporting setting that is turned on where no receiver is set, names it, and still refuses turning it on again from off`.

### `instance/live-work`

When a stored setting changes, the server MUST use the effective choice for future work without a restart, including a job disabled when the process started.

**Reason:** disabling does not promise to cancel an extraction or request already in flight. Version deletion and unused-app retirement recheck the effective policy in the transaction that removes the versions or revokes the grant. A zero version window is empty; a zero inactivity period disables retirement. Type-specific version policies retain precedence.

**Tests:** `compliance/live-settings.test.ts › starts disabled work after a live choice and stops it again without restarting`.

## Secret settings

A stored setting the table gives as a secret holds a credential: `object_store_secret_access_key`, `posthog_project_token` and the four OTLP header settings, and `heartbeat_url`, `posthog_host` and the four OTLP endpoints, whose address can itself be the credential. It is written through `PUT /config` and `PATCH /config` like any stored setting, and never read back.

### `instance/secret-sealed`

The server MUST NOT write the value of a secret setting into its database file other than sealed with the settings key it keeps in `marfa.settings.key` beside the database.

**Reason:** a copy of the database, which a backup or a careless copy can make, then holds no secret anyone can read without the machine's key.

**Tests:** `compliance/secret-settings.test.ts › is shown back nowhere: no answer, refusal, audit entry, log, export, backup or database page holds its value, where a setting that is no secret is shown`.

### `instance/secret-not-answered`

The server MUST NOT include the value of a secret setting in an answer to any request.

**Reason:** an app that reads the configuration is not trusted with every credential the owner set.

**Tests:** `compliance/secret-settings.test.ts › is shown back nowhere: no answer, refusal, audit entry, log, export, backup or database page holds its value, where a setting that is no secret is shown`.

### `instance/secrets-set-named`

When the server answers `GET /config`, `PUT /config` or `PATCH /config` with the configuration, the server MUST answer `secrets_set`, present only while one is set, with the key of each secret setting stored with a value the server can read.

**Reason:** an app shows whether a secret is set without being given it. A body may send `secrets_set` back, and it sets nothing.

**Tests:** `compliance/secret-settings.test.ts › is named in secrets_set and listed as set with no value, kept by a PUT that leaves it out, and removed by null or an empty string`.

### `instance/secret-listed`

When the server answers `GET /config/settings`, the server MUST answer each secret setting's entry with `secret` `true`, `set` saying whether a value is in force, and `value`, `default` and `stored` all `null`.

**Tests:** `compliance/secret-settings.test.ts › is named in secrets_set and listed as set with no value, kept by a PUT that leaves it out, and removed by null or an empty string`.

### `instance/secret-put-keeps`

When `PUT /config` leaves out a secret setting, the server MUST keep the value stored for it, unless the write removes it as `instance/store-secret-removed` or `instance/otlp-headers-removed` says.

**Reason:** no answer gives a secret back, so a body read from `GET /config` and sent back whole could not name it. `PATCH /config` with `null` removes it.

**Tests:** `compliance/secret-settings.test.ts › is named in secrets_set and listed as set with no value, kept by a PUT that leaves it out, and removed by null or an empty string`.

### `instance/settings-empty-clears`

When a write to `/config` gives a setting whose allowed values the stored table ends with "or empty" the empty string, or, for a setting that is not a secret, text of white space alone, the server MUST remove the value stored for it.

**Tests:** `compliance/secret-settings.test.ts › is named in secrets_set and listed as set with no value, kept by a PUT that leaves it out, and removed by null or an empty string`, `compliance/destination-settings.test.ts › takes an untidy object store setting in its plain spelling, and refuses an endpoint that carries a credential without repeating it`.

### `instance/secret-refusal-hidden`

If a write to `/config` gives a secret setting a value outside its rule, then the server MUST NOT include that value in the refusal.

**Tests:** `compliance/secret-settings.test.ts › is shown back nowhere: no answer, refusal, audit entry, log, export, backup or database page holds its value, where a setting that is no secret is shown`.

### `instance/config-audit-names-secret`

When the server records a write to `/config` in the audit log, the server MUST name the secret settings it wrote or removed by key.

**Tests:** `compliance/secret-settings.test.ts › is shown back nowhere: no answer, refusal, audit entry, log, export, backup or database page holds its value, where a setting that is no secret is shown`, `compliance/telemetry-settings.test.ts › reach the address they were set for and never one a later write moves an endpoint to, and that write's answer and audit entry say they were removed`.

### `instance/secret-audit-no-value`

The server MUST NOT include the value of a secret setting in an audit entry.

**Tests:** `compliance/secret-settings.test.ts › is shown back nowhere: no answer, refusal, audit entry, log, export, backup or database page holds its value, where a setting that is no secret is shown`.

### `instance/secret-not-logged`

The server MUST NOT write the value of a secret setting to its log or its standard error.

**Tests:** `compliance/secret-settings.test.ts › is shown back nowhere: no answer, refusal, audit entry, log, export, backup or database page holds its value, where a setting that is no secret is shown`.

### `instance/backup-no-secret`

When the server takes a backup, the server MUST NOT put the value of a secret setting in it.

**Reason:** a backup leaves the machine, and the key that would open a sealed value never does, so a backup names each secret that was set (`archive/archive-secret-named`) and holds none.

**Tests:** `compliance/secret-settings.test.ts › is shown back nowhere: no answer, refusal, audit entry, log, export, backup or database page holds its value, where a setting that is no secret is shown`.

### `instance/secret-unreadable-unset`

If the server cannot open the value stored for a secret setting with its settings key, then the server MUST answer its entry in `GET /config/settings` with `set` `false` and `unreadable` `true` and, unless `instance/store-setting-unreadable-unused` applies, work as if the setting were not set.

**Reason:** the value came from another machine's key, or the key was lost, and a secret the server cannot read is never reported as set. The row stays, so a key put back opens it again.

**Tests:** `compliance/secret-settings.test.ts › is reported on a restore, and on the attention list, when the archive's instance had it set and this one holds no value it can read`, `compliance/secret-settings.test.ts › survives a lost or damaged settings key: the server starts, serves, and lists each stored secret to set again`.

### `instance/attention-secret-to-set`

While a secret setting holds a stored value the server cannot open, when `GET /attention` completes its checks, the server MUST include one entry of kind `setting` whose reference is the setting's key.

**Tests:** `compliance/secret-settings.test.ts › is reported on a restore, and on the attention list, when the archive's instance had it set and this one holds no value it can read`, `compliance/secret-settings.test.ts › survives a lost or damaged settings key: the server starts, serves, and lists each stored secret to set again`.

### `instance/settings-key-lost-starts`

If `marfa.settings.key` is missing, or opens as a file but its contents do not read (empty, truncated or damaged), when the server starts, then the server MUST start, make a new settings key, and refuse no request because of it.

**Reason:** the key protects secrets the owner can set again from any app, so losing it costs those secrets and nothing else.

**Tests:** `compliance/secret-settings.test.ts › survives a lost or damaged settings key: the server starts, serves, and lists each stored secret to set again`.

### `instance/settings-key-unopened-refused`

If `marfa.settings.key` cannot be opened as a file the server may keep, such as one with mode `000`, a symbolic link or a directory, when the server starts, then the server MUST refuse to start and leave that file as it was.

**Reason:** the server cannot read such a file to tell a lost key from one that is only out of reach, so replacing it could lose a key that opens the owner's secrets.

**Tests:** `compliance/secret-settings.test.ts › refuses to start on a settings key it cannot open, and keeps the file as it was`.

### `instance/settings-key-damaged-kept`

If the contents of `marfa.settings.key` do not read when the server starts, then the server MUST keep that file beside the database under a name that begins `marfa.settings.key.damaged-`.

**Reason:** whoever can mend the file can put it back and open the secrets sealed with it.

**Tests:** `compliance/secret-settings.test.ts › survives a lost or damaged settings key: the server starts, serves, and lists each stored secret to set again`.

## Destination and notice settings

The backup destination and the object store, its secret and the backup schedule, the PostHog host and project token and the heartbeat are stored settings. A write to `/config` that changes them takes effect without a restart.

`object_store_secret_access_key` is a secret that belongs to this machine as the other `object_store_` settings do, so no archive names it (`archive/archive-secret-named`).

Where files and backups go decides who holds a copy of them, and at some stores the access key decides which account's bucket a name means, so `backup_path`, `object_store_bucket`, `object_store_endpoint`, `object_store_region`, `object_store_path_style`, `object_store_prefix` and `object_store_access_key_id` change only as `keys-and-oauth/step-up-recent` and `keys-and-oauth/step-up-socket` allow. `object_store_secret_access_key` is not one of them, because a store takes only the secret of the access key it is asked with.

### `instance/destination-unchanged`

If a key sends `PUT /config` or `PATCH /config` that gives each of `backup_path`, `object_store_bucket`, `object_store_endpoint`, `object_store_region`, `object_store_path_style`, `object_store_prefix` and `object_store_access_key_id` it names the value already stored for it, and leaves out none of them that is stored when it is a `PUT`, then the server MUST apply the write as it would for any other setting.

**Reason:** a client that sends the whole configuration back does not change where files and backups go, and refusing it would refuse every key that does so.

**Tests:** `compliance/destination-step-up.test.ts › restates the backup_path and object_store_ settings it reads back, by PATCH and by PUT`.

### `instance/store-secret-removed`

When a write to `/config` changes `object_store_bucket` or `object_store_endpoint` and does not set `object_store_secret_access_key`, the server MUST remove the value stored for `object_store_secret_access_key` in the same write.

**Reason:** a secret is given for one store, so the owner gives it again for the store the settings now name. `object_store_access_key_id` is no secret and stays.

**Tests:** `compliance/destination-step-up.test.ts › is removed by a write that changes object_store_bucket or object_store_endpoint without setting it, and kept through any other change`.

### `instance/store-secret-kept`

When a write to `/config` leaves `object_store_bucket` and `object_store_endpoint` as they are stored and does not name `object_store_secret_access_key`, the server MUST keep the value stored for `object_store_secret_access_key`.

**Tests:** `compliance/destination-step-up.test.ts › is removed by a write that changes object_store_bucket or object_store_endpoint without setting it, and kept through any other change`.

### `instance/otlp-headers-removed`

When a write to `/config` would have the server, whatever `telemetry_enabled` says, send a header stored in `otel_exporter_otlp_headers`, `otel_exporter_otlp_traces_headers`, `otel_exporter_otlp_logs_headers` or `otel_exporter_otlp_metrics_headers` to a scheme, host and port to which the settings stored just before the write did not send that header, and the write does not set the setting that holds it, the server MUST remove the value stored for that setting in the same write.

**Reason:** a header is given for one receiver, and often holds its credential, so the owner gives it again for the receiver the settings now name. `instance/telemetry-headers` says which headers go with which export.

**Tests:** `compliance/telemetry-settings.test.ts › reach the address they were set for and never one a later write moves an endpoint to, and that write's answer and audit entry say they were removed`, `› are removed by a PATCH or a PUT that would send one to a scheme, host or port it was not sent to, whatever telemetry_enabled says, unless the write sets them, and kept through any other change`.

### `instance/otlp-headers-kept`

When a write to `/config` sends no stored header to a scheme, host and port to which the settings stored just before the write did not send it, and names none of the four OTLP header settings, the server MUST keep the value stored for each of them.

**Reason:** a receiver's path can change, and an endpoint can be removed, without the headers going anywhere new.

**Tests:** `compliance/telemetry-settings.test.ts › are removed by a PATCH or a PUT that would send one to a scheme, host or port it was not sent to, whatever telemetry_enabled says, unless the write sets them, and kept through any other change`.

### `instance/posthog-token-moved`

If a write to `/config` changes the scheme, host or port of `posthog_host` and does not set `posthog_project_token`, then the server MUST answer `400 validation_error` naming `posthog_host`, without changing the stored configuration.

**Reason:** a token is given for one PostHog host, so the owner gives it again for another, and the host is never set without one (`instance/posthog-pair`).

**Tests:** `compliance/telemetry-exception-alone.test.ts › refuse a posthog_host of another origin without the token it is sent, and take one of the same origin or with the token`.

### `instance/backup-destination-follows`

When a write to `/config` changes `backup_path` or an `object_store_` setting, the server MUST take the destination they name into use for the copies and backups that begin after the write, without a restart.

**Tests:** `compliance/destination-settings.test.ts › takes a backup folder set through /config without a restart, and finishes a backup that was running in the folder it began in`, `compliance/destination-settings.test.ts › reports an object store that refuses its secret as unusable, keeps serving files from the disk, and takes the store once the secret is right`.

### `instance/backup-running-keeps-destination`

If the destination settings change while a backup runs, then the server MUST finish that backup in the destination it began in.

**Reason:** a backup is whole in one place or not written, never half in each.

**Tests:** `compliance/destination-settings.test.ts › takes a backup folder set through /config without a restart, and finishes a backup that was running in the folder it began in`.

### `instance/backup-health-opening`

While the settings name a backup folder or an object store that the server has neither taken into use nor found it cannot use, the server MUST answer `GET /health` with `backups.status` `off`, `backups.reason` `destination_opening` and no `backups.store_error`.

**Reason:** the store in use until then is not the one the owner has just set, so its fault would be read as the new one's.

**Tests:** `compliance/backup-folder.test.ts › says nothing of the backup folder set before while it opens the one set now, and then runs the backup that failed again`.

### `instance/attention-backup-opening`

While `backups.reason` of `GET /health` is `destination_opening`, when `GET /attention` completes its checks, the server MUST NOT include an entry of kind `backup`, or of kind `job` for the `backup` job, for a fault of the backup folder or the object store the settings named before.

**Tests:** `compliance/backup-folder.test.ts › says nothing of the backup folder set before while it opens the one set now, and then runs the backup that failed again`.

### `instance/backup-health-unusable`

While the backup folder or the object store the settings name cannot be used, the server MUST answer `GET /health` with `backups.status` `failing`, `backups.reason` `destination_unusable` and `backups.store_error` saying why.

**Tests:** `compliance/destination-settings.test.ts › reports an object store that refuses its secret as unusable, keeps serving files from the disk, and takes the store once the secret is right`, `compliance/store-address-refused.test.ts › keeps an object store it attached before attached while the address rules refuse it, says why in health, attention and the store list, purges nothing, and uses the store again once its host is public`.

### `instance/attention-backup-unusable`

While the backup folder or the object store the settings name cannot be used, when `GET /attention` completes its checks, the server MUST include one entry of kind `backup` with the reference `store` and the title `The backup destination cannot be used`.

**Tests:** `compliance/destination-settings.test.ts › reports an object store that refuses its secret as unusable, keeps serving files from the disk, and takes the store once the secret is right`, `compliance/store-address-refused.test.ts › keeps an object store it attached before attached while the address rules refuse it, says why in health, attention and the store list, purges nothing, and uses the store again once its host is public`.

### `instance/object-store-endpoint-bare`

If a write to `/config` sets `object_store_endpoint` to a URL that carries a user name or a password, then the server MUST answer `400 validation_error` naming `object_store_endpoint`, with no part of the URL in the refusal.

**Reason:** the object store's errors, which the server logs, carry the whole endpoint, so a credential belongs in `object_store_access_key_id` and `object_store_secret_access_key`.

**Tests:** `compliance/destination-settings.test.ts › takes an untidy object store setting in its plain spelling, and refuses an endpoint that carries a credential without repeating it`.

### `instance/object-store-plain-spelling`

When a write to `/config` sets an `object_store_` setting or `backup_path`, the server MUST store it in its plain spelling: an endpoint whose whole path is `/` without it, a prefix without a `/` at either end, a folder without a `/` at its end, and text without spaces at either end.

**Tests:** `compliance/destination-settings.test.ts › takes an untidy object store setting in its plain spelling, and refuses an endpoint that carries a credential without repeating it`, `compliance/backup-folder.test.ts › refuses a backup folder inside its data directory or its blob folder, judged where links lead, and makes none`.

### `instance/heartbeat-url-live`

When a write to `/config` sets `heartbeat_url`, the server MUST list the `heartbeat` job and send its next heartbeat to that URL, without a restart.

**Tests:** `compliance/destination-settings.test.ts › lists and sends the heartbeat to a heartbeat_url set through /config, without a restart`.

## Where the server may send

The server sends to the destinations its settings name: webhooks, `heartbeat_url`, `posthog_host`, the three OTLP endpoints and `object_store_endpoint`. While `allow_private_addresses` is `false`, the default, each is held to the rules webhooks are held to: "Where a webhook may send" in `events.md` says which addresses are public. A credential that may change the configuration must not reach the network the server runs on unless a person just confirmed it, so the switch changes only as `keys-and-oauth/step-up-recent` and `keys-and-oauth/step-up-socket` allow. The address rules refuse the server's requests to an attached object store when the switch is off and the host the store is addressed at is a name whose lookup finds an address that is not public, or the store has no `object_store_access_key_id` and the address its credentials are fetched from is not public.

### `instance/private-addresses-allowed`

When a write sets `allow_private_addresses` to `true` through `/config`, the server MUST send to destinations at addresses that are not public from then on, without a restart.

**Tests:** `compliance/destination-addresses.test.ts › sends no heartbeat to a name that leads to a private address until the switch is on`, `› takes an object store on a private address once a write to /config turns the switch on, and not before`, `compliance/store-address-refused.test.ts › uses an object store the address rules refused again under its own id once a write to /config turns allow_private_addresses on, with no restart`.

### `instance/destination-private-refused`

Where `allow_private_addresses` is `false`, if a write to `/config` sets `heartbeat_url`, `posthog_host` or `object_store_endpoint` to a URL whose host is an address that is not public, then the server MUST answer `400 validation_error` naming the setting, with no part of the URL in the refusal.

**Reason:** `heartbeat_url` and `posthog_host` are secrets, and a URL can carry a credential.

**Tests:** `compliance/destination-addresses.test.ts › refuses a heartbeat_url, posthog_host or object_store_endpoint written as a private address while the switch is off`.

### `instance/object-store-region-name`

If a write to `/config` sets `object_store_region` to text that, with the whitespace around it removed, is neither empty nor a name of 1 to 63 ASCII letters, digits, hyphens and underscores for which `https://s3.<name>.amazonaws.com/` is a valid URL, then the server MUST answer `400 validation_error` naming the setting.

**Reason:** `auto` and names such as `us-east-1` and `my_region` are names, and with no endpoint the store's address is built from the region.

**Tests:** `compliance/destination-settings.test.ts › refuses an object store region that is not a plain name, and takes the names real stores use`.

### `instance/object-store-bucket-name`

If a write to `/config` sets `object_store_bucket` to text that, with the whitespace around it removed, is neither empty nor a name of 1 to 255 ASCII letters, digits, dots, colons, hyphens and underscores other than `.` and `..`, then the server MUST answer `400 validation_error` naming the setting.

**Reason:** Ceph writes a tenant's bucket as `tenant:bucket`. The bucket is a segment of each request's path, which `.` and `..` cannot be.

**Tests:** `compliance/destination-settings.test.ts › refuses an object store bucket that is not a valid name, and takes the names real stores use`.

### `instance/object-store-virtual-host`

Where `object_store_endpoint` is set and `object_store_path_style` is `false`, the server MUST address the object store at the host made of `object_store_bucket`, a dot and the endpoint's host, with the bucket left out of the path, in each request it sends to the store and in each link the store signs, whatever the endpoint's host begins with.

**Tests:** `compliance/destination-addresses.test.ts › reaches an object store by virtual host at the bucket before the endpoint's host, and not while that host leads to a private address`.

### `instance/object-store-virtual-host-refused`

If a write to `/config` that sets `object_store_bucket`, `object_store_endpoint` or `object_store_path_style` leaves `object_store_path_style` `false` with both `object_store_bucket` and `object_store_endpoint` set, and the bucket is not labels of 1 to 63 lowercase ASCII letters, digits and hyphens joined by dots with no label starting or ending with a hyphen, the endpoint's host is an IP address, the endpoint's host holds an empty label or a label longer than 63 characters apart from one dot at its end, or the bucket, a dot and the endpoint's host, without one dot at its end, are longer than 253 characters, then the server MUST answer `400 validation_error` naming a setting the write sets, with no part of the endpoint in the refusal.

**Reason:** by virtual host the bucket is a part of a host name, which holds only such labels, carries no case and cannot go before an address. The endpoint is the store's own host, without the bucket: a host that begins with the bucket can be a store's own, as the bucket `s3` before `s3.store.example`. A resolver counts a host without the one dot at its end that names the root, and no other empty label.

**Tests:** `compliance/destination-settings.test.ts › refuses object store settings addressed by virtual host that cannot make the store's host, and takes the same values by path`.

### `instance/object-store-virtual-host-unusable`

While the stored `object_store_path_style` is `false` and the stored `object_store_bucket` and `object_store_endpoint` are values `instance/object-store-virtual-host-refused` refuses together, the server MUST NOT attach an object store.

**Tests:** `compliance/destination-settings.test.ts › starts over an emptied blob folder while the stored object store settings cannot make the store's host, names them on the attention list, and takes the store once path style is set again`, `› attaches no object store over a stored endpoint whose host holds an empty label or ends in more than one dot, and takes the longest host with one dot at its end`.

### `instance/object-store-virtual-host-start`

While the stored `object_store_path_style` is `false` and the stored `object_store_bucket` and `object_store_endpoint` are values `instance/object-store-virtual-host-refused` refuses together, when the server starts, the server MUST NOT refuse the start because the blob folder is missing or holds no marker.

**Reason:** only a running server can take the corrected settings through `/config`.

**Tests:** `compliance/destination-settings.test.ts › starts over an emptied blob folder while the stored object store settings cannot make the store's host, names them on the attention list, and takes the store once path style is set again`.

### `instance/object-store-virtual-host-told`

While `instance/object-store-virtual-host-unusable` keeps an object store from being attached, when `GET /attention` completes its checks, the server MUST include one entry of kind `backup` and reference `store` that names `object_store_path_style` and holds no part of the endpoint.

**Tests:** `compliance/destination-settings.test.ts › starts over an emptied blob folder while the stored object store settings cannot make the store's host, names them on the attention list, and takes the store once path style is set again`, `› attaches no object store over a stored endpoint whose host holds an empty label or ends in more than one dot, and takes the longest host with one dot at its end`.

### `instance/store-setting-unreadable-start`

Where `object_store_bucket` is set or its stored value does not read, and a stored setting whose key begins `object_store_` does not read, or where `object_store_bucket` is not set and the stored `backup_path` does not read, when the server starts, the server MUST NOT refuse the start because the blob folder is missing or holds no marker.

**Reason:** these are the settings that leave the server unable to tell which store is meant, and only a running server can take the corrected value through `/config`.

**Tests:** `compliance/destination-settings.test.ts › starts, attaches no object store, purges nothing and names the setting without its value while a stored object store setting does not read, and takes the store once it is set again`, `› starts over an emptied blob folder while a stored object store setting does not read, answers 503 for the file it held, and serves it once the setting is set again`, `› starts, purges nothing and names the setting without its value while a stored backup_path does not read, and purges the file once it is set again`, `› starts over a missing or empty blob folder while a stored backup_path does not read, leaves the folder and its store alone, and serves the files once the folder returns`.

### `instance/store-setting-unreadable-unused`

While `object_store_bucket` is set or its stored value does not read, if a stored setting whose key begins `object_store_` does not read, then the server MUST NOT attach an object store.

**Reason:** every one of these settings decides which store is reached, so the server uses a store only as the owner set it.

**Tests:** `compliance/destination-settings.test.ts › starts, attaches no object store, purges nothing and names the setting without its value while a stored object store setting does not read, and takes the store once it is set again`.

### `instance/store-setting-unreadable-told`

While `instance/store-setting-unreadable-unused` keeps an object store from being attached, when `GET /attention` completes its checks, the server MUST include one entry of kind `backup` and reference `store` that names each stored setting whose key begins `object_store_` and does not read, and holds none of their values.

**Tests:** `compliance/destination-settings.test.ts › starts, attaches no object store, purges nothing and names the setting without its value while a stored object store setting does not read, and takes the store once it is set again`.

### `instance/backup-path-unreadable-told`

While `object_store_bucket` is not set and the stored `backup_path` does not read, when `GET /attention` completes its checks, the server MUST include one entry of kind `backup` and reference `store` that names `backup_path` and does not hold its value.

**Tests:** `compliance/destination-settings.test.ts › starts, purges nothing and names the setting without its value while a stored backup_path does not read, and purges the file once it is set again`, `› starts over a missing or empty blob folder while a stored backup_path does not read, leaves the folder and its store alone, and serves the files once the folder returns`.

### `instance/store-setting-set-again`

When a write to `/config` leaves every stored setting whose key begins `object_store_` readable, the server MUST try again to attach the object store the settings name, without a restart.

**Tests:** `compliance/destination-settings.test.ts › starts, attaches no object store, purges nothing and names the setting without its value while a stored object store setting does not read, and takes the store once it is set again`, `compliance/destination-settings.test.ts › starts over an emptied blob folder while a stored object store setting does not read, answers 503 for the file it held, and serves it once the setting is set again`.

### `instance/store-unusable-no-purge`

While the object store or backup folder the stored settings name is not in use, because it cannot be used or because a stored setting that names it does not read, the server MUST NOT purge a blob.

**Reason:** the server decides what to purge from what every store it names holds and what their backups name.

**Tests:** `compliance/destination-settings.test.ts › starts, attaches no object store, purges nothing and names the setting without its value while a stored object store setting does not read, and takes the store once it is set again`, `› purges nothing while the object store the settings name cannot be used, and purges the same file once no store is named`, `› starts, purges nothing and names the setting without its value while a stored backup_path does not read, and purges the file once it is set again`, `› starts over a missing or empty blob folder while a stored backup_path does not read, leaves the folder and its store alone, and serves the files once the folder returns`, `› tries the object store again when a sweep finds it out of use, and purges the file once it answers, with no restart or settings write`.

### `instance/store-unusable-retried`

While the object store the stored settings name is not in use because it could not be used, when `blob-orphans` runs, the server MUST try again to attach that store before it decides what to purge.

**Reason:** a store that comes back then needs no restart and no write to `/config` before purging resumes.

**Tests:** `compliance/destination-settings.test.ts › tries the object store again when a sweep finds it out of use, and purges the file once it answers, with no restart or settings write`.

### `instance/object-store-away-start`

If the object store the stored settings name is one the instance has used, and it drops the connection or answers with a `5xx` status as the server starts, then the server MUST keep that store in use.

**Reason:** a store that restarts with the server, or sits behind a proxy or a published container port, can answer before it is ready. That says nothing of the bucket or the credentials.

**Tests:** `compliance/destination-settings.test.ts › keeps an object store it has used in use when the store drops the connection or answers 503 as it starts, and copies a file saved meanwhile once the store answers`.

### `instance/object-store-away-copied`

When an object store kept in use under `instance/object-store-away-start` answers again, the server MUST copy each file saved meanwhile to it as `blob-replicate` runs, with no backup, no restart and no write to `/config`.

**Tests:** `compliance/destination-settings.test.ts › keeps an object store it has used in use when the store drops the connection or answers 503 as it starts, and copies a file saved meanwhile once the store answers`.

### `instance/private-switch-off-refused`

If a write to `/config` sets `allow_private_addresses` to `false` while `heartbeat_url`, `posthog_host` or `object_store_endpoint` holds a URL whose host is an address that is not public, then the server MUST answer `400 validation_error` naming that setting.

**Tests:** `compliance/destination-addresses.test.ts › refuses a heartbeat_url, posthog_host or object_store_endpoint written as a private address while the switch is off`.

### `instance/heartbeat-private-unsent`

Where `allow_private_addresses` is `false`, if the host of `heartbeat_url` is a name whose lookup finds any address that is not public, then the server MUST NOT send the heartbeat.

**Tests:** `compliance/destination-addresses.test.ts › sends no heartbeat to a name that leads to a private address until the switch is on`.

### `instance/posthog-host-private-unsent`

Where `allow_private_addresses` is `false`, if the host of `posthog_host` is a name whose lookup finds any address that is not public, then the server MUST NOT send an exception report to it.

**Reason:** any key holding `config.manage` can set the host, and each report carries the project token.

**Tests:** `compliance/destination-addresses.test.ts › sends no exception report to a name that leads to a private address until the switch is on`.

### `instance/otlp-endpoint-private-refused`

Where `allow_private_addresses` is `false`, if a write to `/config` sets `otel_exporter_otlp_endpoint`, `otel_exporter_otlp_traces_endpoint`, `otel_exporter_otlp_logs_endpoint` or `otel_exporter_otlp_metrics_endpoint` to a URL whose host is an address that is not public, then the server MUST answer `400 validation_error` naming the setting, with no part of the URL in the refusal.

**Reason:** any key holding `config.manage` can set an endpoint and the headers sent to it, so an endpoint is held to the rule webhooks are held to. The endpoints are secrets.

**Tests:** `compliance/destination-addresses.test.ts › refuses an OTLP endpoint written as a private address while the switch is off`.

### `instance/otlp-endpoint-private-unsent`

Where `allow_private_addresses` is `false`, if the host of the OTLP endpoint a trace or a log record is posted to is a name whose lookup finds any address that is not public, then the server MUST NOT send the trace or the log record to it.

**Reason:** the lookup is made as each export is sent, so a name that later leads to this machine's network is refused then.

**Tests:** `compliance/destination-addresses.test.ts › sends no trace or log record to a name that leads to a private address until the switch is on`.

### `instance/object-store-private-unusable`

Where `allow_private_addresses` is `false` and the server has never attached an object store at the stored `object_store_bucket` and `object_store_prefix`, when the server has finished its attempt to attach the object store the stored settings name, if the host the object store is addressed at, the endpoint's own or the one `instance/object-store-virtual-host` makes, is a name whose lookup finds any address that is not public, then the server MUST answer `GET /health` with `backups.reason` `destination_unusable`.

**Reason:** the object store is never reached, so it cannot be used, and the owner sees why where every other unusable destination is reported (`instance/backup-health-unusable`). The attempt runs after a write to `/config` has been answered, so until it finishes `GET /health` can still answer for the destination the server had before. A store already attached there under a recorded id keeps that attachment.

**Tests:** `compliance/destination-addresses.test.ts › takes an object store on a private address once a write to /config turns the switch on, and not before`, `› reaches an object store by virtual host at the bucket before the endpoint's host, and not while that host leads to a private address`.

### `instance/object-store-refused-unusable`

While the address rules refuse the server's requests to an attached object store, the server MUST answer `GET /health` with `backups.status` `failing`, `backups.reason` `destination_unusable` and a `backups.store_error` that names `allow_private_addresses`, whether or not `backup_interval_seconds` is 0.

**Reason:** a refused store takes no copy and no backup, and only the switch or the store's address can change that, so the owner reads which one decides it where every other unusable destination is reported (`instance/backup-health-unusable`).

**Tests:** `compliance/store-address-refused.test.ts › keeps an object store it attached before attached while the address rules refuse it, says why in health, attention and the store list, purges nothing, and uses the store again once its host is public`, `› names the credentials fetch, not the store's address, when the address rules refuse it for an object store with no access key, and keeps that store attached`.

### `instance/object-store-refused-ends`

When the address rules let through a request to an attached object store after refusing one, the server MUST NOT answer `GET /health` with a `backups.store_error` that names `allow_private_addresses` until they refuse a request to that store again, whether or not a run of `blob-replicate` has ended since.

**Reason:** the last copy run's refusal says what the store did then, so health that kept repeating it would name an address rule that no longer refuses. A later run of `blob-replicate` that fails for another reason still gives its own error in `backups.store_error`.

**Tests:** `compliance/store-address-refused.test.ts › keeps an object store it attached before attached while the address rules refuse it, says why in health, attention and the store list, purges nothing, and uses the store again once its host is public`.

### `instance/object-store-unmarked`

When an attached object store answers a run of `blob-integrity`, `blob-replicate` or `blob-orphans`, or a backup, without the `.marfa-store` marker of the store the server attached, the server MUST answer `GET /health` with `backups.status` `failing` and a `backups.store_error` that says the bucket does not hold this store's marker, until that store answers with the marker.

**Reason:** a bucket that was emptied, or an address that reaches another bucket, holds none of the copies the copy record names, and `stores/object-store-itself` keeps those copies on the record, so nothing else tells the owner. A request the store refuses or leaves unanswered shows neither that the marker is gone nor that it is back. A backup is still put, since refusing it would leave the owner with none newer, but it thins no backup and deletes no part there. A restart takes a bucket that holds no marker as a new store.

**Tests:** `compliance/blob-store-bounds.test.ts › says in health, attention and the store list that the bucket lost the store's marker, purges nothing, still puts a backup, and clears once the marker is back`.

### `instance/object-store-unmarked-title`

While `instance/object-store-unmarked` holds, when `GET /attention` completes its checks, the server MUST include one entry of kind `backup` with the reference `store` and the title `The object store is not the one the server keeps copies in`.

**Tests:** `compliance/blob-store-bounds.test.ts › says in health, attention and the store list that the bucket lost the store's marker, purges nothing, still puts a backup, and clears once the marker is back`.

### `instance/object-store-unmarked-no-purge`

While `instance/object-store-unmarked` holds, the server MUST NOT purge a blob.

**Reason:** the server cannot read which files the backups in the store it attached name.

**Tests:** `compliance/blob-store-bounds.test.ts › says in health, attention and the store list that the bucket lost the store's marker, purges nothing, still puts a backup, and clears once the marker is back`.

### `instance/object-store-refused-credentials`

If the address rules refuse the request that fetches an attached object store's credentials, then the server MUST answer `GET /health` with a `backups.store_error` that names the credentials fetch and does not name the object store's address.

**Reason:** the store's own address can be public, so an error that blamed it would send the owner to change the wrong setting.

**Tests:** `compliance/store-address-refused.test.ts › names the credentials fetch, not the store's address, when the address rules refuse it for an object store with no access key, and keeps that store attached`.

### `instance/object-store-refused-no-purge`

While the address rules refuse the server's requests to an attached object store, the server MUST NOT purge a blob.

**Reason:** the server decides what to purge from what every store it names holds and what their backups name, and a store it cannot reach was not surveyed.

**Tests:** `compliance/store-address-refused.test.ts › keeps an object store it attached before attached while the address rules refuse it, says why in health, attention and the store list, purges nothing, and uses the store again once its host is public`.

### `instance/object-store-refused-returns`

When `blob-replicate` or `blob-orphans` runs after the host an attached object store is addressed at leads only to public addresses again, the server MUST use that store again under its own id, without a restart or a write to `/config`.

**Tests:** `compliance/store-address-refused.test.ts › keeps an object store it attached before attached while the address rules refuse it, says why in health, attention and the store list, purges nothing, and uses the store again once its host is public`.

### `instance/object-store-refused-switch-on`

When a write to `/config` sets `allow_private_addresses` to `true` while the address rules refuse the server's requests to an attached object store, the server MUST use that store again under its own id, without a restart.

**Tests:** `compliance/store-address-refused.test.ts › uses an object store the address rules refused again under its own id once a write to /config turns allow_private_addresses on, with no restart`.

## Start-only settings

The environment variables below are read once, when the server starts. Each is named `MARFA_` and what it sets.

| Setting                             | Default                                              | Allowed values                                                     | What it sets                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                          |
| ----------------------------------- | ---------------------------------------------------- | ------------------------------------------------------------------ | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `MARFA_PORT`                        | `8600`                                               | Whole number, 0 to 65535                                           | The port the server listens on. Zero lets the operating system assign a port.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                         |
| `MARFA_LISTEN_HOST`                 | None                                                 | Any text                                                           | The IP address or hostname the public HTTP listener binds to. Unset uses the runtime's unspecified address: IPv6 when available, otherwise IPv4.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                      |
| `MARFA_DATABASE_PATH`               | `./data/marfa.db`                                    | Any text                                                           | The path of the database file. A value starting with `file:` is passed to the database as written, and `:memory:` opens a database held in memory.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                    |
| `MARFA_CONTROL_SOCKET`              | None                                                 | Any text                                                           | Absolute private Unix socket path. Defaults to control/marfa.sock beside the database. Its directory must belong to the server account with mode 0700.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                |
| `MARFA_CONTROL_ONLY`                | `false`                                              | `true`, `1`, `yes`, `on`, `false`, `0`, `no` or `off`, in any case | Start only the private control listener, without public HTTP or background jobs, for local recovery.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                  |
| `MARFA_CLAIM_ADDRESS`               | None                                                 | An `https` origin, or an `http` one on a loopback name             | The sign-in address of an instance with no owner, for one that is claimed from another host. As it starts, the server stores it as `sign_in_address`, judged by that setting's rule, which also allows `http` only on `localhost`, `127.0.0.1` or `[::1]`. Once the instance has an owner, the server ignores it and logs that it did, and the address changes only through `/config`.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                |
| `MARFA_OWNER_RECOVERY`              | `false`                                              | `true`, `1`, `yes`, `on`, `false`, `0`, `no` or `off`, in any case | Whether each start of an instance with an owner prints a recovery code in the server's own log, with which the owner chooses a new password at `/setup` without a shell. The code works once, for 60 minutes, and the next start replaces it. Off, a start removes any code an earlier start printed. Behind a platform proxy or shared edge, set `MARFA_TRUSTED_PROXY_HEADER` and `MARFA_TRUSTED_PROXY_CIDRS`, or every caller shares one attempt limit and wrong guesses can block the owner's code for a while.                                                                                                                                                                                                                                                                                                                                                    |
| `MARFA_CLOUD_URL`                   | `https://cloud.marfa.so`                             | An `https` origin, or an `http` one on a loopback name             | Where Marfa Cloud is. The server sends to it only for a link the owner starts (`cloud/nothing-sent`).                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                 |
| `MARFA_CLOUDFLARED`                 | `cloudflared` beside the server's own executable     | An absolute path                                                   | The file the server runs as the tunnel connector while the instance is linked to Marfa Cloud (`cloud/connector-setting`). Where it is not set, the server runs the file `cloudflared` in the folder that holds its own executable, and it never searches `PATH` (`cloud/connector-beside`, `cloud/connector-no-path`). A missing or unrunnable file is reported in the link's `connector`, and the server keeps serving.                                                                                                                                                                                                                                                                                                                                                                                                                                              |
| `MARFA_TEST_HOOKS`                  | `false`                                              | `true`, `1`, `yes`, `on`, `false`, `0`, `no` or `off`, in any case | Serve the clock and fault routes a conformance harness drives on the private control socket. Never on the public listener. A server built without test hooks refuses to start when it is true. Leave off on every instance that holds real data.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                      |
| `MARFA_TEST_CLOCK_OFFSET_MS`        | `0` ms                                               | Whole number of milliseconds, 0 to 3153600000000                   | How far ahead of the system clock the server's clock starts. Needs `MARFA_TEST_HOOKS`, so a harness that moved the clock can restart the server without the time going back.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                          |
| `MARFA_TEST_CONTRACT_VERSION`       | The build's contract version                         | Whole number, 0 to 1000000                                         | The contract version the server speaks instead of the build's, in the root's `contract`, the `X-Marfa-Contract` header and the document's `info.version`. Needs `MARFA_TEST_HOOKS`, so a harness can show what a change of contract does to what the server kept.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                     |
| `MARFA_TEST_RELEASE`                | The build's release                                  | Three whole numbers joined by dots, such as `1.4.0`                | The release the server names as the root's `version`, the overview's `instance.version`, the metrics' `process.version`, the `release` of `GET /update` and the MCP `serverInfo` version, judges a plugin's `marfa` and a newer update against, and settles an update by, instead of the build's. Needs `MARFA_TEST_HOOKS`, so a harness can reach what only a release does.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                          |
| `MARFA_TEST_TUNING`                 | None                                                 | Comma-separated `name=value` pairs                                 | Changes a timing or a batch size the server fixes: `interval.<job>` or `interval.*` in milliseconds (neither reaches `backup`, whose interval is the stored `backup_interval_seconds`, and `interval.backup` is refused), `housekeeping_poll_ms`, `write_wait_ms`, `upload_idle_ms`, `blob_read_idle_ms`, `response_idle_ms`, `inbound_idle_ms`, `connector_hold_ms`, `fingerprint_fill_pause_ms` (the pause between pages of the fingerprint fill, `0` by default) or `upgrade_report_ms` (the time between the lines the server logs during a database upgrade, `10000` by default) in milliseconds, or `enrichment_batch`, `blob_replicate_batch`, `blob_replicate_batch_bytes`, `blob_integrity_batch`, `blob_integrity_batch_bytes` or `fingerprint_fill_batch` (the versions a page of the fingerprint fill walks, `500` by default). Needs `MARFA_TEST_HOOKS`. |
| `MARFA_TEST_NO_LOCKS`               | None                                                 | An absolute path                                                   | A folder under which every lock the server tries, except an update's lock beside the programs, fails as on a file system that takes no locks. Needs `MARFA_TEST_HOOKS`.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                               |
| `MARFA_TEST_NETWORK_SHARE`          | None                                                 | An absolute path                                                   | A folder the server finds, with everything under it, to be on a network file system. Needs `MARFA_TEST_HOOKS`.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                        |
| `MARFA_TEST_MACOS_ACCESS`           | None                                                 | An absolute path                                                   | A file whose lines, each `asking <folder>`, `refused <folder>` or `allowed <folder>`, say what macOS answers about access to that folder and everything in it. The server reads it again each time it opens a folder. Needs `MARFA_TEST_HOOKS`.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                       |
| `MARFA_MAX_CONNECTIONS`             | `1024`                                               | Whole number, 1 to 1000000                                         | The most connections the public listener, with the tunnel listener while a link to Marfa Cloud is linking or linked, holds open at once. The server lowers it at start where the open-file limit leaves too little room ("Open connections").                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                         |
| `MARFA_MAX_CONNECTIONS_PER_ADDRESS` | `256`                                                | Whole number, 1 to 1000000                                         | The most connections the public listener holds open for one caller address, where the listener does not believe a forwarded address. An IPv6 address counts with the rest of its /64. A value above `MARFA_MAX_CONNECTIONS` has no effect.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                            |
| `MARFA_BLOB_PATH`                   | `./data/blobs`                                       | Any text                                                           | The folder of the disk store, where every upload lands.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                               |
| `MARFA_ENRICHMENT_TESSDATA_DIR`     | None                                                 | Any text                                                           | A folder of OCR language models.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                      |
| `MARFA_TRUSTED_PROXY_CIDRS`         | None                                                 | Comma-separated CIDR ranges, IPv4 or IPv6                          | The address ranges of the proxies whose `X-Forwarded-For` header, or the header `MARFA_TRUSTED_PROXY_HEADER` names, the server believes. When empty, `X-Forwarded-For` is ignored.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                    |
| `MARFA_TRUSTED_PROXY_HEADER`        | None                                                 | An HTTP header name                                                | The name of a header that the platform's edge overwrites with the client address, believed only from a peer inside `MARFA_TRUSTED_PROXY_CIDRS`, which it needs. While it is set, `X-Forwarded-For` is ignored.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                        |
| `MARFA_KEY_SALT`                    | None. Generated on first start into `marfa.secrets`. | Text with no whitespace around it                                  | The salt for hashing API keys and app tokens. Changing it invalidates every existing key and token. Unset, the server uses the salt in `marfa.secrets`, which it generated on first start.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                            |
| `MARFA_AUTH_SECRET`                 | None. Generated on first start into `marfa.secrets`. | Text of at least 32 characters, with no whitespace around it       | The secret that signs sign-in cookies, authorize queries, reach proofs and credential-free blob links. It must be at least 32 characters. Unset, the server uses the secret in `marfa.secrets`, which it generated on first start.                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                    |

### `instance/secrets-generated`

When the server starts for the first time and `MARFA_KEY_SALT` or `MARFA_AUTH_SECRET` is unset, the server MUST generate the unset secret into the file `marfa.secrets` beside the database, readable by its owner alone.

**Reason:** an instance that is not configured by hand still has secrets of its own. A secret given in the environment is used as given and is not written to the file.

**Tests:** `compliance/hook-free-server.test.ts › generates both into a file only its owner can read, and keeps them across a restart`, `compliance/hook-free-server.test.ts › writes only the secret the environment does not give, and none when it gives both`.

### `instance/secrets-kept`

When the server starts and `marfa.secrets` holds a secret that the environment does not give, the server MUST use the secret in the file and generates no other.

**Reason:** regenerating the salt would end every key.

**Tests:** `compliance/hook-free-server.test.ts › uses the secret in the file, and refuses to replace a file that was lost`.

### `instance/secrets-missing-refused`

If the database exists, `marfa.secrets` does not and `MARFA_KEY_SALT` is unset when the server starts, then the server MUST refuse to start and name `MARFA_KEY_SALT`.

**Reason:** a new salt would end every key, so a lost file is for the owner to restore and never for the server to replace.

**Tests:** `compliance/hook-free-server.test.ts › uses the secret in the file, and refuses to replace a file that was lost`.

### `instance/files-private`

While the server runs, the server MUST keep its database, the database's log files and its blob folder readable and writable by its own account alone, whatever umask it started under.

**Reason:** the database holds every item and the owner's credentials, and the blob folder holds every file's bytes.

**Tests:** `compliance/hook-free-server.test.ts › keeps no file or folder in its data folder open to group or others, though it starts under umask 022`.

### `instance/files-tightened`

When the server starts and its own account owns its database, one of the database's log files or its blob folder, and another account could read or enter it, the server MUST make it private to its own account before it serves a request.

**Reason:** a file made by an earlier start, or by an operator, keeps its mode and access control list unless the server changes them.

**Tests:** `compliance/hook-free-server.test.ts › makes a database and blob folder it owns private when an earlier start left them open`, `› makes a database named by a file URI with an escaped path private when an earlier start left it open`.

### `instance/files-folder-kept`

When the server starts and the folder that holds its database already exists, the server MUST NOT change the mode or the access control list of that folder or of any file in it other than the database, the database's log files, the copies of the database the server makes before an upgrade, the server's secrets file, the file `<database file>.server-lock` the server keeps beside the database and the file `<database file>.release` the server writes there (`instance/files-release-named`).

**Reason:** an operator may keep the database in a folder that holds other things, and only the server's own files are the server's to change.

**Tests:** `compliance/hook-free-server.test.ts › leaves a shared folder that holds its database, and the other files there, as they were`.

### `instance/files-release-named`

When the server serves requests from a database file, the server MUST replace the file `<database file>.release` with one line holding its own release, written whole or not at all and readable and writable only by the server's account.

**Reason:** the command line reads from this file which release last served the database while no server runs, and the file is as private as the database it names.

**Tests:** `compliance/hook-free-server.test.ts › names its release beside its database once it serves, and not before`.

### `instance/files-release-unnamed`

If the server refuses to start or has not yet served requests from a database file, then the server MUST NOT change the file `<database file>.release`.

**Reason:** the file names the release that last served the database, and a refused start did not serve it.

**Tests:** `compliance/hook-free-server.test.ts › names its release beside its database once it serves, and not before`.

### `instance/files-link-refused`

If the server's database, one of the database's log files or its blob folder is a symbolic link when the server starts, however its path is written, then the server MUST refuse to start, name the path and leave what the link points to unchanged.

**Reason:** the server changes modes only on what it keeps, and a link can point anywhere.

**Tests:** `compliance/hook-free-server.test.ts › refuses to start on a blob folder that is a symbolic link, and leaves what it points to as it was`, `› refuses to start on a blob folder named through a symbolic link with a trailing slash, and leaves what it points to as it was`.

### `instance/files-blobs-owned`

If the server's blob folder exists when the server starts and another account owns it, then the server MUST refuse to start, name the folder and leave it unchanged.

**Reason:** the server writes the owner's files inside its blob folder, and only a folder of its own is one it can keep private.

**Tests:** `compliance/hook-free-server.test.ts › refuses to start on a blob folder another account owns, and leaves it as it was`.

### `instance/files-blobs-apart`

If the server's blob folder is the folder that holds its database, or a folder above it, when the server starts, then the server MUST refuse to start, name the blob folder and leave it unchanged.

**Reason:** the server makes its blob folder private, and the folder that holds the database, with the other files in it, is not the server's to change (`instance/files-folder-kept`).

**Tests:** `compliance/hook-free-server.test.ts › refuses a blob folder that is the folder holding its database, or one above it, and leaves that folder as it was`.

### `instance/files-memory-none`

While the server's database is held in memory, the server MUST NOT check, make or change a database file, its log files or a secrets file.

**Reason:** a database held in memory keeps nothing in a file, so no folder holds a database the server must guard, and the server keeps its secrets in memory too.

**Tests:** `compliance/hook-free-server.test.ts › starts with an in-memory database from a folder other accounts can add files to, and makes nothing there`.

### `instance/files-way-guarded`

If another account could replace or remove what a folder on the path to the server's database or blob folder holds when the server starts, because that account owns the folder, may write to it while it is not both owned by the system's administrator account and marked sticky, or owns a symbolic link on that path or may change or remove one through its access control list, then the server MUST refuse to start, name the folder or link and leave the database and the blob folder unchanged.

**Reason:** whoever can replace a folder on the way decides which files the server makes private and where it writes the owner's data.

**Tests:** `compliance/hook-free-server.test.ts › refuses to start when another account could write to a folder on the way to its blob folder, and leaves the blob folder as it was`, `› refuses to start through a symbolic link whose access control list lets another account remove it`.

### `instance/files-holder-shared`

If another account may add files to the folder that holds the server's database, or to the folder the server would make its blob folder in, when the server starts, then the server MUST refuse to start, name the folder and make no file in it.

**Reason:** a file another account made first under a name the server keeps would be the file the server then writes the owner's data in.

**Tests:** `compliance/hook-free-server.test.ts › refuses to start with its database in a folder other accounts can add files to, and makes nothing there`.

### `instance/files-reach-refused`

If the folder that holds the server's database, or the folder the server would make its blob folder in, passes access to another account on to the files made in it, through its access control list, when the server starts, then the server MUST refuse to start, name the folder and make no file in it.

**Reason:** a file made in such a folder takes the folder's entries whatever the umask, so another account could read the database or a blob before the server could close it.

**Tests:** `compliance/hook-free-server.test.ts › refuses to start in a database folder that passes access on to another account, and makes nothing there, not even its control socket's folder`, `› refuses to make its blob folder in a folder that passes access on to another account, and makes nothing there`.

### `instance/unknown-setting-warned`

When the server starts and the environment holds a variable whose name begins with `MARFA_` and names no setting of the server and none that the `marfa` command reads from a shell, the server MUST log one warning for each such variable, naming the variable and the closest setting when one is near, and containing no part of the variable's value.

**Reason:** a setting that was renamed or removed, or one spelled wrongly, would otherwise leave the owner on the default with no word of it. The server still starts, because the same variable can be a leftover that does no harm, and the warning is where the owner looks for it. A value is never logged, since a misnamed variable can hold a secret.

**Tests:** `compliance/hook-free-server.test.ts › warns once of each MARFA_ variable it does not read, names the setting it is near, and starts`.

### `instance/unknown-setting-no-ignored-name`

When the setting closest to an unknown variable is one that the server ignores because its test hooks are off, the server MUST NOT offer the name it ignores as the correction.

**Reason:** a variable that seeds a stored setting, or that runs a test hook, does nothing on a server without hooks, so the correction would lead the owner to another variable the server ignores. The warning names the stored setting instead, and the way to set it.

**Tests:** `compliance/hook-free-server.test.ts › warns once of each MARFA_ variable it does not read, names the setting it is near, and starts`.

### `instance/unknown-secret-name-refused`

If the environment holds a variable that names no setting of the server and is within two edits of the name of a secret, `MARFA_KEY_SALT` or `MARFA_AUTH_SECRET`, ignoring case and whatever the variable's prefix, and holds no variable named for that secret, then the server MUST refuse to start and name the variable and the secret.

**Reason:** a misspelled secret would not stop the server, which makes a secret of its own where the environment gives none: a new salt ends every key, and a new authentication secret ends every sign-in. This is the one misspelling that costs more than the start it stops. A wrong prefix, such as `MARF_AUTH_SECRET`, is as likely a slip as a wrong letter, so the name is judged whatever it begins with. When the secret itself is set, nothing is replaced, so the start goes on and the near name draws the ordinary warning.

**Tests:** `compliance/hook-free-server.test.ts › refuses a variable a letter from the name of a secret, which the server would replace, and starts without it`, `compliance/hook-free-server.test.ts › starts, and warns of the near name, when the secret itself is set`.

### `instance/unknown-setting-warned-after-refusal`

If another setting refuses the start, then the server MUST NOT log the warning for an unknown variable.

**Reason:** a refused start shows what to fix and no more, so a leftover variable's warning does not bury the refusal.

**Tests:** `compliance/hook-free-server.test.ts › logs no warning when another setting refuses the start`.

### `instance/proxy-header-trusted-peer`

While both `MARFA_TRUSTED_PROXY_HEADER` and `MARFA_TRUSTED_PROXY_CIDRS` are set, the server MUST read a caller's address from the header only when the request's peer is inside the ranges, and the peer's address stands for any other request.

**Tests:** `compliance/trusted-proxy.test.ts › is read only from a peer inside the ranges when ranges are set`.

### `instance/proxy-header-needs-ranges`

If `MARFA_TRUSTED_PROXY_HEADER` is set and `MARFA_TRUSTED_PROXY_CIDRS` is not, then the server MUST refuse to start with exit status 1 and a line that names `MARFA_TRUSTED_PROXY_CIDRS` as the setting to add.

**Reason:** the header holds the caller's address only when the edge that writes it sent the request, and the ranges are what tell the server which peers are that edge. A tunnel to a native server on the same machine connects from `127.0.0.0/8,::1/128`; a platform that does not publish its edge's addresses names `0.0.0.0/0,::/0`, so trusting every peer is a setting someone wrote down.

**Tests:** `compliance/trusted-proxy.test.ts › without MARFA_TRUSTED_PROXY_CIDRS stops the server starting, with a line that names the ranges to set`, `compliance/trusted-proxy.test.ts › is read only from a peer inside the ranges when ranges are set`.

### `instance/proxy-header-single`

If the header named by `MARFA_TRUSTED_PROXY_HEADER` holds a list, is sent more than once or does not hold one IP address, then the server MUST use the peer's address.

**Reason:** an edge writes exactly one address, so anything else did not come from it.

**Tests:** `compliance/trusted-proxy.test.ts › is read from a peer inside the ranges only when it holds one address`.

### `instance/proxy-forwarded-walk`

While `MARFA_TRUSTED_PROXY_CIDRS` is set and `MARFA_TRUSTED_PROXY_HEADER` is not, when a request's peer is inside the ranges, the server MUST read the entries of `X-Forwarded-For` from right to left, skip the entries inside the ranges, and take the first entry outside them as the caller's address, or the leftmost entry if every entry is inside, or the peer's address if there are none.

**Reason:** each proxy appends the address it saw, so only the entries right of the first address outside the ranges were written by a proxy. Everything further left came from the caller.

**Tests:** `compliance/trusted-proxy.test.ts › is read from the right, skipping the proxies, so that an address the caller wrote further left is never taken`, `compliance/trusted-proxy.test.ts › is ignored from a peer outside the ranges`.

### `instance/proxy-forwarded-malformed`

When the server walks `X-Forwarded-For` and meets an entry that is not an IP address, the server MUST stop there and take the last trusted address it read as the caller's address.

**Tests:** `compliance/trusted-proxy.test.ts › stops at an entry that is not an address and takes the last proxy address it read`.

### `instance/proxy-forwarded-limit`

When the server walks `X-Forwarded-For`, the server MUST read at most 32 entries.

**Reason:** more hops than any real chain of proxies has are not read, so a long header costs no more than a short one.

**Tests:** `compliance/trusted-proxy.test.ts › reads at most 32 entries, however long the chain`.

### `instance/proxy-mapped-address`

When the server compares an address with `MARFA_TRUSTED_PROXY_CIDRS` or reads one from a header, the server MUST treat an IPv4-mapped IPv6 address as the IPv4 address it maps.

**Tests:** `compliance/trusted-proxy.test.ts › treats an IPv4-mapped IPv6 address as the IPv4 address it maps, in the ranges and in the chain`.
