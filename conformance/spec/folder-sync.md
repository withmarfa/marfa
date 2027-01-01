# Keeping in step

A folder is a `system.folder` item on the instance, with its settings, query and ID. A directory is a place on a machine's disk that follows a folder, with a working copy and a queue. A statement about what a device does on disk says directory; one about what the instance holds says folder. The device and queue rules also apply (`device.md`, `queue-and-verdicts.md`).

This chapter holds how a watch or a command keeps a folder in step with the server: keeping up, pulls and pushes, watching every folder, and the reports a folder sends.

## Keeping up

### `folder-sync/push-catches-up`

When a folder sync finishes its drain, a device MUST catch up the working copy before pulling its files.

**Tests:** `device/folders.test.ts › takes another device's change at the next push, without a hydration`.

### `folder-sync/pull-catches-up`

When a directory is pulled with a server named and without `--no-catch-up`, a device MUST catch up the working copy before writing any file.

**Reason:** a person who pulls to get what the server holds would otherwise get the state of the last catch-up, which a change another client made since, such as a move of an item's placement, is not in.

**Tests:** `device/folders.test.ts › takes another device's change at a pull alone, without a hydration`, `device/folders-placement.test.ts › moves a file to the placement another client gave its item, at a pull alone`.

### `folder-sync/pull-sends-nothing`

When a directory is pulled with a server named and without `--no-catch-up`, a device MUST send no write to the server.

**Tests:** `device/folders.test.ts › takes another device's change at a pull alone, without a hydration`.

### `folder-sync/pull-keeps-unsent-edit`

When a directory is pulled after a catch-up takes another client's change to an item whose edit the directory has queued and not sent, a device MUST keep the words of the edit in the item's file.

**Reason:** the edit stays queued over the item the copy holds, so the file still matches it, and the next push sends it against the server's newer version under the rules for a write made from an older version.

**Tests:** `device/folders.test.ts › keeps the words a person saved and a scan queued, when a pull catches up with another client's change to the same note`.

### `folder-sync/pull-keeps-refused-edit`

If a run ends after the server refused an edit from a file and before the folder recorded the refusal, then a device MUST keep the words of the edit in the file at the next pull.

**Reason:** a refused edit does not wait to be sent, so nothing in the file's record says that the file holds text the server does not. An edit the server took leaves nothing to keep, and its file takes a later version.

**Tests:** `device/folders-cut-refusal-live.test.ts › keeps an edit the server refused with %s at a pull after another client's edit, and takes that client's edit where the server took this folder's`.

### `folder-sync/pull-no-catch-up`

When `folders pull` is given `--no-catch-up`, the CLI MUST write from the working copy as the last catch-up left it, reading no event from the server.

**Tests:** `device/folders.test.ts › takes another device's change at a pull alone, without a hydration`.

### `folder-sync/pull-restored-stops`

When a pull's catch-up finds the folder's server restored (`folder-setup/restored-stops`), a device MUST write no file.

**Tests:** `device/folders-rolled-back-live.test.ts › stops a pull that finds the server restored, and writes nothing`.

### `folder-sync/watch-follows`

While a folder watch runs, a device MUST apply server changes to the working copy without a full hydration while the cursor remains valid.

**Tests:** `device/folders.test.ts › takes another device's change while watching, without a hydration`.

### `folder-sync/watch-follows-files-written`

While a folder watch runs, a device MUST write the received server changes at a subsequent pass.

**Tests:** `device/folders.test.ts › takes another device's change while watching, without a hydration`.

### `folder-sync/expired-folder-hydrates`

When a folder’s cursor has aged out of the server log, a device MUST hydrate a fresh copy before continuing its push or watch.

**Tests:** `device/folders.test.ts › hydrates again at a push whose cursor the log has aged past`, `device/folders.test.ts › hydrates again while watching when the log ages past its cursor`.

### `folder-sync/watch-awaits-first-hydration`

While a folder's copy has not completed its first hydration, a device MUST NOT end a watch of the folder because the copy does not hold the folder's `system.folder` item.

**Reason:** `folders add` with `--yes` hydrates nothing, so a watch's first passes can meet a copy that does not yet hold the folder's `system.folder` item, which is a hydration still to come and not a folder the key cannot read. Writing no file meanwhile is `folder-sync/pull-waits-for-whole-copy`.

**Tests:** `device/folders.test.ts › waits for the first hydration instead of ending on a copy without the folder's settings`.

### `folder-sync/pull-waits-for-whole-copy`

While a hydration of a folder's copy has started and not completed, or the folder's copy is stale, a device MUST refuse a pull of the folder `hydration_incomplete`, writing and removing no file.

**Reason:** a copy still filling answers its reads from the items it has been given (`device/read-partial-answers`), and an item it has not been given yet is not an item the server deleted; a stale copy (`device/read-stale-answers`) holds items the server may since have changed or deleted, and a file written from one would overwrite a newer one.

**Tests:** `device/folders.test.ts › keeps every file through a hydration that stopped part way, and pulls nothing from its copy`.

### `folder-sync/reach-changed-push-rebuilds`

When any drain of a folder push or a send-only run, the drain after the push's pull included, ends `copy_expired` with the reason `reach_changed`, a device MUST hydrate the copy again and drain once more in the same run, sending each write still waiting once and reporting the verdict of every write that either drain settled.

**Reason:** A key that is replaced or narrowed changes the reach the copy was built under (`device/reach-changed`), and a run that stopped there would leave every write behind it waiting for no cause the person can act on. The rebuild reads under the new reach, so nothing the new key cannot read stays in the copy. A verdict the first drain settled is final in the queue, and a report without it would tell the person that a refused write was taken.

**Tests:** `device/folders.test.ts › builds the copy again and delivers every waiting write in the same $run`, `device/folders.test.ts › reports a refusal from before the reach changed with the writes sent after the rebuild`, `device/folders.test.ts › builds the copy again where the drain after the pull meets the changed reach, and finishes the push`, `device/folders.test.ts › reports a placement refused where its own read meets the changed reach, and does not send it again`.

### `folder-sync/reach-changed-push-pulls-again`

When the drain after a folder push's pull hydrates the copy again under `folder-sync/reach-changed-push-rebuilds`, a device MUST pull once more in the same run, and drain once more where that pull queued the placement of a file it wrote.

**Reason:** The first pull wrote the directory out from the copy built under the old reach. Pulling from the rebuilt copy writes what the new reach holds in the same push, rather than leaving it for the next one. A file bound to an item the new key cannot read is not removed by that pull; the next scan reports it as lost (`folder-files/lost-item-unchanged-held`).

**Tests:** `device/folders.test.ts › pulls again after a rebuild at the drain after the pull, writing what the new reach holds and keeping a file it no longer reads`.

### `folder-sync/reach-changed-push-once`

If a drain of a folder push or a send-only run that has already rebuilt its copy for a changed reach also ends `copy_expired` with the reason `reach_changed`, then a device MUST end the run `copy_expired` without hydrating again, keeping the writes still waiting.

**Reason:** A reach that changes again at once is changing under the run, and rebuilding without end would spend the key's rate limit and never finish.

**Tests:** `device/folders.test.ts › builds the copy again only once in a push, and ends it copy_expired where the reach changes again`.

### `folder-sync/reach-changed-rebuild-fails`

If the hydration a folder push takes for a changed reach fails, then the CLI MUST end the push with that hydration's own error and exit code, keeping the writes still waiting for the next push.

**Reason:** The person acts on why the rebuild failed, such as a server that cannot be reached, not on the changed reach the rebuild was answering.

**Tests:** `device/folders.test.ts › ends the push with the rebuild's own failure, keeping the writes for the next push`.

### `folder-sync/reach-changed-watch-rebuilds`

When a folder watch's drain ends `copy_expired` with the reason `reach_changed`, a device MUST hydrate the copy again and send the writes still waiting without ending the watch.

**Tests:** `device/folders.test.ts › builds the copy again while watching and delivers every waiting write, still watching`.

### `folder-sync/failed-hydration-retried`

When a folder push previously failed to hydrate a usable copy, a device MUST retry hydration at the next push.

**Tests:** `device/folders.test.ts › hydrates at the next push after one whose hydration failed`.

### `folder-sync/watch-hydration-retry`

When a folder watch hydration fails environmentally, a device MUST retry hydration after a delay.

**Tests:** `device/folders.test.ts › keeps watching through a hydration that failed, and tries it again`, `device/folders.test.ts › waits out a rate limit's Retry-After before hydrating again while watching`.

### `folder-sync/watch-retry-delay`

When a folder watch repeatedly fails to hydrate environmentally, a device MUST double its retry delay from one second up to thirty seconds, except for a longer `Retry-After` delay capped at 300 seconds.

**Tests:** `device/binding-folders-retry.test.ts › retries folder hydration at $name on the manual clock`.

### `folder-sync/catchup-failure-pull`

When a folder push’s catch-up fails environmentally but its copy remains usable, a device MUST pull from the held copy.

**Tests:** `device/folders.test.ts › pulls at a push that cannot reach the server, and says the catch-up failed`.

### `folder-sync/catchup-failure-said`

When a folder push’s catch-up fails environmentally, the CLI MUST report why catch-up failed.

**Tests:** `device/folders.test.ts › pulls at a push that cannot reach the server, and says the catch-up failed`.

### `folder-sync/no-server-writes-undelivered`

If a device syncs a folder it opened with no server while the folder's writes wait, then a device MUST report a write undelivered.

**Reason:** a copy opened without a server cannot make the restore checks (`folder-setup/restored-checked-before-send`), so the writes wait for a sync that names one.

**Tests:** `device/binding-folders-no-server.test.ts › syncs a folder with no server while a write waits: reports the write undelivered and writes out the copy it holds`.

### `folder-sync/no-server-pull`

If a device syncs a folder it opened with no server while the folder's writes wait, then a device MUST write out the copy it holds, except while `folder-setup/own-write-unread` holds it back.

**Tests:** `device/binding-folders-no-server.test.ts › syncs a folder with no server while a write waits: reports the write undelivered and writes out the copy it holds`.

### `folder-sync/pull-catchup-failure-pull`

When a folder pull's catch-up fails environmentally but its copy remains usable, a device MUST pull from the held copy.

**Tests:** `device/folders.test.ts › pulls the copy as the last catch-up left it from a server it cannot reach, and says the catch-up failed`.

### `folder-sync/pull-catchup-failure-said`

When a folder pull's catch-up fails environmentally, the CLI MUST report why catch-up failed.

**Tests:** `device/folders.test.ts › pulls the copy as the last catch-up left it from a server it cannot reach, and says the catch-up failed`, `› writes no file from a copy whose catch-up broke off after taking an event, says the catch-up failed, and writes once a later catch-up completes`.

### `folder-sync/pull-exit-catchup-failed`

When a folder pull's catch-up fails environmentally, the CLI MUST exit 3.

**Tests:** `device/folders.test.ts › pulls the copy as the last catch-up left it from a server it cannot reach, and says the catch-up failed`, `› writes no file from a copy whose catch-up broke off after taking an event, says the catch-up failed, and writes once a later catch-up completes`.

### `folder-sync/pull-breakoff-writes-nothing`

When a folder pull's catch-up fails environmentally after the copy took an event, a device MUST write no file.

**Reason:** the events came from a stream that never passed its restore checks (`folder-setup/restored-checked-before-send`), so what the copy holds cannot yet be written out as the server's state.

**Tests:** `device/folders.test.ts › writes no file from a copy whose catch-up broke off after taking an event, says the catch-up failed, and writes once a later catch-up completes`.

### `folder-sync/pull-breakoff-said`

When `folders pull --no-catch-up` is refused because a catch-up broke off after taking an event, the CLI MUST say to run `marfa folders pull` or `marfa folders push` with the server reachable.

**Tests:** `device/folders.test.ts › writes no file from a copy whose catch-up broke off after taking an event, says the catch-up failed, and writes once a later catch-up completes`.

### `folder-sync/pull-breakoff-recovers`

When a folder pull catches up completely after an earlier catch-up broke off having taken an event, a device MUST write the files from the copy.

**Tests:** `device/folders.test.ts › writes no file from a copy whose catch-up broke off after taking an event, says the catch-up failed, and writes once a later catch-up completes`.

### `folder-sync/watch-unretryable-failure`

When a folder watch hydration receives an answer no retry can change, the CLI MUST end the watch.

**Tests:** `device/folders.test.ts › ends the watch and says so when its hydration meets an answer no retry changes`.

### `folder-sync/watch-unretryable-failure-reason-said`

When a folder watch hydration receives an answer no retry can change, the CLI MUST report why server changes stopped reaching the directory.

**Tests:** `device/folders.test.ts › ends the watch and says so when its hydration meets an answer no retry changes`.

### `folder-sync/watch-expired-copy-refilled`

When an answer to a request of a folder watch's pass expires the folder's copy, a device MUST fill the copy again without ending the watch.

**Reason:** the stream of changes that the watch holds says nothing of it, so a watch that waited for the stream would send nothing more until another client changed something. Where the next pass meets the same answer, `folder-sync/watch-failing-passes-back-off` spaces the fills. A fill that meets an answer no retry can change ends the watch (`folder-sync/watch-unretryable-failure`).

**Tests:** `device/folders-read-refused-live.test.ts › fills the copy again and goes on watching where the read of its own write is refused %s the write's event`, `› goes on watching where its key's access changes as its own write is answered`.

### `folder-sync/watch-expired-copy-said`

When a folder watch's pass expires the copy that the watch filled again after the pass before it did, the CLI MUST say once which answer refused the read.

**Tests:** `device/folders-read-refused-live.test.ts › fills the copy again and goes on watching where the read of its own write is refused %s the write's event`.

### `folder-sync/watch-instance-changed-stops`

If the server at a watched folder's address answers as another Marfa instance than the one the folder's working copy names, then a device MUST end that folder's watch.

**Reason:** The other instance holds neither the folder nor its key, so no retry can reach the folder, and a watch that went on would ask the server again without end.

**Tests:** `device/folders-watch-every.test.ts › stops only the folder whose server answers as another instance, says and records why, and sends that server nothing more`.

### `folder-sync/watch-instance-changed-said`

If a folder's watch ends because its server answers as another Marfa instance, then the CLI MUST report the server's address, that it answers as another Marfa instance, and that the directory is to be removed with `folders remove`, moved aside, added again with `folders add`, the folder's ID and a key for that instance, and pushed, with the changes `folders remove` names then made again in it, any other file that differs from the moved directory checked, and the directory pushed until `folders status` shows nothing waiting.

**Reason:** a deleted file's item is deleted only once the folder's grace for a rename has passed, so one push can leave the deletion unsent.

**Tests:** `device/folders-watch-every.test.ts › stops only the folder whose server answers as another instance, says and records why, and sends that server nothing more`.

### `folder-sync/watch-instance-changed-exit`

If `folders watch` of one directory ends because the folder's server answers as another Marfa instance, then the CLI MUST exit 4 with the code `instance_changed`.

**Reason:** Exit 3 tells a script to try again, and no retry reaches a folder the other instance does not hold.

**Tests:** `device/folders.test.ts › ends a watch of one folder whose server answers as another instance with exit 4 and the code instance_changed, as its status does`.

### `folder-sync/watch-failing-passes-back-off`

While a folder watch's passes keep ending with a problem, such as a server it cannot reach, or judging a held file that stopped because the server could not be reached, a device MUST wait before each next pass for a time that starts at one second and doubles after each such pass up to five minutes.

**Reason:** A pass a second sends requests a second to a server that cannot answer them, and a fault that lasts would never let the watch rest.

**Tests:** `device/binding-folders-backoff.test.ts › spaces passes that keep failing by a wait that doubles to five minutes, and runs one soon after a change on disk`, `device/binding-folders-judging.test.ts › waits between the passes that judge a file held to be judged while the server's history stays out of reach, by a wait that doubles to five minutes`.

### `folder-sync/watch-back-off-ends-on-change`

When a folder watch that waits between failing passes hears a change on disk that the folder takes, a device MUST start the next pass without waiting out the rest of that wait.

**Tests:** `device/binding-folders-backoff.test.ts › spaces passes that keep failing by a wait that doubles to five minutes, and runs one soon after a change on disk`.

### `folder-sync/watch-judges-held-file`

When a folder watch's pass leaves a file held to be judged that judging did not look at, or looked at and could not finish because the server was out of reach, a device MUST start a pass of its own that judges that file, after the wait that follows a failing pass where the server was out of reach, without waiting for a change on disk or from the server.

**Reason:** Judging is the only way out of that hold, so a watch that waited for some other change would leave the file held, and nothing it made in the meantime could reach the server.

**Tests:** `device/binding-folders-judging.test.ts › judges a file held to be judged in a pass of its own once the server's history reads, with no other change in the directory, and then runs no pass`, `› waits between the passes that judge a file held to be judged while the server's history stays out of reach, by a wait that doubles to five minutes`.

### `folder-sync/watch-judged-file-rests`

When judging has looked at every file a folder watch held to be judged, a device MUST NOT start a pass until a change reaches the folder or its full pass is due.

**Reason:** A watch that kept making passes after judging had looked at every file would send requests for nothing, and a file judging leaves held would otherwise keep it making passes without end.

**Tests:** `device/binding-folders-judging.test.ts › judges a file held to be judged in a pass of its own once the server's history reads, with no other change in the directory, and then runs no pass`.

## Watching every folder

A watch of every folder is `folders watch` run with no directory.

### `folder-sync/watch-every-listed`

When `folders watch` names no directory, the CLI MUST keep every folder that the machine’s folder registry lists in step, in one process.

**Tests:** `device/folders-watch-every.test.ts › keeps every listed folder in step in one process, naming the folder on every line`.

### `folder-sync/watch-every-names-folder`

While `folders watch` runs with no directory, the CLI MUST name the folder’s directory on every line it reports about one folder.

**Tests:** `device/folders-watch-every.test.ts › keeps every listed folder in step in one process, naming the folder on every line`, `device/folders-watch-every.test.ts › says once why a listed folder cannot be watched, goes on with the others, and takes it up once it can be`.

### `folder-sync/watch-every-own-server`

When a watch of every folder opens a folder whose working copy records the server it was hydrated from, a device MUST keep that folder in step with that server.

**Reason:** Folders on one machine can follow different servers.

**Tests:** `device/folders-watch-every.test.ts › keeps each folder with its own server and credential, and one server down stops only its folder`.

### `folder-sync/watch-every-key-kept-apart`

When a watch of every folder opens a folder whose working copy records a server other than the one the command names, the CLI MUST NOT send that server the credential named for the command.

**Reason:** A key or token is for the server it was named for, and another server could use it.

**Tests:** `device/folders-watch-every.test.ts › keeps each folder with its own server and credential, and one server down stops only its folder`.

### `folder-sync/watch-every-unwatchable-said`

If a folder that the machine’s folder registry lists cannot be watched for a reason other than that its directory cannot be found, then the CLI MUST report the folder’s directory and why once for as long as the reason stays the same.

**Tests:** `device/folders-watch-every.test.ts › says once why a listed folder cannot be watched, goes on with the others, and takes it up once it can be`.

### `folder-sync/watch-every-others-go-on`

If a watch of every folder cannot watch one listed folder, or that folder’s watch ends, then a device MUST keep the other listed folders in step.

**Tests:** `device/folders-watch-every.test.ts › says once why a listed folder cannot be watched, goes on with the others, and takes it up once it can be`, `device/folders-watch-every.test.ts › ends only the watch of a folder whose credential the server refuses`, `device/folders-watch-every.test.ts › keeps each folder with its own server and credential, and one server down stops only its folder`.

### `folder-sync/watch-every-missing-said`

When a watch of every folder finds that the directories of one or more listed folders cannot be found, the CLI MUST report those directories together in one line, once for as long as no other listed folder’s directory joins them.

**Reason:** A machine’s registry can list many folders whose directories were deleted long ago, and a watch started at every login would otherwise report each of them at every start. The folders stay listed under `folder-setup/registry-missing-kept`, so a person removes one with `folders remove`.

**Tests:** `device/folders-watch-every.test.ts › says in one line which listed folders cannot be found, keeps them listed, and keeps the others in step`, `device/folders-watch-every.test.ts › says once why a listed folder cannot be watched, goes on with the others, and takes it up once it can be`.

### `folder-sync/watch-every-tried-again`

While a watch of every folder cannot watch a listed folder, a device MUST try the folder again and watch it once it can be watched.

**Tests:** `device/folders-watch-every.test.ts › says once why a listed folder cannot be watched, goes on with the others, and takes it up once it can be`.

### `folder-sync/watch-every-root-returns`

When the directory a listed folder was admitted at returns to its path during a watch of every folder, a device MUST keep the folder in step without the folder being added again.

**Tests:** `device/folders-watch-every.test.ts › takes a folder up again once the directory it was added at returns after an empty one stood in its place`.

### `folder-sync/watch-every-root-added-again`

When a listed folder's directory goes away during a watch of every folder and the folder is added again at the same path, a device MUST keep the new copy in step without the watch being started again, and record the folder `missing` while its directory is gone.

**Tests:** `device/folders-watch-every.test.ts › takes up a folder added again at the path of a directory deleted under the watch`.

### `folder-sync/watch-every-credential-refused`

If the server refuses one folder’s credential during a watch of every folder, then the CLI MUST end that folder’s watch without ending the command.

**Tests:** `device/folders-watch-every.test.ts › ends only the watch of a folder whose credential the server refuses`.

### `folder-sync/watch-every-instance-changed-held`

While a watch of every folder holds a folder whose watch ended because its server answers as another Marfa instance, and the folder's credential, its server and its `.marfa/folder.yaml` stay as they were, the CLI MUST NOT send that server a request for the folder other than one read of the server's root an hour.

**Reason:** Opening the folder again would only meet the other instance again, and a server that answers as the folder's own instance again, as after a proxy that pointed at the wrong instance is fixed, is found within the hour.

**Tests:** `device/folders-watch-every.test.ts › stops only the folder whose server answers as another instance, says and records why, and sends that server nothing more`, `› reads only the root of a folder another instance answers for, at each timed look, and watches it again once its own instance answers`.

### `folder-sync/watch-every-instance-back-reopens`

When the hourly read of the root of a folder that a watch of every folder holds for another Marfa instance finds the instance the folder's working copy names, the CLI MUST watch the folder again.

**Reason:** The folder and its key are reachable again, so holding it would leave it out of step with no fault left to fix.

**Tests:** `device/folders-watch-every.test.ts › reads only the root of a folder another instance answers for, at each timed look, and watches it again once its own instance answers`.

### `folder-sync/watch-every-joins`

When the machine’s folder registry comes to list a folder while a watch of every folder runs, a device MUST keep that folder in step without a restart.

**Tests:** `device/folders-watch-every.test.ts › waits while no folder is listed, takes up a folder added, and lets go of one removed`.

### `folder-sync/watch-every-leaves`

When the machine’s folder registry stops listing a folder while a watch of every folder runs, a device MUST let go of that folder while it keeps the other folders in step.

**Tests:** `device/folders-watch-every.test.ts › waits while no folder is listed, takes up a folder added, and lets go of one removed`.

### `folder-sync/watch-every-leaves-said`

When a watch of every folder lets go of a folder the machine’s folder registry no longer lists, the CLI MUST report that folder’s directory as no longer listed.

**Tests:** `device/folders-watch-every.test.ts › waits while no folder is listed, takes up a folder added, and lets go of one removed`.

### `folder-sync/watch-every-registry-unread`

If the machine’s folder registry cannot be read while a watch of every folder runs, then a device MUST keep the folders it watches in step.

**Tests:** `device/folders-watch-every.test.ts › goes on with the folders it watches while the registry cannot be read`.

### `folder-sync/watch-every-none-waits`

While the machine’s folder registry lists no folder, the CLI MUST keep a watch of every folder running.

**Tests:** `device/folders-watch-every.test.ts › waits while no folder is listed, takes up a folder added, and lets go of one removed`.

### `folder-sync/watch-every-none-said`

When a watch of every folder finds that the machine’s folder registry lists no folder, the CLI MUST say once that no folder is listed.

**Tests:** `device/folders-watch-every.test.ts › waits while no folder is listed, takes up a folder added, and lets go of one removed`.

### `folder-sync/watch-every-interrupt`

If a watch of every folder is interrupted while a folder’s pass waits on a server that does not answer, then the CLI MUST end within three seconds.

**Tests:** `device/folders-watch-every.test.ts › ends soon after an interrupt while a pass waits on the server, keeping the edit it was sending`.

### `folder-sync/watch-every-interrupt-queued`

If a watch of every folder is interrupted before the server answers a folder’s write, then a device MUST keep that write queued for the folder’s next sync.

**Tests:** `device/folders-watch-every.test.ts › ends soon after an interrupt while a pass waits on the server, keeping the edit it was sending`.

## Status beside a watch

### `folder-sync/status-beside-watch`

While another process watches a folder, the CLI MUST answer `folders status` without acquiring the folder’s working handle.

**Tests:** `device/folders-handover.test.ts › hands a folder its own watch holds to each command in turn, and the watch ends once the folder is removed`.

### `folder-sync/status-watch-other-build`

When `folders status` runs while a current entry in the record of folder watches lists the folder as watched and that entry’s `build_version` differs from the CLI’s own version or is absent, the CLI MUST report `watch_other_build` with the entry’s `pid`, its `build_version` and the CLI’s own version in `this_version`.

**Reason:** A person who upgraded sees that the watch of the folder still runs the earlier build.

**Tests:** `device/folders-new-build.test.ts › says in the folder's status that its watch runs another build`.

### `folder-sync/status-watch-same-build`

When `folders status` runs and no current entry in the record of folder watches lists the folder as watched with a `build_version` other than the CLI’s own version, or with none, the CLI MUST report `watch_other_build` as `null`.

**Reason:** a program reading the status tells a watch on this build from one on another without testing whether the key is present.

**Tests:** `device/folders-new-build.test.ts › says in the folder's status that its watch runs another build`.

### `folder-sync/status-watch-usage`

When `folders status` runs while a current entry in the record of folder watches lists the folder as watched and carries `usage`, the CLI MUST report `watch_usage` with the keys of that `usage` and `folders`, the number of folders the entry lists.

**Reason:** The figures belong to the whole watch process, not to the folder asked about, so the count says across how many folders they were used.

**Tests:** `device/folders-new-build.test.ts › says in the folder's status what the watch that holds it has used, across the folders it holds`.

### `folder-sync/status-watch-usage-text`

When `folders status` reports `watch_usage` in the text, the CLI MUST say in one line that the figures are the watch’s across that many folders.

**Reason:** A person reading the text takes the figures for the folder's own unless the line says otherwise.

**Tests:** `device/folders-new-build.test.ts › says in the folder's status what the watch that holds it has used, across the folders it holds`.

### `folder-sync/status-watch-usage-unknown`

When `folders status` runs and no current entry in the record of folder watches lists the folder as watched with `usage`, the CLI MUST report `watch_usage` as `null`.

**Reason:** An entry an earlier build wrote has no `usage`, and a program reading the status takes `null` as unknown, not as zero.

**Tests:** `device/folders-new-build.test.ts › says in the folder's status what the watch that holds it has used, across the folders it holds`.

### `folder-sync/status-watch-instance-changed`

When `folders status` runs while the record of folder watches lists the folder the directory follows with `reason` `instance_changed`, no current entry lists it as watched, and no watch's pass has left that folder in step since the entry was last written, the CLI MUST report that the server at the folder's address answers as another Marfa instance, naming that address.

**Reason:** A person who reads the status of a folder whose watch stopped learns why, rather than that its copy is not whole, and a directory added again or brought back in step is not said to be stopped.

**Tests:** `device/folders-watch-every.test.ts › stops only the folder whose server answers as another instance, says and records why, and sends that server nothing more`, `device/folders.test.ts › says a folder's stop for another instance in its status only until a later watch leaves the folder in step`.

### `folder-sync/status-watch-instance-changed-exit`

If `folders status` reports a folder as `folder-sync/status-watch-instance-changed` says and its working copy is refused as expired or not whole, then the CLI MUST exit 4 with the code `instance_changed`.

**Reason:** The copy expired because of the instance change, so its own refusal would only tell the person to wait for a hydration that cannot come.

**Tests:** `device/folders.test.ts › ends a watch of one folder whose server answers as another instance with exit 4 and the code instance_changed, as its status does`, `device/folders-watch-every.test.ts › stops only the folder whose server answers as another instance, says and records why, and sends that server nothing more`.

### `folder-sync/status-watch-access`

When `folders status` runs while a current entry in the record of folder watches lists the directory with `reason` `macos_asking` or `macos_refused`, the CLI MUST report `watch_access` with the `dir`, that `reason`, a `title` and a `description` that says what the person does to allow the access.

**Reason:** macOS gives access to each program, so the watch can be kept from a directory that the terminal's own commands read.

**Tests:** `device/folder-watch-record.test.ts › lists a folder macOS asks about or refuses with a reason of its own, says how to allow it, and watches it once it is allowed`.

### `folder-sync/status-watch-access-none`

When `folders status` runs and no current entry in the record of folder watches lists the directory with `reason` `macos_asking` or `macos_refused`, the CLI MUST report `watch_access` as `null`.

**Tests:** `device/folder-watch-record.test.ts › lists a folder macOS asks about or refuses with a reason of its own, says how to allow it, and watches it once it is allowed`.

### `folder-sync/directory-macos-withheld`

If macOS refuses a folder command access to its directory, or the command's first open of a directory where macOS asks before a program may use it has not returned after 30 seconds, then a device MUST refuse the command with the code `io` and a message that names macOS and the directory and says how to allow the access.

**Reason:** "Operation not permitted" says neither who refused nor what to do, and a command that waits on a question with no word looks hung.

**Tests:** `device/folder-watch-record.test.ts › lists a folder macOS asks about or refuses with a reason of its own, says how to allow it, and watches it once it is allowed`.

## Pausing a directory's sync

A person pauses one directory, not the folder it follows, with `folders pause` and lets it go on with `folders resume`. The pause lives in the directory's own state on that computer, so another computer that follows the same folder is not paused.

### `folder-sync/pause-command`

When `folders pause` names a directory that follows a folder whose sync runs, the CLI MUST pause the directory's sync, keep the pause in the directory's own state on that computer, and report `paused` as `true` and `changed` as `true`.

**Reason:** The pause is not on the instance, so it pauses one computer's directory and leaves every other directory that follows the folder as it is.

**Tests:** `device/folders-pause.test.ts › is paused and resumed by a command that says so, and says that nothing changed when the directory was already as asked`, `device/folders-pause.test.ts › shows in its status and in the list of folders, and reports to the server that its sync is paused`.

### `folder-sync/pause-already`

When `folders pause` names a directory whose sync is paused, the CLI MUST report `paused` as `true` and `changed` as `false` and change nothing.

**Tests:** `device/folders-pause.test.ts › is paused and resumed by a command that says so, and says that nothing changed when the directory was already as asked`.

### `folder-sync/resume-command`

When `folders resume` names a directory whose sync is paused, the CLI MUST let the directory's sync go on and report `paused` as `false` and `changed` as `true`.

**Tests:** `device/folders-pause.test.ts › is paused and resumed by a command that says so, and says that nothing changed when the directory was already as asked`, `device/folders-pause.test.ts › shows in its status and in the list of folders, and reports to the server that its sync is paused`.

### `folder-sync/resume-not-paused`

When `folders resume` names a directory whose sync is not paused, the CLI MUST report `paused` as `false` and `changed` as `false` and change nothing.

**Tests:** `device/folders-pause.test.ts › is paused and resumed by a command that says so, and says that nothing changed when the directory was already as asked`.

### `folder-sync/pause-sync-refused`

While a directory's sync is paused, the CLI MUST refuse `folders push`, with or without `--send-only`, and `folders pull` for that directory with the error code `sync_paused`, naming `folders resume`.

**Reason:** A command a person types for a paused directory would otherwise undo the pause without saying so.

**Tests:** `device/folders-pause.test.ts › refuses a push, a send-only push and a pull, naming resume, and leaves the directory and the server as they were`.

### `folder-sync/pause-nothing-changes`

While a directory's sync is paused, a device MUST NOT write a file into the directory, change what the directory's store keeps of its files, or send a change to the directory's files to the server for it.

**Reason:** A pause must change nothing, so that what the person resumes is the directory as it stood.

**Tests:** `device/folders-pause.test.ts › refuses a push, a send-only push and a pull, naming resume, and leaves the directory and the server as they were`.

### `folder-sync/pause-watch-refused`

While a directory's sync is paused, a device MUST refuse a watch of that directory, naming `folders resume`.

**Tests:** `device/folders-pause.test.ts › refuses a watch of the directory, naming resume, and watches it again once resumed`, `device/binding-folders-handover.test.ts › refuses a watch of a directory that is paused before it begins`.

### `folder-sync/pause-running-watch-stays`

While a directory's sync is paused after a watch of that directory has started, a device MUST keep the watch running, say that the directory is paused, and watch the directory again once it is resumed.

**Reason:** A pause is a person's choice for a while, so it does not end the watch they would have to start again.

**Tests:** `device/folders-pause.test.ts › keeps a running watch of the directory going while it is paused, says so, and syncs a change once it is resumed`, `device/binding-folders-handover.test.ts › keeps a running watch of the directory going while it is paused, says so, and syncs a change once it is resumed`.

### `folder-sync/pause-watch-skipped`

While a directory's sync is paused, a device MUST NOT watch the directory in a watch of every folder, whether the watch started before or after the pause.

**Reason:** The watch skips the directory and keeps watching every other.

**Tests:** `device/folder-watch-record.test.ts › lists a folder whose sync is paused as not watched and paused, keeps it so across a restart of the watch, and watches it once it is resumed`.

### `folder-sync/pause-survives-restart`

While a directory's sync is paused, a device MUST leave the directory paused when a watch of it ends and another starts.

**Reason:** The pause is kept in the directory's own state, so it lasts through the end of a watch, a restart of the computer and a login that starts the watch again.

**Tests:** `device/folder-watch-record.test.ts › lists a folder whose sync is paused as not watched and paused, keeps it so across a restart of the watch, and watches it once it is resumed`.

### `folder-sync/resume-watch-takes`

When a paused directory is resumed, a device MUST watch the directory in a watch of every folder.

**Tests:** `device/folder-watch-record.test.ts › lists a folder whose sync is paused as not watched and paused, keeps it so across a restart of the watch, and watches it once it is resumed`, `device/folders-pause.test.ts › refuses a watch of the directory, naming resume, and watches it again once resumed`.

### `folder-sync/resume-catches-up`

When a paused directory is resumed, a device MUST send at the directory's next sync what changed in the directory while it was paused, and write what changed on the server while it was paused.

**Reason:** The sync is the one a watch that starts again makes, so a file changed on both sides is a conflict as it is at any other time.

**Tests:** `device/folders-pause.test.ts › sends on resume what changed in the directory and writes what changed on the server while it was paused`.

### `folder-sync/pause-status`

While a directory's sync is paused, the CLI MUST report `sync_paused` as `true` in the answer of `folders status`.

**Tests:** `device/folders-pause.test.ts › shows in its status and in the list of folders, and reports to the server that its sync is paused`.

### `folder-sync/pause-status-words`

While a directory's sync is paused, the CLI MUST say in the text of `folders status` that the sync is paused.

**Tests:** `device/folders-pause.test.ts › shows in its status and in the list of folders, and reports to the server that its sync is paused`.

### `folder-sync/pause-list`

While a directory's sync is paused, the CLI MUST report `paused` as `true` for the directory in the answer of `folders list`.

**Tests:** `device/folders-pause.test.ts › shows in its status and in the list of folders, and reports to the server that its sync is paused`.

### `folder-sync/pause-reported`

While a directory's sync is paused, a device MUST report `paused` with a count of 1 among the problems of the folder's report to the server.

**Reason:** A person or an app reading the folder's health from the server tells a folder that is paused from one that has stopped syncing.

**Tests:** `device/folders-pause.test.ts › shows in its status and in the list of folders, and reports to the server that its sync is paused`.

### `folder-sync/pause-last-success`

When a directory's sync is paused, a device MUST NOT change the `last_success_at` its reports carry.

**Reason:** A pause is not a sync, so it does not say the directory is in step.

**Tests:** `device/folders-pause.test.ts › does not move the last success a report carries`.

## A part of a directory a watch cannot watch

On some systems a watch registers each directory with the system one by one, and the system refuses once its limit is reached. The directories refused have no event for a change in them.

### `folder-sync/unwatched-reported`

While a watch cannot register some directories beneath a folder's directory with the system, a device MUST report `unwatched` among the problems of the folder's report to the server, with the number of those directories as its count.

**Reason:** A report that a folder is in step says nothing about a change in a directory nothing watches.

**Tests:** `device/folders-unwatched.test.ts › reports each directory it cannot watch, says so in the folder's status, and stops once it can watch them`.

### `folder-sync/unwatched-cleared`

When a watch has registered every directory beneath a folder's directory, a device MUST report no `unwatched` problem for the folder.

**Tests:** `device/folders-unwatched.test.ts › reports each directory it cannot watch, says so in the folder's status, and stops once it can watch them`.

### `folder-sync/unwatched-status`

While a watch cannot register some directories beneath a folder's directory, the CLI MUST report the number of them as `unwatched` in the answer of `folders status`.

**Tests:** `device/folders-unwatched.test.ts › reports each directory it cannot watch, says so in the folder's status, and stops once it can watch them`.

### `folder-sync/unwatched-status-words`

While a watch cannot register some directories beneath a folder's directory, the CLI MUST say in the text of `folders status` that they cannot be watched.

**Reason:** a person reading that the files are in step would take a change in those directories to be in step too.

**Tests:** `device/folders-unwatched.test.ts › reports each directory it cannot watch, says so in the folder's status, and stops once it can watch them`.

## Folders kept apart, and first writes

### `folder-sync/independent-folders`

When files in different directories are scanned, a device MUST keep each directory's queued writes separate.

**Tests:** `device/folders.test.ts › keeps each folder's state and queue to itself`.

### `folder-sync/empty-directory`

When a folder is added to an empty directory, a device MUST materialize the held items during pull.

**Tests:** `device/folders.test.ts › hydrates into an empty directory and pushes without holding anything else`.

### `folder-sync/empty-directory-push`

When a file is edited in a newly added directory, a device MUST send that edit during push.

**Tests:** `device/folders.test.ts › hydrates into an empty directory and pushes without holding anything else`.

### `folder-sync/item-to-file`

When a pull meets an item held by the folder query and eligible for writing, a device MUST write the item as a file.

**Tests:** `device/folders.test.ts › makes a file an item and an item a file`.

### `folder-sync/file-to-item`

When a push meets an admissible new file, a device MUST create its item on the server.

**Tests:** `device/folders.test.ts › makes a file an item and an item a file`.

## Pulls and pushes

### `folder-sync/pull-gone-item-file`

If an item leaves the working copy before a pull writes its file, then a device MUST NOT write a file for that item.

**Tests:** `device/folders-identity.test.ts › writes no file for an item purged while the pull writes it, and reads the copy again`.

### `folder-sync/pull-gone-item-binding`

If an item leaves the working copy before a pull writes its file, then a device MUST NOT bind a file to that item.

**Tests:** `device/folders-identity.test.ts › writes no file for an item purged while the pull writes it, and reads the copy again`.

### `folder-sync/pull-gone-item-placement`

If an item leaves the working copy before a pull queues its placement, then a device MUST NOT queue a placement for that item.

**Tests:** `device/folders-identity.test.ts › places nothing for an item purged before its placement is queued, and takes its file away at the next pull`.

### `folder-sync/pull-binned-item-placement`

If an item goes to the bin before a pull queues its placement, then a device MUST NOT queue a placement for that item.

**Reason:** the server refuses a link from an item in the bin. The next pull takes the item's file away.

**Tests:** `device/folders-identity.test.ts › places nothing for an item that goes to the bin before its placement is queued, and takes its file away at the next pull`.

### `folder-sync/pull-gone-item-continue`

If an item leaves the working copy or goes to the bin during a pull, then a device MUST continue the pull without failing solely because of that item.

**Tests:** `device/folders-identity.test.ts › writes no file for an item purged while the pull writes it, and reads the copy again`, `device/folders-identity.test.ts › places nothing for an item purged before its placement is queued, and takes its file away at the next pull`, `device/folders-identity.test.ts › places nothing for an item that goes to the bin before its placement is queued, and takes its file away at the next pull`.

### `folder-sync/pull-retry-copy`

When the working copy changes under a pull, a device MUST restart the pull from a fresh read of the copy, making at most three attempts in total.

**Tests:** `device/folders-identity.test.ts › pulls again where the copy changes under the pull`, `device/folders-contract-c.test.ts › retries a changed copy three times in total and succeeds on the third stable read`.

### `folder-sync/pull-retry-counts`

When a pull restarts after its working copy changes, a device MUST include completed file writes, rewrites, moves, revivals, placements, placement ends, removals and purged-file removals from earlier attempts in its final report.

**Tests:** `device/folders-identity.test.ts › counts what an attempt wrote before the copy changed under it`, `device/folders-contract-c.test.ts › counts files and placements from before a restarted pull exactly once`, `device/folders-contract-c-retry.test.ts › retains rewrite and move counts across a restart`, `device/folders-contract-c-retry.test.ts › retains revival counts across a restart`, `device/folders-contract-c-retry.test.ts › retains removal, purge and placement-end counts across a restart`.

### `folder-sync/watch-copy-change-notice`

When the working copy keeps changing under consecutive `folders watch` passes, the CLI MUST report the condition once for that run of passes.

**Tests:** `device/folders-identity.test.ts › goes on watching where the copy keeps changing under its pull, and says so once`.

### `folder-sync/watch-copy-change-retry`

When a watch pass exhausts its pull attempts because the working copy keeps changing, a device MUST continue watching and retry the pull in the next pass.

**Tests:** `device/folders-identity.test.ts › goes on watching where the copy keeps changing under its pull, and says so once`.

### `folder-sync/watch-store-busy-notice`

If another program's writes to a directory's store keep a `folders watch` from writing to the store, then the CLI MUST report the condition once for each run of failures.

**Tests:** `device/store-busy-live.test.ts › says once that another program kept the watch's follow from writing to the folder's store, goes on watching and takes the server's next change`, `› says once that another program kept a watch's pass from writing to the folder's store, goes on watching and sends the edit`.

### `folder-sync/watch-store-busy-delay`

While another program's writes keep a folder watch's follow from writing to the directory's store, a device MUST double its delay before each next follow from one second up to thirty seconds.

**Tests:** `device/store-busy-live.test.ts › says once that another program kept the watch's follow from writing to the folder's store, goes on watching and takes the server's next change`.

### `folder-sync/watch-store-busy-retry`

If another program's writes to a directory's store keep a folder watch from writing to the store, then a device MUST continue watching and make the write again from fresh reads.

**Tests:** `device/store-busy-live.test.ts › says once that another program kept the watch's follow from writing to the folder's store, goes on watching and takes the server's next change`, `› says once that another program kept a watch's pass from writing to the folder's store, goes on watching and sends the edit`.

### `folder-sync/pull-flagged-items`

When a pull counts an item as `unwritten`, `outside`, `unsuited` or `absent`, a device MUST include the item's ID, its intended path or the path of the file it kept, flag and reason in the pull report's `flagged` entries.

**Tests:** `device/folders.test.ts › takes only what its include list names`, `device/folders.test.ts › refuses to write a file outside the folder`, `device/folders.test.ts › does not write over a file it never wrote`, `device/folders-placement.test.ts › skips a placement the filesystem refuses, and keeps the file where it was`, `device/folders-placement.test.ts › writes no file where its placement would make it another kind of file`, `device/folders-placement.test.ts › writes a file item's bytes as its file, and reports them absent where it cannot fetch them`.

### `folder-sync/pull-carried-flagged`

While a file in the directory that the scan holds for a clash with another file's name, or does not send, and whose name is not the missing file's name followed by a suffix, carries the missing file's identity or the ID of its item, when a pull runs, a device MUST include the item's ID, the missing file's path, the flag `carried` and a reason that names the carrying file in the pull report's `flagged` entries.

**Reason:** the pull writes no second file for the item, and a flag such as `unwritten` would count it as a pending download (`folder-sync/report-pending-downloads`) and as a held file.

**Tests:** `device/folders-contract-b.test.ts › flags a pull's item with the file that carries it, as no download`, `› keeps a note bound to the file that carries it when another note is moved onto its old name`.

### `folder-sync/pull-carried-unwritten`

While a file in the directory that the scan holds for a clash with another file's name, or does not send, and whose name is not the missing file's name followed by a suffix, carries the missing file's identity or the ID of its item, as the last scan found, a device MUST NOT write a file for the missing file's item in a pull.

**Reason:** the item has a file in the folder. A second one would read as a copy, and at the path of another note it would move that note's file aside.

**Tests:** `device/folders-contract-b.test.ts › flags a pull's item with the file that carries it, as no download`, `› keeps a note bound to the file that carries it when another note is moved onto its old name`, `› keeps a note whose file and another note's file are renamed in one scan, and writes a file again for one whose file is gone`, `› keeps both notes while a watch hears a note renamed to a name the folder does not send and another moved onto its path`.

### `folder-sync/pull-carried-departed`

When an item whose missing file another file carries leaves the folder by its state or is purged, the carrying file holds the bytes a pull last wrote for the item, and no write of the item waits for its answer other than its place in the folder, a device MUST let go of the item in its next pull, unless the pull holds its removals for a confirmation.

**Reason:** the person has no change there to lose, and an item kept for a file the folder does not send would stay in the directory's record for as long as that file does. A file edited since keeps its item, as `folder-files/departed-edited-file-kept` keeps a file the folder sends.

**Tests:** `device/folders-contract-b.test.ts › lets go of a carried note that leaves the folder and leaves the file that carried it, and keeps one whose file was edited`.

### `folder-sync/pull-carried-departed-file`

When a pull lets go of an item under `folder-sync/pull-carried-departed`, a device MUST leave the carrying file as it is, at its path.

**Reason:** the person gave the file a name the folder does not send, so the file is theirs and no longer the folder's to remove.

**Tests:** `device/folders-contract-b.test.ts › lets go of a carried note that leaves the folder and leaves the file that carried it, and keeps one whose file was edited`.

### `folder-sync/report-distinct-items`

When `folders push` or `folders watch` reports items held back by a pull, the CLI MUST report each item once, including separate entries for different items at the same path.

**Tests:** `device/folders.test.ts › names each item it holds back at a secret's name, two at one path as two`.

### `folder-sync/elsewhere-unflagged`

When a pull counts an item as `elsewhere` because its file is moving to another directory on the machine, a device MUST NOT include the item in the pull report's `flagged` entries.

**Tests:** `device/folders-one-mac-moves.test.ts › does not trash a file moved to another folder`.

### `folder-sync/push-send-placement`

When a folder sync writes a file whose placement is not on the server, a device MUST send that placement in the same sync unless `folder-sync/push-server-unavailable`, `folder-sync/push-credential-stopped` or `folder-sync/push-undelivered` prevents a further drain.

**Tests:** `cli/folder.test.ts › is in step after the one push that writes its files`, `cli/folder.test.ts › is in step after the push that runs a confirmed first sync`, `device/folders.test.ts › sends the placement of each file a push writes in the push, and counts it`.

### `folder-sync/push-count-placement`

When a folder sync sends a placement after its pull, a device MUST include that placement in the sync report's count of answered writes.

**Tests:** `cli/folder.test.ts › is in step after the one push that writes its files`, `device/folders.test.ts › sends the placement of each file a push writes in the push, and counts it`.

### `folder-sync/push-server-unavailable`

If a folder sync's catch-up fails environmentally or its first drain reports the server unavailable, then a device MUST NOT drain again after that sync's pull.

**Tests:** `device/folders.test.ts › leaves the placements of the files a push wrote waiting where it could not reach the server, and sends them at the next push`, `device/folders.test.ts › leaves the placements waiting where the server fails them as the push sends them, and sends them at the next push`.

### `folder-sync/push-credential-stopped`

If a folder sync's first drain stops because the server refuses the credential, then a device MUST NOT drain again after that sync's pull.

**Tests:** `device/folders.test.ts › does not drain again after a push whose first drain a refused credential stopped`.

### `folder-sync/push-undelivered`

If a folder sync's first drain leaves a write undelivered, then a device MUST NOT drain again after that sync's pull.

**Tests:** `device/folders.test.ts › does not drain again after a push whose first drain left a write undelivered`, `device/folders.test.ts › leaves the writes a rate limit refused for the next push, without waiting`.

### `folder-sync/push-rate-limit-no-wait`

If a folder sync's drain leaves a write undelivered and reports `retry_after_seconds`, then a device MUST end the sync without waiting for that time, and keep the write queued.

**Reason:** A sync holds the folder's writer for as long as it runs, so a sync that waited out the server would keep every other command from the folder for a time the server sets, and could not be interrupted. The caller, or a watch, tries again, as a folder command of the CLI does (`folder-sync/command-rate-limit-waits`).

**Tests:** `device/folders.test.ts › leaves the writes a rate limit refused for the next push, without waiting`.

### `folder-sync/push-rate-limit-no-wait-send-only`

If a send-only run's drain leaves a write undelivered and reports `retry_after_seconds`, then a device MUST end the run without waiting for that time, and keep the write queued.

**Tests:** `device/folders-send-only.test.ts › leaves the write a rate limit refused for the next run, without waiting`.

### `folder-sync/pull-rate-limit-stops`

If the server refuses a request of a folder pull with a `429` that names its contract, then a device MUST ask for no more files' bytes in that pull.

**Reason:** every other request of the same key is refused until the limit's window ends, so asking for each file spends requests and brings none.

**Tests:** `device/folders-placement.test.ts › asks for no more files' bytes once a rate limit refuses one, and says how long the server asks for`.

### `folder-sync/pull-rate-limit-reported`

When a folder pull stops asking for files' bytes under `folder-sync/pull-rate-limit-stops`, a device MUST report `limited` with the server's `retry_after_seconds` in the pull's report.

**Reason:** the files are only counted `absent` otherwise, and a caller cannot tell that asking again after a named time brings them.

**Tests:** `device/folders-placement.test.ts › asks for no more files' bytes once a rate limit refuses one, and says how long the server asks for`.

### `folder-sync/command-rate-limit-waits`

When the server's rate limit leaves the work of `folders push`, `folders pull`, `folders hydrate`, `folders restore`, `folders held --write-back` or the first read of `folders add` unfinished, the CLI MUST wait for the time the server named, to at most 300 seconds, and run the work again.

**Reason:** a first sync can need more requests than one window allows, and a person or a script should not have to run the command again to finish it. The sync itself does not wait (`folder-sync/push-rate-limit-no-wait`), so the wait is the command's.

**Tests:** `cli/folder-rate-limit.test.ts › waits and carries on until one push of notes and attachments has sent every file`, `› brings every file to a second directory in its first push or pull`, `› reads the whole folder for the plan that adding a second directory shows, waiting for the rest`, `› writes back every held file a person keeps, waiting for their bytes`, `› writes back every file a canceled removal took, waiting for their bytes`.

### `folder-sync/command-rate-limit-says`

When the CLI starts a wait under `folder-sync/command-rate-limit-waits`, the CLI MUST say on standard error that the server is limiting requests and for how many seconds it waits.

**Tests:** `cli/folder-rate-limit.test.ts › waits and carries on until one push of notes and attachments has sent every file`, `device/folders.test.ts › leaves the writes a rate limit refused for the next push, without waiting`.

### `folder-sync/command-rate-limit-lets-go`

While the CLI waits under `folder-sync/command-rate-limit-waits`, the CLI MUST leave the directory free for another command or a watch to take.

**Reason:** the server sets the time, so a command that kept the directory would keep a pause, a push or a watch from it for as long as the server says.

**Tests:** `cli/folder-rate-limit.test.ts › lets the folder go while it waits, so a pause takes it and ends the push`, `device/folders.test.ts › leaves the writes a rate limit refused for the next push, without waiting`.

### `folder-sync/command-rate-limit-report`

When a folder command that waited under `folder-sync/command-rate-limit-waits` ends, the CLI MUST print one report that counts what the command did before and after each wait.

**Tests:** `cli/folder-rate-limit.test.ts › waits and carries on until one push of notes and attachments has sent every file`, `› brings every file to a second directory in its first push or pull`, `› lets the folder go while it waits, so a pause takes it and ends the push`.

### `folder-sync/command-rate-limit-told-once`

When a folder command that waited under `folder-sync/command-rate-limit-waits` ends, the CLI MUST name in its report each file the command kept for a person under `folder-files/write-kept-reported` before a wait.

**Reason:** the device says it in one run and in none after, so a report of the last run alone would never tell the person where their file is.

**Tests:** `device/folders-contract-extra-c.test.ts › still reports a second save it kept in a pull that a rate limit then ended, once the command has waited and finished`.

### `folder-sync/command-rate-limit-finished`

When a folder command that waited under `folder-sync/command-rate-limit-waits` finishes its work, the CLI MUST exit 0.

**Tests:** `cli/folder-rate-limit.test.ts › waits and carries on until one push of notes and attachments has sent every file`, `› brings every file to a second directory in its first push or pull`.

### `folder-sync/command-rate-limit-wait-over`

When a folder command that waited under `folder-sync/command-rate-limit-waits` finishes its work, the CLI MUST report no `retry_after_seconds`.

**Reason:** a script reads the field as a time to wait before it runs the command again.

**Tests:** `cli/folder-rate-limit.test.ts › waits and carries on until one push of notes and attachments has sent every file`, `device/folders.test.ts › does not take a server for a restored one when a rate limit refuses the read of an item it just made`.

### `folder-sync/command-rate-limit-gives-up`

If the server's rate limit ends the work of a folder command three times in a row with no write answered other than by a refusal for a missing grant, no file written and the working copy no further on, then the CLI MUST end the command with exit 3.

**Reason:** a request that only asks the server who it is can be all that a window lets through, and a write that lacks a grant is sent and refused again each time (`queue-and-verdicts/blocked-retried-itself`), so an answer alone is no progress, and a command that waited for ever would hide that.

**Tests:** `cli/folder-rate-limit.test.ts › gives up after three turns in a row that get nothing through, and says what is left`, `device/folders.test.ts › ends 3 and says so while a rate limit leaves writes undelivered, and counts them waiting`, `device/folders-identity.test.ts › gives up where a rate limit goes on refusing the read after a deletion refused %s`.

### `folder-sync/command-rate-limit-left`

When the CLI ends a command under `folder-sync/command-rate-limit-gives-up`, the CLI MUST say what is left undone and for how many seconds the server still asks it to wait.

**Tests:** `cli/folder-rate-limit.test.ts › gives up after three turns in a row that get nothing through, and says what is left`, `device/folders-placement.test.ts › asks for no more files' bytes once a rate limit refuses one, and says how long the server asks for`.

### `folder-sync/command-rate-limit-interrupted`

When the CLI is interrupted while it waits under `folder-sync/command-rate-limit-waits`, the CLI MUST end the command at once with its unsent writes queued.

**Tests:** `cli/folder-rate-limit.test.ts › ends at Ctrl-C while it waits, and leaves the rest for the next push`.

### `folder-sync/push-catchup-failure-said`

When a folder push's catch-up fails environmentally after the copy took an event, the CLI MUST report why the catch-up failed.

**Reason:** the pull after it is refused because the copy is not checked against the server, and that refusal alone would hide the failure a person can act on.

**Tests:** `device/folders.test.ts › says why a push's catch-up broke off after taking an event, not that its pull was refused`.

### `folder-sync/watch-rate-limit-pause`

When a folder watch's pass leaves a write undelivered and its drain reports `retry_after_seconds`, a device MUST NOT start another pass of that watch until that time has passed.

**Reason:** A write sent before the time has passed is refused again, and spends the key's rate limit.

**Tests:** `device/folders.test.ts › sends again when the Retry-After a rate limit named is over, without waiting for a change`.

### `folder-sync/watch-pull-rate-limit-pause`

When the pull of a folder watch's pass stops under `folder-sync/pull-rate-limit-stops`, a device MUST start the watch's next pass once the time the server named has passed, and no sooner.

**Reason:** nothing else tells the watch to ask again for the files it did not fetch until its next full pass.

**Tests:** `device/folders-placement.test.ts › fetches the rest of a watch's files once the wait a rate limit named is over, without waiting for a change`.

### `folder-sync/watch-rate-limit-handover`

When a folder watch takes back a folder it let go to a command, a device MUST NOT start a pass of that folder before the time named by the `retry_after_seconds` of the most recent drain of that folder that left a write undelivered, whether the watch or the command drained, unless a later drain of the folder has had writes answered with no `retry_after_seconds`.

**Reason:** A hand-over does not reset the server's rate limit, so a watch that forgot the time would send at once and be refused again (`folder-sync/watch-rate-limit-pause`).

**Tests:** `device/folders-handover.test.ts › keeps the server's wait across handing a folder over from $name`.

### `folder-sync/watch-rate-limit-says`

When a folder watch's pass leaves a write undelivered or a file's bytes not fetched because the server answered `429`, or the server answers the watch's changes stream `429`, the CLI MUST say that the server is limiting requests and, where the server named a `Retry-After`, for how many seconds the watch waits.

**Reason:** a `503` or another answer can name a `Retry-After` too, and the server is then not limiting requests, so a person told it is looks at the key's request count where the cause is the server.

**Tests:** `device/folders-placement.test.ts › fetches the rest of a watch's files once the wait a rate limit named is over, without waiting for a change`, `device/folders.test.ts › sends again when the Retry-After a rate limit named is over, without waiting for a change`, `› says the server is limiting requests, not that it cannot be reached, when its changes stream is limited`, `› does not say the server is limiting requests when it answers 503 with a Retry-After`.

### `folder-sync/watch-rate-limit-not-unreachable`

When the server limits requests to a folder watch, the CLI MUST NOT say that it cannot reach the server.

**Reason:** the server answered, so reach is not lost, and a person told otherwise looks for a network fault where the cause is the key's own request count.

**Tests:** `device/folders.test.ts › sends again when the Retry-After a rate limit named is over, without waiting for a change`, `› says the server is limiting requests, not that it cannot be reached, when its changes stream is limited`.

### `folder-sync/push-exit-undelivered`

When a folder push ends with its drain reporting `unavailable` or a write `undelivered`, and no refused credential stopped it, the CLI MUST exit 3.

**Reason:** A script or a person cannot tell a push that sent everything from one that left writes queued by its summary alone.

**Tests:** `device/folders.test.ts › ends 3 and says so while a rate limit leaves writes undelivered, and counts them waiting`, `device/folders.test.ts › does not drain again after a push whose first drain left a write undelivered`.

### `folder-sync/push-exit-send-only`

When a send-only run ends with its drain reporting `unavailable` or a write `undelivered`, and no refused credential stopped it, the CLI MUST exit 3.

**Tests:** `device/folders-send-only.test.ts › keeps its writes queued where the server cannot be reached, and sends them at the next run`.

### `folder-sync/push-exit-credential`

When a folder push or a send-only run ends with its drain stopped by a refused credential, the CLI MUST exit 5.

**Tests:** `device/folders.test.ts › does not drain again after a push whose first drain a refused credential stopped`.

### `folder-sync/push-exit-catchup-failed`

When a folder push's catch-up fails environmentally, the CLI MUST exit 3.

**Tests:** `device/folders.test.ts › pulls at a push that cannot reach the server, and says the catch-up failed`.

### `folder-sync/scan-item-changed-meanwhile`

When another client's change of an item reaches a folder's copy after a scan has read the item and before the scan queues an edit of it, a device MUST queue the edit on the version the scan read.

**Reason:** The server then brings the two edits together as it does any edit made on an earlier version. An edit refused here instead would end the watch.

**Tests:** `device/binding-folders-refused-state.test.ts › queues the new name of a renamed file where another client changes its item once the scan has read it`.

### `folder-sync/scan-waiting`

When a folder scan finds a file whose bytes are as they were bound and whose write the server has not answered, a device MUST count it in the report's `waiting` and not in `unchanged`.

**Reason:** A file whose write the server never took is not agreed with the server, and a summary that called it unchanged hides the writes still to send.

**Tests:** `device/folders.test.ts › ends 3 and says so while a rate limit leaves writes undelivered, and counts them waiting`, `device/binding-folders-clock.test.ts › counts a file whose create the server has not answered waiting, and unchanged once it has`.

### `folder-sync/scan-waiting-not-dead`

When a folder scan finds a file whose bytes are as they were bound and whose only unanswered write is dead, a device MUST count it in `unchanged` and not in `waiting`.

**Reason:** A dead write is not sent again unless someone releases it, so nothing waits to be delivered.

**Tests:** `device/folders.test.ts › counts a file whose create died unchanged, not waiting`.

### `folder-sync/scan-waiting-said`

When a folder scan counts a file `waiting`, the CLI MUST say how many in its text report.

**Tests:** `device/folders.test.ts › ends 3 and says so while a rate limit leaves writes undelivered, and counts them waiting`.

### `folder-sync/not-a-folder-refused`

If a folder command that works a folder is given a directory no folder follows, then the CLI MUST refuse it `invalid` with exit 1, and work nothing.

**Reason:** A script that runs `folders push` on a path it believes is a folder must be able to tell that nothing was sent.

**Tests:** `device/folders.test.ts › ends every command on a directory that is not a folder with the refused exit`.

### `folder-sync/push-placement-retry`

When a folder sync leaves placements queued after its pull and a later sync can deliver them, a device MUST send those placements in the later sync.

**Tests:** `device/folders.test.ts › leaves the placements of the files a push wrote waiting where it could not reach the server, and sends them at the next push`, `device/folders.test.ts › leaves the placements waiting where the server fails them as the push sends them, and sends them at the next push`, `device/folders.test.ts › does not drain again after a push whose first drain left a write undelivered`.

### `folder-sync/push-placement-verdict`

When the server refuses a placement sent after a folder sync's pull, a device MUST include that refusal among the sync report's verdicts.

**Tests:** `device/folders.test.ts › reports a placement the server refuses in the push's second drain, and does not send it again`.

### `folder-sync/push-placement-withheld`

While the key, saved folder settings and placement used by a refused placement write remain unchanged, a device MUST NOT send that placement write again.

**Tests:** `device/folders.test.ts › reports a placement the server refuses in the push's second drain, and does not send it again`.

### `folder-sync/clears-recorded-answers`

When a folder's drain begins, a device MUST take out of the folder's queue each write that clearing the answered writes takes out (`queue-and-verdicts/clear-answered`, `queue-and-verdicts/clear-withdrawn-leftovers`), other than a write whose answer a file's record still waits on or a link rewrite the folder has yet to settle.

**Reason:** a folder sends a write for each edit it reads. Kept after the folder had recorded its answer, every write it ever sent stayed in the queue, and every drain read them all, so a quiet folder cost more with each edit. An answered write is laid over no item of the working copy, so taking it out changes nothing a pull reads, and a quiet folder stays quiet (`folder-speed/watch-pull-renders-reached`).

**Tests:** `device/folders-cleared-answers.test.ts › clears the writes it recorded as its next drain begins, and keeps a refused edit's words and every refusal it shows`.

### `folder-sync/clears-satisfied-edge-refusal`

When a folder's drain begins and the working copy holds, as the server last gave it, an edge with the from item, to item and type of an edge create the server refused and with every property that create carried, a device MUST take that create out of the folder's queue, other than a placement, a create another write depends on or follows, a create whose answer a file's record or a link rewrite still waits on, a create with a receipt or a read still owed, or a create whose refusal a file still shows.

**Reason:** a refused write otherwise leaves only by `queue-and-verdicts/discard-refused`, which a watch's hold on the store refuses, and no file shows this one, so it would stay for good asking for what the server already holds. An item of the copy's own, at version 0, or with a write waiting on it is no proof of what the server holds.

**Tests:** `device/folders-cleared-answers.test.ts › takes out a refused edge create once the server has given the copy its edge, moving nothing else`.

### `folder-sync/refused-edge-line-met`

When a device takes from the copy stream an `edge.created` or `edge.updated` event whose ID is greater than the `details.log_head` the server named in refusing a file's edge create, from the instance the copy follows, and the event's edge has that create's from item, to item and type, a device MUST stop flagging the file `refused` for that line, other than a `references` line whose other item the item's body, as the copy holds it, links or embeds, or an `attached-to` line whose other item that body embeds and the folder's query does not hold or narrows beneath a file.

**Reason:** the server's log head at the refusal is the newest event the refusal could see, so an event after it made the edge after the refusal, and every deletion of the edge older than that event is already in the copy. The lines excepted are the ones a pull leaves out because the body shows them (`folder-documents/body-edge-not-repeated`), so such a line keeps its flag and the file keeps the person's line, and any other line a pull writes back as it was. A refusal the device judged itself names no log head and keeps its flag.

**Tests:** `device/folders-refused-met.test.ts › clears once the copy takes its edge from an event after the refusal's log head, and leaves the file as it was`, `device/folders-refused-met-live.test.ts › clears once another client frees the one-to-one end and makes the line's edge, and leaves the file as it was`.

### `folder-sync/refused-link-edge-met`

When a pull finds that the working copy holds the edge of a file's refused `references` or `attached-to` create, that the item's body shows that edge, and that no edge line of the file names the other item for it, a device MUST stop flagging the file `refused` for that edge.

**Reason:** only the body asked for the edge, as when two computers connect one link and the server refuses the second because the edge is there. The server has the body's text, so no line of the person's can be lost.

**Tests:** `device/folders-refused-met.test.ts › leaves its file in step once the copy takes its edge, made before the refusal, unless the file's frontmatter names the item too`.

### `folder-sync/refused-edge-line-kept`

Where a file's frontmatter names the other item of its refused edge create, while no `edge.created` or `edge.updated` event whose ID is greater than the `details.log_head` the server named in refusing a file's edge create has made that create's edge, a device MUST keep flagging the file `refused` for that line, including where the refusal named no `details.log_head`.

**Reason:** an edge the copy reads, or an event at or before the refusal, can be an edge a later deletion the copy has yet to take removes, and a pull that dropped the line then would lose what the person wrote.

**Tests:** `device/folders-refused-met.test.ts › stays for an edge event at or before the refusal's log head, and for a refusal that named no log head`.

### `folder-sync/clears-repeated-edge-refusal`

When a folder's drain begins and the folder's queue holds an edge create the server refused and a later create of the same from item, to item and type that carries every property the earlier one carried and that is unanswered, `blocked` or refused by the server, a device MUST take the earlier create out of the folder's queue, other than a placement, a create another write depends on or follows, a create whose answer a file's record or a link rewrite still waits on, or a create with a receipt or a read still owed.

**Reason:** a refusal the server gave stands until the file changes (`folder-setup/refused-line-retried`) or its edge is made after it (`folder-sync/refused-edge-line-met`), and where the copy does not hold what the server refused it for, such as an edge from an item outside the directory, each save of the file queues the line's edge again under a new id, so without this the queue grows by one create with each save for as long as the refusal stands. The later create carries all the earlier one did. A file's flag and its reason are in the file's record and not in the create, so the file shows the refusal as it did.

**Tests:** `device/folders-cleared-answers.test.ts › holds one refused edge create of a line however often its file is saved, and the file keeps its reason`.

### `folder-sync/conflict-file-report`

When `folders push` or a `folders watch` pass receives a `conflicted` verdict for an edit to a file in that directory, the CLI MUST name the file in its text output.

**Tests:** `cli/folder.test.ts › names a conflicted edit and the file its text went to, in words`, `cli/folder.test.ts › says a conflicted edit while watching, and where its text went`, `device/folders.test.ts › names the file a conflicted edit's text went to, in a push`, `device/folders.test.ts › says a conflicted edit while watching, and that its copy is not a file yet`.

### `folder-sync/conflict-copy-file`

When `folders push` or `folders watch` reports a conflicted edit whose conflicted copy has a file in that directory, the CLI MUST name that file as the destination of the edit's text.

**Tests:** `cli/folder.test.ts › names a conflicted edit and the file its text went to, in words`, `cli/folder.test.ts › says a conflicted edit while watching, and where its text went`, `device/folders.test.ts › names the file a conflicted edit's text went to, in a push`.

### `folder-sync/conflict-copy-pending`

When `folders push` or `folders watch` reports a conflicted edit whose conflicted copy has no file in that directory yet, the CLI MUST say that the copy is not a file in the directory yet.

**Tests:** `device/folders.test.ts › says a conflicted edit while watching, and that its copy is not a file yet`.

### `folder-sync/conflict-copy-arrival`

When a `folders watch` pass writes a conflicted copy previously reported as having no file yet, the CLI MUST report the file that now holds the edit's text.

**Tests:** `device/folders.test.ts › says in a watch the file a conflicted copy became, once it is one`.

### `folder-sync/conflict-report-once`

When `folders push` or `folders watch` has reported a conflicted write, the CLI MUST NOT report that verdict again.

**Tests:** `device/folders.test.ts › says a conflicted edit while watching, and that its copy is not a file yet`, `cli/folder.test.ts › names a conflicted edit and the file its text went to, in words`.

### `folder-sync/conflict-other-item`

When a conflicted write belongs to an item with no file in the watched or pushed directory, the CLI MUST NOT report that conflict as the directory's.

**Tests:** `device/folders.test.ts › does not name a conflict on a write that is no file of the folder's, in a push`, `device/folders.test.ts › does not name a conflict on a write that is no file of the folder's, in a watch`.

### `folder-sync/conflict-held-flag`

While an edit from a file is blocked `conflict_unresolved`, or the server has refused the conflicted copy that would keep the file's text (`folder-files/unproven-copy-refused`), a device MUST list the file in the folder's status with the flag `conflict` and a reason that says why Marfa can't keep both texts and gives the `marfa folders conflicts` commands that settle the file, whatever else keeps a save of it back.

**Reason:** the server makes no conflicted copy where the item's type requires its link (`items/link-keep-both-required`), so the person's text is in the file alone, and only they can settle it.

**Tests:** `device/folders-second-save-live.test.ts › settles with the text the person chose, by the command the push gives, and changes no other file: the %s's, with a watch running: %s`, `› settles a file whose conflicted copy the server refused: %s`, `› says what the person can do where the %s refuses the file's text, and then takes the item's`.

### `folder-sync/conflict-held-report`

When a `folders push` or a `folders watch` pass that sends ends while a file has the flag `conflict`, the CLI MUST name the file and give the flag's reason in its text output.

**Tests:** `device/folders-second-save-live.test.ts › settles with the text the person chose, by the command the push gives, and changes no other file: the %s's, with a watch running: %s`, `› settles a file whose conflicted copy the server refused: %s`.

### `folder-sync/conflict-held-list`

A device MUST list, in `folders conflicts` and through a binding, each file that has the flag `conflict`, with its path, its item and the flag's reason.

**Tests:** `device/folders-second-save-live.test.ts › settles with the text the person chose, by the command the push gives, and changes no other file: the %s's, with a watch running: %s`, `› is listed and settled through a binding: %s`.

### `folder-sync/conflict-refused-said`

While the latest save of a file whose item the server holds, its text, type, tier, time, tags or state, is refused, by the server or by the device, a device MUST give, in the file's status, a reason that has the refusal, the command that takes the item's text for the file and, where the server refused the save, the command that sends it again.

**Reason:** a file whose text the person chose over its item's can be refused, and then it is in conflict no more: without the commands, only a text the item can take would settle it, and no save would send a refused tag. A save that the device itself refuses can't be sent as it is.

**Tests:** `device/folders-second-save-live.test.ts › says what the person can do where the %s refuses the file's text, and then takes the item's`, `device/folders-refused-edit-live.test.ts › sends the $what again as the file shows it, once the item is restored and the person asks`.

### `folder-sync/conflict-use-item`

When a person takes the item's text for a file in conflict, or for a file they name by its own path whose latest save was refused, its tags and state included, with `folders conflicts --use-item` or through a binding, a device MUST withdraw the edits that hold the file's text back and write to the file the item as the server holds it, or as the copy holds it where the server cannot be reached.

**Tests:** `device/folders-second-save-live.test.ts › settles with the text the person chose, by the command the push gives, and changes no other file: the %s's, with a watch running: %s`, `› settles a file whose conflicted copy the server refused: %s`, `› says what the person can do where the %s refuses the file's text, and then takes the item's`, `› is listed and settled through a binding: %s`, `› settles a file once another app has added a type: %s`, `device/folders-refused-edit-live.test.ts › shows the item's tags once the person takes its text for a refused tag`.

### `folder-sync/conflict-use-item-kept`

When a person takes the item's text for a file, a device MUST keep the text the file holds, before it withdraws an edit or writes to the file, in the file's directory under a name of the form `.marfa-kept-<id>.tmp`, which `folders kept` lists, also once that directory is renamed, and only the owner's discard deletes.

**Reason:** the text is on no server, so the person can take it back only from this file.

**Tests:** `device/folders-second-save-live.test.ts › settles with the text the person chose, by the command the push gives, and changes no other file: the %s's, with a watch running: %s`, `› keeps the person's text where a settle stops, and settles when it is run again: the %s's, at %s`, `› lists the text it kept where the file's directory was renamed, until the person discards it`, `› goes on listing the text it kept where it is when the file's directory is copied`, `› is listed and settled through a binding: %s`.

### `folder-sync/conflict-use-file`

When a person takes the file's text for a file in conflict, with `folders conflicts --use-file` or through a binding, a device MUST withdraw the edits that hold the text back and send what the file holds of the fields the person changed as an edit of the item as the server holds it, which the directory's next scan queues where the device stops before it has.

**Reason:** the person chose their text over the other writer's, which stays in the item's versions. A field only the other writer changed is not the person's to put back. Until the edit is queued the text is only in the file, beside a record of the version it is an edit of.

**Tests:** `device/folders-second-save-live.test.ts › settles with the text the person chose, by the command the push gives, and changes no other file: the %s's, with a watch running: %s`, `› keeps the person's text where a settle stops, and settles when it is run again: the %s's, at %s`, `› sends a save made since the last push with the file's text, where it met the other writer's change too`, `› sends the tier the person changed with the text`, `› is listed and settled through a binding: %s`, `› settles a file once another app has added a type: %s`.

### `folder-sync/conflict-use-file-refused`

When a person takes the file's text for a file they name by its own path whose latest save was refused, and the item is outside the bin, a device MUST send the refused change again, once, as the file shows it.

**Reason:** the cause of a refusal can end, as when the item is restored, and a push alone never repeats the change (`folder-documents/refused-edit-no-repeat`).

**Tests:** `device/folders-refused-edit-live.test.ts › sends the $what again as the file shows it, once the item is restored and the person asks`.

### `folder-sync/conflict-use-file-unknown`

Where nothing tells which version a file in conflict was edited from, when a person takes the file's text, a device MUST send every field the file shows.

**Reason:** nothing says which of the fields the person changed. A value of another writer's that this replaces stays in the item's versions.

**Tests:** `device/folders-second-save-live.test.ts › settles a file whose conflicted copy the server refused: %s`.

### `folder-sync/conflict-use-file-again`

If the item changes elsewhere before the server takes the file's text a person chose, then a device MUST send the text again as an edit of the item's newer version, three times at most.

**Tests:** `device/folders-second-save-live.test.ts › sends the text on the item's newer version where another writer changes it %s times as it is sent: settled %s`.

### `folder-sync/left-change-listed`

While a queued create or edit of an item is a _left change_, one that the server refused, or that waits blocked or dead for a person, where no file or record of a file in the directory is the item's, other than a file whose deletion is on hold, and no conflicted copy took it, a device MUST list it in `left`, in `folders status` and `folders conflicts`, with its item, the size of the text or file it holds, and a reason that says why the server didn't take it and gives the command that takes it out.

**Reason:** the file was deleted, moved to another directory or became another item, so no file's entry can name the change, and a directory that says it is in step would hide it. A refused save that the person then rewrote or corrected is listed too once its file is gone, since the queue has the only copy of it, and so is one whose text a file kept when the person took the item's. So is one whose text went to a conflicted copy. One whose item gets a file here again, as when the item is restored, isn't listed, and removing the directory then drops its text.

**Tests:** `device/folders-refused-edit-live.test.ts › lists the change of a $what whose file became another item, and takes it out with a copy kept`, `device/folders-second-save-live.test.ts › names the changes of a note deleted while it was in conflict, until they are %s`, `› takes the change of a file in conflict that moved to another folder out of the one it left`.

### `folder-sync/refused-edit-taken`

When the server takes a later save of a file, if the item then holds every value that a refused edit of the file set, a device MUST take that edit out of its queue in the step that records the answer.

**Reason:** the server has the whole change by then, so a device that kept the edit would call it refused once the file is gone. Where the item lacks one of its values, the queue has the only copy of it.

**Tests:** `device/folders-refused-edit-live.test.ts › sends the $what again as the file shows it, once the item is restored and the person asks`.

### `folder-sync/refused-create-replaced`

When a file whose item's create was refused goes as a new item, and the new item's create sets the same bytes, or the same text and every property that the refused create set other than its type's link, a device MUST take the refused create out of its queue.

**Reason:** what the person corrected is the link, as one that another item has, and the file and its new item hold the rest. A refusal for another value than the link stays listed after it's corrected. Tags and `tier` aren't compared.

**Tests:** `device/folders-second-save-live.test.ts › keeps a new note's refused save only where more than its link changed: %s`.

### `folder-sync/left-change-taken-out`

When a person takes the item's text for a left change, naming its item's ID, or the path of a file whose deletion is on hold, a device MUST take the change out of the queue and send nothing for it, once it has kept the change's text or bytes, as `folder-sync/conflict-use-item-kept` says, in the directory itself.

**Reason:** sent again, an old draft could replace what the item holds now. The text is on no server, so it is kept before the change goes, and a stop between the two leaves a copy too many.

**Tests:** `device/folders-refused-edit-live.test.ts › lists the change of a $what whose file became another item, and takes it out with a copy kept`, `device/folders-second-save-live.test.ts › names the changes of a note deleted while it was in conflict, until they are %s`, `› takes the change of a file in conflict that moved to another folder out of the one it left`.

### `folder-sync/left-change-unreachable`

If the server can't be reached when a person asks for a left change to be taken out, then a device MUST leave the change as it is, keep no copy of its text, and answer with a reason.

**Tests:** `device/folders-refused-edit-live.test.ts › lists the change of a $what whose file became another item, and takes it out with a copy kept`.

### `folder-sync/conflict-settle-alone`

When a person settles a file, a device MUST NOT change another file in the directory.

**Tests:** `device/folders-second-save-live.test.ts › settles with the text the person chose, by the command the push gives, and changes no other file: the %s's, with a watch running: %s`, `› settles a file moved since the last push by the path it had, and lets go of nothing for one that is gone: %s`.

### `folder-sync/conflict-settle-moved`

When a person settles a file in conflict that was moved within the directory since the last scan, a device MUST settle it at the path where it is now, also where another file is at the path it had.

**Tests:** `device/folders-second-save-live.test.ts › settles a file moved since the last push by the path it had, and lets go of nothing for one that is gone: %s`.

### `folder-sync/conflict-settle-left`

If a person names a path to settle that is in no conflict, holds no file a device can find and none whose deletion is on hold, has an earlier save the server has not answered, or whose item is in the bin when the file's text is to go to it, then a device MUST leave the file and its edits as they are, keep no copy of its text, and answer the path with a reason.

**Tests:** `device/folders-second-save-live.test.ts › settles a file moved since the last push by the path it had, and lets go of nothing for one that is gone: %s`, `› keeps no copy of the text while an earlier save has no answer`.

### `folder-sync/conflict-settle-whole`

If a person settles a file while the folder's copy can't be built again whole, then a device MUST refuse the choice `hydration_incomplete`, withdrawing no edit, keeping no text and writing no file.

**Reason:** a copy built in part doesn't say what the item holds. A choice made from it would leave the edits withdrawn with the text not sent, or give the file a text that isn't the item's.

**Tests:** `device/folders-second-save-live.test.ts › changes nothing where the server drops out as the copy is rebuilt for an added type, and settles once it answers: %s`.

### `folder-sync/conflict-settle-exit`

When `folders conflicts` leaves a file it was told to settle unsettled, or leaves a step of it to a later push, the CLI MUST exit with status 3.

**Tests:** `device/folders-second-save-live.test.ts › settles a file moved since the last push by the path it had, and lets go of nothing for one that is gone: %s`, `› says what the person can do where the %s refuses the file's text, and then takes the item's`, `› sends the text on the item's newer version where another writer changes it %s times as it is sent: settled %s`, `› says that the file stays where its item was purged after the server refused its conflicted copy`.

### `folder-sync/conflict-copied-flag`

While a conflicted copy that is outside the bin, or that the device has not read yet, holds what a file shows of a field its item holds otherwise, a device MUST list the file in the folder's status with the flag `copied`, unless it lists another flag, and a reason that says how to write the item's text to the file.

**Tests:** `device/folders-second-save-live.test.ts › goes to a conflicted copy, never over the other writer's text: %s`.

### `folder-sync/conflict-uncopied-flag`

While the conflicted copy that held what a file shows of a field its item holds otherwise is in the bin or purged, a device MUST list the file in the folder's status with the flag `uncopied`, unless it lists another flag, and a reason that says that the conflicted copy is in the bin or purged.

**Tests:** `device/folders-second-save-live.test.ts › goes to a new copy before the item's text takes its place, once its copy is gone from the server for good: %s`.

### `folder-sync/conflict-copied-report`

When a `folders push --send-only` ends while a file has the flag `copied` or `uncopied`, the CLI MUST name the file and give the flag's reason in its text output.

**Tests:** `device/folders-second-save-live.test.ts › goes to a conflicted copy, never over the other writer's text: %s`, `› goes to a new copy before the item's text takes its place, once its copy is gone from the server for good: %s`.

## Sending without pulling

A send-only run is `folders push --send-only`.

### `folder-sync/send-only-scans-and-sends`

When `folders push` is given `--send-only`, the CLI MUST send the writes that a scan of the directory queues.

**Reason:** a person who adds files or edits them while away can send them without the server's items arriving in the directory.

**Tests:** `device/folders-send-only.test.ts › sends a file made here and writes no file into the directory, where a push writes the server's item`, `device/folders-send-only.test.ts › keeps its writes queued where the server cannot be reached, and sends them at the next run`.

### `folder-sync/send-only-writes-no-file`

When `folders push` is given `--send-only`, the CLI MUST NOT write a file into the directory outside its `.marfa` state directory.

**Tests:** `device/folders-send-only.test.ts › sends a file made here and writes no file into the directory, where a push writes the server's item`, `device/folders-send-only.test.ts › hydrates a copy that never was first, which writes no file, and then sends`, `device/folders-placement.test.ts › sends a renamed note's new name as its title in a send-only run, which leaves the file's bytes, and a push after it rewrites the title line`, `device/folders-placement.test.ts › leaves an old buffer saved where another Mac moved the file from where it is in a send-only run, and takes it in the push after`.

### `folder-sync/send-only-removes-no-file`

When `folders push` is given `--send-only`, the CLI MUST NOT remove a file from the directory.

**Tests:** `device/folders-send-only.test.ts › removes no file whose item has left, where a push removes it`, `device/folders-placement.test.ts › leaves the temporary file a crashed pull left in a send-only run, and removes it in the push after`.

### `folder-sync/send-only-report-sent`

When `folders push --send-only` finishes, the CLI MUST report the writes it sent in the `drain` of its JSON report.

**Tests:** `device/folders-send-only.test.ts › says what it sent and that it did not pull, in JSON and in words`.

### `folder-sync/send-only-report-not-pulled`

When `folders push --send-only` finishes, the CLI MUST report `pulled` as `false` in its JSON report.

**Tests:** `device/folders-send-only.test.ts › says what it sent and that it did not pull, in JSON and in words`.

### `folder-sync/send-only-report-words`

When `folders push --send-only` finishes, the CLI MUST say in its text report that nothing was pulled.

**Tests:** `device/folders-send-only.test.ts › says what it sent and that it did not pull, in JSON and in words`.

### `folder-sync/send-only-later-push-pulls`

When a `folders push` without `--send-only` follows a send-only run, the CLI MUST write the files of the items that run left unpulled.

**Tests:** `device/folders-send-only.test.ts › leaves what it did not pull for the next push`.

### `folder-sync/send-only-rename-line-follows`

Where a renamed Markdown document's title line is as a send-only run left it and its file is not held, when a `folders push` without `--send-only` follows that run, which sent the document's new name as its title, the CLI MUST rewrite the title line to the item's title.

**Reason:** a send-only run leaves every byte of the file, so the line still shows the old title until a run that writes files. Until then the line is no edit of the title, whatever title the item holds, and a title the person types in the line is theirs.

**Tests:** `device/folders-placement.test.ts › sends a renamed note's new name as its title in a send-only run, which leaves the file's bytes, and a push after it rewrites the title line`, `› keeps the new name's title through every save made after a send-only run that sent it, before a push writes the title line`, `› keeps a title changed elsewhere after a send-only run that sent the new name's, through a body edit`, `› keeps a title changed back to the old one after a send-only run that sent the new name's, through a body edit`, `› keeps a title another Mac set before this copy heard of it, through a body edit in a second send-only run`, `› sends a title typed in the line after a send-only run that sent the new name's, and keeps it`, `› keeps the new name's title where the body is edited after a send-only run that sent it`.

### `folder-sync/send-only-hydrates`

When a folder's copy has not hydrated, the CLI MUST hydrate it before `folders push --send-only` sends.

**Reason:** a drain on a copy that has not hydrated is refused with `no_cursor`; hydrating writes only the directory's store, never an item's file.

**Tests:** `device/folders-send-only.test.ts › hydrates a copy that never was first, which writes no file, and then sends`.

### `folder-sync/send-only-first-sync-refused`

While a folder's first sync waits for confirmation, the CLI MUST refuse `folders push --send-only` with `first_sync_waiting`.

**Tests:** `device/folders-send-only.test.ts › is refused while the first sync waits, before it sends anything`.

### `folder-sync/send-only-first-sync-nothing-sent`

While a folder's first sync waits for confirmation, the CLI MUST NOT send a write to the server when `folders push --send-only` is run.

**Tests:** `device/folders-send-only.test.ts › is refused while the first sync waits, before it sends anything`.

### `folder-sync/send-only-offline-queued`

If the server cannot be reached, then the CLI MUST keep the folder's unsent writes queued when `folders push --send-only` is run.

**Tests:** `device/folders-send-only.test.ts › keeps its writes queued where the server cannot be reached, and sends them at the next run`.

### `folder-sync/send-only-offline-reported`

If the server cannot be reached, then the CLI MUST report the writes it could not deliver in `drain.undelivered` when `folders push --send-only` is run.

**Tests:** `device/folders-send-only.test.ts › keeps its writes queued where the server cannot be reached, and sends them at the next run`.

## What a watch tells the person

### `folder-sync/watch-answered-waiting`

When a folder watch reports a pass, the CLI MUST distinguish answered writes from writes still waiting.

**Tests:** `device/folders.test.ts › says once that a watch cannot reach the server, and once that it can again`.

### `folder-sync/watch-unreachable-once`

When a folder watch loses or regains access to the server, the CLI MUST say the reachability change once without repeating it while unchanged.

**Tests:** `device/folders.test.ts › says once that a watch cannot reach the server, and once that it can again`.

### `folder-sync/watch-reachability-details`

When a folder watch reports that its server cannot be reached, the CLI MUST identify the server and the reason in that notice.

**Tests:** `device/folders.test.ts › says once that a watch cannot reach the server, and once that it can again`, `device/folders.test.ts › waits out a gateway refusing its key, naming no contract, without stopping`.

### `folder-sync/status-unavailable`

While the last sync of a directory got no usable answer from the folder's server, the CLI MUST say so in `folders status`.

**Reason:** the files are compared with the server's last usable answer, so a person reading that they are in step would take a change made elsewhere since then to be here too. A watch, a `folders pull`, a send-only push and a push whose first sync waits to be confirmed are syncs as any push is, and one that asks the server nothing leaves what the last one found.

**Tests:** `device/folder-health.test.ts › says in the folder's status and its report that a watch cannot reach the server, and stops once it answers`, `› says in the folder's status and its report that a watch's stream of changes is answered %s`, `› says what the folder's server last answered while the first sync waits to be confirmed`, `› says the folder's server gave no usable answer after a pull or a send-only push gets none`, `› stops saying the folder's server gave no usable answer once a pull or a send-only push has one`.

### `folder-sync/watch-hydration-notice`

While a folder watch retries an environmentally failed hydration, the CLI MUST say the failure once for that run of failures.

**Tests:** `device/folders.test.ts › keeps watching through a hydration that failed, and tries it again`.

### `folder-sync/push-stopped-reason`

When a folder push’s drain stops, the CLI MUST say why it stopped.

**Tests:** `device/folders.test.ts › says why a push's drain stopped`.

### `folder-sync/watch-stopped-reason`

When a folder watch's drain has a new or changed stop reason, the CLI MUST say why it stopped.

**Tests:** `device/folders.test.ts › stops a watch whose credential is refused, with the credential's exit`.

### `folder-sync/watch-credential-exit`

When a folder watch receives the server’s contract-named credential refusal, the CLI MUST end the watch with exit code 5.

**Tests:** `device/folders.test.ts › stops a watch whose credential is refused, with the credential's exit`.

### `folder-sync/watch-credential-exit-reason-said`

When a folder watch receives the server’s contract-named credential refusal, the CLI MUST say that changes not yet sent wait for a working credential.

**Tests:** `device/folders.test.ts › stops a watch whose credential is refused, with the credential's exit`.

### `folder-sync/gateway-refusal-waited`

When a folder watch receives `401` without the server’s contract header, a device MUST retry as an environmental failure instead of treating the credential as refused.

**Tests:** `device/folders.test.ts › waits out a gateway refusing its key, naming no contract, without stopping`.

### `folder-sync/watch-grace-silent`

When a `folders watch` pass only waits for a journaled deletion's grace period to end, the CLI MUST produce no report for that pass.

**Tests:** `device/folders.test.ts › says nothing for passes that only wait out a delete's grace`.

### `folder-sync/watch-notice-once`

When a `folders watch` pass reports new activity, the CLI MUST NOT repeat a standing notice unchanged since the preceding pass.

**Tests:** `device/folders.test.ts › says a refused secret once while a delete waits out its grace and other passes report`, `device/folders.test.ts › says a refused title lookup once while another notice changes and other passes report`.

### `folder-sync/watch-notice-change`

When a standing notice changes during `folders watch`, the CLI MUST report the changed notice in the pass that observes it.

**Tests:** `device/folders.test.ts › says a refused secret in words once while watching`.

## Remote sync reports

### `folder-sync/report-copy`

When a device reports a folder's sync health to `PUT /folders/{id}/status`, a device MUST name the existing opaque folder-store identity of that local copy as `folder_store_id`.

**Tests:** `device/folder-health.test.ts › reports a confirmed complete sync using the registry's opaque copy identity`.

### `folder-sync/report-fields`

When a device reports a folder's sync health, a device MUST send only `folder_store_id`, `sequence`, `last_success_at`, `pending_uploads`, `pending_downloads`, `paused_removals`, `first_sync_waiting`, and the safe problem counts accepted by `folder-status/problem-codes`.

**Tests:** `device/folder-health.test.ts › reports a confirmed complete sync using the registry's opaque copy identity`.

### `folder-sync/report-pending-uploads`

While a folder inventory is complete, a device MUST report as `pending_uploads` the number of files `folders status` lists as `waiting`, other than a file flagged `put_back`, which waits for a pull to write it back, not to be sent.

**Tests:** `device/folder-health.test.ts › counts the files its status shows waiting as pending uploads`, `› counts no problem for a file whose item is already in the bin`.

### `folder-sync/report-pending-downloads`

When a pull completes, a device MUST report as `pending_downloads`, until a later pull completes, the number of distinct items that pull flagged `unwritten`, `absent`, `outside` or `unsuited`.

**Tests:** `device/folder-health.test.ts › counts what the last pull could not write as pending downloads and held files, until a later pull writes it`, `device/folders-placement.test.ts › reports each item a pull could not write as one pending download, and as a held file unless its bytes were absent`.

### `folder-sync/report-paused-removals`

A device MUST report as `paused_removals` the sum of the `disk` and `pull` counts of `paused` in `folders status`.

**Tests:** `device/folder-health.test.ts › counts the removals a large removal holds on disk or from a pull as paused removals and no problem`.

### `folder-sync/report-refused-files`

When `folders status` flags a file `refused` or `default_edge_refused`, a device MUST count that file in its report under `refused`.

**Tests:** `device/folder-health.test.ts › counts a file the server refused under refused`, `device/folders-default-refused.test.ts › shows a default the copy refused for a document and a file, and makes it once the edge type admits it, the files unchanged`.

### `folder-sync/report-unreadable-files`

When `folders status` flags a file `encoding` or `unreadable` and the file does not lie beneath a directory flagged `unreadable`, a device MUST count that file in its report under `unreadable`.

**Reason:** a file beneath an unreadable directory is counted through the directory, by `folder-sync/report-unreadable-once`.

**Tests:** `device/folder-health.test.ts › counts a file flagged encoding or unreadable under unreadable`.

### `folder-sync/report-held-files`

When `folders status` flags a file with a flag other than `removal`, `query`, `gone`, `put_back`, `copied`, `left_in_place`, `refused`, `default_edge_refused`, `credential_refused`, `encoding` or `unreadable`, and other than `edges` on a file it does not list as `held`, a device MUST count that file in its report under `held_file`.

**Reason:** a file held for any cause the other statements do not name is one the person still has to act on. The fixtures below witness `empty`, `addition`, `outside_query`, `edges`, `dead`, `unsure` and `uncopied`; `name`, `lost` and `lists` have none.

**Tests:** `device/folder-health.test.ts › counts an empty file as a held file, and a file the query leaves alone as no problem`, `› keeps dead file effects current until an accepted replacement, survives clear and restart, and restores them on release`, `device/folders-additions.test.ts › is held, named apart from a removal in status, and its files stay on the disk`, `device/folders-outside-query.test.ts › is held unsent and unwritten, shown in status and listed as unmatched`, `device/folders-held-links.test.ts › writes nothing over a note whose own edge line names no item, and counts it as a held file until its line is taken out`, `device/folder-health.test.ts › shows a held delete as held and counts it as a held file until the person settles it`, `device/folders-one-mac-gone-folders.test.ts › holds a delete as a held file while a folder no longer listed cannot be read or is gone`, `device/folders-second-save-live.test.ts › goes to a new copy before the item's text takes its place, once its copy is gone from the server for good: %s`.

### `folder-sync/report-unproblematic-files`

When `folders status` flags a file `removal`, `query`, `gone`, `put_back`, `copied` or `left_in_place`, or lists a file flagged `edges` with a status other than `held`, a device MUST NOT count that file in its report under any problem code.

**Reason:** a removal held back is counted by `folder-sync/report-paused-removals`, a file the query leaves alone is not a fault, a file whose item is already in the bin only waits for a scan to let it go, a file a stopped restore marked to be written back only waits for a pull, a file whose text a conflicted copy holds is counted by that copy, a file whose link has no edge is in step (`folder-documents/edges-flag-status`), and the person settled a file left in place by keeping it on this computer alone.

**Tests:** `device/folder-health.test.ts › counts the removals a large removal holds on disk or from a pull as paused removals and no problem`, `› counts an empty file as a held file, and a file the query leaves alone as no problem`, `› counts no problem for a file whose item is already in the bin`, `device/folders-held-links.test.ts › resolves a body link once its target is created on this machine, and asks nothing while the folder is quiet`, `device/folders.test.ts › lets go of a file a stopped restore did not write back once its item goes to the bin, and says until then that it waits for a pull`, `device/folders-second-save-live.test.ts › goes to a conflicted copy, never over the other writer's text: %s`, `device/folders-detached.test.ts › leaves the notes kept for a symbolic link in place and names them only as held until the directory is back`.

### `folder-sync/report-unreadable-once`

While a file flagged `unreadable` lies beneath a directory flagged `unreadable`, a device MUST count the directory and not the file under `unreadable`.

**Tests:** `device/folder-health.test.ts › counts a file in an unreadable directory only through the directory`.

### `folder-sync/report-pull-problems`

When a pull completes, a device MUST count under `held_file`, until a later pull completes, each distinct item that pull flagged `unwritten`, `outside` or `unsuited`.

**Tests:** `device/folder-health.test.ts › counts what the last pull could not write as pending downloads and held files, until a later pull writes it`, `device/folders-placement.test.ts › reports each item a pull could not write as one pending download, and as a held file unless its bytes were absent`.

### `folder-sync/report-conflicts`

A device MUST report under `conflict` the number of items outside the bin that are tagged `conflicted-copy` and are the from item of a `derived-from` edge with a bound file's item at either end.

**Tests:** `device/folder-health.test.ts › counts a tagged copy derived from a bound file as a conflict, whichever end holds the file, and neither one in the bin nor one without the tag`, `› counts no conflict for a tagged copy derived from an item when neither has a file`.

### `folder-sync/report-credential-refused`

If the server answers a write from a folder with `401 unauthorized`, then a device MUST report `credential_refused` with a count of 1, however many files that holds back.

**Reason:** a refused key is one fault of the whole folder, not one problem for each file it holds back.

**Tests:** `device/folder-health.test.ts › counts one credential_refused however many files a refused key holds back`.

### `folder-sync/report-unavailable`

If the last read of a folder's changes, or the last drain of its writes, got no usable answer from the server (none, one that does not name the contract, a `429` or a `5xx`, or a `403` to the read), then a device MUST report `unavailable` with a count of 1.

**Reason:** a `403` on a read is a grant that may not read, which `folder-sync/report-credential-refused` does not cover. `folder-sync/health-hydrating` withholds this report while a copy that answers `hydration_incomplete` fills.

**Tests:** `device/folder-health.test.ts › does not advance last full success after an offline push with an empty queue`, `› reports unavailable while the server answers a read %s`, `› reports unavailable while the server answers a write 503 and its reads well`, `› reports unavailable, and not credential_refused, for a read the server answers 403`, `› says in the folder's status and its report that a watch's stream of changes is answered %s`, `device/folders-read-refused-live.test.ts › fills the copy again and goes on watching where the read of its own write is refused %s the write's event`.

### `folder-sync/report-own-failure`

If a folder sync fails for a reason of the device's own, such as a full disk, then a device MUST NOT report `unavailable` for it.

**Tests:** `device/folder-health.test.ts › does not call the server unavailable for a push that fails on a full disk`.

### `folder-sync/report-root-gone`

When a pass reports `root_gone`, a device MUST report the problem `root_gone` with a count of 1.

**Tests:** `device/folder-health.test.ts › counts one root_gone when another directory has taken the folder's place`, `› counts one root_gone when another directory has taken the folder's place as a pull writes`.

### `folder-sync/report-settings-invalid`

While a device cannot use or cannot write a folder's settings file and the folder's first sync is not waiting, a device MUST report `settings_invalid` with a count of 1.

**Tests:** `device/folder-health.test.ts › counts one settings_invalid while the settings file is refused`, `› counts one settings_invalid while a pull cannot write the settings file, and none once it can`, `› counts no settings_invalid for a refused settings file while the first sync waits`.

### `folder-sync/report-full-success`

When a confirmed folder sync completes with a complete readable inventory and without pending uploads, pending downloads, paused removals, first-sync waiting, or current problems, a device MUST report its completion time in `last_success_at`.

**Tests:** `device/folder-health.test.ts › reports a confirmed complete sync using the registry's opaque copy identity`.

### `folder-sync/report-unreadable-inventory`

When a folder scan cannot read a directory, a device MUST include that directory in its `unreadable` problem count independently of whether any file beneath it is bound.

**Tests:** `device/folder-health.test.ts › reports an unreadable unbound directory as incomplete inventory and clears it after readable recovery`.

### `folder-sync/report-incomplete-counts`

While a folder inventory is incomplete, a device MUST preserve its previously observed pending-upload count unless newly observed pending work increases it.

**Reason:** a readable scan is needed to recompute the count, because hidden files may have changed.

**Tests:** `device/folder-health.test.ts › preserves a nonzero known upload count while an unreadable inventory hides unbound files`.

### `folder-sync/report-dead-work`

While a bound file has unresolved effects from a dead queued write, a device MUST include that file in its pending-upload count.

**Reason:** the queue's retry ceiling does not make the held content synchronized; superseded effects follow `queue-and-verdicts/dead-covered-effects`.

**Tests:** `device/folder-health.test.ts › keeps dead file effects current until an accepted replacement, survives clear and restart, and restores them on release`.

### `folder-sync/report-first-waiting`

While a folder's first sync awaits confirmation, a device MUST report `first_sync_waiting: true`.

**Tests:** `device/folder-health.test.ts › reports first-sync waiting without claiming a successful content pass`.

### `folder-sync/report-success-none`

While no fully successful folder sync has completed, a device MUST report `last_success_at: null`.

**Tests:** `device/folder-health.test.ts › reports first-sync waiting without claiming a successful content pass`.

### `folder-sync/report-send-only`

When `folders push --send-only` finishes, a device MUST NOT advance `last_success_at`.

**Reason:** a run that caught up with nothing and pulled nothing is not a complete sync.

**Tests:** `device/folder-health.test.ts › does not report a send-only run as a full success, where a push that pulls does`.

### `folder-sync/report-independent`

If delivery of a folder-health report fails, then a device MUST preserve the successful outcome of the content sync independently of that failure.

**Tests:** `device/folder-health.test.ts › preserves successful content sync when reporting fails and coalesces across CLI restarts`, `device/contract.test.ts › rejects a health receipt on another contract without stopping content or learning its sequence floor`.

### `folder-sync/report-coalesces`

When a device produces newer folder-health observations while reporting is unavailable, a device MUST retain its latest unsent observations across process restarts for a later reporting attempt.

**Tests:** `device/folder-health.test.ts › preserves successful content sync when reporting fails and coalesces across CLI restarts`.

### `folder-sync/report-sequence`

When a device produces a newer report for the same folder copy and sign-in, a device MUST send a sequence greater than the previous report's sequence.

**Tests:** `device/folder-health.test.ts › preserves successful content sync when reporting fails and coalesces across CLI restarts`.

### `folder-sync/report-distinct-copies`

When two local directories follow the same folder under the same sign-in, a device MUST report them under distinct existing folder-store identities.

**Tests:** `device/folder-health.test.ts › distinguishes two directories following the same folder and sign-in`.

### `folder-sync/report-offline-success`

When a folder content pass cannot contact the server, a device MUST preserve its last fully successful sync time independently of whether the local write queue is empty.

**Tests:** `device/folder-health.test.ts › does not advance last full success after an offline push with an empty queue`.

### `folder-sync/report-sequence-recovery`

When a folder-health receipt reports a stored sequence at least as high as the device's rejected report, a device MUST publish its newest local observations under a greater sequence.

**Reason:** a restored local backup can be behind the report already held by the server.

**Tests:** `device/folder-health.test.ts › refreshes the newest local observation above a restored backup sequence`.

### `folder-sync/health-hydrating`

While a folder's copy hydrates, a device MUST NOT report `settings_invalid` or `unavailable` for the folder because the copy answers `hydration_incomplete`.

**Reason:** a copy that is still filling has not yet said anything about the folder's settings or the server, and a person or an app reading the report would be told something is wrong when nothing is. Settings that cannot be read still report, and so does a hydration whose latest attempt failed because the server could not be reached or answered a timeout, a rate limit or a `5xx`: the folder reports `unavailable` while that attempt's failure stands, and nothing once a retry is under way and filling. A full disk or a local read or write that fails is not `unavailable`.

**Tests:** `device/folder-watch-record.test.ts › shows no problem for a folder whose first hydration is under way`, `› shows the folder unavailable while its first hydration keeps failing`.
