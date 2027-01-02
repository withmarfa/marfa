# Stores

Where a blob's bytes live, and the rules that keep them. A store is a place bytes live: the disk every upload lands on, an object store attached beside it when one is configured, and the files area of the backup folder when `backup_path` names one. The referee boots its server with the disk and an object store, so every rule about the object store is asserted against one rather than left to a deployment nobody runs.

## The stores

### `stores/list`

When a caller authorized by `instance.read` or local authority sends `GET /blobs/stores`, the server MUST answer `200` with every store, each with its `id`, `kind`, `locator`, `attached_at`, `detached_at` and `error`.

**Tests:** `compliance/blob-stores.test.ts › lists the disk store and the object store to the management key`, `› lists each store with the time it was first attached`, `compliance/store-address-refused.test.ts › keeps an object store it attached before attached while the address rules refuse it, says why in health, attention and the store list, purges nothing, and uses the store again once its host is public`.

### `stores/list-disk-always`

The server MUST list the disk store on every instance, whatever its settings.

**Tests:** `compliance/blob-store-folders.test.ts › records a new blob's one copy as the disk store, unverified`, `compliance/blob-stores.test.ts › lists the disk store and the object store to the management key`.

### `stores/list-kind`

When a caller authorized by `instance.read` or local authority sends `GET /blobs/stores`, the server MUST answer each store's `kind` as `disk`, `folder` or `s3`.

**Tests:** `compliance/blob-stores.test.ts › lists the disk store and the object store to the management key`, `compliance/backup-folder.test.ts › lists the backup folder's files area as a store of kind folder at its path`.

### `stores/list-folder-locator`

Where `backup_path` is set, when a caller authorized by `instance.read` or local authority sends `GET /blobs/stores`, the server MUST answer the backup folder's store with its `locator` as `<backup_path>/files/<instance id>`, where `<instance id>` is the instance's id.

**Tests:** `compliance/backup-folder.test.ts › lists the backup folder's files area as a store of kind folder at its path`.

### `stores/list-locator`

Where an object store is attached, when a caller authorized by `instance.read` or local authority sends `GET /blobs/stores`, the server MUST answer its `locator` as `s3://<bucket>/<prefix>` and nothing else.

**Reason:** the locator is one a person can read, and an exact match leaves no room for a credential in it.

**Tests:** `compliance/blob-stores.test.ts › lists the disk store and the object store to the management key`.

### `stores/list-attached-at`

When a caller authorized by `instance.read` or local authority sends `GET /blobs/stores`, the server MUST answer each store's `attached_at` as the time the store was first attached, the same on every listing.

**Tests:** `compliance/blob-stores.test.ts › lists each store with the time it was first attached`, `compliance/blob-store-folders.test.ts › keeps one store through a folder that holds its marker, and detaches it for a fresh folder`.

### `stores/list-error`

When a caller authorized by `instance.read` or local authority sends `GET /blobs/stores`, the server MUST answer each store's `error` as `null`, except that of an attached object store while `instance/object-store-refused-unusable` or `instance/object-store-unmarked` holds for it, which is the text `GET /health` answers in `backups.store_error`.

**Reason:** health and the store list say the same thing about whether the store in use can be used, so an owner who reads either is not told two things.

**Tests:** `compliance/store-address-refused.test.ts › keeps an object store it attached before attached while the address rules refuse it, says why in health, attention and the store list, purges nothing, and uses the store again once its host is public`, `› names the credentials fetch, not the store's address, when the address rules refuse it for an object store with no access key, and keeps that store attached`, `compliance/blob-store-bounds.test.ts › says in health, attention and the store list that the bucket lost the store's marker, purges nothing, still puts a backup, and clears once the marker is back`.

### `stores/list-needs-instance-read`

When a key or app token lacking `instance.read` sends `GET /blobs/stores`, the server MUST answer `403 forbidden`.

**Tests:** `compliance/blob-stores.test.ts › refuses the listing to a working key`, `compliance/blob-store-settings.test.ts › is refused the management operations on the stores, the report and the jobs, and the copy stays`, `compliance/management-grants.test.ts › instance.read grants reports to keys and apps without granting maintenance`.

### `stores/folder-keeps-store`

When the server starts over a disk folder that holds the marker of a store, the server MUST list that store as still attached, with the copies the copy record names for it.

**Reason:** a store's identity is read from a marker the store holds, not from the configuration that named it.

**Tests:** `compliance/blob-store-folders.test.ts › keeps one store through a folder that holds its marker, and detaches it for a fresh folder`.

### `stores/fresh-folder-fresh-store`

When the server starts over a disk folder that holds no marker, and neither `stores/missing-folder-refused` nor `stores/missing-folder-unknown-bucket` refuses the start and `stores/unread-setting-folder-untouched` does not apply, the server MUST list a new store and claim no copies in it.

**Tests:** `compliance/blob-store-folders.test.ts › keeps one store through a folder that holds its marker, and detaches it for a fresh folder`.

### `stores/missing-folder-refused`

Where `object_store_bucket` is not set, and neither it nor `backup_path` has a stored value that does not read, if the server starts over a disk folder that is missing or holds no marker while the copy record records a copy in a store recorded at that folder and not detached, then the server MUST refuse to start, naming the folder.

**Reason:** a folder or marker missing where the copy record names copies is a drive that did not mount or a folder that was not restored. A new store there would answer every saved file as not found, report itself healthy, and take new uploads into a folder the drive hides once it is mounted again. Where an object store the server kept copies in is configured, the bucket serves the copies and `blob-replicate` fills the new folder, which is how an instance is rebuilt from the bucket onto an empty volume.

**Tests:** `compliance/blob-store-folders.test.ts › refuses to start while the folder or its marker is missing and the copy record names copies there, and creates neither`, `compliance/destination-settings.test.ts › refuses to start over an emptied blob folder while the setting that does not read is not one that names the store`, `› refuses the next start over that folder once the setting reads again, and starts once the folder returns`.

### `stores/missing-folder-unknown-bucket`

Where `object_store_bucket` is set and every stored setting whose key begins `object_store_` reads, if the server starts over a disk folder that is missing or holds no marker while the copy record records a copy in a store recorded at that folder and not detached, and the object store does not answer with the marker of an object store in which the copy record records a copy, then the server MUST refuse to start, naming the folder.

**Reason:** an empty bucket, another bucket or one that does not answer holds none of the copies the folder held, so a start over it would answer every saved file `503 blob_store_unavailable` and take new uploads into a folder the drive hides once it is mounted again.

**Tests:** `compliance/blob-store-rebuild.test.ts › refuses to start over a missing folder beside a bucket the server never kept copies in, and rebuilds the folder from the bucket it did`, `compliance/destination-settings.test.ts › refuses to start over an emptied blob folder while the setting that does not read is not one that names the store`, `› refuses the next start over that folder when the store named since holds none of its copies, and rebuilds it from the store that does`.

### `stores/missing-folder-untouched`

If `stores/missing-folder-refused` or `stores/missing-folder-unknown-bucket` refuses the start, then the server MUST NOT create the folder or write a marker in it.

**Reason:** a marker written there would make the next start take the folder as a new store.

**Tests:** `compliance/blob-store-folders.test.ts › refuses to start while the folder or its marker is missing and the copy record names copies there, and creates neither`, `compliance/blob-store-rebuild.test.ts › refuses to start over a missing folder beside a bucket the server never kept copies in, and rebuilds the folder from the bucket it did`, `compliance/destination-settings.test.ts › refuses to start over an emptied blob folder while the setting that does not read is not one that names the store`, `› refuses the next start over that folder once the setting reads again, and starts once the folder returns`, `› refuses the next start over that folder when the store named since holds none of its copies, and rebuilds it from the store that does`.

### `stores/unread-setting-folder-untouched`

If the server starts under `instance/store-setting-unreadable-start` over a disk folder that is missing or holds no marker while the copy record records a copy in a store recorded at that folder and not detached, then the server MUST NOT create the folder or write in it.

**Reason:** the folder may be a mount point whose drive is not mounted, and the next start judges it by `stores/missing-folder-refused` and `stores/missing-folder-unknown-bucket`.

**Tests:** `compliance/destination-settings.test.ts › starts over a missing or empty blob folder while a stored backup_path does not read, leaves the folder and its store alone, and serves the files once the folder returns`, `› starts over an emptied blob folder while a stored object store setting does not read, answers 503 for the file it held, and serves it once the setting is set again`.

### `stores/unread-setting-store-kept`

If the server starts under `instance/store-setting-unreadable-start` over a disk folder that is missing or holds no marker while the copy record records a copy in a store recorded at that folder and not detached, then the server MUST go on listing that store with `detached_at` null.

**Tests:** `compliance/destination-settings.test.ts › starts over a missing or empty blob folder while a stored backup_path does not read, leaves the folder and its store alone, and serves the files once the folder returns`, `› starts over an emptied blob folder while a stored object store setting does not read, answers 503 for the file it held, and serves it once the setting is set again`.

### `stores/unread-setting-upload-refused`

While the disk store that `stores/unread-setting-store-kept` keeps listed has no folder holding its marker, when a credential that may upload sends `POST /blobs`, the server MUST answer `503 blob_store_unavailable`.

**Reason:** every upload lands on the disk store, and this one cannot take it.

**Tests:** `compliance/destination-settings.test.ts › starts over a missing or empty blob folder while a stored backup_path does not read, leaves the folder and its store alone, and serves the files once the folder returns`.

### `stores/returned-folder-locked`

If another running server has written to a disk folder since that folder returned to it holding the store's marker, and the server starts on that folder, then the server MUST refuse to start.

**Reason:** a blob folder belongs to one running server at a time.

**Tests:** `compliance/one-server.test.ts › refuses a second server on a returned folder while an upload is in progress there, and the upload lands`.

### `stores/returned-folder-locked-health`

If another running server has answered `GET /health` since a disk folder it started without returned holding the store's marker, no server having that folder open at that answer, and the server starts on that folder, then the server MUST refuse to start.

**Reason:** a server that has reported the folder as its store keeps it until it ends.

**Tests:** `compliance/one-server.test.ts › refuses a second server on a returned folder once it has answered GET /health, and not after it has only served a read`.

### `stores/returned-folder-taken`

While a disk folder that the server started without has returned holding the store's marker, and another running server has it open or it cannot be locked, when a credential that may upload sends `POST /blobs`, the server MUST answer `503 blob_store_unavailable`.

**Reason:** a folder the server cannot keep to itself may be another server's.

**Tests:** `compliance/one-server.test.ts › stores nothing in a returned folder another server has open, still serves its files and reports it, and stores again once that server ends`, `› stores nothing in a returned folder that cannot be locked, still serves its files and reports it, and stores again once it can be`.

### `stores/returned-folder-taken-export`

While a disk folder is as `stores/returned-folder-taken` describes, when a credential that may export sends `GET /export?format=archive`, the server MUST answer `503 blob_store_unavailable`.

**Reason:** an archive export writes its working files in the folder.

**Tests:** `compliance/one-server.test.ts › stores nothing in a returned folder another server has open, still serves its files and reports it, and stores again once that server ends`, `› stores nothing in a returned folder that cannot be locked, still serves its files and reports it, and stores again once it can be`.

### `stores/returned-folder-taken-backup`

While a disk folder is as `stores/returned-folder-taken` describes and the settings name a backup destination, when a credential that may run a backup sends `POST /backups`, the server MUST answer `503 blob_store_unavailable`.

**Reason:** a backup writes its working files in the folder.

**Tests:** `compliance/one-server.test.ts › stores nothing in a returned folder another server has open, still serves its files and reports it, and stores again once that server ends`.

### `stores/returned-folder-taken-read`

While a disk folder is as `stores/returned-folder-taken` describes, when a credential that may read a file the folder holds requests it, the server MUST serve the file.

**Reason:** a read changes nothing in the folder.

**Tests:** `compliance/one-server.test.ts › stores nothing in a returned folder another server has open, still serves its files and reports it, and stores again once that server ends`, `› stores nothing in a returned folder that cannot be locked, still serves its files and reports it, and stores again once it can be`.

### `stores/returned-folder-taken-health`

While a disk folder is as `stores/returned-folder-taken` describes, the server MUST answer the `blob_storage` component of `GET /health` as `down`.

**Reason:** nothing can be stored until the folder is the server's own.

**Tests:** `compliance/one-server.test.ts › stores nothing in a returned folder another server has open, still serves its files and reports it, and stores again once that server ends`, `› stores nothing in a returned folder that cannot be locked, still serves its files and reports it, and stores again once it can be`.

### `stores/folder-replaced-refused`

While the blob folder's path names a folder other than the one the server took for its disk store, even one that holds the store's marker, when a credential that may upload sends `POST /blobs`, the server MUST answer `503 blob_store_unavailable`.

**Reason:** a folder put at the path may be another server's, or a copy that would part from the one the server keeps writing; the folder it took is the one it writes in.

**Tests:** `compliance/one-server.test.ts › stores nothing in a blob folder put in place of the one the server took, says blob storage is down, and stores again once that folder is back`.

### `stores/folder-replaced-untouched`

While the blob folder's path names a folder other than the one the server took for its disk store, the server MUST NOT write or remove a file in the folder at that path.

**Tests:** `compliance/one-server.test.ts › stores nothing in a blob folder put in place of the one the server took, says blob storage is down, and stores again once that folder is back`.

### `stores/folder-replaced-health`

While the blob folder's path names a folder other than the one the server took for its disk store, the server MUST answer the `blob_storage` component of `GET /health` as `down`.

**Reason:** nothing can be stored until the folder the server took is back at its path.

**Tests:** `compliance/one-server.test.ts › stores nothing in a blob folder put in place of the one the server took, says blob storage is down, and stores again once that folder is back`.

### `stores/folder-replaced-back`

When the folder the server took for its disk store is back at the blob folder's path, the server MUST store blobs in it again, without a restart.

**Tests:** `compliance/one-server.test.ts › stores nothing in a blob folder put in place of the one the server took, says blob storage is down, and stores again once that folder is back`.

### `stores/folder-lease-written`

Where the file system takes file locks, when the server takes the blob folder for its disk store, the server MUST write a new random token to the file `.server-lease` in that folder, replacing what the file held.

**Reason:** a network share can drop a server's lock without telling it, and the lock cannot be tested again to find out, since a share can refuse a second lock on the file alike when this server holds it and when another server does. A server that took the folder after the lock was dropped replaced the token, so the first server finds the other token before its next write (`stores/folder-lease-other-refused`). The server writes it once, and never on a timer, so an idle blob folder on a share is not written to.

**Tests:** `compliance/one-server.test.ts › stores nothing in a blob folder whose lease names another holder, says blob storage is down, and stores again once its own token is back`.

### `stores/folder-lease-other-refused`

While the file `.server-lease` in the blob folder holds a token other than the one the server wrote when it took the folder, when a credential that may upload sends `POST /blobs`, the server MUST answer `503 blob_store_unavailable`.

**Reason:** another server took the folder, or the share dropped the lock this server held, so the folder may be another server's.

**Tests:** `compliance/one-server.test.ts › stores nothing in a blob folder whose lease names another holder, says blob storage is down, and stores again once its own token is back`.

### `stores/folder-lease-other-health`

While the file `.server-lease` in the blob folder holds a token other than the one the server wrote when it took the folder, the server MUST answer the `blob_storage` component of `GET /health` as `down`, with a reason that says another server took the folder.

**Reason:** nothing can be stored until the folder is the server's alone, and the owner learns why.

**Tests:** `compliance/one-server.test.ts › stores nothing in a blob folder whose lease names another holder, says blob storage is down, and stores again once its own token is back`.

### `stores/folder-shared-health`

Where the blob folder is on a network file system, the server MUST answer the `blob_storage` component of `GET /health` as `degraded`, with a reason that names the file system.

**Reason:** the locks of a network file system may not reach a server on another machine, so only the owner can keep a second server off the folder.

**Tests:** `compliance/one-server.test.ts › answers blob storage as degraded naming the network file system, where a server whose blob folder is local answers it as ok`.

### `stores/folder-silent-serves`

While the blob folder does not answer, when a request that needs nothing in the folder arrives, the server MUST answer it as it does while the folder answers.

**Reason:** the folder can be on a disk or a network share that hangs, and an owner's items, sync and sign-in do not depend on it, however many health checks and file reads wait for it.

**Tests:** `compliance/blob-folder-silent.test.ts › answers what needs no file while the blob folder does not answer, however many health checks and file reads wait for it, and serves and takes files once it does`, `› answers 503 blob_store_unavailable to an export and a restore the silence catches, and takes other writes again`.

### `stores/folder-silent-caught`

If the blob folder stops answering while the server uses it for a `GET /export?format=archive` whose body has not begun or for a `POST /restore`, then the server MUST answer the request with `503 blob_store_unavailable`.

**Reason:** an export and a restore keep their working files in the folder, and a restore keeps every other write out until it ends, so neither waits for a folder that may never answer.

**Tests:** `compliance/blob-folder-silent.test.ts › answers 503 blob_store_unavailable to an export and a restore the silence catches, and takes other writes again`.

### `stores/folder-silent-returns`

When a blob folder that did not answer answers again, the server MUST serve and store blobs in it again, without a restart.

**Tests:** `compliance/blob-folder-silent.test.ts › answers what needs no file while the blob folder does not answer, however many health checks and file reads wait for it, and serves and takes files once it does`.

### `stores/unread-setting-folder-returns`

When the folder of the disk store that `stores/unread-setting-store-kept` keeps listed holds that store's marker again and `stores/returned-folder-taken` does not describe it, the server MUST serve and store blobs through that store, without a restart.

**Tests:** `compliance/destination-settings.test.ts › starts over a missing or empty blob folder while a stored backup_path does not read, leaves the folder and its store alone, and serves the files once the folder returns`.

### `stores/attached-follows-settings`

When a run of `blob-replicate` ends with the outcome `succeeded`, the server MUST list as attached in `GET /blobs/stores`, beside the disk, only the store that the last write to `/config` to change `backup_path` or an `object_store_` setting names, and none where that store cannot be used.

**Reason:** an attach that ends after a later write has changed the settings would otherwise leave the server keeping copies and backups in a store the owner no longer names.

**Tests:** `compliance/store-follows-settings.test.ts › lists only the folder the last write to /config names once blob-replicate runs, when the attach an earlier write started ends after it`.

### `stores/attached-follows-settings-failed`

If a run of `blob-replicate` cannot bring what `GET /blobs/stores` lists as attached to what `stores/attached-follows-settings` requires, then the server MUST end that run with the outcome `failed` and an `error`.

**Reason:** a run that succeeded while the server still keeps copies and backups in a store the owner no longer names would tell the owner that the change took effect.

**Tests:** `compliance/store-follows-settings.test.ts › ends blob-replicate as failed while the record of the folder the last write to /config names cannot be written, and lists that folder once it can`.

### `stores/attached-follows-settings-unread`

If a run of `blob-replicate` cannot read the settings again after a write to `/config` whose outcome the server could not confirm, then the server MUST end that run with the outcome `failed` and an `error`.

**Reason:** until the server reads its settings again, it does not know which settings it acts on, so a run that succeeded would tell the owner that the change took effect.

**Tests:** `compliance/store-follows-settings.test.ts › ends blob-replicate as failed while the settings cannot be read again after a write to /config of unknown outcome, and as succeeded once they can`.

### `stores/attached-unconfirmed-no-purge`

While a run of `blob-replicate` would end with the outcome `failed` under `stores/attached-follows-settings-failed` or `stores/attached-follows-settings-unread`, the server MUST NOT purge a blob.

**Reason:** the server decides what to purge from what the stores in use hold and what their backups name, and until the record of those stores and the settings are confirmed it does not know which stores they are.

**Tests:** `compliance/store-follows-settings.test.ts › purges nothing while the record of the folder in use cannot be written, and purges the same file once it can`, `› purges nothing while the settings cannot be read again after a write to /config of unknown outcome, and purges the same file once they can`.

### `stores/refused-kept`

While `instance/object-store-refused-unusable` holds for an attached object store, the server MUST list that store in `GET /blobs/stores` with the `id` it had and `detached_at` `null`, and no other object store as attached.

**Reason:** the copies and backups recorded in the store stay its own, and a refusal says nothing about what the store holds.

**Tests:** `compliance/store-address-refused.test.ts › keeps an object store it attached before attached while the address rules refuse it, says why in health, attention and the store list, purges nothing, and uses the store again once its host is public`, `› names the credentials fetch, not the store's address, when the address rules refuse it for an object store with no access key, and keeps that store attached`.

### `stores/detached-listed`

When the configuration no longer names a store, the server MUST go on listing it with `detached_at` set to the time it was found detached.

**Tests:** `compliance/blob-store-folders.test.ts › keeps one store through a folder that holds its marker, and detaches it for a fresh folder`.

### `stores/detached-row`

While a copy sits in a store the configuration no longer names, the server MUST answer its copy row with `detached` true.

**Tests:** `compliance/blob-store-folders.test.ts › keeps one store through a folder that holds its marker, and detaches it for a fresh folder`.

### `stores/detached-not-checked`

While a copy sits in a store the configuration no longer names, the server MUST leave it out of the `blob-integrity` check.

**Tests:** `compliance/blob-store-folders.test.ts › keeps one store through a folder that holds its marker, and detaches it for a fresh folder`.

### `stores/detached-not-missing`

While a copy sits in a store the configuration no longer names, the server MUST NOT count the blob as missing from the stores that are attached.

**Reason:** the copy stops counting, so `blob-replicate` has nothing to copy for it.

**Tests:** `compliance/blob-store-folders.test.ts › keeps one store through a folder that holds its marker, and detaches it for a fresh folder`.

### `stores/detached-not-live`

While a copy sits in a store the configuration no longer names, the server MUST NOT count it among the live copies a drop keeps at `min_copies`.

**Tests:** `compliance/blob-store-folders.test.ts › keeps one store through a folder that holds its marker, and detaches it for a fresh folder`.

### `stores/held-not-live`

While a copy's object is one the server did not write, the server MUST NOT count it among the live copies a drop keeps at `min_copies`.

**Tests:** `compliance/bucket-sharing.test.ts › refuses to drop the disk copy of each file a restore found in the bucket until it writes a copy of its own, and then drops it`.

### `stores/min-copies-reported`

When a caller authorized by `instance.read` or local authority sends `GET /blobs/stores`, the server MUST answer `min_copies` as the instance's `blob_min_copies`, which is 1 unless set.

**Tests:** `compliance/blob-rules.test.ts › drops a copy while the minimum holds and refuses the drop that would break it`, `compliance/blob-store-settings.test.ts › reports the minimum beside the stores and refuses a drop that would leave fewer copies`.

## The copy record

The copy record says which stores hold which blob.

### `stores/locations-listed`

When a credential that may read a blob sends `GET /blobs/{hash}/copies`, the server MUST answer `200` with an entry for each copy the copy record holds, each naming its `store_id` and `kind`, and carrying `detached`, `recorded_at` and `verified_at`.

**Reason:** which credentials may read a blob is `blobs/read-no-type`, `blobs/read-unreadable` and the rules about lending.

**Tests:** `compliance/blob-stores.test.ts › records a new blob's copy as the disk store`, `compliance/blob-store-folders.test.ts › records a new blob's one copy as the disk store, unverified`, `compliance/blob-rules.test.ts › replicates every blob to the object store and records the copies, and the link becomes the store's own`.

### `stores/locations-oldest-first`

When a credential that may read a blob sends `GET /blobs/{hash}/copies`, the server MUST answer its entries with the oldest `recorded_at` first.

**Tests:** `compliance/blob-rules.test.ts › replicates an upload on its own, each copy with its own recorded time`.

### `stores/upload-locates-disk`

When a credential that may upload sends `POST /blobs` and the server answers `201`, the server MUST list the disk store among the blob's copies, whether or not the server already held the bytes.

**Tests:** `compliance/blob-stores.test.ts › records a new blob's copy as the disk store`, `compliance/blob-store-folders.test.ts › records a new blob's one copy as the disk store, unverified`, `› keeps one store through a folder that holds its marker, and detaches it for a fresh folder`.

### `stores/upload-one-location`

Where only the disk store is attached, when a credential that may upload sends `POST /blobs` with bytes the server does not yet hold, the server MUST record that one copy and no other.

**Reason:** with an object store attached, an upload wakes replication, so a second copy soon follows.

**Tests:** `compliance/blob-store-folders.test.ts › records a new blob's one copy as the disk store, unverified`.

### `stores/location-unverified`

When the server records a copy that no check has yet found, the server MUST answer its `verified_at` as null.

**Tests:** `compliance/blob-store-folders.test.ts › records a new blob's one copy as the disk store, unverified`.

### `stores/location-recorded-at`

When the server records a copy of a blob, the server MUST answer its `recorded_at` as the time it recorded that copy, so each store's copy has a time of its own.

**Tests:** `compliance/blob-rules.test.ts › replicates an upload on its own, each copy with its own recorded time`, `› replicates every blob to the object store and records the copies, and the link becomes the store's own`.

### `stores/reupload-keeps-times`

When a credential that may upload sends `POST /blobs` with bytes of which the copy record already holds a copy, the server MUST keep that copy's `recorded_at` and `verified_at`.

**Tests:** `compliance/blob-store-folders.test.ts › keeps a copy's recorded and verified times when the same bytes are uploaded again`.

### `stores/no-location`

While the copy record holds no copy of a blob, the server MUST answer `GET /blobs/{hash}/copies` for it with `200` and no entries.

**Tests:** `compliance/blob-store-folders.test.ts › strikes a copy found altered or missing, counts it, keeps the bytes of the altered one and names them in attention, and removes the file of the missing one`.

### `stores/no-bytes-not-found`

While the copy record records no copy of a registered blob in any store, attached or detached, the server MUST answer `GET /blobs/{hash}` and `HEAD /blobs/{hash}` for it, with no `Range` or with one the blob's size satisfies, with `404 blob_not_found`.

**Reason:** the bytes of a copy struck or dropped can stay in their store until a later run deletes them, or as long as `stores/struck-altered-kept` keeps them, and they are not the blob's.

**Tests:** `compliance/blob-store-folders.test.ts › strikes a copy found altered or missing, counts it, keeps the bytes of the altered one and names them in attention, and removes the file of the missing one`, `› answers HEAD as GET does for a blob that lost its last copy`.

### `stores/detached-only-unavailable`

While the copy record records copies of a registered blob only in stores the configuration no longer names, the server MUST answer `GET /blobs/{hash}` and `HEAD /blobs/{hash}` for it, with no `Range` or with one the blob's size satisfies, with `503 blob_store_unavailable`.

**Reason:** a detached store is a drive or bucket that is away, not proof that the bytes are gone, so `404 blob_not_found` would tell a client to forget a file that comes back once the store is attached again.

**Tests:** `compliance/blob-store-folders.test.ts › answers GET and HEAD 503 for a blob whose every copy is in a detached store`.

### `stores/object-per-write`

When the server writes a blob's bytes to an object store, the server MUST write them to an object that no other write has named.

**Reason:** a write or a deletion that the server gave up on can still reach the store later. No two writes share an object, and the server deletes only objects that no recorded copy names, so such a request changes no copy that the copy record names.

**Tests:** `compliance/blob-store-bounds.test.ts › writes each object-store copy of a blob to an object of its own`.

### `stores/object-names-its-store`

When the server writes a blob's bytes to an object store, the server MUST write the object with the object metadata `marfa-store` set to the store's id.

**Reason:** an object then says which store wrote it, so an answer for it can show that it comes from the store that wrote the copy (`stores/object-answer-names-store`).

**Tests:** `compliance/blob-store-bounds.test.ts › names the store in each object and takes no answer for an object that does not name it`.

### `stores/object-answer-names-store`

If an object store answers for a copy's object with an object whose `marfa-store` metadata does not hold that store's id, then the server MUST NOT count that answer as the store holding the copy.

**Reason:** each object's name belongs to one write, so only the store that made that write holds an object at that name that names it. The same bytes put there by something else, or an answer from another bucket that this store never wrote that object to, are no evidence either way of the copy the store wrote.

**Tests:** `compliance/blob-store-bounds.test.ts › names the store in each object and takes no answer for an object that does not name it`.

### `stores/object-store-itself`

While an attached object store does not answer with the `.marfa-store` marker of the store the server attached, the server MUST NOT change the copy record on that store's answers.

**Reason:** an endpoint or proxy reaching another bucket cannot establish whether the attached store holds a copy. The server checks the marker before integrity's first answer from the store and after an answer used to record a copy, confirm a drop or strike a copy; a marker mismatch counts as unreachable.

**Tests:** `compliance/blob-store-bounds.test.ts › changes no copy on the answers of an object store that holds another store's marker`.

### `stores/object-layout`

Where an object store is attached, the server MUST keep each copy's object and the store's `.marfa-store` marker under `<object_store_prefix>/blobs/`.

**Reason:** a prefix holds one instance: its files under `blobs/`, and its backups under `backups/` and `backup-parts/` (`instance/backup-object`, `instance/backup-part-named`), so each can take a lifecycle rule of its own.

**Tests:** `compliance/bucket-sharing.test.ts › keeps the files and the store's marker under the prefix's blobs folder and the backups under its backups and backup-parts folders`.

### `stores/object-layout-root-ignored`

When the server starts on a prefix that holds a `.marfa-store` marker or copies directly under `<object_store_prefix>/`, the server MUST NOT read them as the store's.

**Reason:** an earlier build kept them there, and nothing is carried from earlier builds.

**Tests:** `compliance/bucket-sharing.test.ts › starts beside objects an older layout left at the prefix's root, and never reads or deletes them`.

### `stores/delete-only-written`

The server MUST NOT delete an object in an object store that it did not write.

**Reason:** another server can work on the same prefix, as one that replaces an instance does, and a restore records an object it finds there as a copy (`instance/backup-restore`). When the server drops, strikes or purges such a copy, it takes the copy out of the copy record and leaves the object. An object it found that it had written and not yet deleted counts as its own.

**Tests:** `compliance/bucket-sharing.test.ts › deletes none of the first server's objects from a server restored from its backup, through every clean-up, so the first server's backup still restores`, `compliance/bucket-sharing.test.ts › starts beside objects an older layout left at the prefix's root, and never reads or deletes them`.

## Links

A link to a blob's bytes names the instance or the object store as its host, and the lifetime and the signature are `blobs.md`'s.

### `stores/link-instance-until-stored`

While no attached object store holds a blob, the server MUST answer `GET /blobs/{hash}/url` with a `url` whose host is the instance's configured address and that serves the bytes byte-identical with no credential.

**Tests:** `compliance/blob-rules.test.ts › replicates every blob to the object store and records the copies, and the link becomes the store's own`, `compliance/blob-served.test.ts › refuses an instance link whose signature was altered with 401`.

### `stores/link-store-once-held`

Where an attached object store holds a blob, the server MUST answer `GET /blobs/{hash}/url` with a `url` whose host is the store's rather than the instance's and that serves the bytes byte-identical with no credential.

**Reason:** a link is made by the store that holds the bytes, so the bytes do not pass through the instance.

**Tests:** `compliance/blob-rules.test.ts › replicates every blob to the object store and records the copies, and the link becomes the store's own`, `› answers a dead store link with the store's own status, not the instance's`.

## Replication

The `blob-replicate` housekeeping job gives every attached store every blob. The fixtures drive the housekeeping jobs through `POST /housekeeping/{name}/run` (`housekeeping/run-now`), so each rule is about a run rather than about a clock.

### `stores/replicate-every-store`

When `blob-replicate` has run to `remaining: 0`, the server MUST list a copy in every attached store among the copies of each blob.

**Tests:** `compliance/blob-rules.test.ts › replicates every blob to the object store and records the copies, and the link becomes the store's own`, `› drops a copy while the minimum holds and refuses the drop that would break it`.

### `stores/replicate-from-any-store`

When a run of `blob-replicate` finds a blob that an attached store lacks and another attached store holds, the server MUST copy it from the store that holds it, whichever of the disk and the object store that is.

**Tests:** `compliance/blob-rules.test.ts › replicates every blob to the object store and records the copies, and the link becomes the store's own`, `› stamps a good copy and strikes a corrupt one, which replication then restores`, `› removes a dropped copy's bytes from its store`.

### `stores/replicate-own-copy`

When a run of `blob-replicate` finds an attached object store whose copy of a blob is an object the server did not write, the server MUST write its own copy of the blob to that store.

**Reason:** a copy whose object the server did not write does not count toward `min_copies` (`stores/held-not-live`).

**Tests:** `compliance/bucket-sharing.test.ts › refuses to drop the disk copy of each file a restore found in the bucket until it writes a copy of its own, and then drops it`.

### `stores/replicate-verifies`

When a run of `blob-replicate` copies bytes that do not hash to the blob's name, the server MUST NOT record a copy in the receiving store.

**Reason:** the receiving store hashes the bytes it is sent before it names them, so a corrupt copy in one store does not spread to another.

**Tests:** `compliance/blob-store-bounds.test.ts › records no copy for bytes that do not hash to the blob's name`.

### `stores/replicate-result`

When a caller authorized by `instance.maintain` or local authority runs `blob-replicate`, the server MUST answer the run's `result` as `copied`, the number of blobs it placed, `bytes`, their total size, and `remaining`, the copies it left to make.

**Tests:** `compliance/blob-store-bounds.test.ts › copies at most the batch, answers what it did, and runs again on its own for the rest`, `› copies a blob larger than the bound when it is the run's first, and nothing more`, `› stops before the blob that would push the copied bytes past the bound`.

### `stores/replicate-unusable-remaining`

While the object store or the backup folder the stored settings name is not in use because it cannot be used, when a run of `blob-replicate` ends, the server MUST count in its `result`'s `remaining` each file that a store in use holds and that has no recorded copy under that bucket and prefix, or in that folder.

**Reason:** `remaining: 0` would tell the owner that every file has its second copy.

**Tests:** `compliance/destination-settings.test.ts › counts in remaining each file with no copy in an object store that refuses it, and no file that has one`, `compliance/backup-folder.test.ts › reports a backup folder that does not exist as unusable, keeps serving files, makes none, and takes it once it exists`.

### `stores/replicate-count-bound`

When a run of `blob-replicate` has blobs to copy, the server MUST copy at most 100 of them.

**Tests:** `compliance/blob-store-bounds.test.ts › copies at most the batch, answers what it did, and runs again on its own for the rest`.

### `stores/replicate-byte-bound`

When a run of `blob-replicate` has copied a blob, the server MUST NOT copy another blob in that run whose size would push the bytes it copied past 1073741824 bytes.

**Tests:** `compliance/blob-store-bounds.test.ts › stops before the blob that would push the copied bytes past the bound`.

### `stores/replicate-first-blob`

When a run of `blob-replicate` has a blob larger than 1073741824 bytes to copy as its first, the server MUST copy it and no more.

**Tests:** `compliance/blob-store-bounds.test.ts › copies a blob larger than the bound when it is the run's first, and nothing more`.

### `stores/replicate-wakes-again`

When a run of `blob-replicate` copies at least one blob and leaves some it could not finish, the server MUST run it again without a request and without waiting for its interval.

**Tests:** `compliance/blob-store-bounds.test.ts › copies at most the batch, answers what it did, and runs again on its own for the rest`.

### `stores/replicate-upload-wakes`

When a credential that may upload sends `POST /blobs` and the server answers `201`, the server MUST replicate the blob to the other attached stores without a request and without waiting for the job's interval.

**Tests:** `compliance/blob-rules.test.ts › replicates an upload on its own, each copy with its own recorded time`.

### `stores/replicate-undoes-drop`

When a copy has been dropped through `DELETE /blobs/{hash}/copies/{store}`, the server MUST copy the blob back to that store on the next run of `blob-replicate`.

**Tests:** `compliance/blob-rules.test.ts › drops a copy while the minimum holds and refuses the drop that would break it`, `› removes a dropped copy's bytes from its store`.

### `stores/replicate-no-answer`

If an attached store leaves unanswered for 15 seconds a question from a run of `blob-replicate` whether it holds a blob, or a read of a blob's bytes, then the server MUST answer the run with the copy it was making counted in `remaining`.

**Reason:** a store that hangs would otherwise hold the run, and every run after it, without end. A later run makes the copy once the store answers.

**Tests:** `compliance/blob-store-silent.test.ts › finishes, copies nothing, counts the copy in remaining, and makes it once the stores answer`.

### `stores/replicate-failure-recorded`

If a run of `blob-replicate` copies no blob because an attached store does not take a copy, then the server MUST end the run with `outcome` `failed` and an `error` that names the store and why, and still answer its `result` as `copied`, `bytes` and `remaining`.

**Reason:** a run that reports `succeeded` while a store refuses or hangs leaves the owner with no sign that files wait for their second copy. The `result` still counts them in `remaining`.

**Tests:** `compliance/blob-store-silent.test.ts › finishes, copies nothing, counts the copy in remaining, and makes it once the stores answer`, `› finishes the run, counts the copy in remaining, skips the blob in later runs without waiting, and refuses an upload of its bytes`, `compliance/backup-folder.test.ts › says at once in health and attention that the folder's disk is not there, with the files that wait, and clears once it is back and replication has caught up`.

### `stores/replicate-refused-failed`

While `instance/object-store-refused-unusable` holds for an attached object store, when a run of `blob-replicate` ends, the server MUST end it with `outcome` `failed` and an `error` that names `allow_private_addresses`.

**Reason:** a run that reports `succeeded` while no copy can reach the store would tell the owner that every file has its copy.

**Tests:** `compliance/store-address-refused.test.ts › keeps an object store it attached before attached while the address rules refuse it, says why in health, attention and the store list, purges nothing, and uses the store again once its host is public`.

### `stores/replicate-refused-remaining`

While `instance/object-store-refused-unusable` holds for an attached object store, when a run of `blob-replicate` ends, the server MUST count in its `result`'s `remaining` each copy that store still waits for.

**Tests:** `compliance/store-address-refused.test.ts › keeps an object store it attached before attached while the address rules refuse it, says why in health, attention and the store list, purges nothing, and uses the store again once its host is public`.

### `stores/replicate-failure-by-store`

If a run of `blob-replicate` ends with `outcome` `failed` because attached stores do not take a copy, then the server MUST answer the run's `result` with `refused`, an object that holds, for each store that took none, the store's ID and why.

**Reason:** a failure copying into the blob folder is not a failure of the backup destination, and only the store's ID tells them apart.

**Tests:** `compliance/blob-store-silent.test.ts › tells one file the object store refused as files waiting for their copy, not as a store that is gone`, `compliance/store-address-refused.test.ts › keeps an object store it attached before attached while the address rules refuse it, says why in health, attention and the store list, purges nothing, and uses the store again once its host is public`.

### `stores/replicate-write-no-answer`

If an attached store leaves a write of a blob's bytes from a run of `blob-replicate` unfinished for 15 seconds and one more second for each 256 KiB of the blob, then the server MUST answer the run with the copy it was making counted in `remaining`.

**Reason:** a write that hangs would otherwise hold the run without end. The time allowed grows with the blob, so a large copy over a slow link is not taken for one that hangs.

**Tests:** `compliance/blob-store-silent.test.ts › finishes the run, counts the copy in remaining, skips the blob in later runs without waiting, and refuses an upload of its bytes`.

### `stores/replicate-skips-unfinished`

While a write or a deletion of a blob's bytes that the server stopped waiting for has neither been answered by its store nor given up by the server, the server MUST count the blob's copy in `remaining` on each run of `blob-replicate` without asking any store to write or delete the blob.

**Reason:** a run that asked the store again would hang on it as the first did. On the disk a blob's bytes have one file, so a late deletion there could remove a copy made meanwhile, and the server never gives up a request that the disk has begun. The server gives up a request to an object store at four times the time it allowed, and one that lands after that names an object that no recorded copy uses (`stores/object-per-write`).

**Tests:** `compliance/blob-store-silent.test.ts › leaves the deletion queued, skips the blob in later runs without waiting, refuses an upload and a restore of its bytes, and keeps the copy made once the delete ends`, `› finishes the run, counts the copy in remaining, skips the blob in later runs without waiting, and refuses an upload of its bytes`.

### `stores/replicate-after-unfinished`

When a write or a deletion of a blob's bytes that the server stopped waiting for is answered by its store or given up by the server, the server MUST make the copy the blob lacks on a later run of `blob-replicate`.

**Tests:** `compliance/blob-store-silent.test.ts › leaves the deletion queued, skips the blob in later runs without waiting, refuses an upload and a restore of its bytes, and keeps the copy made once the delete ends`, `› finishes the run, counts the copy in remaining, skips the blob in later runs without waiting, and refuses an upload of its bytes`.

### `stores/upload-unfinished`

While a write or a deletion of a blob's bytes that the server stopped waiting for has neither been answered by its store nor given up by the server, the server MUST answer `POST /blobs` with those bytes with `503 blob_store_unavailable` and store nothing.

**Reason:** on the disk, where an upload lands, a late deletion could remove the bytes the upload would register. The answer is the same while the request is to the object store, so one rule covers a blob whichever store is slow, and waiting would hang the request on a store that may never answer. The caller still holds the bytes and can send them again.

**Tests:** `compliance/blob-store-silent.test.ts › leaves the deletion queued, skips the blob in later runs without waiting, refuses an upload and a restore of its bytes, and keeps the copy made once the delete ends`, `› finishes the run, counts the copy in remaining, skips the blob in later runs without waiting, and refuses an upload of its bytes`, `› answers 503 blob_store_unavailable, and stores the bytes once the disk answers`.

## Minimum copies and dropping a copy

### `stores/drop-allowed`

When a caller authorized by `blobs.manage` or local authority sends `DELETE /blobs/{hash}/copies/{store}` for a copy that an attached store holds, and at least `min_copies` live copies, counted under `stores/detached-not-live` and `stores/held-not-live`, would remain and are confirmed as `stores/drop-confirms-copies` says, the server MUST answer `200`.

**Tests:** `compliance/blob-rules.test.ts › drops a copy while the minimum holds and refuses the drop that would break it`, `› answers the drop door's refusals in their order`.

### `stores/drop-removes-row`

When the server answers a drop with `200`, the server MUST remove the copy's row from the copy record.

**Tests:** `compliance/blob-rules.test.ts › drops a copy while the minimum holds and refuses the drop that would break it`.

### `stores/drop-removes-bytes`

When the server answers a drop with `200` for a copy whose object it wrote, the server MUST remove the copy's bytes from its store.

**Reason:** a copy whose object the server did not write leaves the copy record and keeps its object (`stores/delete-only-written`).

**Tests:** `compliance/blob-rules.test.ts › removes a dropped copy's bytes from its store`, `compliance/bucket-sharing.test.ts › deletes none of the first server's objects from a server restored from its backup, through every clean-up, so the first server's backup still restores`.

### `stores/drop-below-minimum`

If a caller authorized by `blobs.manage` or local authority sends `DELETE /blobs/{hash}/copies/{store}` and fewer than `min_copies` live copies would remain, then the server MUST answer `409 copies_below_minimum`.

**Tests:** `compliance/blob-rules.test.ts › drops a copy while the minimum holds and refuses the drop that would break it`, `compliance/blob-store-settings.test.ts › reports the minimum beside the stores and refuses a drop that would leave fewer copies`.

### `stores/drop-below-minimum-keeps`

When the server refuses a drop with `409 copies_below_minimum`, the server MUST keep the copy's row in the copy record and its bytes in the store.

**Tests:** `compliance/blob-rules.test.ts › drops a copy while the minimum holds and refuses the drop that would break it`, `compliance/blob-store-settings.test.ts › reports the minimum beside the stores and refuses a drop that would leave fewer copies`.

### `stores/drop-below-minimum-details`

When the server answers a drop with `409 copies_below_minimum`, the server MUST name in `details` the `live` copies the blob holds and the `min_copies` it keeps.

**Tests:** `compliance/blob-store-settings.test.ts › reports the minimum beside the stores and refuses a drop that would leave fewer copies`, `compliance/blob-store-folders.test.ts › keeps one store through a folder that holds its marker, and detaches it for a fresh folder`.

### `stores/drop-confirms-copies`

If a caller authorized by `blobs.manage` or local authority sends `DELETE /blobs/{hash}/copies/{store}`, and fewer than `min_copies` of the other live copies, leaving out each one that the last try of `blob-integrity` counted as `unreadable` (`stores/integrity-unreadable-counted`), are confirmed by their stores, each asked within 15 seconds, then the server MUST answer `409 copies_below_minimum`.

**Reason:** the copy record can name a copy its store no longer holds, such as one removed from the store by hand or lost with a disk. A drop that trusted the copy record could remove the last copy that holds the bytes. A store that fails or does not answer confirms nothing, and neither does an object store that answers with another store's marker (`stores/object-store-itself`) or for an object that does not name it (`stores/object-answer-names-store`). A copy whose object the server did not write confirms nothing either (`stores/held-not-live`). A store confirms a file by its size, which a disk still gives for a file it cannot read.

**Tests:** `compliance/blob-rules.test.ts › refuses a drop the copy record allows when the other copy is gone from its store, and keeps the copy`, `compliance/blob-file-unreadable.test.ts › refuses a drop while the last check could not read the only other copy, and allows it once a check reads that copy`.

### `stores/drop-held-by-backup`

If a caller authorized by `blobs.manage` or local authority sends `DELETE /blobs/{hash}/copies/{store}` naming the object store or the backup folder's store, in which a backup the server keeps under `instance/backup-keeps-files` names the blob, then the server MUST answer `409 copy_held_by_backup` without changing any copy.

**Reason:** a restore of that backup on a fresh server takes the file from that store, which another store's copy does not reach.

**Tests:** `compliance/backup-files.test.ts › refuses to drop the object store's copy of a file a retained backup names, and drops its disk copy`, `compliance/backup-folder.test.ts › refuses to drop the folder's copy of a file a kept backup names`.

### `stores/drop-unreadable-minimum`

If a caller authorized by `blobs.manage` or direct owner or local authority sends `DELETE /blobs/{hash}/copies/{store}` while the stored `blob_min_copies` is outside the values it accepts, then the server MUST answer `500 internal_error` without changing any copy.

**Reason:** a drop that fell back to the default minimum of 1 could remove a copy the stored minimum keeps.

**Tests:** `compliance/blob-store-settings.test.ts › refuses a drop 500 while blob_min_copies does not read, ahead of the minimum's 409, and keeps the copy`.

### `stores/drop-no-copy`

If a caller authorized by `blobs.manage` or local authority sends `DELETE /blobs/{hash}/copies/{store}` naming an attached store that holds no copy of the blob, then the server MUST answer `404 blob_copy_not_found`.

**Tests:** `compliance/blob-rules.test.ts › drops a copy while the minimum holds and refuses the drop that would break it`, `compliance/blob-store-folders.test.ts › keeps one store through a folder that holds its marker, and detaches it for a fresh folder`.

### `stores/drop-refused-store`

While `instance/object-store-refused-unusable` or `instance/object-store-unmarked` holds for an attached object store, if a caller authorized by `blobs.manage` or local authority sends `DELETE /blobs/{hash}/copies/{store}` naming that store, where the copy record names a copy of the blob, then the server MUST answer `503 blob_store_unavailable` without changing any copy.

**Reason:** the server cannot read which of the store's backups name the blob, so it cannot tell whether the copy is held (`stores/drop-held-by-backup`), and `404 blob_copy_not_found` would say the store holds no copy.

**Tests:** `compliance/store-address-refused.test.ts › keeps an object store it attached before attached while the address rules refuse it, says why in health, attention and the store list, purges nothing, and uses the store again once its host is public`, `compliance/blob-store-bounds.test.ts › refuses a drop of the bucket's copy, thins no backup and deletes no part while the bucket lost the store's marker, and does each once it is back`.

### `stores/drop-not-attached`

If a caller authorized by `blobs.manage` or local authority sends `DELETE /blobs/{hash}/copies/{store}` naming a store that is not attached, an unknown id and a detached store among them, then the server MUST answer `404 blob_copy_not_found`.

**Tests:** `compliance/blob-rules.test.ts › drops a copy while the minimum holds and refuses the drop that would break it`, `compliance/blob-store-folders.test.ts › keeps one store through a folder that holds its marker, and detaches it for a fresh folder`.

### `stores/drop-needs-blobs-manage`

If a key or app token lacking `blobs.manage` sends `DELETE /blobs/{hash}/copies/{store}`, then the server MUST answer `403 forbidden`.

**Tests:** `compliance/blob-rules.test.ts › drops a copy while the minimum holds and refuses the drop that would break it`, `› answers the drop door's refusals in their order`, `compliance/blob-store-settings.test.ts › is refused the management operations on the stores, the report and the jobs, and the copy stays`, `compliance/key-management.test.ts › refuses a key that may not use a door 403 before it reads the request`, `compliance/management-grants.test.ts › blobs.manage grants unreferenced bytes to keys and apps while preserving copy and restore boundaries`.

### `stores/drop-refused-keeps-copy`

When the server refuses a drop to a key or app token lacking `blobs.manage`, the server MUST keep the copy.

**Tests:** `compliance/blob-rules.test.ts › drops a copy while the minimum holds and refuses the drop that would break it`, `compliance/blob-store-settings.test.ts › is refused the management operations on the stores, the report and the jobs, and the copy stays`.

### `stores/drop-hash-malformed`

If a caller authorized by `blobs.manage` or local authority sends `DELETE /blobs/{hash}/copies/{store}` naming the blob by anything but `sha256:` and the 64 lowercase hexadecimal characters of its hash, the bare 64 characters among them, then the server MUST answer `400 validation_error`.

**Reason:** a blob has one name, the one every answer gives it, so a hash without its prefix is not a second name for it.

**Tests:** `compliance/blob-order.test.ts › answers a hash without its prefix on the drop door as malformed, before the blob's copies`.

### `stores/drop-order`

When `DELETE /blobs/{hash}/copies/{store}` meets more than one of the answers this chapter gives it, the server MUST give the first in this order: no credential, `401 unauthorized`; a key or app token lacking `blobs.manage`, `403 forbidden`; a malformed hash, `400 validation_error`; a hash no blob holds, `404 blob_not_found`; a write or a deletion of the blob's bytes that is still out (`stores/drop-unfinished`), `503 blob_store_unavailable`; a store that is not attached or holds no copy, `404 blob_copy_not_found`; a store the address rules refuse or one without its marker (`stores/drop-refused-store`), `503 blob_store_unavailable`; a copy a backup kept in that store names (`stores/drop-held-by-backup`), `409 copy_held_by_backup`; a stored `blob_min_copies` outside the values it accepts (`stores/drop-unreadable-minimum`), `500 internal_error`; fewer than `min_copies` live copies left, or fewer confirmed by their stores (`stores/drop-confirms-copies`), `409 copies_below_minimum`.

**Reason:** the copy record is read before any store is asked, so a drop that the copy record alone refuses is answered without waiting on a store. A write or a deletion still out comes before the copy record's answers because the store can still be changing the blob's bytes, so a store that is not attached is also answered `503` while one is out.

**Tests:** `compliance/blob-rules.test.ts › answers the drop door's refusals in their order`, `compliance/blob-store-settings.test.ts › refuses a drop 500 while blob_min_copies does not read, ahead of the minimum's 409, and keeps the copy`, `compliance/key-management.test.ts › refuses a key that may not use a door 403 before it reads the request`, `compliance/declared-refusals.test.ts › is refused 400 on the key and blob-copy doors`, `compliance/blob-store-silent.test.ts › answers 503 blob_store_unavailable at once, keeps the copy, and drops it once the store answers`, `compliance/blob-store-bounds.test.ts › refuses a drop of the bucket's copy, thins no backup and deletes no part while the bucket lost the store's marker, and does each once it is back`.

### `stores/drop-unfinished`

While a write or a deletion of a blob's bytes that the server stopped waiting for has neither been answered by its store nor given up by the server, if a caller authorized by `blobs.manage` or local authority sends `DELETE /blobs/{hash}/copies/{store}` for that blob, then the server MUST answer `503 blob_store_unavailable` without changing any copy.

**Reason:** until the request is answered or given up, the store can still be changing the blob's bytes, so neither the copy record nor the stores can yet say whether enough copies would remain. Waiting would hang the request on a store that may never answer. The drop can be sent again once the request is done.

**Tests:** `compliance/blob-store-silent.test.ts › answers 503 blob_store_unavailable at once, keeps the copy, and drops it once the store answers`.

### `stores/drop-concurrent`

While drops of every copy of one blob are in flight together, the server MUST answer each with `200`, `409 copies_below_minimum` or, under `stores/drop-unfinished`, `503 blob_store_unavailable`, and leave at least `min_copies` copies.

**Tests:** `compliance/blob-rules.test.ts › never lets two concurrent drops take both copies`.

## Checking the copies

The `blob-integrity` housekeeping job checks the copies the copy record names.

### `stores/integrity-result`

When a caller authorized by `instance.maintain` or local authority runs `blob-integrity`, the server MUST answer the run's `result` as `verified`, the copies it found intact, `struck`, the copies it struck, `bytes`, the total size of the blobs whose copies it checked, counted once per copy whether it read the copy, asked the object store about it or found it missing, and of those whose bytes it read under `stores/integrity-last-copy-found` and `stores/cleanup-keeps-last`, `unreadable`, the copies it could not read in a store that still answered (`stores/integrity-unreadable-counted`), and `unreachable`, the attached stores it could not reach, took no answer from as the store's own, or left out under `stores/integrity-unreadable-in-a-row`.

**Tests:** `compliance/blob-store-folders.test.ts › stamps each intact copy with the time of the check, and moves the stamp on the next check`, `› strikes a copy found altered or missing, counts it, keeps the bytes of the altered one and names them in attention, and removes the file of the missing one`.

### `stores/integrity-stamps`

When a run of `blob-integrity` finds a copy present and intact, the server MUST set that copy's `verified_at` to the time of the check, and move it on the next check.

**Tests:** `compliance/blob-store-folders.test.ts › stamps each intact copy with the time of the check, and moves the stamp on the next check`, `compliance/blob-rules.test.ts › stamps a good copy and strikes a corrupt one, which replication then restores`.

### `stores/integrity-rehashes-disk`

When a run of `blob-integrity` checks a disk copy whose bytes are as long as the blob but do not hash to the blob's name, the server MUST strike the copy.

**Tests:** `compliance/blob-store-folders.test.ts › strikes a copy found altered or missing, counts it, keeps the bytes of the altered one and names them in attention, and removes the file of the missing one`, `compliance/blob-rules.test.ts › stamps a good copy and strikes a corrupt one, which replication then restores`.

### `stores/integrity-asks-object-store`

When a run of `blob-integrity` checks an object-store copy whose object is missing or not as long as the blob, the server MUST strike the copy.

**Reason:** the check asks the store for the object's size and fetches no bytes, so an object altered at the same length is not found.

**Tests:** `compliance/blob-store-bounds.test.ts › strikes an object-store copy that is missing or not as long as the blob`, `› keeps the object of an altered copy and names it in attention, and deletes it once an upload records the blob again`.

### `stores/integrity-unnamed-object-keeps`

When a run of `blob-integrity` checks an object-store copy whose object is as long as the blob but does not hold the store's id in its `marfa-store` metadata, the server MUST leave the copy, its object and its `verified_at` as they were.

**Reason:** such an answer shows neither that the copy's bytes are gone nor that the store holds them (`stores/object-answer-names-store`). A store or proxy that drops object metadata answers this way for every object, so striking on it would delete objects that may hold a blob's only bytes.

**Tests:** `compliance/blob-store-bounds.test.ts › names the store in each object and takes no answer for an object that does not name it`.

### `stores/integrity-unnamed-object-unreachable`

When a run of `blob-integrity` checks an object-store copy whose object is as long as the blob but does not hold the store's id in its `marfa-store` metadata, the server MUST count the store in the run's `unreachable`.

**Reason:** the store answers, but not with an answer the run can take as the store's own, so the run asks it nothing more, as it does a store it cannot reach, and checks the copies in the other stores (`stores/integrity-unreachable-others`). The copy's blob still counts in the run's `bytes`.

**Tests:** `compliance/blob-store-bounds.test.ts › names the store in each object and takes no answer for an object that does not name it`.

### `stores/integrity-strikes`

When a run of `blob-integrity` finds a copy altered, or missing from a store it can reach, the server MUST remove the copy from the copy record.

**Reason:** a store that cannot be reached is not evidence that its copies are missing (`stores/integrity-unreachable-keeps`). Removing the copy from the record does not always remove its bytes: those of an altered copy stay (`stores/struck-altered-kept`).

**Tests:** `compliance/blob-store-folders.test.ts › strikes a copy found altered or missing, counts it, keeps the bytes of the altered one and names them in attention, and removes the file of the missing one`, `› still strikes a copy missing from a folder that is there`.

### `stores/struck-altered-kept`

When the server strikes a copy that it wrote of a blob and found altered, by a run of `blob-integrity` or by a read for `GET /export?format=archive` (`archive/archive-bytes-struck`), the server MUST leave the copy's bytes in its store until a write of the blob's verified bytes to that place, `stores/kept-bytes-replaced` or a purge of the blob (`stores/orphan-purge-bytes`) replaces or removes them.

**Reason:** the altered bytes can be all that is left of the file, and only the owner can judge whether any of them is worth saving. Another copy the copy record names does not prove otherwise, because the record is what the check tests: that copy's file or object can be gone too. A copy found missing has no bytes to keep, and the bytes of a copy the server did not write are never deleted (`stores/delete-only-written`).

**Tests:** `compliance/blob-store-folders.test.ts › strikes a copy found altered or missing, counts it, keeps the bytes of the altered one and names them in attention, and removes the file of the missing one`, `compliance/blob-store-bounds.test.ts › keeps the object of an altered copy and names it in attention, and deletes it once an upload records the blob again`, `compliance/export-missing-blob.test.ts › ends the response with an error when a copy's bytes do not hash to the blob's name, strikes the copy, and keeps its bytes`, `compliance/blob-store-bounds.test.ts › keeps the object of an altered copy beside a good one, names it not in attention, and deletes it once replication writes a new one`, `compliance/blob-purge-faults.test.ts › removes the damaged bytes it kept of the blob, and names them in attention no more`, `compliance/blob-store-bounds.test.ts › strikes an object altered at the blob's length when an archive export reads it again without the store's name, and keeps its bytes`.

### `stores/kept-bytes-replaced`

When the server records a copy that it wrote of a blob whose altered bytes it keeps under `stores/struck-altered-kept`, the server MUST delete those bytes from each attached store but the new copy's own place, as it deletes the bytes of a struck copy (`stores/cleanup-retried`).

**Reason:** a copy written after the strike holds the blob's bytes again, so the altered ones hold nothing the owner can lose. A copy written to the same place replaces them. A copy the server did not write, such as an object a restore finds, does not end the keep, because another server can delete it. Bytes kept in a detached store stay until the server records a copy it wrote while that store is attached, such as the one replication writes there once the store is attached again.

**Tests:** `compliance/blob-store-folders.test.ts › puts an upload of the same file in place of the damaged bytes it kept, and names them in attention no more`, `compliance/blob-store-bounds.test.ts › keeps the object of an altered copy and names it in attention, and deletes it once an upload records the blob again`, `compliance/blob-store-bounds.test.ts › keeps the object of an altered copy beside a good one, names it not in attention, and deletes it once replication writes a new one`.

### `stores/integrity-unreachable-keeps`

When a run of `blob-integrity` cannot reach a store, such as a disk store whose folder or `.marfa-store` marker is missing, the server MUST leave every copy the copy record names in that store as it was.

**Reason:** a store that cannot be reached is not evidence that its copies are missing. A folder that went away, a drive that did not mount and a mount point left empty each answer that every name is absent. Striking those copies would leave the blobs unreadable through the server after the store returns, with nothing to bring them back.

**Tests:** `compliance/blob-store-folders.test.ts › strikes nothing, answers 503 for the blob while no store can, and serves it again when the folder returns`, `› strikes nothing while an empty folder stands where the store was, as a mount point does without its drive`, `compliance/blob-store-silent.test.ts › finishes, counts each silent store as unreachable, strikes nothing, and checks the copies once the stores answer`.

### `stores/integrity-folder-replaced`

While the path of the blob folder or of the backup folder's files names a folder other than the one the server took for that store, even one that holds the store's marker, when a run of `blob-integrity` checks the copies, the server MUST take that store as one it cannot reach (`stores/integrity-unreachable-keeps`, `stores/integrity-unreachable-reported`).

**Reason:** what another folder lacks says nothing of the folder the server took. A copy struck for it would answer `404` once that folder is back, and the deletion queued with the strike would then remove the file from it.

**Tests:** `compliance/one-server.test.ts › strikes no copy while other folders stand in for the blob folder and the backup folder's files, and finds every copy whole once they are back`.

### `stores/integrity-last-copy-found`

When a run of `blob-integrity` finds, in the blob folder or the backup folder, bytes that hash to the name of a registered blob of which the copy record names no copy the server wrote in an attached store, the server MUST record the copy again and leave the bytes.

**Reason:** a copy struck by mistake can be the file's last one, as when the server was started on an older folder and its own was put back later. A run looks for up to 500 such blobs, in no order, so that a later run reaches those it leaves. Bytes it read and found altered are not read again until the file changes or the server restarts.

**Tests:** `compliance/blob-store-folders.test.ts › records a struck copy again when its bytes prove whole and no other copy is recorded`.

### `stores/integrity-archived-kept`

When a run of `blob-integrity` checks an object-store copy whose object the store keeps archived, answering a `HEAD` of it with its size and `x-amz-storage-class` `GLACIER` or `DEEP_ARCHIVE`, or with `x-amz-archive-status`, and not with `x-amz-restore` of `ongoing-request="false"`, the server MUST leave the copy and its object as they were, and strike no copy and queue no deletion for it.

**Reason:** no read of an archived object answers until the owner restores it, so its bytes are neither proved nor lost. A `HEAD` of it answers with its size, which would otherwise count it intact.

**Tests:** `compliance/backup-archived.test.ts › reports a file copy it keeps archived in health and attention without striking it, refuses a restore that needs it and says it is archived, and counts it intact once it reads at once`.

### `stores/integrity-archived-intact-again`

When a run of `blob-integrity` checks an object-store copy it found archived, and the store now answers a `HEAD` of its object without naming an archived class or tier, or with `x-amz-restore` of `ongoing-request="false"`, the server MUST count the copy in the run's `verified`.

**Reason:** an object the owner restored keeps its archived class while the restored copy lasts, and one moved to a class that reads at once holds its bytes again.

**Tests:** `compliance/backup-archived.test.ts › reports a file copy it keeps archived in health and attention without striking it, refuses a restore that needs it and says it is archived, and counts it intact once it reads at once`.

### `stores/marker-archived-said`

If an object store answers the read of its `.marfa-store` marker with the error code `InvalidObjectState`, then the server MUST say in `backups.store_error` of `GET /health` that the marker is archived, naming `.marfa-store`.

**Reason:** the marker names the store, so the server cannot use the store until the owner restores the marker, and a refusal that names no cause leaves the owner to find it.

**Tests:** `compliance/backup-archived.test.ts › says the object store's marker is archived, and names it, where the marker is in an archived storage class`.

### `stores/integrity-unreachable-reported`

When a run of `blob-integrity` cannot reach a store, the server MUST count the store in the run's `unreachable`.

**Tests:** `compliance/blob-store-folders.test.ts › strikes nothing, answers 503 for the blob while no store can, and serves it again when the folder returns`, `compliance/store-address-refused.test.ts › keeps an object store it attached before attached while the address rules refuse it, says why in health, attention and the store list, purges nothing, and uses the store again once its host is public`.

### `stores/integrity-unreadable-counted`

If a read of a disk copy's file, or a question to the object store about a copy, fails in a run of `blob-integrity` while the store still answers as itself and does not say that the copy is missing, then the server MUST count the copy in the run's `unreadable`.

**Reason:** a disk with one bad sector, a file the server may not read or an object the store refuses says nothing of the store's other files. A disk store answers as itself while its folder and `.marfa-store` marker do, and an object store while its marker reads. The size of such a copy stays out of the run's `bytes`, so that a large file that does not read does not use up the run.

**Tests:** `compliance/blob-file-unreadable.test.ts › checks a store's other files when one can't be read, counts that one, and strikes nothing`.

### `stores/integrity-unreadable-no-answer`

If a store leaves unanswered for 15 seconds a question from a run of `blob-integrity` whether it holds a blob, or leaves a read of a blob's bytes unfinished for 15 seconds and one second for each 262144 bytes of the blob, while the store still answers as itself, then the server MUST count the copy in the run's `unreadable`.

**Tests:** `compliance/blob-file-unreadable.test.ts › counts a file whose read never ends, and checks the store's other files`.

### `stores/integrity-unreadable-others`

When a run of `blob-integrity` counts a copy as `unreadable`, the server MUST still check the store's other copies, except as `stores/integrity-unreadable-in-a-row` says.

**Tests:** `compliance/blob-file-unreadable.test.ts › checks a store's other files when one can't be read, counts that one, and strikes nothing`, `compliance/blob-file-unreadable.test.ts › counts a file whose read never ends, and checks the store's other files`.

### `stores/integrity-unreadable-keeps`

When a run of `blob-integrity` counts a copy as `unreadable`, the server MUST leave the copy, its bytes and its `verified_at` as they were.

**Reason:** a read that fails is not evidence that the bytes are altered or gone.

**Tests:** `compliance/blob-file-unreadable.test.ts › checks a store's other files when one can't be read, counts that one, and strikes nothing`.

### `stores/integrity-unreadable-in-a-row`

When a run of `blob-integrity` counts as `unreadable` three copies in a row that the copy record names in one store, the server MUST ask that store nothing more in the run and count it in the run's `unreachable`.

**Reason:** a store whose every read hangs would otherwise take the whole run, one wait at a time.

**Tests:** `compliance/blob-store-bounds.test.ts › checks the copies of a store that can answer when another cannot be reached`, `compliance/blob-store-silent.test.ts › finishes, counts each silent store as unreachable, strikes nothing, and checks the copies once the stores answer`.

### `stores/integrity-search-unreadable`

When a run of `blob-integrity` cannot read files of which the copy record names no copy in a store that still answers as itself, the server MUST still check the copies the copy record names in that store.

**Reason:** a run tries such files before it checks the copies, and nothing moves them back in an order, so they would otherwise leave the store out of every run.

**Tests:** `compliance/blob-file-unreadable.test.ts › checks the recorded copies in every run while three files with no copy recorded can't be read`.

### `stores/integrity-unreachable-others`

When a run of `blob-integrity` cannot reach one store, the server MUST still check the copies in the stores it can reach.

**Reason:** the unreachable store's copies are never stamped, so they would otherwise stay first in the order and fill every run's 500 copies.

**Tests:** `compliance/blob-store-bounds.test.ts › checks the copies of a store that can answer when another cannot be reached`.

### `stores/integrity-delete-no-answer`

If an attached store leaves a deletion of a dropped or struck copy's bytes from a run of `blob-integrity` unfinished for 15 seconds, then the server MUST count the store in the run's `unreachable`.

**Reason:** the run finishes the deletions a drop or a strike left before it checks the copies, and removes the bytes of a copy it strikes unless `stores/struck-altered-kept` keeps them. A store that hangs on one is a store the run cannot reach, so the run asks it nothing more. The deletion stays queued for a later run, and a struck copy stays struck.

**Tests:** `compliance/blob-store-silent.test.ts › leaves the deletion queued, skips the blob in later runs without waiting, refuses an upload and a restore of its bytes, and keeps the copy made once the delete ends`, `› counts the store as unreachable, asks it nothing more in the run, and keeps the copy struck`.

### `stores/unreachable-read`

When `GET /blobs/{hash}` or a link the instance serves reads the bytes of a blob, and no store that holds a recorded copy of it can be reached or begins to answer the read within 15 seconds, the server MUST answer `503 blob_store_unavailable`.

**Reason:** a store that cannot answer says nothing of the bytes, so `404 blob_not_found` would claim they are gone.

**Tests:** `compliance/blob-store-folders.test.ts › strikes nothing, answers 503 for the blob while no store can, and serves it again when the folder returns`, `› strikes nothing while an empty folder stands where the store was, as a mount point does without its drive`, `compliance/blob-store-silent.test.ts › answers 503 blob_store_unavailable when no store opens the bytes, and serves them from a store that does`, `compliance/destination-settings.test.ts › starts over a missing or empty blob folder while a stored backup_path does not read, leaves the folder and its store alone, and serves the files once the folder returns`, `compliance/blob-folder-silent.test.ts › answers what needs no file while the blob folder does not answer, however many health checks and file reads wait for it, and serves and takes files once it does`.

### `stores/read-no-answer`

If a store that holds a recorded copy of a blob does not begin to answer a read of the bytes for `GET /blobs/{hash}` or a link the instance serves within 15 seconds, then the server MUST read the bytes from another attached store that holds a recorded copy.

**Reason:** the bound is on the first byte, not the whole body, so a large blob read over a slow link is not cut off.

**Tests:** `compliance/blob-store-silent.test.ts › answers 503 blob_store_unavailable when no store opens the bytes, and serves them from a store that does`.

### `stores/integrity-strike-restored`

When a run of `blob-integrity` has struck a copy of a blob that another attached store holds, the server MUST copy the blob back to the struck store on the next run of `blob-replicate`.

**Tests:** `compliance/blob-rules.test.ts › stamps a good copy and strikes a corrupt one, which replication then restores`.

### `stores/integrity-order`

When a run of `blob-integrity` takes copies to check, the server MUST take first the copies it never tried and then the least recently tried, a try that could not read the copy included, breaking ties by hash and then by store id, across every store rather than one store after another.

**Reason:** a copy that never reads would otherwise come first in every run.

**Tests:** `compliance/blob-store-bounds.test.ts › checks no more copies than the batch in one run, least recently checked first and across the stores`, `compliance/blob-file-unreadable.test.ts › puts a file it could not read behind the files it tried less recently, and tries it again`.

### `stores/integrity-count-bound`

When a run of `blob-integrity` has copies to check, the server MUST try at most 500 of them, those it counts as `unreadable` included.

**Tests:** `compliance/blob-store-bounds.test.ts › checks no more copies than the batch in one run, least recently checked first and across the stores`, `compliance/blob-file-unreadable.test.ts › puts a file it could not read behind the files it tried less recently, and tries it again`.

### `stores/integrity-byte-bound`

When a run of `blob-integrity` has checked a copy the copy record names, the server MUST stop before the copy whose blob's size would push the run's `bytes` past 1073741824 bytes.

**Tests:** `compliance/blob-store-bounds.test.ts › stops before the copy that would push the bytes read past the bound`.

### `stores/integrity-first-copy`

When a run of `blob-integrity` has a copy larger than 1073741824 bytes to check as its first, the server MUST check it and no more.

**Tests:** `compliance/blob-store-bounds.test.ts › checks a copy larger than the bound when it is the run's first, and nothing more`.

### `stores/integrity-search-bound`

When a run of `blob-integrity` has read the bytes of a blob under `stores/integrity-last-copy-found` or `stores/cleanup-keeps-last`, the server MUST NOT read those of another in that run whose size would push the run's `bytes` past 536870912 bytes.

**Reason:** a run looks for files that lost their copy before it checks the copies on the record. Half of the run's bytes, and a first copy whatever its size (`stores/integrity-byte-bound`), are left for the check, so a long search does not hold it back.

**Tests:** `compliance/blob-store-folders.test.ts › finds struck files again and checks the recorded copies in the same run, each with its share of the bytes`.

## The orphan report and the purge

The `blob-orphans` housekeeping job reports before it deletes. The referee boots its server with the grace at zero, so the run after a report purges.

### `stores/orphan-listing`

When a caller authorized by `instance.read` or local authority sends `GET /blobs/orphans`, the server MUST answer `200` with the report, each entry carrying a `hash`, `mime_type`, `size_bytes` and `reported_at`.

**Tests:** `compliance/blob-rules.test.ts › reports an unreferenced blob on one run and purges it on the next, never one an item names`.

### `stores/orphan-enqueue-lifts`

When an `update_properties` job whose patch names a blob's digest is enqueued through `POST /items/bulk-actions`, or a type move whose `properties` name it is enqueued through `POST /types/{id}/move`, the server MUST take the blob off the orphan report.

**Reason:** the job's patch or properties are a reference while the job is queued or in progress (`stores/reference-job-patch`), so the report is lifted at once, as an upload's and a write's are.

**Tests:** `compliance/blob-store-jobs.test.ts › lifts the report when an update_properties job naming the digest is enqueued`, `› keeps a blob a type move's properties name`.

### `stores/orphan-listing-order`

When a caller authorized by `instance.read` or local authority sends `GET /blobs/orphans`, the server MUST list the report's entries oldest `reported_at` first.

**Tests:** `compliance/blob-store-settings.test.ts › lists the orphan report oldest first`.

### `stores/orphan-totals`

When a caller authorized by `instance.read` or local authority sends `GET /blobs/orphans`, the server MUST answer `count` as the number of entries in the whole report and `size_bytes` as the sum of their `size_bytes`, whatever `limit` and `cursor` the request names.

**Reason:** a client that shows how many unused files there are and how large they are reads one small page and not the whole report.

**Tests:** `compliance/blob-rules.test.ts › answers the totals of the whole report beside any page of it`.

### `stores/orphan-totals-empty`

When a caller authorized by `instance.read` or local authority sends `GET /blobs/orphans` and the report is empty, the server MUST answer `count` and `size_bytes` as `0`.

**Tests:** `compliance/blob-store-bounds.test.ts › leaves blob-orphans out of the listing and answers 404 for it when the sweep is switched off`.

### `stores/orphan-found-at`

When a caller authorized by `instance.read` or local authority sends `GET /blobs/orphans` and the last run of `blob-orphans` succeeded, the server MUST answer `found_at` as the time that run finished.

**Tests:** `compliance/blob-rules.test.ts › answers the totals of the whole report beside any page of it`.

### `stores/orphan-found-at-never`

When a caller authorized by `instance.read` or local authority sends `GET /blobs/orphans` and the last run of `blob-orphans` did not succeed (it has not run, was held, failed or is running), the server MUST answer `found_at` as `null`.

**Tests:** `compliance/blob-store-bounds.test.ts › leaves blob-orphans out of the listing and answers 404 for it when the sweep is switched off`.

### `stores/orphan-page-limit`

When a caller authorized by `instance.read` or local authority sends `GET /blobs/orphans` with `limit`, the server MUST answer at most `limit` entries, and `next_cursor` as `null` only after the last entry of the report.

**Tests:** `compliance/blob-rules.test.ts › pages the report oldest first until a page names no cursor`.

### `stores/orphan-page-continues`

When a caller authorized by `instance.read` or local authority sends `GET /blobs/orphans` with a `cursor` an earlier answer named, the server MUST answer the entries that follow the last entry of that answer, oldest `reported_at` first, whether or not the report has changed since.

**Reason:** an entry that leaves the report between two pages is never answered twice, and no entry that stays is skipped.

**Tests:** `compliance/blob-rules.test.ts › continues after the last entry a page named when the report changes between pages`.

### `stores/orphan-page-refused`

When a caller authorized by `instance.read` or local authority sends `GET /blobs/orphans` with a `limit` that is not a whole number from 1 to 200, or a `cursor` that no listing of this report named, the server MUST answer `400 validation_error`.

**Tests:** `compliance/blob-rules.test.ts › refuses a limit outside 1 to 200 and a cursor from another listing`.

### `stores/orphans-need-instance-read`

When a key or app token lacking `instance.read` sends `GET /blobs/orphans`, the server MUST answer `403 forbidden`.

**Tests:** `compliance/blob-rules.test.ts › reports an unreferenced blob on one run and purges it on the next, never one an item names`, `compliance/blob-store-settings.test.ts › is refused the management operations on the stores, the report and the jobs, and the copy stays`, `compliance/management-grants.test.ts › instance.read grants reports to keys and apps without granting maintenance`.

### `stores/orphan-reports`

When a run of `blob-orphans` finds a blob that nothing references, the server MUST add it to the report.

**Tests:** `compliance/blob-rules.test.ts › reports an unreferenced blob on one run and purges it on the next, never one an item names`, `› keeps a blob that only an item in the bin, an archived item, an extension or an earlier version names`.

### `stores/orphan-reported-at`

When a run of `blob-orphans` adds a blob to the report, the server MUST record `reported_at` as the time of that run.

**Tests:** `compliance/blob-rules.test.ts › records when a run first reported a blob`.

### `stores/orphan-reported-at-kept`

When a run of `blob-orphans` finds a blob that the report already names and that is still unreferenced, the server MUST NOT change its `reported_at`.

**Tests:** `compliance/blob-store-settings.test.ts › leaves a report's first time alone and purges only once the report is older than the grace`.

### `stores/orphan-result`

When a caller authorized by `instance.maintain` or local authority runs `blob-orphans`, the server MUST answer the run's `result` as `reported`, the size of the report after the run, and `purged`, the number of blobs it purged.

**Tests:** `compliance/blob-store-settings.test.ts › leaves a report's first time alone and purges only once the report is older than the grace`, `compliance/blob-rules.test.ts › records when a run first reported a blob`.

### `stores/orphan-purged-counted`

When a run of `blob-orphans` purges a blob, the server MUST count the blob in `purged` whether or not every store has deleted its bytes.

**Reason:** the blob left the registry when the run purged it, and `stores/cleanup-retried` finishes the deletion on a later run. A store that cannot yet delete the bytes does not undo the purge.

**Tests:** `compliance/blob-purge-faults.test.ts › finishes removing the bytes on the next run, and answers the run that was cut short ok`.

### `stores/orphan-forgets`

When a blob in the report is referenced again before a run purges it, the server MUST take it out of the report.

**Tests:** `compliance/blob-rules.test.ts › reports an unreferenced blob on one run and purges it on the next, never one an item names`, `› lifts the report on a reference added and removed between runs`.

### `stores/orphan-keeps-referenced`

When a run of `blob-orphans` finds a blob that something references, the server MUST NOT purge it, whatever an earlier run reported.

**Tests:** `compliance/blob-rules.test.ts › reports an unreferenced blob on one run and purges it on the next, never one an item names`.

### `stores/orphan-purges-after-grace`

When a run of `blob-orphans` finds a blob reported by an earlier run at least `blob_cleanup_grace_seconds` ago, still unreferenced, and named by no backup the server began in its backup destination, the backup folder or the object store, since the oldest one it keeps there, the server MUST purge it.

**Reason:** a report made by the run itself waits for the next run. At a grace of zero, the next run purges even when it starts in the same millisecond as the report.

**Tests:** `compliance/blob-rules.test.ts › reports an unreferenced blob on one run and purges it on the next, never one an item names`, `compliance/blob-store-settings.test.ts › leaves a report's first time alone and purges only once the report is older than the grace`, `compliance/backup-files.test.ts › purges a file once thinning has deleted every backup that names it`.

### `stores/orphan-keeps-within-grace`

While a blob's report is younger than `blob_cleanup_grace_seconds`, the server MUST NOT purge it.

**Tests:** `compliance/blob-store-settings.test.ts › leaves a report's first time alone and purges only once the report is older than the grace`, `compliance/blob-rules.test.ts › reports an unreferenced blob on one run and purges it on the next, never one an item names`.

### `stores/orphan-upload-kept`

While fewer than `blob_cleanup_grace_seconds` have passed since the server last took an upload of a blob, the server MUST NOT purge it.

**Reason:** a client that uploads bytes before writing the item naming them has at least the grace to finish, because an upload clears any earlier orphan report (`stores/orphan-upload-lifts`). With successful runs at the configured interval and nothing else keeping the blob, the report and purge take at most the grace plus two intervals after the upload: between one and three days at the default grace of a day and a daily run.

**Tests:** `compliance/blob-store-settings.test.ts › leaves a report's first time alone and purges only once the report is older than the grace`.

### `stores/orphan-upload-default-grace`

Where `blob_cleanup_grace_seconds` has no value of its own, the server MUST keep a blob that nothing references for 86400 seconds after its upload before `blob-orphans` purges it.

**Reason:** a client that uploads bytes before it writes the item naming them has a day to finish, and an instance that never set the grace keeps that promise (`stores/orphan-upload-kept`).

**Tests:** `compliance/blob-orphan-grace.test.ts › stays for a day after its upload, and a run after that day purges it`.

### `stores/orphan-purge-not-found`

When a run of `blob-orphans` purges a blob, the server MUST answer the blob's reads with `404 blob_not_found`.

**Tests:** `compliance/blob-rules.test.ts › reports an unreferenced blob on one run and purges it on the next, never one an item names`, `› answers a link to a blob the sweep has purged as an unknown blob`, `compliance/blob-store-settings.test.ts › leaves a report's first time alone and purges only once the report is older than the grace`.

### `stores/orphan-purge-unreports`

When a run of `blob-orphans` purges a blob, the server MUST take it off the report.

**Tests:** `compliance/blob-rules.test.ts › reports an unreferenced blob on one run and purges it on the next, never one an item names`, `compliance/blob-store-settings.test.ts › leaves a report's first time alone and purges only once the report is older than the grace`.

### `stores/orphan-purge-bytes`

When a run of `blob-orphans` purges a blob, the server MUST remove its bytes from every attached store but an object it did not write.

**Tests:** `compliance/blob-rules.test.ts › removes a purged blob's bytes from every store`, `compliance/blob-purge-faults.test.ts › removes the damaged bytes it kept of the blob, and names them in attention no more`, `compliance/bucket-sharing.test.ts › deletes none of the first server's objects from a server restored from its backup, through every clean-up, so the first server's backup still restores`.

### `stores/orphan-switched-off-unlisted`

Where `blob_cleanup_enabled` is false, the server MUST leave `blob-orphans` out of the housekeeping listing.

**Tests:** `compliance/blob-store-bounds.test.ts › leaves blob-orphans out of the listing and answers 404 for it when the sweep is switched off`.

### `stores/orphan-switched-off-not-run`

Where `blob_cleanup_enabled` is false, when a caller authorized by `instance.maintain` or local authority asks to run `blob-orphans`, the server MUST answer `404 housekeeping_job_not_found`.

**Tests:** `compliance/blob-store-bounds.test.ts › leaves blob-orphans out of the listing and answers 404 for it when the sweep is switched off`.

### `stores/orphan-switched-off-report`

Where `blob_cleanup_enabled` is false on an instance that has never run `blob-orphans`, when a caller authorized by `instance.read` or local authority sends `GET /blobs/orphans`, the server MUST answer `200` with an empty report.

**Tests:** `compliance/blob-store-bounds.test.ts › leaves blob-orphans out of the listing and answers 404 for it when the sweep is switched off`.

### `stores/orphan-upload-lifts`

When a credential that may upload sends `POST /blobs` with bytes the orphan report names, the server MUST take the blob off `GET /blobs/orphans`.

**Reason:** bytes an upload was just told are stored are never the ones the sweep deletes, so the run that would have purged the earlier report reports them afresh and keeps them, and purges them only once the grace has passed since a report made after the upload.

**Tests:** `compliance/blob-rules.test.ts › lifts the report on an upload of the same bytes, so the next run keeps them`.

### `stores/orphan-reference-lifts`

When a write adds a reference to a blob the orphan report names, the server MUST take the blob off `GET /blobs/orphans` before any further run.

**Tests:** `compliance/blob-rules.test.ts › lifts the report on a reference added and removed between runs`.

### `stores/orphan-reference-removed`

When a write removes the last reference to a blob that an earlier report named, the server MUST purge the blob only once the grace has passed since a report made after the write.

**Tests:** `compliance/blob-rules.test.ts › lifts the report on a reference added and removed between runs`.

### `stores/orphan-upload-race`

While an upload of a blob the orphan report names is in flight with a run of `blob-orphans`, the server MUST answer the upload `201` and keep its bytes readable afterwards.

**Reason:** either order is allowed. The upload lands first and the run keeps the bytes, or the run purges them and the upload stores them again.

**Tests:** `compliance/blob-rules.test.ts › keeps the bytes of an upload that races the run that would purge them`.

### `stores/orphan-reference-race`

While a run of `blob-orphans` is under way, if a write that names a blob the run found unreferenced commits before the run purges the blob, then the server MUST keep the blob.

**Reason:** the run decides each purge again at the moment it purges, so a reference written after the run's walk still counts. A write that commits after the purge names bytes that are gone.

**Tests:** `compliance/blob-purge-faults.test.ts › keeps the blob when a write that names it commits after the run chose it and before the run purges it`, `› purges a blob that nothing names by the time the run reaches it, which is the witness for the case below`.

### `stores/orphan-purge-cut-short`

If a purge is cut short after the blob left the registry and before its bytes are gone from every store, then the server MUST finish removing the bytes on the next run of `blob-orphans`.

**Tests:** `compliance/blob-purge-faults.test.ts › finishes removing the bytes on the next run, and answers the run that was cut short ok`, `› does not take the bytes of a blob an upload has stored again since`.

### `stores/orphan-purge-no-dangling`

If a purge is cut short, then the server MUST NOT leave a blob that is listed or linked with its bytes gone.

**Reason:** the server removes what lists or links the bytes before the bytes, so a purge cut short leaves nothing that names bytes that are gone.

**Tests:** `compliance/blob-purge-faults.test.ts › leaves no blob listed or linked with its bytes gone, whether it is cut before the registry lets go or after`.

### `stores/orphan-restore-keeps`

While `POST /restore` of an archive that carries a blob the orphan report names is in flight with a run of `blob-orphans`, if the restore answers `200`, then the server MUST serve the blob's bytes once both have finished.

**Reason:** either order is allowed. The restore lands first and takes the blob off the report, or the run purges the blob and the restore stores its bytes again.

**Tests:** `compliance/blob-rules.test.ts › keeps the bytes a restore stores while a purge of them races it`.

## The audit log

### `stores/audit-strike`

When a run of `blob-integrity` strikes a copy, the server MUST write an audit entry with `action` `blob.copy_struck`, `resource_id` the blob's hash and `details` naming the `store_id` and the store's `kind`.

**Tests:** `compliance/blob-rules.test.ts › stamps a good copy and strikes a corrupt one, which replication then restores`, `compliance/blob-store-folders.test.ts › strikes a copy found altered or missing, counts it, keeps the bytes of the altered one and names them in attention, and removes the file of the missing one`, `compliance/blob-store-bounds.test.ts › strikes an object-store copy that is missing or not as long as the blob`.

### `stores/audit-replicate`

When a run of `blob-replicate` records a copy, the server MUST write an audit entry with `action` `blob.copy_replicated`, `resource_id` the blob's hash and `details` naming the store copied `from` and the receiving `store_id`.

**Tests:** `compliance/blob-rules.test.ts › records a drop, a replication and a purge in the audit log`.

### `stores/audit-drop`

When a caller authorized by `blobs.manage` or local authority drops a copy, the server MUST write an audit entry with `action` `blob.copy_dropped`, `resource_id` the blob's hash and `details` naming the `store_id`.

**Tests:** `compliance/blob-rules.test.ts › records a drop, a replication and a purge in the audit log`.

### `stores/audit-purge`

When a run of `blob-orphans` purges a blob, the server MUST write an audit entry with `action` `blob.purge` and `resource_id` the blob's hash.

**Tests:** `compliance/blob-rules.test.ts › records a drop, a replication and a purge in the audit log`.

## What a run of the sweep keeps

### `stores/orphan-keeps-items`

When a run of `blob-orphans` finds a blob that an item in any lifecycle state references, the server MUST keep it.

**Tests:** `compliance/blob-rules.test.ts › keeps a blob that only an item in the bin, an archived item, an extension or an earlier version names`, `› keeps a blob a note links in its body after the file item naming it is purged`.

### `stores/orphan-keeps-extensions`

When a run of `blob-orphans` finds a blob that a metadata extension references, the server MUST keep it.

**Tests:** `compliance/blob-rules.test.ts › keeps a blob that only an item in the bin, an archived item, an extension or an earlier version names`.

### `stores/orphan-keeps-edges`

When a run of `blob-orphans` finds a blob that an edge's properties reference, as a whole value or inside text, the server MUST keep it.

**Tests:** `compliance/blob-rules.test.ts › keeps a blob named only in an edge's properties`.

### `stores/orphan-keeps-versions`

When a run of `blob-orphans` finds a blob that only an earlier version of an item references, the server MUST keep it.

**Tests:** `compliance/blob-rules.test.ts › keeps a blob only an earlier version of an item names, and purges one nothing names`, `› keeps a blob that only an item in the bin, an archived item, an extension or an earlier version names`.

### `stores/orphan-keeps-job-patch`

While a queued or in-progress `update_properties` job's patch or `type_move` job's `properties` holds a blob's digest, the server MUST keep the blob.

**Reason:** enqueueing such a job takes the blob off the report at once, and a run that was already walking the corpus cannot start or keep a report for it.

**Tests:** `compliance/blob-store-jobs.test.ts › keeps a blob the patch names as %s`, `› keeps a blob a type move's properties name`.

### `stores/orphan-job-ended`

When an `update_properties` or `type_move` job ends `completed`, `canceled` or `failed`, the server MUST count none of its patch or `properties` as a reference, so a blob nothing else references is reported afresh and a later run may purge it only after the grace.

**Tests:** `compliance/blob-store-jobs.test.ts › reports a blob afresh once the job whose patch named it ends`, `› reports a blob afresh once a queued job naming it is canceled`, `› reports a blob afresh once a queued job naming it fails`, `› keeps a blob a type move's properties name`.

### `stores/job-patch-no-reach`

While a queued or in-progress `update_properties` job's patch or `type_move` job's `properties` names a blob's digest, the server MUST NOT serve the blob to a key or app token lacking `blobs.manage` that never held the bytes.

**Reason:** retention grants no read.

**Tests:** `compliance/blob-store-jobs.test.ts › serves the blob its patch names to no key that did not already hold the bytes`, `› keeps a blob a type move's properties name`.

### `stores/job-patch-unknown-digest`

When a queued or in-progress `update_properties` job's patch or `type_move` job's `properties` names a digest no blob holds, the server MUST NOT fail the job for it.

**Tests:** `compliance/blob-store-jobs.test.ts › completes a job whose patch names a digest no blob holds`, `› completes a type move whose properties name a digest no blob holds`.

## What counts as a reference

### `stores/reference-digest-anywhere`

When a string in an item in any lifecycle state, a metadata extension, an edge's properties or a version snapshot holds a run of exactly 64 lowercase hexadecimal characters with no further lowercase hexadecimal character after it, and either no lowercase hexadecimal character before it or the escape `%3a` straight before it, the server MUST count the run as a reference to the blob `sha256:` and that run.

**Reason:** so a whole value, a `sha256:` link inside text such as a Markdown body, a URL-encoded one in capitals or in lowercase (`sha256%3A…`, `sha256%3a…`), an escaped one and the bare hex are all references, whatever else stands beside the run.

**Tests:** `compliance/blob-rules.test.ts › counts a digest as a reference by its run of lowercase hex, whatever form it is written in`, `› keeps a blob a note links in its body after the file item naming it is purged`, `› keeps a blob named only in an edge's properties`.

### `stores/reference-run-exact`

When a string holds a run of lowercase hexadecimal characters that is 63 characters long, or 65, the server MUST NOT count it as a reference to a blob.

**Tests:** `compliance/blob-rules.test.ts › counts a digest as a reference by its run of lowercase hex, whatever form it is written in`.

### `stores/reference-job-patch`

When a queued or in-progress `update_properties` job's patch or `type_move` job's `properties` holds a string with a digest at any depth, the server MUST count it as a reference.

**Tests:** `compliance/blob-store-jobs.test.ts › keeps a blob the patch names as %s`, `› keeps a blob a type move's properties name`.

### `stores/reference-job-inputs`

When a digest sits in the filter, the tags or another input of a queued or in-progress `update_properties` job and not in its patch, the server MUST NOT count it as a reference.

**Tests:** `compliance/blob-store-jobs.test.ts › does not count a digest in %s as a reference`.

## Keeping a copy's bytes removed

### `stores/cleanup-retried`

If a store cannot delete the bytes of a copy the server dropped, struck or purged, then the server MUST retry the deletion on a later run once the store can, except where `stores/cleanup-keeps-last` keeps them.

**Reason:** the copy left the copy record when it was dropped, struck or purged, so only the retry removes bytes that nothing names. The bytes of a struck copy that `stores/struck-altered-kept` keeps are not deleted, so they have no deletion to retry until `stores/kept-bytes-replaced` or a purge queues one.

**Tests:** `compliance/blob-cleanup-faults.test.ts › are deleted on a later run once the store can, when it could not delete them at the drop`.

### `stores/cleanup-keeps-last`

If the bytes of a registered blob wait in a store for the retry of `stores/cleanup-retried`, and no other attached store has just answered, as itself, that it holds a copy the server wrote of the blob at the blob's size, leaving out a copy that the last try of `blob-integrity` counted as `unreadable` (`stores/integrity-unreadable-counted`), then the server MUST leave the bytes in the store.

**Reason:** the copy record can name a copy that is gone, such as one in a bucket that was emptied or that no longer holds the store's marker, or one that no longer reads, so these bytes can be the last. Whole bytes are recorded as the store's copy again, and altered ones are kept as `stores/struck-altered-kept` keeps them.

**Tests:** `compliance/blob-store-bounds.test.ts › keeps whole bytes whose deletion waits when the bucket lost their other copy, whether or not it lost the store's marker too`, `compliance/blob-file-unreadable.test.ts › keeps whole bytes whose deletion waits while the last check could not read their only other copy`.

### `stores/cleanup-isolated`

If a store keeps failing to delete the bytes of one copy, then the server MUST go on deleting the bytes of other copies, including after a restart.

**Reason:** a run deletes a bounded number of copies, so a copy that always fails would otherwise fill every run and leave the bytes of every copy behind it in place.

**Tests:** `compliance/blob-cleanup-faults.test.ts › are deleted by the runs that follow, each run taking one copy, including after a restart`.
