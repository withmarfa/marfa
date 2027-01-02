# The device

A device holds a working copy: a local store of one slice of one server, hydrated over HTTP, kept current from the event log and read locally, with a queue of the writes the server has not answered. `queue-and-verdicts.md` states the queue and the answer to every write, the `folder-` chapters state a folder, and the server's own chapters state what the server answers.

## The working copy

A slice is a type list, a tier, which is `library`, `feed` or `all`, and the edge types it holds whole. A slice may also hold a query, which is a folder's member states, its filter and the item it narrows beneath (`folder-setup/copy-holds-query`). A slice takes an item when the item's type is a type the slice names, or a type under one by name or by declared parent, at a tier the slice holds, and, where the slice has a query, the item is in one of the query's states or in the bin, the filter matches it and, where the query names an item to narrow beneath, the item is the named item or one reached from it along the `parent-of` edges the copy held, at any depth, at the last settle of its reach (`device/catch-up-beneath-leaves`), or the item is a conflicted copy (`queue-and-verdicts.md`) in one of the query's states or in the bin. A pin holds one item by id whatever the slice says of it.

### `device/slice-held`

A device MUST hold an item the item listing marks as listed that its slice takes.

**Tests:** `device/hydration.test.ts › asks the item listing for each declared type at the slice's tier, every state`, `device/folders-copy-shrink.test.ts › hydrates only the items its query shows, with those in the bin and its conflicted copies`, `device/working-copy.test.ts › holds the declared types and their subtrees and nothing else`, `› holds one tier and not the other`, `device/catch-up.test.ts › holds an item whose type was registered after the stream opened, in the slice through its parent`.

### `device/slice-type-outside`

Where an item is not pinned, a device MUST NOT hold it while its type is outside the slice.

**Tests:** `device/working-copy.test.ts › holds the declared types and their subtrees and nothing else`, `device/catch-up.test.ts › does not add an item that was never in the slice`.

### `device/slice-tier-outside`

Where an item is not pinned and its type is not a `system.*` type, a device MUST NOT hold it at a tier its slice does not hold.

**Tests:** `device/working-copy.test.ts › holds one tier and not the other`.

### `device/slice-query-outside`

Where a slice has a query, and an item of a type and a tier it takes is not pinned and no waiting write of the device's own names it as the write's item, its to item or an end of an edge it writes or carries, a device MUST NOT hold the item while the query does not take it.

**Reason:** a folder's copy then holds about as many items as the folder shows, not every item of its types. An item a waiting write names stays, as a pinned item stays, until the write is accepted, refused or withdrawn (a blocked or dead write still waits, to be released), so the person's write is shown and sent against the item it changes, and an edge the person draws keeps both its ends.

**Tests:** `device/folders-copy-shrink.test.ts › hydrates only the items its query shows, with those in the bin and its conflicted copies`, `› lets an item go when an event takes it out of the query, and holds one an event brings into it`, `› keeps an item a waiting write names when an event takes it out of the query`, `› keeps the to item of a waiting edge write when an event takes it out of the query`, `› keeps the to item of an answered edge write that another waiting write still names`, `› lets go of the to item of an edge write withdrawn after an event took it out of the query`, `› keeps the item an edge of a waiting create points to when an event takes it out of the query`, `› lets go of the item an edge of a create points to once the create is withdrawn`, `› hydrates only the item and everything beneath it, with its parent-of edges whole`.

### `device/slice-query-relative`

If a slice's query would hold a filter with a relative date (`search-and-filters/relative-form`), then a device MUST refuse to hydrate with it.

**Reason:** items would enter and leave the copy by time passing alone, with no event to bring them. A caller outside the device gives a slice its query only through a folder's settings (`folder-setup/copy-holds-query`), which a device refuses first (`folder-setup/search-refuse-unsupported`).

**Tests:** `device/folders.test.ts › refuses a query condition it does not implement`.

### `device/slice-query-bin`

Where a slice has a query, a device MUST hold an item of a type and a tier the slice takes that is in the bin and that the query's filter matches.

**Reason:** a person who puts a folder's file in the bin and restores it gets the same item back, across a hydration as well as a catch-up.

**Tests:** `device/folders-copy-shrink.test.ts › hydrates only the items its query shows, with those in the bin and its conflicted copies`.

### `device/slice-query-conflicted`

Where a slice has a query, a device MUST hold a conflicted copy of a type and a tier the slice takes that is in one of the query's states or in the bin, whether or not the query's filter matches it.

**Reason:** a conflicted copy is written beside the file it came from (`folder-sync/conflict-copy-file`), and carries the `conflicted-copy` tag rather than the tags the filter asks for.

**Tests:** `device/folders-copy-shrink.test.ts › hydrates only the items its query shows, with those in the bin and its conflicted copies`.

### `device/slice-edge-whole`

Where a slice names an edge type to hold whole, a device MUST hold every edge of that type the edge listing gives it, whichever of the edge's ends the copy holds.

**Reason:** a slice that holds no projects can still answer what lies beneath one when it holds `parent-of` whole.

**Tests:** `device/working-copy.test.ts › holds a named edge type whole, whichever end it holds`.

### `device/slice-edge-walk`

When a device hydrates an edge type held whole, a device MUST read the edge listing for that type until a page answers no `next_cursor`, past a page that is short or empty.

**Reason:** the oldest server a device works with can answer a page short of the edges the key cannot read (`edges/read-list-withheld`), so only the cursor says the listing is done.

**Tests:** `device/hydration.test.ts › walks every page of an edge type held whole`, `› walks past an empty edge page that still carries a cursor`, `device/fidelity.test.ts › matches the edge listing a hydration walks for a type held whole`.

### `device/pin-holds`

When a device pins an item, a device MUST hold the item whatever its slice says of it.

**Tests:** `device/catch-up.test.ts › keeps a pinned item outside the slice current`.

### `device/pin-reads-edges`

When a device pins an item, a device MUST read the item and the edges it draws before the pin returns.

**Tests:** `device/catch-up.test.ts › keeps the edges of a type held whole when it unpins an item`, `› keeps a pinned item outside the slice current`.

### `device/pin-again-reads`

When a device pins an item it holds pinned already, a device MUST read the item again.

**Tests:** `device/catch-up.test.ts › reads an item pinned already again, and says it was`.

### `device/pin-says-pinned`

When a device pins an item, a device MUST say whether the item was pinned already.

**Tests:** `device/catch-up.test.ts › reads an item pinned already again, and says it was`.

### `device/pin-not-hydrated`

While its copy does not hold the reach of a completed hydration, a device MUST refuse a pin `hydration_incomplete`, sending nothing.

**Tests:** `device/catch-up.test.ts › refuses a pin on a copy that has not completed a hydration, sending nothing`.

### `device/pin-absent`

If the server answers a pin's read that it holds no such item and its bin holds none either, then a device MUST refuse the pin `not_found`, unless the item is a create of this device's that the server has not answered.

**Tests:** `device/catch-up.test.ts › refuses to pin an item the server does not hold`, `› lets a held item go when neither the server nor its bin holds an item it pins`.

### `device/pin-absent-evicts`

If the server answers a pin's read that it holds no such item and its bin holds none either, then a device MUST let go an item of that id the copy holds, unless the item is a create of this device's that the server has not answered.

**Reason:** the read is certified under the copy's reach, so the server's answer is that the item is gone for this copy.

**Tests:** `device/catch-up.test.ts › lets a held item go when neither the server nor its bin holds an item it pins`.

### `device/pin-absent-unpinned`

If a device refuses a pin of an item it did not hold pinned, then a device MUST leave the item unpinned, and let go what events brought for the pin while it was read: the item, where its slice does not take it, and the edges the item draws, but those of a type its slice holds whole.

**Reason:** a pin left behind would have every hydration ask for an item the server does not hold.

**Tests:** `device/catch-up.test.ts › refuses to pin an item the server does not hold`, `device/bin-live.test.ts › refuses to pin an item in the bin, saying so`, `device/binding-late-answer.test.ts › holds no edge an event moved to an item whose pin then failed`, `› holds no item outside the slice an event brought while its pin was read and then failed`.

### `device/pin-own-create`

Where an item is a create of this device's that the server has not answered, a device MUST take a pin of it although the server answers that it holds no such item.

**Tests:** `device/catch-up.test.ts › pins an item of its own create the server does not hold yet, and moves the pin to the id the create is answered with`.

### `device/pin-follows-create`

When a pinned create is answered with the id of another item, a device MUST move the pin to that id.

**Tests:** `device/catch-up.test.ts › pins an item of its own create the server does not hold yet, and moves the pin to the id the create is answered with`.

### `device/pin-create-lasts`

When a device pins a create its slice does not take (`queue-and-verdicts/create-outside-pinned`), a device MUST keep the pin, on the id the create is answered with, until the caller takes it off, the server accepts a purge of the item (`device/purge-accepted`), the read after an answer to a write of the item finds no such item, in the server's bin or out of it, the read after a discard of the item's create finds no such item (`queue-and-verdicts/discard-unlanded-pin-read`), an event says the item was purged, or a folder that binds a file to the item lets the item go once no file or line of the folder needs it (`folder-documents/edge-pin-release`).

**Reason:** a device cannot tell when an app stops showing an item it created, so the pin ends only on the caller's word, on the server's word that the item is gone (`device/pin-refused-create` and `device/catch-up-purged-pin`), or with a folder that took the one pin as its own by binding a file to the item. A pin that a body's link (`device/body-pin`) or a folder's line (`folder-documents/edge-pin-held`) made on an item before a create was answered with that item becomes the create's, so the link's or the line's release leaves it. The pin moves with the item (`device/pin-follows-create` and `queue-and-verdicts/landed-pin-moves`) and outlasts every hydration (`device/pin-survives-hydration`), which reads it again (`device/hydrate-pins-batched`). A hydration keeps the pin of an item its read leaves out, such as one in the bin or one the key can no longer read (`device/pin-gone-kept`).

**Tests:** `device/pins-live.test.ts › keeps the pin of its own create outside its slice past the answer and the next hydration, until it is taken off`, `device/purge-live.test.ts › takes the item and its pin out once the server accepts, and the event after changes nothing`, `device/catch-up.test.ts › takes the pin off an item whose create was refused`, `› takes the pin off a purged item`, `device/folders-identity.test.ts › lets go of the pin of an item whose file's path another item takes`.

### `device/pin-refused-create`

When a certified read confirms that the server holds no item for a pinned create it refused, a device MUST let the item go with its pin.

**Tests:** `device/catch-up.test.ts › takes the pin off an item whose create was refused`, `› keeps the pin until a fresh read confirms absence after a create refusal`.

### `device/pin-refused-create-unread`

If the read that would confirm a refused create's absence fails, then a device MUST keep the pin.

**Tests:** `device/catch-up.test.ts › keeps the pin until a fresh read confirms absence after a create refusal`.

### `device/pin-waiting-write`

When a device pins an item that a write of its own still waits on, a device MUST show the waiting write over the item the pin reads.

**Tests:** `device/catch-up.test.ts › lays a waiting write over an item it pins`.

### `device/pin-survives-hydration`

When a device hydrates, a device MUST keep every pin it holds, the hydration that follows an expired copy included.

**Tests:** `device/catch-up.test.ts › keeps a pinned item outside the slice current`, `› keeps a pin across the hydration that follows an aged-out cursor`.

### `device/pin-read-on-hydration`

When a device hydrates, a device MUST hold each pinned item as the server answers it then, read by id where the slice does not bring it.

**Tests:** `device/catch-up.test.ts › keeps a pinned item outside the slice current`, `› keeps a pin across the hydration that follows an aged-out cursor`, `› reads a pinned folder item again at hydration when the bulk read asks for hidden items`, `device/pins-live.test.ts › holds a pinned folder item, and keeps a pin whose item went to the bin without an item`.

### `device/pin-gone-kept`

If the server leaves a pinned item out of a hydration's read, then a device MUST keep the pin and hold no item for it.

**Reason:** the server leaves out an item in the bin, or of a type the key can no longer read, as it leaves out one it does not hold (`items/bulk-get` and `items/bulk-get-omits`).

**Tests:** `device/catch-up.test.ts › keeps a pin the key can no longer read, and completes the hydration`, `device/pins-live.test.ts › holds a pinned folder item, and keeps a pin whose item went to the bin without an item`, `device/fidelity.test.ts › matches the refusals a device must not retry`.

### `device/pin-gone-completes`

If the server leaves a pinned item out of a hydration's read, then a device MUST complete the hydration.

**Reason:** an item the key can no longer read would otherwise stop every hydration of the copy.

**Tests:** `device/catch-up.test.ts › keeps a pin the key can no longer read, and completes the hydration`, `device/pins-live.test.ts › holds a pinned folder item, and keeps a pin whose item went to the bin without an item`.

### `device/unpin-says`

When a device takes a pin off, a device MUST say whether the item was pinned.

**Tests:** `device/catch-up.test.ts › says whether an item it unpins was pinned`.

### `device/unpin-lets-go`

When a device takes the pin off an item its slice does not take and no write of its own to the item waits, a device MUST let the item go.

**Tests:** `device/catch-up.test.ts › lets an unpinned item outside the slice go`.

### `device/unpin-edges`

When a device lets an unpinned item go, a device MUST let go the edges the item draws, but those of a type its slice holds whole.

**Reason:** an item an edge write of its own waits on is not let go at all (`device/unpin-waiting`), so the edge that write names stays with it; the eviction of an item that leaves the slice keeps such an edge too (`device/catch-up-leaving-edges`).

**Tests:** `device/catch-up.test.ts › keeps the edges of a type held whole when it unpins an item`, `› keeps the item and the edge a queued write names when it unpins the item the edge leaves from`.

### `device/unpin-waiting`

When a device takes the pin off an item its slice does not take while a write of its own to the item still waits, a device MUST keep the item.

**Tests:** `device/catch-up.test.ts › keeps an item it unpins while a write to it still waits, and lets it go once answered`, `› lets an unpinned item kept for a waiting write go at the next catch-up that touches it, keeping the write`.

### `device/unpin-answered`

When the write that kept an unpinned item its slice does not take is answered, a device MUST let the item go.

**Tests:** `device/catch-up.test.ts › keeps an item it unpins while a write to it still waits, and lets it go once answered`, `› lets an item it unpins go once a link that waits on it is answered`.

### `device/unpin-hydration`

When a device hydrates, a device MUST let go an item that is not pinned and that its slice does not take, whether or not a write of its own to the item still waits, and keep the write queued.

**Tests:** `device/catch-up.test.ts › lets an unpinned item kept for a waiting write go at the next hydration, keeping the write`.

### `device/origin-refused`

Where a copy records an origin, if a device is asked to reach another origin by scheme, host, port or path prefix and the copy names no instance or the anonymous root names another instance, then a device MUST refuse `wrong_server` before sending any request other than the anonymous identity read.

**Tests:** `device/working-copy.test.ts › opens offline at a new origin and refuses another instance before sending credentials`, `› confirms a changed path prefix anonymously and refuses another instance there`, `device/local-refusals.test.ts › refuses a write to a store bound to another server`.

### `device/origin-opens-offline`

When a device opens a working copy at another origin, a device MUST open the copy without contacting or confirming that origin.

**Tests:** `device/working-copy.test.ts › opens offline at a new origin and refuses another instance before sending credentials`, `› follows the same instance to a new origin without replacing its copy or queue`.

### `device/origin-confirm-before-send`

While a copy records another origin, a device MUST send no credentials, credential renewal, reads or writes to the offered origin except an anonymous `GET /` until that root confirms the copy's recorded instance identity.

**Tests:** `device/working-copy.test.ts › opens offline at a new origin and refuses another instance before sending credentials`, `› follows the same instance to a new origin without replacing its copy or queue`, `› confirms a changed path prefix anonymously and refuses another instance there`, `device/credential-locks.test.ts › defers working-copy token renewal until the new origin confirms its identity`, `› renews an expired stored token before folder binding completes`.

### `device/origin-confirm-recorded`

While a device holds a copy as its writer, when the anonymous root at another origin confirms the copy's recorded instance identity, a device MUST record that origin before sending any other request there.

**Tests:** `device/working-copy.test.ts › follows the same instance to a new origin without replacing its copy or queue`.

### `device/origin-confirm-reader-sends`

While a device holds a copy as a reading handle, when the anonymous root at another origin confirms the copy's recorded instance identity, a device MUST send the call's requests to that origin.

**Reason:** a reader that is refused at a moved origin cannot read from its own instance until the writer has moved.

**Tests:** `device/working-copy.test.ts › lets a reading handle send to a moved origin of its own instance without recording it`.

### `device/origin-confirm-reader-records-nothing`

While a device holds a copy as a reading handle, when the anonymous root at another origin confirms the copy's recorded instance identity, a device MUST NOT record that origin.

**Reason:** only the writer changes the store (`device/reader-writes-nothing`), and the writer records the origin on its own next request there.

**Tests:** `device/working-copy.test.ts › lets a reading handle send to a moved origin of its own instance without recording it`.

### `device/origin-unconfirmed-keeps-copy`

When an anonymous identity read at an offered origin fails, a device MUST leave the copy and its queued writes as they were.

**Tests:** `device/working-copy.test.ts › keeps the copy and queue when a new origin cannot confirm its identity`.

### `device/origin-refused-names`

When a device refuses `wrong_server`, a device MUST name the origin the copy belongs to and the origin it was offered.

**Tests:** `device/working-copy.test.ts › opens offline at a new origin and refuses another instance before sending credentials`, `› confirms a changed path prefix anonymously and refuses another instance there`.

### `device/origin-refused-sends-nothing`

When a device refuses `wrong_server`, a device MUST leave the copy and its queued writes as they were.

**Tests:** `device/local-refusals.test.ts › refuses a write to a store bound to another server`, `device/working-copy.test.ts › confirms a changed path prefix anonymously and refuses another instance there`.

### `device/origin-key-free`

When a device opens a store at the origin it is bound to under another key, a device MUST use the store and send its requests under that key.

**Reason:** the key is no part of the copy's identity, so a rotated key does not strand a copy.

**Tests:** `device/working-copy.test.ts › opens a store under another key at the origin it is bound to`.

### `device/key-not-stored`

A device MUST NOT write its key to the store.

**Tests:** `device/working-copy.test.ts › keeps the key out of the store`.

### `device/instance-marker`

If a catch-up's stream names an instance other than the one the copy was hydrated from, then a device MUST expire the copy.

**Reason:** a larger cursor in another instance's log is not progress in this one.

**Tests:** `device/catch-up.test.ts › hydrates again when another instance answers at the same address`.

### `device/instance-follow`

If the server's root names an instance other than the one the copy was hydrated from when a device opens a held stream, then a device MUST expire the copy.

**Tests:** `device/catch-up.test.ts › hydrates again when another instance answers at the same address`.

### `device/instance-follow-marker`

If a held stream names an instance other than the one the copy was hydrated from, then a device MUST expire the copy.

**Tests:** `device/catch-up.test.ts › expires the copy when a held stream's marker names another instance`.

### `device/instance-drain-expires`

If the server's root names an instance other than the one the copy was hydrated from when a drain is about to send, then a device MUST expire the copy.

**Tests:** `device/queue.test.ts › sends nothing to another instance at the same address, keeping the queue`.

### `device/instance-drain-sends-nothing`

If the server's root names an instance other than the one the copy was hydrated from when a drain is about to send, then a device MUST send no write.

**Tests:** `device/queue.test.ts › sends nothing to another instance at the same address, keeping the queue`.

### `device/instance-unconfirmed`

If the server's root answers a failure that clears on its own when a drain is about to send, then a device MUST end the pass with no write sent.

**Reason:** a restart is when another instance appears, so a server that cannot say which instance it is cannot be sent a write.

**Tests:** `device/queue.test.ts › sends nothing while the server cannot say which instance it is`.

### `device/instance-unconfirmed-says`

If a drain's pass ends because the server could not say which instance it is, then a device MUST say so in the drain's report.

**Tests:** `device/queue.test.ts › sends nothing while the server cannot say which instance it is`.

### `device/instance-unconfirmed-uncounted`

If a drain's pass ends because the server could not say which instance it is, then a device MUST count nothing against any write.

**Tests:** `device/queue.test.ts › sends nothing while the server cannot say which instance it is`.

### `device/instance-unconfirmed-settings`

If the server's root answers a failure that clears on its own when a folder's settings edit is about to be sent, then a device MUST send nothing.

**Tests:** `device/folders.test.ts › sends no settings edit while the server cannot say which instance it is`.

### `device/instance-named-one-write`

Where a copy names the instance it was hydrated from, a device MUST name that instance in `X-Marfa-Instance-Id` on each purge, change to a folder's settings and folder status report it sends.

**Reason:** another instance can take the address after the copy is hydrated. Naming the instance lets the server refuse the write where it lands (`instance/write-names-other`).

**Tests:** `device/purge.test.ts › names it, and expires the copy where another instance refuses the purge`, `device/folder-settings.test.ts › names it, and expires the copy where another instance refuses the change`, `device/folder-health.test.ts › names the copy's instance on each status report`.

### `device/instance-changed-one-write`

If the server answers a purge or a change to a folder's settings `409 instance_changed`, then a device MUST end the call `copy_expired` with the reason `instance_changed`, expiring the copy.

**Tests:** `device/purge.test.ts › names it, and expires the copy where another instance refuses the purge`, `device/folder-settings.test.ts › names it, and expires the copy where another instance refuses the change`.

### `device/instance-changed-holds-report`

While a folder's copy is expired, a device MUST send no status report for the folder, sending the report it holds once the copy is hydrated again.

**Reason:** an expired copy may follow an instance that is no longer at the address (`queue-and-verdicts/instance-changed-sends-nothing`).

**Tests:** `device/folder-health.test.ts › sends no status report after another instance refuses a write, and sends it once the copy is built again`.

### `device/queue-other-instance-held`

When a device hydrates a copy, a device MUST give every queued write still waiting, but one blocked `record_unread`, that was made for an instance other than the one it hydrates from, or for an instance it cannot tell, the verdict `blocked` with the reason `instance_changed`.

**Reason:** each write was made against items the other instance held, and the instance now at the address may never have held them. Held, nothing is sent to a server the person did not make it for; a caller releases a write to send it to the instance now there, or withdraws it. A write keeps the instance it was made for, so a store set aside and made again still knows it (`device/set-aside-carries`). A write made while the copy was built from no instance is made for the one its next hydration builds it from, unless it was made to reach another origin (`device/queue-other-origin-held`). A write blocked `record_unread` is already held until a person releases it, and keeps the reason that says what it would go without (`device/set-aside-record-unread-kept`); its release holds it `instance_changed` first (`device/record-unread-instance-changed`).

**Tests:** `device/queue.test.ts › holds the writes queued against another instance once hydrated from the one now there, sending none until released`, `device/classification.test.ts › reports one of the nine blocked reasons and no other`, `device/damaged-store.test.ts › holds a carried write from a store that did not say which instance it was built from when the new store is hydrated from another instance`.

### `device/queue-other-origin-held`

When a device hydrates a copy that names no instance, a device MUST give every queued write still waiting, but one blocked `record_unread`, that was made while the device was opened to reach another origin than the one it hydrates from, the verdict `blocked` with the reason `instance_changed`.

**Reason:** a write made before the copy was built from any instance was made for the server the device was opened to reach, and a person who signs out of one server and into another before the copy is built has not made that write for the second. Held, it is not sent to the instance at the new origin; a caller releases it to send it there, or withdraws it. A write made while the device was opened with no server names no origin, so it goes to the instance the next hydration builds the copy from. A write blocked `record_unread` keeps that reason, and its release holds it `instance_changed` first (`device/record-unread-instance-changed`).

**Tests:** `device/binding-origin-held.test.ts › holds a write made before any hydration for another origin once the copy is first built from the one it now reaches`.

### `device/writer-origin-unrecorded`

If a device opens a store as the writer to reach an origin and cannot record that origin, then a device MUST fail that open, accepting no queue insert on it.

**Reason:** a write queued before the copy names an instance is kept for the origin the writer was opened to reach (`device/queue-other-origin-held`). One queued with no origin is given to the instance the next hydration builds the copy from, which is what an open that continued without a recorded origin would do.

**Tests:** `device/writer-origin-unrecorded.test.ts › refuses to open as the writer when it cannot record the origin, and accepts no queued write on that open`.

### `device/late-answer`

If an answer to a request made under a copy arrives after a hydration has begun replacing that copy, then a device MUST NOT let the answer expire or change the new copy.

**Tests:** `device/binding-late-answer.test.ts › lets a late answer neither expire nor change a copy a hydration has begun to replace since the request was made`.

### `device/proof-lost`

While no hydration has started and not completed, and its copy holds a slice and no valid cursor, reach or instance, a device MUST refuse a local read `hydration_incomplete`, through a reading handle as through the writer, unless its copy is stale (`device/stale-kept`).

**Tests:** `device/reach.test.ts › refuses reads of a stored copy that lost its instance, through a reader as through the writer`.

### `device/one-writer`

While another process holds the writer role for a store, a device MUST NOT take the writer role for the store, whether it opens the store by the same path or through a symbolic link to it.

**Reason:** two writers of one store would each queue into it without seeing the other's items, and one could remove the store from under the other. A symbolic link to a store names the same store.

**Tests:** `device/working-copy.test.ts › gives a second opener a reading handle that refuses writes`.

### `device/store-identity-link`

When a device opens a store through a symbolic link, a device MUST keep the store's fetched bytes and the bytes of its queued uploads in the folder named for the file the link leads to.

**Reason:** every name that reaches a store reaches one queue, so an upload queued through one name and looked for through another would be refused as lost while its bytes sit beside the link.

**Tests:** `device/working-copy.test.ts › sends an upload queued through a symbolic link when drained through the store, and the reverse`.

### `device/store-locks-files`

If a device is asked to open a store on a file system that does not lock files, then a device MUST refuse it `invalid` before it makes any file there.

**Reason:** a file system that accepts a lock without holding it lets two processes both take the writer role (`device/one-writer`).

**Tests:** `device/working-copy.test.ts › refuses a store on a file system that does not lock files before it makes any file`.

### `device/store-keeps-wal`

If a device opens, as the writer, a store kept on disk that cannot be put in write-ahead mode, then a device MUST refuse it `store`.

**Reason:** readers rely on write-ahead mode to read a store while the writer writes it, and SQLite keeps the old mode without an error where write-ahead mode cannot be had.

**Tests:** `device/working-copy.test.ts › refuses a store that cannot be kept in write-ahead mode`.

### `device/reading-handle-reads`

While another process holds the writer role for a store it opens, a device MUST answer reads from the store.

**Tests:** `device/working-copy.test.ts › gives a second opener a reading handle that refuses writes`.

### `device/reading-handle-refuses`

While a device holds a reading handle, a device MUST refuse every write `reading_handle`, a hydration, a catch-up and a held stream included.

**Reason:** two writers of one file would each queue into it and neither would see the other's items.

**Tests:** `device/working-copy.test.ts › gives a second opener a reading handle that refuses writes`, `device/local-refusals.test.ts › refuses a hydration, a catch-up and a follow from a reading handle`, `device/folders-watch-every.test.ts › leaves a folder's store untouched while another process holds its folder, and takes the folder up once it is let go`.

### `device/reading-handle-queues-nothing`

While a device holds a reading handle, a device MUST queue nothing.

**Tests:** `device/local-refusals.test.ts › refuses a write from a reading handle`.

### `device/reading-handle-writes-nothing`

While a device holds a reading handle, a device MUST NOT change the store's file or the content of an existing log, including when it closes after the writer.

**Reason:** SQLite can checkpoint and remove the writer's log when a writable connection closes last. To read a store in write-ahead mode, SQLite may create an empty log and populate its shared-memory index.

**Tests:** `device/binding-reading-handle-writes-nothing.test.ts › changes the store or its log when the last connection can write`, `› leaves the store and its log as the writer left them when it closes after the writer`.

### `device/read-partial-answers`

While a hydration that is not a refill (`device/refill-in-place`) has started and not completed, whether it still runs or was interrupted, a device MUST answer a local listing or search from the items its copy holds, through a reading handle as through the writer.

**Reason:** an app shows what has arrived while the rest of a large slice is read, and an interrupted hydration does not leave it with nothing to show.

**Tests:** `device/working-copy.test.ts › answers a listing and a search part way through a hydration from the items it holds, saying the answer is partial`, `device/hydration.test.ts › reads only the pages it had not reached, and holds the copy a whole hydration does`.

### `device/read-partial-says`

While a hydration that is not a refill has started and not completed, a device MUST mark each local listing and search it answers `partial`, through a reading handle as through the writer.

**Reason:** what such a copy holds is a piece of a copy, and an answer from it that did not say so would read as the whole.

**Tests:** `device/working-copy.test.ts › answers a listing and a search part way through a hydration from the items it holds, saying the answer is partial`, `› reports an interrupted re-hydration as in progress, not as a copy that aged out`, `device/hydration.test.ts › reads only the pages it had not reached, and holds the copy a whole hydration does`, `› does not complete a hydration whose replay sends no live marker`, `device/stop.test.ts › ends it between pages, leaving a copy marked partial and a queue that is as it was`.

### `device/read-complete-says`

While its copy is complete or has never hydrated, a device MUST mark each local listing and search it answers `complete`.

**Tests:** `device/working-copy.test.ts › answers a listing and a search part way through a hydration from the items it holds, saying the answer is partial`, `› answers a read before any hydration from what the copy holds`, `device/stop.test.ts › ends it between pages, leaving a copy marked partial and a queue that is as it was`.

### `device/read-partial-held-item`

While a hydration that is not a refill has started and not completed, a device MUST answer a local read by id of an item its copy holds.

**Tests:** `device/working-copy.test.ts › answers a read by id of an item it holds part way through a hydration, and refuses one it does not hold yet`.

### `device/read-partial-unheld-refused`

While a hydration that is not a refill has started and not completed, if a local read by id names an item its copy does not hold, then a device MUST refuse the read `hydration_incomplete`.

**Reason:** the item may be one still to arrive, and `not_held` would tell the caller it is outside the slice.

**Tests:** `device/working-copy.test.ts › answers a read by id of an item it holds part way through a hydration, and refuses one it does not hold yet`.

### `device/read-partial-edges-refused`

While a hydration has started and not completed, or its copy is stale, a device MUST refuse a local read of edges, conflicted copies or body links `hydration_incomplete`.

**Reason:** each of these reads joins items that may arrive on different pages, and none of their answers can say which part is missing or out of date.

**Tests:** `device/working-copy.test.ts › refuses a read of edges part way through a hydration, and answers it once the copy is whole`, `device/refill.test.ts › fills again in place, changing, adding and sweeping items`, `device/batch-reads.test.ts › refuses a read of edges by id part way through a hydration`.

### `device/stale-kept`

When a device expires a copy that is complete, or one a refill is filling, because the event log no longer holds its cursor (`events/catchup-too-old`), a device MUST keep the copy's items and edges, and the instance and reach it was built under, as a stale copy until a hydration completes, through an interrupted refill (`device/refill-in-place`) included.

**Reason:** the items are what the server held when the copy stopped following it, under the same instance and reach, so the person keeps them in reach while the copy is filled again.

**Tests:** `device/catch-up.test.ts › answers reads marked stale after the cursor ages out, until a hydration fills it in place`, `device/refill.test.ts › answers stale through an interrupted refill, sweeping nothing, and carries on in place`.

### `device/stale-ends-elsewhere`

When a hydration of a stale copy reads an instance or a reach other than the one the copy was built under, a device MUST end the stale copy before it reads a listing page, so that the copy is no longer stale whether or not that hydration completes.

**Reason:** the items were read under what the server held for another instance or a wider reach, so answering them stale would show the person items the server no longer lets the credential read.

**Tests:** `device/refill.test.ts › ends the stale copy when its refill reads another instance`.

### `device/stale-ends-refused`

When a hydration of a stale copy is refused because the credential has ended or the reach has changed before it reads a listing page, a device MUST end the stale copy.

**Reason:** the server no longer lets the credential read what it read when the copy was built, so answering its items stale would show the person items they may no longer be allowed to read. A refusal that says nothing of the credential or the reach, such as the server being unavailable, leaves the copy stale.

**Tests:** `device/refill.test.ts › ends the stale copy when the server refuses the credential or the reach before the refill reads a page`.

### `device/read-stale-answers`

While its copy is stale, a device MUST answer a local listing, search or read by id from the items its copy holds.

**Reason:** an app keeps showing the person their data while the copy is filled again, rather than nothing until a hydration of a large slice completes.

**Tests:** `device/catch-up.test.ts › answers reads marked stale after the cursor ages out, until a hydration fills it in place`, `device/refill.test.ts › answers stale through an interrupted refill, sweeping nothing, and carries on in place`.

### `device/read-stale-says`

While its copy is stale, a device MUST mark each local listing and search it answers `stale`.

**Reason:** an item may have changed or gone on the server since the copy stopped following it, and an answer that did not say so would read as current.

**Tests:** `device/catch-up.test.ts › answers reads marked stale after the cursor ages out, until a hydration fills it in place`, `device/refill.test.ts › fills again in place, changing, adding and sweeping items`, `› answers stale through an interrupted refill, sweeping nothing, and carries on in place`.

### `device/read-refused-expired`

While its copy is expired and not stale, a device MUST refuse a local read `hydration_incomplete`.

**Reason:** such a copy was built under another instance or a reach it can no longer prove, so it may hold items the server never held or that the key can no longer read.

**Tests:** `device/refill.test.ts › refuses reads and clears before it fills again`.

### `device/write-queued-incomplete`

While a hydration has started and not completed, or its copy is stale, a device MUST queue a local create, a file added as an item of its own or attached to an item its copy holds with its upload and the edge that attaches it, and a local write to an item its copy holds, against the version its copy holds.

**Reason:** the person's work is not lost to a hydration they did not ask for, and a write sent later against the version it was made from lets the server judge it against any change it never saw.

**Tests:** `device/working-copy.test.ts › takes writes to new items only after an interrupted hydration, and sends none`, `› reports complete for a copy whose cursor aged out until a catch-up learns it, asking nothing to report`, `device/refill.test.ts › queues writes while it refills, sends none, and lays a newer page under them`, `› takes writes to the items it holds and new ones, sending none until it is whole`, `› takes files added alone or attached to an item it holds, sending none until it is whole`.

### `device/write-refused-unheld`

While a hydration has started and not completed, or its copy is stale, if a local write other than a restore, or a file attached to an item, names an item its copy does not hold, then a device MUST refuse the write `hydration_incomplete`.

**Reason:** a write takes its base version from the item the copy holds, and the item may be one a page still to arrive brings. A restore names no version, so it is queued by the item's id (`queue-and-verdicts/restore-by-id`).

**Tests:** `device/working-copy.test.ts › takes writes to new items only after an interrupted hydration, and sends none`, `device/refill.test.ts › takes writes to the items it holds and new ones, sending none until it is whole`, `› takes files added alone or attached to an item it holds, sending none until it is whole`, `› queues a restore of an item it does not hold part way through a first fill, sending it once the copy is whole`, `› queues a restore of an item it does not hold while the copy is stale, sending it once the copy is whole`.

### `device/write-edge-refused-incomplete`

While a hydration has started and not completed, or its copy is stale, a device MUST refuse a local create, edit, move or delete of an edge `hydration_incomplete`, queueing nothing.

**Reason:** a page still to arrive can bring the server's edge, or an edge between the same two items, beneath a queued edge write, so the copy would show the write undone or doubled while the queue still sends it. A copy that is not whole already refuses edge reads (`device/read-partial-edges-refused`). The edge that attaches a file to an item the copy holds is queued with the file (`device/write-queued-incomplete`), since its from item is a new item no page can bring.

**Tests:** `device/refill.test.ts › refuses an edge write while the copy is stale, queueing nothing, and takes it once the copy is whole`, `› refuses an edge write part way through a first fill`.

### `device/write-refused-expired`

While its copy is expired and not stale, a device MUST refuse a local write other than a restore `hydration_incomplete`.

**Reason:** the version a write would take is one read from a log the server no longer continues. A restore names no version, so it is queued by the item's id (`queue-and-verdicts/restore-expired-by-id`).

**Tests:** `device/refill.test.ts › refuses reads and clears before it fills again`, `› queues a restore by id while the copy is expired, of an item it holds or not, and sends it once the copy is whole`.

### `device/write-laid-over-page`

When a hydration brings an item a queued write names, a device MUST lay the write over the item it brings, keeping the version the write was queued against.

**Tests:** `device/refill.test.ts › queues writes while it refills, sends none, and lays a newer page under them`, `› takes writes to the items it holds and new ones, sending none until it is whole`.

### `device/read-after-hydration`

When a hydration completes, a device MUST answer local reads again.

**Tests:** `device/catch-up.test.ts › answers reads marked stale after the cursor ages out, until a hydration fills it in place`, `device/hydration.test.ts › reads only the pages it had not reached, and holds the copy a whole hydration does`.

### `device/read-never-hydrated`

While its copy has never hydrated, a device MUST answer a local read from what the copy holds.

**Tests:** `device/working-copy.test.ts › answers a read before any hydration from what the copy holds`.

### `device/report-fields`

A device MUST report its state as the origin it is bound to, the instance it was hydrated from, its slice's types and tier, the edge types it holds whole, its slice's query where it has one, the items it holds pinned, its cursor, how many items and edges it holds, the version of the catalog it holds, when it last synced (`device/synced-at-hydration`) and its hydration, with the items expected under `device/report-items-expected` and the items listed under `device/report-items-listed`.

**Tests:** `device/working-copy.test.ts › reports its slice, cursor and hydration state before it has hydrated`, `› holds a named edge type whole, whichever end it holds`, `device/catch-up.test.ts › keeps a pinned item outside the slice current`, `› answers reads marked stale after the cursor ages out, until a hydration fills it in place`, `device/queue.test.ts › sends nothing to another instance at the same address, keeping the queue`, `device/catalog.test.ts › moves the catalog version when a catch-up reads a changed catalog, and only then`, `device/synced-at.test.ts › reports no synced_at on a new store, and the time a hydration completed once one has, across a reopen`, `device/folders-copy-shrink.test.ts › hydrates only the items its query shows, with those in the bin and its conflicted copies`.

### `device/report-before-hydration`

A device MUST answer its state report before it has hydrated.

**Reason:** the report is how a caller learns that a hydration is owed.

**Tests:** `device/working-copy.test.ts › reports its slice, cursor and hydration state before it has hydrated`.

### `device/report-no-request`

When a device reports its state, a device MUST send nothing to the server.

**Reason:** `stale` and `expired` are the record of an answer rather than a reading of the log, so a copy whose cursor aged out reports `complete` until a catch-up or a held stream learns it.

**Tests:** `device/working-copy.test.ts › reports complete for a copy whose cursor aged out until a catch-up learns it, asking nothing to report`.

### `device/report-never`

While no hydration has started and none has declared a slice, a device MUST report its hydration as `never`.

**Tests:** `device/working-copy.test.ts › reports its slice, cursor and hydration state before it has hydrated`, `device/save-before-sync.test.ts › saves a note against the types Marfa ships, shows it to a read, and queues it`.

### `device/report-in-progress`

While a hydration that is not a refill (`device/refill-in-place`) has started and not completed, whether it still runs or was interrupted, a device MUST report its hydration as `in_progress`.

**Tests:** `device/working-copy.test.ts › reports an interrupted re-hydration as in progress, not as a copy that aged out`, `device/refill.test.ts › ends the stale copy when its refill reads another instance`.

### `device/report-stale`

While its copy is stale (`device/stale-kept`), whether or not a refill has started, a device MUST report its hydration as `stale`.

**Reason:** a caller tells the person their items may be out of date and offers to fill the copy again, which `in_progress` and `expired` would not let it do.

**Tests:** `device/catch-up.test.ts › answers reads marked stale after the cursor ages out, until a hydration fills it in place`, `› keeps a pin across the hydration that follows an aged-out cursor`, `device/working-copy.test.ts › reports complete for a copy whose cursor aged out until a catch-up learns it, asking nothing to report`, `device/refill.test.ts › answers stale through an interrupted refill, sweeping nothing, and carries on in place`, `› ends the stale copy when its refill reads another instance`.

### `device/report-items-expected`

Where the server counted the items its slice's listings answer when a hydration started, while that hydration has not completed, a device MUST report the count as `items_expected`.

**Reason:** a caller shows how far a long hydration has come by setting `items_listed` against it. `items` is not that figure: it also counts the items the copy holds pinned outside the slice and the creates still waiting, so set against the count it can pass the whole.

**Tests:** `device/working-copy.test.ts › reports the items it holds and the items the server counted while a hydration fills the copy`, `device/folders-copy-shrink.test.ts › hydrates only the items its query shows, with those in the bin and its conflicted copies`.

### `device/report-items-listed`

While a hydration has started and not completed, a device MUST report as `items_listed` how many items the listings of that hydration have brought to the copy.

**Reason:** it counts what `items_expected` counts, the items the slice's listings answer, so the two set against each other say how far the hydration has come.

**Tests:** `device/working-copy.test.ts › reports the items it holds and the items the server counted while a hydration fills the copy`, `› reports the items its listings brought apart from a write still waiting while a hydration fills the copy`.

### `device/report-items-listed-absent`

If no hydration has started and not completed, then a device MUST leave `items_listed` out of its state report.

**Reason:** a count from a finished hydration says nothing about the copy now.

**Tests:** `device/working-copy.test.ts › reports the items it holds and the items the server counted while a hydration fills the copy`.

### `device/report-items-expected-absent`

If no hydration has started and not completed, or the server did not count the items of its slice when the one under way started, then a device MUST leave `items_expected` out of its state report.

**Reason:** a count the server did not give is not zero, and one from a finished hydration says nothing about the copy now.

**Tests:** `device/working-copy.test.ts › leaves the expected count out of its report where the server did not count the slice`, `› reports the items it holds and the items the server counted while a hydration fills the copy`.

### `device/report-complete`

While its copy holds its slice, a cursor, the reach and the instance it was hydrated under, a device MUST report its hydration as `complete`.

**Tests:** `device/hydration.test.ts › refuses a type name outside the grammar, or one the server does not hold, keeping the copy it had`, `device/reach.test.ts › keeps a certified offline copy after an uncertified %i`, `device/working-copy.test.ts › reports complete for a copy whose cursor aged out until a catch-up learns it, asking nothing to report`.

### `device/report-expired`

While no hydration is under way and its copy holds a slice and no valid cursor, reach or instance, and is not stale (`device/stale-kept`), a device MUST report its hydration as `expired`.

**Reason:** `expired` and `never` are the two a caller must not confuse: the first is a copy owed a hydration, whose reads are refused, and the second is a copy that holds only what this device wrote.

**Tests:** `device/queue.test.ts › sends nothing to another instance at the same address, keeping the queue`, `device/reach.test.ts › reports a hydration that ended on an invalid page as expired, not in progress`, `› refuses reads of a stored copy that lost its instance, through a reader as through the writer`.

### `device/synced-at-never`

While its store has completed no pull from the server since it was made, a device MUST report `synced_at` as null.

**Tests:** `device/synced-at.test.ts › reports no synced_at on a new store, and the time a hydration completed once one has, across a reopen`, `device/binding-synced-at.test.ts › tells no syncedAt before a hydration, an RFC 3339 UTC time once one completes, and the same time after the store is opened again`.

### `device/synced-at-hydration`

When a hydration completes, a device MUST report as `synced_at` the time its own clock gave then, as an RFC 3339 timestamp in UTC.

**Reason:** an app shows `synced_at` as how current the copy is, such as "updated 5 minutes ago" or "offline since 10:42".

**Tests:** `device/synced-at.test.ts › reports no synced_at on a new store, and the time a hydration completed once one has, across a reopen`, `device/refill.test.ts › keeps synced_at through an interrupted refill in place, and moves it when the refill completes`, `device/binding-synced-at.test.ts › tells no syncedAt before a hydration, an RFC 3339 UTC time once one completes, and the same time after the store is opened again`.

### `device/synced-at-catch-up`

When a catch-up completes, a device MUST report as `synced_at` the time its own clock gave then.

**Tests:** `device/synced-at.test.ts › moves synced_at when a catch-up completes`, `› keeps synced_at when a catch-up fails, and moves it on the next that completes`, `› keeps synced_at when the server refuses the credential a catch-up sends`.

### `device/synced-at-follow`

While a follow it runs is at the head of the event log, when the follow reads a frame from the server, a device MUST report as `synced_at` a time its own clock gave at most 30 seconds before it read that frame.

**Reason:** a busy stream would otherwise cost a store write for every event, and a time at most 30 seconds old still reads as current to a person.

**Tests:** `device/synced-at.test.ts › moves synced_at when a follow reaches the head of the log`, `device/binding-synced-at.test.ts › tells a time its clock gave within the last thirty seconds each time a follow at the head reads a frame`.

### `device/synced-at-failed-pull`

If a hydration, a catch-up or a follow fails, is refused, makes the copy stale or ends before it reaches the head of the event log, then a device MUST NOT change `synced_at`, even where the pull applied events before it ended.

**Reason:** a time moved by a pull that did not finish tells a person their items are current when they are not.

**Tests:** `device/synced-at.test.ts › keeps synced_at when a catch-up fails, and moves it on the next that completes`, `› keeps synced_at when the server refuses the credential a catch-up sends`, `› keeps synced_at when a catch-up ends part way, though it applied what came before`, `› keeps synced_at when the copy goes stale`, `› keeps synced_at through a follow that applies events but never reaches the head`, `device/refill.test.ts › keeps synced_at through an interrupted refill in place, and moves it when the refill completes`.

### `device/synced-at-refill`

While a hydration fills a stale copy in place and has not completed, a device MUST report the `synced_at` it reported before that hydration began.

**Reason:** the copy still holds the items the last completed pull brought, marked stale, so that pull's time still describes them.

**Tests:** `device/refill.test.ts › keeps synced_at through an interrupted refill in place, and moves it when the refill completes`.

### `device/synced-at-drain`

When a drain sends the queue to the server, a device MUST NOT change `synced_at`.

**Reason:** a drain sends writes and pulls nothing, so the items it did not write are as current as before.

**Tests:** `device/synced-at.test.ts › keeps synced_at through a drain`.

### `device/synced-at-reopen`

When its store is opened again, a device MUST report the `synced_at` it reported before the store was closed.

**Tests:** `device/synced-at.test.ts › reports no synced_at on a new store, and the time a hydration completed once one has, across a reopen`, `device/binding-synced-at.test.ts › tells no syncedAt before a hydration, an RFC 3339 UTC time once one completes, and the same time after the store is opened again`.

### `device/synced-at-emptied`

When a hydration empties the copy before it fills it, a device MUST report `synced_at` as null until a pull completes.

**Reason:** the items the last pull brought are gone, so its time describes nothing the copy holds.

**Tests:** `device/synced-at.test.ts › removes synced_at when a hydration clears the copy`.

## Hydration

A hydration reads the server's copy stream and listings under one certified reach (`reach.md`) and replaces the copy with what they hold.

### `device/hydrate-empty-refused`

If a hydration declares no type, then a device MUST refuse it `invalid` before it reads anything.

**Tests:** `device/hydration.test.ts › refuses an empty type list before reading anything`.

### `device/hydrate-every-type-not-beside-types`

If a hydration declares `*` beside a type that is not a hidden type (`items/hidden-types`), then a device MUST refuse it `invalid` before it reads anything.

**Reason:** `*` is every type but the hidden ones, so a type beside it that is not a hidden type is one the caller either meant to name instead of `*` or already holds, and the slice a caller means is not clear. A hidden type beside it adds the items `*` leaves out (`device/hydrate-every-type-beside-system`).

**Tests:** `device/hydrate-every-type.test.ts › refuses the star beside a visible type before any request, and takes it said twice`.

### `device/hydrate-grammar`

If a hydration declares a type name outside the type grammar (`types/id-grammar` and `types/id-reserved-scope-root`), or a wildcard whose root is not lowercase dotted segments, then a device MUST refuse it `invalid`, naming it, before it reads anything.

**Tests:** `device/hydration.test.ts › refuses a type name outside the grammar, or one the server does not hold, keeping the copy it had`, `› refuses a wildcard whose root breaks the grammar before reading anything, and takes one that names nothing`.

### `device/hydrate-wildcard-empty`

When a hydration declares a wildcard that names no type the catalog holds, a device MUST take it as declared.

**Tests:** `device/hydration.test.ts › refuses a wildcard whose root breaks the grammar before reading anything, and takes one that names nothing`.

### `device/hydrate-unheld-type`

While the reach is the one the copy was hydrated under, if a hydration declares a type the catalog it read does not hold, then a device MUST refuse it `unknown_type`, naming the type, before it clears the copy.

**Reason:** the listing refuses such a type only once the copy is gone, and a mistyped name would leave the device with no copy at all.

**Tests:** `device/hydration.test.ts › refuses a type name outside the grammar, or one the server does not hold, keeping the copy it had`.

### `device/hydrate-unheld-edge-type`

While the reach is the one the copy was hydrated under, if a hydration names an edge type to hold whole that the edge type catalog does not hold, then a device MUST refuse it `unknown_type`, naming the edge type, before it clears the copy.

**Tests:** `device/hydration.test.ts › refuses a type name outside the grammar, or one the server does not hold, keeping the copy it had`.

### `device/hydrate-unreadable-type`

While the reach is the one the copy was hydrated under, if a hydration declares a type that the key reads neither itself nor any type under it, then a device MUST refuse it `forbidden`, naming the type, before it clears the copy or changes its queue.

**Reason:** the listing refuses such a type `403 type_not_permitted` (`search-and-filters/type-unreadable`) only once the copy is gone.

**Tests:** `device/hydration.test.ts › refuses a type the key cannot read, naming it, before anything is cleared`.

### `device/hydrate-readable-descendant`

Where the key reads a type under a declared type, by name or by declared parent, a device MUST hydrate the declared type although the key does not read it.

**Reason:** the listing serves a type's readable descendants (`search-and-filters/type-descendant-readable`).

**Tests:** `device/hydration.test.ts › hydrates a type whose descendant alone the key reads, by name or by declared parent`.

### `device/hydrate-unreadable-non-key`

Where the credential is not a key, if the item listing refuses a declared type `403 type_not_permitted`, then a device MUST refuse the hydration `forbidden`, naming the type, before it clears the copy.

**Reason:** such a credential cannot read its own type map, so the first page of each declared type is the only way to learn it before the copy is cleared.

**Tests:** `device/hydration.test.ts › refuses a type the key cannot read, naming it, before anything is cleared`.

### `device/hydrate-head-first`

When a device hydrates, a device MUST read the log's head before it reads any item.

**Reason:** a head read after the pages would step over a write made while they were read.

**Tests:** `device/hydration.test.ts › takes the cursor before the snapshot, so a write during the snapshot replays`.

### `device/hydrate-listing`

When a device hydrates, a device MUST read the item listing for each type its slice names, at the slice's tier, in every state, with each item's edges and metadata.

**Reason:** an item leaving the active state is a change a catch-up has to see, so the copy holds every state and a local read chooses which to answer.

**Tests:** `device/hydration.test.ts › asks the item listing for each declared type at the slice's tier, every state`, `device/working-copy.test.ts › holds both tiers in a slice of both, hydrated again from one of them`.

### `device/hydrate-listing-query`

Where a slice has a query, when a device hydrates, a device MUST read the item listing for each type its slice names, at the slice's tier, in the query's states and `trashed`, with the query's filter and the item it narrows beneath, and count the items with the same keys.

**Reason:** the server narrows the listing, so a folder of a few items reads a few items rather than every item of its types.

**Tests:** `device/folders-copy-shrink.test.ts › hydrates only the items its query shows, with those in the bin and its conflicted copies`, `› hydrates only the item and everything beneath it, with its parent-of edges whole`.

### `device/hydrate-listing-conflicted`

Where a slice has a query with a filter, when a device hydrates, a device MUST also read the item listing for each type its slice names, at the slice's tier, in the query's states and `trashed`, of the items tagged `conflicted-copy`, without the filter.

**Tests:** `device/folders-copy-shrink.test.ts › hydrates only the items its query shows, with those in the bin and its conflicted copies`.

### `device/hydrate-query-refused`

If the server refuses the narrowed listing of a hydration, then a device MUST end the hydration before it removes an item, an edge or a cursor of the copy.

**Reason:** a device reads one item of the narrowed listing before it clears anything, so a filter the server will not take leaves the copy the person had.

**Tests:** `device/folders-copy-shrink.test.ts › keeps the copy it had when the server refuses the query's listing`.

### `device/hydrate-page-walk`

When a device hydrates, a device MUST read each item listing until a page answers no `next_cursor`, past a page that is empty.

**Tests:** `device/hydration.test.ts › walks past an empty page that still carries a cursor`, `› reports the counts, the pages and the cursor it stored`.

### `device/hydrate-pins-batched`

When a device hydrates, a device MUST read the pinned items its slice does not bring with `POST /items/bulk-get` under the hydration's reach, at most 100 ids to a request.

**Reason:** a read of each pin alone would add a request to every hydration for each item an app pins, and a pin made for a create lasts until it is taken off or the server says its item is gone (`device/pin-create-lasts`). The bulk read takes at most 100 ids (`items/bulk-get-cap`) and answers each item's `listed` (`reach/listed-bulk-get`). The early read of every pin (`device/hydrate-pins-first`) is batched the same way and answers each pin once: the walk of pins after the listings reads only a pin made since the early read, so no pin is read twice in one hydration, a pin the server left out of its answer included.

**Tests:** `device/pins-live.test.ts › reads the pinned items outside its slice 100 to a request under its reach, not one request each`.

### `device/hydrate-pins-first`

When a device hydrates, a device MUST read every pinned item before the first page of the item listing.

**Reason:** a folder's own item is a pinned `system.folder` item, and a copy that clears before it reads that item cannot answer the folder's settings until the listings are done, so a folder reads its settings as not yet held for the whole hydration. A device cannot tell which pinned items an app depends on, so it reads them all. A read that fails ends the hydration before it replaces anything, so the copy stays as it was. The walk after the listings reads no pin the early read answered (`device/hydrate-pins-batched`), and an item that changed after the early read ends at the newer version, which the replay of the log from the head read before it brings.

**Tests:** `device/hydration.test.ts › reads a pinned item before the first page of an item listing`.

### `device/hydrate-repeated-cursor`

If a listing a hydration walks answers a `next_cursor` the hydration has already read, then a device MUST expire the copy `copy_expired` with the reason `reach_invalid`.

**Reason:** a listing that hands back a cursor it gave before would be walked for good.

**Tests:** `device/hydration.test.ts › expires the copy when a listing hands back a cursor it already read`.

### `device/hydrate-accepts-gzip`

When a device asks for a page of a listing a hydration walks, a device MUST send an `Accept-Encoding` header that accepts `gzip`.

**Reason:** the server compresses a JSON answer for a request that accepts gzip (`instance/gzip-json`), and over a slow link a hydration's time is mostly its pages' bytes.

**Tests:** `device/hydration.test.ts › says it accepts gzip for each listing page and takes the items of one sent compressed`.

### `device/hydrate-reads-gzip`

When a page of a listing a hydration walks arrives with `Content-Encoding: gzip`, a device MUST take the items the page holds once decompressed.

**Tests:** `device/hydration.test.ts › says it accepts gzip for each listing page and takes the items of one sent compressed`.

### `device/hydrate-replays`

When a device has read a hydration's pages, a device MUST apply the events written since the head it read before it reports the hydration complete.

**Tests:** `device/hydration.test.ts › applies a write made during the snapshot before the hydration returns`.

### `device/hydrate-live-marker`

If a hydration's replay ends before a valid live marker, then a device MUST end the hydration `stream_incomplete` and not report it complete.

**Tests:** `device/hydration.test.ts › does not complete a hydration whose replay sends no live marker`.

### `device/hydrate-replaces`

When a device hydrates, a device MUST replace the items and edges it held with those of the slice the hydration declares.

**Tests:** `device/hydration.test.ts › replaces what the store held`, `device/catalog-damaged-items.test.ts › hydrates a changed catalog and repairs $name`.

### `device/hydrate-edge-types-replaced`

When a device hydrates, a device MUST hold whole only the edge types that hydration names.

**Tests:** `device/catch-up.test.ts › hydrates again with other edge types held whole, and applies no event of one it no longer holds`, `device/working-copy.test.ts › holds a named edge type whole, whichever end it holds`.

### `device/hydrate-catalog-replaced`

When a device hydrates, a device MUST replace the item type and edge type catalogs it holds with the server's.

**Tests:** `device/catalog.test.ts › answers every catalog read on a copy that has never reached a server with the types Marfa ships`, `› replaces a server's catalog it holds with the one the next hydration reads`, `device/catalog-damaged-items.test.ts › hydrates a changed catalog and repairs $name`.

### `device/hydrate-keeps-queue`

When a device hydrates, a device MUST keep its queue and show each write still waiting over the new copy.

**Tests:** `device/catch-up.test.ts › hydrates again when the server's log ends behind its cursor, keeping the queue`, `device/working-copy.test.ts › holds both tiers in a slice of both, hydrated again from one of them`, `device/save-before-sync-live.test.ts › sends what it saved with no server once it has joined, after registering the type the key may`, `device/hydration.test.ts › keeps the queue and the pinned items across a resume`.

### `device/hydrate-resumes`

When a device hydrates the same types, tier and edge types as an interrupted hydration, under the same instance, reach and catalog, while the server's event log holds the events after the head that hydration started from, and no upgrade of the store has set its pages aside (`device/schema-upgrade-restarts-fill`), a device MUST read only the listing pages that hydration had not taken.

**Reason:** a large slice is read a page at a time, and a device that sleeps, loses its network or is stopped partway through would otherwise read every page again from the first.

**Tests:** `device/hydration.test.ts › reads only the pages it had not reached, and holds the copy a whole hydration does`, `› resumes after the process running it was killed`, `› resumes with no page to read when it was stopped as its last page arrived`, `› keeps the queue and the pinned items across a resume`.

### `device/hydrate-resume-replays`

When a resumed hydration has read its last listing page, a device MUST apply the events written after the head the interrupted hydration started from before the hydration completes.

**Reason:** an item a page took before the interruption can have changed or been deleted since.

**Tests:** `device/hydration.test.ts › replays an item changed and an item deleted on the server while it was stopped`, `› resumes a replay the process running it was killed in from the last event it applied`.

### `device/hydrate-resume-reported`

When a resumed hydration completes, a device MUST report it `resumed`, with the listing pages it read in that call as `pages` and in all, the interrupted calls included, as `pages_total`.

**Tests:** `device/hydration.test.ts › reads only the pages it had not reached, and holds the copy a whole hydration does`, `› resumes after the process running it was killed`.

### `device/hydrate-complete-not-resumed`

When a device hydrates after a hydration completed, a device MUST read every page of the slice from the first.

**Tests:** `device/hydration.test.ts › reads every page again once a hydration has completed`.

### `device/hydrate-restart-slice`

If a device hydrates other types, another tier, other edge types or another query than an interrupted hydration declared, then a device MUST read the slice again from its first page and report the hydration `restarted` with `slice_changed`.

**Tests:** `device/hydration.test.ts › starts again from the first page for another slice`, `device/folders-copy-shrink.test.ts › starts a stopped shrink again from the first page when the query changes`.

### `device/hydrate-restart-instance`

If another instance answers at the server address than the one an interrupted hydration read from, then a device MUST read the slice again from its first page and report the hydration `restarted` with `instance_changed`.

**Tests:** `device/hydration.test.ts › starts again from the first page when another instance answers`.

### `device/hydrate-restart-reach`

If the key's reach is not the one an interrupted hydration read its pages under, then a device MUST read the slice again from its first page, under the head and catalog of the key's present reach, and report the hydration `restarted` with `reach_changed`.

**Tests:** `device/hydration.test.ts › starts again from the first page when the key's reach changed`.

### `device/hydrate-restart-catalog`

If the server's item type or edge type catalog differs from the one an interrupted hydration held, then a device MUST read the slice again from its first page and report the hydration `restarted` with `catalog_changed`.

**Tests:** `device/hydration.test.ts › starts again from the first page when the catalog changed`.

### `device/hydrate-icon-only-catalog`

If the server's item type and edge type catalog differs from the one an interrupted hydration held only in the `display_hints.icon` or the `creatable` of item types, then a device MUST adopt the new catalog and resume the hydration where it stopped, reporting it `resumed` and with no `restarted`.

**Reason:** no index, naming or body rule reads an icon or `creatable`, so the items taken stand as they were indexed; restarting, or indexing every held item again, would cost a whole fill for a change of picture or of what a New menu offers (`device/hydrate-restart-catalog` still holds for any other difference).

**Tests:** `device/hydration.test.ts › resumes under a catalog that differs only in a type's icon, and holds the new icon`, `› resumes under a catalog that differs only in whether a type is creatable, and holds the new answer`.

### `device/hydrate-restart-head-aged-out`

If the server's event log no longer holds the events after the head an interrupted hydration started from, then a device MUST read the slice again from its first page and report the hydration `restarted` with `head_aged_out`.

**Tests:** `device/hydration.test.ts › starts again from the first page when the log no longer holds the head it started from`.

### `device/hydrate-restart-head-past-log`

If the server's event log ends before the head an interrupted hydration started from, then a device MUST read the slice again from its first page and report the hydration `restarted` with `head_past_log`.

**Tests:** `device/hydration.test.ts › starts again from the first page when the log ends before the head it started from`, `› starts again from the first page when the log ends before the head it started from, after an upgrade of the store`.

### `device/hydrate-restart-cursor`

If the server refuses the page cursor a resumed hydration kept, then a device MUST read the slice again from its first page and report the hydration `restarted` with `cursor_refused`.

**Tests:** `device/hydration.test.ts › starts again from the first page, once, when the server refuses the cursor it kept`.

### `device/hydrate-restart-once`

If a hydration that started again from the first page is refused a listing page, then a device MUST end the hydration with that refusal.

**Reason:** a device that started again on every refusal would never end against a server that refuses the same page each time.

**Tests:** `device/hydration.test.ts › ends a hydration whose first page from the start is refused too, rather than start again twice`.

### `device/refill-in-place`

When a device hydrates a stale copy (`device/stale-kept`) under the instance and reach it was built under, declaring the types, tier and edge types it holds (a refill), a device MUST fill the copy over the items and edges it holds, without first removing them.

**Reason:** the person keeps their items in reach, marked stale, for as long as the copy takes to fill, rather than an empty copy that fills a page at a time.

**Tests:** `device/catch-up.test.ts › answers reads marked stale after the cursor ages out, until a hydration fills it in place`, `device/refill.test.ts › fills again in place, changing, adding and sweeping items`, `› answers stale through an interrupted refill, sweeping nothing, and carries on in place`.

### `device/refill-sweep`

When a refill completes, a device MUST remove each item and edge of the copy that neither its listing walk, its read of the pins nor its replay brought, except an item a queued write names as its item or as either end of an edge it creates, moves or edits, and an edge a queued write names or a queued create carries.

**Reason:** an item the server no longer lists is gone or out of the slice, and an item or edge the person's waiting write needs to show and send is kept as any hydration keeps it. A pin is read by id, so a pinned item outside the slice is brought, and one the server leaves out is not held (`device/pin-gone-kept`).

**Tests:** `device/refill.test.ts › fills again in place, changing, adding and sweeping items`, `› keeps a pinned item and an item a queued write names through the sweep`, `› keeps the items a queued edge write names and the edge itself`, `› keeps the edges a queued create carries and the items they point to`.

### `device/refill-sweep-link-answered`

When the last queued write that a refill or an event kept an item for (`device/refill-sweep`, `device/catch-up-query-takes`) is answered or withdrawn, a device MUST remove the item, except one that is pinned or that the last event or read of it since then shows in the slice.

**Reason:** the item was kept so that the waiting write could be shown and sent. With nothing waiting it is what the refill or the event would have removed. A blocked or dead write still waits for the person.

**Tests:** `device/refill.test.ts › lets go of an item it kept only for a link once the link's last write is answered or withdrawn`, `› lets go of an item it kept only for a row write once the last write that waits on it is answered or withdrawn`, `device/folders-copy-shrink.test.ts › keeps the to item of a waiting edge write when an event takes it out of the query`, `device/catch-up.test.ts › keeps an item shown under a refused edit whose read is still owed when the last link that names it is withdrawn`.

### `device/refill-no-early-sweep`

While a refill has started and not completed, a device MUST NOT remove an item or edge the refill has not brought.

**Reason:** until the walk has read every page and replayed the log, an item it has not brought may be on a page still to read.

**Tests:** `device/refill.test.ts › answers stale through an interrupted refill, sweeping nothing, and carries on in place`.

### `device/refill-clears-otherwise`

When a device hydrates a copy that is not a refill, a device MUST remove the items and edges of the copy it held before it reads a listing page.

**Tests:** `device/refill.test.ts › refuses reads and clears before it fills again`, `device/working-copy.test.ts › takes writes to new items only after an interrupted hydration, and sends none`.

### `device/refill-restart-clears`

If the server's event log ends before the head an interrupted refill started from (`device/hydrate-restart-head-past-log`), then a device MUST remove the items and edges of the copy it held before it reads the slice again, and report the hydration as not in place.

**Reason:** a server restored from an earlier point may never have held the items and versions the refill took, and filling over them would keep versions the server does not have.

**Tests:** `device/refill.test.ts › clears rather than fill again where the log ends before the head its refill started from`.

### `device/refill-restored-clears`

If the head a refill reads is behind the cursor its copy held when it went stale, then a device MUST remove the items and edges of the copy before it reads a listing page, and report the hydration as not in place.

**Reason:** a log that ends behind the copy's cursor is a server restored from an earlier point, which may never have held the items and versions the copy holds. What the copy held that the server lacks is queued to be put back (`device/restored-kept`). A head level with the cursor or past it fills in place.

**Tests:** `device/refill.test.ts › clears rather than fill again where the server was restored before its refill began`, `› fills in place from a head level with the cursor the copy held`.

### `device/refill-reported`

When a hydration completes, a device MUST report whether it was a refill as `in_place`.

**Tests:** `device/refill.test.ts › fills again in place, changing, adding and sweeping items`, `› refuses reads and clears before it fills again`, `› takes writes to the items it holds and new ones, sending none until it is whole`.

### `device/refill-in-place-only`

If a caller asks a hydration to fill its copy only in place, and the hydration would not be a refill, or would remove the items and edges of the copy under `device/refill-restart-clears`, `device/refill-restored-clears` or `device/schema-upgrade-refill-compares`, then a device MUST end the hydration `copy_expired` before it removes anything, with the reason `instance_changed` for a copy built from another instance, `not_stale` for any other copy that is not stale, `reach_changed` for another reach, `slice_changed` for other types, tier, edge types or query, and `head_past_log` for a server restored behind the copy.

**Reason:** an app that refills a stale copy by itself can ask for a fill only in place, so that a copy is never emptied, or its queued writes sent to another server, without a person seeing why. The reason says what the person decides between: hydrate the copy afresh, or keep it stale.

**Tests:** `device/refill.test.ts › refuses to fill from another instance, leaving the copy as it was`, `› refuses to fill under another reach, leaving the copy as it was`, `› refuses to fill another slice, leaving the copy as it was`, `› refuses to fill a copy whose server was restored, leaving the copy as it was`, `› refuses to fill a copy whose interrupted refill the log fell behind, leaving the copy as it was`, `› refuses to fill a copy that is not stale, leaving it as it was`, `› refuses to fill a copy a drain expired for another instance, naming the instance`.

### `device/refill-in-place-only-keeps`

When a device ends a hydration asked to fill only in place `copy_expired` under `device/refill-in-place-only`, a device MUST leave the copy's items, edges, cursor state, hydration state, queue and files as they were before the hydration.

**Reason:** the refusal asks the person a question, so nothing they could lose by the answer goes before it. A stale copy refused this way still reports its hydration as `stale`, which is how an app tells it from a copy the server's refusal ended (`device/refill-in-place-only-server-ends`).

**Tests:** `device/refill.test.ts › refuses to fill from another instance, leaving the copy as it was`, `› refuses to fill under another reach, leaving the copy as it was`, `› refuses to fill another slice, leaving the copy as it was`, `› refuses to fill a copy whose server was restored, leaving the copy as it was`, `› refuses to fill a copy whose interrupted refill the log fell behind, leaving the copy as it was`, `› refuses to fill a copy that is not stale, leaving it as it was`, `› refuses to fill a copy a drain expired for another instance, naming the instance`.

### `device/refill-in-place-only-server-ends`

Where a caller asks a hydration to fill its copy only in place, if the server refuses that hydration of a stale copy because the credential has ended or the reach has changed before it reads a listing page, then a device MUST end the stale copy, as `device/stale-ends-refused` does for any hydration, keeping its queue.

**Reason:** a fill only in place guards against the device's own choice to clear the copy, not against the server saying the credential may no longer read what the copy holds. Both a refusal under `device/refill-in-place-only` and this one can carry the reason `reach_changed`, so an app reads the copy's hydration state before it offers to keep the copy stale: `stale` means kept, and `expired` means ended, so that only a hydration that does not ask for a fill in place can follow.

**Tests:** `device/refill.test.ts › ends the stale copy when the server refuses the credential or the reach to a fill only in place`.

### `device/refill-in-place-only-fills`

When a caller asks a hydration to fill its copy only in place, and the hydration is a refill, a device MUST fill the copy as `device/refill-in-place` says, keeping its queue and its files, and carry on an interrupted fill in place.

**Tests:** `device/refill.test.ts › fills a stale copy in place, keeping its queue and its files`, `› carries on an interrupted in-place fill in place`.

### `device/refill-current`

When a caller asks a device to fill its copy again, and the copy is complete or stale (`device/stale-kept`), a device MUST fill the copy as a refill (`device/refill-in-place`) of the types, tier, edge types and query it holds, keeping its queue, its files and its pins.

**Reason:** a person can have every item read again without losing what they have not sent. The call names no slice, so it can never clear the copy for another one.

**Tests:** `device/refill.test.ts › fills a current copy again in place, keeping a write in every state, its files and its pins`, `› answers stale once a refill of a current copy is cut short, and the next fill carries on in place`.

### `device/refill-current-unstarted`

If a refill of a complete copy under `device/refill-current` ends before it asks for the first page of the slice, then a device MUST leave the copy complete, with its items, edges, cursor, queue and files as they were.

**Reason:** the refill reads the instance, the reach, the catalog and the log's head first, so a server that cannot be reached, or that refuses the credential or the reach, takes nothing from the person here. The next catch-up or drain meets the same refusal and ends the copy by its own rules.

**Tests:** `device/refill.test.ts › leaves a current copy as it was where the server cannot be reached or refuses it`.

### `device/refill-current-stale`

When a refill of a complete copy under `device/refill-current` asks for the first page of the slice, a device MUST hold the copy stale until a hydration completes, unless the server first refuses the credential or the reach, which expires the copy.

**Reason:** a stale copy keeps answering from every item it held, and is filled again in place after a stop, a lost connection or a process that ended, where a copy part way through any other hydration answers a piece.

**Tests:** `device/refill.test.ts › answers stale once a refill of a current copy is cut short, and the next fill carries on in place`.

### `device/refill-current-never-clears`

If a refill under `device/refill-current` could fill the copy only by first removing its items and edges, then a device MUST end the refill `copy_expired` before it removes anything, with the reason `instance_changed`, `reach_changed` or `head_past_log`, as `device/refill-in-place-only` gives each.

**Reason:** what a hydration would clear, such as a copy whose server was restored, is the person's to decide, and the hydration that follows puts back what the server lost (`device/restored-kept`).

**Tests:** `device/refill.test.ts › leaves a current copy as it was where the server cannot be reached or refuses it`.

### `device/refill-no-whole-slice`

If a caller asks a device to fill again a copy that is neither complete nor stale, then a device MUST refuse it, sending nothing: `no_cursor` where the copy has never hydrated, `hydration_incomplete` where a hydration has started and not completed, and `copy_expired` where the copy is expired.

**Reason:** such a copy holds nothing whole to keep while it is filled, so it is owed a hydration.

**Tests:** `device/refill.test.ts › refuses to fill again a copy that holds no whole slice, asking the server nothing`.

### `device/refill-registers-nothing`

When a device fills a copy again under `device/refill-current`, a device MUST leave the types its app declared to the next hydration, registering, replacing and reporting none of them.

**Reason:** a registration changes the reach the copy was built under, so the fill that made it could no longer be in place.

**Tests:** `device/refill.test.ts › registers no declared type where it fills a copy again`.

### `device/refill-late-answer`

When the answer to a write a device sent before a refill began arrives while the refill runs, a device MUST record it as that write's answer.

**Tests:** `device/binding-late-answer.test.ts › records an answer that arrives once a refill of a current copy has begun, and holds the write in the filled copy`.

### `device/hydrate-report`

When a hydration completes, a device MUST report the types, tier and edge types it declared, how many items and edges the copy then holds, how many listing pages it read and the cursor it stored.

**Tests:** `device/hydration.test.ts › reports the counts, the pages and the cursor it stored`, `› walks every page of an edge type held whole`, `› applies a write made during the snapshot before the hydration returns`, `device/working-copy.test.ts › holds a named edge type whole, whichever end it holds`.

### `device/hydrate-every-type`

When a hydration declares `*` alone, or a folder whose query names no type or names `*` hydrates its copy, a device MUST read the item listing naming no type, which leaves hidden types out (`folder-setup/search-default-types`), and report the slice's types as `*`.

**Tests:** `device/hydrate-every-type.test.ts › hydrates a visible type and omits a system type from the listing naming no type`, `device/hidden-types-live.test.ts › holds no app item in a slice of every type, by hydration or by event, and holds a user item the same way`, `device/hydrate-every-type-live.test.ts › holds every type registered before the hydration in one pass, and takes a later item of each by its event`, `device/folders.test.ts › holds exactly what its query matches`, `› takes every type, and any default type, where its query names no type or the star`.

### `device/hydrate-every-type-beside-system`

When a hydration declares `*` beside hidden types, a device MUST hold every type but the hidden ones and the declared hidden types.

**Tests:** `device/hydrate-every-type.test.ts › takes the star beside a system type, and holds that type as well`, `device/hidden-types-live.test.ts › holds no app item in a slice of every type, by hydration or by event, and holds a user item the same way`, `device/hydrate-every-type-live.test.ts › holds every type registered before the hydration in one pass, and takes a later item of each by its event`.

### `device/hydrate-every-type-no-system`

While a device's slice is `*` alone, a device MUST NOT apply an event for a hidden item that the copy does not hold and that is not pinned.

**Reason:** the listing the slice reads leaves hidden types out (`folder-setup/search-default-types`), so a copy that took one by event would hold what no hydration of the same slice holds. A pinned item, and a hidden item the copy already holds (`device/keep-held-hidden`), keeps taking its updates.

**Tests:** `device/hydrate-every-type.test.ts › takes no system item by event, but one that is pinned`, `device/hidden-types-live.test.ts › holds no app item in a slice of every type, by hydration or by event, and holds a user item the same way`.

### `device/slice-hidden-subtype`

While a device's slice names a visible type, and names neither a hidden subtype of it nor a hidden type above that subtype exactly, a device MUST NOT take an item of that hidden subtype that the copy does not hold and that is neither pinned nor named by a queued write, whether a hydration or an event brings it.

**Reason:** a type opens its own hidden items and those of its hidden subtypes only when it is named exactly (`search-and-filters/type-hidden-exact`), so a copy that took a hidden subtype by event would hold what no hydration of the same slice holds.

**Tests:** `device/hidden-types-slice.test.ts › takes no hidden subtype of a type it names by event, and takes the type's own item`.

### `device/read-hidden`

When a caller lists or searches a working copy, a device MUST leave out each hidden item (`items/hidden-types`) the copy holds, unless the request reads the bin (`device/read-hidden-bin`), or a type the request names exactly, not as a wildcard, is that item's hidden type or a hidden type above it.

**Reason:** a copy can hold a hidden item that a pin, a slice naming its type or an earlier release took, and a device keeps every row it holds, so nothing a person made is lost to a server restored behind the copy. It hides such an item when it reads, by the server's rule (`search-and-filters/type-hidden-exact`), so the copy answers what the server answers.

**Tests:** `device/hidden-types-slice.test.ts › keeps a hidden item an earlier release held and applies its update, and lists or finds it only where its exact type is named`.

### `device/keep-held-hidden`

When an event changes a hidden item that a working copy holds, a device MUST apply the event as it applies an event for an item of a visible type that the slice takes.

**Reason:** a copy an earlier release made can hold hidden items its slice no longer takes, one perhaps with a queued edit, and dropping the row would lose what the person can still read and recover. The item leaves only when the server purges it or the copy's other rules let it go.

**Tests:** `device/hidden-types-slice.test.ts › keeps a hidden item an earlier release held and applies its update, and lists or finds it only where its exact type is named`.

### `device/keep-held-hidden-refill`

When a stale copy is filled again in place, a device MUST keep each hidden item the copy holds that its slice keeps held, in the bin or out of it, at the version the server holds, and let go of one the server no longer answers.

**Reason:** the listings a refill reads leave hidden types out (`folder-setup/search-default-types`), so a refill that kept only what they bring would drop what an ordinary catch-up keeps (`device/keep-held-hidden`), and the copy would no longer hold offline what the person can still read. The bulk read leaves out an item in the bin, which a catch-up keeps, so a refill asks the bin for the hidden items the bulk read did not answer, as many to a read as a filter takes (`search-and-filters/filter-max-conditions`), not a read to each. A hidden item the server purged, or its key can no longer read, is answered by neither, and goes with the rows the refill did not bring.

**Tests:** `device/refill.test.ts › keeps a hidden item the copy held, at the version the server holds, and lets go of one the server no longer answers`.

### `device/read-hidden-bin`

When a caller reads the bin, or a local list names the bin's state alone, a device MUST answer an `app.*` item in the bin as it answers an item of any other type.

**Reason:** the bin is for recovery (`items/hidden-types-bin`), so a device's bin holds what the server's bin holds.

**Tests:** `device/hidden-types-live.test.ts › reads an app item in the bin as the server's bin answers it, with no type named`.

### `device/hydrate-every-type-expected`

While a hydration of a slice of every type has started and not completed, and the server counted the slice, a device MUST report as `items_expected` the count of every type but the hidden ones.

**Reason:** `device/report-items-expected` holds for this slice too, and a count that took hidden types would pass the whole.

**Tests:** `device/hydrate-every-type.test.ts › omits system items from the expected count, and leaves the count out where the server gave none`, `› leaves the expected count out, not zero, where the server did not count`.

### `device/hydrate-every-type-interrupted`

When a device hydrates a slice of every type after an interrupted hydration of that slice, a device MUST resume it from the page the interrupted hydration reached, on the item listing naming no type.

**Reason:** `device/hydrate-resumes` holds for this slice too, and the listing it carries on is the one the interrupted hydration walked.

**Tests:** `device/hydrate-every-type.test.ts › resumes a hydration of every type stopped part way from the page it reached`.

### `device/hydrate-surrogate-pair`

When a hydration or a catch-up reads an item whose text holds a character outside the Basic Multilingual Plane, in a property value, a property name or a list, a device MUST hold the text unchanged.

**Reason:** the server holds that text as UTF-8, and a surrogate pair exists only in the JSON escape a client sends or reads (`items/json-text-well-formed`); a device that held the escape's halves apart would hold text the server never stored.

**Tests:** `device/well-formed-text-live.test.ts › refuses a surrogate escape with no partner and leaves a device able to hydrate and catch up over the item that is`.

## Catch-up

A device takes an event when it applies it or skips it. Every rule here holds within an unchanged reach; a changed one expires the copy (`device/reach-changed`).

### `device/catch-up-resumes`

When a device catches up, a device MUST open the event stream at the cursor it holds.

**Reason:** a copy that holds no event fingerprint for its cursor and has taken an event since it was last filled asks from the event before the last one it took instead (`device/fingerprint-missing-resumes-before-last`).

**Tests:** `device/catch-up.test.ts › resumes at the stored cursor and applies what the stream carries`.

### `device/catch-up-takes`

When a catch-up's stream carries an event, a device MUST take it by the rules of this chapter, applying it where it changes the copy and skipping it otherwise.

**Tests:** `device/catch-up.test.ts › resumes at the stored cursor and applies what the stream carries`, `› applies a transition, a delete and a restore, none of which move the version`.

### `device/catch-up-cursor-taken`

When a device moves its cursor in a catch-up, a device MUST move it to the id of an event it took or to its stream's live marker, never to the highest id it has seen.

**Reason:** the server delivers ids in order (`events/ids-ascending`), so the two agree while every event is taken, and a mark set from what merely arrived would step over an event it did not take for good.

**Tests:** `device/catch-up.test.ts › keeps the last id applied rather than the highest, so a late lower id is not stepped over`.

### `device/catch-up-older-version`

If an event carries a version older than the version of the item or edge the copy holds, then a device MUST skip it.

**Tests:** `device/catch-up.test.ts › skips an event older than the item it holds and still advances the cursor`.

### `device/catch-up-older-stamp`

If an event carries the version of the item or edge the copy holds and an `updated_at` before the one held, then a device MUST skip it.

**Reason:** a transition, a delete, a restore, a tag write and an extension write move `updated_at` and leave the version where it was, so the version alone cannot order them.

**Tests:** `device/catch-up.test.ts › skips an event at the version it holds that was stamped before the item it holds`.

### `device/catch-up-skip-advances`

When a catch-up skips events, a device MUST commit its cursor at the last of them no later than the next event it applies, its stream's live marker, the end of the catch-up, or the 1,000th event it has skipped since its last commit.

**Reason:** a cursor left behind would fetch the same stale event on every catch-up, and a commit for each skipped event makes a long run of them as costly as applying them. Between commits the stored cursor trails the last skipped event by fewer than 1,000 events, so a crash replays only events the device skips again; a catch-up that ends any other way, stopped or cut short, commits first.

**Tests:** `device/catch-up.test.ts › skips an event older than the item it holds and still advances the cursor`, `› skips an event at the version it holds that was stamped before the item it holds`, `› never leaves its cursor before an applied event or past one it did not take when the stream ends among skipped events`, `› commits its cursor at the last skipped event, in a run that outlasts the commit bound, when the stream ends early`, `device/stop.test.ts › commits the cursor of the skipped events it took when it is stopped among them`.

### `device/catch-up-same-stamp`

When an event carries the version and the `updated_at` of the item the copy holds, a device MUST apply it.

**Reason:** every transition, delete, restore and tag write carries the version the copy holds, and a device that skipped them would never learn an item had been archived, deleted or restored.

**Tests:** `device/catch-up.test.ts › applies a transition, a delete and a restore, none of which move the version`, `› applies a tag write that leaves the version where it was`, `device/restored-archived-live.test.ts › holds an archived child as archived once another writer restores its parent, and leaves it out of a copy of active items alone`.

### `device/catch-up-own-conflict`

Where a store follows no folder, while an edit of an item that a device sent is unanswered, when an `item.updated` event gives the item at a later version and otherwise as the copy holds it beneath the edit, a device MUST NOT take that version from the event.

**Reason:** the server answers an edit in conflict by raising the item's version and leaving its content alone, and the event can come before the answer. Taken then, that version would show the edit's text, and show the item without it once the answer came, and a save that names it could not be told to go on from either.

**Tests:** `device/open-editor-live.test.ts › lands what is typed on text just read, where the event of a write came before its answer`.

### `device/server-item-order`

When a device takes an item from any read of the server, a device MUST NOT replace an item it holds that is later by version and then by `updated_at`.

**Reason:** a held stream applies events while a drain's or a pin's read is out, and a read written over a later event would roll the item back under a cursor already past that event.

**Tests:** `device/verdicts.test.ts › refused: keeps the item the copy holds where the read-back answers an older one`, `device/catch-up.test.ts › keeps the item it holds where a pin's read answers an older one`.

### `device/read-back-not-held`

When the read after the answer to a write gives an item the copy does not hold, other than the item a create was answered with where no event has let that item go since the read was asked, a device MUST leave the item out of the copy until an event brings it in.

**Reason:** a held stream applies events while a drain's read is out, so the event that let the item go can be behind the cursor, and nothing later would take the item out again. The event that brings an item in has the device read its edges (`device/catch-up-entering-edges`), which this read does not.

**Tests:** `device/binding-late-answer.test.ts › brings back no item an event let go while the read after an answer was made`, `› brings back no item an event let go while the read after its create was made`, `device/retype-live.test.ts › brings an item its own write returned to the slice back by the event, with its edges`.

### `device/catch-up-leaves-slice`

When an event shows that an item that is not pinned has left the slice by its type or its tier, a device MUST let the item go, whether or not a write of its own to the item still waits, as it does not for an item that leaves by its slice's query (`device/catch-up-query-takes`).

**Tests:** `device/catch-up.test.ts › evicts an item that leaves the slice`, `› learns an item retyped out of its slice, asking the stream for every type`, `› applies nothing on a held stream from outside its slice`, `› lets an unpinned item kept for a waiting write go at the next catch-up that touches it, keeping the write`.

### `device/catch-up-query-takes`

Where a slice has a query, when an event shows that an item the copy holds, that is not pinned and that no waiting write of the device's own names as the write's item, its to item or an end of an edge it writes or carries, is one the query does not take, a device MUST let the item go.

**Reason:** the copy stream cannot be narrowed (`reach/copy-query-refused`), so the device judges each item event by the query, as it judges a folder's files.

**Tests:** `device/folders-copy-shrink.test.ts › lets an item go when an event takes it out of the query, and holds one an event brings into it`, `› keeps an item a waiting write names when an event takes it out of the query`, `› keeps the to item of a waiting edge write when an event takes it out of the query`, `› keeps the item an edge of a waiting create points to when an event takes it out of the query`.

### `device/catch-up-unknown-tags`

Where a slice's query has a filter, when an item event that carries no metadata names an item of a type and a tier the slice takes that the copy does not hold, and the event can bring the item into the copy, a device MUST read the item by id before it decides whether the query takes it.

**Reason:** an event without metadata cannot say whether an item put in the bin is one the folder shows: every filter reads tags, its own terms or the conflicted copies it lets in (`device/slice-query-conflicted`). An event can bring the item in unless `device/catch-up-unknown-tags-unread` says it cannot.

**Tests:** `device/folders-copy-shrink.test.ts › reads by id an item an event without its tags names, and holds it with the tags it read`.

### `device/catch-up-unknown-tags-unread`

Where a slice's query has a filter, when an `item.trashed`, `item.restored` or `item.state_changed` event that carries no metadata names an item the copy does not hold, and the event leaves the item in a state the copy does not hold, or the query's member states are `active` and `archived` and its filter reads none of `state`, `updated_at` and `version`, a device MUST NOT read the item.

**Reason:** the copy held every item its query took before the event, and a move between states changes only those three fields of what a filter reads, so an item the copy did not hold in any state it could have moved from cannot enter. A read for each would cost one request per item, thousands when a bin fills elsewhere.

**Tests:** `device/folders-copy-shrink.test.ts › reads nothing for an item an event bins where the copy held every state it could leave`.

### `device/catch-up-beneath-enters`

Where a slice's query names an item to narrow beneath, when a device settles the named item's reach and that item reaches, by the `parent-of` edges the copy holds, another item the copy does not hold that it did not reach at the last settle, a device MUST read the newly reached item by id and hold it if the query takes it.

**Reason:** an edge event names the branch's top item alone, and the copy holds `parent-of` whole, so its own edges say which items came beneath the item. A device settles after applying a change to a `parent-of` edge or a purge, whether the change came from an event, the device's own write, a refusal or a withdrawal: at the head of the stream, when the stream goes quiet and after every 500 such events. A settle walks the edges once and compares the items the item reaches with those it reached at the last settle, so only the two ends count: a branch moved in, out and in again is read once, a move that keeps a branch beneath reads nothing, and an item drawn into a branch while the branch was out is read when the branch comes back. Items are read 100 to a request, and an item in the bin, which a read by id leaves out, comes from one listing of the bin beneath the item. A read takes no `parent-of` edge, since a read can run ahead of the stream: an item it shows beneath the branch arrives at the settle after the event that draws it there. Each read is kept as it arrives, so a settle stopped or failed part way reads the rest at the next. The first settle after a hydration lists its edges also reads each item the item reaches that the hydration's listing did not answer, since an item can move between the listing of the items and the listing of the edges.

**Tests:** `device/folders-copy-shrink.test.ts › holds a branch moved beneath the item, and writes its files`.

### `device/catch-up-beneath-leaves`

Where a slice's query names an item to narrow beneath, when a device settles the named item's reach and that item no longer reaches another item the copy holds, a device MUST let the latter item go unless it is pinned or a write of the device's own to it waits.

**Reason:** between settles, a device judges an item as the last settle reached it, so a branch moved out and back again lets nothing go, even where an event about one of its items comes between, and an item moved away from a branch while the branch was out leaves at the settle. The item's own state does not narrow the walk, so a branch stays while the item is in the bin and leaves once the item is purged. A refill in place judges by the last settle until it has listed the edges again, so an item unpinned while the refill lists its items stays.

**Tests:** `device/folders-copy-shrink.test.ts › lets go of a branch moved out from beneath the item, but an item a waiting write names`, `› keeps the branch while the item is in the bin, and lets it go once the item is purged`.

### `device/copy-gives-back-freed-space`

Where a working copy's store has at least 1,024 free pages and at least half of its pages free, when a folder's watch or a folder's sync has finished a round and no hydration or catch-up is running, a device MUST rewrite the store without its free pages.

**Reason:** the store keeps a page that a deleted item frees for the next insert, so a copy that shrinks (`device/catch-up-query-takes`, `device/catch-up-beneath-leaves`) would otherwise stay as large as it ever was. The rule reads the store's own page counts, not the items that just left, so a copy that shrank before an upgrade is reclaimed at its first round. The rewrite keeps every item, queued write, pin and folder record as it was. One that another writer holds off, or that fails, leaves the store as it was and waits before it is tried again. A reader that holds an older view keeps the file from shrinking until it lets go, so the device does not report the file as smaller before it is, and makes the checkpoint again at a later round, including a round of a later writer after the one that rewrote has closed, because the file being longer than the store's pages, or a log of at least 4 MiB beside it, shows that the checkpoint is owed. A truncation that leaves the file as long as it was is not reported.

**Tests:** `device/folders-copy-shrink.test.ts › rewrites a copy whose items left without losing a pin, and its search still answers`, `› leaves a copy with little to free as it is`.

### `device/catch-up-query-catalog`

Where a slice's query reads a type's status field, when a catch-up reads a catalog that changes the status field of a type, a device MUST end the catch-up with its copy expired, giving the reason `catalog_changed`.

**Reason:** which items a `status_group` term takes follows the catalog, so the copy no longer holds what its query shows until it is filled again.

**Tests:** `device/folders-copy-shrink.test.ts › expires the copy when the catalog changes the status field its query reads`.

### `device/catch-up-unlisted`

When an event marks an item that is not pinned as not listed for the copy, a device MUST let the item go.

**Tests:** `device/catch-up.test.ts › lets an item the stream lists as outside the item listing go`.

### `device/catch-up-leaving-edges`

When an item leaves the copy, a device MUST let go the edges it draws, but those of a type the slice holds whole and one a queued write names.

**Reason:** an edge the person's waiting write names is what the write is shown and sent against, so it stays until the server answers the write.

**Tests:** `device/catch-up.test.ts › applies an edge of a type held whole whatever its from item`, `› keeps the edges a held item draws to an item that leaves the slice`, `› keeps an edge a queued write names when its from item leaves the slice`.

### `device/catch-up-leaving-edges-to`

When an item leaves the copy, a device MUST keep the edges an item it holds draws to it.

**Tests:** `device/catch-up.test.ts › keeps the edges a held item draws to an item that leaves the slice`.

### `device/catch-up-purged-edges`

When an event says an item was purged, a device MUST let go the item and every edge at either end of it.

**Tests:** `device/catch-up.test.ts › drops the edges at both ends of a purged item`, `device/bin-held.test.ts › drops an item purged while the copy was offline, at its next catch-up`, `device/sweep-purge-live.test.ts › takes a sweep's purge as events, as a requested purge, without expiring a copy or reading a listing page`.

### `device/catch-up-purged-pin`

When an event says a pinned item was purged, a device MUST take the pin off.

**Tests:** `device/catch-up.test.ts › takes the pin off a purged item`.

### `device/deleted-stays-gone`

While this device holds the server's acceptance of a purge or a view's delete that it sent, and has neither read the event of that removal nor filled the copy again from the first page, a device MUST NOT apply an event that adds or changes the item.

**Reason:** the event of a change made before the removal can still be ahead of the cursor when the answer arrives, and applied as it stands it puts the removed item back, since nothing is left in the copy to compare its version with. The removal's own event ends the rule, so an item made later under the same id still enters, and a fill from the first page reads what the server holds. A device whose answer was lost never took the item out, so it has nothing to keep out.

**Tests:** `device/deleted-stays-gone.test.ts › keeps the item out through an older event read after the purge`, `› shows an item made again under the id once the purge's event is read`.

### `device/deleted-item-edges-stay-gone`

While a device keeps an item out under `device/deleted-stays-gone`, a device MUST NOT apply an event that adds or changes an edge at either end of the item.

**Reason:** the server deletes those edges with the item, and an older event for one of them would draw an edge to an item the copy no longer holds.

**Tests:** `device/deleted-stays-gone.test.ts › keeps out an older event for an edge at either end of the item`.

### `device/deleted-edge-stays-gone`

While this device holds the server's acceptance of an edge delete that it sent, or its refusal because it holds no such edge, and has neither read the event of that delete nor filled the copy again from the first page, a device MUST NOT apply an event that adds or changes the edge.

**Reason:** as for an item, an older event still ahead of the cursor would put the deleted edge back. A refusal because the edge is already gone means another delete took it, and that delete's event ends the rule as this one's would.

**Tests:** `device/deleted-stays-gone.test.ts › keeps the edge out through an older event read after the delete was answered`, `› shows an edge made again under the id once the delete's event is read`.

### `device/catch-up-never-held`

When an event names an item that is not pinned, that the copy does not hold and that the slice does not take, a device MUST NOT add the item.

**Tests:** `device/catch-up.test.ts › does not add an item that was never in the slice`, `› keeps a pinned item outside the slice current`.

### `device/catch-up-pinned`

When an event names a pinned item, a device MUST apply it whatever the item's type and tier.

**Tests:** `device/catch-up.test.ts › keeps a pinned item outside the slice current`, `› keeps a pinned item that leaves the slice`.

### `device/catch-up-edge-whole`

Where an edge's type is held whole, a device MUST apply an event for the edge whatever its from item.

**Tests:** `device/catch-up.test.ts › applies an edge of a type held whole whatever its from item`.

### `device/catch-up-edge-from`

Where an edge's type is not held whole, a device MUST apply an event that creates or changes the edge only where the copy holds or pins the edge's from item or a write of its own to the edge still waits.

**Tests:** `device/catch-up.test.ts › applies an edge of a type held whole whatever its from item`, `› moves an edge whose from item moved within the slice, and drops one whose from item moved outside it`, `› keeps an edge whose from item moved outside the slice while a move of its own waits`, `device/binding-late-answer.test.ts › brings in no edge an event moved away while the pin of its from item was read, and holds one moved to it`, `› holds an edge the device's own move took to an item whose pin was being read`, `› holds no edge an event moved to an item whose pin then failed`.

### `device/catch-up-edge-moved-out`

When an event moves an edge whose type is not held whole to a from item the copy neither holds nor pins, a device MUST let the edge go, unless a write of its own to the edge still waits.

**Reason:** an edge's frames name its new from item (`edges/move-from` and `edges/move-announced`), and no later frame would reach a copy that does not hold that from item.

**Tests:** `device/catch-up.test.ts › moves an edge whose from item moved within the slice, and drops one whose from item moved outside it`, `› keeps an edge whose from item moved outside the slice while a move of its own waits`.

### `device/catch-up-edge-moved`

When an edge moves between two from items whose types the copy's credential reads, and its reach stands, a device MUST take the move from its event, reading no listing page.

**Reason:** a person who files a note under another parent sees one note move, however many the copy holds.

**Tests:** `device/retype-live.test.ts › takes another client's move of a note to another parent from its event, reading no listing page`.

### `device/late-edge-let-go`

When a read, or the answer to a write, one the server replays under the write's idempotency key included, gives an edge as it stood before an event the device has taken that deleted the edge or moved it to a from item whose edges the copy does not hold, a device MUST leave the edge out of the copy.

**Reason:** a held stream applies events while a drain's or a pin's read is out, so the event that let the edge go is behind the cursor, and nothing later would take the edge out again. The answer to a create, kept from an earlier drain or replayed by the server once the first was lost, can be as old.

**Tests:** `device/binding-late-answer.test.ts › brings back no edge an event moved away while the read after an edit of it was made`, `› brings back no edge an event deleted while the answer to the create that drew it was on its way`, `› brings in no edge an event moved away while the pin of its from item was read, and holds one moved to it`, `› brings back no edge the device's own move took away while the pin of its from item was read`, `device/binding-folders-placement.test.ts › brings back no placement an event deleted while the give-way read it`, `device/create-edges-read-live.test.ts › brings back no link another client removed, and shows the one it put in its place, where the lost answer to a create is replayed`.

### `device/catch-up-edge-own-write`

While a write of its own to an edge still waits, a device MUST show that write over the server's change to the edge.

**Tests:** `device/catch-up.test.ts › keeps an edge whose from item moved outside the slice while a move of its own waits`, `› lays its own waiting move of an edge's to item over the server's change to the edge`, `› applies an edge event beneath an edge edit it has not had answered`, `› lays its own waiting edit of the edge over the edge the item brings`, `› keeps an edge it deleted, with the delete waiting, out of the edges the item brings`.

### `device/catch-up-retyped`

When an item moves between two types the copy's credential reads, and its reach stands, a device MUST take the move from its event, reading no listing page.

**Reason:** a person who turns a note into a task sees one item change, however many the copy holds.

**Tests:** `device/retype-live.test.ts › takes another client's change of type from its event, reading no listing page`, `› takes it on a held stream`, `› lets the item go where its slice does not take the new type, and brings it back with its edges when it returns`.

### `device/catch-up-entering-tags`

When an event brings an item into the copy, a device MUST hold the item with its tags.

**Tests:** `device/catch-up.test.ts › adds an item entering the slice by retype, with its tags and its edges`.

### `device/catch-up-created-edges`

When an event creates an item the slice takes, a device MUST take the item's edges from the edge events that follow it, reading nothing for them.

**Tests:** `device/catch-up.test.ts › takes a created item's edges from the frames after it, reading nothing for them`.

### `device/catch-up-entering-edges`

When an event brings an item the copy did not hold into the slice by a retype, a move of tier or a change its slice's query takes, a device MUST read every page of the item's edges before it applies the event.

**Reason:** the frames of the edges the item drew went by while the copy did not hold it.

**Tests:** `device/catch-up.test.ts › adds an item entering the slice by retype, with its tags and its edges`, `› adds an item entering the slice by a move of tier, with its edges`, `› adds an item entering the slice with every page of its edges`, `device/folders-copy-shrink.test.ts › lets an item go when an event takes it out of the query, and holds one an event brings into it`, `device/retype-live.test.ts › brings an item in with its edges though it went to the bin before the device read them`.

### `device/catch-up-entering-read-tags`

When a device reads an item entering the slice under `device/catch-up-entering-edges` or `device/catch-up-unknown-tags` for an event that carries no metadata, a device MUST hold the item with the tags that read answers.

**Tests:** `device/folders-copy-shrink.test.ts › reads by id an item an event without its tags names, and holds it with the tags it read`, `› holds an item a query of states alone takes from an event without its tags, with the tags its read answers`.

### `device/catch-up-entering-read-fails`

If a catch-up cannot read the edges of an item entering the slice, then a device MUST end the catch-up with its cursor before that event.

**Tests:** `device/catch-up.test.ts › leaves the cursor before an item entering the slice whose edges it could not read`.

### `device/follow-entering-read-fails`

If a held stream cannot read the edges of an item entering the slice for a reason that clears on its own, then a device MUST open the stream again after its wait rather than end it.

**Tests:** `device/catch-up.test.ts › keeps a held stream going over an item entering the slice whose edges it could not read at first`.

### `device/stream-every-type`

A device MUST ask the event stream for every type the key reads, never for its slice's types alone.

**Reason:** the server narrows a stream by the type an item has now, so a stream narrowed to the slice withholds the frame of an item retyped out of it.

**Tests:** `device/catch-up.test.ts › learns an item retyped out of its slice, asking the stream for every type`.

### `device/catch-up-catalog-first`

When a device catches up, a device MUST read the item type and edge type catalogs before it opens its stream.

**Tests:** `device/catch-up.test.ts › refreshes the type catalog before applying`.

### `device/catch-up-catalog-unknown-type`

When an event names a type the catalog does not hold, a device MUST read the catalogs again before it takes the event.

**Tests:** `device/catch-up.test.ts › reads the catalog again, once for each, for a type an event names that it does not hold`.

### `device/catch-up-catalog-image`

When an event carries an image data URI under a property the catalog does not know as its type's thumbnail, a device MUST read the catalogs again before it takes the event.

**Reason:** the catalog cannot tell such a property from one the type has since made its thumbnail, whose base64 must stay out of the index.

**Tests:** `device/catch-up.test.ts › reads the catalog once for an image under a property no type declares, not once for each event carrying it`.

### `device/catch-up-catalog-once`

When a catch-up has read the catalogs again for a type or a property an event names, a device MUST take later events naming it by the catalog as it is, without reading it again.

**Reason:** a type the server will not describe would otherwise cost one read of the catalog for every event naming it.

**Tests:** `device/catch-up.test.ts › reads the catalog again, once for each, for a type an event names that it does not hold`, `› reads the catalog once for an image under a property no type declares, not once for each event carrying it`.

### `device/expire-aged-cursor`

If the stream says the log no longer holds the event after the cursor (`catchup_too_old`), then a device MUST end the catch-up or the held stream `copy_expired`.

**Tests:** `device/catch-up.test.ts › ends on an aged-out cursor and hydrates again rather than reconnecting`, `› ends a follow whose cursor the log has aged past, and forgets the cursor`.

### `device/expire-log-behind`

If the stream's head, its live marker or a `cursor_ahead` frame names a position behind the cursor, then a device MUST end the catch-up or the held stream `copy_expired`.

**Reason:** a server restored from an earlier point holds a log that ends behind the cursor (`events/stream-cursor-head` and `events/cursor-ahead`), and its later events are not the ones the copy missed.

**Tests:** `device/catch-up.test.ts › hydrates again when the server's log ends behind its cursor, keeping the queue`, `› hydrates again when the server says its cursor is ahead of the log`, `› hydrates again when the live marker is behind its cursor`, `› ends a follow whose server's log ends behind its cursor, and forgets the cursor`, `device/fidelity.test.ts › matches the frame a cursor past the log's head gets`.

### `device/expire-drops-cursor`

When a device expires its copy, a device MUST drop its cursor.

**Tests:** `device/catch-up.test.ts › answers reads marked stale after the cursor ages out, until a hydration fills it in place`, `› ends a follow whose server's log ends behind its cursor, and forgets the cursor`.

### `device/expire-no-reconnect`

When a held stream's copy expires, a device MUST end the stream rather than ask for it again.

**Tests:** `device/catch-up.test.ts › ends a follow whose cursor the log has aged past, and forgets the cursor`, `› ends a follow whose server's log ends behind its cursor, and forgets the cursor`.

### `device/expire-keeps-queue`

When a device expires its copy, a device MUST keep its queue.

**Tests:** `device/catch-up.test.ts › hydrates again when the server's log ends behind its cursor, keeping the queue`, `device/queue.test.ts › sends nothing to another instance at the same address, keeping the queue`, `device/reach.test.ts › expires on %s without losing unsent work`.

### `device/catch-up-incomplete`

If a catch-up's stream ends before its live marker, then a device MUST end the catch-up `stream_incomplete`.

**Reason:** a catch-up that stopped short of the head must not read as a clean pass.

**Tests:** `device/catch-up.test.ts › leaves the cursor at the last applied event when the stream ends early`, `› reports what a catch-up carried, and refuses one that stopped short`.

### `device/catch-up-incomplete-cursor`

If a catch-up's stream ends before its live marker, then a device MUST keep its copy complete and keep its cursor at the last event it took.

**Reason:** a cursor before an applied event replays it, one past an event not taken loses it, and one behind a run of skipped events makes the next catch-up read them all again.

**Tests:** `device/catch-up.test.ts › leaves the cursor at the last applied event when the stream ends early`, `device/reach.test.ts › requires the actual live marker even when the announced head is already held`, `device/catch-up.test.ts › never leaves its cursor before an applied event or past one it did not take when the stream ends among skipped events`, `› commits its cursor at the last skipped event, in a run that outlasts the commit bound, when the stream ends early`, `device/stop.test.ts › commits the cursor of the skipped events it took when it is stopped among them`.

### `device/catch-up-opens-again`

When one opening of a catch-up's stream has lasted 120 seconds without its live marker, a device MUST open the stream again from the last event it took, unless `device/catch-up-openings-idle` ends the catch-up.

**Reason:** a long log takes longer than one opening to read and apply, and a catch-up that ended there would leave a copy whose events have not been checked against the server.

**Tests:** `device/catch-up.test.ts › opens the stream again from the last event it took, and ends at the live marker`.

### `device/catch-up-openings-idle`

If three openings of a catch-up's stream in a row each last 120 seconds and bring no event past the device's cursor, then a device MUST end the catch-up with an error that says so.

**Tests:** `device/catch-up.test.ts › ends after three openings in a row with no new event, says so, and keeps its cursor`.

### `device/catch-up-silence`

If a catch-up's stream sends nothing at all for its idle wait before its live marker, then a device MUST end the catch-up `stream_incomplete`.

**Tests:** `device/catch-up.test.ts › counts keepalive comments as activity before a delayed live marker (quiet=%s)`.

### `device/catch-up-ends-on-marker`

When a catch-up's stream sends its live marker, a device MUST end the catch-up.

**Tests:** `device/catch-up.test.ts › moves the cursor past the items the stream withheld, and resumes from there`.

### `device/marker-moves-cursor`

When a catch-up or a held stream receives a live marker that names a cursor, a device MUST hold a cursor at or after the marker's.

**Reason:** the events between the last one taken and the marker are ones the device skipped or the credential withheld (`events/stream-live-cursor`), and a cursor left before them would stop short of the head on every catch-up and age out on a quiet slice.

**Tests:** `device/catch-up.test.ts › moves the cursor past the items the stream withheld, and resumes from there`, `› moves a held stream's cursor past the items it withheld`, `device/fidelity.test.ts › matches the marker that ends a replay whose items were withheld`.

### `device/marker-malformed`

If a live marker names no position, then a device MUST expire the copy.

**Tests:** `device/catch-up.test.ts › expires the copy when a live marker names no position`.

### `device/catch-up-report`

When a catch-up ends on its live marker, a device MUST report how many events it applied, how many it skipped and the cursor it reached.

**Tests:** `device/catch-up.test.ts › resumes at the stored cursor and applies what the stream carries`, `› skips an event at the version it holds that was stamped before the item it holds`, `› reports what a catch-up carried, and refuses one that stopped short`, `› moves the cursor past the items the stream withheld, and resumes from there`.

### `device/cursor-zero`

When a device hydrates an instance whose log is empty, a device MUST store the cursor `0`.

**Tests:** `device/catch-up.test.ts › resumes from zero after hydrating an empty instance, and applies the first event`.

### `device/cursor-zero-resumes`

While its cursor is `0`, a device MUST resume a catch-up from it and apply the first event the instance writes.

**Reason:** a cursor is too old only when the event after it has been retired (`events/catchup-too-old`), and `0` is the log's beginning rather than the absence of a cursor.

**Tests:** `device/catch-up.test.ts › resumes from zero after hydrating an empty instance, and applies the first event`, `device/fidelity.test.ts › matches the replay a cursor of zero gets against a log that begins at one`.

## A server restored to an earlier point

A restored server is one whose data directory was put back to an earlier copy: someone copied an old one over it, restored a volume or a disk snapshot, or went back to an earlier release with the copy of the database from before the upgrade (`instance/upgrade-copy-before`). `marfa restore` and `marfa backups restore` never make one. They add what the instance lacks, leave what it holds (`archive/restore-duplicate-kept`) and write their own events, so the log goes on (`device/restore-archive-not-expired`).

After a server is put back, Marfa always:

- **Keeps what a device hasn't sent** (`device/expire-keeps-queue`, `queue-and-verdicts/rehydration-keeps-queue`).
- **Asks before an app gives anything back.** What the server lost waits in the queue, blocked, until the person releases or withdraws it (`device/restored-kept`, `device/restored-kept-blocked`). A folder stops instead (`folder-setup/restored-stops`).
- **Keeps both texts of a note** where what the person releases meets other text (`device/restored-release-collision`, `device/restored-release-copy`).

Marfa doesn't promise that tidying done after the earlier copy was made comes back: moves to the bin, archives and links.

In three cases text can go without a notice:

- **A device was away for longer than the server keeps its event log,** 30 days by default. What it had already sent can go. For example, a tablet sends its notes and then lies in a drawer. The owner puts the server back to a copy from before those notes, and the tablet comes back six weeks later. The log no longer reaches back to what the tablet last read, so nothing tells a restore from notes that someone deleted. The device makes no guess: it fills its copy again without the notes (`device/refill-sweep`). In a synced directory the file stays on the disk, held (`folder-files/lost-item-unchanged-held`).
- **Two writers changed one note around the time the server was put back.** The text of one can go. For example, a note was edited after the earlier copy was made, and is open in an app when the owner puts the server back. An agent then edits the note, and the server gives the agent's text the version number that the app opened. The app's next save takes the place of the agent's text, which the person never saw. That text is then only in the item's history.
- **A backup went into a new install,** which isn't a restored server. What an app had sent since that backup can go. For example, a server's disk fails, and the owner restores last night's backup into a new install at the same address. A note that the phone sent this morning is in no backup. Once the phone is signed in to the new instance, it fills its copy again from there, without the note (`device/instance-marker`, `device/hydrate-replaces`). What the phone hadn't sent waits, blocked (`device/queue-other-instance-held`), and a synced directory stops with its files on the disk (`folder-sync/watch-instance-changed-stops`, `folder-setup/remove-instance-changed`).

In every other case a device keeps both texts, or stops and says so.

A restored server no longer holds what it took after the earlier copy was made, and its log gives the ids it gave after that point to other events. It can give a version it gave after that point to other content, so a device judges what the server holds by fingerprint (`versions/fingerprint-item`, `edges/fingerprint`, `tables/row-fingerprint`), never by a version or a time alone. A write's base is the version and fingerprint the copy held of what it changes when the write was queued, or the outcome the server answered for the write before it (`device/receipt-dependent-base`); the base is proven where the server holds that version with that fingerprint, now or in its history, and unproven otherwise. What a device keeps of a write it can put back after a restore is the write as sent, its base and its outcome (`device/receipt-keeps-base`). A copy taken before devices kept fingerprints holds none, and is compared by number and time as before (`device/fingerprint-missing-compared`). Two servers on copies of the same data can each take an exact write at the base they share, and neither can refuse it.

### `device/resume-names-fingerprint`

When a device opens the event stream, a device MUST send in `X-Marfa-Cursor-Fingerprint` the event fingerprint the copy holds for the event at the cursor it opens at, or `none` where it opens at no cursor or holds no fingerprint for it.

**Reason:** the server compares the fingerprint with the event its log holds at the cursor, whatever the key may read (`events/resume-fingerprint-other`), so a server restored to an earlier point that has since written past the cursor only in types the key does not read is found too. The copy keeps the fingerprint with its cursor: the `event_fingerprint` of the last event it took, or the `cursor_fingerprint` of the marker that moved the cursor (`events/fingerprint-marker`). The header also asks for that marker member, so a stream opened with no cursor sends `none`.

**Tests:** `device/server-restored.test.ts › asks the stream from the last event it took, naming that event's fingerprint`, `device/server-restored-live.test.ts › keeps an item the stream showed where the restored server has written past the copy's cursor only in types a narrow key does not read`, `› keeps an item the stream showed where a held stream opens on a restored server that has written past the copy's cursor only in types a narrow key does not read`, `› keeps an item the stream showed where the restored server has written past the cursor a narrow key's copy keeps for an upgrade's refill`, `› catches up and follows a server that was not restored, where other clients write only types the narrow key does not read`, `device/catch-up.test.ts › leaves the cursor at the last applied event when the stream ends early`, `› applies each event on a held stream as it arrives, and resumes from its cursor when the stream drops`.

### `device/resume-checked-required`

If a device sent an event fingerprint and the stream's `stream_cursor` carries no `resume_checked`, then a device MUST end the catch-up, the held stream or the hydration whose log read (`device/hydrate-log-checked`) opened it `stream_incomplete` before it takes an event from that stream or clears the copy.

**Reason:** a proxy that drops the header leaves a server that compared nothing (`events/resume-checked-absent`), which would read a restored log as the same log. A `resume_checked` of `false` says the log no longer holds the event at the cursor (`events/resume-fingerprint-retired`). For a copy outside a folder, the stream is taken as any other, so a log aged past the cursor ends it as `device/expire-aged-cursor` says. For a folder's copy, a device takes no event from it (`folder-setup/restored-last-event-gone`).

**Tests:** `device/server-restored.test.ts › ends the catch-up and keeps the copy where the stream does not say it compared the fingerprint`, `› ends the held stream and keeps the copy where the stream does not say it compared the fingerprint`, `device/server-restored-live.test.ts › reports no restore where retention has removed the event at the copy's cursor`, `device/server-restored-reach-live.test.ts › ends the hydration and keeps the copy where something on the way strips the fingerprint header from the log check`.

### `device/marker-fingerprint-required`

If a `stream_cursor` or a `stream_live` of a stream the device opened carries no `cursor_fingerprint`, then a device MUST end the hydration, the catch-up or the held stream `stream_incomplete` before it takes another event from that stream.

**Reason:** every stream the device opens sends `X-Marfa-Cursor-Fingerprint` (`device/resume-names-fingerprint`), and a server that receives it carries `cursor_fingerprint` on both markers (`reach/marker-body-fingerprinted`), so a marker without it answers a request that something on the way stripped of the header. A copy that holds no fingerprint would otherwise never get one, and would compare nothing for good.

**Tests:** `device/server-restored.test.ts › ends the catch-up and keeps the copy where a marker carries no cursor_fingerprint`, `device/server-restored-live.test.ts › ends the catch-up and keeps the copy where something on the way strips the fingerprint header`.

### `device/resume-unchecked-kept`

When a device ends a stream `stream_incomplete` under `device/resume-checked-required` or `device/marker-fingerprint-required`, a device MUST keep the copy.

**Reason:** nothing says the server was restored, only that it compared nothing, so the next stream that reaches it whole compares again.

**Tests:** `device/server-restored.test.ts › ends the catch-up and keeps the copy where the stream does not say it compared the fingerprint`, `› ends the held stream and keeps the copy where the stream does not say it compared the fingerprint`, `› ends the catch-up and keeps the copy where a marker carries no cursor_fingerprint`, `device/server-restored-live.test.ts › ends the catch-up and keeps the copy where something on the way strips the fingerprint header`.

### `device/stream-again-not-applied`

When a stream carries an event at or before the device's cursor, a device MUST NOT apply it.

**Reason:** a copy that holds no event fingerprint for its cursor asks the stream from the event before the last one it took (`device/fingerprint-missing-resumes-before-last`), and a stream can carry an event at the cursor again.

**Tests:** `device/server-restored.test.ts › applies no event at or before the cursor of a copy filled since it last took one`.

### `device/expire-log-went-back`

If the server answers a stream the device opened `409 log_went_back`, then a device MUST end the catch-up or the held stream `copy_expired`.

**Reason:** the server holds another event at the copy's cursor (`events/resume-fingerprint-other`), or a log that ends behind it (`events/resume-fingerprint-ahead`): it was restored to an earlier point, and the events the copy took after that point are not the ones it holds. The server compares before it answers what the key may read, so a restored server that has since written only types the key does not read is found too. The next hydration reports `head_past_log` and keeps what the copy held that the server lost (`device/restored-kept`).

**Tests:** `device/server-restored.test.ts › expires the copy where the server holds another event at its cursor`, `device/server-restored-live.test.ts › keeps an item made since the backup where the restored server has written past the copy's cursor`, `› keeps an item the stream showed where the restored server has written past the copy's cursor only in types a narrow key does not read`, `› keeps an item the stream showed where a held stream opens on a restored server that has written past the copy's cursor only in types a narrow key does not read`, `› puts back an edit, a link and a table row the stream showed, where a catch-up meets a restored server's log that starts right after the copy's cursor`.

### `device/expire-write-lost`

If a catch-up or a held stream reaches the head, and the device keeps the answer to a write from this device (`device/receipt-unshown-kept`) that the server no longer shows, and no event the device took since showed that write, then a device MUST end the catch-up or the held stream `copy_expired`.

**Reason:** a server restored to the point the copy's cursor holds gives a log level with the cursor, so the stream itself shows nothing the server lost. The device reads the item or edge of each such write once for each stream, after the replay. A check a folder makes before it sends takes no event, so it is made again (`folder-setup/restored-check-made-again`). A create or an edit is lost where the server lacks the item, or neither the item nor its history holds the version with the fingerprint the answer gave. An edge write is lost as `device/lost-edge-write` and `device/lost-edge-delete` give. A restore or a transition keeps the version, so it is lost where the server holds the item at the same version with an earlier time. An item delete is lost where the server holds the item out of the bin at a version before the delete's, or at the delete's version with a `restored_at` that is `null` or no later than the delete's time (`device/receipt-bin-time`): any write moves `updated_at`, and only leaving the bin moves `restored_at` (`items/restored-at`). An item at a later version was edited since, and that edit can be the person's own on the restored server, so it does not show the delete lost. A transition into the bin counts as an item delete, and a later move out of the bin by this device ends what the device keeps of the delete before it. An event shows a create or an edit only where it names the version and fingerprint the answer gave, since a restored server gives a later version and time to content that never held the write, and a delete only by its own `item.trashed`, `item.purged` or `edge.deleted`, since a trash and a restore keep the version. An `item.purged` or `edge.deleted` is no exception: it carries the row as the server held it, so a purge at another version, or with other content, can be a restored server's, whose row never held the write, and each write the purge does not name stays unshown until its own event or the read. The purge of a write whose answer gave no fingerprint shows it where it carries a version no earlier. Neither shows anything unless the row it carries has the `created_at` of the row the copy holds or set aside under that ID, where there is one, since a server's clock can step back but a write made again under the ID after the purge starts another life. An event or a purge the device took before it recorded the answer shows the write as `device/receipt-event-taken-first` gives. A write the server answered as changing nothing has no event of its own (`versions/unchanged-silent`, `edges/id-repeat-silent`), so what the copy held when the answer came shows it, as `device/receipt-unchanged-held` gives. An `item.trashed` shows an item delete only at or after the time of the delete, so another client's trash at the same version before it does not. A read under `device/read-back-missing-kept` counts as a write the server answered. A tag write alone keeps no record to read, so a restore that lost only tags is found only by the log. The content a write left in the copy stays until an event or a read shows the write (`device/unretired-write-kept`), so a version thinned from the server's history before the read shows the write as lost, and the person decides. A server that withholds from the key a purge's event, or a write's own event before a purge at a later version, reads as one that lost the item.

**Tests:** `device/server-restored-shown-live.test.ts › keeps the newest edit of an item purged on a restored server %s`, `› keeps the newest weight of an edge deleted on a restored server`, `› takes the edits as shown and queues nothing of an item another client %s, with no restore`, `device/server-restored.test.ts › ends the catch-up where the server no longer holds an item it accepted from this device`, `device/server-restored-live.test.ts › keeps an item made since the backup, blocked until released, where the copy had not caught up past it`, `› puts back an edit the restored server lost to an item it still holds`, `› removes again an edge the restored server holds after this device deleted it`, `› puts back in the bin an item the restored server holds out of it after this device trashed it`, `› keeps an item made since the backup, with an edit the restored server refused before the copy expired waiting on its create`, `› reads no item again after this device trashed it and another client took it out of the bin`, `device/server-restored-answers-live.test.ts › takes a note another client took out of the bin before the device heard its own move there for no restore`, `› finds a restore that lost a note's move into the bin, where another client tagged the note %s`, `› stops a folder whose file's delete the restored server lost, where another client had tagged the note`, `device/contract.test.ts › keeps an item a 404 naming no contract says is gone, since a proxy's says nothing of the server's items`.

### `device/expire-rows-lost`

If a catch-up or a held stream reaches the head, and the device keeps the answer to a row write from this device (`device/receipt-unshown-kept`) whose batch no `rows.changed` event the device took since has carried, and `device/rows-judged-by-batches` takes the write as lost, or takes it as neither held nor lost and the server now lacks a row that write put or patched, or holds it, at any version, with a fingerprint other than the answer gave, or holds a row that write deleted, then a device MUST end the catch-up or the held stream `copy_expired`.

**Reason:** a server restored to the point the copy's cursor holds gives a log level with the cursor, so the stream itself shows nothing the server lost. A restored server gives a row a version again from its clock (`tables/row-version-time`), so a lost row comes back at a later version than the answer gave, and the fingerprint, not the version, says whether the server holds the values this device wrote. The device reads the rows only of a write the table's batches say nothing of, only where that write is this device's last to the row, and only where no hydration has passed the write's event. On a server that kept such a write, the `rows.changed` event of its batch comes before the event of any later write to the row, so a row another writer changed or put again since is shown by an event before any read, and a difference or a row present is the restore. A delete of a row only a waiting write made names no version or fingerprint (`device/table-write-delete-version-none`), so a deleted row is judged by its presence alone. An undo of a batch counts as a row write. The device reads those rows by id once for each stream, after the replay. A row write whose answer the device does not hold leaves nothing to read, so a restore that lost only that write is found only by the log.

**Tests:** `device/server-restored-live.test.ts › keeps the rows this device wrote and removed since the backup, blocked until released, where the copy had not caught up past them`, `› sends a row write queued before the restore once the kept rows are withdrawn, refusing none of it`, `device/server-restored-batches-live.test.ts › keeps the columns that patches before the restore set, wherever among three patches the restore comes`.

### `device/rows-judged-by-batches`

When a device judges a row write that the server answered and that no `rows.changed` event has shown, and the server lists the batches of the table (`tables/batches-list`), a device MUST take the write as held where the list names its batch, and as lost where it does not and either names an earlier batch or the server answered the write less than a day before.

**Reason:** neither the event log nor the row proves what became of one write. A hydration takes the log's head as its cursor and passes the events before it, another client can have changed the row, and a restored server can have answered a later write of this device to the same row, which left out what the earlier one set. A batch has an ID of its own, and the table's change log keeps it for at least a day, and longer than every batch before it (`tables/log-retention`), so a server whose log reaches back past the write and does not name its batch no longer holds it. The device judges each write by itself. Where the list does not reach the write, or the server lists none, as for an item in the bin, the write is neither held nor lost: at the head of a stream its row decides (`device/expire-rows-lost`), and at a comparison its content (`device/restored-rows-kept`), and a device that filled the copy past the write's event finds no restore by it. A write that changed no row has no batch (`tables/rows-batch-none`) and is never judged lost, but counts where a write before it was (`device/restored-rows-final`), an undo is a batch of its own and leaves the batch it undid in the list, and a write answered again under its idempotency key names the batch it first made. The device reads the list once for each table such a write names, at the head of a stream and before the fill that compares the table, and otherwise not at all. It reads back to the oldest write it asks about, and one page past it, since a server's clock can step back between two batches.

**Tests:** `device/server-restored-batches-live.test.ts › keeps nothing where the copy filled again before a catch-up and another client put the row, and goes on sending the table's writes`, `› finds no restore where another client changed the row after a write whose answer came once the copy had filled past its event`, `› keeps the columns that patches before the restore set, wherever among three patches the restore comes`.

### `device/expire-write-unreadable`

If the read of an item or edge under `device/expire-write-lost` or `device/restored-kept`, or of a table's rows under `device/expire-rows-lost`, is answered with a body that does not read as the item, the edge or a page of rows, or refused with a `4xx` status other than `401`, `404`, `408`, `425` or `429`, then a device MUST take each write from this device to that item, edge or table that the server answered before the read as one the server holds.

**Reason:** such an answer is about that one read, and a later read would answer the same, so a write the device cannot check does not end every catch-up for as long as the device keeps its answer, and does not end the hydration that compares it. The device reads it no more for those writes, removals included, and does not put it back after a restore.

**Tests:** `device/server-restored.test.ts › sets aside a write whose item the server answers %s, and reads it no more`, `device/server-restored-live.test.ts › sets aside a row write whose rows the restored server answers 400 validation_failed, and reads them no more`.

### `device/receipt-unshown-kept`

While no event, and no read after a stream's replay, has shown that the server holds a write from this device, a device MUST keep the server's answer to that write.

**Reason:** a copy whose cursor the log still holds catches up without a fill, so a write lost in a restore is found only by its answer. An owner can keep the log any length, or every event, so no span the device could set tells when the log stops replaying past the write. Once the log refuses the cursor, the fill in place keeps only what the answers the device still holds name (`device/restored-aged-cursor-checked`, `device/refill-sweep`), so an answer let go before a stream or a read showed the write loses it with nothing kept. Each stream that reaches the head reads every answer given before it opened that no event showed, and the read either shows the write, sets it aside (`device/expire-write-unreadable`) or ends the stream `copy_expired`, after which the fill compares the copy and the device keeps no answer as unshown, except one to an item the server does not give a folder (`folder-setup/restored-item-not-given`) and one to a row whose table is still to be compared. So the answers kept unshown are those to writes made since a catch-up or a held stream last reached the head: a device that catches up keeps a handful, and one that writes for months without catching up keeps one for each write it sent.

**Tests:** `device/server-restored-live.test.ts › keeps a write no event showed, where the device sees the restore thirty-one days after the server answered it`, `› keeps a write no event showed, made the day the device last saw the server`, `› finds a write a restore lost forty days after the server answered it, where the server keeps its log ninety days`, `› finds a write a restore lost four hundred days after the server answered it, where the server keeps every event`, `› finds a write a restore lost twenty-nine days after the server answered it`.

### `device/receipt-shown-kept`

When an event, or the read after a stream's replay, shows that the server holds a write from this device, a device MUST keep the server's answer to that write until 30 days after the server gave it.

**Reason:** the version and fingerprint of the device's last write to each item are what a fill in place checks after the log aged past the copy's cursor (`device/restored-aged-cursor-checked`). The span is fixed, so what the device keeps of shown writes stays the writes of the last 30 days, however long the log is kept. A shown write older than that is not compared, so a fill in place that comes later takes the server's copy over it.

**Tests:** `device/server-restored-live.test.ts › lets go of a write an event showed, where the device sees the restore thirty-one days after the server answered it`, `› keeps a write an event showed, where the device sees the restore the same day`, `› puts back an edit the stream showed where another writer moved the item on after the restore and the log aged past the copy's cursor`.

### `device/receipt-event-taken-first`

When a device keeps the answer to a create or an edit of an item or edge, and in the 30 days before, after it sent the write and while the write waited for its answer, it took an event of that row that carries the `created_at`, version and fingerprint the answer gave, or ended a hydration that brought the edge with them, or, where the answer gave no fingerprint, an `item.purged` or `edge.deleted` of that row carrying the `created_at` the answer gave and a version no earlier than the answer's, and since then it has neither found the server restored nor lost its place in the log, a device MUST take that write as shown (`device/expire-write-lost`).

**Reason:** a stream that takes the write's own event, or another client's purge, before the device records the answer leaves no later event to show the write. A write the server answered as changing nothing has no event of its own, and the event that shows it can come before the device sent the write, so `device/receipt-unchanged-held` judges it. Where another client then changed an edge, which keeps no history, or purged the row, the next catch-up would read the row as one a restore lost and expire the copy with a false notice. The write's own event shows it as any event does, and so does a purge that carries the version and fingerprint the answer gave. A purge of another version, or an event of other content or of another life, shows nothing, so a restore that lost the write is still found: other clients of a restored server can take the row past the answer's version and purge it there. A hydration that found a restore passes the event of a write the restored server took without reading it, and an edge has no history to show the write later, so the edge the hydration brought stands for the event. An answer with no fingerprint is judged by number. An event taken before the write was sent was made without it, so it cannot show the answer to a write that changed the row. A restore or a transition keeps the version, so of the events taken before the answer only a purge shows it. The device keeps an event it took only while a write to that row that it sent, or a create it sent under the row's `source_id`, which can land on an item of another ID (`items/natural-key-upsert`), or an edit it sent to be kept as that row, a conflicted copy (`device/conflicted-copy-door`), waits for its answer (a blocked or dead write still waits, to be released, and its answer can come from the server's key record), and for 30 days, as it keeps a shown answer (`device/receipt-shown-kept`); an answer recorded later is judged by the read after the stream's replay. An event taken shows the write only while the last event the device took from the log, which the server checks against the log (`device/resume-names-fingerprint`), is the one it took the event under: a server restored after the event gives this device's write sent again the same version, life and content on a log that does not hold the event, so the device drops every event it keeps when it finds a restore, when the log has aged past its cursor, and at a hydration that does not read the log on from that event (`device/hydrate-log-shows-writes`). An expiry keeps them, with the place in the log that the next hydration compares (`device/hydrate-log-checked`).

**Tests:** `device/server-restored-live.test.ts › %s for an update to %s whose %s the copy took before the answer, where the removal taken is %s`, `› %s where the copy took the update's own event before the answer and another client moved the edge on, where the event taken is %s`, `› reports a second restore that loses the edit sent again, where the copy took the edit's own event before its first answer`, `device/server-restored-shown-live.test.ts › queues nothing of %s, with no restore`, `device/server-restored-answers-live.test.ts › keeps nothing of a link's edit the restored server took, where another client changed the link between the fill and the answer`, `› takes a conflicted copy that another client deleted for good before its answer came for no restore`.

### `device/receipt-unchanged-held`

When the server answers a create or an edit of an item or edge `acknowledged: true`, and the copy holds the row at the version and fingerprint the answer gave, a device MUST take that write as shown (`device/expire-write-lost`), unless the device holds an answer to another write to that row that nothing has shown, or has only read the row at that version and has since neither taken an event of the row at that version or a later one nor reached the head of a stream it asked for after the read and that compared the copy's cursor with the log.

**Reason:** the server announces nothing for a write that changes nothing, so once the device has taken the event of the version the row stands at, no later event can show the write. Left unshown, the write would read as lost where another client then changed the item and purged it or moved it to the bin, whose history the server does not answer (`versions/history-missing`), and expire the copy with a false notice. The copy can hold that version for a weaker reason than an event. It can come from this device's own earlier write, which no event has shown: a restore that loses that write loses both, so both wait for the one event or the read. For an edge this matters most, because only its latest write is read (`device/lost-edge-write`). It can also come from a read ahead of the stream, such as the read after a refusal: the event of that version is still to come, so a restore can lose the version with nothing in the log to say so. While a hydration runs, the device takes no such answer as shown, since the hydration ends by comparing the copy. A row write that changes nothing (`tables/rows-put-unchanged`, `tables/rows-patch-unchanged`) is kept only behind an answer to an earlier write to the row, which still stands for the row (`device/restored-rows-final`).

**Tests:** `device/server-restored-shown-live.test.ts › queues nothing of an item %s, which another client then changed and purged, with no restore`, `› keeps an edit no event showed, saved again as it was, where a restore lost both and another client purged the item`, `› keeps a title saved as another client gave it, which this device had only read, where a restore lost it`, `› keeps a row no event showed, put again as it was, where a restore lost it`.

### `device/read-back-missing-kept`

When the read after an answer or a refusal finds no item or edge, the server's bin does not hold the item, the copy holds the item or edge at a version the server gave it, no create of it waits, the queue holds no removal of it after its last move out of the bin or create that waits, was taken or was refused as gone, and no refill has found it missing since an event or a read last brought it, a device MUST keep the item or edge until an event shows it purged or deleted, or a folder makes in the edge's place the edge a document line asks for.

**Reason:** a purge and a server restored to before the item or edge answer the same reads, and only the stream tells them apart. The check under `device/expire-write-lost` finds a restore. An item or edge this device removed, or one the server never held, is let go (`queue-and-verdicts/refused-item-absent`). An item another client took out of the bin has a `restored_at` later than the time of this device's move there (`device/receipt-bin-time`). A refill reads past the event that purged or deleted what it no longer finds, so no stream tells of it again, and kept it would read as a write a restore lost. A folder line whose edge move was answered that the edge is gone asks for the edge elsewhere, and the edge the folder makes there carries the gone edge's properties (`folder-documents/edge-move-gone-create`), so the gone edge goes with what would put it back after a restore: kept, it could stand in the way of the edge the line asks for, as a `parent-of` edge allows one parent.

**Tests:** `device/server-restored-answers-live.test.ts › makes again a note another client took out of the bin, where the person edited it once the server went back, their own move there %s`, `device/bin-live.test.ts › keeps an item neither a read by id nor the bin holds after its refused edit until the stream shows its purge`, `device/server-restored-live.test.ts › keeps an item made since the backup, with an edit the restored server refused before the copy expired waiting on its create`, `device/contract.test.ts › keeps an item a 404 naming no contract says is gone, since a proxy's says nothing of the server's items`, `device/folders-frontmatter.test.ts › makes the edge a line asks for where its move finds the edge deleted elsewhere`, `device/folders-frontmatter.test.ts › makes the edge a gone move's line asks for at the next drain, where the first one stops`, `device/server-restored-shown-live.test.ts › lets go of an item and a link another client removed once the edits a refill kept them for are refused, with no restore`.

### `device/hydrate-log-checked`

When a device hydrates a copy of the same instance that holds a cursor, whole or part-filled, or that it expired for a reason other than another instance, a device MUST read the server's log from the cursor the copy holds or held when it expired, with that cursor's event fingerprint, or from the event before the last it took where it kept no fingerprint (`device/fingerprint-missing-resumes-before-last`), or from the last event a read under `device/restored-checked-before-clear` took since, with that event's fingerprint, before it replaces that cursor or clears the copy, and take the copy as expired under `device/expire-log-went-back` where the log ends behind that cursor or holds another event there.

**Reason:** an expiry drops the cursor (`device/expire-drops-cursor`), and a copy that expired for another reason, such as a changed reach, would otherwise be cleared without finding a restore that came after it. A whole copy hydrated again, such as with another slice, and a copy a stopped hydration left part-filled, hold a cursor that nothing has compared since a restore, and the head that replaces it comes from the restored log. The device keeps the cursor, its fingerprint, the last event it took and the instance when it expires the copy, and forgets them once the hydration that read them clears or resumes the copy, so a hydration stopped after the read reads the log again. A read that records an event past the cursor with the receipts it shows is followed by one that compares that event, which finds a restore behind it. A log aged past the cursor shows no restore, as `device/resume-checked-required` says, and the hydration goes on. A cursor an expiry kept with neither its fingerprint nor the last event the copy took is not read, and a cursor before any event has nothing to compare, so only a read for what this device wrote (`device/hydrate-log-shows-writes`, `device/restored-checked-before-clear`) goes on after it.

**Tests:** `device/server-restored-fill-live.test.ts › keeps an item, an edit and an edge made since the backup where a whole copy is hydrated with another slice after the restore`, `› keeps an item, an edit and an edge made since the backup where a fill stopped part way, the server was restored and the copy is hydrated with another slice`, `device/server-restored-reach-live.test.ts › keeps an item made since the backup where a write after the backup changed the reach`, `› keeps an edit, a removal and an edge made since the backup where a write after the backup changed the reach`, `› keeps an item made since the backup where the restored server changed the reach before the device returned`, `› keeps an item the narrow key's device made since the backup where a write after the backup changed the reach`, `› keeps an item made since the backup where the copy's cursor holds no fingerprint, the reach changed and the restored server has written past the cursor`, `› reads no restore where the log has aged past the cursor the copy kept when the reach changed`.

### `device/hydrate-log-shows-writes`

When a device hydrates a copy of the same instance, other than a folder's, a device MUST take as shown (`device/expire-write-lost`, `device/expire-rows-lost`) each of its writes that an event of the server's log shows after the cursor `device/hydrate-log-checked` reads from and up to the head the hydration read.

**Reason:** a hydration takes the log's head as its cursor, so no later stream carries the events before it, and a write it passed has only the server's row to be judged by. A row the server answers doesn't show a write that another client's change followed: an edge keeps no history, the server answers none of an item in the bin (`versions/history-missing`), and a purge leaves nothing, so each would read as lost with no restore. A row write whose table the server no longer declares has not even that, and no list of batches either (`device/rows-judged-by-batches`). The device reads the log on only while an answer to a write is unshown, or a write it sent waits for its answer, for which it keeps the event (`device/receipt-event-taken-first`). The read is as long as the log since the cursor, which is at most what the server keeps. A copy that holds its cursor can catch up from it again, so the device records what the log showed only as it replaces that cursor: where the hydration ends before then, each write stays unshown, and a restore that follows still finds it. A copy an expiry took the cursor from can only hydrate, so there the device records each event that shows a write with the write, and the next read starts from that event and compares it. A restore or a transition keeps the version, and the log holds this device's own event of it, so another client's at the same version but another time shows nothing: it can be a restored server's. A log that no longer holds the event the read starts from proves nothing, and the comparison judges each write as after a log aged past the cursor. An event the device cannot read shows nothing and does not end the hydration, since a copy that met one can go on only by filling again; it can be this device's own, so the log then proves no write absent (`device/restored-checked-before-clear`).

**Tests:** `device/server-restored-shown-live.test.ts › queues nothing of %s, with no restore`, `› keeps the edit where the hydration ended at any of its requests, a restore then lost it and another client changed the item`, `device/server-restored-live.test.ts › keeps an item this device moved to another state where others moved, edited and purged it on a server restored behind the move, through a hydration of another slice before any catch-up`.

### `device/restored-kept`

When a device hydrates a copy it expired under `device/expire-log-behind`, `device/expire-log-went-back`, `device/expire-write-lost` or `device/expire-rows-lost`, or found restored under `device/hydrate-log-checked`, or that a refill clears under `device/refill-restart-clears`, `device/refill-restored-clears` or `device/schema-upgrade-refill-compares`, a device MUST queue a write for each item and edge the copy held, or that `device/shown-set-aside` adds, that the server does not hold as `device/restored-same-content`, `device/restored-edge-held` and `device/restored-edge-observed` take it held, for each item's tags and removal the copy held that the server lacks or holds at an earlier time, as `device/restored-tags-add-only`, `device/restored-state-kept` and `device/restored-own-metadata` allow, and an upload for each file such a write names whose bytes the cache holds.

**Reason:** the work a person did after the point the server was restored to is in the copy and nowhere else. The device keeps only what it held, and what a fill it began had replaced (`device/shown-set-aside`): an item the copy held in the bin or revoked is not created again, nor is one this device binned last, which is one the copy held at no later version than its last move into the bin and with a `restored_at` that is `null` or no later than the time of that move (`device/receipt-bin-time`), but one it took out of the bin last is, a purge is not put back, a removal is put back only where this device made it, and a copy built again from another instance keeps nothing. A read-only item is kept only from this device's own writes: what its source wrote there is the source's to write again. An item whose version and fingerprint the server holds, now or in its history, holds what the copy held, and what it holds since was written by another writer, so nothing of it is kept; a version or a time alone proves nothing, since a restored server gives both again to other content. Tags, the state and extensions keep no fingerprint, so whether the server lost one is judged by time; tags are only added back, and a state is put back only from the person's own kept write. A kept create names the source the copy held the item under (`device/restored-create-source`), so the item keeps its natural key, and a create under a source the key does not claim is blocked as any other is (`queue-and-verdicts/unclaimed-source-blocks`).

**Tests:** `device/server-restored-live.test.ts › keeps an item made since the backup, blocked until released, where the copy had not caught up past it`, `› keeps an item made since the backup where the server's log ends behind the copy's cursor`, `› keeps an item made since the backup where the restored server has written past the copy's cursor`, `› keeps an item made since the backup where the restored server has written past the cursor of a copy an upgrade keeps to refill`, `› puts back an edit the restored server lost to an item it still holds`, `› removes again an edge the restored server holds after this device deleted it`, `› puts back the tags the restored server lost from an item it still holds`, `› puts back in the bin an item the restored server holds out of it after this device trashed it`, `› keeps a file attached since the backup, with an upload of the bytes the restored server lacks`, `› keeps nothing of a change another client made at the version the copy held`, `› keeps an item made since the backup under a source its key claims, under that source`, `› keeps an item made since the backup under a source the restored key does not claim, blocked until it does`, `device/server-restored-reach-live.test.ts › keeps an item made since the backup where a write after the backup changed the reach`, `device/refill.test.ts › clears rather than fill again where the log ends before the head its refill started from`, `› clears rather than fill again where the server was restored before its refill began`, `device/server-restored-fingerprints-live.test.ts › keeps nothing of a read-only item made since the backup that this device never wrote`, `device/server-restored-answers-live.test.ts › makes again a note the person took out of the bin, where the copy had not read that back`, `› makes no note again that the person binned after %s, where the copy had not read that back`, `› makes again a note the person binned where another client then %s, and the copy had read only that`, `› %s a note another client took out of the bin before the device heard its own move there, where the server went back to before it %s and %s showed the note`.

### `device/shown-set-aside`

When a device finds the server restored after a hydration began to fill the copy and before one completes, a device MUST keep under `device/restored-kept` each item and edge that an answer it keeps names (`device/receipt-shown-kept`, `device/receipt-unshown-kept`), the edges a create carried and the conflicted copy a conflict made with that copy's edges included, and that the credential reads, as the copy held it when the first of those hydrations began, or, where the server answered a later write of its content from this device before the device found the restore, as that answer gave it.

**Reason:** the fill replaces the copy before its replay, or a later hydration, can find a restore, and the copy was the only record of what the server lost. A part-filled copy can hold the restored server's row, so the row from before the fill wins over it. An answer that comes during the fill can also be the restored server's, so it replaces the row only at a later version, or at the same version and fingerprint, and the answer to a move of state or a tag change changes only that state or those tags. The device keeps the ID of a conflicted copy with the answer, because the queue forgets it once the person clears the write. What remains is limited: a conflicted copy the device did not hold when the fill began is kept only where the fill brought it, because the answer gives its ID and not its content, as is an edge a create carried that the create's answer did not list, or that the copy had not taken from that answer when the fill began; an edge a create carried is not kept once another client moved it to another item; only this device's writes of the last 30 days are kept, not another client's work in the copy the fill replaced; an item outside the new slice is kept only until the hydration completes; and where the log has aged past the cursor, nothing shows the restore. An edge has no history, so one another client changed before a real restore can be kept although nothing was lost. An item another client edited and then purged before the point the server was restored to is kept too, as a create, because the log after the copy's cursor does not show the version set aside (`device/restored-purge-read`). The person can withdraw either.

**Tests:** `device/server-restored-fill-live.test.ts › keeps an item, an edit and an edge made since the backup where the server is restored during the fill`, `› keeps an item, an edit and an edge made since the backup where a fill stopped part way, the server was restored and the copy is hydrated with another slice`, `› keeps an edge a create carried where the server is restored during the fill, as where a catch-up finds the restore`, `› keeps the conflicted copy of this device's edit where the server is restored during the fill, as where a catch-up finds the restore`.

### `device/shown-let-go`

When a hydration completes and finds no restore, a device MUST NOT queue a write for an item or edge that another client edited, moved, deleted or purged while the device filled the copy, where an event had shown each write from this device to it.

**Reason:** the server holds, or held, this device's write, so nothing was lost. What `device/shown-set-aside` keeps is compared only once a restore is found and is let go when the hydration completes, and an `item.purged` or `edge.deleted` the hydration's replay takes lets its row go at once.

**Tests:** `device/server-restored-fill-live.test.ts › keeps nothing of an item another client edited, an edge it moved or an item it purged during a fill of a server never restored`.

### `device/shown-rows-set-aside`

When a device finds the server restored after the copy dropped the rows of a table, or replaced a row with a read of it, and before it let go of what it set aside of them, a device MUST keep under `device/restored-rows-kept` each row of that table that an answer it keeps names (`device/receipt-shown-kept`, `device/receipt-unshown-kept`) and that the credential reads, as the copy held it when it first dropped or replaced it, or as a later write from this device left it.

**Reason:** an expiry, a hydration, and a read that failed or was refused each drop a table's rows before the table fills again, a refused row write has the device read its rows again over the ones it holds, and the copy was the only record of what the server lost. A table can fill whole from a server restored since, so the row set aside wins over the one the copy holds until a stream that opened with the table whole has compared the copy's cursor with the log (`device/fingerprint-missing-resumes-before-last`) and reached the head with nothing lost. The device then lets the row go, and does so earlier where the stream brings another client's later change of a row the copy holds, a delete of the row or a purge of its item, where the copy no longer holds the table or reads it online, and where it no longer keeps an answer that names the row. An answer changes a row set aside only as this device's own later write, and the answer to an undo changes it only where the answers the device keeps show that the row stands as the undone batch left it, as the server requires of an undo (`tables/undo-conflict`). So a run of undos and redos, newest first, leaves the row set aside as the copy would hold it, and a server restored since, which can undo a batch earlier than this device's last write and answer with an older row, replaces nothing. A stream lets go of nothing where the log no longer holds the event at the copy's cursor. The device also sets aside the rows of a table that the server answers `404` for, because a server restored to before the item was made gives that answer. What remains is limited: where the device keeps no answer to the batch an undo names, because 30 days have passed or another client made the batch, the row set aside stays as it was, so a value the person undid can be kept, and the person can withdraw it, and a value put back by redoing past that batch can be lost; where this device wrote a row and undid the write after a restore it had not found, the row is left as the restored server answered; a row has no history, so one another client changed before a real restore can be kept as this device left it, although nothing was lost, and the person can withdraw it; and where the copy held neither the row nor its whole table when the server answered this device's patch of it, only the columns the patch set are kept, and nothing where the restored server lacks the row.

**Tests:** `device/server-restored-tables-live.test.ts › keeps the rows this device wrote since the backup where the copy expired and the server was restored before the table filled again`, `› keeps the rows this device wrote since the backup where the server was restored after a hydration ended and the table filled from it before a stream found the restore`, `› keeps the rows this device wrote since the backup where a catch-up after a hydration did not fill the table and the server was then restored`, `› keeps a row as this device's undos, newest first, left it where the copy had dropped the table and the server was restored to before them`, `› keeps nothing of a row whose batches this device undid, another client's included, before the copy filled again from a server never restored`.

### `device/shown-rows-let-go`

When a device fills again a table whose rows the copy dropped, and finds no restore, a device MUST NOT queue a write for a row that another client changed or deleted since, or whose item it purged, where an event had shown each write from this device to it.

**Reason:** the server holds, or held, this device's write, so nothing was lost. What `device/shown-rows-set-aside` keeps is compared only once a restore is found: where only an unshown write has the table compared, the row the copy holds is, since the one set aside can be older than another client's change.

**Tests:** `device/server-restored-shown-live.test.ts › queues nothing where another client changed the row before this device's next patch, and sends the table's later writes, with no restore`, `device/server-restored-tables-live.test.ts › keeps nothing of a row another client changed or deleted, or whose item it purged, before the table filled again from a server never restored`, `device/server-restored-shown-live.test.ts › queues nothing at a hydration after another client changed the row this device wrote, with no restore`.

### `device/rows-answered-since-hydration`

When a device fills whole a table whose rows it has not removed under `device/table-read-failed` since the last hydration, or finds as it fills one that the server has no such table, a device MUST NOT queue under `device/restored-rows-kept` or `device/restored-rows-undeclared` what a row write left that no event has shown and that the server answered after that hydration.

**Reason:** a row that another client changed again, after this device's write and before the fill read it, looks like one a restore put back. The copy's cursor is before the events of those writes, so a catch-up that comes next takes them, or finds a write the server lost (`device/expire-rows-lost`), which the hydration that follows puts back. Where another hydration comes before a catch-up, the fill after it compares them. A table the server no longer has says as little: the owner can have removed it after the write.

**Tests:** `device/server-restored-catalog-live.test.ts › queues nothing of a row it wrote to a table whose first fill failed, where the tables fill again before a catch-up`, `› keeps the row of a table whose first fill failed, through fills before a stream finds the restore`, `device/server-restored-shown-live.test.ts › queues nothing where another client changed it before the fill and the server %s the cursor of a page, with no restore`, `› keeps a patch and a delete once where a restore lost them before the fill and the server %s the cursor of a page`.

### `device/restored-checked-before-clear`

When a device hydrates a copy of the same instance that it clears or fills again for any reason other than those `device/restored-kept` names, a device MUST queue under `device/restored-kept` a write for each item and edge the server has lost of a write from this device that no event has shown (`device/expire-write-lost`, `device/restored-answer-judged`); for a copy built under another reach, only after it has read every event of the log from the cursor `device/hydrate-log-checked` kept on to the head the hydration read, taking each as a catch-up does, and only for an item or edge the credential reads.

**Reason:** a hydration that clears the copy for another reason, such as a changed slice, would otherwise drop work a restored server lacks before any stream found the restore. The device sets aside the items and edges those writes name, as `device/shown-set-aside` counts them, before the fill, compares each with the row the fill brings, and reads the server only for one the fill did not bring. A row the fill brought at an earlier point than the copy held is judged under `device/restored-refused-older`. Under another reach, a row the credential no longer reads answers as a row the server lost, and the stream that would have shown this device's writes ended `reach_changed` before it took an event. So the device first reads the log, only where a receipt is unseen: the server shows an event by the type its row had when the event was written, so a create, an edit, an edge or a row write of this device stays shown after another client moves the item to another type, moves the edge, deletes the row or purges the item. The read stops at the head the hydration read, so a write the server accepted after it stays unseen. The device records each event that shows a write in the transaction that marks the write's receipt seen, so a read that fails, that a credential ends, or a later hydration starts from there and compares that event. A read under the reach the copy was built under takes row writes too, since a later one under another reach starts after them. It waits for each frame, not for the whole read, and ends the hydration only after three reads in a row take no event. It then asks the server, not the key's maps, what the credential reads, since an app's credential has no maps it may read: one listing of each item type the unseen receipts name, and one count of the edge types where an edge receipt is unseen. It sets aside no item of a type the credential does not read, no edge of a type it does not read or from an item of such a type, and no table row of such an item. A type or an edge type that nothing registers is not one of those: the server answers a listing of a type the credential may read `unknown_type` (`search-and-filters/type-unknown`), and that type can be one registered since the point the server was restored to. So its items, edges and rows are set aside and compared as any other. Where the owner deleted the type instead, the log the device read shows its writes, and the server still answers the items (`types/orphan-read`). Where the log no longer holds the cursor or holds an event the device cannot read, or the copy kept no cursor, a copy built under another reach is not checked. What remains is limited: a credential that reads only some sources of a type, or only a subtype of it, reads the type; and a write whose item another client moved to another type, or whose edge another client moved to another from item, before the write reached the server, so that the write's event is withheld, answers as lost. The device keeps each as a blocked write that the person can withdraw. An item another client purged answers as lost where the device proves no purge of it under `device/restored-purge-read` or `device/restored-purge-replayed`: the log no longer holds the purge or the copy's last event, withholds the purge from the key, or ends before the purge, the read fails, or the purge is of another life, an earlier version, other content, or a later version over a row the read does not show at the version and fingerprint set aside, or the row holds a write of this device that keeps the version, which no frame shows. A `metadata.changed` shows a row at its version and fingerprint as an item write does. The device then keeps it as a blocked create that the person can withdraw. An edge another client deleted is kept in the same way where the device proves no deletion of it. A conflicted copy, or an edge of one, that an event showed before the copy's cursor is also kept where another client changed it and then purged or deleted it, because the read does not show it as set aside.

**Tests:** `device/server-restored-live.test.ts › keeps an item made since the backup through a hydration of another slice before any catch-up`, `device/server-restored-reach-live.test.ts › keeps, blocked server_restored, an item no event showed where the restored server's log still holds the copy's cursor and its reach changed`, `› queues nothing and keeps no item of a type the key no longer reads`, `› keeps nothing of an item, an edit and an edge this device sent before the reach changed, where no stream showed them`, `› keeps nothing of a row this device wrote before the reach changed, where no stream showed it`, `› keeps nothing of a row this device wrote that another client deleted before the reach changed`, `› keeps nothing of an item this device edited that another client moved to a type the key does not read, where %s`, `› keeps nothing of an edge this device made that another client moved to a from item the key does not read`, `device/server-restored-catalog-live.test.ts › keeps an item of the type, its edit, its link and its rows, that no event showed, in a slice of %s`, `› queues nothing of an item whose type the owner deleted, or deleted as they took it from the key`.

### `device/restored-purge-read`

When a hydration under `device/restored-checked-before-clear`, or one after a restore that keeps what `device/shown-set-aside` adds, does not bring an item or edge set aside, a device MUST NOT queue a write under `device/restored-kept` for that item or edge where one read of the server's log, from the last event the copy took before the hydration that set it aside up to the head the read opens with, holds that event at its id, no other event up to the copy's cursor, and after the cursor an `item.purged` or `edge.deleted` of the same row: the same `created_at`, at the version set aside with its fingerprint, or at a later version where the same read shows the row with that `created_at` at the version and fingerprint set aside in an item write, an edge write or a `metadata.changed`, after the cursor and before the purge; and where no write of this device that keeps the version, a move to another state, out of the bin or into it, was unshown when the device set the row aside or is unshown when the device reads the log.

**Reason:** the server answers a read of a purged item `404 item_not_found` (`items/purge-gone`), as a restored server that never held it does, so only the log tells a purge from a restore. The copy's last event at its id, with nothing after it that the copy would have taken, shows the log up to the cursor is the one the copy read; a server restored behind the cursor numbers other events there or holds none. A purge up to the head the hydration read, of a row whose write the log shows, leaves nothing to compare (`device/hydrate-log-shows-writes`); this read finds one after that head, as of a write a drain sent while the hydration ran. The device reads the log once, only where a row set aside was not brought, and from the event before the copy's last. Each event the read gives before it ends counts, and a read that its credential ended is read again once under a renewed credential (`device/stream-credential-ended-renews`). The row is told by its life, version and fingerprint, never by its time, since a server's clock can step back. A later version lets the row go only where the same read shows the row at the version and fingerprint set aside, as the comparison takes a later version a fill brings only where the item's history holds the one set aside: a server restored after the cursor but before this device's write holds the copy's last event, and other clients can then write the version set aside with other content, and past it. The device records the cursor and the last event when it first sets rows aside, before the fill forgets them, or those an expiry kept (`device/hydrate-log-checked`). A tag or extension write keeps the version (`versions/metadata-keeps-version`) and its `metadata.changed` carries the item (`events/metadata-event`), so it shows the row as an item write does; after a copy took its own edit's event more than 30 days before it recorded the answer (`device/receipt-event-taken-first`), it can be the only frame past the cursor that does. A write that keeps the version also keeps the fingerprint, which does not cover the state (`versions/state-keeps-version`), so another client's frame matches the row as the copy held it before that write, and nothing in the log proves the server held it. The device records which rows hold such a write when it sets them aside, since an event the fill replays can show the write before the purge is judged: a later frame at the same version and fingerprint by its time, and the purge itself by its life. A move into the bin that nothing proves keeps nothing more: the comparison keeps nothing of an item this device moved to the bin that the server no longer holds.

**Tests:** `device/server-restored-live.test.ts › keeps nothing of an item another client purged after this device edited it, through a hydration of another slice before any catch-up`, `› keeps nothing of an item another client edited and then purged after this device edited it, through a hydration of another slice before any catch-up`, `› keeps an item another client wrote and purged past this device's edit on a server restored behind that edit, through a hydration of another slice before any catch-up`, `› keeps an item this device moved to another state where others moved, edited and purged it on a server restored behind the move, through a hydration of another slice before any catch-up`, `› keeps nothing of an item another client tagged, edited and purged after this device edited it, where the copy took its edit's event before the answer`, `device/server-restored-reach-live.test.ts › keeps nothing of an item this device edited that another client purged before the reach changed`.

### `device/restored-purge-replayed`

When a hydration's own replay takes the `item.purged` or `edge.deleted` of an item or edge the hydration set aside under `device/restored-checked-before-clear`, a device MUST NOT queue a write under `device/restored-kept` for that item or edge where the hydration brought it at the version and fingerprint set aside, the event's row has the same `created_at`, at the version set aside with its fingerprint or at a later version, and no write of this device that keeps the version, a move to another state, out of the bin or into it, was unshown when the device set the row aside.

**Reason:** a fill that brings the row as the copy set it aside reads a server that holds this device's write, and the replay is that server's log after the fill, so the purge removed what the copy holds, or a later version made over it; the read under `device/restored-purge-read` proves the same where it succeeds. A row the fill did not bring, or brought at another version or content, is proved only by that read. A hydration that found a restore lets go of nothing for a purge its replay takes, and counts no write shown by it, since a purge on a restored server says nothing of the work it lost. A fill that brings the version and fingerprint set aside does not show a write that keeps both, so a row holding one is proved by neither, as `device/restored-purge-read` says.

**Tests:** `device/server-restored-live.test.ts › keeps nothing of an item another client purged after the hydration brought it, where the replay carries the purge and the log cannot be read`, `› keeps an item another client purged during the replay of a hydration that found a restore`, `› keeps an item this device moved to another state where others moved and purged it on a server restored behind the move, after the hydration brought it, where the log cannot be read`.

### `device/restored-read-together`

When a device compares under `device/restored-kept` or `device/restored-checked-before-clear` three or more items that the hydration did not bring, a device MUST read them in requests that name up to 100 of them, and by itself only an item that those requests do not settle.

**Reason:** a device can hold far more items that a restored server lacks than its credential may send requests in a minute (`keys-and-oauth/credential-rate-cap`). A hydration that the limit ends compares from the first row again, so one that reads each row by itself never completes. `POST /items/lookup` answers an item in every state (`search-and-filters/lookup-every-state`), so an item it leaves out is one a read of it answers `404`, but for a hidden one (`search-and-filters/lookup-system-left-out`), which the device asks the bin for, as it does each item where the lookup is refused. A lookup names no reach, so `POST /items/bulk-get` under the hydration's reach comes after it and shows that the credential reads what it read before. A row of an answer that does not read costs no other row: the device reads that item by itself, as `device/expire-write-unreadable` states. The device reads an item the server lacks once, unless the server answered a write to it since the hydration began.

**Tests:** `device/server-restored-many-live.test.ts › fills again in one hydration within its request limit where the restored server lacks many more items and links than that`, `› takes each item and link read with others as a read of it alone would, one that does not read among them`, `› fills again within its request limit under a key that reads one namespace, where the restored server holds nothing of the slice`.

### `device/restored-edge-unlisted`

When a device compares under `device/restored-kept` or `device/restored-checked-before-clear` an edge that the hydration did not bring, of a type the slice names or held at its first version, a device MUST take the server to lack the edge, without a read of it, where the server lacks either of its ends or, for a type the slice names, the hydration listed its from item and brought its to item.

**Reason:** an edge at its first version needs both the ends it was made with, and a hydration lists every edge of a type the slice names whose from item the credential lists. Any other edge can have moved to an item that the hydration did not list, or have been put back with an end since it listed the edges, so the device reads it by itself. An edge that another device put back in those seconds between two items the hydration did bring is still taken as gone: only a read of every edge would find it, and a device can hold more of them than its credential may send requests.

**Tests:** `device/server-restored-many-live.test.ts › fills again in one hydration within its request limit where the restored server lacks many more items and links than that`, `› takes each item and link read with others as a read of it alone would, one that does not read among them`, `› keeps no link that another client moved to an item outside the slice after the restore`, `› keeps no item or link that another device put back once the hydration had listed the links`, `› fills again within its request limit where the links it lost all start at two items outside the slice, one of them lost too`.

### `device/restored-refused-older`

When a hydration brings an item or edge at an earlier version or time than the copy holds it, or at the copy's version with another fingerprint, a device MUST queue under `device/restored-kept` a write for that item or edge where the server does not hold it as `device/restored-same-content`, `device/restored-edge-held` and `device/restored-edge-observed` take it held.

**Reason:** a fill keeps the copy's later row over an earlier one the server gives, so without a check the copy keeps work the server lost with nothing queued, and the next write to it replaces that work on the server. A hydration that finds no restore compares nothing it set aside for a write the stream already showed (`device/shown-let-go`), and a restore whose new writes age the log past the copy's cursor and its last event reads as a cursor aged out (`device/expire-aged-cursor`), which fills the copy in place. So the earlier row counts as a sign the server went back, whether or not the stream found a restore. The device reads the server once for each such row. A write answered while the fill read past its row brings an earlier row too; where the server holds the row as the copy does or later, the copy takes the server's row and nothing is kept. A read that says nothing of the row is set aside (`device/expire-write-unreadable`). The hydration reports nothing more: what is kept shows only in the queue.

**Tests:** `device/server-restored-live.test.ts › puts back an edit the stream showed where the restored server's log has aged past the copy's cursor`, `device/refill.test.ts › puts back the item a refill in place lists at an earlier version than the copy held where the server holds it there`, `› takes the item a refill in place lists at an earlier version than the copy held where the server holds it later, keeping nothing`.

### `device/restored-aged-cursor-checked`

When a device fills a copy in place because its cursor aged out (`device/expire-aged-cursor`), or one whose cursor names an event the log no longer holds (`events/resume-fingerprint-retired`), a device MUST queue under `device/restored-kept`, before the fill replaces it, a write for each item the copy holds at the version and fingerprint the server answered for the last write from this device to that item whose answer it keeps (`device/receipt-shown-kept`, `device/receipt-unshown-kept`), where neither the item the fill brings nor that item's history holds that version and fingerprint.

**Reason:** a write the stream showed retires its answer, so what is left of it is the version and fingerprint of the device's last write to each item, which the device keeps for 30 days once it is shown (`device/receipt-shown-kept`). A shown write this device made more than 30 days before is not checked. A server restored to before that write, on which another writer then reached a later version, gives the fill a later version and time with no sign of the write, and a fill that took it would drop the person's work with nothing queued (`device/restored-refused-older` sees only an earlier row). A log that starts right after the cursor shows a restore only where the server kept a fingerprint of the event at the cursor (`events/resume-fingerprint-kept`). Where it kept none, the log goes on from the cursor and compares nothing, so it says as little of a restore as one aged past it. An item whose copy holds another writer's version holds nothing of the person's, so the check passes over it, but for one read ahead of the log (`device/restored-answer-judged`), and a version thinned from the server's history keeps nothing blocked that the person did not write. An item another writer moved on from the copy's version holds that version in its history, so it is taken and nothing is kept; one whose history was thinned past it is kept as `device/restored-same-content` keeps it, and the person decides. The device reads the history only of such an item that the fill brings at another version or fingerprint than the copy holds.

**Tests:** `device/server-restored-live.test.ts › puts back an edit the stream showed where another writer moved the item on after the restore and the log aged past the copy's cursor`, `› puts back an edit the stream showed where another writer moved the item on after the restore and the log starts right after the copy's cursor, when the copy is filled again`, `› takes an item whose history holds this device's edit when the log aged past the copy's cursor, and keeps nothing`.

### `device/restored-answer-judged`

When a device other than a folder's compares a copy under `device/restored-kept` or `device/restored-checked-before-clear`, a device MUST take as lost each of its own creates and edits of an item or edge that no comparison has put back since and that no event has shown, or whose answer the copy has yet to take, or that changed an item the device last read ahead of the log, or an edge it last read so that the server holds at no later version, and was not kept as a conflicted copy, or, once it has found the server restored, that left the row it set aside at its version or a later one or an edge the server holds at no later version, where neither the server's row, the item's history nor a later write the server holds that was made from it shows the version and fingerprint its answer gave, and the server was found restored, holds the row at no later version, lacks the item, or the conflicted copy it kept the edit as, while its log no longer holds the last event the device took, or has no event of the write in a log the device read whole after the answer.

**Reason:** each answer stands by itself, because the row the copy holds can be another: the one from before the write, where the drain ended before it read the write back, or another client's at the same version. Compared alone, that row drops the write without a word. A row is read ahead of the log where a read or an answer outside a fill gave it, such as the read after a tag or of a pin, and no event of it at that version or a later one has come since, nor has a stream opened later reached the head with its cursor compared. A restored server can have given such a row, or let it go from the slice, before the device finds the restore, so it says nothing of an edit that an event had shown before. The events a fill takes can be the restored server's too, so they settle none. A log is read whole where it still holds the cursor `device/hydrate-log-checked` reads from and the device could read every event up to the head, so it has an event of each write the server took since. A log aged past the cursor, one with an event the device cannot read, or an answer given after the read began proves nothing of a row the server holds, and an edge another client changed since is then taken as held, since it has no history. Where the copy has yet to take an answer, it holds nothing the write left, even once an event has shown it, and the fill lets the row go where it is outside the slice. An item leaves a server only when it's deleted for good or a restore takes it back, and a log that still holds the device's last event proves the restore didn't. Where the log no longer holds it, the device can't tell the two apart, and it keeps the write, which the person can withdraw. The device reads the row and the history too, because the event of an answer it recorded late can be behind the cursor. A write already put back is not offered again, whether it still waits or the person withdrew it. One of the same row that the server still held then is not put back by it, so a later restore that loses it finds it. An edge write that an event had shown and that another client had written over in the row set aside, or whose edge the copy has let go, is not lost while the server holds a later version: laid again, it would put older text over newer.

**Tests:** `device/server-restored-answers-live.test.ts › keeps an edit the server lost where another client edited the item since, filled again %s`, `› keeps nothing of an edit of %s the server still holds that another client changed since, filled again with %s`, `› keeps an edit of a link the log had shown, where the copy then took another client's at the same version`, `› keeps an edit of a link the server lost, where the copy had not read it back`, `› keeps nothing of a link's edit the server still holds that another client changed since, where a fill that couldn't read the log whole was cut short`, `› lays nothing of a link's edit that another client had written over, where the server %s them`, `› keeps what a create changed in the item its key already named, but not what the person wrote over since`, `› keeps an edit of an item the server lost where the person edited the item again before the copy found the restore`, `› offers at the first fill a %s, made under a source key and not read back, that a restore loses %s`, `› offers a task outside the slice that a restore loses, made under a source key, shown by the stream and not read back, where the connection drops before the comparison ends`, `› offers nothing of a create not read back whose item another client deleted for good %s the device's last event, with no restore`, `› keeps an edit the stream had shown, where %s had the device read the item before it found the restore%s`, `› keeps an edit the stream had shown, where the restored server answered the read still owed after it and its log aged past the copy's cursor`, `› keeps an edit the stream had shown, where a read let the item go from the slice before the device found the restore`, `› lays nothing of a link's edit the stream had shown over another client's later one, where the device read the link and let it go before it found the restore`, `› keeps nothing of an edit the stream had shown that the restored server still holds %s, where the device read the item before it found the restore`, `› offers a lost edit no second time after another restore, where the first offer %s`, `› offers what a create changed in the item its key already named no second time after another restore`, `› offers an edit of a link the server still held when it offered a later one back, once another restore loses both`.

### `device/restored-answer-laid`

When a device takes writes to an item or edge as lost under `device/restored-answer-judged`, a device MUST queue under `device/restored-kept` one write that holds what they changed and no later write of this device to it did, answered or waiting, laid in the order the server answered them on the row it puts back, or, where it puts none back or another client changed the edge after the version the earliest of them was made from, on the server's own row.

**Reason:** the row the copy held is the start where there is one, because it also holds what the person saw of other clients' changes. The server's row holds what other clients wrote since, and only the fields this device wrote may replace it: a whole edge put back from the copy would write another client's older text over its newer. What the person wrote over since is not work the restore lost, and laid last it would replace the newer text.

**Tests:** `device/server-restored-answers-live.test.ts › keeps an edit the server lost where another client edited the item since, filled again %s`, `› lays only its own field of a link over the newer text of another client`, `› lays nothing of an edit of a link over what the person wrote there since, where a second restore lost both`, `› keeps what a create changed in the item its key already named, but not what the person wrote over since`, `› takes away again what a whole edit had left out`, `› offers a create with tags once, where the item its key already named never took it`, `› offers nothing of a lost edit of %s that the person typed over before the copy found the restore, and sends what they typed`, `› keeps a lost edit of a title made after one that still waits, where an older offer was released in between`.

### `device/restored-answer-base`

When a person releases an edit laid on the server's row of an item under `device/restored-answer-laid`, a device MUST send only the fields it changed of that row, with no `conflict`, naming the version and fingerprint the earliest of the lost writes was made from, or, where it kept none, the version before the one the answer gave with the fingerprint the device gives it, or that row unless it was written since that answer, where the server's item or its history holds them, and otherwise keep the item as a conflicted copy (`device/conflicted-copy-door`).

**Reason:** the server merges the edit with what other clients changed since that base. It refuses a field that both changed (`versions/stale-collision`), and the device then keeps a conflicted copy (`device/restored-release-collision`), so neither value is lost. The other fields are the server's own, and sent from that base each would be refused the same way (`versions/collision-same-value`). A row written since the answer can be at a version that another client's lost write had reached, so its content says nothing of what the person's edit was made from.

**Tests:** `device/server-restored-answers-live.test.ts › keeps an edit the server lost where another client edited the item since, filled again %s`, `› keeps both titles where another client set it too %s`, `› puts back only what a whole edit changed, beside another client's newer body`, `› offers once, as an edit, what a create changed in the item %s had made under its key, and keeps another client's newer title, where the copy %s`, `› keeps what the person typed over two lost edits of a body the note never had, where both are released at once`.

### `device/restored-copy-again`

When a device takes as lost under `device/restored-answer-judged` an edit the server had kept as a conflicted copy, and did not set that copy aside, a device MUST queue under `device/restored-kept` a create of the copy, under the ID the answer gave and with the tag `conflicted-copy`, that holds the server's item with the edit laid on it, where the server lacks the copy and neither this device nor an event it took has purged it.

**Reason:** the edit was in the conflicted copy alone. Laid on the item, it would replace the text the server had kept there, or what the person wrote there since.

**Tests:** `device/server-restored-answers-live.test.ts › makes again the conflicted copy the server had kept an edit as, beside a later edit of the item%s`, `› makes no conflicted copy again that was deleted for good before the restore`, `› makes no conflicted copy again that this device deleted for good, where the copy had not read that back`, `› brings back no conflicted copy another client deleted for good, where the device read the item before it found the restore`.

### `device/restored-kept-refused`

When a device queues a create under `device/restored-kept`, a device MUST queue again, under `device/restored-kept-blocked`, each write to that item or edge the server refused `item_not_found` or `edge_not_found`.

**Reason:** a write sent to a restored server before the device found the restore is refused because the server lost the item or edge, so it is the person's work and waits on the create that puts the item or edge back (`device/restored-kept-first`). A row write is not queued again.

**Tests:** `device/server-restored-live.test.ts › keeps an item made since the backup, with an edit the restored server refused before the copy expired waiting on its create`.

### `device/restored-waiting-replace-unread`

When a device makes a tag replace wait on a create queued under `device/restored-kept`, a device MUST remove the tags the replace read (`queue-and-verdicts/replace-tags-names-read`) from it.

**Reason:** the server lost the item those tags were read from, and the create puts it back without them, so a replace that named them would be refused as a conflict with work the person already made.

**Tests:** `device/server-restored-live.test.ts › sends a tag replace the restored server refused, once its item is made again, naming no tags it read`.

### `device/restored-waiting-extension-unread`

When a device makes an extension write or delete wait on a create queued under `device/restored-kept`, a device MUST remove the revision the write read (`queue-and-verdicts/extension-names-read-revision`) from it.

**Reason:** the server lost the item that revision was read from, and the create puts it back with no extensions, so a write that named it would be refused as a conflict with work the person already made.

**Tests:** `device/server-restored-live.test.ts › sends an extension write the restored server refused, once its item is made again, naming no revision it read`.

### `device/restored-trash-named`

When a device queues under `device/restored-kept` the trash of an item whose last trash or restore from this device was a `trash_named_item`, a device MUST queue it as a `trash_named_item`.

**Reason:** an ordinary delete queued in its place would take what the person's trash left.

**Tests:** `device/server-restored-live.test.ts › puts back a trash that named an item alone as one, from what the copy held of it`, `› puts back a trash that named an item alone as one, where only the answer to it remembers the trash`.

### `device/restored-held-states`

When a device first sets aside what its copy holds for a comparison under `device/restored-kept`, and it keeps the answer to a removal of an item of its own (`device/receipt-shown-kept`, `device/receipt-unshown-kept`), a device MUST record the state and `updated_at` of every item the copy holds, as the person has them with this device's own writes, other than a move into the bin the server has answered and no event has shown, read-only and `system.` items included.

**Reason:** the rows set aside leave out `system.` items, which no device writes as items (`items/system-types`), and before a fill in place every row no unseen write names, so only this record tells an item the copy did not hold from one it did not set aside (`device/restored-trash-kept-out`, `device/restored-trash-reaches-kept`). A read-only item is locked only in a client's view (`items/read-only-true`): any client can still trash and restore it. A later set-aside before the same comparison may hold what a fill brought, so the first is kept. A comparison that set nothing aside takes the record from the copy as it stands when it judges a removal. A move into the bin that no event has shown is laid over what the server gave after it, such as the item another client took out of the bin.

**Tests:** `device/server-restored-live.test.ts › puts back this device's delete as a trash of what it took that nobody took out of the bin since`, `› puts back this device's delete of a read-only item another client restored and trashed alone since as a trash of it alone`, `device/server-restored-fingerprints-live.test.ts › puts back this device's delete whose read-back the restored server answered with the row from before it, with what it took`.

### `device/restored-held-reaches`

When a device records the items its copy holds under `device/restored-held-states`, a device MUST record each item a trash of one of them would reach through a `cascade` edge or a `with-hosts` edge the copy holds.

**Reason:** a trash takes the to items of `cascade` edges and the parts whose hosts all go (`items/trash-cascade`, `edges/parts-trash`), and a fill clears or replaces the edges the copy held. The device also follows the edges the restored server holds, but for one `device/restored-trash-moved-out` leaves out.

**Tests:** `device/server-restored-live.test.ts › puts back this device's delete as a trash of what it took that nobody took out of the bin since`.

### `device/restored-trash-kept-out`

If the record of `device/restored-held-states` holds an item out of the bin with an `updated_at` later than the time of a removal of it (`device/receipt-bin-time`) that this device made before the record was taken, or a waiting write takes the item out of the bin, then a device MUST NOT queue that removal under `device/restored-kept`.

**Reason:** the copy saw another writer take the item out of the bin after the person's removal, or the person did, and the restore lost that too, so putting the removal back would bin what was kept. The state the person last saw is the item out of the bin. The time is `updated_at`, which any write moves, and not `restored_at`: once the server went back, the copy can take the item's row from it as it reads back a write of the person's, and that row lacks the `restored_at` the copy held. So another client's change that reaches the copy after the first send also leaves the item out of the bin, where the person can bin it again. An item held out of the bin from no later than the removal is a row from before it, such as one a fill brought back, and says nothing about what anyone kept.

**Tests:** `device/server-restored-answers-live.test.ts › leaves out of the bin a note another client took out of it, where the person %s it on the restored server, their own move there %s`, `device/server-restored-live.test.ts › puts back nothing of this device's delete of an item another client restored since`, `device/server-restored-answers-live.test.ts › %s a note another client took out of the bin before the device heard its own move there, where the server went back to before it %s and %s showed the note`, `device/server-restored-fingerprints-live.test.ts › puts back this device's delete whose read-back the restored server answered with the row from before it, with what it took`.

### `device/restored-trash-undone-kept`

When a device has compared its copy with a restored server while the record of `device/restored-held-states` held an item out of the bin with an `updated_at` later than the time of a removal of it (`device/receipt-bin-time`) that this device had made, a device MUST NOT queue that removal under `device/restored-kept` after a later restore.

**Reason:** the copy filled from the restored server holds the item as it was before the removal, so nothing in it tells the next comparison that another client had taken the item out of the bin.

**Tests:** `device/server-restored-answers-live.test.ts › leaves out of the bin through a second restore a note another client took out of it`.

### `device/restored-trash-retrashed`

When a device puts back under `device/restored-kept` a removal of an item that this device made before the record of `device/restored-held-states` was taken, and that record holds the item in the bin with an `updated_at` later than the time the server gave the removal, a device MUST queue it as a `trash_named_item` naming that item alone.

**Reason:** the copy saw another writer take the item out of the bin after the person's removal and trash it again, and a trash that takes what that writer brought back with it would bin what that writer kept. A trash of the item alone puts the item where the person last saw it. The time the server gave a removal is the `updated_at` it gave the item in the bin (`device/receipt-bin-time`). The time known at the first send is not one: an item the trash took can have left the bin after that time and before the trash.

**Tests:** `device/server-restored-live.test.ts › puts back this device's delete of a read-only item another client restored and trashed alone since as a trash of it alone`.

### `device/restored-trash-reaches-kept`

When a device puts back under `device/restored-kept` an ordinary removal of an item that this device made before the record of `device/restored-held-states` was taken, and a trash of the item would reach, through `device/restored-held-reaches` or the edges the restored server holds, an item that record holds out of the bin with an `updated_at` later than the time the server gave the removal, or an item a waiting write takes out of the bin, a device MUST queue the removal as a `trash_named_item` naming that item alone.

**Reason:** a delete or a transition into the bin would take the reached item another writer took out of the bin since, or the person did. The device errs toward leaving an item out of the bin: an item the copy never held cannot be judged, and only a person can bin it. The time the server gave a removal is as `device/restored-trash-retrashed` gives it.

**Tests:** `device/server-restored-live.test.ts › puts back this device's delete as a trash of what it took that nobody took out of the bin since`, `device/server-restored-answers-live.test.ts › leaves out of the bin a note another client took out of a folder's trash before the device heard its own delete of the folder`.

### `device/restored-trash-reaches-taken`

When a device queues a removal under `device/restored-trash-reaches-kept`, a device MUST also queue a `trash_named_item` for each other item a trash of the removed item reaches, other than through an item `device/restored-trash-reaches-kept` names, that the restored server holds out of the bin and that the record of `device/restored-held-states` does not hold out of the bin with an `updated_at` later than the time the server gave the removal.

**Reason:** the person's removal took these and nobody took them out of the bin since, so they go back where the person last saw them, each judged against its own state, version and fingerprint (`device/restored-state-guarded`). What lies beneath an item another writer took out of the bin came back with it (`items/restore-child`). A part is reached only where each of its hosts is the removed item, one of these, or in the bin on the restored server (`edges/parts-trash`).

**Tests:** `device/server-restored-live.test.ts › puts back this device's delete as a trash of what it took that nobody took out of the bin since`.

### `device/restored-trash-moved-out`

When a device decides under `device/restored-trash-reaches-kept` and `device/restored-trash-reaches-taken` what a trash of an item reaches, a device MUST leave out a link that `device/restored-held-reaches` did not record and that the restored server holds with an `updated_at` no later than the time of the removal (`device/receipt-bin-time`), unless the record of `device/restored-held-states` holds the item it leads to in the bin.

**Reason:** the restore brought back a link that someone had moved or removed before the folder went into the bin, so the item it leads to was not in the folder. A link with a later time is one another client has made or moved since the backup.

**Tests:** `device/server-restored-order-live.test.ts › leaves %s as the person left it, released all at once`, `› leaves out of the bin a note another client took out of the folder before its trash`.

### `device/restored-kept-blocked`

When a device queues a write under `device/restored-kept`, a device MUST give it the verdict `blocked` with the reason `server_restored`.

**Reason:** an owner may restore a server to undo what was written after that point, so the device sends nothing back until a person chooses to. The person releases the writes to send them, which keeps each one's idempotency key because none was sent (`queue-and-verdicts/release-keeps-key`), or withdraws them.

**Tests:** `device/server-restored-live.test.ts › keeps an item made since the backup, blocked until released, where the copy had not caught up past it`, `device/refill.test.ts › clears rather than fill again where the server was restored before its refill began`, `device/classification.test.ts › reports one of the nine blocked reasons and no other`.

### `device/restored-kept-first`

While a write queued under `device/restored-kept` creates an item, a device MUST NOT send another write queued for that item before it.

**Tests:** `device/server-restored-live.test.ts › keeps an item made since the backup, blocked until released, where the copy had not caught up past it`.

### `device/restored-kept-order`

When a device queues writes under `device/restored-kept`, a device MUST queue the creates of items first and then those of each other item and edge in the order the server answered this device's last write that made it or changed its ends, state or type, or its last write where none did, other than a move into the bin, which goes after every write that names an item it takes along, except the removal of an edge the server answered later and a row write that a later fill of its table queues.

**Reason:** the person's writes landed in that order, so sent in it again each meets what it met. Each item and edge goes back in one step for all its writes, so a move into the bin needs more than its time: a note moved out of a folder, which was then binned, and moved on goes back in one move answered after the trash, and the trash sent first would take the note into the bin, where the server refuses the move. An edge taken away while both its ends were in the bin was there for the trash to follow, so it goes after. The fill that compares a table the server still has can come after the trash is queued: the server refuses the rows it finds lost while the item is in the bin, and the device keeps them (`device/restored-undeclared-kept`).

**Tests:** `device/server-restored-order-live.test.ts › leaves %s as the person left it, released all at once`, `› leaves the notes of a binned folder in the bin where the link to one was removed there`, `device/server-restored-catalog-live.test.ts › puts back the rows and the state of the item where %s, however they are released`.

### `device/restored-kept-waits`

While a write queued under `device/restored-kept`, other than a change of state the server refused with the item already in that state, waits for its answer or for the person, a device MUST hold, `blocked` with the reason `awaiting_dependency`, each released write queued under it that goes after it: a move into the bin as `device/restored-kept-order` gives, a write that names an item it takes out of the bin, which for a row write is one the links in the copy lead it to, and a create or move of an edge into the place of the edge it moves or removes, into a cycle through that edge, or to an item whose type it changes.

**Reason:** the person can release one kept write alone, in any order, and the server would refuse it for a state only the write ahead changes, or bin a note the person had moved out. Held, it goes in the drain that answers the write ahead. It depends on nothing the write ahead makes, so withdrawing that one, or the server refusing it, lets it go. The copy already shows a kept move or removal of the link that led from a folder in the bin to an item, so a row write to that item isn't held for the folder: it is sent, and kept where the server refuses it (`device/restored-undeclared-kept`). A trash of an item another client binned meanwhile stays kept for the person (`device/restored-lifecycle-changed`), but has nothing left to do that another write could need.

**Tests:** `device/server-restored-order-live.test.ts › leaves %s as the person left it, released one by one from the last`, `› holds a trash until the move out of the folder is sent or withdrawn`, `› puts back a removal whose trash another client made meanwhile`, `device/server-restored-catalog-live.test.ts › puts back the rows and the state of the item where %s, however they are released`.

### `device/restored-kept-waits-withdrawn`

When a caller withdraws a released write a device holds `awaiting_dependency` under `device/restored-kept` and has never sent, a device MUST take it out of the queue.

**Reason:** the person could withdraw the write before they released it, and nothing has gone to the server since.

**Tests:** `device/server-restored-order-live.test.ts › withdraws a released trash that waits for the move out of the folder`, `device/server-restored-answers-live.test.ts › withdraws a released edit that waits for its note to come out of the bin`.

### `device/restored-link-made-again`

When a device puts back under `device/restored-kept` an edge with both ends moved, or edges that each take the place another of them leaves, a device MUST put back that edge, or one of those edges, as its removal and a create under a new ID with the properties the copy held.

**Reason:** the server moves one end of an edge in a write and refuses a move into a place another edge holds (`edges/move-cardinality`), so no order of moves leads there and each would wait for the other.

**Tests:** `device/server-restored-order-live.test.ts › leaves %s as the person left it, released all at once`, `› leaves %s as the person left it, released one by one from the last`.

### `device/restored-link-taken-up`

When a device queues under `device/restored-kept` a removal or a move of an edge, and the server refused `edge_constraint_violation` a later create of an edge in the place that edge had left, a device MUST queue that create, or the last where it refused several, again under `device/restored-kept`, with the person's refused edits of the new edge laid on it, unless another edge it puts back takes the place or the person removed the new edge.

**Reason:** the restore brought the edge back into its place, so the server refused what it would have taken from the person before. The edits were refused because the create was (`queue-and-verdicts/release-takes-dependants`), so they go with it.

**Tests:** `device/server-restored-order-live.test.ts › takes up again a link the server refused where the one it had taken away came back`, `› takes up the last of the links the server refused in one place`, `› keeps nothing of a refused link the person then removed`.

### `device/restored-removal-met`

When the server refuses `item_not_found` a move of an item into the bin, or `edge_not_found` the removal of an edge, a device MUST NOT queue under `device/restored-kept` the writes the server had answered before it to that item or edge, or that put an edge at that item.

**Reason:** the person made the item or edge, a restore lost it, and the person then removed it, so nothing of it is left to offer.

**Tests:** `device/server-restored-order-live.test.ts › keeps nothing of %s`, `device/server-restored-answers-live.test.ts › keeps nothing of a lost link where the person then removed %s`.

### `device/restored-removal-undone`

When the server refuses a change of an item's state because the item is already in the state it asks for, is already out of the bin it was to leave, or is one the server lacks, a device MUST NOT queue under `device/restored-kept` the changes it takes back that the server had answered before it: a move into the bin where the refused change is a restore, and otherwise each change to another state.

**Reason:** a restore lost the earlier change, and the person then took it back, so what they did last stands. A refusal that names any other state shows another writer's change, so the lost one is still the person's to decide on. A restore takes back a move into the bin and nothing else: an archive before it stands.

**Tests:** `device/server-restored-order-live.test.ts › keeps nothing of %s`, `› offers a note the person took out of the bin %s the device found that the server lacks it`.

### `device/restored-kept-undone`

When the server accepts a change of an item's state that the person made after a device queued another under `device/restored-kept`, or refuses one as `device/restored-removal-undone` gives, a device MUST take out of the queue the changes of that item it queued so and the person's change takes back, as `device/restored-removal-undone` gives, with each it queued for the same trash under `device/restored-trash-reaches-taken`.

**Reason:** the person took the change back while it waited, so a release of everything would undo what they did last. Nothing of it is left to answer. What they typed stays queued.

**Tests:** `device/server-restored-order-live.test.ts › lets go of %s the person takes back while it waits`, `› lets go of an archive once the person bins the note and takes it out again`, `› leaves out of the bin a note the person edited, binned and took out again %s the release went`.

### `device/restored-unbinned-kept`

When a device compares its copy under `device/restored-kept`, a device MUST take an item as out of the bin where this device's last change of its state takes it out and still waits, or was refused as `device/restored-removal-undone` gives.

**Reason:** the person's last word is to keep the item. Taken as binned last, an item the server lacks would not be offered, and one that a folder's trash took would go back into the bin with the folder.

**Tests:** `device/server-restored-order-live.test.ts › offers a note the person took out of the bin %s the device found that the server lacks it`, `› leaves out of the bin a note the person took out of a folder whose trash goes back`.

### `device/restored-create-answered-id`

When a device compares a copy under `device/restored-kept` or `device/restored-checked-before-clear`, a device MUST take each create of its own that the server answered, other than one it sent as a conflicted copy (`device/restored-release-collision`, `device/restored-original-occupied`), and each write it made on the row it showed for that create, as writes to the item whose ID the answer gave, also where the read after the answer did not come back.

**Reason:** a create under a source key is answered with an ID of the server's (`queue-and-verdicts/keyed-create-no-id`), and until the read after the answer the copy shows it under one of its own, which no server holds. Compared under both, one create is offered twice: as a create, and as an edit of the item it landed on. A create put back under the copy's own ID also moves onto that item with the next drain, and hides from a later restore what the person wrote to it since. A create that made its item goes back as a create, and one that landed on an item the server still holds goes back as an edit of it. The answer to a conflicted copy names the copy, while the create's own ID names an item of the server's that stands beside it.

**Tests:** `device/server-restored-answers-live.test.ts › offers a lost create once, as an edit of the item its key already named, and then a later edit of the item that another restore loses, where the copy %s`, `› offers once, as an edit, what a create changed in the item %s had made under its key, and keeps another client's newer title, where the copy %s`, `› offers a create with tags once, where the item its key already named never took it`, `› leaves an item another client made at the ID of a lost note, and what the person writes to it, where the note went back as a conflicted copy`, `› makes again a note made %s and sends %s behind it, where the copy had not read the note back`.

### `device/restored-create-edits-behind`

When a device takes as lost a create that landed on an item the server still holds, and whose answer the copy has yet to take, a device MUST send the unsent edits behind that create as edits behind a create answered with the item as the server holds it (`queue-and-verdicts/own-create-edit-on-answer`, `queue-and-verdicts/keyed-create-edit-unshown`).

**Reason:** the edits were made on the row of an unread create, at version 0, which the server never mints. The text they replace is the item's, which the copy may never have shown.

**Tests:** `device/server-restored-answers-live.test.ts › sends an edit queued behind a lost create on the item its key already named, and offers the create beside it, where the edit waits %s`.

### `device/restored-create-first`

While a create queued under `device/restored-kept` waits, a device MUST send it before every other write of this device to the same item, also one queued before it.

**Reason:** the other writes wait for the item the create makes, so a create that followed one of them would never go, and neither would they.

**Tests:** `device/server-restored-answers-live.test.ts › makes again a note made %s and sends %s behind it, where the copy had not read the note back`.

### `device/restored-lost-answer-unread`

When a device puts back an item or edge under `device/restored-kept`, a device MUST go on showing it, without the read it still owed after the answer to a write the server lost.

**Reason:** the restored server answers that read `404`, which would take what the device puts back out of the copy until the person releases it. The answer itself would move a later edit onto a version that no server holds.

**Tests:** `device/server-restored-answers-live.test.ts › makes again a note made %s and sends %s behind it, where the copy had not read the note back`.

### `device/restored-create-source`

When a device makes an item again under `device/restored-kept` or `device/restored-original-absent` and its own answered create of the item named no source, a device MUST name none.

**Reason:** the server gives such an item the key's own source, and until a read brings the item the copy shows a stand-in that no key claims.

**Tests:** `device/server-restored-order-live.test.ts › makes again a note the server answered and the device never read back`.

### `device/restored-state-own-edit`

When the server accepts an edit released under `device/restored-release-exact`, `device/restored-release-merge` or `device/restored-answer-base` as the version after the one a move of state queued behind it under `device/restored-kept` names, and the queue holds no move of that item's state the person made since and none the server refused, a device MUST name in that move the version and fingerprint the answer gave.

**Reason:** the version is new only by the person's own edit, so the move is not refused as made on what another writer changed since (`device/restored-lifecycle-changed`). A person who has since taken the item out of the bin again does not want it back there, so that removal is not sent over what they did last (`device/restored-kept-undone`).

**Tests:** `device/server-restored-order-live.test.ts › leaves %s as the person left it, released all at once`, `› leaves out of the bin a note the person edited, binned and took out again %s the release went`.

### `device/restored-rows-kept`

When a device fills whole again a table of a copy it hydrated under `device/restored-kept` or `device/restored-checked-before-clear`, a device MUST queue under `device/restored-kept`, for each row of that table that an answered write of this device changed that `device/rows-judged-by-batches` does not take as held, the row's final outcome as `device/restored-rows-final` gives it where the server's row does not show that outcome, and, once it has found a restore, a put of each other row the copy held that the server now lacks.

**Reason:** the server's row shows a final put where it holds the row the put left, a final patch where it holds each column the patch sets at the value it sets, and a final delete where it holds no row. The fingerprint the last of those answers gave proves only the row that answer left: a restored server that answers a later write leaves out a column an earlier lost write set, so the device compares the whole outcome. A row the copy held and the server lacks is kept even where the server holds this device's write to it, since another client can have deleted the row before the backup and brought it back after. Any other row may be the server's state from before the writes or another writer's since, and a row has no history to merge against or conflicted copy to keep beside it, so the outcome is kept blocked and sent only against the row the person inspected (`device/restored-rows-release`), which overwrites nothing changed since. The device compares the final outcome, not each write, so an earlier write a later one of its own replaced is never put back over the later one: a device that put `{x: A}` and then `{x: B}`, on a server that holds B, keeps nothing. Once the queue holds what the lost writes left, the device lets their answers go, so a second restore puts nothing back twice. The device compares content, by the values fingerprints encode, never versions or times, since a restored server gives a row a version and a time again. A copy checked under `device/restored-checked-before-clear` compares only the tables and rows that writes no event showed name. The device sets aside the rows before anything clears the table or fills it again, compares a table once a fill has made it whole from the server's rows alone, and lays on the rows set aside what the server answered of a row write sent before the comparison (`device/restored-rows-held`). A row with a value withheld from the key has no fingerprint to compare (`tables/row-fingerprint-withheld`), so its outcome is kept, and released as `device/restored-rows-release-withheld` and `device/restored-rows-delete-withheld` give. An undo is a write of this device: its answer gives the version, the fingerprint and the values it left (`tables/undo-answer-rows`, `tables/undo-answer-removed`).

**Tests:** `device/server-restored-live.test.ts › keeps the rows this device wrote and removed since the backup, blocked until released, where the copy had not caught up past them`, `› keeps the rows this device wrote since the backup where the restored server has written past the copy's cursor, and nothing of a table it holds as the copy did`, `› releases the final outcome of each row this device wrote since the backup, an undo among its writes, on the row the restored server holds`, `› puts back a sent row edit the backup lacks before the unsent one queued after it, naming a base only for the first`, `› keeps the column an earlier write set that the restored server lacks after it answers a later write to the row sent before the restore`, `device/server-restored-shown-live.test.ts › keeps the row this device wrote where the server is restored before an event shows the write`, `device/server-restored-batches-live.test.ts › keeps the rows of a type made since the backup behind the create of their item, once the type is back`, `› keeps the rows of a type made since the backup through a fill that comes before the type is back`, `› keeps a row this device made, where another client deleted it before the backup and brought it back after`.

### `device/restored-rows-undeclared`

When a device set aside rows of an item's table for a hydration under `device/restored-kept` or `device/restored-checked-before-clear`, the copy holds the item once that hydration ends, and the server has no such table, because its catalog declares none for the item's type or it answers that the item has none, a device MUST queue what `device/restored-rows-kept` gives for a table that holds no row on the server.

**Reason:** a server restored to before a type was registered, before it declared the table, or before the item had the type holds none of the rows, and no fill comes to compare them. Where the catalog says so, the rows go to the queue as the hydration ends, so the person sees them with the rest of what the server lost, and they wait there for as long as the person needs to declare the table again (`device/restored-undeclared-kept`). They wait for the create of their item where the server lost that too (`device/restored-kept-first`). A device compares a table this way only where it found a restore or the log it read shows no event of a row write it made. Where the owner removed the table and the server was never restored, the log shows the write, and nothing is queued. What remains is limited: where the owner removed the table before the point the server was restored to, or the log no longer reaches back to a write no event had shown, the rows are kept although the restore did not lose them, and the person can withdraw them.

**Tests:** `device/server-restored-catalog-live.test.ts › keeps the rows of the table where %s`, `› keeps the row this device wrote to the table of an item it had moved to the type`, `› keeps an item of the type, its edit, its link and its rows, that no event showed, in a slice of %s`, `› removes the rows of a table its type stops declaring, whether an event had shown them or not, and queues nothing then or once the table is back`, `device/server-restored-batches-live.test.ts › keeps the rows of a type made since the backup behind the create of their item, once the type is back`, `› keeps the rows of a type made since the backup through a fill that comes before the type is back`.

### `device/restored-undeclared-kept`

If the server answers a create of an item, a create or update of an edge, or a row write that a device sends under this section `400`, `404 edge_type_not_found` or `404 table_not_found`, or a row write `404 item_not_found` with `details.trashed` true, then a device MUST keep the write blocked with the reason `server_restored`.

**Reason:** the catalog is restored with the rest, so it can lack the type, the edge type, the table, the field or the column the person's work names. The refusal is about what the server now declares or holds and not about the work. A write that ended `refused` could not be released again, so the work would stay out of reach after the owner or an app declares what was missing. Kept blocked, the person releases it again then, under a fresh key (`device/restored-release-fresh-key`), and the writes that depend on it wait with it. Rows of an item in the bin wait the same way for the item to come out of it. A `400 edge_constraint_violation` can also say that another client has since put an edge in the place of the one kept, so the person withdraws the write, or releases it again once the place is free.

**Tests:** `device/server-restored-catalog-live.test.ts › keeps the rows of the table where %s`, `› keeps an item of the type, its edit, its link and its rows, that no event showed, in a slice of %s`, `› keeps the rows for another release where %s`.

### `device/restored-rows-final`

When a device derives a row's final outcome under `device/restored-rows-kept` from the writes of this device to the row that the server answered, taken in the order the server answered them, a device MUST take what those that `device/rows-judged-by-batches` does not take as held, and each later write that the server answered as changing nothing, left together (a delete where the last of them removed the row, a put of the row where one of them after the last removal put or brought back the whole row, and otherwise a patch of each column those after the last removal set), with each later write that it takes as held laid over it, so that a later put or delete it holds leaves nothing of it and a later patch it holds takes its own columns.

**Reason:** the outcome is what the person's lost writes left together, so a later write wins over an earlier one of the same column, whether the server lost it or holds it, and a patch of another column before it is kept. A put keeps the row it left with its answer until it is shown, since the copy can hold no row of the table by then, or another client's. A restored server answers that a write changed nothing where the person sets a lost value back to what the backup holds, or removes a row the backup lacks. That write is the person's last word on the row, so what it leaves is what the device compares. An undo takes back the batch it names where the row stood as that batch left it, as the server requires (`tables/undo-conflict`), so a write lost with its undo leaves nothing, and an undo the server holds of a batch that covered a lost write uncovers that write. The undo of another client's batch, or of one the server still holds, counts as a put where it answered `created` or `replaced` and as a removal where it answered `deleted`. An undo the server holds of any other batch says nothing of a write lost before it: a restored server takes it where the original would have refused it. The final outcome's base is the row as the server held it at the comparison (`device/restored-rows-release`).

**Tests:** `device/server-restored-live.test.ts › releases the final outcome of each row this device wrote since the backup, an undo among its writes, on the row the restored server holds`, `device/server-restored-batches-live.test.ts › keeps a put with the server's later patch laid on it, and nothing a later put replaced`, `› keeps the row a put left where the copy held no rows of its table when the server answered it`, `› keeps nothing that a later write put back or removed, where the restored server answers that it changed nothing`.

### `device/restored-rows-unanswered`

When a device queues a write under `device/restored-rows-kept` for a row the server holds, and it sent later writes to that row that it holds no answer to, none of them a delete, a device MUST leave out what those writes replace: the whole outcome where one of them is a put, and each column that one of them sets where the outcome is a patch.

**Reason:** the person made those writes after the lost one, and the server took them or takes them when they are sent again, so what is released would put an older value over them, or remove a row the person has put back. A delete can still be refused as changed (`tables/rows-delete-version-changed`), with every write sent beside it, so nothing is left out where one waits.

**Tests:** `device/server-restored-batches-live.test.ts › keeps nothing that a later write still to be answered replaces`.

### `device/restored-rows-first`

While a row write queued under `device/restored-rows-kept` waits, a device MUST NOT send another row write to the same table before it.

**Reason:** the kept rows are what the person wrote before the restore was found, so the writes queued to the table since go after them: a kept put sent after a later patch of the row would replace the columns the patch changed. They do not depend on the kept rows, so withdrawing those refuses none of them. The device checks again as it sends a row write, since a fill on another thread can queue a kept write to the table after the drain judged the write ready. A kept write released and not yet sent still goes first, and so does one that waits again because its row changed (`device/restored-rows-changed`). What a second restore lost was written before the kept writes still waiting, so it goes before them.

**Tests:** `device/server-restored-live.test.ts › sends a row write queued before the restore once the kept rows are withdrawn, refusing none of it`, `› sends no later row write past a kept one that waits again because another client changed its row`, `› puts back a write a second restore lost before a newer one kept from the first that waits again`.

### `device/restored-rows-held`

While the rows a copy held of a table are set aside under `device/restored-rows-kept` and not yet compared, a device MUST NOT send a row write to that table.

**Reason:** the server would take the write onto the row the restore left, so the comparison would read, and a release would name as its base (`device/restored-rows-release`), a row that holds the new write, and the kept write released on it would replace the columns the new write changed, or keep nothing of the columns the new write did not name, which the restored server lost. A drain between the hydration and the fill that compares the table therefore leaves its row writes unsent, and they go after the rows kept (`device/restored-rows-first`). The device checks this again as it sends a row write, since a catch-up during the drain, its own or one on another thread, can set the rows aside after the drain judged the write ready. A row the device reads again because the server refused a write to it `409 row_changed` is set aside alone (`device/shown-rows-set-aside`): the copy still holds the rest of the table, so nothing waits for a comparison.

**Tests:** `device/server-restored-shown-live.test.ts › sends a row write queued behind the refused delete, and a later one at the next drain`, `device/server-restored-live.test.ts › holds a row write queued before the restore until the rows set aside are compared, so the values the restored server lost in the row's other columns are kept`, `› sends no row write a drain judged ready before its own catch-up set the table's rows aside`.

### `device/restored-kept-interrupted`

If a hydration that would queue writes under `device/restored-kept` ends before it completes, then a device MUST queue them when a later hydration from the same instance completes.

**Reason:** the copy is cleared as the hydration starts, so what it held is kept apart until a hydration has compared it with what the server holds.

**Tests:** `device/refill.test.ts › keeps what the copy held through an interrupted fill of a server restored behind it`.

### `device/restored-nothing-lost`

When a device hydrates a copy under `device/restored-kept` that held nothing `device/restored-kept` and `device/restored-rows-kept` keep, a device MUST queue no write.

**Tests:** `device/server-restored-live.test.ts › clears and fills as before where the copy holds nothing the restored server lacks`.

### `device/write-names-fingerprint`

When a device sends a write that names the version of an item, an edge or a row as its base, a device MUST name beside it the fingerprint the copy holds, or the server answered, for that version, where it holds one.

**Reason:** the server then refuses a write whose base holds other content after a restore, instead of merging it or laying it on content the person never saw (`versions/base-fingerprint-unproven`, `edges/update-fingerprint`, `tables/rows-write-version-changed`). A write moved onto the answer to an earlier write (`queue-and-verdicts/as-read-held-ordinary`), or based on it (`device/receipt-dependent-base`), names the version that answer gave, which the copy may not have held when the write was queued, so it names the fingerprint the answer gave with it. A version the copy never held and no answer gave, such as one a caller says it read (`queue-and-verdicts/as-read-sent-on-read`), has no fingerprint to name, and the write is judged on its version alone.

**Tests:** `device/server-restored-fingerprints-live.test.ts › names the fingerprint of the version the copy holds beside the base of an item edit and an edge update`, `› names no fingerprint beside a version the caller says it read and the copy skipped`, `device/server-restored-live.test.ts › releases the final outcome of each row this device wrote since the backup, an undo among its writes, on the row the restored server holds`.

### `device/write-unfilled-sent-again`

If the server refuses `409 ancestor_unavailable` or `409 version_conflict` a write from a device that names a fingerprint, with a `current` at the version the write names and a `null` fingerprint, then a device MUST keep the write unsent and send it again at a later drain under a fresh `Idempotency-Key`, naming the same version and fingerprint.

**Reason:** the server answers `null` for a version whose fingerprint it has not filled yet (`versions/fingerprint-unfilled-null`), and refuses a fingerprint named over it, so the refusal says nothing of the content and the same write lands once the fill reaches the version. Blocked, it would wait on the person through the whole fill; sent without its fingerprint, it could land on other content at that number. The server keeps the refusal under the key it was sent with.

**Tests:** `device/server-restored-fingerprints-live.test.ts › sends again under a fresh key an edit refused where the server has not filled the fingerprint of the version it names`.

### `device/write-unproven-blocked`

When a device opens a store that kept no fingerprints, a device MUST keep blocked with the reason `server_restored` each unsent write that names a version of an item or an edge the copy holds no fingerprint for.

**Reason:** the server takes a write that names no fingerprint as proven at its version (`versions/base-fingerprint-unproven`), so a write queued before the device kept fingerprints, sent after a restore, would land on other content at that number. Where the copy holds the version, the write names its fingerprint (`device/write-names-fingerprint`) and drains as before; only a write whose base the copy has moved past waits, and a release decides it from a fresh read (`device/write-unproven-released`).

**Tests:** `device/server-restored-live.test.ts › sends a write queued before the upgrade naming the fingerprint the copy holds, and keeps blocked one whose base the copy has moved past until a release decides it from a read`.

### `device/write-unproven-released`

When a caller releases a write `device/write-unproven-blocked` kept, a device MUST read what the write names, and send an update of an item as `device/unproven-edit-released` gives and any other write naming the version and fingerprint the read gives.

**Reason:** an update has no fingerprint to prove its base, so it goes as a conflicted copy unless the server already holds what the copy holds, and the person's edit is never laid on text they never saw. A removal, a state change, a tag or an edge write the person released changes what the server holds now, as `device/restored-lifecycle-changed-base` and `device/restored-edge-changed-base` give.

**Tests:** `device/server-restored-live.test.ts › sends a write queued before the upgrade naming the fingerprint the copy holds, and keeps blocked one whose base the copy has moved past until a release decides it from a read`.

### `device/unproven-released-absent`

If the read a device makes under `device/unproven-edit-released` or `device/write-unproven-released` finds that the server holds neither out of the bin nor in it the item or the edge the write names, then a device MUST send an update of an item as the create of `device/restored-original-absent`, send an update of an edge as the create of `device/restored-edge-gone`, and keep any other write but a removal blocked with the reason `server_restored`.

**Reason:** an update of what the server lacks is refused whatever it names, and a refused write leaves the copy at the next fill, so sending the update as queued would lose the person's work. The device keeps what it holds of the write until the server answers the create. A removal of what the server lacks has done what the person asked.

**Tests:** `device/server-restored-fingerprints-live.test.ts › makes an item again from the edit it holds where an edit released from ancestor_unavailable finds the item gone`.

### `device/restored-rows-kept-unbased`

When a device opens a store that kept no row bases, a device MUST record, as the base of each operation of a write kept under `device/restored-rows-kept`, the row the copy holds beneath this device's writes, and keep in a kept write of its own, unsent, each operation whose row the copy knows nothing of.

**Reason:** a kept write is sent only against the row the person inspected (`device/restored-rows-release`), and a write kept before the device recorded bases names none, so the server would take it over whatever the row holds now. The row beneath the copy's writes is the row the comparison found or a later event brought.

**Tests:** `device/server-restored-fingerprints-live.test.ts › records the row the copy holds beneath the writes as the base of each kept operation when the store is upgraded`.

### `device/receipt-keeps-base`

When the server answers a write from a device that changes an item, an edge or a row, a device MUST keep, for as long as it keeps the answer (`device/receipt-shown-kept`, `device/receipt-unshown-kept`), the write as it sent it, the base it was made from and the version and fingerprint the answer gave.

**Reason:** after a restore the device decides how to put back a lost write by the base it was made from and the chain of answers after it (`device/restored-release-exact`, `device/restored-release-merge`, `device/receipt-chain-broken`), and the copy holds only the latest state. A kept answer is evidence of a write this device made, read under the access the device had then, and grants no access: what the device sends again is judged under the access its key holds now.

**Tests:** `device/server-restored-fingerprints-live.test.ts › keeps the write, its base and the version and fingerprint its answer gave, for an item edit, an edge update and a row write`.

### `device/receipt-bin-time`

When the server answers a move of an item into the bin without the item, a device MUST take as the time of that move the `updated_at` the server gave the item in the bin, where an event before the answer, the read after it or the move's own event shows the item there, or else the latest `updated_at` the server had given the device for the item when the device first sent the move.

**Reason:** `DELETE /items/{id}` answers no time. The device's clock when the answer came can be ahead of the server's or behind it, and another client can take the item out of the bin before a late answer, so only the server's times order the two. While the server's clock does not go back, the time at the first send comes before the move, so another client's restore from the bin after the move is never taken for one before it. A later attempt under the same key can find the first one done, so it keeps the first one's time, even where the server refused the first. A move sent afresh under a new key takes the time of that send. An answer kept without either time, as an earlier release kept it, proves nothing of when the item was binned.

**Tests:** `device/server-restored-answers-live.test.ts › makes no note again that the person binned after %s, where the copy had not read that back`, `› %s a note another client took out of the bin before the device heard its own move there, where the server went back to before it %s and %s showed the note`, `› leaves out of the bin a note another client took out of a folder's trash before the device heard its own delete of the folder`.

### `device/receipt-dependent-base`

When a device sends a write to an item, an edge or a row behind an earlier write of its own to it, a device MUST keep as the later write's base the version and fingerprint the server answered for the earlier write.

**Reason:** the later write was made on the state the earlier one left, so the chain of a write's base and the outcome before it says what each write was made from, back to the first.

**Tests:** `device/server-restored-fingerprints-live.test.ts › keeps as the base of a write behind an earlier write of its own the version and fingerprint the answer to the earlier one gave`.

### `device/receipt-base-unproven`

When a device sends a write whose base is a version the copy did not hold with a fingerprint, a device MUST keep the write's base as unproven.

**Reason:** a caller that says it read version 2 of an item the copy held at version 1 and then 3 gives a number the device has no content for, so nothing shows what the write was made from.

**Tests:** `device/server-restored-fingerprints-live.test.ts › names no fingerprint beside a version the caller says it read and the copy skipped`.

### `device/receipt-no-fingerprint`

When the server answers an item or edge write from a device with a version and no fingerprint, a device MUST keep as the fingerprint of that version the one it computes from the content the answer gives, with the encoder the server uses.

**Reason:** an answer the server kept from before it kept fingerprints is replayed without one (`versions/fingerprint-replay`), and the content it gives is that version's content, from which any copy of the data computes the same fingerprint. A computed value that differs from the server's can only make an exact write refused and a conflicted copy (`device/restored-release-exact`), never an overwrite.

**Tests:** `device/server-restored-fingerprints-live.test.ts › keeps the fingerprint of the content an answer with no fingerprint gives as the base of the write behind it`.

### `device/receipt-create-absent`

When a device keeps the base of a write that creates an item, an edge or a row, a device MUST keep its base as absent.

**Reason:** a create is made from no item, so a server that holds none under the ID holds its base.

**Tests:** `device/server-restored-fingerprints-live.test.ts › keeps the base of a write that creates an item or an edge as absent`.

### `device/receipt-delete-absent`

When a device keeps the answer to a delete of an item, an edge or a row, a device MUST keep its outcome as absent.

**Reason:** a write the device sent after the delete was made from no item, edge or row.

**Tests:** `device/server-restored-fingerprints-live.test.ts › keeps the outcome of a delete of an item or an edge as absent`.

### `device/receipt-chain-broken`

If the kept writes to an item the server holds, that `device/restored-release-same` does not withdraw, reach no proven base that is the server's current version or a version its history holds when followed back from the latest of them, each write's base to the kept write whose outcome that base is, then a device MUST release them under `device/restored-release-copy`.

**Reason:** a write with an unproven base, or one whose base is an outcome the device no longer keeps, breaks the chain, and a replay or a merge from the earliest base would lay the later writes on content they were not made from. The person's work is kept beside the server's instead. The earliest write of the chain is the one whose base the device reaches. A write the device put back after an earlier restore was made on the version that restore held, not on the outcome of the write before it, and it carries that write's content, so the chain is followed back from the latest write and passes over writes it does not reach. An exact edit and a merge each need an unbroken chain (`device/restored-release-exact`, `device/restored-release-merge`), so a broken one takes this path even where the earliest base matches the server's item, and only content the server already holds is withdrawn before it.

**Tests:** `device/server-restored-fingerprints-live.test.ts › keeps the copy's content as a conflicted copy where the writes do not each follow the one before, though the earliest was made from the server's version`, `› keeps the copy's content as a conflicted copy where nothing the server holds is the version the earliest lost write was made from`, `› puts back the same edit again where the server is restored a second time to before it`.

### `device/fingerprint-missing-compared`

Where the copy holds no fingerprint for a version of an item, an edge or a row, other than a row `tables/row-fingerprint-withheld` answers with none, a device MUST make each comparison of it that this section makes by its number and time alone.

**Reason:** a copy taken before devices kept fingerprints, a row version the server answered before an upgrade filled it (`versions/fingerprint-unfilled-null`), and an item with no tier hold none; an item or edge version the server answered as `null` holds the one the device computes (`device/receipt-no-fingerprint`), and a missing fingerprint is no difference: counted as one, it would keep every item it holds as lost (`device/restored-same-content`). Such a version is judged as it was before fingerprints, with what that misses after a restore. A row whose values are withheld from the key is kept instead (`device/restored-rows-kept`).

**Tests:** `device/server-restored-fingerprints-live.test.ts › does not count a missing fingerprint of the last event it took as a difference`.

### `device/fingerprint-missing-resumes-before-last`

While the copy holds no event fingerprint for its cursor and has taken an event since it was last filled, a device MUST open the event stream at the event before the last one it took.

**Reason:** a copy holds an event fingerprint once its cursor next moves (`device/resume-names-fingerprint`); until then it sends `none`, and the server has nothing to compare, so the device reads the last event it took again to compare it itself (`device/fingerprint-missing-last-event-other`).

**Tests:** `device/server-restored.test.ts › asks the stream from the event before the last one it took, naming no fingerprint, where the copy holds none for its cursor`.

### `device/fingerprint-missing-last-event-other`

While the copy holds no event fingerprint for its cursor, if the stream it opens at the event before the last one it took carries at the id of that last event an event of another event type, item, edge, version or time, then a device MUST end the catch-up or the held stream `copy_expired`.

**Reason:** the server was restored to an earlier point and has written another event under that id. The comparison misses a restored server that has since written only types the key does not read, which the server's own comparison finds once the copy holds a fingerprint.

**Tests:** `device/server-restored-fingerprints-live.test.ts › expires a copy whose last event, kept without a fingerprint, the restored server numbers as an event written at another time`.

### `device/unretired-write-kept`

While no event the device took and no read under `device/expire-write-lost` or `device/expire-rows-lost` has shown a write from this device to an item, an edge or a row that the server answered, a device MUST NOT let an event or a fill replace the content that write left in the copy, unless the event holds, or the server's item, its history, its edge or its row holds, the version and fingerprint the server answered for that write.

**Reason:** after a restore the stream can carry another writer's later version of the item before any event of this device's write, and a copy that took it would hold nothing of the write when the device compares it with the server (`device/restored-kept`), so the write would be lost without a word. On a server that kept the write, the event of the version its answer gave comes before any later one, so the content is held only until that event arrives (`device/set-aside-let-go`). That event is the write's own, or, where the server answered that the write changed nothing, the event of the write that made the version, which the device can have taken already (`device/receipt-unchanged-held`). The same holds of a row the device reads again because the server refused a write to it `409 row_changed`: the read can be a restored server's, so where a write to the row is unshown, the row that write left is the one compared (`device/restored-rows-final`), whatever the read or another client's later event brings.

**Tests:** `device/server-restored-shown-live.test.ts › keeps a put no event showed, whose row a refused delete had the device read from a restored server, where another client then %s it`, `device/server-restored-fingerprints-live.test.ts › keeps the content of an answered edit through the fill where the server holds another writer's text at the version it made`.

### `device/set-aside-let-go`

When events the device took and reads under `device/expire-write-lost` or `device/expire-rows-lost` have shown every write from this device to the content of an item or an edge, or to a table's rows, that the server answered, a device MUST let go of what a catch-up, a held stream or a drain set aside for those writes.

**Reason:** what is set aside stands in for content only this device is known to hold, so it lasts exactly as long as a write nothing has shown. Kept longer, it is compared in place of the row the copy holds: a restore drops the person's newest edit, and with no restore another client's purge, or a version thinned from the history, reads as a loss. A table left waiting for a comparison no fill will make holds every row write to it (`device/restored-rows-held`). The event that shows the last of the writes lets the row go in the step that takes the event. The head of a stream that compared the copy's cursor with the log and found nothing lost, or the next hydration or expiry, lets go of what is left, such as what an earlier release kept; a check at the head that finds a restore lets go of nothing. While a write is unshown, a later write of this device made on the outcome set aside takes its place, so what is kept is the newest. What a hydration sets aside waits for its comparison, whatever its replay shows (`device/shown-let-go`), and a table whose rows the copy dropped waits for its fill (`device/restored-rows-kept`).

**Tests:** `device/server-restored-shown-live.test.ts › keeps the newest edit after a restore to a backup taken later than %s`, `› keeps the newest edit after a restore to a backup taken earlier than %s`, `› queues nothing of an item another client purged after %s, with no restore`, `› shows the current version and queues nothing once the server thins the history after %s, with no restore`, `› keeps the newest weight of an edge moved twice before a catch-up, and nothing of one another client then deleted`, `› keeps an edit no event showed, where the catch-up that lets go of another item's row finds the restore`, `› lets go of a row and a table an earlier release left set aside at the next catch-up, and sends the row write they held`.

### `device/lost-edge-write`

When a device reads under `device/expire-write-lost` the edge of a create or update of this device that no later write of this device was made from, where no event the device took since has shown it, a device MUST take the write as lost where the server lacks the edge, or holds it, at any version, with a fingerprint other than the one the answer gave.

**Reason:** the server keeps no history of an edge, and a restored server gives a later version to content that never held the write: an edge the device wrote at version 4 with content A, which the restored server holds at version 3 with B and another writer then moves to version 4 with C, is not at an earlier version. On a server that kept the write, the write's own event comes before any later change, so an edge another writer changed since is shown by an event before any read. A write a later one was made from is held where the later one is, so it is not read: compared with the later content, it would read as lost. A later write made from another version was sent after the server lost this one, so it tells nothing of it.

**Tests:** `device/server-restored-fingerprints-live.test.ts › takes the latest edge update as lost where the server holds the edge with other content`, `› takes the latest edge update as held where the server holds the edge with the fingerprint its answer gave`, `device/server-restored-answers-live.test.ts › keeps an edit of a link the server lost where the next one was made from another client's`.

### `device/lost-edge-delete`

When a device reads under `device/expire-write-lost` the edge of a delete of this device that no `edge.deleted` event the device took since has shown, a device MUST take the delete as lost where the server holds the edge.

**Reason:** an edge's ID is not given again, so an edge the server holds after this device's delete, with no event of the delete, is one the server lost the delete of, whatever its version or content.

**Tests:** `device/server-restored-fingerprints-live.test.ts › takes a delete of an edge as lost where the server holds the edge`.

### `device/restored-same-content`

When a device compares an item the copy held with the server's under `device/restored-kept`, a device MUST take it as held where the server's item or its history holds the copy's version with the copy's fingerprint, and as lost otherwise, whatever the versions and times.

**Reason:** a version thinned from the server's history proves nothing, so an item the copy held from another writer at a version since thinned is taken as lost and kept blocked, and the person decides; the device never takes it as work this device made only because its snapshot is gone.

**Tests:** `device/server-restored-fingerprints-live.test.ts › takes the copy's edit as lost where another writer has written the item %s since the backup and the server holds other content`, `› takes the copy's edit as held where %s holds its version with its fingerprint`.

### `device/restored-edge-held`

When a device compares with the server's an edge that a kept answer to a create or update of this device names, and the copy holds the edge at no later version than that answer, a device MUST take it as held only where the server holds the edge with the fingerprint that answer gave, or, where the device had not found the server restored before the comparison and `device/restored-answer-judged` does not take the write as lost, at a later version than that answer.

**Reason:** the server keeps no history of an edge, so an edge this device wrote that the server holds with other content at the answer's version or earlier may be the server's state from before the write, and the write stays blocked for the person to release. Before any restore is found, as in a hydration of another slice (`device/restored-checked-before-clear`), a later version is another writer's change made after the write, and putting the write back would undo it; a restored server whose other writers renumber the edge past the answer's version is taken the same way, since with no history only the log can tell it apart. Once a catch-up or a fill has found the server restored, a later version proves nothing, since a restored server gives later versions to content that never held the write, so the write is kept, as an item's is (`device/restored-same-content`). An edge the copy holds at a later version than the answer holds another writer's change the copy took, and is compared under `device/restored-edge-observed`.

**Tests:** `device/server-restored-fingerprints-live.test.ts › takes this device's edge update as %s where the restored server %s`, `› takes this device's edge update as %s where %s`.

### `device/restored-edge-observed`

When a device compares with the server's an edge the copy held that no kept answer to a create or update of this device names, or that the copy holds at a later version than the latest such answer, a device MUST take it as held where the server holds the edge with the copy's fingerprint or at a later version.

**Reason:** the copy only took the edge from the server, or took another writer's change over this device's write, so an edge at a later version was moved on by another writer and the copy holds no work of the person's in it. An edge at the copy's version or earlier with other content lacks a change the copy held, and is put back, whatever this device's answer gave.

**Tests:** `device/server-restored-fingerprints-live.test.ts › takes the edge as held where the restored server holds the edge with the copy's fingerprint`, `› takes the edge as held where the restored server holds the edge at a later version`, `› takes the edge as lost where the restored server holds the edge %s`, `› takes the edge as lost where the restored server holds it behind the later change the copy took over this device's update`.

### `device/restored-edge-lost-only`

When a device queues under `device/restored-kept` an update of an edge the server holds, a device MUST name in it only the properties whose value the server's edge does not hold.

**Reason:** the server stores each property an update names over the edge's own and leaves the others (`edges/update-merge`), and an edge has no history to merge against. A property the server held already is not work the restore lost, and released on an edge changed since (`device/restored-edge-changed-base`), it would put its older value over a newer one.

**Tests:** `device/server-restored-answers-live.test.ts › lays only its own field of a link over the newer text of another client`, `› puts back only what a link lost, where the person changed another field of it since`.

### `device/restored-edge-release`

When a person releases a write queued under `device/restored-kept` for an edge the server holds, a device MUST send it naming as its base the version and fingerprint of the edge the server held when the copy was compared, or the base `device/restored-edge-changed-base` recorded for it since.

**Reason:** the person releases the write against the edge the device showed them, so a change to the edge since is refused (`edges/update-fingerprint`, `edges/delete-fingerprint`) rather than overwritten.

**Tests:** `device/server-restored-live.test.ts › keeps an edge update blocked on the edge another writer changed since, leaves it out of a release of every blocked write, and sends it on that edge when released alone`, `› keeps an edge update blocked where another writer removed the edge, and makes the edge again on the next release`.

### `device/restored-edge-changed`

If the server answers a write released under `device/restored-edge-release` `409 version_conflict`, then a device MUST keep the write blocked with the reason `server_restored`.

**Reason:** the edge changed after the person inspected it, and an edge has no history to merge against, so the person decides again.

**Tests:** `device/server-restored-live.test.ts › keeps an edge update blocked on the edge another writer changed since, leaves it out of a release of every blocked write, and sends it on that edge when released alone`.

### `device/restored-edge-changed-base`

When the server answers a write released under `device/restored-edge-release` `409 version_conflict`, a device MUST record as the write's base the version and fingerprint of the edge the answer carries as `current`.

**Reason:** a release that named the old base again would be refused the same way on every release. The recorded base is the edge the person is shown and decides on, so a release of it lands only on that edge.

**Tests:** `device/server-restored-live.test.ts › keeps an edge update blocked on the edge another writer changed since, leaves it out of a release of every blocked write, and sends it on that edge when released alone`.

### `device/restored-edge-gone`

If the server answers `404 edge_not_found` to an update released under `device/restored-edge-release`, then a device MUST keep the write blocked with the reason `server_restored`, and send it on its next release as the create `device/restored-kept` queues for an edge the copy held that the server lacks.

**Reason:** another writer removed the edge after the person inspected it, and an update of an edge the server does not hold is refused whatever it names, so the person's edge would be lost. The next release puts it back as a new edge, which the person can withdraw. A released delete answered `404` has done what the person asked.

**Tests:** `device/server-restored-live.test.ts › keeps an edge update blocked where another writer removed the edge, and makes the edge again on the next release`.

### `device/restored-edge-gone-occupied`

If the server answers `409 id_reused` or `400 edge_constraint_violation` to a create sent under `device/restored-edge-gone`, then a device MUST keep the write blocked with the reason `server_restored`.

**Reason:** an edge the key may not read holds the ID, or another writer's edge now holds the triple or the place the edge would take, and the device has not compared the person's work with it, so it neither drops the work nor lays it on that edge. The writes stay blocked until the person withdraws them, as a recreated item does (`device/restored-original-occupied`).

**Tests:** `device/server-restored-live.test.ts › keeps an edge made again blocked where another writer's edge now joins the same items`.

### `device/restored-release-same`

When a person releases the writes queued under `device/restored-kept` for an item, and the server's item holds, at any version, the fingerprint the copy holds for the item, a device MUST withdraw those of them that change the item's `type`, `tier`, `occurred_at`, `source_id` or `properties`, send none of them, and take the server's values of those fields.

**Reason:** the server already holds what the person's content writes made, under whatever version. The fingerprint counts no tag and no state (`versions/fingerprint-fields`), so a tag the server lacks and a kept removal go on as `device/restored-tags-add-only` and `device/restored-own-metadata` give.

**Tests:** `device/server-restored-fingerprints-live.test.ts › withdraws the writes and sends nothing where the server's item holds the copy's content at another version`, `device/server-restored-fingerprints-live.test.ts › makes no conflict and no copy where the lost writes took the content back to what the restored server holds`.

### `device/restored-release-exact`

When a person releases the writes queued under `device/restored-kept` for an item the server holds, the server's current version and fingerprint are the base of the earliest of them, and they form a chain `device/receipt-chain-broken` does not find broken, a device MUST send one edit setting the item's fields to the copy's, with `properties_mode: replace` and `version_match: exact`, naming the server's current version and fingerprint.

**Reason:** the server holds exactly what the person's first lost write was made against, and the copy holds what the person's writes left together with every change the copy took from the server after them, so one edit of the copy's content puts all of it back. Writes replayed as they were made would drop a change the copy took between them: a device that wrote version 2 with A, then took another writer's version 3 with W, holds W, which a replay of A alone loses. The exact precondition refuses the edit if the item changes before it lands (`versions/exact-fingerprint`), and the device then keeps a copy (`device/restored-release-collision`). A lost create, whose base is absent, is made again under `device/restored-original-absent`.

**Tests:** `device/server-restored-fingerprints-live.test.ts › sends one exact edit of the copy's content naming the server's current version and fingerprint, for writes that follow one another`, `device/server-restored-fingerprints-live.test.ts › puts back two devices' lost versions of one item without overwriting either, where %s`.

### `device/restored-release-merge`

When a person releases the writes queued under `device/restored-kept` for an item, the server's current version or fingerprint is not the base of the earliest of them but the server's history holds that base, and they form a chain `device/receipt-chain-broken` does not find broken, a device MUST send one edit of the copy's fields, naming that base, with `properties_mode: replace`, no `version_match: exact` and no `conflict`.

**Reason:** the server merges the edit against the base it holds (`versions/base-fingerprint-match`), so a field only one side changed takes that side's value. The edit carries the change of every kept write, so it names the base of the earliest, not the outcome an earlier write answered that each later write names when it is sent in turn (`device/receipt-dependent-base`). A field both sides changed is refused with `409 version_conflict` (`versions/stale-collision`) whatever its type's `merge_policy`, so that neither side's value is lost to a `last_writer_wins` resolution. This is the one update a drain sends without `conflict=auto` (`queue-and-verdicts/update-asks-auto`).

**Tests:** `device/server-restored-live.test.ts › sends a merge of an edit the restored server lost without asking the server to resolve`, `device/server-restored-answers-live.test.ts › keeps what the person typed since where the copy of a first lost edit lands ahead of a second one, which is released after`.

### `device/restored-release-collision`

If the server answers the edit `device/restored-release-exact`, `device/restored-release-merge` or `device/restored-answer-base` sends `409 version_conflict` or `409 ancestor_unavailable`, then a device MUST keep the copy's item under `device/restored-release-copy`, and send nothing more for those writes.

**Reason:** a collision, or an item changed since the device compared it, keeps both sides: the server's item as it holds it, and the person's work in a conflicted copy. The copy ends the release, so a release never loops and an edit is never tried twice.

**Tests:** `device/server-restored-fingerprints-live.test.ts › keeps the copy's content as a conflicted copy, sending nothing more for the writes, where the server answers the exact edit %s`.

### `device/restored-release-copy`

When a person releases the writes queued under `device/restored-kept` for an item the server holds, and neither the server's item nor its history holds the base of the earliest of them, a device MUST keep the copy's item as a conflicted copy (`device/conflicted-copy-door`) in place of sending them, and take the server's item as the server holds it.

**Reason:** the base is unproven, so no merge can be proved and an edit would overwrite content the person never saw. The person's work is kept beside the server's, to be compared by a person. An item lost with no answer kept for it has no base, so it takes this path too.

**Tests:** `device/server-restored-fingerprints-live.test.ts › keeps the copy's content as a conflicted copy where nothing the server holds is the version the earliest lost write was made from`, `› keeps the copy's content as a conflicted copy where the writes do not each follow the one before, though the earliest was made from the server's version`, `device/server-restored-fingerprints-live.test.ts › puts back two devices' lost versions of one item without overwriting either, where %s`.

### `device/restored-release-refused`

If the server refuses the edit `device/restored-release-exact` or `device/restored-release-merge` sends for a reason a later send cannot clear, other than those `device/restored-release-collision` names, then a device MUST keep the writes blocked with the reason `server_restored`.

**Reason:** a `400 invalid_properties` for the merged result, a move of the item to another type, or a `404` for an item purged since the comparison is about what the server now holds, not the person's work, so the work is kept for the person and never refused and dropped.

**Tests:** `device/server-restored-fingerprints-live.test.ts › keeps the writes blocked where the server refuses the exact edit for a reason a later send cannot clear`.

### `device/restored-release-refused-next`

When a person releases again writes kept blocked under `device/restored-release-refused`, a device MUST keep the copy's item under `device/restored-release-copy`, or, where the refusal was `404`, read the item with the bin included and release the writes under `device/restored-original-found` where it finds the item, or under `device/restored-original-absent` where it finds none.

**Reason:** the edit was refused once for what the server holds, and the same edit would be refused again, so the person's work goes beside the server's item, or in its place where there is none. A `404` to an edit does not prove the item gone: an item in the bin gives it too.

**Tests:** `device/server-restored-fingerprints-live.test.ts › keeps the writes blocked where the server refuses the exact edit for a reason a later send cannot clear`, `› reads the item with the bin included on the next release, and releases the writes under the item it finds`.

### `device/unproven-edit-released`

When a caller releases an update of an item that named a fingerprint and is blocked `ancestor_unavailable`, a device MUST read the item and send the update again where the server's item or its history holds the version the update names with the fingerprint it names, and otherwise keep the copy's item as a conflicted copy (`device/conflicted-copy-door`) in place of sending the update.

**Reason:** the server refuses a base as unproven where it holds other text at that version, after a restore, a thinning or on a second server, and refuses it the same way on every send, so a release that sent it again would leave a withdraw, which loses the work, as the only way out; the copy keeps the work beside the item. The server also refuses a base whose fingerprint it has not filled yet (`versions/fingerprint-unfilled-null`). A read whose content at that version gives the fingerprint the update named shows the same text, so the update goes again and the server takes it once filled, with no spare copy.

**Tests:** `device/classification.test.ts › shows the later edit the server took over a write blocked %s to the same field, and lays the write whole again on release`, `› sends an update blocked ancestor_unavailable again on release where a read shows the server holds its base with the fingerprint it named`.

### `device/restored-original-absent`

When a person releases the writes queued under `device/restored-kept` for an item the server holds neither out of the bin nor in it, a device MUST create the item again under its own ID, as `device/restored-kept` queues a create, naming `mode: create_only`, and not ask for a conflicted copy.

**Reason:** there is no original to keep the person's work beside, and a create under the ID the copy held is the item itself, so it needs no link. Another writer can put an item at the ID or the natural key between the read and the create, and a create without the mode would be acknowledged with that item and write none of the person's content (`items/create-repeat`). Under `create_only` the server refuses it instead (`items/create-only-id`, `items/create-only-source`).

**Tests:** `device/server-restored-live.test.ts › keeps blocked an item made again where another writer made an item at its ID, and keeps a copy beside it once released again`.

### `device/restored-original-occupied`

If the server answers a create `device/restored-original-absent` sends `409 item_exists`, `409 id_reused` or `403 type_not_permitted`, then a device MUST keep the writes blocked with the reason `server_restored`.

**Reason:** an item now holds the ID or the natural key, and the device has not compared the person's work with it, so it neither withdraws the work nor lays it on that item.

**Tests:** `device/server-restored-live.test.ts › keeps blocked an item made again where another writer made an item at its ID, and keeps a copy beside it once released again`.

### `device/restored-original-found`

When a person releases again writes kept blocked under `device/restored-original-occupied`, or under `device/restored-release-refused` for a `404`, and a read with the bin included finds the item `details.existing_id` named or the item at the ID, a device MUST release the writes under `device/restored-release-same` where that item holds the copy's fingerprint, under `device/restored-release-copy` where it is in the bin, and otherwise as `device/restored-release-exact`, `device/restored-release-merge`, `device/receipt-chain-broken` and `device/restored-release-copy` give.

**Reason:** the item there is compared as any original is, so content it already holds is withdrawn and other content is kept beside it. An item in the bin takes no edit, so the work goes beside it as a copy (`versions/copy-asked-in-bin`). A read that finds no item sends the release down `device/restored-original-absent` again; where an item the key may not read holds the ID, that create is refused `409 id_reused` again and the writes stay blocked until the person withdraws them, because no copy can be asked for beside an original the key cannot read (`versions/copy-asked-missing`).

**Tests:** `device/server-restored-live.test.ts › keeps blocked an item made again where another writer made an item at its ID, and keeps a copy beside it once released again`.

### `device/conflicted-copy-door`

When a device keeps content as a conflicted copy, a device MUST ask the server for it with `POST /items` naming `conflicted_copy_of` with the original's ID, an ID the device made and recorded before it sent the request, the content it keeps, and the tags of what it keeps.

**Reason:** the server writes the copy, its tags, its edges and its link to the original together, under the right to write the copy's type under the original's source (`versions/copy-asked-authorized`), so a key that may write the type the device held under that source may ask for the copy, even where the original is in the bin or has moved to another type (`versions/copy-asked`), which a device could not do with its own writes when the original is in the bin or the key holds no grant on `derived-from`. An ID recorded first lets a retry after a lost answer find the same copy (`versions/copy-asked-repeat`), and lets a folder bind the file to it before any scan can claim it.

**Tests:** `device/server-restored-live.test.ts › keeps blocked an item made again where another writer made an item at its ID, and keeps a copy beside it once released again`, `device/folders-unproven.test.ts › keeps a file whose text the item never held as a conflicted copy, bound to an id made for it, and leaves the original alone`.

### `device/conflicted-copy-refused`

If the server refuses a request `device/conflicted-copy-door` sends, other than for a reason a later send can clear, then a device MUST keep the content it would have copied as a blocked write.

**Reason:** the content is the person's, and a copy the server refused is no reason to lose it. The person can release or withdraw it.

**Tests:** `device/server-restored-fingerprints-live.test.ts › keeps the content of a conflicted copy the server refused as a blocked write`, `device/folders-unproven.test.ts › keeps the file bound to its copy when the server refuses the copy, and asks for no other`.

### `device/conflicted-copy-released`

When a person releases content kept under `device/conflicted-copy-refused`, a device MUST ask for the copy again under the ID it recorded for it under `device/conflicted-copy-door` or, since, under `device/conflicted-copy-id-reused`, and under the fresh idempotency key `device/restored-release-fresh-key` gives.

**Reason:** a folder keeps the file bound to that ID, and a refusal does not prove the copy was not written, so a request under another ID could make a second copy. The server kept the refusal under the old key, which would answer the same refusal again, and a copy already written at the ID is acknowledged as it stands (`versions/copy-asked-repeat`).

**Tests:** `device/server-restored-fingerprints-live.test.ts › asks again for the copy a release brings back under the ID it recorded and a fresh key`, `device/folders-unproven-restores.test.ts › asks again for a refused copy a person releases, under the id it recorded and a fresh key`.

### `device/conflicted-copy-id-reused`

If the server refuses a request `device/conflicted-copy-door` sends `409 id_reused`, then a device MUST record a fresh ID for the copy in place of the one it sent, wherever that ID is recorded or bound, before it asks for the copy again.

**Reason:** another item holds the ID (`versions/copy-asked-id-taken`), so the server refuses the same ID on every release and the content could never be copied. The refusal is definitive, so no copy was written under the old ID, and the folder binds its file to the new one before the request.

**Tests:** `device/server-restored-fingerprints-live.test.ts › records a fresh ID for a copy the server refuses 409 id_reused before it asks again`, `device/folders-unproven.test.ts › asks again under a fresh id when the server says the copy's id is another item's`.

### `device/restored-tags-add-only`

When a device puts back under `device/restored-kept` the tags of an item, a device MUST queue an `add_tag` for each tag the copy held that the server's item lacked when the copy was compared, and no tag replace or tag removal.

**Reason:** a tag the server holds that the copy lacks may be another writer's work the person never saw, and a device keeps no record of its own tag writes to tell a tag the person removed from one the server gained since, so recovery never removes a tag. A tag removal the restore lost stays lost: the tag comes back, and the person can remove it again. Each `add_tag` adds its own tag and nothing else, on its first release and on every release after a refusal, so no release of it removes a tag another writer added since; a replace would, once released without the tags it read (`queue-and-verdicts/replace-tags-released-unconditional`). An item the device queues the create of gets its tags from the `add_tag` writes that wait on the create.

**Tests:** `device/server-restored-live.test.ts › puts back the tags the restored server lost from an item it still holds`, `› puts back each tag of an item made since the backup as an add of that tag, waiting on the create`, `› puts back an edit and the tags this device held, and removes no tag the restored server holds or another writer adds since`.

### `device/restored-state-kept`

When a device puts back under `device/restored-kept` an item without a kept delete, restore, trash or change of state of this device to it, a device MUST NOT queue a delete, a restore, a trash or a change of state of the item.

**Reason:** a state the server holds may be another writer's choice the person never saw, and a content write says nothing of the state, so recovery keeps the server's state.

**Tests:** `device/server-restored-live.test.ts › puts back no trash another client made of an item alone, and leaves the children and parts it left in place`.

### `device/restored-own-metadata`

When a device puts back under `device/restored-kept` a change of state of this device that it keeps, other than one `device/restored-archive-from-bin` queues, a device MUST send it as `POST /items/{id}/transition` naming as `from` the state the server's item was in when the copy was compared, and that item's version and fingerprint then, or the state, version and fingerprint `device/restored-lifecycle-changed-base` recorded since.

**Reason:** a change of state is sent only from the person's own kept write, and only against the state and content the person's release was judged on, so another writer's change since is refused (`items/transition-from`, `versions/lifecycle-fingerprint`) rather than undone. A change of state moves no version (`versions/state-keeps-version`), so the version alone would not show that another writer archived an item the person saw active. A state or extension write alone keeps no fingerprint, so whether the server lost one is still judged by time (`device/restored-kept`).

**Tests:** `device/server-restored-fingerprints-live.test.ts › puts back an archive as a transition from the state the server's item was in, naming its version and fingerprint`, `device/server-restored-order-live.test.ts › puts back an archive the copy had not read back`, `› leaves active a note another client took out of the archive since the backup`.

### `device/restored-archive-from-bin`

When a device puts back under `device/restored-kept` an archive of this device that it keeps, of an item the server held in the bin when the copy was compared, a device MUST queue in one step a restore of the item, sent as `device/restored-restore-guarded` sends a restore, and a transition to `archived` that waits on the restore, sent as `device/restored-own-metadata` sends a change of state but naming `active` as `from`.

**Reason:** the server's graph holds no move from `trashed` to `archived` (`items/transition`), so one transition would be refused `400 invalid_transition` and the archive lost. A restore moves no version and leaves the content (`versions/state-keeps-version`), so the archive names the version and fingerprint the restore names. The archive waits on the restore, so it is held while the restore is blocked (`queue-and-verdicts/held-for-dependency`) and refused unsent where the restore is refused or dead (`queue-and-verdicts/dependency-refused`). Where another writer brought the item out of the bin before the restore went, the restore is taken out (`device/restored-restore-met`) and the archive goes on its own. Queued in one step, a device that stops between them keeps both or neither.

**Tests:** `device/server-restored-fingerprints-live.test.ts › puts back an archive of an item the restored server holds in the bin as a restore and then an archive that waits on it, %s`.

### `device/restored-tags-after-restore`

When a device puts back under `device/restored-kept` a tag of this device that it keeps, of an item the server held in the bin when the copy was compared, together with a change of state of this device out of the bin, a device MUST queue the tag after the restore that change of state puts back, waiting on it.

**Reason:** the server refuses a tag of an item in the bin (`items/write-in-bin`), so a tag sent first would be refused and lost. Waiting on the restore, the tag is held while the restore is blocked and goes once the restore lands, is taken out (`device/restored-restore-met`) or is kept as a move to `active` (`device/restored-restore-moved-on-waiting`). Queued ahead of an archive that waits on the restore too, the tag is not held behind the archive where the archive is blocked. A tag of an item kept with a move into the bin goes first, while the item is still out of the bin.

**Tests:** `device/server-restored-fingerprints-live.test.ts › puts back an archive of an item the restored server holds in the bin as a restore and then an archive that waits on it, %s`.

### `device/restored-edit-after-restore`

When a device puts back under `device/restored-kept` an edit of this device that it keeps, of an item the server held in the bin when the copy was compared, together with a change of state of this device out of the bin, a device MUST queue the edit after the restore that change of state puts back, waiting on it.

**Reason:** the server refuses an edit of an item in the bin (`items/write-in-bin`), so an edit sent first would not land on the item. Waiting on the restore, the edit is held while the restore is blocked and goes once the restore lands. Queued after an archive that waits on the restore too, the edit names the version the archive named, since a change of state moves no version (`versions/state-keeps-version`), and the archive is not refused for a version the person's own edit made. Waiting on the restore alone, the edit is not held where the archive is blocked. An edit of an item kept with a move into the bin goes first, while the item is still out of the bin.

**Tests:** `device/server-restored-fingerprints-live.test.ts › puts back an edit of an item the restored server holds in the bin after the restore and the archive, waiting on the restore`.

### `device/restored-delete-transition`

When a device puts back under `device/restored-kept` a delete of an item of this device that it keeps, other than one `device/restored-trash-named`, `device/restored-trash-retrashed` or `device/restored-trash-reaches-kept` queues, a device MUST send it as a transition to `trashed`, as `device/restored-own-metadata` sends a change of state.

**Reason:** `DELETE /items/{id}` takes no `from`, and a transition into the bin takes what a delete takes (`items/trash-cascade`), so the transition is the delete with the state the person saw checked in the same write.

**Tests:** `device/server-restored-live.test.ts › puts back in the bin an item the restored server holds out of it after this device trashed it`.

### `device/restored-restore-guarded`

When a device puts back under `device/restored-kept` a restore of an item of this device that it keeps, a device MUST send it naming the version and fingerprint of the server's item when the copy was compared, or those `device/restored-lifecycle-changed-base` recorded since.

**Reason:** a restore acts only on an item in the bin (`items/restore`), so the state is checked by the operation itself, and the version and fingerprint check the content (`versions/lifecycle-fingerprint`).

**Tests:** `device/server-restored-fingerprints-live.test.ts › puts back a restore from the bin naming the version and fingerprint of the server's item`.

### `device/restored-restore-met`

If the server answers `400 invalid_transition` to a restore sent under `device/restored-restore-guarded` or `device/restored-archive-from-bin`, and a read of the item after the answer finds it `active`, or finds it out of the bin while an archive `device/restored-archive-from-bin` queued waits on the restore, then a device MUST take the restore out of the queue.

**Reason:** a restore of a live item is refused on every send (`items/restore-live`). Where the item is `active`, what the person's restore would do holds. Where an archive waits on the restore, the restore is only the archive's way out of the bin, which another writer already took, and the archive keeps the person's intent. Kept blocked, the restore would hold every write that waits on it behind a write that can never land. Taken out, it leaves those writes to go as if it had never been queued, each judged by the server on the state and content it names, so another writer's change since is still refused rather than undone.

**Tests:** `device/server-restored-fingerprints-live.test.ts › puts back an archive of an item the restored server holds in the bin as a restore and then an archive that waits on it, %s`, `› takes out a lone restore another client met, sending it once`.

### `device/restored-restore-moved-on`

If the server answers `400 invalid_transition` to a restore sent under `device/restored-restore-guarded`, and a read of the item after the answer finds it out of the bin in a state other than `active`, and no archive `device/restored-archive-from-bin` queued waits on the restore, then a device MUST keep the restore as a transition to `active` naming as `from` the state the read found.

**Reason:** another writer brought the item out of the bin and then moved it on, or brought it back `archived` with another item (`items/restore-state`), so the person's copy, which holds the item `active`, is not what the server holds, and the person decides on the item as it now stands (`device/restored-lifecycle-changed`). A restore of an item out of the bin is refused on every send (`items/restore-live`), so the person's intent is kept as the write that would carry it out on that item, and a release of it is judged by the server on the state, version and fingerprint the read found (`device/restored-lifecycle-changed-base`).

**Tests:** `device/server-restored-fingerprints-live.test.ts › keeps a lone restore another client met and then archived as a move to active from archived, and sends the tag that waited on it`.

### `device/restored-restore-moved-on-waiting`

When a device keeps a restore as a transition under `device/restored-restore-moved-on`, a device MUST stop holding on it the writes that waited on it.

**Reason:** a write waits on a restore it does not move with, such as a tag `device/restored-tags-after-restore` queues, only for the item to leave the bin, which another writer already did. Held on a write the person has still to decide, it would wait on a choice it does not depend on.

**Tests:** `device/server-restored-fingerprints-live.test.ts › keeps a lone restore another client met and then archived as a move to active from archived, and sends the tag that waited on it`.

### `device/restored-state-guarded`

When a device puts back under `device/restored-trash-named` a trash of an item, a device MUST name in its entry, as `from`, the state the server's item was in when the copy was compared, and that item's version and fingerprint then, or the state, version and fingerprint `device/restored-lifecycle-changed-base` recorded since.

**Reason:** a named trash takes only the items it names (`items/trash-named`), which an ordinary transition into the bin would not keep, and its entry checks the state in the write that moves the items (`items/trash-named-from`, `items/trash-named-from-same-write`), so another writer's archive since is refused rather than undone.

**Tests:** `device/server-restored-fingerprints-live.test.ts › puts back a trash that named an item alone naming the state, version and fingerprint of the server's item`.

### `device/restored-lifecycle-changed`

If the server answers `409 version_conflict` or `409 state_conflict` to a write sent under `device/restored-own-metadata`, `device/restored-archive-from-bin`, `device/restored-delete-transition`, `device/restored-restore-guarded` or `device/restored-state-guarded`, or `400 invalid_transition` to a restore sent under `device/restored-restore-guarded` or `device/restored-archive-from-bin` other than one `device/restored-restore-met` takes out, then a device MUST keep the write blocked with the reason `server_restored`.

**Reason:** another writer changed the item's content or state after the person inspected it, so the person decides again on what the server now holds, and a removal or a move the person made is never refused and dropped.

**Tests:** `device/server-restored-live.test.ts › keeps a removal blocked on the item another writer changed since, leaves it out of a release of every blocked write, and sends it on that item when released alone`, `device/server-restored-fingerprints-live.test.ts › puts back an archive of an item the restored server holds in the bin as a restore and then an archive that waits on it, %s`.

### `device/restored-lifecycle-changed-base`

When the server answers `409 version_conflict` or `409 state_conflict` to a write sent under `device/restored-own-metadata`, `device/restored-archive-from-bin`, `device/restored-delete-transition`, `device/restored-restore-guarded` or `device/restored-state-guarded`, or `400 invalid_transition` to a restore sent under `device/restored-restore-guarded` or `device/restored-archive-from-bin` other than one `device/restored-restore-met` takes out, a device MUST record as the write's base the state, version and fingerprint of the server's item, as the answer's `current` gives them or, where the answer carries no `current` (as with a `state_conflict` or an `invalid_transition`), as a read of the item after the answer gives them.

**Reason:** a release that named the old state, version and fingerprint again would be refused the same way on every release. The recorded base is the item the person is shown and decides on, so a release of it lands only on that item. A `state_conflict` carries no item (`items/transition-from-details`, `items/trash-named-from`), so the device reads it. A restore refused `invalid_transition` is kept where the read still finds the item in the bin, or finds it in another state out of the bin (`device/restored-restore-moved-on`), and the person decides on the item as it now stands.

**Tests:** `device/server-restored-live.test.ts › keeps a removal blocked on the item another writer changed since, leaves it out of a release of every blocked write, and sends it on that item when released alone`.

### `device/restored-rows-release`

When a person releases a row write queued under `device/restored-rows-kept`, a device MUST send each of its operations whose base it can read naming the version and fingerprint of the row the server held when the copy was compared, or the base `device/restored-rows-changed-base` recorded for it since, or, for a `put`, `version: 0` where the server held no row.

**Reason:** the row has no history to merge against, so the write lands only on the row the person inspected (`tables/rows-write-version`, `tables/rows-delete-fingerprint`), and a row another writer changed since is refused rather than replaced. A `patch` of a row the server does not hold goes as `device/restored-rows-release-absent` gives.

**Tests:** `device/server-restored-live.test.ts › releases the final outcome of each row this device wrote since the backup, an undo among its writes, on the row the restored server holds`, `› keeps a released row write blocked on the row another writer changed since, and sends it again on that row only when released alone`.

### `device/restored-rows-release-absent`

When a person releases a `patch` queued under `device/restored-rows-kept` of a row the device recorded as absent, because the server held no row under that ID when the copy was compared or because `device/restored-rows-changed-base` or `device/restored-rows-patch-gone` recorded it so since, a device MUST send it as a `put` of the whole row the copy holds, naming `version: 0`.

**Reason:** the server refuses a `patch` of a row it does not hold whatever it names, and takes `version: 0` only in a `put` (`tables/rows-write-version-zero`), so a patch sent as it was would be refused and the person's row lost. The put brings the row back as the copy holds it, and is refused if another writer put the row since.

**Tests:** `device/server-restored-live.test.ts › keeps a released patch blocked where another writer deleted the row since, then puts the whole row back naming it absent`.

### `device/restored-rows-absent-partial`

If a device would send a `put` under `device/restored-rows-release-absent` of a row the copy does not hold every value of, then a device MUST keep that operation in a kept write of its own, blocked with the reason `server_restored`, and keep the row the copy holds.

**Reason:** a row with a value withheld from the key is held without it (`tables/rows-event-withheld`), and a put of what the copy holds would bring the row back without the value the person never saw. The person decides, and nothing of the row is dropped. The other operations of the kept write it was in go without it, so no row waits on one the device never sends.

**Tests:** `device/server-restored-live.test.ts › puts back a patch and a delete of rows holding a value withheld from the device's key, naming their version and the values it may read, and keeps blocked a row it cannot put back whole`, `› sends the other rows of a kept write once a partly readable row in it is found gone, keeping that row blocked in a write of its own`.

### `device/restored-rows-patch-gone`

If the server answers `404 row_not_found` to a `patch` released under `device/restored-rows-release`, `device/restored-rows-release-withheld` or `device/record-unread-rows-release`, then a device MUST keep the write blocked with the reason `server_restored` and record the row as absent as its base.

**Reason:** the row went after the comparison and before the send, and a patch of a row the server does not hold is refused whatever it names. The next release sends it as a `put` naming `version: 0` (`device/restored-rows-release-absent`), so the person's row comes back only where no writer put it again.

**Tests:** `device/server-restored-live.test.ts › keeps a released patch blocked where another writer deleted the row since, then puts the whole row back naming it absent`, `device/server-restored-set-aside-live.test.ts › puts back whole on the next release a row patched without a base that another writer deleted, with the row sent beside it`.

### `device/restored-rows-release-withheld`

When a person releases a `put` or a `patch` queued under `device/restored-rows-kept` to a row holding a value withheld from the device's key, a device MUST send it as a `patch` of the columns the key may read, naming the row's version and, as `expect`, the values of those columns the server held when the copy was compared, or those `device/restored-rows-changed-base` recorded since.

**Reason:** the key is answered no fingerprint for such a row and may name none (`tables/rows-fingerprint-withheld`), so the device keeps the person's visible change and names the precondition it can establish. A `put` would carry the withheld value the key never saw. A delete stays a delete (`device/restored-rows-delete-withheld`).

**Tests:** `device/server-restored-live.test.ts › puts back a patch and a delete of rows holding a value withheld from the device's key, naming their version and the values it may read, and keeps blocked a row it cannot put back whole`.

### `device/restored-rows-delete-withheld`

When a person releases a `delete` queued under `device/restored-rows-kept` of a row holding a value withheld from the device's key, a device MUST send it as a `delete` naming the row's version and, as `expect`, the values of the columns the key may read that the server held when the copy was compared, or those `device/restored-rows-changed-base` recorded since.

**Reason:** the person removed the row, and a patch of what the key can read would leave it there. The key may delete such a row (`tables/rows-withheld-delete`) and name in `expect` only the columns it may read (`tables/rows-withheld-write`), so the delete lands only on the row the person inspected.

**Tests:** `device/server-restored-live.test.ts › puts back a patch and a delete of rows holding a value withheld from the device's key, naming their version and the values it may read, and keeps blocked a row it cannot put back whole`.

### `device/restored-rows-changed`

If the server answers a row write released under `device/restored-rows-release`, `device/restored-rows-release-withheld` or `device/restored-rows-delete-withheld` `409 row_changed`, then a device MUST keep each row write of that batch blocked with the reason `server_restored`.

**Reason:** a row changed after the person inspected it, and the batch landed none of its writes (`tables/rows-all-or-none`), so the person decides again on what the server now holds.

**Tests:** `device/server-restored-live.test.ts › keeps a released row write blocked on the row another writer changed since, and sends it again on that row only when released alone`.

### `device/restored-rows-changed-base`

When the server answers a row write released under `device/restored-rows-release`, `device/restored-rows-release-absent`, `device/restored-rows-release-withheld` or `device/restored-rows-delete-withheld` `409 row_changed`, a device MUST record as the base of each row write of that batch whose row the answer names the row's `version` and `fingerprint` that `details.rows` gives, as absent where it gives `null` as the version, and, for a `patch` or a `delete` refused under `tables/rows-expect-changed`, the values `details.row` gives.

**Reason:** a release that named the old base again would be refused the same way on every release, as would the second of two kept writes to one row released in separate batches. The recorded base is the row the person is shown and decides on, so a release of it lands only on that row.

**Tests:** `device/server-restored-live.test.ts › keeps a released row write blocked on the row another writer changed since, and sends it again on that row only when released alone`.

### `device/restored-rebased-release-one`

When a person releases every blocked write at once, a device MUST NOT send an edge, row or lifecycle write whose base `device/restored-edge-changed-base`, `device/restored-rows-changed-base` or `device/restored-lifecycle-changed-base` recorded.

**Reason:** that base is another writer's change, which the person has not yet inspected, so only a release of that edge, row or item by the person sends a write over it. Releasing every blocked write at once is a choice to send the person's work, not to replace what another writer changed independently.

**Tests:** `device/server-restored-live.test.ts › keeps a released row write blocked on the row another writer changed since, and sends it again on that row only when released alone`, `device/server-restored-live.test.ts › keeps an edge update blocked on the edge another writer changed since, leaves it out of a release of every blocked write, and sends it on that edge when released alone`, `› keeps a removal blocked on the item another writer changed since, leaves it out of a release of every blocked write, and sends it on that item when released alone`.

### `device/restored-release-fresh-key`

When a device sends again a write kept under this section, a request `device/conflicted-copy-door` sends included, whose last send the server answered with a refusal it keeps under the key (`items/idempotency-not-kept`), other than `409 idempotency_key_in_flight`, a device MUST send it under a fresh idempotency key.

**Reason:** the server keeps every refusal other than a `401`, a `403` or a `5xx` under its key (`items/idempotency-not-kept`), so the same request sent again under that key is answered from the record with the refusal it already had (`items/idempotency-replay`), and a changed one, such as an edge or row write rebased on what the server now holds (`device/restored-edge-changed-base`, `device/restored-rows-changed-base`), a patch sent as a put (`device/restored-rows-release-absent`) or a copy asked under a fresh ID (`device/conflicted-copy-id-reused`), is refused `422 idempotency_key_reused` (`items/idempotency-reused`), on every release. The refusal applied nothing, so a fresh key writes nothing twice, and a copy asked again under the ID the device recorded is found by that ID if it exists (`versions/copy-asked-repeat`). A send with no answer keeps its key (`device/restored-release-uncertain`), and so does one answered `409 idempotency_key_in_flight`, which says nothing of whether the first send commits.

**Tests:** `device/server-restored-live.test.ts › keeps an edge update blocked where another writer removed the edge, and makes the edge again on the next release`.

### `device/restored-release-uncertain`

While a device holds no answer that says whether the server took the last send of a write kept under this section, a device MUST send it again with that send's body, idempotency key and IDs.

**Reason:** the server may hold the write under that key, and only the same request is answered from its record; a changed request, a fresh key or a fresh ID could apply the write twice or make a second copy.

**Tests:** `device/server-restored-fingerprints-live.test.ts › sends a release again with its body, key and IDs where no answer says whether the server took it`.

### `device/restored-record-unread`

If a device drains a released write that it kept under `device/restored-kept`, `device/restored-rows-kept`, `device/unproven-edit-released` or `device/write-unproven-blocked` and cannot read the record of what the write is sent against, then a device MUST give the write the verdict `blocked` with the reason `record_unread` in place of sending it.

**Reason:** the device cannot tell whether the write is safe to send, and a write that stayed waiting would fail the same way at every drain, with no way to release or withdraw it. Blocked, the person withdraws it, or releases it to go without that record, as after a set-aside (`device/set-aside-record-unread`).

**Tests:** `device/server-restored-set-aside-live.test.ts › holds a released edit again where the record of what it was compared with does not read at a drain`.

### `device/restored-rows-bulk-release`

When a person releases every blocked write at once, a device MUST NOT send a row write queued under `device/restored-rows-kept` without the precondition `device/restored-rows-release`, `device/restored-rows-release-withheld` or `device/restored-rows-delete-withheld` gives it.

**Reason:** releasing all blocked writes is a choice to send the person's work, not to replace a row another writer changed independently.

**Tests:** `device/server-restored-live.test.ts › keeps a released row write blocked on the row another writer changed since, and sends it again on that row only when released alone`, `› releases the final outcome of each row this device wrote since the backup, an undo among its writes, on the row the restored server holds`.

### `device/refill-own-write-proven`

When a hydration brings an item, an edge or a row that a kept answer to a write of this device names, at that answer's version or a later one and at its time or later, a device MUST NOT take the write as held unless the item, its history, the edge, the row or an event the device took holds the answered version with the answered fingerprint.

**Reason:** a restored server gives a number and a time again to other content, so an equal or later number or time on a refill proves nothing of the write. Two servers on copies of the same data can each take an exact write at the base they share, so a device that wrote to one and meets the other can find another writer's content at the version its own answer gave.

**Tests:** `device/server-restored-fingerprints-live.test.ts › takes the copy's edit as lost where another writer has written the item %s since the backup and the server holds other content`, `› takes this device's edge update as %s where the restored server %s`.

### `device/restore-archive-not-expired`

When the server restores an archive or a backup into the instance a copy is built from, a device MUST NOT end a catch-up of the copy `copy_expired`.

**Reason:** an archive restore and a backup restore add to what the instance holds and write their own events, so the copy's work since stays on the server and the log goes on past the copy's cursor.

**Tests:** `device/server-restored-live.test.ts › keeps newer work through an archive restore and a backup restore, expiring nothing`.

## What a device never does locally

Each rule here holds because the silent alternative is a working copy that disagrees with the server with nothing anywhere to say so.

### `device/edit-sends-named`

When a device sends an edit, a device MUST send each property the caller named with the value the caller gave it, and no property the caller did not name, but where `queue-and-verdicts/edit-drops-unchanged` or `queue-and-verdicts/whole-moved-onto-answer` says otherwise.

**Reason:** two values for one field are the server's to reconcile; a device that combined them would have to be believed by every other device. An edit a drain moves onto another version is the one case that sends other properties than the caller named: it drops those the caller left as they were read, and an edit that sends its properties whole sends the answer's properties with the caller's changes laid over them.

**Tests:** `device/local-refusals.test.ts › refuses to merge two values for one field`.

### `device/edit-takes-answer`

When the server answers an edit, a device MUST hold the item that a read of it after the answer returns, and not the item the answer carried (`queue-and-verdicts/success-read-again`).

**Reason:** the answer settles the write, not what the credential may read of the item, and a device that took the answer's item would show a value the server does not hold.

**Tests:** `device/local-refusals.test.ts › refuses to merge two values for one field`.

### `device/version-local-create`

A device MUST hold an item of its own create that the server has not answered at version `0`.

**Reason:** the server's versions start at 1, so an item at 0 is one no server has answered for.

**Tests:** `device/local-refusals.test.ts › refuses to advance a version of its own accord`.

### `device/version-waiting-edit`

While an edit of an item waits, a device MUST show the item at the version it held before the edit.

**Tests:** `device/local-refusals.test.ts › refuses to advance a version of its own accord`.

### `device/version-from-answer`

When the server answers a write to an item, a device MUST hold the item at the version a read of it after the answer returns, and not the version the answer named, unless the copy already holds a later version (`queue-and-verdicts/later-item-kept`).

**Reason:** a version a device holds comes from the server's own read of the item, never from the device, because the next edit of the item is based on it.

**Tests:** `device/local-refusals.test.ts › refuses to advance a version of its own accord`.

### `device/conflict-blocked`

If the server refuses a write `409 version_conflict`, then a device MUST report the write `blocked` with the reason `conflict_unresolved`, keeping the server's envelope, unless the write is a create carrying a natural key whose answer names another item (`queue-and-verdicts/landed-refused`), a create `queue-and-verdicts/keyed-create-edges-again` sends again or an update queued exact (`queue-and-verdicts/exact-update-refused`).

**Tests:** `device/verdicts.test.ts › reports a conflict rather than resolving it`, `device/local-refusals.test.ts › refuses to resolve a conflict it was refused`, `device/queue.test.ts › refuses a create whose natural key names an item, and moves the copy onto that item`.

### `device/conflict-unresolved`

If the server refuses a write `409 version_conflict`, then a device MUST send nothing more for the write on a later drain until it is released, unless the write is a create carrying a natural key whose answer names another item (`queue-and-verdicts/landed-refused`) or a create `queue-and-verdicts/keyed-create-edges-again` sends again.

**Reason:** a conflict is the server's to resolve; a device that resolved it would have to be believed by every other device.

**Tests:** `device/local-refusals.test.ts › refuses to resolve a conflict it was refused`.

### `device/conflict-version-kept`

If the server refuses a write `409 version_conflict`, then a device MUST keep the item at the version it held, unless the write is a create carrying a natural key whose answer names another item (`queue-and-verdicts/landed-refused`), a create `queue-and-verdicts/keyed-create-edges-again` sends again or an update queued exact (`queue-and-verdicts/exact-update-shows-server`).

**Tests:** `device/local-refusals.test.ts › refuses to resolve a conflict it was refused`, `device/verdicts.test.ts › reports a conflict rather than resolving it`, `device/queue.test.ts › refuses a create whose natural key names an item, and moves the copy onto that item`.

### `device/create-tags-queued`

When a create names tags, a device MUST queue each tag as a write of its own that waits on the create.

**Tests:** `device/local-refusals.test.ts › refuses a local create whose tags and edges it cannot queue`, `device/queue.test.ts › queues an edge, a tag and an extension as writes of their own`.

### `device/create-fields-one-write`

When a create names a `state`, a capture location or `edges`, a device MUST queue them in the body of the one write that creates the item.

**Reason:** the server takes all three in one create (`items/initial-state`, `items/capture-coordinates` and `edges/inline-create`), and a write of their own for the edges would let one verdict answer for the item and another for its edges.

**Tests:** `device/item-fields-live.test.ts › drains a draft carrying a state, a capture location and edges as one write`.

### `device/create-fields-shown`

While a create that names a `state`, a capture location or `edges` waits in the queue, a device MUST answer the item with that state and location, and answer an edge from it to each to item listed.

**Tests:** `device/item-fields-live.test.ts › drains a draft carrying a state, a capture location and edges as one write`, `device/item-fields-live.test.ts › refuses a create the server would refuse for its state, location or edges before it is queued`.

### `device/create-edges-replaced`

When the server accepts a create that names `edges`, a device MUST hold each edge the server answered with in place of the edge it showed for the same type and to item while the create waited.

**Reason:** the server gives the edges it makes ids of its own, so a device that kept both would hold each edge twice.

**Tests:** `device/item-fields-live.test.ts › drains a draft carrying a state, a capture location and edges as one write`, `device/item-fields-live.test.ts › reads the rest of a create's edges the answer cuts off, before the drain returns`.

### `device/create-edges-kept-short`

When the server accepts a create that names `edges` and its answer carries no block for an edge type, or a block with a `next_cursor` that leaves out a to item the create named, a device MUST keep answering the edge it showed to that to item until a read of the item's edges of that type succeeds.

**Reason:** a block of an item's edges carries at most 50 edges and a cursor for the rest (`edges/hydrate-cap` and `edges/hydrate-cursor`), so an edge left out of a cut block was made; dropping the one shown would answer the item with fewer edges than it has. The read that settles it (`device/create-edges-read-rest`) can fail while the server is out of reach.

**Tests:** `device/item-fields-live.test.ts › reads the rest of a create's edges the answer cuts off, before the drain returns`, `device/waiting-projections.test.ts › keeps showing a created item's edge while the read of its edges fails, until one succeeds`.

### `device/create-edges-read-rest`

When the server accepts a create that names `edges` and its answer leaves out a to item the create named, as `device/create-edges-kept-short` describes, a device MUST read the item's edges of that type, from the block's `next_cursor` where the block is cut and from the start where the answer carries no block, and hold each edge the read brings in place of the one it showed.

**Reason:** the edge the device showed carries an id the device made, which the server never holds (`edges/create-invalid-id`), so an edit or delete of it is refused `edge_not_found` until the device holds the server's edge. A repeat answered as acknowledged carries no edges, and a source filter can leave a block out (`edges/read-source-filter`).

**Tests:** `device/item-fields-live.test.ts › reads the rest of a create's edges the answer cuts off, before the drain returns`, `device/item-fields-live.test.ts › sends a delete of an edge the create's answer cut off to the server's edge`, `device/item-fields-live.test.ts › sends an edit of an edge the create's answer cut off to the server's edge`.

### `device/create-edges-read-again`

If the read `device/create-edges-read-rest` describes fails because the server cannot be reached, then a device MUST make the read again in a later drain, whether or not any write is queued.

**Reason:** until the read succeeds, the device shows the edge under an id the server never gave and holds each edit or delete of it (`device/edge-write-waits-projected`), and a create's edges can be all a device still owes the server.

**Tests:** `device/waiting-projections.test.ts › keeps showing a created item's edge while the read of its edges fails, until one succeeds`.

### `device/edge-write-waits-projected`

While a create that names `edges` waits for its answer, or a device owes the read `device/create-edges-read-rest` describes, for an edge the device answers under an id it made, a device MUST hold an edit, a move or a delete of that edge in the queue unsent, and send it to the id of the server's edge once the answer or the read brings that edge.

**Reason:** the server refuses a write to an id it never gave (`edges/create-invalid-id`), so a write sent under the device's own id would be refused for an edge the server holds. Only the create's answer or the owed read can bring the server's id, so a write to an edge that neither is awaited for is not held.

**Tests:** `device/item-fields-live.test.ts › sends a delete of an edge the create's answer cut off to the server's edge`, `device/item-fields-live.test.ts › sends an edit of an edge the create's answer cut off to the server's edge`, `device/item-fields-live.test.ts › sends a removal, an edit and a move of an edge a waiting create draws to the server's edge, on its own row or on one held under its source key`.

### `device/create-edge-edit-base`

When the answer to a create that named `edges`, or the read `device/create-edges-read-rest` describes, brings the server's edge in place of one the device showed, a device MUST send each delete of that edge, and each edit of it queued on version 0, other than those `queue-and-verdicts/removal-overtaken` or `queue-and-verdicts/removal-beside-edit` settles, on the version and fingerprint of the server's edge where no later create under the same natural key that names edges of the type waits and that edge holds no properties, or those the copy showed it with when the create was queued, and otherwise on version 1 with the fingerprint of an edge of that type between those items with no properties.

**Reason:** a create makes its edges with no properties, and that is how the copy showed them. A create that lands on an item by its natural key can name an edge the item holds already, at any version, and the server then refuses the write `409 version_conflict` where that edge holds another writer's properties, which the copy never showed. An edge has no history and no place in the bin, so a delete taken there would lose them for good. A later create replaces what these writes leave, and would be refused over a change it was not shown with.

**Tests:** `device/behind-a-create-live.test.ts › keeps the properties another writer gave a link where an edit of that link, drawn with a keyed create, waits behind the create, and lays the edit over them once it is released`, `› keeps a link another writer gave properties where a removal of it, drawn with a keyed create, waits behind the create, and removes it once the removal is released`, `device/item-fields-live.test.ts › sends a removal, an edit and a move of an edge a waiting create draws to the server's edge, on its own row or on one held under its source key`, `device/create-edges-read-live.test.ts › moves a link that had moved before, or that holds a note the copy showed, behind a create by natural key that names the item it leads to, and leaves it where only the create's own is removed`, `› takes the last of two creates by natural key that name the item's link, though the person moved the first one's between them, and keeps what another writer wrote on it`.

### `device/create-edges-unread-refused`

If a whole read of a created item's edges of a type, or a whole block of that type in the create's answer, brings no edge to a to item the create named, then a device MUST stop answering the edge it showed to that to item and keep each waiting edit or delete of it in the queue as refused, unsent.

**Reason:** a source filter leaves the item's edges out of every read the key can make (`edges/read-source-filter`), so no read brings an id the write could be sent to, and what the person queued stays where they can read it back.

**Tests:** `device/item-fields-live.test.ts › refuses a waiting delete of an edge no read of the created item brings, without sending it`.

### `device/create-edges-read-failed`

If the server refuses the read `device/create-edges-read-rest` describes for the request itself, or answers it with a body that is not JSON or a `next_cursor` it gave before, then a device MUST keep answering the edge it showed to each to item the read was for, keep each waiting edit or delete of that edge in the queue as refused, unsent, and not make the read again.

**Reason:** the server made the edge, so the device keeps showing it; the same read fails the same way each time, so a device that kept it owed would ask in every drain and hold the edge's writes for ever, and a failure of the read does not undo the create it follows.

**Tests:** `device/waiting-projections.test.ts › keeps a created item's edge and refuses its waiting delete unsent when the read of its edges is refused`.

### `device/create-edges-refused-whole`

If the server refuses a create that names `edges`, then a device MUST keep the write in the queue as refused with its body and answer neither the item nor any edge shown for it.

**Reason:** the server makes neither the item nor any of its edges (`edges/inline-refused-no-item`), and what the person made stays where they can read it back.

**Tests:** `device/item-fields-live.test.ts › keeps a draft whose edges name a missing item, refused whole, and shows none of it`.

### `device/create-fields-refused-local`

If a create names the `revoked` state, a capture coordinate that is not a finite number, or an edge type or a to item that the server would refuse as malformed, then a device MUST refuse it before it queues anything, carrying the code the server refuses it with.

**Tests:** `device/item-fields-live.test.ts › refuses a create the server would refuse for its state, location or edges before it is queued`.

### `device/edit-occurred-at`

When an edit names an `occurred_at`, a device MUST queue it and answer the item with it at once.

**Tests:** `device/item-fields-live.test.ts › sets and clears an item's own time through an edit`.

### `device/edit-occurred-at-clear`

When an edit asks to clear the `occurred_at` of an item the server holds, a device MUST queue the item's `created_at` as its `occurred_at` and answer the item with it at once.

**Reason:** the server holds no empty `occurred_at`, and an item with none of its own is placed at its creation time (`items/occurred-at-default`).

**Tests:** `device/item-fields-live.test.ts › sets and clears an item's own time through an edit`.

### `device/edit-occurred-at-clear-unsent`

When an edit asks to clear the `occurred_at` of an item whose create waits unsent, a device MUST leave `occurred_at` out of the create and of every edit of the item waiting unsent, and answer the item with the time the create was queued as its `occurred_at`.

**Reason:** the server places a create with no `occurred_at` at its own creation time (`items/occurred-at-default`), which the device does not know until the create is answered; sending any earlier time in its place would set a time the person asked to clear.

**Tests:** `device/item-fields-live.test.ts › clears the own time of an item whose create still waits to the server's creation time`.

### `device/edit-occurred-at-clear-unsent-landed`

When a create that names a natural key, and that left out its `occurred_at` under `device/edit-occurred-at-clear-unsent`, is accepted or merged with an item whose `occurred_at` differs from its `created_at`, no edit of the item made after the clear named an `occurred_at`, and the read of the answered item finds it live, a device MUST send, in the drain that makes that read, an edit that sets the item's `occurred_at` to its `created_at`.

**Reason:** a create naming a natural key that a held item already has is applied to that item (`queue-and-verdicts/landed-accepted-moves`), and a create naming no `occurred_at` leaves the held item's own time as it was, so the person's clear would be lost. A create with no natural key is placed at its own creation time. A conflicted create made a sibling and left the held item as it was, so there is no clear to carry out on it. A create refused because another item holds its natural key moves none of the edits made after it onto that item, the clear's included (`queue-and-verdicts/landed-takes-refused`). The edit goes in the drain that reads the item because a host owes no further drain for a write it was not told is waiting.

**Tests:** `device/item-fields-live.test.ts › clears the own time of a keyed create that lands on an item the server holds`, `› sends the time set after a clear on a keyed create that lands on a held item`.

### `device/edit-occurred-at-clear-sent`

When an edit asks to clear the `occurred_at` of an item whose create was sent and not yet answered, and that create is then accepted or merged with an item whose `occurred_at` differs from its `created_at`, no edit of the item made after the clear named an `occurred_at`, and the read of the answered item finds it live, a device MUST send, in the drain that makes that read, one edit for the clear, which sets the item's `occurred_at` to the answered item's `created_at`.

**Reason:** the create already named its time, and the server sets the item's `created_at` when the create lands, so the device does not know the time to send until the answer comes. Sending the time the device queued the create in its place would set a time the person asked to clear. A conflicted create made a sibling, so there is no clear to carry out on it, and a create refused because another item holds its natural key moves none of the edits made after it onto that item, the clear's included (`queue-and-verdicts/landed-takes-refused`). An edit that names a time after the clear is the person's last word, even when the create's answer came before it and is not yet read.

**Tests:** `device/queue.test.ts › clears the own time of an item whose create was sent and not yet answered to the creation time its answer names`.

### `device/edit-occurred-at-exclusive`

If an edit both names an `occurred_at` and asks to clear it, then a device MUST refuse it before it is queued.

**Tests:** `device/item-fields-live.test.ts › refuses an edit that names an occurred_at and clears it`.

### `device/item-capture-location`

A device MUST answer an item with the capture location the server holds for it.

**Tests:** `device/item-fields-live.test.ts › reads a capture location from the copy as the server holds it`.

### `device/edit-undeclared-sent`

When an edit names a property its type does not declare, a device MUST send that property.

**Reason:** a device that sent only the fields it knew would answer as though it had not been asked for the rest.

**Tests:** `device/local-refusals.test.ts › refuses an update carrying a field it cannot send`.

### `device/filter-grammar-refused`

If a local list or a local search names a filter that the server's listing grammar refuses, then a device MUST refuse it `validation`, carrying the server's `validation_error`, whether or not the search has words.

**Reason:** a filter a device ignored would answer every item, which reads as a matched filter and is the hardest wrong answer to notice.

**Tests:** `device/local-refusals.test.ts › refuses a list filter the grammar refuses, as the server does`, `› refuses a search filter the grammar refuses, as the server does`, `› refuses a search filter the grammar refuses on a search with no words`, `device/fidelity.test.ts › answers each filter expression with the ids the server answers`, `device/status-groups.test.ts › answers status_group by each type's own words, and takes only a group`.

### `device/filter-limits-answered`

A device MUST answer a filter of ten conditions, and one of 2048 characters.

**Tests:** `device/local-refusals.test.ts › refuses a list filter the grammar refuses, as the server does`, `› counts a filter's length in characters, as the server does`.

### `device/filter-length-characters`

If a filter is longer than 2048 characters, then a device MUST refuse it `validation`, carrying the server's `validation_error`.

**Reason:** a character outside the Basic Multilingual Plane counts once (`search-and-filters/filter-over-length`).

**Tests:** `device/local-refusals.test.ts › counts a filter's length in characters, as the server does`.

### `device/filter-null-message`

If a filter compares a field with `null` by an operator that takes a value, then a device MUST refuse it with the server's message, which names `not_exists`.

**Tests:** `device/fidelity.test.ts › answers each filter expression with the ids the server answers`, `device/local-refusals.test.ts › refuses a list filter the grammar refuses, as the server does`.

### `device/filter-backref`

If a local list or a local search names a `backref` condition on an edge type the copy does not hold whole, then a device MUST refuse it `invalid`, carrying no server code.

**Reason:** a copy that does not hold the edge type whole holds the edges its own items draw and not an edge drawn to one of them from an item outside the slice, so it would miss items such a condition selects.

**Tests:** `device/local-refusals.test.ts › refuses a backref condition on a list and a search where the copy does not hold the edge type whole`.

### `device/filter-backref-whole`

Where the copy holds the named edge type whole, when a local list or a local search names a `backref[<type>]` condition, a device MUST answer it from the edges the copy holds.

**Reason:** the copy holds every edge of the type, so no item is missed.

**Tests:** `device/local-refusals.test.ts › answers a backref condition on a list and a search where the copy holds the edge type whole`.

### `device/filter-hidden-edge-type`

When a filter names `edge[<type>]` for an edge type the key may not read, a device MUST answer it from the edges the copy holds, those it queued and the server has not answered among them.

**Reason:** a local list makes no read of the server to learn the key's edge permissions, so it cannot tell such a type from one nothing in its slice draws, where the server refuses the term (`edges/filter-term-hidden`).

**Tests:** `device/fidelity.test.ts › answers from the copy an edge term the server refuses to a key that may not read its type`.

### `device/no-age-expiry`

A device MUST NOT let an item go because of its age.

**Reason:** the event log has a retention and items do not, and a copy swept by age would drop items the server holds while it reports the slice complete.

**Tests:** `device/working-copy.test.ts › keeps an item however old it is`.

## Blobs

### `device/hydrate-no-bytes`

When a device hydrates, a device MUST NOT fetch blob bytes.

**Tests:** `device/working-copy.test.ts › holds an item whose bytes it has not fetched`.

### `device/blob-ref-held`

A device MUST hold an item that names a blob with the blob's reference, whether or not it holds the bytes.

**Tests:** `device/working-copy.test.ts › holds an item whose bytes it has not fetched`.

### `device/thumbnail-from-item`

When a device is asked for an item's thumbnail, a device MUST answer it from the item the copy holds.

**Reason:** a phone cannot hold a library's bytes and can hold its thumbnails, which travel with the item (`items/thumbnail-inline`).

**Tests:** `device/working-copy.test.ts › holds the thumbnail an item carries`.

### `device/thumbnail-not-held`

If a device is asked for the thumbnail of an item the copy does not hold, then a device MUST refuse the ask as not held rather than answer that the item carries none.

**Tests:** `device/working-copy.test.ts › holds the thumbnail an item carries`.

### `device/thumbnail-not-searched`

A device MUST NOT match a local search against the base64 of an item's thumbnail, however the item reached the copy and whenever its type's catalog learned the thumbnail.

**Tests:** `device/working-copy.test.ts › holds the thumbnail an item carries`, `› keeps a thumbnail out of its index when its type arrives after the stream opened`, `› keeps a thumbnail out of its index when its type gains one after the stream opened`, `› keeps a thumbnail out of its index when it follows, in one item, an image already read again for`, `› keeps a thumbnail out of its index when its property was read again for before its type declared it`, `› keeps a thumbnail out of its index when a catch-up meets it after an image already read again for`, `› keeps a thumbnail out of its index when a catch-up applies it`, `› keeps a thumbnail out of its index when a drain's answer carries it`, `› keeps a thumbnail out of its index when a local edit writes it`, `› keeps a thumbnail out of its index when a refused write's item is read back`, `› keeps a thumbnail out of its index when a refused create lands on the item its key names`, `› keeps a thumbnail out of its index when a waiting edit is laid over an item an event brought`, `device/save-before-sync.test.ts › keeps the thumbnail of a type Marfa ships out of its search, as it keeps a declared one`.

### `device/bytes-absent`

If a device can get no bytes for a blob, from the server's own `404`, an unreachable server or a link that does not serve them, then a device MUST refuse the ask `bytes_absent`, naming the blob's hash.

**Tests:** `device/working-copy.test.ts › says the bytes are absent rather than the item`, `› says the bytes are absent when the link does not serve them`, `device/contract.test.ts › reads a blob as absent only on the server's own 404, never on a proxy's`.

### `device/bytes-absent-item-whole`

While a device holds no bytes for a blob, a device MUST still answer the item that names the blob.

**Reason:** the item is whole and only the bytes are absent.

**Tests:** `device/working-copy.test.ts › says the bytes are absent rather than the item`.

## Local reads

A local list and a local search read the copy alone. They take the server's listing grammar and answer it as the server does, so a question answers the same items online and offline.

### `device/list-default-active`

When a local list names no state, a device MUST answer only items in the active state.

**Reason:** the server's listing gives the same default (`items/bin-hidden` and `items/archived-hidden`), and a device whose default differed would answer one question differently with nothing to say which answer the caller got.

**Tests:** `device/working-copy.test.ts › answers the active state on a local list that names none`.

### `device/search-default-active`

When a local search names no state, a device MUST answer only items in the active state.

**Reason:** the server's search gives the same default (`search-and-filters/state-search-default`).

**Tests:** `device/working-copy.test.ts › answers the active state on a local search that names none`.

### `device/read-named-state`

When a local list or a local search names one state or several, a device MUST answer the items in any state it names.

**Reason:** the server reads a `state` list the same way (`search-and-filters/state-list`). A search still answers no item in the bin (`device/search-no-bin`).

**Tests:** `device/working-copy.test.ts › answers the active state on a local list that names none`, `› answers the active state on a local search that names none`, `device/read-lists.test.ts › answers the items in any state it names, and a search still never the bin`.

### `device/read-states-beside-all`

If a local list or a local search names states and also asks for every state, then a device MUST refuse it `validation` with the code `validation_error`.

**Reason:** the server refuses `any` beside another state (`search-and-filters/state-any-alone`), and answering either half would drop the other without a word.

**Tests:** `device/read-lists.test.ts › refuses states named beside every state`.

### `device/read-type-list`

When a local list or a local search names several types, a device MUST answer the items that any of them selects, each with its subtree.

**Reason:** the server reads a `type` list the same way (`search-and-filters/type-list`), so an app that shows several types at once reads them in one call, online or offline.

**Tests:** `device/read-lists.test.ts › answers the items any type names, on a list and a search`.

### `device/read-type-list-max`

If a local list or a local search names more than 10 distinct types that are not blank, then a device MUST refuse it `validation` with the code `validation_error`.

**Reason:** the server's bound (`search-and-filters/type-list-max`), so a call the copy answers offline is never refused online. The server drops a blank entry and a repeat before it counts the list, so the copy does too: a list it refused for them would be answered online.

**Tests:** `device/read-lists.test.ts › refuses more than ten types`, `› drops blank entries and repeats before it counts the list`.

### `device/read-list-empty`

If a local list or a local search names a type list that holds no entry that is not blank, or a state list that holds no entry, then a device MUST refuse it `validation` with the code `validation_error`.

**Reason:** a caller who names a list means to narrow, so reading an empty one as the default would answer a selection the caller did not make. The server refuses a filter that names nothing the same way (`search-and-filters/empty-narrowing` and `search-and-filters/state-empty`). A list left unset is not empty: it narrows nothing, or, for states, answers the active state.

**Tests:** `device/binding-read-lists.test.ts › refuses an empty type or state list rather than reading the default`.

### `device/read-limit-after-filter`

When a local list or a local search names a limit, a device MUST count toward it only the items that its type, state and other filters keep.

**Reason:** the server applies its limit the same way (`search-and-filters/limit-after-filter`); a limit counted first would answer a short or empty page while matching items remain.

**Tests:** `device/read-lists.test.ts › counts only the items the type and state lists keep`.

### `device/get-archived`

A device MUST answer a local read by id of an archived item.

**Reason:** the server reads an archived item by id (`items/archived-readable`), and narrowing a read that names one item would hide an item the caller holds the id of.

**Tests:** `device/working-copy.test.ts › reads an archived item by id and reports a trashed one as absent`.

### `device/get-trashed`

A device MUST answer a local read by id of an item in the bin as it answers an item the copy does not hold.

**Reason:** the server answers an item in the bin as missing (`items/get-missing`).

**Tests:** `device/working-copy.test.ts › reads an archived item by id and reports a trashed one as absent`.

### `device/search-no-bin`

A device MUST NOT answer an item in the bin to a local search, whatever state the search names and whenever the item went to the bin.

**Reason:** the server keeps a trashed item out of its search index (`search-and-filters/search-bin`).

**Tests:** `device/working-copy.test.ts › keeps an item in the bin out of the index, whatever state a search names`, `› stops finding an item once an event puts it in the bin`, `device/search-file-text-live.test.ts › leaves a file in the bin unmatched, as the server does`, `device/restore-search.test.ts › finds a restored item by its title, body and tags`.

### `device/list-bounds-exclusive`

When a local list names `occurred_after` or `occurred_before`, a device MUST leave out an item whose own time is the bound.

**Reason:** the server takes both bounds as exclusive (`search-and-filters/own-time-exclusive`), and the item on the bound is the one that tells the two readings apart.

**Tests:** `device/working-copy.test.ts › excludes an item sitting exactly on either bound`.

### `device/list-bound-alone`

When a local list names one time bound, a device MUST narrow by that bound alone.

**Tests:** `device/working-copy.test.ts › takes each bound on its own`.

### `device/list-source`

When a local list names a `source`, a device MUST answer only the items stamped with that source.

**Reason:** the server's listing narrows the same way (`search-and-filters/source-narrows`).

**Tests:** `device/item-fields-live.test.ts › lists by source as the server does`.

### `device/list-unlisted-pin`

When a local list or search runs on a copy that holds a pinned item the server marked `listed: false` for the credential, a device MUST omit that item from the result.

**Reason:** the credential's source filter applies to listings. The pin keeps the item readable by ID (`reach/listed-by-id`).

**Tests:** `device/listing-unlisted-pins.test.ts › leaves a pinned item the server did not list out of a local list and search, and still reads it by id`.

### `device/view-folder-unlisted-pin`

When a caller lists items in a saved view or folder, or searches in a folder, a device MUST omit any pinned item the server marked `listed: false` for the credential.

**Reason:** applying a view or folder query keeps the credential's source filter in effect.

**Tests:** `device/listing-unlisted-pins.test.ts › leaves a pinned item the server did not list out of a local view's and a local folder's listing`.

### `device/list-updated-range`

When a local list names `updated_after` or `updated_before`, a device MUST answer only the items whose `updated_at` is at or after the `updated_after` bound and before the `updated_before` bound, narrowing by one bound alone when only one is named.

**Tests:** `device/item-fields-live.test.ts › lists by a change-time range as the server does, from either end`.

### `device/list-updated-after-order`

When a local list names `updated_after` and no sort, a device MUST order it by `updated_at` and then id, ascending.

**Reason:** the server answers the same (`search-and-filters/updated-after-order`).

**Tests:** `device/item-fields-live.test.ts › lists by a change-time range as the server does, from either end`.

### `device/list-updated-after-sort`

If a local list names `updated_after` with a sort field other than `updated_at` or a direction other than ascending, then a device MUST refuse it `validation`, carrying `validation_error`.

**Reason:** the server answers the same (`search-and-filters/updated-after-order`).

**Tests:** `device/item-fields-live.test.ts › lists by a change-time range as the server does, from either end`.

### `device/list-updated-after-half`

When a local list names `updated_after` with only a sort field of `updated_at` or only an ascending direction, a device MUST answer it in the order `device/list-updated-after-order` names.

**Reason:** the server takes either half alone (`search-and-filters/updated-after-order`), and a device that needed both would refuse a list the server answers.

**Tests:** `device/item-fields-live.test.ts › lists by a change-time range as the server does, from either end`.

### `device/search-tier`

When a local search names a `tier`, a device MUST answer only the items at that tier.

**Reason:** the server's search narrows the same way (`search-and-filters/tier-narrows`).

**Tests:** `device/item-fields-live.test.ts › searches by tier as the server does`.

### `device/search-own-time`

When a local search names `occurred_after` or `occurred_before`, a device MUST answer only the items whose own time is after the `occurred_after` bound and before the `occurred_before` bound, narrowing by one bound alone when only one is named.

**Tests:** `device/item-fields-live.test.ts › narrows a list and a search by a range of own time from either end, leaving both bounds out`.

### `device/search-source`

When a local search names a `source`, a device MUST answer only the items stamped with exactly that source.

**Reason:** the server's search narrows the same way (`search-and-filters/source-narrows`), and a source that no item carries answers no item.

**Tests:** `device/item-fields-live.test.ts › searches by source as the server does`.

### `device/search-updated-range`

When a local search names `updated_after` or `updated_before`, a device MUST answer only the items whose `updated_at` is at or after the `updated_after` bound and before the `updated_before` bound, narrowing by one bound alone when only one is named.

**Reason:** the server's search takes the same bounds (`search-and-filters/updated-after`, `search-and-filters/updated-before`), reads each as the instant it names whatever offset it is spelled in (`search-and-filters/search-updated-instant`), and the item on a bound is the one that tells the two readings apart.

**Tests:** `device/item-fields-live.test.ts › searches by a change-time range as the server does, leaving the order of the rank`.

### `device/search-updated-after-rank`

When a local search names `updated_after`, a device MUST answer it in the order of its rank, as it answers a search that names none.

**Reason:** the server's search does not take the order of `updated_at` that its listing takes beside `updated_after` (`search-and-filters/search-updated-after-order`), so a device that reordered the hits would answer another order than the server.

**Tests:** `device/item-fields-live.test.ts › searches by a change-time range as the server does, leaving the order of the rank`.

### `device/search-source-time-refused`

If a local search names an `updated_after` or `updated_before` that is not a time the server reads, or a `source` that holds no value or only blanks and commas, then a device MUST refuse it `validation`, carrying `validation_error`.

**Reason:** the server refuses the same (`search-and-filters/bound-not-instant`, `search-and-filters/empty-narrowing`), and a device that read a bad time as no bound would answer items the server refuses to.

**Tests:** `device/item-fields-live.test.ts › refuses a search by a bad change time or a blank source as the server does`.

### `device/sort-property`

When a local list names the sort `properties.<field>`, a device MUST order the items as the server does for the same sort (`search-and-filters/sort-property`): numbers and booleans first, strings after with a string that reads as a datetime placed by its instant (`search-and-filters/sort-property-datetime`), items whose property is missing, null, an object or an array last in either direction, and equal values by id ascending in both directions.

**Tests:** `device/item-fields-live.test.ts › sorts by a property in the server's order, missing, numeric, text, boolean and tied`.

### `device/sort-property-invalid`

If a local list names the sort `properties.<field>` with a field outside `^[a-z0-9_]+$`, then a device MUST refuse it `validation`, carrying `validation_error`.

**Tests:** `device/item-fields-live.test.ts › refuses a property sort the server's grammar refuses`.

### `device/sort-last-activity`

When a local list names the sort `last_activity_at`, a device MUST order the items by the `last_activity_at` it holds in the direction the list names, a tie by item ID in the same direction.

**Reason:** the server answers the same (`tables/last-activity-sort`).

**Tests:** `device/last-activity-live.test.ts › lists and lists IDs by last_activity_at in the server's order, a tie by id in the sort's direction`.

### `device/last-activity-held`

When a device takes an item the server gave in a read, an event or a write's answer, at a version other than the one it holds, a device MUST hold the item's `last_activity_at` as the server gave it.

**Tests:** `device/last-activity-live.test.ts › holds the last_activity_at the server answered for each item it hydrated`, `device/last-activity-live.test.ts › shows a waiting item write's time, then the last_activity_at of the item the server answered though the device clock runs ahead`, `device/binding-last-activity.test.ts › holds the last_activity_at the server gave with an item at a later version, though earlier than the one it held`, `device/read-only.test.ts › holds an item's last_activity_at as the server gave it through a change to its read_only_reason alone`.

### `device/last-activity-same-version`

When a device takes an item the server gave in a read, an event or a write's answer, at the version it holds, a device MUST hold as the item's `last_activity_at` the later of the value it held and the value the server gave, counting as earlier than any other the value it held where it equals the `updated_at` it held, and the value the server gave where it and the `updated_at` the server gave both equal the `updated_at` it held.

**Reason:** a row batch moves `last_activity_at` without a new version (`tables/last-activity`), so a read the server answered before a batch can arrive after the batch's answer. A change to the mark alone moves `updated_at` past `last_activity_at` (`items/read-only-reason-activity`), so a copy that held `updated_at` in its place (`device/schema-upgrade-refill`) would otherwise keep the time of the mark. A tag or a state change moves `updated_at` and `last_activity_at` together without a new version (`versions/metadata-keeps-version`, `versions/state-keeps-version`), so a value the server gave that equals its own `updated_at` is the floor only where that `updated_at` is the one the device held.

**Tests:** `device/binding-last-activity.test.ts › keeps the later last_activity_at when it takes an item at the version it holds`, `device/last-activity-live.test.ts › takes the server's last_activity_at for a tag or a state change at the version it holds, past the time of a row change`, `device/read-only-mark-live.test.ts › holds the server's last_activity_at for a marked item on a copy upgraded from before it held it, once the refill the upgrade owes has run`.

### `device/last-activity-moves`

When a device takes a row batch answer, an undo answer or a `rows.changed` event for an item it holds, a device MUST hold as the item's `last_activity_at` the later of the value it held and the `last_activity_at` the answer or the event gave.

**Reason:** a batch's time can be earlier than the item's own (`tables/rows-batch-time`), and the server keeps the later (`tables/last-activity`).

**Tests:** `device/last-activity-live.test.ts › shows a waiting row write's time, then the server's last_activity_at once answered though the device clock runs ahead, never moved back by an older rows.changed`.

### `device/last-activity-unsent`

While a write a device queued to an item's fields, state, tags or rows waits, a device MUST show as the item's `last_activity_at` the later of the value it holds from the server and the latest time it queued such a write.

**Reason:** a list sorted by `last_activity_at` places the item a person just changed as the server will once it answers. A blocked or dead write still waits, to be released. A write to an edge moves nothing on the server, an extension write moves `updated_at` and not `last_activity_at` (`items/extension-last-activity`), and an undo changes nothing in the copy until its answer.

**Tests:** `device/last-activity-live.test.ts › shows a waiting row write's time, then the server's last_activity_at once answered though the device clock runs ahead, never moved back by an older rows.changed`, `device/last-activity-live.test.ts › shows a waiting item write's time, then the last_activity_at of the item the server answered though the device clock runs ahead`, `› shows no time from a waiting edge write, extension write or undo, and the time of a waiting tag or state write, though the device clock runs ahead`.

### `device/last-activity-settled`

While no write a device queued to an item's fields, state, tags or rows waits, a device MUST show as the item's `last_activity_at` the value it holds from the server, whatever its own clock reads.

**Reason:** a device's clock can run ahead of the server's, and a time the device stamped would place the item out of the server's order once the server has answered.

**Tests:** `device/last-activity-live.test.ts › shows a waiting row write's time, then the server's last_activity_at once answered though the device clock runs ahead, never moved back by an older rows.changed`, `device/last-activity-live.test.ts › shows a waiting item write's time, then the last_activity_at of the item the server answered though the device clock runs ahead`.

### `device/time-bound-server`

When a local list names a time bound, a device MUST read it as the server reads it: an RFC 3339 date-time as the same instant to the millisecond in UTC, and a date alone as its midnight in UTC.

**Tests:** `device/time-comparisons-live.test.ts › normalizes exclusive time bounds as the server does`.

### `device/time-bound-invalid`

If a local list names a time bound that is not a time the server reads, then a device MUST refuse it `validation`, carrying the server's `validation_error`.

**Tests:** `device/time-comparisons-live.test.ts › normalizes exclusive time bounds as the server does`.

### `device/time-filter-server`

When a filter compares `occurred_at`, `created_at` or `updated_at` by `eq`, `neq`, `gt`, `gte`, `lt` or `lte`, a device MUST read the literal as the server reads it: an RFC 3339 date-time as the same instant to the millisecond in UTC, and a date alone as its midnight in UTC.

**Tests:** `device/time-comparisons-live.test.ts › normalizes and validates time filters on %s`.

### `device/time-filter-invalid`

If a filter compares a time field by `eq`, `neq`, `gt`, `gte`, `lt` or `lte` with a literal that is not text or not a time the server reads, then a device MUST refuse it `validation`, carrying the server's `validation_error`.

**Tests:** `device/time-comparisons-live.test.ts › normalizes and validates time filters on %s`.

### `device/time-filter-text`

When a filter compares a time field by `contains` or `starts_with`, a device MUST compare it as text.

**Tests:** `device/time-comparisons-live.test.ts › normalizes and validates time filters on %s`.

### `device/time-unsent-shown`

When a device shows an item of its own write that the server has not answered, a device MUST show each time the write gives at the instant the server would store, in the server's spelling.

**Tests:** `device/time-comparisons-live.test.ts › compares an unsent projection canonically and keeps its queued request`, `› projects every accepted spelling to the server's exact instant`.

### `device/time-unsent-sent-as-given`

When a device queues a write that gives a time, a device MUST send the time as the caller spelled it, under the write's own idempotency key.

**Tests:** `device/time-comparisons-live.test.ts › compares an unsent projection canonically and keeps its queued request`, `› projects every accepted spelling to the server's exact instant`.

### `device/search-narrows-like-list`

When a local search names a type or tags, a device MUST narrow it as a local list narrows: a type with its subtree, by name and by declared parent, and every tag given required.

**Tests:** `device/working-copy.test.ts › narrows a local search by type and tags as a list does`.

### `device/filter-as-server`

When a local list or a local search names a filter the server's listing grammar takes (`search-and-filters/filter-one-grammar`), a device MUST answer the items the server answers from the same items, except that it refuses a `backref` condition on an edge type the copy does not hold whole (`device/filter-backref`) and counts a relative date from its own today (`device/relative-date-zone`).

**Reason:** a copy that answered one expression otherwise than the server would show one set of items offline and another online for the same question.

**Tests:** `device/working-copy.test.ts › narrows a local list by a property, a tag and the grammar's logic`, `› narrows a local list by an edge from an item`, `› narrows a local search by the listing grammar and beneath, as a list does`, `device/fidelity.test.ts › answers each filter expression with the ids the server answers`, `device/numeric-filters-live.test.ts › matches numeric equality and range filters between local and server %s`, `device/entry-member-filter-live.test.ts › finds a person by their second email from the copy, as the server does`.

### `device/filter-case-ascii`

When a filter compares by `contains` or `starts_with`, a device MUST match an ASCII letter in either case and every other character exactly.

**Reason:** the server matches the same way (`search-and-filters/filter-text-case`), so `ÉCLAIR` finds `Éclair` and not `éclair`.

**Tests:** `device/fidelity.test.ts › answers each filter expression with the ids the server answers`.

### `device/filter-text-literal`

When the value of a filter's `contains` or `starts_with` condition holds `%`, `_` or `\`, a device MUST match each as that character.

**Reason:** the server matches the same way (`search-and-filters/filter-text-literal`).

**Tests:** `device/fidelity.test.ts › answers each filter expression with the ids the server answers`.

### `device/filter-numeric-bound`

When a filter bounds a property by a number with `gt`, `gte`, `lt` or `lte`, a device MUST select only the items whose property is a number, as `search-and-filters/filter-range-numbers` says, so text holding `10` is not above `4`.

**Tests:** `device/fidelity.test.ts › answers each filter expression with the ids the server answers`.

### `device/filter-property-instant`

When a filter compares a property that reads as a datetime with a literal that reads as one, a device MUST compare the instants they name, as `search-and-filters/filter-property-instant` says.

**Tests:** `device/item-fields-live.test.ts › sorts and bounds a property written as a time by its instant, as the server does`.

### `device/filter-system-number`

When a filter compares a text system field such as `source_id` with a number or a boolean, a device MUST match the text the server matches, so `5.0` matches `eq 5` and `5` does not, and `1.0` matches `eq true`.

**Tests:** `device/fidelity.test.ts › answers each filter expression with the ids the server answers`.

### `device/filter-status-group`

When a local list, a local search, a folder or a view names a `status_group` term, a device MUST select the items whose status field holds a word that their type, as the held catalog resolves it with every word its chain declares, puts in the group named, as `search-and-filters/status-group`, `search-and-filters/status-group-neq`, `search-and-filters/status-group-exists` and `search-and-filters/status-group-none` say.

**Reason:** a working copy that read a subtype's word, or a word its type no longer declares, otherwise than the server would show different open work offline and online.

**Tests:** `device/status-groups.test.ts › answers status_group by each type's own words, and takes only a group`.

### `device/filter-part`

When a local list, a local search, a folder or a view names a `part` term, a device MUST select the items that `search-and-filters/part` and `search-and-filters/part-not` select, from the edges and items the copy holds and the `cascade_on_delete` of each edge type the copy holds.

**Reason:** a working copy that left out a registered `with-hosts` type, or a host it holds in the bin, would show different parts offline and online.

**Tests:** `device/parts.test.ts › selects items with a host out of the bin, counting a host it does not hold as out of it`, `› lists and counts a saved view of parts offline`, `device/fidelity.test.ts › answers each filter expression with the ids the server answers`.

### `device/filter-part-unheld-host`

When a `part` term meets an edge of a `with-hosts` type whose to item the copy does not hold, a device MUST judge that to item as a host out of the bin.

**Reason:** the server judges the term over every host, whatever types the key may read (`search-and-filters/part-hidden-host`). The copy cannot know the state of an unheld host. Its answer can differ from the server's when a part was restored on its own while an unreadable host remains in the bin. A host the copy held when it went to the bin stays in the copy, in the bin (`device/bin-held-event`).

**Tests:** `device/parts.test.ts › selects items with a host out of the bin, counting a host it does not hold as out of it`.

### `device/filter-part-refused`

If a local list, a local search, a folder or a view compares `part` with an operator other than `eq`, `neq` and `in`, or with a value other than `true` and `false`, then a device MUST refuse it with the message the server gives, as `search-and-filters/part-refused` says.

**Tests:** `device/parts.test.ts › takes only eq, neq and in with true or false, as the server does`.

### `device/filter-property-kind`

When a filter compares a property with a number or a boolean, a device MUST match no property that holds text, so a number property holding `5` matches `eq 5`, one holding `1` matches `eq true`, and text matches neither.

**Tests:** `device/fidelity.test.ts › answers each filter expression with the ids the server answers`, `device/numeric-filters-live.test.ts › matches numeric equality and range filters between local and server %s`.

### `device/filter-nested-number`

When a filter compares the text of an object property, a device MUST read a number inside it as the server's stored text spells it, so `100000000000000000000` rather than `1e+20`.

**Tests:** `device/fidelity.test.ts › answers each filter expression with the ids the server answers`.

### `device/filter-edge-held`

When a filter names an `edge[<type>]` condition, a device MUST answer it from the edges the copy holds.

**Tests:** `device/working-copy.test.ts › narrows a local list by an edge from an item`, `device/fidelity.test.ts › answers from the copy an edge term the server refuses to a key that may not read its type`.

### `device/beneath`

When a local list or a local search names `beneath` an item, a device MUST answer that item and every item it reaches along `parent-of` edges from parent to child at any depth, as far as the copy holds those edges.

**Reason:** a view's `query.beneath` makes the same walk on the server (`views/items-beneath`), and `device/view-items-parity` holds the two to one answer.

**Tests:** `device/working-copy.test.ts › narrows a local list to an item and everything beneath it`, `› narrows a local search by the listing grammar and beneath, as a list does`.

### `device/view-items-parity`

When a caller lists a saved view's items, naming a time zone where the view's `query.filter` holds a relative date, from a copy that holds the view, the view's types, its `parent-of` edges and, where the view's query names a `part` term, every host an edge of a `with-hosts` type from an item of those types reaches, a device MUST answer the same IDs in the same order as `GET /views/{id}/items` answers for that time zone.

**Reason:** a view that lists one thing on the server and another on a device would give a person two lists under one name. A copy judges a host it does not hold as out of the bin (`device/filter-part-unheld-host`), so without the hosts a part restored on its own while its host stays in the bin is listed by the copy and not by the server.

**Tests:** `device/views-items-live.test.ts › lists a view's items in the order the server does, for each sort and query`, `device/relative-dates-live.test.ts › selects what the server selects on $name`.

### `device/view-groups-parity`

When a caller reads a saved view's groups, naming a time zone, from a copy that holds the view, the view's types, the edge type the view groups by whole and, where the view's query names a `part` term, every host an edge of a `with-hosts` type from an item of those types reaches, and `GET /views/{id}/groups` answers `200` for that time zone to the credential the copy was made with, a device MUST answer the same groups, with the same counts and in the same order.

**Reason:** a view that groups one way on the server and another on a device would give a person two answers under one name. The copy counts what it holds with no bound, so where the server refuses a view for its size (`views/groups-items-bound`, `views/groups-count-bound`) the copy still answers. The hosts are held for the reason `device/view-items-parity` gives: the copy judges a host it does not hold as out of the bin (`device/filter-part-unheld-host`).

**Tests:** `device/views-groups-live.test.ts › answers a view's groups as a copy does, for the owner and for a key that reads less`.

### `device/view-narrowed-copy`

If a caller lists or searches a saved view's items from a copy whose slice has a query, and the copy's query has a filter that the view's query does not name with the same member states, or the copy's query has no filter and the view's query names a member state the copy's query does not, then a device MUST refuse the call with `invalid`.

**Reason:** a copy narrowed by one folder's query does not hold the items another query shows, so its answer would leave items out without saying so.

**Tests:** `device/folders-copy-shrink.test.ts › refuses a view the copy's query does not cover, and answers one it does`, `› answers from a copy narrowed by states alone a view of those states with any filter, and refuses one of another state`.

### `device/beneath-references`

When a local list names `beneath` an item, a device MUST NOT take a `references` edge as making a child.

**Tests:** `device/working-copy.test.ts › narrows a local list to an item and everything beneath it`.

### `device/beneath-cycle`

When a `parent-of` cycle the copy holds lies beneath an item, a device MUST end the walk there and answer each item on it once.

**Tests:** `device/working-copy.test.ts › ends beneath on a parent-of cycle, answering each item once`.

## Reads of many items, and what changed

An app that keeps what it shows in memory reads many items in one call, and rereads only the items that changed since it last read.

### `device/bulk-get-order`

When a caller reads many items by id, a device MUST answer each item its copy holds that the caller named, once each, in the order the caller first named it.

**Reason:** an app places what it reads by position, and one read in place of one for each id keeps a large screen quick to fill. The CLI reads them with `device items bulk-get`.

**Tests:** `device/batch-reads.test.ts › answers each item held once, in the order named, and the bin only when asked`.

### `device/bulk-get-same`

When a caller reads many items by id, a device MUST answer each item as a local read of that item alone answers it.

**Tests:** `device/batch-reads.test.ts › answers each item held once, in the order named, and the bin only when asked`.

### `device/bulk-get-bin`

Where a read of many items by id does not ask for the bin, a device MUST leave out each item named that its copy holds in the bin.

**Tests:** `device/batch-reads.test.ts › answers each item held once, in the order named, and the bin only when asked`.

### `device/bulk-get-partial`

While a hydration that is not a refill has started and not completed, a device MUST answer a read of many items by id from the items its copy holds, marked `partial`.

**Reason:** an item left out may be one still to arrive, and a read by id of one item refuses it `hydration_incomplete` (`device/read-partial-unheld-refused`) where a read of many cannot refuse the rest.

**Tests:** `device/batch-reads.test.ts › answers what has arrived part way through a hydration, saying the answer is partial`.

### `device/edge-get`

When a caller reads an edge by id that its copy holds, a device MUST answer the edge at the ends and version its copy holds now.

**Reason:** an app that learns an edge changed reads that edge alone, which may have moved to another item. The CLI reads it with `device edges get`.

**Tests:** `device/batch-reads.test.ts › answers one edge, many in the order named, and refuses one not held`, `› answers an edge at the ends a catch-up moved it to`.

### `device/edge-bulk-get`

When a caller reads many edges by id, a device MUST answer each edge its copy holds that the caller named, once each, in the order the caller first named it.

**Reason:** the CLI reads them with `device edges bulk-get`.

**Tests:** `device/batch-reads.test.ts › answers one edge, many in the order named, and refuses one not held`, `› answers an edge at the ends a catch-up moved it to`.

### `device/bulk-links-same`

When a caller reads the links and embeds of many items, a device MUST answer, for each item named that its copy holds outside the bin and can read, what a read of that item's links and embeds answers (`device/body-links-read`).

**Reason:** an app that shows the links of every item on screen reads them in one call, against one catalog. The CLI reads them with `device items bulk-links`.

**Tests:** `device/batch-reads.test.ts › answers for each item what a read of its links answers, leaving out one in the bin or not held`.

### `device/bulk-links-left-out`

When a caller reads the links and embeds of many items, a device MUST leave out each item named that its copy does not hold, holds in the bin, or whose stored properties it cannot read, and answer the rest.

**Reason:** a read of one such item alone is refused, and one item must not refuse the read of the others.

**Tests:** `device/batch-reads.test.ts › answers for each item what a read of its links answers, leaving out one in the bin or not held`.

### `device/changed-cursor`

When a caller asks what changed in its copy, a device MUST answer a cursor that a later ask names to learn what changed after this one.

**Reason:** the CLI asks with `device changed`, and names the cursor with `--since`.

**Tests:** `device/batch-reads.test.ts › names the items and edges a catch-up changed, moved and purged`.

### `device/changed-names`

When a caller asks what changed in its copy since a cursor the same store answered, a device MUST name each item and each edge added, changed or removed in the copy since that cursor, or answer `everything`.

**Reason:** an app rereads only what it is told changed, so a change left unnamed stays wrong on screen until the app reads everything again. An item whose links and embeds read differently only because another item changed, such as a link that starts to resolve when its to item arrives, is not a change to that item and is not named. A device that cannot name each change since a cursor, such as one from before a change to the types or from before a removed edge it no longer records, answers `everything`.

**Tests:** `device/batch-reads.test.ts › names the items and edges a catch-up changed, moved and purged`, `› names what a hydration that replaces the copy holds, and what it took out`.

### `device/changed-tables`

When a caller asks what changed in its copy since a cursor the same store answered, a device MUST name each table it holds or held, by its item and its name, whose state or rows changed since that cursor, whether a fill or an event moved it, and no table whose state and rows did not change.

**Reason:** a table is read apart from its item, so an app that held a table while offline has no other signal to read it again once a fill has made it whole. A table named may show nothing different, as a fill that read no row still moves a table from owed to whole.

**Tests:** `device/tables-live.test.ts › names the table a fill filled and a later change to it, and no table when none changed`.

### `device/changed-tables-catch-up`

When a catch-up ends on its live marker, a device MUST report in `changed_tables` each table whose state or rows the catch-up changed, its fill and the events it applied included, by its item and its name.

**Tests:** `device/tables-live.test.ts › names the table a fill filled and a later change to it, and no table when none changed`, `› names a table that only a catch-up filled, though no row of it was written`.

### `device/changed-edge-ends`

When an edge in a copy is added, changed or removed, a device MUST name as changed each item at either end of the edge, before and after the change, in its next answer to what changed.

**Reason:** an item's edges are part of what an app shows of it, and an edge moved away from an item changes that item too.

**Tests:** `device/batch-reads.test.ts › names the items and edges a catch-up changed, moved and purged`.

### `device/changed-removed`

When a caller asks what changed in its copy since a cursor, a device MUST name each item and each edge its copy no longer holds as removed, apart from those it holds.

**Reason:** an app drops a removed item without asking for it, where a read of it would answer nothing.

**Tests:** `device/batch-reads.test.ts › names the items and edges a catch-up changed, moved and purged`, `› names what a hydration that replaces the copy holds, and what it took out`.

### `device/changed-everything`

If a caller asks what changed with no cursor, with a cursor from another store or from beyond what its copy has recorded, then a device MUST answer `everything` and name no item.

**Reason:** a device cannot name the changes since a point it never recorded, and an app told `everything` reads its whole copy again.

**Tests:** `device/batch-reads.test.ts › names the items and edges a catch-up changed, moved and purged`, `› answers everything for a cursor it cannot follow one by one`.

### `device/changed-most`

If more items, more edges or more tables changed since a cursor than the caller would take, then a device MUST answer `everything` and name none.

**Reason:** past some number of changes a whole read is cheaper than a reread of each, and the caller says where that is. The CLI takes it as `--most`, 1000 unless named.

**Tests:** `device/batch-reads.test.ts › answers everything for a cursor it cannot follow one by one`, `device/tables-live.test.ts › answers everything when more tables changed than it would take, though few items changed`.

### `device/changed-partial-refused`

While a hydration has started and not completed, or its copy is stale, a device MUST refuse a request for what changed in its copy `hydration_incomplete`.

**Reason:** an answer names edges, which a copy in this state refuses to read (`device/read-partial-edges-refused`), so an app that took the answer's cursor would lose the changes it could not read again. An app keeps its earlier cursor until it has read again what an answer names, and asks again from that cursor once the copy is whole.

**Tests:** `device/batch-reads.test.ts › refuses to say what changed part way through a hydration, and names it once the copy is whole`.

### `device/changed-malformed`

If a caller asks what changed since text that is not a cursor a device answered, then a device MUST refuse it `invalid`.

**Tests:** `device/batch-reads.test.ts › answers everything for a cursor it cannot follow one by one`.

## Counting on a device

A device counts linked items or table rows for each requested ID. Link counts follow the server's default item listing (`search-and-filters/counts-linked`). Row counts follow the rules for the host item and its table (`search-and-filters/counts-rows`).

### `device/counts-linked`

Where the copy holds the named edge type whole and `device/counts-refused-gap` does not refuse it, when a caller asks for the items linked to up to 100 ids, a device MUST answer each id with the same `total` that `POST /items/counts` gives, from the edges and items the copy holds.

**Reason:** an app shows a count beside each row of a list, and a count that changed between a screen on a device and a screen on the server would be two numbers for one thing. A count never takes in an archived item or one in the bin, as the server's does not.

**Tests:** `device/counts-live.test.ts › answers each count of links as the server does, across every group, the bin, archived, an undeclared word, no status and both directions`.

### `device/counts-status-groups`

When a caller asks a device to count the links of an id, a device MUST answer the four `status_groups` the server answers, each resolved by the code that resolves the local `status_group` filter.

**Reason:** an item whose status word its type no longer declares, an item with no status and an item of a type with no status field are in no group, and an app that sums the groups must find them in `total` only.

**Tests:** `device/counts-live.test.ts › answers each count of links as the server does, across every group, the bin, archived, an undeclared word, no status and both directions`.

### `device/counts-unlisted`

When a caller asks a device to count linked items, a device MUST NOT count an item that the server did not list to the credential, including an item the copy holds only because it is pinned.

**Reason:** a pin can keep an item that the credential can read by ID but its source filter excludes from listings (`reach/listed-by-id`).

**Tests:** `device/counts-live.test.ts › does not count a pinned child the source filter hides, as the server does not`.

### `device/counts-edge-anchor`

Where the copy holds the named edge type whole and `device/counts-refused-gap` does not refuse the count, when a caller asks a device to count the items that link to an id the credential does not read the type of, a device MUST count the readable items the copy holds that link to it, as `POST /items/counts` does (`search-and-filters/counts-edge-anchor`).

**Reason:** an edge shows its to item to a credential that reads the edge (`edges/to-named`), so the count tells it nothing the edge does not, and the anchor is no item the copy needs to hold. A linker the copy does not hold is a gap, which `device/counts-refused-gap` decides.

**Tests:** `device/counts-live.test.ts › counts the readable items that link to an anchor of a type the credential cannot read, as the server does`.

### `device/counts-edge-anchor-source-filter`

Where a source filter applies to the credential, the copy holds the named edge type whole and `device/counts-refused-gap` does not refuse the count, when a caller asks a device to count the items that link to an id the filter hides, a device MUST count the readable items the copy holds that link to it, as `POST /items/counts` does (`search-and-filters/counts-edge-anchor-source-filter`).

**Reason:** the filter narrows the items counted and not the anchor, as it does for the listing with an `edge` filter. A linker the copy does not hold is a gap, which `device/counts-refused-gap` decides.

**Tests:** `device/counts-live.test.ts › counts the items that link to an anchor the source filter hides, as the server does`.

### `device/counts-backref-anchor`

Where the copy holds the named edge type whole, when a caller asks a device to count the items an id links to, and the id is no item or an item the credential does not read, a device MUST answer a `total` of 0 and every group 0.

**Reason:** the copy holds no edge from an item the credential cannot read, and the server answers such an id as it answers one no item holds (`search-and-filters/counts-backref-anchor`), so a count never tells a key whether an item exists. A copy that does not hold the edge type whole refuses instead (`device/counts-refused`).

**Tests:** `device/counts-live.test.ts › answers a missing and an unreadable anchor of a count of links out and of rows as the server does`.

### `device/counts-rows-anchor`

Where a server is configured, when a caller asks a device to count the rows of an id that is no item or an item the credential does not read, a device MUST answer a `total` of 0.

**Reason:** the copy holds no table of an item the credential cannot read, so it asks the server, which answers such a host as it answers one that does not exist (`search-and-filters/counts-rows-anchor`).

**Tests:** `device/counts-live.test.ts › answers a missing and an unreadable anchor of a count of links out and of rows as the server does`, `› answers a count the copy can answer from a closed store with no server and no credential`.

### `device/counts-rows-no-server`

While the working copy names no server, if a caller asks a device to count the rows of an id the copy holds no whole table of, then a device MUST refuse it `no_server`.

**Reason:** the rows the copy does not hold come from the server, and a count of 0 for them would say the item holds none.

**Tests:** `device/counts-live.test.ts › answers a count the copy can answer from a closed store with no server and no credential`.

### `device/counts-order-ids`

When a caller names ids to a device to count, a device MUST answer each id once, in the order the ids first appear.

**Reason:** an app lines the answers up with its rows by position.

**Tests:** `device/counts-live.test.ts › answers each id once, in the order they first appear, and refuses more than 100 ids and an id that is no id`.

### `device/counts-ids-refused`

If a caller asks a device to count more than 100 ids, or an id that is not an id, then a device MUST refuse it `validation`, as the server refuses it.

**Reason:** a count of a few ids stays cheap, and a malformed id never reaches the copy.

**Tests:** `device/counts-live.test.ts › answers each id once, in the order they first appear, and refuses more than 100 ids and an id that is no id`.

### `device/counts-rows-held`

Where the copy holds a table whole, when a caller asks a device to count that table's rows of an item, a device MUST answer the `total` from the rows the copy holds and mark the answer `held`.

**Reason:** an app tells an answer that needed no server from one that did.

**Tests:** `device/counts-live.test.ts › counts a table's rows from the copy where it holds the table whole and from the server otherwise, and says which`.

### `device/counts-rows-served`

Where the copy does not hold a table whole, when a caller asks a device to count that table's rows of an item, a device MUST ask the server and mark the answer not `held`.

**Reason:** a partial table has fewer rows than the item has, so a count from it would undercount.

**Tests:** `device/counts-live.test.ts › counts a table's rows from the copy where it holds the table whole and from the server otherwise, and says which`.

### `device/counts-offline`

While the server cannot be reached, when a caller asks a device to count the links of an edge type the copy holds whole, a device MUST answer from the copy.

**Reason:** a count of links needs no server once the copy holds the edge type, and a screen that counts must not wait on a network.

**Tests:** `device/counts-live.test.ts › answers a count of an edge type it holds whole while the server cannot be reached`.

### `device/counts-no-session`

When a caller asks the command line to count what the copy can answer whole, a device MUST answer it with no server named and no credential.

**Reason:** a count is asked of the server only where the copy cannot answer, so a closed copy that holds the data answers as an open one does.

**Tests:** `device/counts-live.test.ts › answers a count the copy can answer from a closed store with no server and no credential`.

### `device/counts-refused`

If a caller asks a device to count the links of an edge type the copy does not hold whole, whichever the id, whether or not it is an item, then a device MUST refuse it `not_answerable` with no server code.

**Reason:** a copy that holds some of an edge type's edges gives a number lower than the server's, and a wrong number is worse than none. The refusal is the device's own and asks no server; an app that meets it asks the server instead.

**Tests:** `device/counts-live.test.ts › refuses a count of an edge type the copy does not hold whole, carrying no server code`.

### `device/counts-held-ends`

Where the copy holds the named edge type whole, when a caller asks a device to count the links of an id whose edges reach only items the copy holds, a device MUST answer, whether or not the copy holds the id.

**Reason:** the edges the copy holds were shown to the credential only for a from item it reads (`edges/read-source-filter`), so the id's own place in the slice decides nothing, and every item it counts is one the copy holds.

**Tests:** `device/counts-live.test.ts › answers a count of an anchor outside the slice when every item its edges reach is held`.

### `device/counts-every-listed-held`

Where the copy holds the named edge type whole, and its slice names `*` among its types, holds the tier `all`, and has no query or a query with no filter, no `beneath` and no state list or one that includes `active`, when an edge of that type at an id reaches an item the copy holds no row for, a device MUST answer the count and leave that item out.

**Reason:** such a copy holds every item the credential lists, so an item it lacks is one the server does not count either, such as one the source filter hides or a hidden item. A slice that names each registered type one by one is not this slice, whatever it holds (`device/counts-refused-gap`).

**Tests:** `device/counts-live.test.ts › answers a count that reaches an item the source filter hides when the copy holds every item the credential lists`.

### `device/counts-refused-gap`

Where the copy holds the named edge type whole and its slice does not meet the conditions of `device/counts-every-listed-held`, if an edge of that type at one of the asked ids reaches an item the copy holds no row for, then a device MUST refuse the whole count `not_answerable` with no server code.

**Reason:** an edge at an id reaches, for a `backref` count, the item the edge goes to, and for an `edge` count, the item the edge comes from; a pinned item or one in any state counts as a row held. A copy that does not meet the conditions cannot tell an item it lacks from one the server counts, so it refuses rather than undercount, and the caller asks the server. The rule reads the slice's declaration and not the server's data, so it also refuses where the answer was knowable: a slice that names every registered type one by one at tier `all` where a source filter hides a child (the server counts 1), and a slice that holds `in-folder` whole with an edge to a `system.folder` (the server counts 0). A refusal never gives a number.

**Tests:** `device/counts-live.test.ts › refuses a count of links that reaches an item the copy does not hold, carrying no server code`, `› refuses a count the copy could answer when its slice names every type one by one and a source filter hides a child`, `› refuses a count the copy could answer when an edge reaches a system folder and the slice is narrow`.

### `device/counts-served-complete`

If the server's answer to a count the device asked it does not name exactly the ids the device asked it about, each once and in the order asked, then a device MUST refuse the whole call `decoding`, answering a total for no id.

**Reason:** a total of 0 for an id the server did not answer would say the item holds nothing, and the server never said so. The server answers in the order asked (`search-and-filters/counts-order`), so an answer out of order, repeated or with an id not asked is not one the device can line up with its ids.

**Tests:** `device/counts-live.test.ts › refuses a count of rows whose served answer is not the asked ids once each in order, answering no total`, `› asks its own server for every count when told to, refusing an answer whose status groups do not fit the count`.

### `device/counts-from-server`

When a caller asks a device to ask the server for a count, a device MUST send the request only to the server the copy was opened with, under the credential the copy holds at that moment.

**Reason:** an app asks the server for a count the copy refuses `not_answerable`. Asked through the copy, the request reaches the copy's own server with the key the copy holds now, and never a server or key the app passed alongside it.

**Tests:** `device/counts-live.test.ts › asks the server under the key the copy is opened with now, not the one it was hydrated with`.

### `device/counts-from-server-order`

When the server answers a count a device asked it, a device MUST answer each asked id once, in the order it first appears, with `held` false.

**Tests:** `device/counts-live.test.ts › asks its own server for every count when told to, refusing an answer whose status groups do not fit the count`.

### `device/counts-from-server-moved`

If the copy was opened with a server at an origin other than the one it recorded, and that server answers as an instance other than the copy's, then a device MUST refuse a count asked of the server `wrong_server`.

**Tests:** `device/counts-live.test.ts › sends no id to a server at another origin that answers as an instance other than its copy's`.

### `device/counts-from-server-moved-no-id`

If the copy was opened with a server at an origin other than the one it recorded, and that server answers as an instance other than the copy's, then a device MUST send that server no count request.

**Reason:** the ids a copy holds belong to its instance. A server that answers as another instance is not the copy's, whatever its address, and sending it ids would tell it which items the copy holds.

**Tests:** `device/counts-live.test.ts › sends no id to a server at another origin that answers as an instance other than its copy's`.

### `device/counts-from-server-instance`

Where a copy names the instance it was hydrated from, if the server's root at the copy's origin names another instance when a device is about to ask the server for a count, then a device MUST refuse the count `copy_expired`.

**Reason:** another instance can take the address a copy was built from, as when an instance is replaced. The count is refused as a drain is (`device/instance-drain-expires`), and the copy is built again from the instance now there.

**Tests:** `device/counts-live.test.ts › sends no count to another instance its root names at the copy's own address, and names its instance on each count`.

### `device/counts-from-server-instance-no-id`

Where a copy names the instance it was hydrated from, if the server's root at the copy's origin names another instance when a device is about to ask the server for a count, then a device MUST send that server no count request.

**Reason:** a root that names another instance lets the device stop before it sends item ids. The root read and the count are two requests, so this does not cover an instance that takes the address between them: `device/counts-from-server-named` does.

**Tests:** `device/counts-live.test.ts › sends no count to another instance its root names at the copy's own address, and names its instance on each count`.

### `device/counts-from-server-named`

Where a copy names the instance it was hydrated from, a device MUST name that instance in `X-Marfa-Instance-Id` on each count it asks of the server.

**Reason:** the root read and the count are two requests, so another instance that takes the address between them still receives the count. Because the count names the copy's instance, that server refuses it `409 instance_changed` and answers no count (`instance/write-names-other`).

**Tests:** `device/counts-live.test.ts › sends no count to another instance its root names at the copy's own address, and names its instance on each count`.

### `device/table-reads-instance`

Where a copy names the instance it was hydrated from, if the server's root at the copy's origin names another instance when a device is about to ask the server for a table's rows, one row or a table's totals, then a device MUST refuse the read `copy_expired`.

**Reason:** a replacement instance at the same address can return a different table or report that the row is missing.

**Tests:** `device/server-reads-instance.test.ts › sends no item id to another instance its root names at the copy's own address, and expires the copy: rows`, `› sends no item id to another instance its root names at the copy's own address, and expires the copy: a row`, `› sends no item id to another instance its root names at the copy's own address, and expires the copy: totals`.

### `device/table-reads-instance-no-id`

Where a copy names the instance it was hydrated from, if the server's root at the copy's origin names another instance when a device is about to ask the server for a table's rows, one row or a table's totals, then a device MUST send that server no request that names the item.

**Reason:** the table's URL contains the item ID. The server ignores the instance header on a GET (`instance/write-instance-ignored`).

**Tests:** `device/server-reads-instance.test.ts › sends no item id to another instance its root names at the copy's own address, and expires the copy: rows`, `› sends no item id to another instance its root names at the copy's own address, and expires the copy: a row`, `› sends no item id to another instance its root names at the copy's own address, and expires the copy: totals`.

### `device/table-reads-instance-expires`

Where a copy names the instance it was hydrated from, while a device holds the copy as its writer, if the server's root at the copy's origin names another instance when the device is about to ask the server for a table's rows, one row or a table's totals, then a device MUST expire the copy.

**Reason:** a reading handle changes nothing in the store (`device/reader-writes-nothing`), so the writer alone records that the copy was built from another instance.

**Tests:** `device/server-reads-instance.test.ts › sends no item id to another instance its root names at the copy's own address, and expires the copy: rows`, `› sends no item id to another instance its root names at the copy's own address, and expires the copy: a row`, `› sends no item id to another instance its root names at the copy's own address, and expires the copy: totals`.

### `device/link-lookup-instance`

Where a copy names the instance it was hydrated from, if the server's root at the copy's origin names another instance when a device is about to ask the server for an item a link names by its id, then a device MUST refuse the call that asked `copy_expired`.

**Tests:** `device/server-reads-instance.test.ts › sends no item id to another instance its root names at the copy's own address`.

### `device/link-lookup-instance-no-id`

Where a copy names the instance it was hydrated from, if the server's root at the copy's origin names another instance when a device is about to ask the server for an item a link names by its id, then a device MUST send that server no request that names the id.

**Reason:** the item ID in the request would tell another instance which item the person linked to.

**Tests:** `device/server-reads-instance.test.ts › sends no item id to another instance its root names at the copy's own address`.

### `device/link-lookup-instance-expires`

Where a copy names the instance it was hydrated from, while a device holds the copy as its writer, if the server's root at the copy's origin names another instance when the device is about to ask the server for an item a link names by its id, then a device MUST expire the copy.

**Reason:** a reading handle changes nothing in the store (`device/reader-writes-nothing`), so the writer alone records that the copy was built from another instance.

**Tests:** `device/server-reads-instance.test.ts › sends no item id to another instance its root names at the copy's own address`.

### `device/server-reads-instance-each-request`

Where a copy names the instance it was hydrated from, a device MUST confirm that the server's root names that instance before the first request it sends the server for each of these, and again before each such request that follows a credential renewal: a pin; a table hold; a read of a table's rows, one row or its totals; a lookup of a linked item by its ID or by its name; a read of the bin; a catch-up; each opening of a held stream; the reads that apply each event a held stream delivers; each look at `read_only`; each run of 25 files, or of files that together reach 64 MiB, in a fetch of files by their hashes; a folder's read of its own item; a drain, with its writes, uploads, read-backs and the reads that judge a write sent before under another credential; a purge, a trash, a trash preview, a count, a view write or a change to a folder's settings, with the read of its answer; and a folder's status report.

**Reason:** the instance at an address can change between two calls, during a stream or a fetch held for hours, and while a device renews its credential, and each of these tells the server an item ID, a file hash, an event cursor or a name a person wrote. The root read and the request after it are two requests, so this cannot keep what the copy holds from a server that takes the address between them; a write names the instance, and such a server refuses it (`instance/write-names-other`).

**Tests:** `device/server-reads-instance.test.ts › confirms the instance again before it repeats a table read after a credential renewal`, `› confirms the instance again before it repeats a pin after a credential renewal`, `› confirms the instance again before it opens a stream again after a credential renewal`, `› sends no second link id to an instance that replaced the first between two lookups`, `› sends no item id to another instance its root names at the copy's own address, and expires the copy instance_changed: a pin`, `› sends no item id to another instance its root names at the copy's own address, and expires the copy instance_changed: a table hold`, `› reads no other instance's bin as the copy's own, and expires the copy instance_changed`, `› sends no cursor to another instance its root names at the copy's own address, and expires the copy instance_changed: a catch-up`, `› sends no file hash to another instance its root names at the copy's own address, and expires the copy instance_changed`, `› reads the root again and sends no item id to another instance that took the copy's address while the stream was held`.

### `device/server-reads-instance-hydration`

When a device renews its credential during a hydration, a device MUST confirm that the server's root names the instance the hydration's latest read of the log's head named before it sends the hydration's next request.

**Reason:** a hydration takes its instance from that read rather than from a copy it holds, but another instance can take the address while the device renews.

**Tests:** `device/server-reads-instance.test.ts › confirms the instance again before a hydration sends its next request after a credential renewal`.

### `device/server-reads-instance-reason`

If the server's root names another instance when a device confirms the instance under `device/server-reads-instance-each-request` or `device/server-reads-instance-hydration`, then a device MUST end the call `copy_expired` with the reason `instance_changed`, except for a trash the server accepted, which `device/trash-accepted-settled` answers.

**Reason:** the copy is no longer the server's, and `reach_changed` would say the server's reach changed while the instance stayed.

**Tests:** `device/server-reads-instance.test.ts › confirms the instance again before it repeats a pin after a credential renewal`, `› confirms the instance again before a hydration sends its next request after a credential renewal`, `› sends no item id to another instance its root names at the copy's own address, and expires the copy instance_changed: a pin`, `› sends no item id to another instance its root names at the copy's own address, and expires the copy instance_changed: a table hold`, `› reads no other instance's bin as the copy's own, and expires the copy instance_changed`, `› sends no cursor to another instance its root names at the copy's own address, and expires the copy instance_changed: a catch-up`, `› sends no file hash to another instance its root names at the copy's own address, and expires the copy instance_changed`, `› reads the root again and sends no item id to another instance that took the copy's address while the stream was held`, `device/catch-up.test.ts › hydrates again when another instance answers at the same address`.

### `device/server-reads-instance-expires`

While a device holds the copy as its writer, if the server's root names another instance when the device confirms the instance under `device/server-reads-instance-each-request`, then a device MUST expire the copy.

**Reason:** a reading handle changes nothing in the store (`device/reader-writes-nothing`), so the writer alone records that the copy was built from another instance.

**Tests:** `device/server-reads-instance.test.ts › sends no item id to another instance its root names at the copy's own address, and expires the copy instance_changed: a pin`, `› sends no item id to another instance its root names at the copy's own address, and expires the copy instance_changed: a table hold`, `› reads no other instance's bin as the copy's own, and expires the copy instance_changed`, `› sends no cursor to another instance its root names at the copy's own address, and expires the copy instance_changed: a catch-up`, `› sends no file hash to another instance its root names at the copy's own address, and expires the copy instance_changed`, `› reads the root again and sends no item id to another instance that took the copy's address while the stream was held`.

### `device/counts-from-server-groups`

If the server's answer to a count of links lacks any of the four status groups for an asked id, or its answer to a count of rows carries status groups, then a device MUST refuse the whole call `decoding`.

**Reason:** the server answers all four groups for a count of links (`search-and-filters/counts-status-groups`) and none for a table's rows (`search-and-filters/counts-rows`). An answer without them would show an app no item in any group, and the server never said so.

**Tests:** `device/counts-live.test.ts › asks its own server for every count when told to, refusing an answer whose status groups do not fit the count`.

### `device/counts-not-answerable-only`

If a count fails for a reason other than the copy not holding what it needs, then a device MUST refuse it with that failure's own code and never `not_answerable`.

**Reason:** an app asks the server when a count is `not_answerable`. A server's refusal, a failed credential renewal, an ended sign-in or a network failure given that code would send the same request again and hide its cause, such as a sign-in the person must give again.

**Tests:** `device/counts-live.test.ts › refuses a count of rows the server fails with the failure's own code, never not_answerable`.

### `device/counts-agree`

When a copy has caught up and a caller asks a device for a count, a device MUST answer the count the server answers for the same ids and the same data.

**Reason:** the copy follows the server, so it may count fewer items than the server for as long as it has not read what changed, and the two agree again from the moment it has. Nothing here says they agree at every instant.

**Tests:** `device/counts-live.test.ts › gives the server's counts once the copy has caught up, and not before`.

## Edges a copy holds

A copy holds the edges its items draw, and every edge of a type the slice holds whole. The replies in a thread point at the thread they are in and a file points at what it is attached to, so what points at the item on screen is a question an app asks of it.

### `device/edges-to`

When a caller reads the edges to an item, a device MUST answer each edge the copy holds whose to item is that item, answered or still waiting in the queue, and no other edge.

**Reason:** a copy that answered only one end would leave an app asking every item it holds for its edges.

**Tests:** `device/working-copy.test.ts › answers the edges the copy holds to an item, the unanswered ones with them`.

### `device/edges-whole-either-end`

Where a slice holds an edge type whole, a device MUST answer an edge of that type from either end, whichever of its ends the copy holds.

**Tests:** `device/working-copy.test.ts › reads a held-whole edge from either end`.

### `device/edge-from-unheld`

If a caller creates an edge from an item the copy does not hold, of a type the slice does not hold whole, then a device MUST refuse it `invalid`, queueing nothing.

**Reason:** no event about the edge would reach the copy, so it would sit there as written for good.

**Tests:** `device/local-refusals.test.ts › refuses a local edge from an item the copy does not hold`.

### `device/edge-from-left-unheld`

When a hydration leaves the from item of an edge create still waiting outside the slice, a device MUST NOT hold the edge, unless the slice holds its type whole.

**Reason:** nothing would keep such an edge current.

**Tests:** `device/queue.test.ts › holds no waiting edge whose from item a re-hydration left outside the slice, nor its answer`.

### `device/edge-from-left-queued`

When a hydration leaves the from item of an edge create still waiting outside the slice, a device MUST keep the create queued.

**Reason:** the caller was told the write was queued, so it is sent.

**Tests:** `device/queue.test.ts › holds no waiting edge whose from item a re-hydration left outside the slice, nor its answer`.

## Bytes, fetched and sent

### `device/blob-link-credential`

When a device fetches bytes it does not hold, a device MUST ask the server for the blob's link with its credential.

**Tests:** `device/working-copy.test.ts › answers a second ask for the same bytes from what it holds`.

### `device/blob-link-as-given`

When a device follows a blob's link, a device MUST request the link exactly as the server gave it.

**Tests:** `device/working-copy.test.ts › answers a second ask for the same bytes from what it holds`.

### `device/blob-link-no-credential`

When a device follows a blob's link, a device MUST NOT send its credential.

**Tests:** `device/working-copy.test.ts › answers a second ask for the same bytes from what it holds`.

### `device/blob-hash-checked`

If bytes a device fetched do not hash to the name they were asked for under, then a device MUST refuse the ask `decoding`.

**Tests:** `device/working-copy.test.ts › keeps no bytes that do not hash to the name they were fetched under`.

### `device/blob-hash-not-kept`

If bytes a device fetched do not hash to the name they were asked for under, then a device MUST NOT keep them.

**Reason:** bytes kept under a name they do not hash to would answer a different file for that name from then on.

**Tests:** `device/working-copy.test.ts › keeps no bytes that do not hash to the name they were fetched under`.

### `device/blob-kept-beside`

When a device has fetched bytes, a device MUST keep them beside the store, in a folder named for the store's file with `.blobs` after it.

**Tests:** `device/working-copy.test.ts › answers a second ask for the same bytes from what it holds`.

### `device/blob-answered-locally`

When a device is asked again for bytes it keeps, a device MUST answer them without asking the server.

**Reason:** a device that fetched again on every read would spend a phone's data on a photo it already holds.

**Tests:** `device/working-copy.test.ts › answers a second ask for the same bytes from what it holds`.

### `device/blob-refetched`

When bytes a device kept have been taken away from beside the store, a device MUST fetch them again the next time they are asked for.

**Tests:** `device/folders-placement.test.ts › keeps no copy beside the store of bytes its file holds, and fetches them again when asked`.

### `device/blob-fetch-bound-stated`

When a device fetches bytes that a file in its working copy states a size for, a device MUST bound the fetch by that size.

**Tests:** `device/large-files.test.ts › is fetched and read, whatever the budget`.

### `device/blob-fetch-bound-not-budget`

When a device fetches bytes, a device MUST NOT refuse or cut the fetch because its size is larger than the file budget.

**Reason:** a file larger than the file budget is still a file a person asked for. The budget says what the cache keeps once nothing reads it, not what a device may fetch.

**Tests:** `device/large-files.test.ts › is fetched and read, whatever the budget`.

### `device/blob-fetch-bound-file-only`

When a device fetches bytes, a device MUST take the size that bounds the fetch only from an item whose type is `core.file` or a subtype of it.

**Reason:** the server stamps `size_bytes` on a file from the bytes it holds and on no other type, so another type's `size_bytes` is a writer's claim that could cut a fetch short.

**Tests:** `device/large-files.test.ts › is bounded by the link where only a note states a smaller size for the same bytes`.

### `device/blob-fetch-bound-link`

When a device fetches bytes that no file in its working copy states a size for, a device MUST bound the fetch by the length the link states.

**Tests:** `device/large-files.test.ts › is fetched with no stated size, bounded by the link's length`.

### `device/blob-fetch-unsized-refused`

If a device fetches bytes that no file in its working copy states a size for and the link states no length, then a device MUST refuse the ask `bytes_absent`.

**Reason:** a fetch with no bound would fill the volume for a link that never ends.

**Tests:** `device/large-files.test.ts › is refused where the link states no length and the copy states no size`.

### `device/blob-fetch-unsized-keeps-none`

If a device refuses a fetch because it has no bound, then a device MUST NOT keep any of what the link sent.

**Tests:** `device/large-files.test.ts › is refused where the link states no length and the copy states no size`.

### `device/blob-fetch-overlong-refused`

If a link sends more bytes than the bound of the fetch, then a device MUST refuse the ask `bytes_absent`.

**Tests:** `device/large-files.test.ts › is refused when the link sends more than the size the copy states, leaving nothing`.

### `device/blob-fetch-overlong-keeps-none`

If a device refuses a fetch because the link sent more bytes than its bound, then a device MUST NOT keep any of the bytes, whole or partial.

**Tests:** `device/large-files.test.ts › is refused when the link sends more than the size the copy states, leaving nothing`.

### `device/blob-fetch-no-room`

If the volume that holds the file cache has fewer free bytes than the fetch still has to receive, then a device MUST refuse the ask `no_room`, naming the size of the file and the bytes free, before it receives any byte.

**Reason:** a fetch the volume cannot hold fails after it has spent the link's data and the volume's space.

**Tests:** `device/large-files.test.ts › is refused before it starts, naming the size and the space free, leaving nothing`, `› is taken where the bytes still to come fit, though the whole file would not`.

### `device/blob-fetch-no-room-leaves-none`

If a device refuses a fetch `no_room`, then a device MUST leave no file of that fetch in the file cache, including any partial file an earlier fetch of the same bytes left, unless those bytes are an attachment's (`device/attachment-fetch-no-room-keeps`).

**Tests:** `device/large-files.test.ts › is refused before it starts, naming the size and the space free, leaving nothing`, `› is refused for the bytes still to come when part of the file is held, and drops what was held`.

### `device/open-full-volume-refused`

If a device cannot open a store, as the writer or to read, because the volume that holds it has no room for the files SQLite makes beside it, then a device MUST refuse the open `storage_full`.

**Reason:** the person frees space and tries again, which a `store` refusal does not say.

**Tests:** `device/working-copy.test.ts › refuses an open storage_full when the volume has no room for the store's index file, and store when it has`.

### `device/blob-fetch-no-room-takes-partials`

If the volume that holds the file cache has fewer free bytes than a fetch still has to receive, then a device MUST take the partial files of other bytes that no fetch holds and that are not the bytes of an attachment (`device/attachment-kept`) before it refuses the ask `no_room`.

**Reason:** a partial file left by a fetch that stopped is space the person did not choose to spend, and no file budget bounds it until a trim runs.

**Tests:** `device/large-files.test.ts › is taken by a fetch the volume has no room for, before the ask is refused`, `device/attachments-offline.test.ts › leaves the part of an attachment held when another fetch has no room, and takes the part of another file`.

### `device/blob-fetch-disk-full-refused`

If the volume fills while a device writes fetched bytes, then a device MUST refuse the ask `storage_full`.

**Tests:** `device/large-files.test.ts › drops the bytes held when the disk fills part way, so the space is given back`.

### `device/blob-fetch-disk-full-drops`

If the volume fills while a device writes fetched bytes, then a device MUST NOT keep the bytes written so far.

**Reason:** the partial file is the space the volume lacks, and a fetch that is retried once there is room starts again.

**Tests:** `device/large-files.test.ts › drops the bytes held when the disk fills part way, so the space is given back`.

### `device/blob-fetch-resume-kept`

If a fetch stops before it has all the bytes because the link broke or went quiet, then a device MUST keep the bytes received in the file cache, named by the hash and not as the blob.

**Tests:** `device/large-files.test.ts › resumes with a range request against a server that honours ranges, on a new link`, `› is taken when the link goes quiet part way, as a link that stops`.

### `device/blob-fetch-resume-not-answered`

While a device holds only the first part of a blob's bytes, a device MUST NOT answer those bytes as the blob.

**Tests:** `device/large-files.test.ts › resumes with a range request against a server that honours ranges, on a new link`, `› is taken when the link goes quiet part way, as a link that stops`.

### `device/blob-fetch-resume-range`

When a device fetches bytes of which it holds the first part from an earlier fetch, a device MUST ask the link for the rest with a `Range` request that begins at the first byte it does not hold.

**Tests:** `device/large-files.test.ts › resumes with a range request against a server that honours ranges, on a new link`.

### `device/blob-fetch-resume-new-link`

When a device resumes a fetch, a device MUST ask the server for the blob's link again.

**Reason:** the link of the earlier fetch may have expired.

**Tests:** `device/large-files.test.ts › resumes with a range request against a server that honours ranges, on a new link`.

### `device/blob-fetch-resume-appends`

If the link answers a `Range` request `206` with a `Content-Range` that begins at the first byte the device does not hold and ends at the last byte of the file, then a device MUST append the body to the bytes it holds.

**Tests:** `device/large-files.test.ts › resumes with a range request against a server that honours ranges, on a new link`.

### `device/blob-fetch-resume-restarts`

If the link answers a `Range` request `200`, then a device MUST discard the bytes it holds and receive the whole file from the start.

**Tests:** `device/large-files.test.ts › starts again from nothing against a server that answers a range request with 200`.

### `device/blob-fetch-resume-other-fails`

If the link answers a `Range` request with any other status, or with a `206` whose range does not begin where the bytes held end, or whose last byte is before its first or is not the last byte of the whole, then a device MUST refuse the ask `bytes_absent`.

**Reason:** the range comes from a server the device does not control, so a last byte at the largest number a 64-bit count holds is an answer to refuse, never one to add to.

**Tests:** `device/large-files.test.ts › fails on any other answer to a range request, and on a range that does not begin where the bytes held end`, `› fails on a range whose last byte overflows or lies past the whole`.

### `device/blob-fetch-resume-hash`

If the hash of a resumed fetch's whole file differs from the blob's name, then a device MUST refuse the ask `decoding`.

**Tests:** `device/large-files.test.ts › keeps nothing of a resumed fetch whose whole does not hash to the blob's name`.

### `device/blob-fetch-resume-hash-not-kept`

If the hash of a resumed fetch's whole file differs from the blob's name, then a device MUST NOT keep the bytes, whole or partial.

**Tests:** `device/large-files.test.ts › keeps nothing of a resumed fetch whose whole does not hash to the blob's name`.

### `device/upload-copied`

When a device queues an upload, a device MUST copy the file's bytes beside the store, named by their hash, so that a later change to the file does not change what is sent.

**Tests:** `device/queue.test.ts › queues an upload and sends its bytes when it drains`, `› names an upload's bytes in the queue and never holds them`.

### `device/upload-not-in-store`

A device MUST NOT write an upload's bytes into the store.

**Tests:** `device/queue.test.ts › names an upload's bytes in the queue and never holds them`.

### `device/upload-empty`

If a device is asked to queue an upload of an empty file, then a device MUST refuse it `invalid` and queue nothing.

**Reason:** the server holds no empty blob (`blobs/upload-empty`).

**Tests:** `device/queue.test.ts › queues an upload and sends its bytes when it drains`.

### `device/upload-drained`

When a drain reaches an upload, a device MUST send the bytes it holds for it to `POST /blobs`, under the upload's MIME type, with its credential.

**Tests:** `device/queue.test.ts › queues an upload and sends its bytes when it drains`.

### `device/upload-answer-hash`

If the server's answer to an upload names other bytes, or none, then a device MUST leave the upload unanswered and count a refusal against it.

**Reason:** accepted, the upload would report bytes landed under a name the server does not hold them by, and the file item waiting on it would then name nothing.

**Tests:** `device/queue.test.ts › counts an upload whose answer names other bytes`.

### `device/upload-bytes-gone`

If the bytes of a queued upload are gone from beside the store when a drain reaches it, then a device MUST refuse the upload, naming the bytes, and send nothing for it.

**Reason:** such a write can never be sent, and left waiting it would stay unanswered for good.

**Tests:** `device/queue.test.ts › refuses an upload whose bytes are no longer held`.

### `device/upload-bytes-unopened`

If the bytes of a queued upload are beside the store but cannot be opened when a drain reaches it, then a device MUST leave the upload unanswered and uncounted for the next drain, saying why in the drain's report.

**Tests:** `device/queue.test.ts › leaves an upload whose held bytes cannot be opened unanswered, and says why`.

### `device/attach-upload-file-edge`

When a device attaches a file to an item, a device MUST queue an upload, a file item naming the bytes, and an `attached-to` edge from the file item to the item.

**Tests:** `device/queue.test.ts › attaches a file as an upload, a file item and an edge, each waiting on the one before`.

### `device/attach-item-waits`

When a device attaches or adds a file, a device MUST make the file item wait on the upload.

**Tests:** `device/queue.test.ts › attaches a file as an upload, a file item and an edge, each waiting on the one before`, `› adds a file as an upload and a file item, linked to nothing`.

### `device/attach-edge-waits`

When a device attaches a file, a device MUST make the `attached-to` edge wait on the file item.

**Tests:** `device/queue.test.ts › attaches a file as an upload, a file item and an edge, each waiting on the one before`.

### `device/attach-refused-with-upload`

If the server refuses an attachment's upload, then a device MUST refuse the file item and the edge that wait on it.

**Tests:** `device/queue.test.ts › refuses an attachment whose upload the server refuses, and what waits on it`.

### `device/attach-given`

When a device attaches a file under a title, a type or a tier, a device MUST give the file item that title, type and tier.

**Tests:** `device/queue.test.ts › attaches under the title, type and tier it is given`.

### `device/attach-held-only`

If a device is asked to attach a file to an item the copy does not hold, or holds in the bin, then a device MUST refuse it `not_found` and queue nothing.

**Tests:** `device/queue.test.ts › attaches only to an item the copy holds outside the bin`.

## The file cache

The file cache is the folder beside the store that holds the bytes a device fetched and the bytes of its queued uploads (`device/blob-kept-beside`). A file budget bounds the bytes it holds.

### `device/file-budget-default`

While the file budget is the default, a device MUST give as its file budget the lesser of the larger of 2 GiB and a tenth of the volume's size, and the bytes the cache holds plus the volume's free bytes less a twentieth of the volume's size, leaving out of the bytes held those of attachments (`device/attachment-kept`) and, where the other files a trim must keep come to more than the budget that counts them, theirs, and no less than 256 MiB.

**Reason:** a tenth of the volume bounds what files take from the person's other uses of it, a twentieth left free keeps the volume usable, and the bytes the cache holds count as free because a trim hands them back. A trim never hands back an attachment's bytes, so they do not count. Nor do those of the other files it must keep, such as queued uploads, once they alone pass the budget: counted, they would let fetched files fill the space meant to stay free. 256 MiB keeps the files in use on a nearly full volume, where a budget of nothing would fetch every file again at each read.

**Tests:** `device/file-cache.test.ts › gives the default budget from the volume's size and free space, counting what it holds`, `› leaves a twentieth of the volume free when queued uploads alone pass the default budget`, `device/attachments-offline.test.ts › is fetched when asked and kept through a trim to a budget of nothing, outside the budget`.

### `device/file-budget-floor`

While the file budget is the default, if a device cannot read the size of the volume holding the cache, or reads it as zero, then a device MUST give 2 GiB as its file budget.

**Reason:** some network and FUSE volumes answer a size of zero, which says nothing about the volume.

**Tests:** `device/file-cache.test.ts › gives 2 GiB and says so where the volume cannot be read`.

### `device/file-budget-unread-said`

While the file budget is the default, if a device cannot read the size of the volume holding the cache, or reads it as zero, then a device MUST say so in its state report.

**Tests:** `device/file-cache.test.ts › gives 2 GiB and says so where the volume cannot be read`.

### `device/file-budget-set`

When a caller sets the file budget to a byte count, a device MUST give that count as its file budget whatever the volume's size and free space.

**Tests:** `device/file-cache.test.ts › gives a set budget whatever the volume, to every process that opens the store`.

### `device/file-budget-kept`

When a caller sets the file budget, a device MUST keep the setting in the store, so that every handle and process that opens the store reads it.

**Tests:** `device/file-cache.test.ts › gives a set budget whatever the volume, to every process that opens the store`.

### `device/file-budget-invalid`

If a caller sets the file budget to a value that is not a whole number of bytes, to keep every file or the default, then a device MUST refuse it `invalid` and leave the setting as it was.

**Tests:** `device/file-cache.test.ts › gives a set budget whatever the volume, to every process that opens the store`.

### `device/file-budget-keep-all`

While the file budget is to keep every file, a device MUST NOT take away bytes it holds on account of a budget.

**Reason:** a person who chooses to keep every file has chosen to spend their disk on it.

**Tests:** `device/file-cache.test.ts › keeps every file fetched when told to, and reports no budget`.

### `device/file-budget-reported`

A device MUST report in its state report the setting, the budget in force, which is none while every file is kept, and the bytes the cache holds, which are those of every kept file and every partial file a fetch left or is writing.

**Reason:** a partial file takes the volume's space as a kept file does, and a count that left it out would be too small for a trim to work from.

**Tests:** `device/file-cache.test.ts › gives the default budget from the volume's size and free space, counting what it holds`, `› keeps every file fetched when told to, and reports no budget`, `device/large-files.test.ts › counts in the bytes held, and a trim takes it where no fetch holds it`.

### `device/file-removable-reported`

A device MUST report in its state report the bytes that a removal of fetched files (`device/file-remove-fetched`) would take then.

**Reason:** an app shows the figure beside the action. The bytes the cache holds are too high for it, since they count those of attachments and those the queue needs (`device/file-trim-keeps-queued`).

**Tests:** `device/binding-remove-fetched.test.ts › reports beforehand the bytes a removal takes, counting no attachment and no waiting upload`.

### `device/file-removable-unknown`

If a device cannot read the folder of the file cache, an entry in it, or its queue, then a device MUST report the bytes that a removal of fetched files would take as unknown.

**Tests:** `device/binding-remove-fetched.test.ts › takes nothing from a cache it cannot read, and answers an error`.

### `device/file-budget-held-unknown`

If a device cannot read the folder of the file cache or an entry in it, then a device MUST report the bytes the cache holds as unknown, with the reason, and not as a count that leaves out what it could not read.

**Reason:** a count that skips what could not be read looks exact, so an app would show a full cache as empty.

**Tests:** `device/file-cache.test.ts › reports the bytes held as unknown, and trims nothing, where the cache cannot be read`.

### `device/file-budget-absent-holds-none`

While the folder of the file cache does not exist, a device MUST report the bytes the cache holds as 0, exactly.

**Reason:** a cache not made yet is empty, which is different from one that cannot be read.

**Tests:** `device/file-cache.test.ts › reports the bytes held as unknown, and trims nothing, where the cache cannot be read`.

### `device/file-trim-unreadable-takes-none`

While a device cannot read the folder of the file cache or an entry in it, a device MUST NOT take away bytes on account of the file budget.

**Reason:** a total that leaves out what could not be read is too small, so a trim working from it would fit the wrong set of files.

**Tests:** `device/file-cache.test.ts › reports the bytes held as unknown, and trims nothing, where the cache cannot be read`.

### `device/file-trim-after-fetch`

When a device has fetched bytes, a device MUST take bytes away until those it holds fit the file budget, or no more can be taken.

**Tests:** `device/file-cache.test.ts › runs after a fetch, takes the bytes read longest ago first and stops when the rest fit`.

### `device/file-trim-after-upload`

When a device has queued an upload, a device MUST take bytes away until those it holds fit the file budget, or no more can be taken.

**Tests:** `device/file-cache.test.ts › runs after an upload is queued`.

### `device/file-trim-on-ask`

When a caller asks a device to trim, a device MUST take bytes away until those it holds fit the file budget in force then, or no more can be taken.

**Reason:** the default budget moves with the volume's free space, so an app that sees the volume fill asks for the space back.

**Tests:** `device/file-cache.test.ts › runs when asked, and the default budget it fits is the volume's at that moment`.

### `device/file-trim-on-set`

When a caller sets the file budget, a device MUST take bytes away until those it holds fit the new budget, or no more can be taken.

**Tests:** `device/file-cache.test.ts › runs when the budget is set, so a lowered one gives the space back`.

### `device/file-trim-reported`

When a caller sets the file budget or asks a device to trim, a device MUST answer the bytes the trim took.

**Tests:** `device/file-cache.test.ts › runs when asked, and the default budget it fits is the volume's at that moment`, `› runs when the budget is set, so a lowered one gives the space back`.

### `device/file-remove-fetched`

When a caller asks a device to remove fetched files, a device MUST take away every file in the file cache that a trim to a file budget of 0 bytes would take, and no other.

**Reason:** a person who removes fetched files gets back the space of every file the device can fetch again. The bytes a trim keeps, such as those of an attachment or a queued upload, stay for the same reasons.

**Tests:** `device/binding-remove-fetched.test.ts › takes the files a trim to nothing would take, answers their bytes and leaves the budget`, `› leaves the budget and the store sound when the handle closes as it runs`.

### `device/file-remove-keeps-budget`

When a caller asks a device to remove fetched files, a device MUST NOT change the file budget setting.

**Reason:** removing files once is not a new choice of budget. An app that set a budget of nothing to remove them, and set the person's choice back after, would leave the budget at nothing if the handle closed between the two.

**Tests:** `device/binding-remove-fetched.test.ts › takes the files a trim to nothing would take, answers their bytes and leaves the budget`, `› leaves the budget and the store sound when the handle closes as it runs`.

### `device/file-remove-reported`

When a caller asks a device to remove fetched files, a device MUST answer the bytes it took.

**Tests:** `device/binding-remove-fetched.test.ts › takes the files a trim to nothing would take, answers their bytes and leaves the budget`.

### `device/file-remove-unreadable-takes-none`

While a device cannot read the folder of the file cache or an entry in it, or cannot read its queue or the attachments its copy holds, when a caller asks it to remove fetched files, a device MUST take away no bytes and answer an error.

**Reason:** a device that cannot read these cannot tell which files the queue or an attachment needs, and an answer of no bytes taken would tell the person the files were removed.

**Tests:** `device/binding-remove-fetched.test.ts › takes nothing from a cache it cannot read, and answers an error`.

### `device/file-trim-order`

When a device takes bytes away to fit the file budget, a device MUST take those read longest ago first, after any bytes of a file larger than the budget (`device/file-trim-oversize-first`).

**Tests:** `device/file-cache.test.ts › runs after a fetch, takes the bytes read longest ago first and stops when the rest fit`.

### `device/file-trim-stops`

When a device takes bytes away to fit the file budget, a device MUST NOT take any once those left fit the budget.

**Tests:** `device/file-cache.test.ts › runs after a fetch, takes the bytes read longest ago first and stops when the rest fit`, `› runs when the budget is set, so a lowered one gives the space back`.

### `device/file-trim-keeps-queued`

When a device takes bytes away to fit the file budget, a device MUST NOT take bytes that a write in the queue uploads, names or waits on the upload of, while the server has not taken that write, whatever its verdict or reason, and whether or not an upload of those bytes is in the queue.

**Reason:** an upload can outlive the server's orphan grace before the write naming it lands, so that write may need the bytes again even after the upload was taken and cleared from the queue. A write the server refused leaves no item naming the bytes there, so the device can hold the only copy until a person discards the write.

**Tests:** `device/file-cache.test.ts › keeps the bytes a queued upload names, under a budget of zero`, `device/upload-again-live.test.ts › keeps the bytes of a file whose item the server refused, through a clearing and a budget of zero, until the item is discarded`, `› keeps the bytes an item names when their upload was cleared before it was queued, waiting and refused, until the item is discarded`.

### `device/file-trim-keeps-read`

When a device answers a caller with the path of bytes, or with an open file of them, a device MUST answer a path or file that holds the bytes whole, whatever the file budget, a budget of zero included.

**Reason:** a budget of zero would otherwise answer a path to nothing. A path is not held once answered, and a trim in another process does not know what this one is reading, so a caller opens the path at once.

**Tests:** `device/file-cache.test.ts › keeps the bytes being read, under a budget of zero`.

### `device/file-trim-oversize-first`

When a device takes bytes away to fit the file budget, a device MUST take bytes of a file larger than the budget before any other, whenever they were read.

**Reason:** such a file cannot fit however much else is taken, so a trim that went by reading alone would empty the cache and still not fit.

**Tests:** `device/large-files.test.ts › is taken first when a trim fits the budget, whenever it was read`.

### `device/file-trim-protected-oversize-uncounted`

When a device takes bytes away to fit the file budget, a device MUST NOT count against the budget the bytes of a file larger than the budget that a caller is reading or the queue needs (`device/file-trim-keeps-queued`).

**Reason:** the bytes are read, or the queue needs them, so no trim can take them. Counting them would take every other file for bytes that stay, and the next trim, once nothing protects them, takes them first.

**Tests:** `device/large-files.test.ts › keeps the other files the budget holds, and takes the large one first at the next trim`.

### `device/file-trim-protected-past-budget`

If the files no larger than the budget that a trim must keep come to more than the budget together, then a device MUST NOT count their bytes against the budget in that trim.

**Reason:** no trim can make such files fit. Counted, they would take every file fetched since the last trim, at each trim, for as long as a refused file waits to be discarded.

**Tests:** `device/file-cache.test.ts › keeps the fetched files the budget holds when queued uploads alone pass it`.

### `device/file-trim-counts-partials`

When a device takes bytes away to fit the file budget, a device MUST count the partial files of fetches with the bytes it holds.

**Tests:** `device/large-files.test.ts › counts in the bytes held, and a trim takes it where no fetch holds it`.

### `device/file-trim-takes-unheld-partials`

When a device takes bytes away to fit the file budget, a device MUST take a partial file that no fetch holds, and that is not of an attachment's bytes (`device/attachment-kept`), as it takes a kept file.

**Reason:** a partial file that no fetch holds is a fetch that stopped, and a person who gave the cache a budget gave the partial file's space to it.

**Tests:** `device/large-files.test.ts › counts in the bytes held, and a trim takes it where no fetch holds it`.

### `device/file-fetched-unbacked`

Where the platform's backup honors a mark on a file, which on Apple platforms is the one `NSURL`'s `isExcludedFromBackup` sets, when a device keeps bytes it fetched, a device MUST mark their file excluded from backups.

**Reason:** the server holds the bytes a device fetched, so a backup of them would copy a person's files twice.

**Tests:** `device/file-cache.test.ts › keeps the bytes it fetched out of backups, and the bytes of an upload in them`.

### `device/file-partial-unbacked`

Where the platform's backup honors a mark on a file, when a device makes the partial file of a fetch, a device MUST mark it excluded from backups.

**Reason:** a partial file is bytes a device fetched, which the server holds, and a fetch that stops leaves it behind for a resume.

**Tests:** `device/file-cache.test.ts › keeps the partial file of a fetch that stopped out of backups`.

### `device/file-upload-backed-up`

Where the platform's backup honors a mark on a file or a folder, a device MUST NOT mark the cache, or the file of bytes a queued upload names, excluded from backups.

**Reason:** until the server has taken an upload, its bytes are the only copy, and a backup is how a person gets them back.

**Tests:** `device/file-cache.test.ts › keeps the bytes it fetched out of backups, and the bytes of an upload in them`.

### `device/file-backup-failure-said`

Where the platform's backup honors a mark on a file, if a device cannot mark the file of bytes it fetched, or the partial file of a fetch, excluded from backups, then a device MUST say why in its state report until it next marks a file of fetched bytes.

**Tests:** `device/file-cache.test.ts › says in its state report when fetched bytes cannot be kept out of backups`, `› says in its state report when the partial file of a fetch cannot be kept out of backups`.

### `device/attachment-kept`

When a device takes bytes away to fit the file budget, a device MUST NOT take the bytes, or the partial file, of an attachment: a file item out of the bin that is the from item of an `attached-to` edge whose to item the copy holds out of the bin.

**Reason:** a file attached to an item is part of that item, so a person who can read the item on the device can open its files there too, offline.

**Tests:** `device/attachments-offline.test.ts › is fetched when asked and kept through a trim to a budget of nothing, outside the budget`, `› is kept while one of the items it is attached to is held, and a file attached to none the copy holds is not`, `› resumes an attachment whose fetch stopped part way, and a trim keeps the part held`, `› are unknown from the start of a hydration until one completes, while a trim keeps their bytes and takes the rest`.

### `device/attachment-uncounted`

When a device takes bytes away to fit the file budget, a device MUST NOT count against the budget the bytes, or the partial files, of attachments (`device/attachment-kept`).

**Reason:** no trim can take them, so counting them would take every other file for bytes that stay.

**Tests:** `device/attachments-offline.test.ts › is fetched when asked and kept through a trim to a budget of nothing, outside the budget`.

### `device/attachment-released`

When a file item stops being an attachment (`device/attachment-kept`), because its last `attached-to` edge to an item the copy holds goes, or that item goes to the bin or leaves the copy, a device MUST take its bytes to fit the file budget as it takes any other bytes.

**Tests:** `device/attachments-offline.test.ts › becomes ordinary cached bytes when its edge goes or its item goes to the bin`, `› is kept while one of the items it is attached to is held, and a file attached to none the copy holds is not`.

### `device/attachment-kept-while-filling`

While a hydration has started and none has completed since, when a device takes bytes away to fit the file budget, a device MUST NOT take the bytes, or the partial file, of a file that was an attachment (`device/attachment-kept`) when the hydration started or has become one since.

**Reason:** a hydration that has not completed may not have brought again the items that make a file an attachment, so the bytes of one the copy has lost sight of stay until a completed hydration shows it gone.

**Tests:** `device/attachments-offline.test.ts › are unknown from the start of a hydration until one completes, while a trim keeps their bytes and takes the rest`.

### `device/file-trim-filling-keeps-budget`

While a hydration has started and none has completed since, when a device takes bytes away to fit the file budget, a device MUST take the bytes it does not keep (`device/attachment-kept-while-filling`) as it does when the copy is whole.

**Reason:** a hydration of a large library can run for a long time, and the budget a person set holds through it.

**Tests:** `device/attachments-offline.test.ts › are unknown from the start of a hydration until one completes, while a trim keeps their bytes and takes the rest`.

### `device/attachment-partial-swept-kept`

When a device sweeps the cache of files a fetch left behind, a device MUST NOT take the partial file of an attachment (`device/attachment-kept`), whatever its age.

**Reason:** a fetch of attachments resumes the partial file, and the person gave the space to the file when they attached it.

**Tests:** `device/attachments-offline.test.ts › keep the part of their bytes a fetch left, however old, when the device next opens`.

### `device/attachment-fetch`

When a caller asks a device to fetch its attachments (`device/attachment-kept`), a device MUST fetch the bytes of each one the file cache does not hold whole, in order of the size the file item states, smallest first and those that state none last, continuing the partial file of an earlier fetch where the link serves a range.

**Reason:** an app runs the fetch after a hydration and after a catch-up, and the smallest first hold the most files on a volume with little room.

**Tests:** `device/attachments-offline.test.ts › is fetched when asked and kept through a trim to a budget of nothing, outside the budget`, `› stops at the first the disk has no room for, keeps what it holds and says why the rest are not held`, `› resumes an attachment whose fetch stopped part way, and a trim keeps the part held`.

### `device/attachment-fetch-answer`

When a device has fetched its attachments, a device MUST answer how many it fetched, their bytes, and the attachments as its state report gives them (`device/attachment-reported`).

**Tests:** `device/attachments-offline.test.ts › is fetched when asked and kept through a trim to a budget of nothing, outside the budget`, `› stops at the first the disk has no room for, keeps what it holds and says why the rest are not held`.

### `device/attachment-fetch-no-room`

If the volume that holds the file cache has no room for the bytes of an attachment (`device/attachment-kept`) a fetch of attachments asks for, then a device MUST fetch no more attachments in that fetch and keep the bytes it fetched.

**Reason:** the attachments still to fetch are larger, so none would fit.

**Tests:** `device/attachments-offline.test.ts › stops at the first the disk has no room for, keeps what it holds and says why the rest are not held`.

### `device/attachment-fetch-no-room-keeps`

If a device refuses `no_room` a fetch of an attachment's bytes (`device/attachment-kept`), then a device MUST keep the partial file an earlier fetch of those bytes left.

**Reason:** the bytes held are part of a file the device keeps, and a later fetch with room resumes from them.

**Tests:** `device/attachments-offline.test.ts › keeps the part of an attachment it has no room to finish, and resumes it once there is room`.

### `device/attachment-fetch-unreachable`

If the server cannot be reached, or answers that it cannot serve, during a fetch of attachments (`device/attachment-kept`), then a device MUST fetch no more attachments in that fetch.

**Tests:** `device/attachments-offline.test.ts › goes on past bytes the server holds none of, and stops once the server cannot be reached`.

### `device/attachment-fetch-absent`

If the server holds none of the bytes of one attachment (`device/attachment-kept`) during a fetch of attachments, then a device MUST go on to fetch the next.

**Tests:** `device/attachments-offline.test.ts › goes on past bytes the server holds none of, and stops once the server cannot be reached`.

### `device/attachment-fetch-rate-waited`

If the server answers an ask of a fetch of attachments (`device/attachment-kept`) that it is rate limited, with a `Retry-After` of 60 seconds or less, then a device MUST wait that long and ask for the same attachment again, at most three times in one fetch.

**Reason:** a short limit passes while the fetch waits, and a fetch that stopped at it would leave attachments behind for no lasting cause.

**Tests:** `device/attachments-offline.test.ts › waits out a rate limit of a minute or less, and stops at a longer one`.

### `device/attachment-fetch-rate-stops`

If the server answers an ask of a fetch of attachments (`device/attachment-kept`) that it is rate limited and the device does not wait (`device/attachment-fetch-rate-waited`), then a device MUST fetch no more attachments in that fetch and report each one it did not fetch as not held because of the rate limit.

**Reason:** every later ask meets the same limit.

**Tests:** `device/attachments-offline.test.ts › waits out a rate limit of a minute or less, and stops at a longer one`.

### `device/attachment-fetch-failed-goes-on`

If the bytes of one attachment (`device/attachment-kept`) cannot be fetched or read during a fetch of attachments, for a cause other than the volume's room, the server's reach or a rate limit, then a device MUST report it as failed and go on to fetch the next.

**Reason:** one bad file must not keep the rest of an item's files off the device.

**Tests:** `device/attachments-offline.test.ts › goes on past a held file it cannot read`.

### `device/attachment-queued-upload`

While a queued upload names the bytes of an attachment (`device/attachment-kept`), a device MUST count the attachment as held and send no request for its bytes when it fetches its attachments.

**Tests:** `device/attachments-offline.test.ts › fetches nothing for a queued upload that is an attachment, which stays`.

### `device/attachment-reported`

A device MUST report in its state report how many attachments (`device/attachment-kept`) the file cache holds whole and their bytes, counted once for files that share them, the bytes of their partial files, and how many it does not hold and their stated bytes, by why each is not held: not fetched yet, no room, the server unreachable, a rate limit the server set, absent on the server, failed, or not in the copy.

**Reason:** an app tells the person which files are on the device, and why the others are not, from this report.

**Tests:** `device/attachments-offline.test.ts › is fetched when asked and kept through a trim to a budget of nothing, outside the budget`, `› stops at the first the disk has no room for, keeps what it holds and says why the rest are not held`, `› goes on past bytes the server holds none of, and stops once the server cannot be reached`, `› waits out a rate limit of a minute or less, and stops at a longer one`.

### `device/attachment-miss-kept`

When a fetch of an attachment's bytes (`device/attachment-kept`) fails, whether a read or a fetch of attachments asked for them, a device MUST report why the attachment is not held until its bytes arrive or it stops being an attachment.

**Reason:** a read that met a missing file brings the same news as a fetch of attachments that met it, and the report would otherwise say the file was never fetched.

**Tests:** `device/attachments-offline.test.ts › write down why one is not held whatever fetch missed it, until its bytes arrive`.

### `device/attachment-not-in-copy`

While the copy holds an `attached-to` edge to an item it holds, and does not hold the edge's from item, a device MUST report that from item in its state report as an attachment not held because it is not in the copy, with no stated bytes.

**Reason:** the slice names the edge type whole but not the file's type, so the device cannot fetch the file, and a count that left it out would say every file is on the device.

**Tests:** `device/attachments-offline.test.ts › counts an edge held whole whose file the slice does not hold as not in the copy`.

### `device/attachment-hydrating`

While a hydration has started and none has completed since, a device MUST report its attachments as unknown.

**Reason:** the items that make a file an attachment may not have arrived yet.

**Tests:** `device/attachments-offline.test.ts › are unknown from the start of a hydration until one completes, while a trim keeps their bytes and takes the rest`.

## The contract a device names

### `device/contract-sent`

When a device sends a request to a server other than a read of the root or of `/health`, a device MUST name in `X-Marfa-Contract` the contract it was built for.

**Reason:** the server refuses a request that names another contract before it acts (`instance/contract-request-other`), so a device on a contract the server has left changes nothing there.

**Tests:** `device/contract.test.ts › reads every door on its own contract, so the refusal above is the contract's`, `› names its contract on every request but a read of the root, a write, a read and a stream among them`.

### `device/contract-not-sent-to-root`

When a device reads the root or `/health` of a server, a device MUST NOT name `X-Marfa-Contract`.

**Reason:** the root says which contract a server speaks, and the server refuses a request that names another contract, so a device that named its own there could not learn what a server on another contract speaks (`cli/status-other-contract`).

**Tests:** `device/contract.test.ts › reads every door on its own contract, so the refusal above is the contract's`, `› names its contract on every request but a read of the root, a write, a read and a stream among them`.

### `device/answer-added-members`

When a server's answer carries a member a device does not know, a device MUST read the answer as it reads one without the member.

**Reason:** a server on the contract a device was built for may add to what it answers, and never changes or removes what a device reads.

**Tests:** `device/contract.test.ts › lists items from a page and an item that carry a member the CLI does not know, as it lists them without`, `› reads the root of a server that names a member and a feature it does not know`, `› applies an item event that carries a member it does not know, and skips an event of a type it does not know`.

### `device/event-type-unknown`

When an event stream carries an event of a type a device does not know, a device MUST skip the event and take the cursor past it.

**Tests:** `device/contract.test.ts › applies an item event that carries a member it does not know, and skips an event of a type it does not know`.

## The working copy's contract

The contract version a device speaks is the one in the document its core is built from.

### `device/contract-mismatch`

If an answer that a hydration, a catch-up, a held stream, a drain or a blob's link reads names another contract, then a device MUST refuse it `contract_mismatch`.

**Reason:** a copy that read a body shaped for another contract would hold items it misread with nothing to say so.

**Tests:** `device/contract.test.ts › refuses a hydration from a server on another contract, holding nothing`, `› refuses a catch-up from a server on another contract`, `› ends a held stream on another contract rather than asking again`, `› ends a drain on an answer from another contract, and sends the write again under its key`, `› refuses a blob's link from a server on another contract`, `› refuses a catch-up whose catalog is on another contract, before opening its stream`, `device/contract.test.ts › refuses a content response on another contract from a bound folder push`.

### `device/contract-unnamed-success`

If a success a device reads names no contract, then a device MUST refuse it `contract_mismatch`.

**Tests:** `device/contract.test.ts › refuses a success the working copy is given that names no contract`.

### `device/contract-refusal-held`

If a refusal a device reads names another contract, then a device MUST refuse it `contract_mismatch` without reading its envelope.

**Tests:** `device/contract.test.ts › refuses an event stream's refusal on another contract rather than reading its envelope`.

### `device/contract-mismatch-applies-nothing`

When a device refuses an answer `contract_mismatch`, a device MUST apply nothing the answer carried.

**Tests:** `device/contract.test.ts › refuses a hydration from a server on another contract, holding nothing`, `› refuses a catch-up from a server on another contract`, `› applies nothing from a page on another contract, after a head read and a catalog on its own`, `device/contract.test.ts › rejects a health receipt on another contract without stopping content or learning its sequence floor`.

### `device/contract-catalog-first`

If a catch-up's catalog answers on another contract, then a device MUST NOT open the catch-up's stream.

**Tests:** `device/contract.test.ts › refuses a catch-up whose catalog is on another contract, before opening its stream`.

### `device/contract-follow-ends`

If a held stream's answer names another contract, then a device MUST end the stream rather than ask for it again.

**Tests:** `device/contract.test.ts › ends a held stream on another contract rather than asking again`.

### `device/contract-link-not-followed`

If a blob's link answers on another contract, then a device MUST NOT follow a link.

**Tests:** `device/contract.test.ts › refuses a blob's link from a server on another contract`.

### `device/contract-headers`

When an answer names another contract, a device MUST refuse it on its headers without waiting for its body.

**Reason:** a body that never ends would otherwise hold the refusal back.

**Tests:** `device/contract.test.ts › refuses a catalog on another contract on its headers, without waiting on its body`, `› refuses a write's answer on another contract on its headers, without waiting on its body`, `› refuses a blob's link on another contract on its headers, without waiting on its body`.

### `device/contract-exact`

If an answer names a contract that only begins with the one the device speaks, then a device MUST refuse it `contract_mismatch`.

**Tests:** `device/contract.test.ts › refuses a contract that only begins with the one it speaks`.

### `device/contract-twice`

If an answer names its contract on two header lines that differ, then a device MUST refuse it `contract_mismatch`.

**Tests:** `device/contract.test.ts › refuses an answer the working copy is given that names its contract twice, differently`.

### `device/contract-refusal-names`

When a device refuses an answer `contract_mismatch`, a device MUST name the server it asked, the contract it speaks, the answer's status, and the contract the answer named where it named one.

**Tests:** `device/contract.test.ts › refuses a hydration from a server on another contract, holding nothing`, `› says a read refused on another contract sent no write, naming the server and the status, with exit 1`, `› refuses a success the working copy is given that names no contract`.

### `device/contract-read-no-write`

When a device refuses the answer to a read `contract_mismatch`, a device MUST NOT say that a write may have taken effect.

**Tests:** `device/contract.test.ts › says a read refused on another contract sent no write, naming the server and the status, with exit 1`.

### `device/contract-write-unsettled`

If a write's answer names another contract and is not the server's own `412 contract_mismatch`, then a device MUST say in its refusal that the write may have taken effect.

**Tests:** `device/contract.test.ts › ends a drain on an answer from another contract, and sends the write again under its key`, `› ends the pass at the first answer on another contract, sending nothing after it`.

### `device/contract-write-declined`

If the answer to a write is the server's own `412 contract_mismatch`, then a device MUST say in its refusal that the server refused this attempt before it acted.

**Reason:** the server judges the contract before it acts on a request, so an attempt it refused for its contract changed nothing.

**Tests:** `device/contract.test.ts › says a write the server refused 412 contract_mismatch was refused before it acted, leaving it unsent for the next drain`.

### `device/contract-write-declined-not-sent`

If the answer to a write is the server's own `412 contract_mismatch`, then a device MUST NOT say in its refusal that the write may have taken effect.

**Tests:** `device/contract.test.ts › says a write the server refused 412 contract_mismatch was refused before it acted, leaving it unsent for the next drain`, `› says the outcome of an earlier attempt stays unknown when the server refuses a write sent before 412 contract_mismatch`.

### `device/contract-write-declined-unsent`

When the server refuses a write's first attempt with `412 contract_mismatch`, a device MUST leave the write as a first attempt.

**Reason:** the write was not acted on, so the next refusal or answer is of a first attempt too, with no earlier attempt whose outcome is unknown.

**Tests:** `device/contract.test.ts › says a write the server refused 412 contract_mismatch was refused before it acted, leaving it unsent for the next drain`.

### `device/contract-write-declined-earlier`

If the server refuses a write sent before with `412 contract_mismatch`, then a device MUST say in its refusal that the outcome of an earlier attempt of the write stays unknown.

**Reason:** an attempt whose answer the device never read may have taken effect, and this refusal says nothing of it.

**Tests:** `device/contract.test.ts › says the outcome of an earlier attempt stays unknown when the server refuses a write sent before 412 contract_mismatch`.

### `device/contract-write-resent`

If a write's answer names another contract, then a device MUST leave the write with no verdict and send it again on a later drain under the same idempotency key.

**Reason:** the answer was not read, so only the server's retained answer to the same key can settle the write.

**Tests:** `device/contract.test.ts › ends a drain on an answer from another contract, and sends the write again under its key`.

### `device/contract-drain-ends`

If a write's answer names another contract, then a device MUST end the drain's pass with nothing sent after that write.

**Tests:** `device/contract.test.ts › ends the pass at the first answer on another contract, sending nothing after it`.

### `device/contract-read-back`

If the read a refused write is reconciled against answers on another contract, then a device MUST end the pass and keep the refusal the server gave.

**Tests:** `device/contract.test.ts › ends the pass when the read a refusal is reconciled against answers on another contract`.

### `device/contract-landed-read`

If the read of the item a create landed on answers on another contract, then a device MUST end the pass keeping the create's verdict.

**Tests:** `device/contract.test.ts › ends the pass when the read of the item a create landed on answers on another contract`.

### `device/owed-read-no-resend`

When a device reads again the item a create it holds a verdict for landed on, a device MUST NOT send the create again.

**Tests:** `device/contract.test.ts › ends the pass when the read of the item a create landed on answers on another contract`.

### `device/redirect-not-followed`

If an answer a hydration or a drain reads is a `3xx`, whatever contract it names, then a device MUST refuse it `redirect`, naming the server, the status and the destination where one was named, without following it.

**Tests:** `device/contract.test.ts › refuses a redirect a hydration is answered with, naming %s contract, without following it`, `device/cli-outcomes.test.ts › preserves a redirected queued write without following %s`.

### `device/redirect-queue-kept`

If a drain's write is answered with a `3xx`, then a device MUST end the pass with the queue as it was, counting no refusal and keeping the write's request and idempotency key.

**Tests:** `device/cli-outcomes.test.ts › preserves a redirected queued write without following %s`.

### `device/unnamed-environmental`

If a refusal names no contract, then a device MUST report it `unnamed_answer`, naming its status, whatever the status is.

**Reason:** the server names its contract on every answer to a request it reads, so a refusal naming none is from something in front of it, or from a server with no room for the connection.

**Tests:** `device/contract.test.ts › hands the working copy a refusal that names no contract, as a proxy's would`, `› takes a refusal naming no contract on any read as the network's, never as the server's word`.

### `device/unnamed-not-server-word`

If a refusal names no contract, then a device MUST NOT take it as the server's word, so a `401` stops nothing and a `404` says no item or bytes are gone.

**Tests:** `device/contract.test.ts › takes a refusal naming no contract on any read as the network's, never as the server's word`, `› keeps an item a 404 naming no contract says is gone, since a proxy's says nothing of the server's items`, `› reads a blob as absent only on the server's own 404, never on a proxy's`, `› takes a refusal that names no contract as the network's, ending the pass uncounted`.

### `device/unnamed-drain-uncounted`

If a drain meets a refusal that names no contract, then a device MUST end the pass with every write it had not answered still queued, given no verdict and counted against nothing.

**Tests:** `device/contract.test.ts › takes a refusal that names no contract as the network's, ending the pass uncounted`.

## The oldest server a device works with

A device works with servers from one release on. The oldest is a constant in the core, and a change that makes the core depend on a server change raises it. The oldest is release 0.0.160, the first that fingerprints each event (`events/fingerprint-frame`) and says whether it compared the fingerprint a device names when it resumes (`events/resume-checked`); a server older than that cannot say whether the event at a copy's cursor is the one the copy took, so a device would end every hydration and catch-up of it `stream_incomplete`. Release 0.0.130 and later also ship version fingerprints (`versions/fingerprint-item`), the conflicted copy a client asks for (`versions/copy-asked`) and row writes by version (`tables/rows-write-version`), which a device needs to put back or keep beside the server's what a restore lost. The release a server runs is the `version` its root answers (`instance/root-version`).

### `device/server-too-old`

If the root of a server names a release older than the oldest a device works with, 0.0.160, the first that checks a resume against an event fingerprint, then a device MUST refuse a hydration, a catch-up or a drain of that server `server_too_old`.

**Reason:** a server that old answers the copy's requests in shapes the device does not read, so a copy would fail partway with an error that names nothing the owner can fix.

**Tests:** `device/oldest-server.test.ts › refuses a hydration at the root, holding nothing and sending nothing else`, `› refuses a catch-up at the root, leaving the cursor where it was`, `› refuses a drain at the root, leaving the write queued and unsent`, `device/oldest-server.test.ts › names in the contract the oldest release the core holds`.

### `device/server-too-old-sends-nothing`

When a device refuses a server `server_too_old`, a device MUST send the server no request other than the read of its root.

**Tests:** `device/oldest-server.test.ts › refuses a hydration at the root, holding nothing and sending nothing else`, `› refuses a catch-up at the root, leaving the cursor where it was`, `› refuses a drain at the root, leaving the write queued and unsent`.

### `device/server-too-old-keeps-copy`

When a device refuses a server `server_too_old`, a device MUST leave the working copy, its event cursor and its queued writes as they were.

**Tests:** `device/oldest-server.test.ts › refuses a hydration at the root, holding nothing and sending nothing else`, `› refuses a catch-up at the root, leaving the cursor where it was`, `› refuses a drain at the root, leaving the write queued and unsent`.

### `device/server-too-old-names`

When a device refuses a server `server_too_old`, a device MUST name the release the server runs and the oldest release the device works with.

**Tests:** `device/oldest-server.test.ts › refuses a hydration at the root, holding nothing and sending nothing else`, `› refuses a catch-up at the root, leaving the cursor where it was`, `› refuses a drain at the root, leaving the write queued and unsent`.

### `device/server-release-allowed`

If the root of a server names the oldest release a device works with or a later one, then a device MUST NOT refuse the server `server_too_old`.

**Reason:** a newer server is covered by the rules that make a device ignore what it does not know (`device/answer-added-members`).

**Tests:** `device/oldest-server.test.ts › is hydrated from, whether the release is the oldest, newer or unjudged`.

### `device/server-release-unjudged`

If the root of a server names no release, a release that is not three whole numbers separated by dots, or the release `0.0.0` of a build that was never stamped, then a device MUST NOT refuse the server `server_too_old`.

**Reason:** a release that cannot be read, and the placeholder of a development build, say nothing of what the server does.

**Tests:** `device/oldest-server.test.ts › is hydrated from, whether the release is the oldest, newer or unjudged`, `› is hydrated from, though its root names no release`.

## Held open

A held stream is a catch-up that does not end at the head. It takes each event by the rules a catch-up takes it by.

### `device/follow-applies`

While a device holds a stream open, a device MUST apply each event as it arrives, under the rules a catch-up applies it by.

**Reason:** a device that learned of a change only when a caller asked would show an item open on a screen as it was when the person last asked.

**Tests:** `device/catch-up.test.ts › applies each event on a held stream as it arrives, and resumes from its cursor when the stream drops`, `› applies an event on a held stream beneath a write it has not had answered`, `› applies an edge event on a held stream beneath an edge edit it has not had answered`, `› applies nothing on a held stream from outside its slice`, `› keeps an item that moves between its tiers on a held stream`.

### `device/follow-tells`

While a device holds a stream open, a device MUST tell its caller of each event that changed the copy, with the item or the edge it was about and the cursor it left, while the stream is still held.

**Tests:** `device/catch-up.test.ts › applies each event on a held stream as it arrives, and resumes from its cursor when the stream drops`, `› applies nothing on a held stream from outside its slice`, `› names the edge a held stream's change was about`.

### `device/follow-untold`

While a device holds a stream open, a device MUST NOT tell its caller of an event that did not change the copy.

**Tests:** `device/catch-up.test.ts › applies each event on a held stream as it arrives, and resumes from its cursor when the stream drops`.

### `device/follow-reopens`

If a held stream ends, drops or is called incomplete by the server, then a device MUST open it again from the cursor it holds, or from the event before the last one it took where `device/fingerprint-missing-resumes-before-last` holds.

**Reason:** a stream opened again from the cursor loses nothing between the two, and applies nothing twice because the event it carries again is not applied (`device/stream-again-not-applied`).

**Tests:** `device/catch-up.test.ts › applies each event on a held stream as it arrives, and resumes from its cursor when the stream drops`, `› opens a held stream again from its cursor when the server calls it incomplete`.

### `device/follow-backoff`

If every held stream ends at once, then a device MUST ask for the next after a wait that grows each time.

**Tests:** `device/catch-up.test.ts › asks again at a falling rate when every stream ends at once, and ends on an answer no retry changes`.

### `device/follow-backoff-cap`

While a device waits to ask for a held stream again, a device MUST NOT wait more than thirty seconds unless the server names a longer wait.

**Tests:** `device/binding-follow.test.ts › doubles the wait before it asks for a held stream again up to thirty seconds, and waits no longer unless the server names a longer wait`.

### `device/follow-server-failing`

If the server answers a held stream with a failure that clears on its own, then a device MUST ask again after its wait.

**Tests:** `device/catch-up.test.ts › asks again at a falling rate when every stream ends at once, and ends on an answer no retry changes`, `› tells a held stream's caller once that the server cannot be reached, and once that it can again`.

### `device/follow-ends-unretryable`

If the server answers a held stream with a refusal no retry changes, then a device MUST end the stream with that refusal.

**Tests:** `device/catch-up.test.ts › asks again at a falling rate when every stream ends at once, and ends on an answer no retry changes`.

### `device/follow-store-busy-again`

If a held stream's write to the store fails because another program committed to the store after the write's transaction first read it, then a device MUST roll that transaction back and make it again from its first read.

**Reason:** SQLite refuses a write on a snapshot that another commit has passed (its busy-snapshot error, extended code 517), and no wait clears it: only a transaction that reads again can write.

**Tests:** `device/store-busy-live.test.ts › makes a held stream's write again from fresh reads when another program wrote to the store after it read, and goes on following`, `› makes a fill's page write again from its reads when another program wrote to the store as the device held the page, and holds every row once`.

### `device/follow-store-busy-ends`

If another program's writes to the store refuse a held stream's write at each of a bounded number of attempts, then a device MUST end the stream `store_busy`.

**Tests:** `device/store-busy-live.test.ts › ends a held stream store_busy when another program writes to the store at every attempt`.

### `device/follow-catalog-reopen`

When a held stream meets an event the catalog cannot answer for, a device MUST open the stream again at once from its cursor, or from the event before the last one it took where `device/fingerprint-missing-resumes-before-last` holds, reading the catalogs first, rather than apply the event.

**Tests:** `device/catch-up.test.ts › holds an item whose type was registered after the stream opened, in the slice through its parent`.

### `device/follow-catalog-once`

While held streams follow one another because of the catalog, a device MUST open them again at most once for each type or property an event names.

**Reason:** a type the server will not describe, or an image under a property declared as text, would otherwise cost one stream for every event naming it.

**Tests:** `device/catch-up.test.ts › reads the catalog once for a type the server will not describe, not once for each event naming it`, `› reads the catalog once a stream for an image under a property declared as text, and holds it as text`.

### `device/follow-forgets`

When a held stream ends for a reason other than the catalog, a device MUST read the catalogs again for a type or property the next stream's events name.

**Reason:** a type may have made a property its thumbnail since.

**Tests:** `device/working-copy.test.ts › keeps a thumbnail out of its index when its property was read again for before its type declared it`.

### `device/follow-stop`

When a held stream is told to stop, a device MUST end it at once, even while a stream is still being asked for.

**Tests:** `device/catch-up.test.ts › ends a follow at once when stopped while its stream is still being asked for`.

### `device/follow-unreachable`

If a held stream cannot be had for a reason that clears on its own, then a device MUST tell its caller `server.unreachable` once, with why and naming no item and no edge, however many attempts follow.

**Reason:** an app told nothing would show offline and online alike.

**Tests:** `device/catch-up.test.ts › tells a held stream's caller once that the server cannot be reached, and once that it can again`.

### `device/follow-reachable`

When a held stream is had again after the device told `server.unreachable` under `device/follow-unreachable`, a device MUST tell its caller `server.reachable` once.

**Tests:** `device/catch-up.test.ts › tells a held stream's caller once that the server cannot be reached, and once that it can again`.

### `device/follow-take-unreachable`

If a held stream sends an event that a device cannot apply for a reason that clears on its own, such as a read of an item the event brings into the copy failing, other than a read `device/table-read-failed` covers, then a device MUST tell its caller `server.unreachable` once, with why and naming no item and no edge, however many attempts follow.

**Reason:** the stream opens each time, so an app told nothing would show a copy that has stopped moving as current.

**Tests:** `device/catch-up.test.ts › tells a held stream's caller once that the server cannot be reached while an event cannot be applied, and once that it can when the event is applied`.

### `device/follow-take-reachable`

When a device applies an event after telling `server.unreachable` under `device/follow-take-unreachable`, a device MUST tell its caller `server.reachable` once, before the change the event made.

**Reason:** each stream opened to try the event again is had, and telling `server.reachable` for it would tell the caller the server came back each time it failed.

**Tests:** `device/catch-up.test.ts › tells a held stream's caller once that the server cannot be reached while an event cannot be applied, and once that it can when the event is applied`.

### `device/follow-at-once-silent`

When a held stream is had at once, a device MUST tell its caller neither `server.unreachable` nor `server.reachable`.

**Tests:** `device/catch-up.test.ts › applies an event on a held stream beneath a write it has not had answered`.

### `device/follow-told-reachable`

When a held stream first takes an event or reaches its live marker, and its caller says it was last told `server.unreachable` by an earlier held stream, a device MUST tell the caller `server.reachable` once, before the change the event made.

**Reason:** a caller restarts its follow around a catch-up, a hydration or a new key, and a new follow that said nothing would leave it believing the server still gone. A stream had is not enough: the caller may have been told for an event the device still cannot take (`device/follow-take-unreachable`), and a follow restarted then would tell it the server came back and was lost again.

**Tests:** `device/binding-follow.test.ts › tells its caller the server is reachable when its first stream goes live, where the caller was last told it was not`, `› tells a caller last told the server was unreachable nothing while an event cannot be applied, and that the server is reachable once it is`.

### `device/follow-told-not-again`

If a held stream cannot be had for a reason that clears on its own, and its caller says it was last told `server.unreachable` by an earlier held stream, then a device MUST NOT tell the caller `server.unreachable` again.

**Tests:** `device/binding-follow.test.ts › does not tell its caller the server is unreachable again where it was last told so, and tells it the server is reachable when a stream goes live`.

### `device/follow-change-kinds`

Where an app follows through a binding, a device MUST tell it `catalog.changed`, `server.unreachable`, `server.reachable`, `queue.drained` and `queue.not_drained` each as a change of its own kind, apart from the events the stream applied.

**Reason:** an app that told them from events by name would take an event of that name for one of them, and would miss one renamed.

**Tests:** `device/binding-follow.test.ts › tells that the catalog changed, that the server was lost and is back, and what a drain did or failed to do, each as a change of its own kind apart from the events the stream applied`.

### `device/follow-table-filled`

When a follow leaves a table it holds whole, or finds it past the cap, a device MUST tell its caller `table.filled` once, naming the item and the table, as a change of its own kind.

**Reason:** a follow fills a table with no event to say so, so an app that reads the table from the server while it fills would never learn that the copy now holds it, or that it has passed the cap.

**Tests:** `device/tables-live.test.ts › fills a table held while a follow holds the stream, with no event to wake the follow, and tells the follow's caller it filled it`.

### `device/follow-drains-reachable`

Where an app or the CLI follows a working copy, when a device tells its caller `server.reachable` while the queue holds work a drain would do, such as a write to send or a read-back owed, a device MUST drain the queue once.

**Reason:** an app told only that the server is back would have to drain the queue itself, and one that did not would leave what its person saved unsent. A folder's watch drains in its own pass, which keeps the folder's records, so its stream drains nothing.

**Tests:** `device/catch-up.test.ts › sends what waited once its server is back, and tells what the drain did`.

### `device/follow-drain-told`

When a drain that a held stream started ends other than because the held stream ended, a device MUST tell its caller `queue.drained` with the drain's report, or `queue.not_drained` with the error the drain ended with, naming no item and no edge.

**Reason:** a held stream that ends, by its caller's stop or by an error, ends its drain before the next write, and the caller is told how the held stream ended instead.

**Tests:** `device/catch-up.test.ts › sends what waited once its server is back, and tells what the drain did`, `› tries a refused credential once each time its server is back, and says why it sent nothing`, `› tells the error a drain it started ended with`.

### `device/follow-drain-quiet`

When a device tells its caller `server.reachable` while the queue holds no work a drain would do, a device MUST tell the caller neither `queue.drained` nor `queue.not_drained`.

**Tests:** `device/catch-up.test.ts › tells a held stream's caller once that the server cannot be reached, and once that it can again`.

### `device/follow-drain-only-back`

While a held stream has not told its caller `server.reachable`, a device MUST NOT drain the queue for it.

**Reason:** a server never lost had every write the caller drained, and draining on a timer would send what the caller chose to hold.

**Tests:** `device/catch-up.test.ts › drains nothing for a held stream whose server was never lost`.

### `device/follow-drain-once`

While a held stream's server stays reachable, a device MUST NOT drain the queue for it again, whatever the drain answered.

**Reason:** a drain refused for its credential or its copy would be refused again at once, and a loop would ask the server without end.

**Tests:** `device/catch-up.test.ts › tries a refused credential once each time its server is back, and says why it sent nothing`.

### `device/follow-drain-again`

When a device tells its caller `server.reachable` while the drain it started for an earlier `server.reachable` is under way, a device MUST drain the queue once more after that drain ends, where work a drain would do remains.

**Reason:** the server may have been lost again while that drain sent, leaving writes it could not deliver.

**Tests:** `device/catch-up.test.ts › drains once more when its server is back again while its drain is under way`.

### `device/follow-drain-one`

If a drain the caller started is under way when a device tells its caller `server.reachable`, then a device MUST start the held stream's drain only after that drain ends, and only where work a drain would do remains.

**Reason:** the drain under way may already send what the held stream's would have, or end before it, and a write sent once is not sent again.

**Tests:** `device/binding-follow.test.ts › starts the held stream's drain only after the drain its caller started has ended, and drains nothing where that drain left no work`, `› drains what the caller's drain left once it has ended, each write sent once`.

### `device/follow-waits-hydration`

If a caller follows a working copy that reports its hydration `never` (`device/report-never`) or `in_progress` (`device/report-in-progress`), or `stale` (`device/report-stale`) with a refill started and not completed, then a device MUST wait, sending nothing, until a hydration completes, the copy reports its hydration `expired` (`device/report-expired`), or the caller stops the follow.

**Reason:** an app opens its follow when it starts, before it knows whether its copy was ever hydrated, and a refusal would have it catch an error for a normal state and start the follow again after the hydration.

**Tests:** `device/catch-up.test.ts › waits for a first hydration rather than refusing a follow on a copy that has never had one, sending nothing`, `› waits for a hydration rather than refusing a follow on a copy whose hydration was interrupted, sending nothing`, `device/refill.test.ts › refuses a follow before a refill begins, and waits out one broken off, sending nothing`.

### `device/follow-expired-refused`

If a caller follows a working copy that reports its hydration `expired` (`device/report-expired`), or `stale` (`device/report-stale`) with no refill started, then a device MUST end the follow `copy_expired` at once, sending nothing and leaving the copy as it was.

**Reason:** an expired copy is current again only after a hydration its caller asks for (`device/expire-aged-cursor`), which a follow waiting without a word would never prompt.

**Tests:** `device/catch-up.test.ts › ends a follow at once on a copy whose first hydration expired, leaving the copy as it was`, `device/refill.test.ts › refuses a follow before a refill begins, and waits out one broken off, sending nothing`.

### `device/follow-expired-waiting`

When the copy a follow waits on comes to report its hydration `expired` (`device/report-expired`), a device MUST end the follow `copy_expired` at once, sending nothing and leaving the copy as it was.

**Reason:** the hydration the follow waited for ended in a state only another hydration, which its caller asks for, can mend (`device/follow-expired-refused`).

**Tests:** `device/binding-follow.test.ts › ends a follow copy_expired at once, sending nothing, when the hydration it waits for expires the copy`.

### `device/follow-after-hydration`

When a hydration completes while a follow waits for it, a device MUST open the follow's stream from the cursor the hydration stored.

**Tests:** `device/binding-follow.test.ts › opens the stream of a follow that waited for a hydration from the cursor the hydration stored, sending nothing before`.

### `device/event-id-number`

If a catch-up's or a held stream's stream names an event id that is not a number, then a device MUST end it `decoding` and keep the cursor it had.

**Reason:** a cursor no start can resume from would leave the copy stuck.

**Tests:** `device/catch-up.test.ts › refuses an event id that is not a number, keeping the cursor it had`, `› ends a follow on an event id that is not a number, keeping its cursor`.

### `device/event-no-data`

When a catch-up's stream sends a frame that names an id and an event and carries no data, a device MUST NOT apply the id or the event the frame names, to that frame or to the frame after it.

**Tests:** `device/catch-up.test.ts › takes a frame that names an id and carries no data as no event`.

### `device/event-cut-short`

When a catch-up's or a held stream's stream ends part way through an event, a device MUST NOT take the event as sent.

**Reason:** a connection closed between two bytes, as a proxy can close it, has not said the rest. A catch-up then ends `stream_incomplete` (`device/catch-up-incomplete`) and a held stream is opened again from the cursor it holds (`device/follow-reopens`), so the next stream sends the event whole. Taken as an event, the part can end the run `decoding` on a connection that only dropped.

**Tests:** `device/catch-up.test.ts › takes an event the stream ended in as not sent, keeping the cursor it had`, `› opens a held stream again, rather than ending, when the stream ended part way through an event`.

### `device/event-line-bound`

If a catch-up's stream sends a line of more than 67,108,864 bytes (64 MiB), its line ending included, then a device MUST end the catch-up `decoding` and keep the cursor it had.

**Reason:** no event the server sends comes near the bound, and holding a line without one would take memory without end.

**Tests:** `device/catch-up.test.ts › refuses a line longer than 64 MiB, keeping the cursor it had`.

## Watched

A watch is the one source a working copy has for its listeners, an app's streams among them: a held stream for a copy with a server, and the store's data version for a store opened to read. However many listeners it has, it runs once. The command line runs one listener.

### `device/watch-tells`

While a device holds a watch of a working copy that has a server, a device MUST tell each listener each change a held stream tells its caller (`device/follow-tells`), in the order the stream produced them.

**Tests:** `device/watch.test.ts › tells each event a held stream applied, in order, as a follow does`.

### `device/watch-one-stream`

While a working copy has listeners watching it, a device MUST hold one stream for all of them.

**Reason:** a stream for each listener would move the one cursor once for each, and ask the server for as many streams.

**Tests:** `device/binding-watch.test.ts › holds one stream for every listener, and tells each of them each change in the order the stream carried it`.

### `device/watch-from-join`

When a listener joins a watch, a device MUST tell it each change made after it joined and none made before.

**Tests:** `device/binding-watch.test.ts › tells a listener each change made after it joined and none made before`.

### `device/watch-join-outage`

When a listener joins a watch while the server is unreachable, a device MUST tell it `server.unreachable`, with why, before any later change.

**Tests:** `device/binding-watch.test.ts › tells a listener that joins while the server is unreachable so, with why, before any later change`.

### `device/watch-join-reachable`

When a listener joins a watch whose stream is held, and its caller says it was last told `server.unreachable`, a device MUST tell it `server.reachable`.

**Reason:** a caller that restarts its watch around a new key would leave its listener showing an outage that is over.

**Tests:** `device/binding-watch.test.ts › tells a listener that joins a held stream, and says it was last told the server was unreachable, that the server is reachable`.

### `device/watch-join-failed`

When a listener joins a watch that failed, a device MUST tell it `watch.failed`, with the error, before any later change.

**Tests:** `device/binding-watch.test.ts › tells a listener that joins a watch that failed so, with the error, before any later change`.

### `device/watch-reach-once`

While a device holds a watch, a device MUST tell each listener `server.unreachable` once for each loss of the server and `server.reachable` once for each return.

**Tests:** `device/watch.test.ts › tells once that the server cannot be reached, and once that it can again`.

### `device/watch-answer-clears`

If a watch's stream ends on the server's own answer while a listener was last told `server.unreachable`, then a device MUST tell that listener `server.reachable` before it tells that the watch failed.

**Reason:** a listener left showing the server unreachable once it has answered would show an outage that is over.

**Tests:** `device/watch.test.ts › tells the server is reachable when the stream ends on the server's own answer, then that it failed`.

### `device/watch-recovery-clears`

When a hydration or a catch-up succeeds on a working copy whose watch has a listener last told `server.unreachable`, a device MUST tell that listener `server.reachable`.

**Tests:** `device/binding-watch-calls.test.ts › tells a listener that was last told the server was unreachable that it is reachable when %s succeeds`.

### `device/watch-drain-clears`

When a drain a caller started answers a write on a working copy whose watch has a listener last told `server.unreachable`, a device MUST tell that listener `server.reachable`.

**Tests:** `device/binding-watch-calls.test.ts › tells a listener that was last told the server was unreachable that it is reachable when a drain answers a write, and not when it answers none`.

### `device/watch-failed-told`

If a watch's stream ends on an error, then a device MUST tell each listener `watch.failed` once, with the error and naming no item and no edge.

**Tests:** `device/watch.test.ts › tells the server is reachable when the stream ends on the server's own answer, then that it failed`.

### `device/watch-failed-holds`

While a watch has failed, a device MUST NOT hold a stream for it until a hydration or a catch-up has ended.

**Tests:** `device/binding-watch-calls.test.ts › holds no stream for a failed watch until a catch-up has ended, and holds one then`.

### `device/watch-takeover`

When a hydration or a catch-up is called on a working copy that has a watch, a device MUST take the stream from the watch for the call, without its caller stopping the watch.

**Reason:** an app that had to stop its watch around each hydration would carry the state machine that does so.

**Tests:** `device/binding-watch-calls.test.ts › takes the stream from the watch for %s without its caller stopping the watch, and holds it again from the cursor the call left`.

### `device/watch-takeover-listeners`

While a hydration or a catch-up holds the stream of a watch, a device MUST NOT end a listener of the watch.

**Tests:** `device/binding-watch-calls.test.ts › takes the stream from the watch for %s without its caller stopping the watch, and holds it again from the cursor the call left`.

### `device/watch-takeover-returns`

When a hydration or a catch-up that took the stream from a watch ends, however it ends, a device MUST hold the watch's stream again from the cursor the call left, or from the event before the last one it took where `device/fingerprint-missing-resumes-before-last` holds.

**Tests:** `device/binding-watch-calls.test.ts › takes the stream from the watch for %s without its caller stopping the watch, and holds it again from the cursor the call left`, `device/binding-watch-calls.test.ts › holds the stream of the watch again from the cursor the call left where a catch-up ends on %s`.

### `device/watch-no-reentry`

If a listener calls a hydration or a catch-up while a device tells it a change, then a device MUST refuse the call `invalid`.

**Reason:** the call would wait for the thread that is calling it.

**Tests:** `device/binding-reentry.test.ts › refuses hydration and catch-up from its own callback`.

### `device/watch-drains-owed`

When a watch has its first stream after a drain left a write undelivered, a device MUST drain the queue once.

**Reason:** a drain that lost the server part way leaves writes that nothing but a later drain sends, and an app told only that the server is back would not know to send them.

**Tests:** `device/watch.test.ts › drains once at its first stream what a drain left undelivered, though the server was never lost`.

### `device/watch-owed-silent`

When a watch drains for a drain that left a write undelivered, and no listener was told `server.unreachable`, a device MUST NOT tell any listener `server.reachable`.

**Tests:** `device/watch.test.ts › drains once at its first stream what a drain left undelivered, though the server was never lost`.

### `device/watch-owed-cleared`

When a drain leaves no write undelivered, a device MUST NOT drain the queue for it at a later stream of a watch.

**Tests:** `device/watch.test.ts › drains once at its first stream what a drain left undelivered, though the server was never lost`.

### `device/watch-drains-held-not`

While no drain has left a write undelivered and no listener was told `server.unreachable`, a device MUST NOT drain the queue for a watch.

**Reason:** a server never lost had every write the caller drained, and draining on a timer would send what the caller chose to hold.

**Tests:** `device/watch.test.ts › drains nothing for a server never lost where the app only holds writes`.

### `device/watch-saves`

While a device holds a watch of a store opened to read, a device MUST tell each listener `store.saved`, with the data version, after another connection saves to the store, unless that listener already read or was told that data version.

**Reason:** a reader that polls tells saves made within one poll once, and a listener that joined after a save read its version when it joined.

**Tests:** `device/watch.test.ts › tells a reading handle each save another process makes`, `device/reader-watch-live.test.ts › tells a never-hydrated reader about a concurrent save without a hydration warning or server contact`.

### `device/watch-reads-failed`

If a watch of a store opened to read cannot read the store's data version, then a device MUST tell each listener `watch.failed` once.

**Tests:** `device/binding-watch.test.ts › tells every listener once that the watch failed where it cannot read the store's data version`.

### `device/watch-reads-mended`

When a watch of a store opened to read reads the data version after a read failed, a device MUST tell each listener `store.saved`.

**Reason:** a save may have been made while reads failed.

**Tests:** `device/binding-watch.test.ts › tells every listener a save when the watch reads the data version again after a read failed, though no save was made`.

### `device/watch-listener-ends`

When a listener stops watching, a device MUST tell it that it ended, once.

**Tests:** `device/binding-watch.test.ts › tells a listener it ended once when it stops, and nothing after, while the others go on`.

### `device/watch-ended-last`

While a listener has been told that it ended, a device MUST NOT tell it a change.

**Tests:** `device/binding-watch.test.ts › tells a listener it ended once when it stops, and nothing after, while the others go on`.

### `device/watch-store-released`

When a device tells the last listener of a watch that it ended, a device MUST have let go of the working copy's store.

**Reason:** a caller that opens the store again on being told must find the writer's role free.

**Tests:** `device/binding-watch.test.ts › lets go of the working copy's store before it tells the last listener of a watch that it ended`.

### `device/watch-slow-listener`

While a listener takes long to return from a change, a device MUST tell every listener every change, in order, losing none.

**Tests:** `device/binding-watch.test.ts › tells every listener every change in order, losing none, while one of them takes long to return from each`.

### `device/watch-faulting-listener`

If a listener faults while a device tells it a change, then a device MUST end that listener with the fault.

**Tests:** `device/binding-watch.test.ts › ends a listener that faults with the fault, and tells every other listener the change it faulted on`.

### `device/watch-fault-contained`

If a listener faults while a device tells it a change, then a device MUST tell every other listener that change.

**Tests:** `device/binding-watch.test.ts › ends a listener that faults with the fault, and tells every other listener the change it faulted on`.

### `device/watch-no-server`

If a caller watches a working copy that has no server and was not opened to read, then a device MUST refuse it `no_server`.

**Tests:** `device/binding-watch.test.ts › refuses a watch of it no_server`.

## A store opened to read

### `device/reader-not-writer`

When a device opens a store to read, a device MUST NOT claim the writer role.

**Reason:** a helper that opened the store as a second writer would, started first, lock the app out of its own store.

**Tests:** `device/working-copy.test.ts › opens a store to read without claiming the writer role, and is told when it saves`.

### `device/reader-writes-nothing`

When a device opens a store to read, a device MUST NOT change the store's file, even where it is the last to close after a writer that died.

**Tests:** `device/working-copy.test.ts › opens a store to read without claiming the writer role, and is told when it saves`, `device/reach.test.ts › refuses reads of a stored copy that lost its instance, through a reader as through the writer`.

### `device/reader-told-of-saves`

While a device holds a store open to read, a device MUST tell its caller each time another connection saves to the store.

**Reason:** a reader with no signal would have to read everything again to learn whether anything changed.

**Tests:** `device/working-copy.test.ts › opens a store to read without claiming the writer role, and is told when it saves`.

### `device/reader-absent`

If a device is asked to open a store to read at a path where no store has been made, then a device MUST refuse and make no file there.

**Tests:** `device/working-copy.test.ts › opens a store to read without claiming the writer role, and is told when it saves`, `device/cli-outcomes.test.ts › reports an absent reading store: %j`.

### `device/wrong-schema`

If a store was made at another schema version than the one this build makes, then a device MUST refuse every open of it to read, and every open of it as a writer that does not upgrade it (`device/schema-upgrade`), `wrong_schema` before it reads anything, naming the store's path, unless the open replaces a folder's store (`folder-setup/refused-store-replaced`).

**Reason:** a store outlives the app that made it, and a build reads only the shape its own version names. A store that records no version is one an earlier build made.

**Tests:** `device/working-copy.test.ts › refuses to read a store a writer of another schema version made`, `› refuses a store an earlier build made, by name, with the writes it holds unsent`.

### `device/wrong-schema-changes-nothing`

If a device refuses a store `wrong_schema`, then a device MUST leave the store file and the pages its log holds as it found them, apart from what SQLite changes to recover an interrupted write.

**Reason:** a store records its log mode in its header, and a writer that set the mode before it read the version, or that checkpointed the log as it closed, would leave a store it cannot read changed for the build that can.

**Tests:** `device/working-copy.test.ts › changes no byte of a store it refuses wrong_schema, whichever log mode it is in`.

### `device/schema-upgrade`

When a device opens as a writer a store that records an earlier schema version than the one this build makes, and no earlier than the first version this build upgrades, a device MUST upgrade the store in place to this build's version before it reads it.

**Reason:** an app that updates itself never strands the writes its store holds. The first version this build upgrades is schema version 11, which release 0.0.89 wrote. A store of a version before that, or later than this build's, is refused (`device/wrong-schema`), and replaced or removed.

**Tests:** `device/store-upgrade.test.ts › upgrades in place the store release %s wrote, before it reads it`.

### `device/schema-upgrade-refill`

When a device upgrades a store, other than a folder's, whose items held no `last_activity_at` or no `read_only_reason` and whose copy is complete, a device MUST keep the copy as a stale copy (`device/stale-kept`).

**Reason:** until the copy reads an item again, the device holds the item's `updated_at` as its `last_activity_at`, which is earlier than the server's for an item whose rows changed since. The same holds for `restored_at`, which such a store also lacks when it is older still: an item reads it as `null`, which says it never left the bin. A store whose items held no `read_only_reason` holds none of the marks a connector set while an older build ran, and the version each such item holds is the one the server holds, so no catch-up brings the mark. The refill that follows (`device/refill-in-place`) reads every item again and keeps the queue and the files, and until then the copy says it is stale and a catch-up of it is refused (`device/stale-refused-reason`). A folder reads only `restored_at` of these fields, to rank placements (`folder-files/placement-collision-order`). A build from before the field ended the placement of an item in the bin, so an item restored then has an edge made after it came back, which ranks it the same. The folder's scan, which asks the server nothing, goes on working after the upgrade (`folder-setup/older-store-upgraded`).

**Tests:** `device/last-activity-live.test.ts › holds the server's last_activity_at on a copy upgraded from before it held it, once the refill the upgrade owes has run`, `device/restored-at-live.test.ts › reads restored_at on a copy upgraded from before it held it, once the refill the upgrade owes has run`, `device/read-only-mark-live.test.ts › reads an item's read_only_reason on a copy upgraded from before it held it, once the refill the upgrade owes has run`.

### `device/schema-upgrade-refill-compares`

If the server answers `409 log_went_back` to the stream the refill opens at the cursor a copy held before an upgrade kept it as a stale copy (`device/schema-upgrade-refill`), naming that cursor's event fingerprint, or, where the copy holds none, holds at the id of the last event it took an event of another event type, item, edge, version or time, then a device MUST remove the items and edges of the copy before the refill reads a listing page, and report the hydration as not in place.

**Reason:** a catch-up of the stale copy is refused, so the refill compares the cursor as the copy's next catch-up would have (`device/resume-names-fingerprint`, `device/fingerprint-missing-last-event-other`). A server restored from a backup that has since written past the copy's cursor would otherwise be filled over in place, and the sweep would remove the items the server lost. What the copy held that the server lacks is queued to be put back (`device/restored-kept`). A log that no longer holds that event leaves nothing to compare, and the refill fills in place.

**Tests:** `device/server-restored-live.test.ts › keeps an item made since the backup where the restored server has written past the cursor of a copy an upgrade keeps to refill`, `› keeps an item the stream showed where the restored server has written past the cursor a narrow key's copy keeps for an upgrade's refill`.

### `device/schema-upgrade-restarts-fill`

When a device hydrates a store, other than a folder's, upgraded from one whose items held no `last_activity_at` or no `read_only_reason`, holding a hydration that had not completed, a device MUST read each listing from its first page.

**Reason:** a fill carried on from the page it had reached would leave the items of the pages before it without their `read_only_reason`, from a store older still with their `updated_at` as their `last_activity_at`, and from one older again without `restored_at`. The device still reads the log from the head that hydration started from first, so a server restored behind it is found as for any interrupted hydration (`device/hydrate-restart-head-past-log`).

**Tests:** `device/hydration.test.ts › starts from the first page after an upgrade of the store from before an item held restored_at`, `device/hydration.test.ts › starts from the first page after an upgrade of the store from before an item held last_activity_at`, `device/hydration.test.ts › starts from the first page after an upgrade of the store from before an item held read_only_reason`.

### `device/schema-upgrade-keeps-queue`

When a device upgrades a store, a device MUST keep every write its queue holds, with its id, idempotency key, kind, body, base version and verdict.

**Tests:** `device/store-upgrade.test.ts › keeps every write the store release %s wrote holds, as it held it`.

### `device/schema-upgrade-row-versions`

When a device upgrades a store of a schema version that holds no row versions, a device MUST fill again every table the store holds whole or is filling.

**Reason:** an earlier build dropped the versions the server gave it, so the copy cannot say which version a row has, and a `delete` naming a guess would be refused. Until the fill, the device holds no such table whole: it reads the table from the server, and a `delete` it queues names no `version` (`device/table-write-delete-version-none`). The rows are set aside first where `device/restored-checked-before-clear` says.

**Tests:** `device/table-row-versions-live.test.ts › fills a held table again after an upgrade from a store without row versions, and its delete is taken`.

### `device/schema-version-names-kinds`

A device MUST make a store whose queue refuses a write kind or a verdict that the store's schema version does not name.

**Reason:** a new write kind or verdict is then a new schema version, upgraded in place (`device/schema-upgrade`). A store another build wrote at the same version then holds only writes this build reads, so no clean-up acts on a write before a reader refuses it.

**Tests:** `device/working-copy.test.ts › holds in its queue no kind and no verdict its schema version does not name`.

### `device/schema-version-kept`

If a device refuses a store `wrong_schema`, then a device MUST leave the store's version and the writes it holds unchanged.

**Reason:** only the build that made the store can send those writes (`device/wrong-schema-no-delete`).

**Tests:** `device/working-copy.test.ts › refuses a store an earlier build made, by name, with the writes it holds unsent`.

### `device/wrong-schema-says`

When a device refuses a store `wrong_schema`, a device MUST say how many writes it holds that the server has not taken, waiting, blocked, refused or dead.

**Tests:** `device/working-copy.test.ts › refuses a store an earlier build made, by name, with the writes it holds unsent`, `› names a blocked write among the writes a store of another version holds unsent`.

### `device/wrong-schema-names-kind`

When a device refuses a store `wrong_schema` and its queue holds a write the server has not taken of a kind this build does not queue, a device MUST name that kind and how many such writes the store holds.

**Reason:** a store an earlier build made can hold a write of a kind this build no longer sends, such as a metadata merge; naming the kind tells the person which writes only the build that made the store can send, and the store keeps them.

**Tests:** `device/working-copy.test.ts › names a write of a kind this build does not send, among the writes a store of another version holds`.

### `device/store-records-release`

When a device opens a store as a writer, a device MUST record in the store the release it was built as.

**Reason:** a build that later refuses the store (`device/wrong-schema`) can then name the release that last saved it, which a person who has upgraded no longer has. The record is a value, not a change of shape, so a build that does not read it opens the store as before. A build no release stamped records `0.0.0`.

**Tests:** `device/working-copy.test.ts › records the release it was built as in a store it opens as a writer, and records it again where another build had`.

### `device/store-release-record-optional`

When a device cannot record its release in a store it opens as a writer, a device MUST open the store.

**Reason:** the record only names a build in a later refusal, so a store that cannot take it (a full disk, a read-only file, a busy writer) must not fail an open that needs no write. A record that cannot be renewed is removed where it can be, so it does not name a release that was not the last to save the store (`device/wrong-schema-release-unknown`).

**Tests:** `device/working-copy.test.ts › opens a store that cannot take the release record, and says the release is not known when another build refuses it`.

### `device/wrong-schema-names-release`

When a device refuses a store `wrong_schema` and the store records the release that last saved it as three whole numbers separated by dots, a device MUST name that release, or say that a development build saved the store where the release is `0.0.0`.

**Reason:** `0.0.0` is the release of a build no release stamped, which is not a release to name or to install (`device/wrong-schema-install-release`).

**Tests:** `device/working-copy.test.ts › names the release that last saved a store another build made, and says to install it where the store holds writes unsent`, `› names a development build, and no release to install, for a store that records 0.0.0`.

### `device/wrong-schema-release-unknown`

When a device refuses a store `wrong_schema` and the store records no release, or a text that is not three whole numbers separated by dots, a device MUST say that the release that last saved it is not known.

**Reason:** a store made by a build that recorded no release gives nothing to name, and a person who is told so does not look for a release the message never gave. The store holds any text, and a refusal puts a release in a command the person is told to run, so a text that is not a release is never repeated.

**Tests:** `device/working-copy.test.ts › says the release is not known for a store another build made that records none`, `› says the release is not known for a store another build made that records text that is not a release`.

### `device/wrong-schema-install-release`

When a device refuses a store `wrong_schema` that holds a write the server has not taken, or whose writes it cannot count, and the store records the release that last saved it as a release other than `0.0.0`, a device MUST say to install that release with `MARFA_VERSION` set to it and the install script to open the store.

**Reason:** only the build that made the store can send the writes it holds (`device/wrong-schema-no-delete`), and a person who upgraded with Homebrew or the install script no longer has that build. A development build is no release to install, so a store it saved names none.

**Tests:** `device/working-copy.test.ts › names the release that last saved a store another build made, and says to install it where the store holds writes unsent`, `› names a development build, and no release to install, for a store that records 0.0.0`.

### `device/wrong-schema-upgrade-after`

When a device refuses a store `wrong_schema` that holds a write the server has not taken, or whose writes it cannot count, and the store records the release that last saved it as a release other than `0.0.0` that is older than the device's own, a device MUST say to upgrade again only once the store holds none.

**Reason:** a store saved by an older release was left by an upgrade, so the person returns to the newer build once the writes are sent. A store saved by a later release was left by a downgrade (`device/wrong-schema-use-release-until`).

**Tests:** `device/working-copy.test.ts › says to upgrade again only once a store holds no unsent write when the release that saved it is older than the build, and to use that release when it is later`.

### `device/wrong-schema-use-release-until`

When a device refuses a store `wrong_schema` that holds a write the server has not taken, or whose writes it cannot count, and the store records the release that last saved it as a release other than `0.0.0` that is not older than the device's own, a device MUST say to use that release until the store holds none.

**Reason:** a store saved by a later release was left by a downgrade, so upgrading again before the writes are sent (`device/wrong-schema-upgrade-after`) would leave the person where they began.

**Tests:** `device/working-copy.test.ts › says to upgrade again only once a store holds no unsent write when the release that saved it is older than the build, and to use that release when it is later`.

### `device/wrong-schema-lists`

When a device is asked for the writes a store holds that the server has not taken, a device MUST list each, waiting, blocked, refused or dead, with its id, kind, item and body, whichever build made the store.

**Reason:** a person whose app has updated past the build that made a store can then see what they would lose before they remove it (`device/remove-store-any-schema`).

**Tests:** `device/working-copy.test.ts › lists each write a store of another version holds unsent, with its kind, item and body`.

### `device/unsent-confirmation`

When a device lists the writes a store holds that the server has not taken, a device MUST give with them a confirmation that stands for every listed write's id, kind, item, body and verdict, in the order listed.

**Reason:** an app passes the confirmation to the removal of the store (`device/remove-store`), so the removal loses only what the person was shown, without the app sending the writes back.

**Tests:** `device/binding-remove-store.test.ts › removes a store holding exactly the unsent writes it showed, with its log, fetched bytes and lock`, `› refuses to remove a store whose unsent write's body changed under the same id after it was shown`.

### `device/unsent-absent`

When a device is asked for the writes a path holds that the server has not taken, and the path holds no store file and no set-aside of a store there stopped part way, a device MUST list none, with the confirmation of none.

**Reason:** a removal that stopped part way, or one asked for twice, is finished by reading the path again and removing with what it gives (`device/remove-store-absent`), and a path with no store holds no write to lose.

**Tests:** `device/binding-remove-store.test.ts › removes what a removal left at a path with no store only with the confirmation of no writes`.

### `device/wrong-schema-no-delete`

When a device refuses a store `wrong_schema`, a device MUST NOT advise deleting the store.

**Reason:** only the build that made the store can send the writes it holds.

**Tests:** `device/working-copy.test.ts › refuses a store an earlier build made, by name, with the writes it holds unsent`.

### `device/replace-refused`

While a device holds a store's writer role, when it is asked to replace a store it refuses `wrong_schema` and the store holds no write the server has not taken, a device MUST replace the store with an empty one of this build's shape.

**Reason:** without this a person could use this build on that path only by deleting the store's files by hand. The new store is empty, so what only the old store held, such as pins, is lost, and an app that needs it reads it before replacing the store.

**Tests:** `device/binding-replace-refused.test.ts › replaces a refused store that holds nothing unsent with an empty one, and opens it`.

### `device/replace-refused-opens`

When a device replaces a store it refuses `wrong_schema`, a device MUST open the new store as the writer.

**Reason:** the writer role is held from the count of the writes the server has not taken through to the new store, so no other process can queue a write in between.

**Tests:** `device/binding-replace-refused.test.ts › replaces a refused store that holds nothing unsent with an empty one, and opens it`.

### `device/replace-refused-budget-kept`

When a device replaces a store it refuses `wrong_schema`, and the old store records a file budget setting that is a byte count or to keep every file, a device MUST give the new store that setting.

**Reason:** the setting is the person's choice and is not rebuilt by a hydration, so an app that had to store it elsewhere to restore it would carry a second copy that can disagree with the first.

**Tests:** `device/binding-replace-refused.test.ts › keeps the file budget the refused store recorded`.

### `device/replace-refused-budget-default`

If a store a device replaces records no file budget setting, or none that the device can read as one, then a device MUST still replace the store, with the default file budget.

**Reason:** the old store has another shape, so what it holds cannot be relied on, and a setting that cannot be read is no reason to leave a person without their copy.

**Tests:** `device/binding-replace-refused.test.ts › gives the default file budget where the refused store records none that it can read`.

### `device/replace-refused-unsent`

If a device is asked to replace a store it refuses `wrong_schema` that holds a write the server has not taken, or whose writes it cannot count, then a device MUST refuse to replace it `wrong_schema`.

**Reason:** only the build that made the store can send those writes (`device/wrong-schema-no-delete`), and a store whose writes cannot be counted may hold some.

**Tests:** `device/binding-replace-refused.test.ts › refuses to replace a refused store that holds a write the server has not taken`, `› refuses to replace a refused store whose writes it cannot count`.

### `device/replace-refused-says`

When a device refuses to replace a store `wrong_schema` and can count the writes the server has not taken, a device MUST say how many.

**Tests:** `device/binding-replace-refused.test.ts › refuses to replace a refused store that holds a write the server has not taken`.

### `device/replace-refused-held`

While another process holds a store's writer role, a device MUST refuse to replace the store `reading_handle`.

**Reason:** a count of the writes the server has not taken stays true only while no other process can queue one, so a device counts them and replaces the store under the writer role (`device/reading-handle-refuses`).

**Tests:** `device/binding-replace-refused.test.ts › refuses to replace a refused store while another process holds its writer role`.

### `device/replace-refused-usable`

If a device is asked to replace a store it opens without refusing, then a device MUST refuse `invalid`.

**Reason:** replacing is only for a store this build cannot open, never a way to empty one it can.

**Tests:** `device/binding-replace-refused.test.ts › refuses to replace a store it opens`.

### `device/replace-refused-kept`

When a device refuses to replace a store, a device MUST leave the store's file and its write-ahead log unchanged.

**Tests:** `device/binding-replace-refused.test.ts › refuses to replace a refused store that holds a write the server has not taken`, `› refuses to replace a refused store whose writes it cannot count`, `› refuses to replace a refused store while another process holds its writer role`, `› refuses to replace a store it opens`.

### `device/remove-store`

When a device is asked to remove a store with the confirmation it gave with the writes the store holds that the server has not taken (`device/unsent-confirmation`), and the store still holds exactly those writes, a device MUST remove the store file, its write-ahead log, its rollback journal, its shared-memory file, the fetched bytes it keeps beside it and its writer lock.

**Reason:** an app that lets a person discard their copy has to remove every file that copy is made of, whichever build made it, and an app that removed them itself would not know which files a build keeps or whether another process writes them.

**Tests:** `device/binding-remove-store.test.ts › removes a store holding exactly the unsent writes it showed, with its log, fetched bytes and lock`.

### `device/remove-store-only`

When a device removes a store, a device MUST NOT remove any other file beside it, including a refused store it set aside.

**Tests:** `device/binding-remove-store.test.ts › removes a store holding exactly the unsent writes it showed, with its log, fetched bytes and lock`.

### `device/remove-store-any-schema`

When a device is asked to remove a store it refuses `wrong_schema` with the confirmation it gave with the writes the store holds that the server has not taken, a device MUST remove the store.

**Reason:** a store another build made is the copy a person most often needs to discard, and the writes a device lists for it (`device/wrong-schema-lists`) are the writes they see and agree to lose.

**Tests:** `device/binding-remove-store.test.ts › removes a store the writer refuses wrong_schema with the confirmation of the unsent writes it lists`.

### `device/remove-store-held`

While another process holds a store's writer role, a device MUST refuse to remove the store `reading_handle`.

**Reason:** the writes the server has not taken stay as they were read only while no other process can queue or change one, so a device reads them and removes the store under the writer role, which also keeps a store from being removed from under an app that writes it.

**Tests:** `device/binding-remove-store.test.ts › refuses to remove a store while another process holds its writer role`.

### `device/remove-store-unsent`

If the writes the server has not taken that a store a device is asked to remove holds differ from those its confirmation was given with, in their number, their order or any write's id, kind, item, body or verdict, or a device cannot read them, then a device MUST refuse to remove it `unsent_differs`.

**Reason:** a person agrees to lose the writes they were shown, as they were shown. A write queued, answered or changed under the same id after they were shown it, or writes that cannot be read, is a loss they did not agree to, and two lists of the same ids can hold different contents.

**Tests:** `device/binding-remove-store.test.ts › refuses to remove a store with a confirmation it did not give, saying how many unsent writes it holds`, `› refuses to remove a store whose unsent write's body changed under the same id after it was shown`, `› refuses to remove a store whose unsent write's verdict changed after it was shown`, `› refuses to remove a store a write reached after its unsent writes were read`, `› refuses to remove a store whose unsent writes it cannot read`.

### `device/remove-store-says`

When a device refuses to remove a store `unsent_differs`, a device MUST say how many writes the store holds that the server has not taken, or that it cannot read them.

**Reason:** an app reads the store's writes again, shows them to the person and asks again with the new confirmation, so the next request agrees to the loss it will cause.

**Tests:** `device/binding-remove-store.test.ts › refuses to remove a store with a confirmation it did not give, saying how many unsent writes it holds`, `› refuses to remove a store whose unsent write's body changed under the same id after it was shown`, `› refuses to remove a store whose unsent write's verdict changed after it was shown`, `› refuses to remove a store a write reached after its unsent writes were read`, `› refuses to remove a store whose unsent writes it cannot read`.

### `device/remove-store-absent`

When a device is asked to remove a store at a path that holds no store file, with the confirmation of no writes, a device MUST remove what is left of the store's other files.

**Reason:** a removal that stopped part way, or one asked for twice, is finished by asking again, and a path with no store holds no write to lose.

**Tests:** `device/binding-remove-store.test.ts › removes what a removal left at a path with no store only with the confirmation of no writes`.

### `device/remove-store-no-link`

When a device removes a store and finds a symbolic link at one of the store's names or inside the folder of fetched bytes, a device MUST NOT remove what the link leads to.

**Reason:** a link can lead to a person's files outside the store, and a removal reaches only the names the store is made of, so it removes the link itself (`device/remove-store`).

**Tests:** `device/binding-remove-store.test.ts › removes a symbolic link at a store's name and keeps what it leads to`.

### `device/remove-store-folder`

If a device is asked to remove the store of a folder it syncs, then a device MUST refuse `invalid`.

**Reason:** removing a folder takes it off the folder registry and counts its unsent writes against the folder, which removing its store alone would not. A device knows a folder's store by where it is, so a store whose pages do not read is still known.

**Tests:** `device/binding-remove-store.test.ts › refuses to remove a folder's store`, `› refuses to remove a folder's store whose first page does not read`.

### `device/remove-store-kept`

When a device refuses to remove a store, a device MUST leave the store file, its write-ahead log, its rollback journal, the fetched bytes it keeps beside it and its writer lock unchanged.

**Reason:** the shared-memory index (`-shm`) is not covered, because SQLite may create it to read a write-ahead log.

**Tests:** `device/binding-remove-store.test.ts › refuses to remove a store with a confirmation it did not give, saying how many unsent writes it holds`, `› refuses to remove a store whose unsent write's body changed under the same id after it was shown`, `› refuses to remove a store whose unsent write's verdict changed after it was shown`, `› refuses to remove a store a write reached after its unsent writes were read`, `› refuses to remove a store whose unsent writes it cannot read`, `› refuses to remove a store while another process holds its writer role`, `› removes what a removal left at a path with no store only with the confirmation of no writes`, `› refuses to remove a folder's store`, `› refuses to remove a folder's store whose first page does not read`, `› refuses to remove or replace a store whose set-aside stopped part way, until a set-aside finishes it`.

### `device/writer-per-file`

A device MUST give each store file its own writer role, so two stores in one directory that share a stem each have a writer.

**Reason:** every core opening a store has to claim the role the same way, or two cores would each claim it beside the other, so every client on a machine moves to a core together.

**Tests:** `device/working-copy.test.ts › gives two stores sharing a stem a writer each`.

### `device/writer-lock-unwritable`

If a store's writer lock file cannot be written when a device opens the store to write, then a device MUST refuse the open `store`, naming the lock file.

**Reason:** a lock file that cannot be written holds no lock, so a device that took the writer role on it would leave a second process free to take the role too, and two processes would queue into one store (`device/reading-handle-refuses`).

**Tests:** `device/working-copy.test.ts › refuses to open for writing a store whose lock file cannot be written, and still reads it`.

### `device/reader-lock-unwritable`

While a store's writer lock file cannot be written, a device MUST open the store to read.

**Reason:** a reader takes no lock (`device/reader-not-writer`), so a lock file it cannot write is no reason to keep a person from reading their own store.

**Tests:** `device/working-copy.test.ts › refuses to open for writing a store whose lock file cannot be written, and still reads it`.

## A store that cannot be read

A failing disk, or a copy taken while the store was written, can leave a store that SQLite cannot read, whole or in part, while its queue still reads.

### `device/store-damaged`

If SQLite cannot read the part of a store a device reads, then a device MUST refuse the operation `store_damaged`.

**Reason:** a person told only that the store failed has no way to learn that it can be set aside with its writes (`device/set-aside`).

**Tests:** `device/damaged-store.test.ts › refuses a damaged store store_damaged, naming it and the writes its queue holds, and leaves it as it was`, `› says a damaged store's queue cannot be read whole where its rows do not read`.

### `device/store-emptied-log`

If a device is asked to open a store, as a writer or a reader, whose file is empty while its write-ahead log holds a committed write, then a device MUST refuse the open `store_damaged`, saying that the log holds committed writes.

**Reason:** SQLite deletes such a log as it opens the file, even to read, and every write the log holds goes with it. Refused, the log stays beside the file (`device/store-damaged-kept`), and a set-aside carries what it holds (`device/set-aside-carries`).

**Tests:** `device/damaged-store.test.ts › refuses every open of a store whose file is empty while its log holds committed writes, keeping the log, and a set-aside carries them`.

### `device/store-damaged-index`

If a store holds an index entry out of step with its row, then a device MUST refuse a check of the store `store_damaged`.

**Reason:** a copy taken while the store was written can leave one. Each page reads, so only a check of each index against its rows finds it, and a write that meets it is refused. A check that read such a store as whole would leave a person no way to set it aside.

**Tests:** `device/damaged-store.test.ts › refuses a store whose index is out of step with its rows store_damaged, naming it, and sets it aside`.

### `device/store-damaged-kept`

If a device refuses a store `store_damaged`, then a device MUST leave the store's file and its write-ahead log unchanged.

**Tests:** `device/damaged-store.test.ts › refuses a damaged store store_damaged, naming it and the writes its queue holds, and leaves it as it was`.

### `device/store-damaged-no-delete`

When a device refuses a store `store_damaged`, a device MUST NOT advise deleting the store.

**Reason:** the queue of a damaged store often still reads, and a store set aside keeps what it does not.

**Tests:** `device/damaged-store.test.ts › refuses a damaged store store_damaged, naming it and the writes its queue holds, and leaves it as it was`.

### `device/store-damaged-set-aside-flag`

If a device refuses a store `store_damaged` while a file stands at `<store>.carrying`, whether a set-aside left it or not, then a device MUST give `setAsideStopped` as true in the refusal.

**Reason:** a removal or replacement is refused while a file stands at that name (`device/remove-store-set-aside-stopped`, `device/replace-set-aside-stopped`), so an app that sees the flag offers neither. Where a set-aside left the file, asking for a set-aside finishes it. Where it did not, a set-aside refuses and names the file (`device/set-aside-not-made`): the person moves the file elsewhere first, after which a removal, a replacement and a set-aside go ahead. An app tells that refusal from other damage by this field, never by the refusal's text.

**Tests:** `device/binding-remove-store.test.ts › refuses to remove or replace a store whose set-aside stopped part way, until a set-aside finishes it`.

### `device/store-damaged-flag-unset`

If a device refuses a store `store_damaged` and no file stands at `<store>.carrying`, then a device MUST give `setAsideStopped` as false in the refusal.

**Reason:** a store SQLite cannot read may be removed, where its queue is unreadable (`device/remove-store-all`), or set aside.

**Tests:** `device/binding-remove-store.test.ts › refuses a store SQLite cannot read store_damaged without saying a set-aside stopped`.

### `device/set-aside`

While a device holds a store's writer role, when it is asked to set aside a store it refuses `store_damaged`, a device MUST move the store file, its write-ahead log, its rollback journal and its shared-memory file to the name `<store>.damaged-<n>` beside it, for the first `n` from 1 that none of them holds, and make a new store at the store's path.

**Reason:** a person keeps the damaged file, which a tool may read further, and can go on using the path. The fetched and uploaded bytes beside the path are addressed by their content, so they stay for the new store.

**Tests:** `device/damaged-store.test.ts › sets a damaged store aside under the next free name, keeping its bytes, and carries each write under its id and key`, `› carries a write only the log a crash left holds, and moves the log with the store`.

### `device/set-aside-carries`

When a device sets aside a store, a device MUST give the new store each write the old store's queue holds that it can read, with its id, idempotency key, kind, body, base version, verdict and the instance it was made for.

**Reason:** a write carried under its key is answered from the server's record if an earlier attempt landed, so it is never made twice. Carried with the instance it was made for, it is sent once the new store is hydrated from that instance and held if it is hydrated from another (`device/queue-other-instance-held`), even where the old store's own record of its instance does not read.

**Tests:** `device/damaged-store.test.ts › sets a damaged store aside under the next free name, keeping its bytes, and carries each write under its id and key`, `› carries a write only the log a crash left holds, and moves the log with the store`, `› refuses every open of a store whose file is empty while its log holds committed writes, keeping the log, and a set-aside carries them`, `› carries each write's instance when the damaged store does not say which instance it was built from, and sends it once hydrated from that instance`, `› holds a carried write from a store that did not say which instance it was built from when the new store is hydrated from another instance`.

### `device/set-aside-carries-records`

When a device sets aside a store, a device MUST give the new store every record it can read of what a carried write is sent against or how it is sent, except the answers the server gave the device's earlier writes.

**Reason:** such a record can be what stops a write from replacing another writer's newer change, as for a write kept after a restore, which is sent only against what it was compared with (`device/restored-rows-release`, `device/restored-release-exact`). A record that does not read holds its write instead (`device/set-aside-record-unread`). Without those answers no base is proven for a kept edit, so its release keeps the person's content as a conflicted copy (`device/restored-release-copy`) where it might have gone as one exact edit.

**Tests:** `device/server-restored-set-aside-live.test.ts › sends a carried row write on the row it was compared with, and leaves the row another writer changed since`, `› leaves a field another writer changed since where a carried edit is released, keeping the person's value on a copy`, `› sends without its base only the row whose base did not read when a carried row write is released`.

### `device/set-aside-answer`

When a device sets aside a store, a device MUST answer the name it set the store aside under and how many writes the new store holds that the server has not taken.

**Tests:** `device/damaged-store.test.ts › sets a damaged store aside under the next free name, keeping its bytes, and carries each write under its id and key`.

### `device/set-aside-unread`

When a device sets aside a store, a device MUST answer how many writes it found in the old queue that it could not read, the id of each whose id it could read, and whether it found every write the queue holds and read every record that decides how a carried write is sent and every record of the bytes an earlier set-aside keeps.

**Reason:** a write or a record that does not read stays in the store set aside, so a person knows what to look for there.

**Tests:** `device/damaged-store.test.ts › counts the writes whose rows do not read, naming each by id`, `› holds a carried write whose record of how it is sent does not read, until a person releases or withdraws it`.

### `device/set-aside-sends-after-hydration`

While a store a device made by setting another aside has not been hydrated, a device MUST send none of the writes it carries.

**Reason:** the new store holds no copy, so a write waits until a hydration lays it over the server's items again, and is then sent under the key it was carried with (`device/set-aside-carries`).

**Tests:** `device/damaged-store.test.ts › sends nothing from the new store until it is hydrated, then sends each carried write under its key`.

### `device/set-aside-instance`

When a device sets aside a store that records the instance it was built from, a device MUST give the new store that instance.

**Reason:** a hydration of the new store from another instance then holds each carried write (`device/queue-other-instance-held`), so nothing is sent to a server the person did not make it for.

**Tests:** `device/damaged-store.test.ts › holds the carried writes when the new store is hydrated from another instance`.

### `device/set-aside-record-unread`

If a device sets aside a store and cannot read a record the old store kept that decides how a carried write still waiting is sent, then a device MUST give that write the verdict `blocked` with the reason `record_unread`, whether it was waiting, blocked for another reason, dead or refused unsent.

**Reason:** such a record can be what stops a write from changing what a person did not mean it to, as for an edge a body made after the server kept another body on the item. Without it the device cannot know the write is safe to send, so it waits for a person to release or withdraw it. A write blocked for another reason, or dead, is a release away from being sent, and a write refused unsent because a write it depends on died is sent when that write is released, so each is held the same way. Released, it keeps its idempotency key (`queue-and-verdicts/key-kept-on-retry`), so a drain judges it again: a key the server spent is refused again.

**Tests:** `device/damaged-store.test.ts › holds a carried write whose record of how it is sent does not read, until a person releases or withdraws it`, `› holds a carried write whose record does not read whatever its verdict, and a released one goes under its key and is judged again`, `› holds a carried write refused unsent whose record does not read, so releasing the write it waits for leaves it held`, `device/server-restored-set-aside-live.test.ts › holds a carried edit whose record of what it was compared with does not read`, `› holds a carried edit whose record of what it was compared with is cut short, and sends it once released`.

### `device/set-aside-keeps-bytes`

If a device sets aside a store and cannot read every write its queue holds, every record that decides how a carried write is sent, or every record of the bytes an earlier set-aside keeps, then a device MUST keep every byte the cache beside the store held as it set the store aside, whatever the file budget, until the store set aside is removed or moved from where the set-aside put it.

**Reason:** a write the new store lacks, such as an upload whose row did not read, may name bytes that nothing else holds. The new store's queue cannot say which, so the bytes stay for as long as the store set aside can still give that write back.

**Tests:** `device/damaged-store.test.ts › keeps every byte the cache held when a set-aside could not read every write, until the store set aside is removed`.

### `device/set-aside-record-unread-kept`

When a device hydrates a store from an instance other than the one it was last built from, a device MUST leave each write blocked `record_unread` with that reason.

**Reason:** a release of a write blocked `instance_changed` says only that the instance changed. Kept `record_unread`, the write's release still says it goes without the record that decides how it is sent, and that release holds it `instance_changed` first (`device/record-unread-instance-changed`).

**Tests:** `device/damaged-store.test.ts › keeps a carried write held record_unread when the new store is hydrated from another instance`.

### `device/record-unread-instance-changed`

If a caller releases a write blocked `record_unread` while the store is built from an instance other than the one that write, or another write blocked `record_unread` in its row batch, was made for, or for one the device cannot tell, then a device MUST give the write, and every write blocked `record_unread` in its row batch, the reason `instance_changed` instead of sending it.

**Reason:** the person who releases the write for the record it goes without has not been told that it was made against another instance. Held `instance_changed`, it goes to the instance now at the address only on a second release. A write made while the copy was built from no instance is made for the instance the copy is next built from (`device/queue-other-instance-held`), unless it was made to reach another origin (`device/queue-other-origin-held`), so a release holds it only once the copy is built from another. A row batch is sent whole, so its writes are held together.

**Tests:** `device/damaged-store.test.ts › holds a write released from record_unread for the instance when the new store was hydrated from another instance, and sends it on a second release`, `› holds a write released from record_unread for the instance after a later set-aside of a store hydrated from another instance`.

### `device/record-unread-instance-uncounted`

When a device gives a write the reason `instance_changed` as a caller releases it (`device/record-unread-instance-changed`), a device MUST answer that the release released nothing.

**Tests:** `device/damaged-store.test.ts › holds a write released from record_unread for the instance when the new store was hydrated from another instance, and sends it on a second release`, `› holds a write released from record_unread for the instance after a later set-aside of a store hydrated from another instance`.

### `device/record-unread-rows-release`

When a caller releases a row write blocked `record_unread`, a device MUST send without a base only the operations whose base it could not read.

**Reason:** the person releases the write to go without what did not read. A row whose base the device holds is still sent against that base (`device/restored-rows-release`), so another writer's change to it is refused rather than replaced.

**Tests:** `device/server-restored-set-aside-live.test.ts › sends without its base only the row whose base did not read when a carried row write is released`.

### `device/set-aside-record-unread-says`

When a device sets aside a store, a device MUST answer how many carried writes it gave the reason `record_unread`.

**Tests:** `device/damaged-store.test.ts › holds a carried write whose record of how it is sent does not read, until a person releases or withdraws it`.

### `device/set-aside-usable`

If a device is asked to set aside a store it opens without refusing, then a device MUST refuse `invalid`.

**Reason:** setting aside is only for a store SQLite cannot read, never a way to empty one it can.

**Tests:** `device/damaged-store.test.ts › refuses to set aside a store that opens, leaving it as it was`.

### `device/set-aside-folder`

If a device is asked to set aside a folder's store, then a device MUST refuse `invalid`.

**Reason:** a folder's store records the folder's files and is bound to the folder registry, which a store made at its path would not be. The folder's files hold what it wrote, so the folder is removed and added again instead.

**Tests:** `device/damaged-store.test.ts › refuses to set aside a folder's store`.

### `device/set-aside-own-store`

If a device is asked to set aside a store whose file is not named `core.sqlite` and that names no folder, then a device MUST NOT refuse it as a folder's store, wherever the store is kept.

**Reason:** a folder's store takes that name in the folder's `.marfa` state folder. A device's own store kept in a folder of that name, or in a listed folder's state folder, is set aside like any other.

**Tests:** `device/damaged-store.test.ts › sets aside a device's own store kept in a folder named like a folder's state`.

### `device/set-aside-stopped`

If a device's set-aside of a store stopped after it made the new store, then a device MUST refuse to open the store as a writer `store_damaged` until a set-aside of it completes.

**Reason:** the new store holds the carried writes until it takes the path, and a store made at the path in the meantime would hide them.

**Tests:** `device/damaged-store.test.ts › refuses a store whose set-aside stopped part way, and finishes it when asked again`.

### `device/set-aside-marked`

When a device sets aside a store, a device MUST make the new store at `<store>.making`, recording in the transaction that makes its tables that a set-aside made it, before the new store takes the name `<store>.carrying`.

**Reason:** a set-aside can end at any point, as when the process is killed. Made this way, nothing stands at `<store>.carrying` that a set-aside cannot show it made, so asking again finishes the set-aside (`device/set-aside-finishes`).

**Tests:** `device/damaged-store.test.ts › finishes a set-aside that ended while it made the new store, leaving nothing at the name it carries the writes in`.

### `device/set-aside-making-left`

If a device is asked to set aside a store while the file at `<store>.making` records that a set-aside made it, or holds no tables and no write-ahead log beside it holds a committed write, then a device MUST remove that file and the logs beside it.

**Reason:** such a file is one a set-aside that ended part way left, and holds nothing a person made.

**Tests:** `device/damaged-store.test.ts › finishes a set-aside that ended while it made the new store, leaving nothing at the name it carries the writes in`.

### `device/set-aside-not-made`

If a file that no set-aside made stands at `<store>.carrying` or `<store>.making`, or at one of the names `-wal`, `-journal` and `-shm` beside either, when a device is asked to set aside the store, then a device MUST refuse `store`, naming that file and leaving it and the store unchanged.

**Reason:** a set-aside makes the new store at those names, and SQLite reads a log into whatever store takes the name it stands beside, so a log is a set-aside's only beside a store a set-aside made. A file a set-aside cannot show it made may hold what a person needs, so it is never removed, and the refusal names it so the person can move it.

**Tests:** `device/damaged-store.test.ts › refuses to set aside a store beside a file no set-aside made, leaving both as they were`.

### `device/set-aside-finishes`

When a device is asked to set aside a store whose set-aside stopped part way, a device MUST finish it, under the name the stopped set-aside chose.

**Reason:** a set-aside that stopped after its new store took the path has moved everything, and only its answer is left to give. Asked again, the device gives that answer once.

**Tests:** `device/damaged-store.test.ts › refuses a store whose set-aside stopped part way, and finishes it when asked again`, `› answers a set-aside that ended after its new store took the path, when asked again`.

### `device/remove-store-all`

When a device is asked to remove a store agreeing to lose every write it holds, and the device cannot read the complete list of the store's unsent writes or reads it and finds it empty, a device MUST remove the store.

**Reason:** the writes of a store SQLite cannot read may not be listable, so a person who agrees to lose them all has no list to agree to. A queue with one row that does not read lists nothing, even where other rows read, so it is removed with the rest. A queue that reads whole and holds none loses nothing.

**Tests:** `device/binding-remove-store.test.ts › removes a store whose unsent writes it cannot read when every write is agreed lost`, `› removes a store whose unsent writes it can read and finds none when every write is agreed lost`, `› removes a store whose queue holds a readable write and a row that does not read when every write is agreed lost`.

### `device/remove-store-all-readable`

If a device is asked to remove a store agreeing to lose every write it holds, and the complete list of the store's unsent writes can be read when the device takes the store's writer lock and holds at least one write, then a device MUST refuse `unsent_differs`, counting them in `unsent`.

**Reason:** nothing binds that agreement to what the person was shown. A queue that could not be read when an app looked can read by the time the removal runs, and a store swapped between the two can hold a write nobody listed. The app reads the writes (`device/wrong-schema-lists`) and removes with their confirmation (`device/remove-store`).

**Tests:** `device/binding-remove-store.test.ts › refuses to remove, agreeing to lose every write, a store whose unsent writes can be read when the removal begins, and keeps them`.

### `device/remove-store-set-aside-stopped`

If a device is asked to remove a store whose set-aside stopped part way, then a device MUST refuse `store_damaged`, however many writes are agreed to be lost.

**Reason:** the new store a stopped set-aside made holds the carried writes and needs the bytes kept beside the path, and the path holds no store until the set-aside finishes. A removal there would take those bytes and leave the carried writes where no store reads them.

**Tests:** `device/binding-remove-store.test.ts › refuses to remove or replace a store whose set-aside stopped part way, until a set-aside finishes it`.

### `device/replace-set-aside-stopped`

If a device is asked to replace a refused store whose set-aside stopped part way, then a device MUST refuse `store_damaged`.

**Reason:** a store made at the path would hide the writes the stopped set-aside carried.

**Tests:** `device/binding-remove-store.test.ts › refuses to remove or replace a store whose set-aside stopped part way, until a set-aside finishes it`.

## Who may read a store

### `device/owner-only`

When a device makes a store, its journals, its writer lock or the folder of bytes beside it, a device MUST make each readable by its owner alone.

**Reason:** a store holds what its key reads, and made with the process's defaults it would be readable by every account on the machine.

**Tests:** `device/working-copy.test.ts › makes a store, its lock and its bytes readable by their owner alone`.

## A file on its own

### `device/add-file-writes`

When a device adds a file on its own, a device MUST queue an upload and a file item naming the bytes.

**Tests:** `device/queue.test.ts › adds a file as an upload and a file item, linked to nothing`.

### `device/add-file-no-edge`

When a device adds a file on its own, a device MUST queue no edge.

**Reason:** a photo or a document that belongs to no item is still a file a person keeps, and linking it would relate it to an item it has nothing to do with.

**Tests:** `device/queue.test.ts › adds a file as an upload and a file item, linked to nothing`.

### `device/add-file-given`

When a device adds a file under a title, a type, a tier or tags, a device MUST give the file item that title, type, tier and tags.

**Tests:** `device/queue.test.ts › adds a file under the title, type, tier and tags it is given`.

### `device/add-file-tags-wait`

When a device adds a file with tags, a device MUST queue each tag as a write of its own that waits on the file item.

**Tests:** `device/queue.test.ts › adds a file under the title, type, tier and tags it is given`.

### `device/file-mime-default`

Where a file is attached or added with no MIME type, a device MUST take the MIME type from the file's extension, whatever its case, an EPUB, the Office formats and `text/vtt` for `.vtt` among them, and `application/octet-stream` for one it does not know.

**Reason:** a file sent as bytes of no known kind is one no reader opens as what it is.

**Tests:** `device/queue.test.ts › adds a file as an upload and a file item, linked to nothing`, `› attaches under the title, type and tier it is given`, `› types an added file by its extension, whatever its case, where it is told nothing`.

### `device/file-type-default`

Where a file is attached or added with no type, a device MUST give the file item `core.file.image`, `core.file.audio` or `core.file.video` for a MIME type of that kind, `core.file.webpage` for the MIME type `text/html` or `application/xhtml+xml`, and `core.file` for any other.

**Reason:** a page is an HTML file whatever the top-level part of its MIME type, which names only text; a parameter such as a charset, and the case of the type, do not change what it is.

**Tests:** `device/queue.test.ts › types an added file by its extension, whatever its case, where it is told nothing`, `› types an added file by the MIME type it is told, whatever its kind, parameter and case`, `› adds a file as an upload and a file item, linked to nothing`.

### `device/file-title-default`

Where a file is added with no title, a device MUST give the file item the file's name as its title.

**Tests:** `device/queue.test.ts › adds a file as an upload and a file item, linked to nothing`.

## The type catalog

### `device/catalog-replaced-catch-up`

When a device catches up, a device MUST replace the item type and edge type catalogs it holds with the server's.

**Tests:** `device/catalog.test.ts › moves the catalog version when a catch-up reads a changed catalog, and only then`.

### `device/catalog-replaced-follow`

When a device opens a held stream, a device MUST replace the item type and edge type catalogs it holds with the server's.

**Tests:** `device/catalog.test.ts › tells a held stream's caller when it reads a changed catalog`.

### `device/catalog-offline`

A device MUST answer a read of either catalog from its copy alone, with no server named or reachable.

**Reason:** an app shows an item by its type's fields and an edge by its type's names, so a catalog it could read only online would leave it unable to show an item offline.

**Tests:** `device/catalog.test.ts › reads a registered type with its label and inherited fields, and an edge type's reverse name, from the copy alone`.

### `device/catalog-type-read`

A device MUST answer an item type as `GET /types/{id}` answers it (`types/read`): its label and parent as declared, its plural (`types/plural`), its fields with those it inherits, each naming the type that declares it, with the label it is shown by (`types/field-label`), and a field declared again nearer the type taking the place of the one above, each display hint, the icon among them, from the nearest type that sets it (`types/read-display-hint`), its feed window (`device/catalog-feed-window`), where it came from (`device/catalog-type-provenance`), whether a person can create items of it (`device/catalog-type-creatable`), and its `revision` (`device/catalog-type-revision`).

**Tests:** `device/catalog.test.ts › reads a registered type with its label and inherited fields, and an edge type's reverse name, from the copy alone`, `device/fidelity.test.ts › reads a registered type and edge type from a working copy as the server answers them`, `device/folders-frontmatter.test.ts › takes each display hint from the nearest type that sets it, as the server resolves them`.

### `device/catalog-feed-window`

A device MUST answer an item type's `feed_days` as `GET /types/{id}` answers `retention_policy.feed_days` (`types/retention-policy-merge`): the type's own value, else the nearest ancestor's that names one, and none where the type names `null` or no type in its chain names a value.

**Reason:** an app uses the window and the item's age to tell when a feed item is old enough to expire (`housekeeping/feed-expiry-arrival`), even offline (`device/catalog-offline`). A missing key inherits from a parent, while an explicit `null` overrides the parent's window (`types/list-declared-policy`).

**Tests:** `device/fidelity.test.ts › reads a type's feed window from a working copy as the server resolves it`, `device/catalog.test.ts › moves the catalog version when only a type's feed window changes, and answers the window from the copy alone`.

### `device/catalog-type-provenance`

A device MUST answer an item type's `origin` and `plugin` as `GET /types/{id}` answers `provenance.origin` and `provenance.plugin` (`types/provenance-read`), with `unknown` and no plugin if the listing omits the origin, names an unrecognized origin, or names `plugin` without both a plugin name and version.

**Reason:** an app tells a plugin's type from the owner's own, before it tries to change one, from the copy alone (`device/catalog-offline`); `provenance.created_by` names a sign-in, so the device does not answer it.

**Tests:** `device/fidelity.test.ts › reads a platform type, a registered type and a plugin's type with the origin and plugin the server names, and moves the catalog version as the plugin installs and updates`, `device/catalog.test.ts › answers each type's origin and plugin from the copy alone, and moves the catalog version when a refresh changes provenance`.

### `device/catalog-type-provenance-declared`

When reading a type the app declared from the copy's own catalog, a device MUST answer `registered` with no plugin.

**Reason:** a registration is recorded as registered (`types/provenance-read`), and a declaration cannot say otherwise (`device/declaration-provenance-refused`), so a device that answered `unknown` would tell an app that a type it declared has no known origin.

**Tests:** `device/save-before-sync.test.ts › refuses a declaration that names provenance as the server refuses a registration, and reads a declared type as registered`, `device/save-before-sync-live.test.ts › refuses a declaration naming provenance as the server refuses it, then registers and reads the type once declared without it`.

### `device/catalog-type-provenance-version`

A device MUST move the catalog version when a refresh changes a type's origin or plugin, and leave it where it was when the catalog it held and the one the refresh brings differ in nothing but `provenance.created_by`.

**Reason:** a plugin update that changes only its version is visible through the catalog version (`device/catalog-version-moves`). The server keeps a type's creator on replacement (`types/creator-snapshot`), and a copy that still holds a creator answers the same catalog after catching up.

**Tests:** `device/fidelity.test.ts › reads a platform type, a registered type and a plugin's type with the origin and plugin the server names, and moves the catalog version as the plugin installs and updates`, `device/catalog.test.ts › answers each type's origin and plugin from the copy alone, and moves the catalog version when a refresh changes provenance`, `device/catalog.test.ts › keeps the catalog version where it was when a copy that held a type's creator catches up against the same catalog`.

### `device/catalog-type-revision`

A device MUST answer an item type's `revision` as the server last answered it for the type (`types/revision-read`), and none where the server answered none, taking a changed one when a refresh changes the type and moving the catalog version with it.

**Reason:** an app that reads a type from the copy and sends it back names that `revision` to refuse a write the type has outgrown (`types/revision-put-stale`), so a copy that kept the first one it read would send a stale one for good. A shipped type or a type a catalog names none for has none, so the device does not make one.

**Tests:** `device/catalog.test.ts › answers each type's revision as the server last answered it, and moves it and the catalog version when a refresh changes the type`.

### `device/catalog-type-creatable`

A device MUST answer the `creatable` of an item type outside `system.*` and `app.*` as the listing it holds the type from gives it, and `true` where the listing gives none.

**Reason:** an app builds its New menu from the copy alone (`device/catalog-offline`).

**Tests:** `device/catalog.test.ts › answers whether a person can create each type from the copy alone, and moves the catalog version when a refresh changes it`, `device/fidelity.test.ts › matches the type registry a device resolves a subtree with`.

### `device/catalog-type-creatable-hidden`

A device MUST answer `creatable` `false` for a `system.*` or `app.*` type, whatever its catalog or the app's declaration says of it.

**Reason:** a person creates no hidden type (`types/creatable-hidden`), and a copy that holds only the types Marfa ships and the app declared has no server's word to say so.

**Tests:** `device/catalog.test.ts › answers whether a person can create each type from the copy alone, and moves the catalog version when a refresh changes it`, `device/save-before-sync.test.ts › reads a declared app type as not creatable whatever the declaration says, and keeps no creatable of it`.

### `device/catalog-type-tables`

A device MUST answer an item type with the tables it declares and those it inherits, as `GET /types/{id}` answers them (`tables/inherit`, `tables/labels-read`).

**Tests:** `device/catalog.test.ts › reads the tables a type declares and those it inherits, each labelled by its name where it declares none, from the copy alone`, `device/save-before-sync.test.ts › reads a declared table as the server reads it, each column as the kind its format names`.

### `device/catalog-icon`

When a device replaces its item type catalog, a device MUST hold each type's `display_hints.icon` as the server lists it, the owner's icon for the type included (`types/icon-read`).

**Reason:** an app draws an item's icon from the catalog, and answers it from the copy alone (`device/catalog-offline`); a device that was offline when the owner changed an icon has the new one from its next catch-up or its next held stream, as it has any replaced type, because the server sends no event for a change to a type.

**Tests:** `device/catalog.test.ts › reads a type's icon from the nearest type that sets it, from the copy alone`.

### `device/catalog-edge-type-read`

A device MUST answer an edge type as `GET /edge-types` lists it (`edges/types-list`, `edges/types-shipped-flag`, `edges/types-reverse-label`, `edges/types-reverse-listed`, `edges/types-written-at-listed`, `edges/types-acyclic` and `edges/types-flat`): its label, reverse label, cardinality, reverse name, the end whose file writes it, its endpoint constraints, its cascade, its properties, whether Marfa ships it, and whether it refuses a cycle or nesting.

**Tests:** `device/catalog.test.ts › reads a registered type with its label and inherited fields, and an edge type's reverse name, from the copy alone`, `device/fidelity.test.ts › reads a registered type and edge type from a working copy as the server answers them`, `› matches the edge types a working copy holds and a folder reads its frontmatter lines by`.

### `device/catalog-read-consistent`

When a device reads the catalog while a refresh replaces it, a device MUST answer from one catalog, wholly before or wholly after the refresh.

**Tests:** `device/binding-catalog.test.ts › answers from the catalog before the refresh while it is held inside its transaction, and from the catalog after it once it ends, never from a mixture`.

### `device/catalog-replace-whole`

If a refresh of the catalog fails part way, then a device MUST keep the catalogs and the catalog version it held.

**Tests:** `device/catalog.test.ts › keeps the catalogs and the version it held when a refresh fails after the item types`.

### `device/catalog-damaged-properties`

When a catalog refresh reindexes a held item whose stored properties are not a JSON object, a device MUST index that item with empty properties and its held tags.

**Reason:** damage to one item's properties must not block a changed catalog or the events that can repair it; stale property text must leave the index.

**Tests:** `device/catalog-damaged-items.test.ts › reindexes past $name, preserving its bytes and tags until a later event repairs it`.

### `device/catalog-damaged-bytes`

When a catalog refresh reindexes a held item whose stored properties are not a JSON object, a device MUST preserve the stored property bytes.

**Reason:** reindexing is not a repair; a later server event or hydration supplies readable properties.

**Tests:** `device/catalog-damaged-items.test.ts › reindexes past $name, preserving its bytes and tags until a later event repairs it`.

### `device/catalog-shipped`

While its copy has never reached a server, a device MUST answer a read of either catalog with the types and edge types Marfa ships and the types its app declares, never with an empty list.

**Reason:** an empty list would read as an instance with no types at all.

**Tests:** `device/catalog.test.ts › answers every catalog read on a copy that has never reached a server with the types Marfa ships`, `device/save-before-sync.test.ts › knows the types and edge types Marfa ships, and says so of one it has never been told of`, `› checks a write against the types the app declares, and holds an unknown one back`.

### `device/catalog-unknown`

If a device is asked for a type or an edge type its catalog does not hold, then a device MUST refuse `not_found`, naming it.

**Tests:** `device/catalog.test.ts › refuses a type the copy's catalog does not hold, naming it`, `› replaces a server's catalog it holds with the one the next hydration reads`.

### `device/catalog-version-absent`

While its copy has never held a server's catalog, a device MUST report no catalog version.

**Tests:** `device/catalog.test.ts › answers every catalog read on a copy that has never reached a server with the types Marfa ships`.

### `device/catalog-version-moves`

When a refresh changes either catalog, a device MUST move the catalog version it reports, and at no other time.

**Reason:** a caller compares the version rather than reading both catalogs again after every save.

**Tests:** `device/catalog.test.ts › moves the catalog version when a catch-up reads a changed catalog, and only then`.

### `device/catalog-changed-told`

When a held stream reads a catalog that differs from the one the copy held, a device MUST tell its caller `catalog.changed`, naming no item and no edge, with the cursor the stream holds.

**Tests:** `device/catalog.test.ts › tells a held stream's caller when it reads a changed catalog`.

### `device/catch-up-catalog-told`

When a catch-up ends on its live marker, a device MUST report whether it changed the catalog the copy holds.

**Tests:** `device/catalog.test.ts › says in a catch-up's report whether it changed the catalog`.

### `device/catch-up-failed-catalog-told`

If a catch-up fails after it changed the catalog the copy holds, then a device MUST tell its caller with the failure that the catalog changed.

**Reason:** the copy keeps the catalog a catch-up took whatever ends the catch-up, and a caller told only of the failure would go on showing items by the types it held before.

**Tests:** `device/catalog.test.ts › says a failed catch-up changed the catalog before it failed`.

## An item's name and preview

An app shows an item in a list by a name and a line of preview text. Whitespace, a line end and a control character are as `types.md` defines them under its item names, and the Markdown rules from `device/item-preview-frontmatter` through `device/item-preview-unclosed` also decide the name taken from a body (`types/item-name-markdown`). The cases are in `conformance/fixtures/item-display.json`, which the server's names and the `display` it answers with an item (`items/display-operations`) are held to as well.

### `device/item-name`

When an app asks a device for an item's name, a device MUST compute it by `types/item-name-fields`, `types/item-name-markdown` and `types/item-name-text`, reading the effective display hints from the catalog the working copy holds, and none for a type that catalog does not hold, without a request to the server.

**Reason:** An app shows the name offline that the server's summaries show online.

**Tests:** `device/binding-item-display.test.ts › names and previews every shared case from the copy's catalog, without asking the server`.

### `device/item-name-part`

When an app asks a device for the name of an item and names the item's id, a device MUST name it by `types/item-name-part` from the edges and items the copy holds, judging only a host the copy holds out of the bin, and naming the host `Untitled` where `device/item-name` gives it no name.

**Reason:** an app shows "Comment On Plan" or "Excerpt From Thinking, Fast and Slow" offline where the server's summaries show it online. A host the copy does not hold has no name the copy can read, so the part is named by its own fields, and then by a host the copy holds in the bin (`device/item-name-binned-host`).

**Tests:** `device/binding-item-display.test.ts › names a part after the host the copy holds out of the bin, and by its body where it holds none`.

### `device/item-name-binned-host`

When an app asks a device for the name of an item and names the item's id, and neither `device/item-name-part` nor `device/item-name` names the item, a device MUST name it by `types/item-name-binned-host` from the edges and items the copy holds, judging only a host the copy holds in the bin, and naming the host `Untitled` where `device/item-name` gives it no name.

**Reason:** an app that lists a bin offline shows the highlights of a binned book by the book's name, as the server's bin does.

**Tests:** `device/binding-item-display.test.ts › names a part after the host the copy holds out of the bin, and by its body where it holds none`.

### `device/item-name-older-catalog`

Where the catalog a copy holds gives the edge type `excerpt-of` a `cascade_on_delete` other than `with-hosts`, a device MUST name an item from an `excerpt-of` edge as it does from an edge of a `with-hosts` type.

**Reason:** a server from 0.0.160 to 0.0.194 answers `orphan` for `excerpt-of`, and so does a copy filled from one until its next catch-up. A highlight has no name of its own, so it would have none there.

**Tests:** `device/binding-item-display.test.ts › names an excerpt after its source under a catalog that does not call it a part`.

### `device/item-preview-part`

When a device names an item by `device/item-name-part` or `device/item-name-binned-host`, a device MUST compute its preview from the property `device/item-preview-field` names, leaving out no line as the one the name was taken from.

**Reason:** the part's name is not taken from its body, so no line of the body is already shown.

**Tests:** `device/binding-item-display.test.ts › names a part after the host the copy holds out of the bin, and by its body where it holds none`.

### `device/item-name-none`

When no name candidate produces nonblank text, a device MUST answer that the item has no name.

**Reason:** An app chooses its own placeholder, in its own language and style. The server's `Untitled` (`types/item-name-empty`) is a placeholder in its summaries, not the item's name, and an item's `display` answers none either (`items/display-name-none`).

**Tests:** `device/binding-item-display.test.ts › names and previews every shared case from the copy's catalog, without asking the server`.

### `device/item-preview-field`

When an app asks a device for an item's preview, a device MUST compute it from the string under the type's effective `display_hints.body_field`, or under `body` where no type in its chain declares one.

**Reason:** The server's item summaries at `GET /items/summaries` answer no preview, because they leave item content out by design (`search-and-filters/owner-summaries-projection`).

**Tests:** `device/binding-item-display.test.ts › names and previews every shared case from the copy's catalog, without asking the server`.

### `device/item-preview-after-name`

If an item's name is taken from the property its preview is computed from, then a device MUST leave out of the preview the line of that property's value the name was taken from and every line before it.

**Reason:** A note without a title is named by the first line of its body that holds text, and a preview that began with that line would show it twice.

**Tests:** `device/binding-item-display.test.ts › names and previews every shared case from the copy's catalog, without asking the server`.

### `device/item-preview-headings`

When computing a preview, a device MUST leave out every heading that comes before the first line to give the preview text, a line `device/item-preview-after-name` leaves out giving none, where a heading is a line outside a fence, front matter and a footnote definition that either begins, after any leading whitespace, with one to six `#` followed by whitespace or the line's end, or belongs to a setext heading (`device/item-preview-setext`) whose first line does not begin with a quote or list marker.

**Reason:** A heading at the start labels what follows, so a preview that began with it would spend its line on a title or a label such as `Summary` rather than on the item's text. A `#` after a quote or list marker does not begin its line, a heading after the first text is part of that text, and a body of headings alone has no preview (`device/item-preview-none`).

**Tests:** `device/binding-item-display.test.ts › names and previews every shared case from the copy's catalog, without asking the server`.

### `device/item-preview-setext`

When looking for the headings `device/item-preview-headings` leaves out, a device MUST read a paragraph and the underline after it as one setext heading, as CommonMark reads them except that, after a blank line or a list marker alone on its line, it does not read an indented line as part of a list item, where an underline is a line of only `=` or only `-` characters, indented at most three spaces and followed only by spaces and tabs, a table and a footnote definition end a paragraph, as does a fence or a `#` heading at any indentation, and HTML is paragraph text like any other.

**Reason:** CommonMark reads `---` after a blank line, a quote or a list item as a thematic break, not an underline, and a table's delimiter row holds pipes. So text, an empty line and `---` keep the text, while `---` directly under a line of text makes that line a heading.

**Tests:** `device/binding-item-display.test.ts › names and previews every shared case from the copy's catalog, without asking the server`.

### `device/item-preview-setext-long`

If the lines above a setext underline hold more than 1,000 code points, their line ends not counted, then a device MUST NOT read them as a setext heading when computing a preview.

**Reason:** A device does not read a long paragraph to its end to learn whether an underline closes it. CommonMark sets no such bound.

**Tests:** `device/binding-item-display.test.ts › names and previews every shared case from the copy's catalog, without asking the server`.

### `device/item-preview-frontmatter`

When computing a preview of a text whose first line holds only `---`, whose second line is not empty and of which a later line holds only `---` and any spaces and tabs after it, a device MUST leave out every line up to and including the first such later line, a leading U+FEFF not counting as part of the first line, where each line between them that is not blank and does not begin with a space or a tab is a comment (it begins with `#`), a list item (`-` then a space or the line's end) or a key line (a key that is not empty, then a colon, then a space or the line's end).

**Reason:** Front matter holds a note's properties, which a reader does not read as text. An opening `---` followed by an empty line, one that no later `---` closes, or one whose lines up to the next `---` include a line that reads as no property, as `Meeting notes` between two `---` lines, opens no front matter, so its lines are read like any others and are not left out as properties.

**Tests:** `device/binding-item-display.test.ts › names and previews every shared case from the copy's catalog, without asking the server`.

### `device/item-preview-fence`

When computing a preview, a device MUST remove each line that opens or closes a fence and keep the lines inside it as written, where a fence opens at a line that begins, after any leading whitespace, with three or more backticks or tildes, closes at a line that holds only the same character at least as many times, and runs to the end of the text where nothing closes it.

**Reason:** A body is Markdown, and a preview shows what a person wrote, not its syntax. The code in a fence is what was written, so none of the rules below applies inside it.

**Tests:** `device/binding-item-display.test.ts › names and previews every shared case from the copy's catalog, without asking the server`.

### `device/item-preview-lines`

When computing a preview, a device MUST remove each line outside a fence that is a thematic break (three or more of one of `-`, `*` and `_`, with only whitespace besides), holds only `=` or is a link reference definition (`[label]: destination`).

**Reason:** These lines are syntax alone, so a body that is only syntax has no preview (`device/item-preview-none`).

**Tests:** `device/binding-item-display.test.ts › names and previews every shared case from the copy's catalog, without asking the server`.

### `device/item-preview-footnotes`

When computing a preview, a device MUST remove each footnote definition outside a fence, a line that opens, after any leading whitespace, with `[^label]:` and the lines after it that are empty or begin with four spaces or a tab, where `label` is the text between `[^` and the next `]` and is not empty and holds no whitespace and no `[`.

**Reason:** A footnote's text is read at the foot of a page, not in the line it is cited from.

**Tests:** `device/binding-item-display.test.ts › names and previews every shared case from the copy's catalog, without asking the server`.

### `device/item-preview-tables`

When computing a preview, a device MUST replace a table outside a fence with the text of its cells in reading order, each cell read by the rules for text within a line, `device/item-preview-escape` through `device/item-preview-unclosed`, and by none of the rules for whole lines, and separated by spaces, where a table is a header row that holds a pipe, a delimiter row of as many cells as the header row, each of dashes with an optional colon at either end, and the rows after it that hold a pipe.

**Reason:** A reader reads a table's cells, not its pipes or its delimiter row. A row's cells are the text between its pipes, with a pipe at either end left out, and a table may omit the pipes at both ends of every row.

**Tests:** `device/binding-item-display.test.ts › names and previews every shared case from the copy's catalog, without asking the server`.

### `device/item-preview-cell-pipes`

When computing a preview, a device MUST read a pipe in a table row as the text of its cell where a backslash escapes it or a code span holds it, and an escaped pipe as a pipe.

**Reason:** A pipe the person escaped or wrote in code is text they meant, so it neither splits a cell nor shows its backslash.

**Tests:** `device/binding-item-display.test.ts › names and previews every shared case from the copy's catalog, without asking the server`.

### `device/item-preview-prefixes`

When computing a preview, a device MUST remove from the start of every other line outside a fence, until none is left, leading whitespace, `>`, a list marker (`-`, `*`, `+`, or one to nine digits and then `.` or `)`, followed by whitespace or the line's end) with any task box `[ ]`, `[x]` or `[X]` after it, and a heading marker (one to six `#` followed by whitespace or the line's end) with its closing run of `#`.

**Reason:** Quotes and lists nest, so a line can open with several markers.

**Tests:** `device/binding-item-display.test.ts › names and previews every shared case from the copy's catalog, without asking the server`.

### `device/item-preview-callouts`

When computing a preview, a device MUST remove from a line that opens with a quote marker `>` the callout marker that follows the markers before it, `[!type]` with an optional `+` or `-` after it, where `type` is one or more letters, digits, hyphens or underscores and whitespace or the end of the line follows it.

**Reason:** A callout's marker names the box it is drawn as, which a reader sees as its colour and icon, so its title and text are what is left to read. The same text outside a quote is text.

**Tests:** `device/binding-item-display.test.ts › names and previews every shared case from the copy's catalog, without asking the server`.

### `device/item-preview-escape`

When computing a preview, a device MUST replace a backslash and the ASCII punctuation character after it with that character.

**Reason:** An escaped character is one the person meant as text, so no rule below removes it.

**Tests:** `device/binding-item-display.test.ts › names and previews every shared case from the copy's catalog, without asking the server`.

### `device/item-preview-code`

When computing a preview, a device MUST replace a code span, a run of backticks and the next run of the same length on the line, with the text between them as written.

**Tests:** `device/binding-item-display.test.ts › names and previews every shared case from the copy's catalog, without asking the server`.

### `device/item-preview-references`

When computing a preview, a device MUST replace each character reference outside a code span and a fence, `&name;`, `&#digits;` or `&#xhex;`, with the character or characters it stands for, as CommonMark reads references.

**Reason:** A body written by an editor holds `&#x20;` and `&amp;` where a reader reads a space and an ampersand.

**Tests:** `device/binding-item-display.test.ts › names and previews every shared case from the copy's catalog, without asking the server`.

### `device/item-preview-reference-unknown`

If a character reference names no character, as `&unknown;`, `&#xZZ;`, `&#;` or `&amp` with no semicolon do not, then a device MUST keep it in the preview as written.

**Reason:** A reference that stands for nothing is text the person wrote.

**Tests:** `device/binding-item-display.test.ts › names and previews every shared case from the copy's catalog, without asking the server`.

### `device/item-preview-reference-text`

When a device replaces a character reference, a device MUST NOT read the character it gives as Markdown.

**Reason:** `&#42;` is an asterisk the person asked for, not the start of emphasis.

**Tests:** `device/binding-item-display.test.ts › names and previews every shared case from the copy's catalog, without asking the server`.

### `device/item-preview-images`

When computing a preview, a device MUST remove an embed (`![[target]]`) and an image (`![alt](destination)` or `![alt][label]`).

**Reason:** A preview is text, and an embed's target or an image's description is not text the person wrote in the body.

**Tests:** `device/binding-item-display.test.ts › names and previews every shared case from the copy's catalog, without asking the server`.

### `device/item-preview-links`

When computing a preview, a device MUST replace a wiki link with its label (`[[target|label]]`) or its target (`[[target]]`), a link (`[text](destination)` or `[text][label]`) with its text read by these rules again, and an autolink (`<scheme:rest>`) with its URI.

**Tests:** `device/binding-item-display.test.ts › names and previews every shared case from the copy's catalog, without asking the server`.

### `device/item-preview-footnote-refs`

When computing a preview, a device MUST remove each footnote reference `[^label]` outside a code span whose label a footnote definition of the same text gives, comparing labels without regard to case, where a line inside a fence or front matter, or one that is part of another footnote definition, is no definition.

**Reason:** A reference no definition gives is text the person wrote, so `[^0-9]` in a pattern stays, and so does a reference whose only definition is code in a fence.

**Tests:** `device/binding-item-display.test.ts › names and previews every shared case from the copy's catalog, without asking the server`.

### `device/item-preview-emphasis`

When computing a preview, a device MUST remove each run of two or more `*`, `_` or `~`, and each single `*` or `_` with a letter or digit on exactly one side of it.

**Reason:** `snake_case` and `2 * 3` keep their characters, because neither is emphasis.

**Tests:** `device/binding-item-display.test.ts › names and previews every shared case from the copy's catalog, without asking the server`.

### `device/item-preview-highlights`

When computing a preview, a device MUST remove the `==` on either side of a highlight and keep its text, read by these rules again, where a highlight opens at a run of exactly two `=` that text not beginning with whitespace follows, at the start of the line or after a character that is not a letter, digit or underscore, and closes at the next run of exactly two `=` on the line that whitespace does not precede and that the end of the text or a character that is not a letter, digit or underscore follows, a code span between them not closing it.

**Reason:** A reader sees a highlighted passage as text. An `==` between words, as in `x==1 and y==2`, or spaced, as in `x == y`, is a comparison the person wrote, not a highlight.

**Tests:** `device/binding-item-display.test.ts › names and previews every shared case from the copy's catalog, without asking the server`.

### `device/item-preview-unclosed`

If inline markup is not closed on its line, then a device MUST keep it in the preview as text.

**Reason:** A rule that names each removal, and keeps everything else, gives every app the same preview of the same text.

**Tests:** `device/binding-item-display.test.ts › names and previews every shared case from the copy's catalog, without asking the server`.

### `device/item-preview-text`

When computing a preview, a device MUST join the lines with spaces, replace each control character with a space, collapse each run of whitespace to one space and trim the result, limited to 240 Unicode code points with the last point replaced by `…` when shortened.

**Reason:** 240 code points, twice the name's bound, is more than a list row shows, so an app shortens the preview to its own width and never runs short of text. A device stops reading a long body once the preview is full, except that it reads on to the `---` that closes front matter, and to the end of the text to find the footnote definitions once it meets a footnote reference. The bound and its ellipsis follow `types/item-name-text`.

**Tests:** `device/binding-item-display.test.ts › names and previews every shared case from the copy's catalog, without asking the server`.

### `device/item-preview-none`

When the preview text is blank, a device MUST answer that the item has no preview.

**Reason:** An app leaves the line out, rather than showing an empty one.

**Tests:** `device/binding-item-display.test.ts › names and previews every shared case from the copy's catalog, without asking the server`.

## An item's read_only

An item's `read_only` is advice to an app, which the server works out as it answers an item from the item's `source` and `type` and the connector registrations and keys as they stand (`items/read-only-current`), and from the item's own `read_only_reason` (`items/read-only-reason-true`). The server refuses no write for it (`items/read-only-writable`). A registration or a key that changes moves no item and sends no event, so a working copy asks.

### `device/read-only-held`

When an app reads an item from a working copy, a device MUST answer the `read_only` the server last gave for the item or, by `device/read-only-hold`, for its `source` and `type`, except as `device/read-only-marked` says.

**Reason:** an app shows a read-only item as not editable from its copy, online or not.

**Tests:** `device/read-only.test.ts › takes read_only from a hydration and from a later frame`, `› answers read_only to a binding as the server gave it`.

### `device/read-only-marked`

While a device holds a `read_only_reason` for an item, and the server last answered the item, or by `device/read-only-marks-hold` an item of its `source` and `type`, `read_only` `true` with a `read_only_reason`, a device MUST answer the item's `read_only` as `true`.

**Reason:** the server answers that pair only while the marks of the `source` and `type` are in force (`items/read-only-reason-true`), which says nothing of their items that hold no mark, so a hold of those by an answer without a reason does not lower it.

**Tests:** `device/read-only.test.ts › takes an item's read_only_reason from a hydration and from a later frame`, `› reads one item that holds a read_only_reason and one that holds none of each source and type, and holds the others without moving a mark in force`, `› drops the mark of every item of a source and type once a marked item answers read_only false, and marks them again once one answers true`.

### `device/read-only-reason-held`

When an app reads an item from a working copy, a device MUST answer the `read_only_reason` the server last gave for the item.

**Reason:** an app tells the person why an item is read only, online or not.

**Tests:** `device/read-only.test.ts › takes an item's read_only_reason from a hydration and from a later frame`, `› answers an item's read_only_reason to a binding as the server gave it`.

### `device/read-only-unanswered`

Where a device holds no answer from the server for an item's `read_only`, a device MUST answer it `false`.

**Reason:** an item saved here and not yet sent and an item from a server that leaves the field out have no answer, and `false` offers the edit the server takes anyway.

**Tests:** `device/read-only.test.ts › answers false for an item whose answer leaves read_only out`, `› answers false for an item saved here until the server answers`.

### `device/read-only-refresh`

When a device has finished a catch-up, or holds a stream at the server's head, and 15 minutes or more have gone by since it last read `read_only`, a device MUST read items of each `source` and `type` it holds outside the bin and that the server has taken, choosing by `device/read-only-waiting-item` and `device/read-only-marked-item`, where it holds such an item.

**Reason:** no event and no version tells a copy that the server's answer changed, and one or two items answer for all those that share their `source` and `type`, so what a copy asks the server does not grow with the items it holds.

**Tests:** `device/read-only.test.ts › holds every item of a source and type to one item's answer, with no event`, `› asks nothing within 15 minutes of its last read, and asks again after them`, `› holds items to the answer once a held stream reaches the head`.

### `device/read-only-waiting-item`

When a device chooses an item to read by `device/read-only-refresh`, a device MUST NOT choose an item with a write waiting on it.

**Reason:** a waiting write can retype an item here, or wait on an item the server no longer holds, so the item may not answer for the `source` and `type` it shows. A `source` and `type` whose every item has a write waiting is read once a write lands.

**Tests:** `device/read-only.test.ts › reads no item a write is waiting on`.

### `device/read-only-marked-item`

When a device chooses items to read by `device/read-only-refresh`, a device MUST choose, of each `source` and `type`, one item that holds a `read_only_reason` and one that holds none, where it holds such an item.

**Reason:** the server answers a marked item by whether any registration that holds its `source` may write its `type` (`items/read-only-reason-true`), and an item that holds no mark by whether every such registration declares the `type` (`items/read-only-true`). An answer `true` for either kind says nothing of the other, so each kind is read for itself, and the marks a revoked or expired key leaves are dropped by `device/read-only-marks-hold`.

**Tests:** `device/read-only.test.ts › reads one item that holds a read_only_reason and one that holds none of each source and type, and holds the others without moving a mark in force`, `› drops the mark of every item of a source and type once a marked item answers read_only false, and marks them again once one answers true`.

### `device/read-only-marks-hold`

When a read by `device/read-only-refresh` answers an item with a `read_only_reason`, a device MUST hold every item the server has taken of that item's `source` and `type` that holds a `read_only_reason` to the answer's `read_only`.

**Reason:** whether a mark is in force is the same for every item of a `source` and `type` (`items/read-only-reason-true`), and a registration or a key that ends sends no event, so a copy that never read it again would show a mark for good after the connector that set it is gone. The item the device chose to read is held with the others, since the answer names no version.

**Tests:** `device/read-only.test.ts › reads one item that holds a read_only_reason and one that holds none of each source and type, and holds the others without moving a mark in force`, `› drops the mark of every item of a source and type once a marked item answers read_only false, and marks them again once one answers true`, `device/read-only-mark-live.test.ts › clears an item's mark in a working copy once the connector that marked it is revoked, and marks it again once a connector that holds its source registers`.

### `device/read-only-omitted`

If no answer to a read by `device/read-only-refresh` answers for the items of a `source` and `type` of one kind that `device/read-only-marked-item` chooses by, then a device MUST read another item of that kind, until it has read three items of that kind or holds no other.

**Reason:** the server leaves out an item it no longer holds (`items/bulk-get-omits`), which says nothing of the items beside it. An answer without a `read_only_reason` answers for the items that hold none, an answer `true` with one for the items that hold one, and an answer `false` with one for both, since the server then holds the `type` read only for no item of the `source` (`items/read-only-false`). An item marked or cleared since the copy last heard of it can answer for the other kind. Three items bound what one read asks, and a kind still unanswered keeps its values until the next read.

**Tests:** `device/read-only.test.ts › reads another item of a source and type whose item the server leaves out`, `› stops at three items of a source and type the server keeps leaving out`, `› reads the next item of a source and type whose read answers an item with its read_only_reason, and marks no other item`.

### `device/read-only-hold`

When a read by `device/read-only-refresh` answers an item without a `read_only_reason`, or answers it `read_only` `false`, a device MUST hold every item the server has taken of that item's `source` and `type` to the answer, except as `device/read-only-marked` says, taking an item with a write waiting by the `source` and `type` of the item beneath it.

**Reason:** the server works the answer out from the `source` and `type`, not the item, and a waiting write can retype the item here, so the item beneath it is the server's. The items can be as many as the copy holds, so a device holds them a page at a time, reads of the copy get through between two pages, and a read counts as made only once every page is written, so one cut short is made again.

**Tests:** `device/read-only.test.ts › holds every item of a source and type to one item's answer, with no event`, `› holds items to the answer once a held stream reaches the head`, `› keeps an edit waiting on an item whose read_only moves`, `› reads one item that holds a read_only_reason and one that holds none of each source and type, and holds the others without moving a mark in force`, `› drops the mark of every item of a source and type once a marked item answers read_only false, and marks them again once one answers true`.

### `device/read-only-moves-nothing`

When a device holds an item to an answer by `device/read-only-hold` or `device/read-only-marks-hold`, a device MUST leave the item's version, its fields and the writes waiting on it as they were.

**Reason:** `read_only` is not an edit, so it cannot make an item look changed to a queued write or conflict with one.

**Tests:** `device/read-only.test.ts › holds every item of a source and type to one item's answer, with no event`, `› keeps an edit waiting on an item whose read_only moves`, `› drops the mark of every item of a source and type once a marked item answers read_only false, and marks them again once one answers true`.

### `device/read-only-told`

When a device changes the `read_only` an app reads of items by `device/read-only-hold` or `device/read-only-marks-hold` while it holds a stream, a device MUST tell one `item.updated` change that names no item.

**Reason:** an app reading the change it is told reads the copy again, and the items that moved can be as many as the copy holds.

**Tests:** `device/read-only.test.ts › holds items to the answer once a held stream reaches the head`.

### `device/read-only-report`

When a catch-up or a held stream ends, a device MUST report how many items whose `read_only`, as an app reads it, it changed by `device/read-only-hold` or `device/read-only-marks-hold`, apart from the events it applied.

**Reason:** no event brought those items, and they can be as many as the copy holds, so counted as events they would say a quiet copy took thousands of changes.

**Tests:** `device/read-only.test.ts › reports the items it held apart from the events it applied`, `› holds items to the answer once a held stream reaches the head`, `› reads one item that holds a read_only_reason and one that holds none of each source and type, and holds the others without moving a mark in force`, `› drops the mark of every item of a source and type once a marked item answers read_only false, and marks them again once one answers true`.

### `device/read-only-no-answer`

If a read by `device/read-only-refresh` fails, other than by `device/reach-changed`, then a device MUST keep the values it holds.

**Reason:** the value is advice, and a failed read says nothing about it.

**Tests:** `device/read-only.test.ts › finishes a catch-up whose read of read_only fails, keeping what it holds and asking again`, `› finishes a stream whose read of read_only fails, keeping what it holds`.

### `device/read-only-no-answer-finishes`

If a read by `device/read-only-refresh` fails, other than by `device/reach-changed`, then a device MUST finish the catch-up or the stream it ran in.

**Reason:** a copy that stopped syncing for advice would lose far more than it protects.

**Tests:** `device/read-only.test.ts › finishes a catch-up whose read of read_only fails, keeping what it holds and asking again`, `› finishes a stream whose read of read_only fails, keeping what it holds`.

### `device/read-only-writable`

A device MUST NOT refuse or hold a write because of an item's `read_only`.

**Reason:** the server takes the write (`items/read-only-writable`), so a device that stopped it would make the copy stricter than the server.

**Tests:** `device/read-only.test.ts › sends an edit of a read-only item, and holds the answer's read_only`, `device/server-restored-fingerprints-live.test.ts › puts back this device's edit of a read-only item a restored server lost`.

## Certified read access

A device keeps its copy under the reach the server certifies (`reach.md`): it holds the instance, cursor and reach of the copy stream that hydrated it, and presents them back on every read that fills the copy.

### `device/resume-presents-reach`

When a device resumes a copy stream, a device MUST send the cursor it holds and the reach its copy was hydrated under.

**Tests:** `device/reach.test.ts › requires the actual live marker even when the announced head is already held`.

### `device/live-marker-required`

If a catch-up's stream ends before a live marker, then a device MUST NOT report the catch-up complete, even where the head the stream announced is the cursor it holds.

**Tests:** `device/reach.test.ts › requires the actual live marker even when the announced head is already held`.

### `device/proof-invalid`

If a certified answer carries a reach that is missing, malformed or not the copy's, or a listing classification that is missing or not a boolean, then a device MUST expire the copy, keeping its queue.

**Tests:** `device/reach.test.ts › expires on %s without losing unsent work`, `device/fidelity.test.ts › matches copy marker tuples and conditional listing proofs`.

### `device/page-termination`

If a certified page answers no `next_cursor` member, then a device MUST expire the copy, keeping its queue.

**Reason:** a page that does not say it is the last cannot be told from a listing cut short.

**Tests:** `device/reach.test.ts › refuses a certified page without explicit termination while retaining unsent work`, `› reports a hydration that ended on an invalid page as expired, not in progress`.

### `device/proof-invalid-reason`

When a device expires its copy for a proof it cannot accept, a device MUST end the operation `copy_expired` with the reason `reach_invalid`.

**Reason:** a proof is what the server certifies about the copy, and a hydration asked for again can mend a copy that fails it. An answer the device cannot parse as JSON certifies nothing either way, and is not a failed proof (`device/undecodable-answer`).

**Tests:** `device/catch-up.test.ts › hydrates again when another instance answers at the same address`, `device/hydration.test.ts › expires the copy when a listing hands back a cursor it already read`.

### `device/undecodable-answer`

If a read a device makes under its copy's reach answers a body the device cannot parse as JSON, or a stream sends an event whose data the device cannot parse as JSON, then a device MUST end the operation `decoding`.

**Reason:** a hydration asked for again would read the same answer and fail the same way, so `copy_expired` would send the caller to a repair that cannot work. An answer that parses as JSON and is not what a certified answer carries is a proof the device cannot accept (`device/proof-invalid-reason`).

**Tests:** `device/hydration.test.ts › ends a hydration decoding, and does not expire the copy, where the reader cannot decode an answer`, `device/catch-up.test.ts › ends a catch-up decoding, keeping the copy and the cursor it had, where the reader cannot decode an event`, `› ends a follow decoding, keeping the copy and the cursor it had, where the reader cannot decode an event`.

### `device/undecodable-answer-keeps-copy`

If a hydration, a catch-up or a follow ends `decoding` on an answer the device cannot parse as JSON, then a device MUST NOT expire the copy.

**Reason:** the answer says nothing against the copy's reach, and an expired copy refuses local reads and writes other than a restore, or answers them stale, until a hydration the caller asks for completes. A hydration that ends `decoding` has not completed, so its copy refuses a write other than a restore to an item it does not hold (`device/write-refused-unheld`) and marks its listings and searches partial (`device/read-partial-says`).

**Tests:** `device/hydration.test.ts › ends a hydration decoding, and does not expire the copy, where the reader cannot decode an answer`, `device/catch-up.test.ts › ends a catch-up decoding, keeping the copy and the cursor it had, where the reader cannot decode an event`, `› ends a follow decoding, keeping the copy and the cursor it had, where the reader cannot decode an event`.

### `device/undecodable-event-keeps-cursor`

If a catch-up or a held stream ends `decoding` on an event whose data the device cannot parse as JSON, then a device MUST keep the cursor it had.

**Reason:** the cursor must not step over an event the device could not read (`device/event-id-number`).

**Tests:** `device/catch-up.test.ts › ends a catch-up decoding, keeping the copy and the cursor it had, where the reader cannot decode an event`, `› ends a follow decoding, keeping the copy and the cursor it had, where the reader cannot decode an event`.

### `device/reach-changed`

If the server says the copy's reach has changed, other than in the read after the answer a drain has just had to a move of an edge's from item or to a change of an item's type (`queue-and-verdicts/edge-from-move-carries-on`), then a device MUST end the operation `copy_expired` with the reason `reach_changed`, expiring the copy and keeping its queue.

**Reason:** an item moved out of what the key reads, a narrowed grant or a changed source filter cannot then leave old items readable as current. The copy keeps the cursor it held, so the next hydration can find a restore behind it (`device/hydrate-log-checked`).

**Tests:** `device/reach-live.test.ts › expires on real %s and rebuilds without losing unsent work`, `› ends a real held stream when grants narrow, keeping unsent work`, `device/retype-live.test.ts › expires where its key reads only one of an edge's two from items, and fills again without the edge or with it`, `device/tables-live.test.ts › expires its copy when its key narrows between two pages of a fill, and holds the rows withheld once it fills again`.

### `device/listed-membership`

Where the server lists an item as not a member of the item listing, a device MUST NOT hold the item unless it is pinned.

**Reason:** a pin is authorized by the direct read alone, and taking it off must not turn an item a source filter leaves out into listed data.

**Tests:** `device/reach-live.test.ts › keeps real direct pins separate from source-filtered listing membership`.

### `device/uncertified-keeps-copy`

If a read under the copy's reach meets a dropped connection, a rate limit, a server failure or a refusal naming no contract, then a device MUST keep the copy complete.

**Reason:** a temporary inability to read does not revoke a copy already certified.

**Tests:** `device/reach.test.ts › keeps a certified offline copy after an uncertified %i`, `› keeps a certified offline copy after %s`.

### `device/credential-ended`

If a read under the copy's reach is refused `401` naming the contract and the credential cannot be renewed, then a device MUST expire the copy `copy_expired` with the reason `credential_ended`.

**Tests:** `device/contract.test.ts › refuses an event stream's refusal on another contract rather than reading its envelope`.

### `device/stream-credential-ended-renews`

Where a copy holds a renewable sign-in, when the stream of a catch-up ends with a `stream_incomplete` frame whose `reason` is `credential_ended` and the device has not renewed since the last event it took, a device MUST renew the sign-in and read on from the last event it took.

**Reason:** an access token that expires while a long stream is read ends the stream, though the refresh token still works, so the call ends at the first event the token cannot carry and the app signs the person out. A cursor taken with each event lets the read go on without applying one twice, and `device/server-reads-instance-each-request` holds the instance confirmed again before the stream opens.

**Tests:** `device/server-reads-instance.test.ts › confirms the instance again before it opens a stream again after a credential renewal`, `› reads on from the last event it took, and holds each event once, after a catch-up's stream ends for its credential`.

### `device/stream-credential-ended-repeated`

If the stream of a catch-up ends with a `stream_incomplete` frame whose `reason` is `credential_ended` and the device renewed the sign-in with no event taken since, then a device MUST end the call `StreamIncomplete` with the reason `credential_ended`.

**Reason:** a renewal that does not let the stream carry one more event has not cured the end, and renewing again at each end would loop for as long as the server ends the stream.

**Tests:** `device/server-reads-instance.test.ts › ends a catch-up with its stream's reason, after one renewal, when the stream ends again before an event`.

### `device/hydration-credential-ended-renews`

Where a copy holds a renewable sign-in, when a hydration reads the head of the log, or asks the log whether it holds what follows the head, and the stream ends with a `stream_incomplete` frame whose `reason` is `credential_ended`, a device MUST renew the sign-in and read again, once in the call.

**Reason:** a hydration of a large copy outlasts an access token, and the call that ended at the first read made after the token expired would leave the person signed out of a copy that was otherwise whole.

**Tests:** `device/server-reads-instance.test.ts › reads the head of the log again after renewing its sign-in when a hydration's first read ends for its credential`, `› asks the log again after renewing its sign-in when a hydration's question about the head ends for its credential`.

### `device/hydration-credential-ended-repeated`

If a hydration reads the head of the log, or asks the log whether it holds what follows the head, and that stream ends with a `stream_incomplete` frame whose `reason` is `credential_ended` after the call renewed the sign-in once, then a device MUST end the call `StreamIncomplete` with the reason `credential_ended`.

**Reason:** the call renews once, so a server that ends every stream for its credential cannot keep a hydration renewing without end.

**Tests:** `device/server-reads-instance.test.ts › ends a hydration with its stream's reason when a second read of the head ends for its credential`, `› ends a hydration with its stream's reason when a second question about the head ends for its credential`.

### `device/stream-credential-ended-unrenewed`

If the stream of a catch-up or a hydration ends with a `stream_incomplete` frame whose `reason` is `credential_ended` and renewing the sign-in ends it, then a device MUST end the call as it ends one whose copy holds a key, with that frame's reason.

**Reason:** a renewal that fails for another cause, such as the network, leaves the sign-in standing and is reported as its own failure, so only an ended sign-in reads as an ended credential.

**Tests:** `device/server-reads-instance.test.ts › ends a catch-up as it does without a renewal when renewing its sign-in after its stream ended for its credential ends the sign-in`, `device/cli-outcomes.test.ts › ends $command on a stream_incomplete frame for credential_ended with exit 5`.

### `device/read-back-keeps-verdict`

If the read that follows a write's answer fails, then a device MUST keep the verdict, the refusal count, the request and the idempotency key the write had.

**Reason:** a write receipt settles that write, and the read only settles what the copy holds.

**Tests:** `device/contract.test.ts › ends the pass when the read a refusal is reconciled against answers on another contract`, `› ends the pass when the read of the item a create landed on answers on another contract`.

## Saving before a first sync

### `device/save-before-hydration`

While its copy has never hydrated, a device MUST take a write, checked against the types the copy holds.

**Reason:** an app has a person's save in its hand whatever the network is doing, and a copy that refused the save until a first sync would make it depend on a network the person was not using.

**Tests:** `device/save-before-sync.test.ts › saves a note against the types Marfa ships, shows it to a read, and queues it`.

### `device/save-before-hydration-queued`

While its copy has never hydrated, a device MUST queue each write it takes.

**Tests:** `device/save-before-sync.test.ts › saves a note against the types Marfa ships, shows it to a read, and queues it`.

### `device/save-before-hydration-shown`

While its copy has never hydrated, a device MUST show a write it takes to a local read at once.

**Tests:** `device/save-before-sync.test.ts › saves a note against the types Marfa ships, shows it to a read, and queues it`, `device/working-copy.test.ts › answers a read before any hydration from what the copy holds`.

### `device/save-before-hydration-library`

While its copy has never hydrated, a device MUST hold a create that names no tier at the tier `library`.

**Tests:** `device/save-before-sync.test.ts › saves a note against the types Marfa ships, shows it to a read, and queues it`, `device/save-before-sync-live.test.ts › sends what it saved with no server once it has joined, after registering the type the key may`.

### `device/save-before-hydration-joins`

When a copy that has never hydrated hydrates against a server, a device MUST keep its queue so the first drain sends it.

**Tests:** `device/save-before-sync-live.test.ts › sends what it saved with no server once it has joined, after registering the type the key may`.

### `device/create-slice-tier`

When a create names no tier, a device MUST send it at the slice's tier, at `library` in a slice of both, unless its natural key names an item the copy holds, or a lookup of it does not answer that no item on the server holds it (`queue-and-verdicts/keyed-create-lookup-found` and `queue-and-verdicts/keyed-create-lookup-unknown`).

**Reason:** a create sent with no tier would land at the key's default tier, which may not be where the copy showed it.

**Tests:** `device/slice-tiers-live.test.ts › creates offline at each tier in a slice of both, and the server holds each where it was shown`, `› re-saves a feed item by its natural key in a slice of both without moving it`, `› re-saves an item moved to the feed by its natural key from a copy of the library without moving it`.

### `device/declared-checked`

A device MUST refuse `validation` a write to a type its app declared that misses a required field or gives a field a value of the wrong type.

**Reason:** an app that saves offline is held to the rules its types will be held to online.

**Tests:** `device/save-before-sync.test.ts › checks a write against the types the app declares, and holds an unknown one back`.

### `device/own-columns-checked`

If a write creates or updates an item of `core.table`, or of a type below it, with `columns` that the server refuses under `tables/own-columns-refused` or `tables/own-columns-required`, then a device MUST refuse `validation` the write naming the same paths, whether or not the copy has reached a server.

**Reason:** a table kept offline is held to the rules it will be held to online, and one validator judges the columns of a declared table and of `core.table`.

**Tests:** `device/own-columns-live.test.ts › refuses on the device the columns the server refuses and queues nothing`.

### `device/own-columns-unqueued`

When a device refuses a write under `device/own-columns-checked` or `device/own-columns-unheld-type`, a device MUST save and queue nothing of the write.

**Tests:** `device/own-columns-live.test.ts › refuses on the device the columns the server refuses and queues nothing`, `› refuses on the device columns naming a type its catalog does not hold, though the server takes them`.

### `device/own-columns-unheld-type`

If a write creates or updates an item of `core.table`, or of a type below it, with a column whose `type_constraints` names a type the device's catalog does not hold, then a device MUST refuse `validation` the write naming the column's `type_constraints`, whether or not the server holds the type.

**Reason:** a device judges a write against the types its catalog holds, as it does every write, and cannot tell a type the server holds from one nobody registered.

**Tests:** `device/own-columns-live.test.ts › refuses on the device columns naming a type its catalog does not hold, though the server takes them`.

### `device/own-columns-taken`

When a write creates an item of `core.table`, or of a type below it, with `columns` that the server takes under `tables/own-columns-taken` and whose `type_constraints` name only types the device's catalog holds, a device MUST take the write and queue it, whether or not the copy has reached a server.

**Tests:** `device/own-columns-live.test.ts › takes on the device the columns the server takes and the server accepts the queued write`.

### `device/own-columns-retype`

When a write retypes an item that holds `columns` the server takes under `tables/own-columns-taken` to a type below `core.table` without naming `columns`, a device MUST take the write and queue it.

**Reason:** the item a write leaves is judged, and its columns are the ones it already holds.

**Tests:** `device/own-columns-live.test.ts › takes on the device a retype to a type below core.table that names no columns, keeping the columns the item holds`.

### `device/catalog-core-table`

A device MUST answer `core.table` as `GET /types/core.table` answers it, from its shipped catalog and after a hydration alike.

**Tests:** `device/own-columns-live.test.ts › answers core.table as the server does, before and after a hydration`.

### `device/number-exact`

If a write to an item, or to an edge, an item's extension or a row of an item's table, names a value, at any depth, that is a whole number written with digits other than the shortest decimal that reads back as the same IEEE 754 double, then a device MUST refuse `validation` the write with the field and the message `items/property-number-exact` gives, and queue nothing.

**Reason:** the server refuses the number, so a write kept would come back refused, or be stored changed.

**Tests:** `device/property-validation-live.test.ts › refuses %s in a declared number, an undeclared property, an array and a nested object on both paths with one message`, `› keeps %s on both paths as the same stored number`, `› keeps a large number in the digits a float is served as inside an array and a nested object on both paths`, `› keeps a number a float keeps in the properties of an edge and the data of an extension on both paths`, `device/property-validation-edges.test.ts › refuses %s in the properties of an edge and the data of an extension on both paths with one message`, `device/table-writes-live.test.ts › refuses %s in a row's value written as JSON text, naming the operation and the column, as the server does, queueing nothing`.

### `device/number-exact-folder-flagged`

If the frontmatter of a folder document names, at any depth, a whole number that is written with digits other than the shortest decimal that reads back as the same IEEE 754 double, or a `-` followed by zeros, then a device MUST flag the document with the field and the message `items/property-number-exact` gives.

**Reason:** a document taken with the number would be stored changed. A number beyond 64 bits is already a double by the time a parser hands it over, so the device reads the written digits. A YAML loader reads `-0` as the integer 0 and drops the sign, so the device reads the written text: a plain `-` followed by zeros is the `-0` that `items/property-number-exact` refuses, and `0` is taken.

**Tests:** `device/property-validation.test.ts › flags a document whose frontmatter holds the whole number %s a float would change, keeps its bytes and takes it once mended`.

### `device/number-exact-folder-kept`

If the frontmatter of a folder document names a whole number that `device/number-exact-folder-flagged` flags, then a device MUST retain the file's bytes.

**Reason:** the file is the person's, and a document rewritten from the stored number would lose what they wrote.

**Tests:** `device/property-validation.test.ts › flags a document whose frontmatter holds the whole number %s a float would change, keeps its bytes and takes it once mended`.

### `device/number-digits`

When a device queues a write that names, in a property, a whole number that a 64-bit integer holds, a device MUST hold the item with the digits the server serves for that number.

**Reason:** `device/number-exact` admits only digits the server serves back, so an item shown before the answer is the item stored after it. Beyond 64-bit integers a device holds the same float, which it may write in exponent form.

**Tests:** `device/property-validation-live.test.ts › holds the digits %s as written on the server and in the local item, before and after a drain`.

### `device/url-trimmed`

When a write names a value for a `url` field, an element of an array of `url` or a `url` member of an entry of a list, a device MUST judge the value and queue and show it as `types/url-value`, `types/url-punycode`, `types/url-idna`, `types/url-host-refused` and `types/url-stored` have the server do.

**Reason:** a value the server takes after trimming must not be refused offline, and the item shown before the answer must be the item stored after it.

**Tests:** `device/property-validation-live.test.ts › treats %s in a url the same on both paths and stores the same value`, `› refuses the url %j on both paths`.

### `device/range-checked`

If a write names a value for a `number` or `integer` field, or for such a member of an entry in a list, that is below the field's `minimum` or above its `maximum`, then a device MUST refuse `validation` the write naming the field, and queue nothing.

**Reason:** the server refuses the value (`types/range-value-refused`), so a write kept would come back refused. A value equal to a bound is taken on both.

**Tests:** `device/property-validation-live.test.ts › matches the server on a range, a currency and the entries of a list`.

### `device/currency-checked`

If a write names, for a `string` field whose `format` is `currency`, a value that is not three characters, each a capital letter from A to Z, then a device MUST refuse `validation` the write naming the field, and queue nothing.

**Reason:** the server refuses the value (`types/currency-value-refused`). A device reads no other `format` of a `string` field.

**Tests:** `device/property-validation-live.test.ts › matches the server on a range, a currency and the entries of a list`.

### `device/entries-checked`

If a write names, for an `array` field whose `items_fields` names members, an entry with an undeclared member, without a required member, with a member value its definition refuses, with no member, or that is not an object, then a device MUST refuse `validation` the write naming the field, and queue nothing.

**Reason:** the server refuses the entry (`types/array-entries-refused`), and a list a device kept would come back refused. A create and an update are judged alike.

**Tests:** `device/property-validation-live.test.ts › matches the server on a range, a currency and the entries of a list`, `› refuses an update that sets a bad entry on both paths, naming the field, the position and the member`, `device/attendees-live.test.ts › refuses on the device the attendee the server refuses`.

### `device/unknown-type-write`

If a write names a type the copy was never told of, then a device MUST refuse it `unknown_type`.

**Tests:** `device/save-before-sync.test.ts › checks a write against the types the app declares, and holds an unknown one back`, `› holds the app's latest declarations alone`.

### `device/declaration-refused`

If an app declares a type whose identifier breaks the type grammar or uses a reserved root, that names a type Marfa ships, that is not under `app.`, that names a parent the copy does not know, that declares more than one status field, that declares a status field with no words anywhere in its chain of declared and shipped types, that has a field `device/declaration-field-refused` names, that has text `device/declaration-text-refused` names, or that the same declaration names already, then a device MUST refuse the declaration `invalid`.

**Reason:** the server refuses such a status field when the type is registered (`types/status-refused`, `types/status-parent-wordless`), and a status field with no words takes no value. An app declares only `app.*`, its own machinery: an owner's own types go under `user.*` and shared types come from a plugin. This is the client's check, not the access boundary, which the server keeps by what a credential may register and reach (`types/register-reach`).

**Tests:** `device/save-before-sync.test.ts › refuses a declaration that names a type of Marfa's, one it cannot read, a parent it does not know, or one type twice`, `› refuses a declaration of a type outside app.*, saying an app declares only types under it, and declares one under it`, `› refuses a declaration whose status field has no words in its chain, naming the field`, `device/declare-replaces.test.ts › refuses to declare a type outside the app's own namespace or one of Marfa's, and replaces the app's own`.

### `device/declaration-provenance-refused`

If an app declares a type that names `provenance`, then a device MUST refuse the declaration `invalid`, naming the key.

**Reason:** the server refuses a registration that names `provenance` as an unread key (`types/unknown-key`) and records where a type came from itself (`types/provenance-read`), so a declaration the device took would fail its registration when a hydration made it, and a slice naming the type would then fail `unknown_type`.

**Tests:** `device/save-before-sync.test.ts › refuses a declaration that names provenance as the server refuses a registration, and reads a declared type as registered`, `device/save-before-sync-live.test.ts › refuses a declaration naming provenance as the server refuses it, then registers and reads the type once declared without it`.

### `device/declaration-creatable-dropped`

When an app declares a type that names `creatable`, a device MUST hold the declaration without it.

**Reason:** only the server's listing says what a person can create, and an app that declares a type as it read it names the member (`types/creatable-write-back`).

**Tests:** `device/save-before-sync.test.ts › reads a declared app type as not creatable whatever the declaration says, and keeps no creatable of it`.

### `device/declaration-field-refused`

If an app declares a field, or a member of a list's entries (`items_fields`), that has a `type` other than a field type (for a member, other than `string`, `email`, `url`, `enum`, `boolean`, `integer`, `number`, `date` or `datetime`); that has `items_type` `status`; that has `status_values` where its `type` is not `status`; whose `type` is `status` with `enum_values`, or with `status_values` that is not a non-empty list of words, each a `value` and a `group` with at most a `description` beside them that is text, the `value` a lowercase letter then up to 63 lowercase letters, digits and underscores and named once, the `group` one of `not_started`, `in_progress`, `completed` and `canceled`; that is a `string` whose `format` is `currency` with a `max_length`; or that has `items_fields` where it is not an `array` whose `items_type` is `object`, or that names no member, or a member that is not an object naming its `type`, then a device MUST refuse the declaration `invalid`, naming the field.

**Reason:** the server refuses these when the type is registered (`types/field-grammar`, `types/status-refused`, `types/items-fields-refused`). A list whose entry declaration a device took, with a member of no type or of a kind an entry does not have, would fail every later write of that list with a decoding error instead of a refusal. A device checks only these, the tables a type declares (`device/declaration-tables-refused`), the shape of an inherited field (`device/declaration-field-shape-refused`), the status words and thumbnails a chain holds (`device/declaration-words-thumbnails-refused`), and the guidance and descriptions a type carries (`device/declaration-text-refused`). It leaves the rest of the field grammar to the server, which refuses it when a hydration registers the declaration (`device/hydrate-unregistered-said`): for example, in a field or in a member, an `enum` without `enum_values`, a `minimum` above its `maximum` or on a field that is not a number, a `format` it does not know or on a kind the format does not fit, and an `array` without `items_type`.

**Tests:** `device/save-before-sync.test.ts › refuses a declaration of a list of entries or a currency the server refuses, naming the field`, `› holds a member of a list's entries to the checks a declaration makes of a field, naming the field`, `› refuses a declared status word that lacks a group, holds a member beside value, group and description, or has a description that is not text, naming the field, and declares a word with a description`.

### `device/declaration-text-refused`

If an app declares a type whose `guidance` is not text, is longer than 1,000 Unicode code points, or is not empty on an `app.*` type, or whose `description`, a field's `description` or a status word's `description` is longer than `types/description-limit`, `types/field-description-limit` or `types/status-word-description-limit` allows, then a device MUST refuse the declaration `invalid`, naming the path.

**Reason:** the server refuses the same text when a hydration registers the declaration (`types/guidance-limit`, `types/guidance-app-refused`), so a working copy that kept it would read back what no instance takes.

**Tests:** `device/save-before-sync.test.ts › refuses a declaration whose guidance or descriptions a registration refuses, naming the path, and declares the same text within the limits`.

### `device/declared-format-kind`

Where an app declares a `string` field, or a member of a list's entries, whose `format` is `url`, `email`, `date` or `thumbnail`, or an `array` field of `string` elements whose `format` is `url`, `email` or `date`, a device MUST hold the field as one of that type, as the server does (`types/format-collapses`).

**Reason:** a device that read the declared `type` alone would take a member the server refuses, and keep a `url` untrimmed that the server trims (`types/url-stored`).

**Tests:** `device/save-before-sync.test.ts › judges a declared string by the kind its format names, as the server does, in a field and in a member`, `› refuses a declaration of a list of entries or a currency the server refuses, naming the field`, `compliance/field-rules.test.ts › is held as that kind in a field and in a member of a list's entries`, `› is refused as a member where the kind is one an entry does not take`.

### `device/declaration-field-shape-refused`

If an app declares a type that gives a field another `type`, `format`, `items_type`, `items_fields`, `searchable`, `max_length`, `max_items` or `enum_values` than a type above it gives it, whether that type is in the declaration or one Marfa ships, or a `minimum` or `maximum` looser than that type's, or makes an inherited required field optional, then a device MUST refuse the declaration `invalid`, naming the type and the field (`types/child-shape`, `types/child-range-refused`).

**Reason:** the server refuses these when the type is registered, and a type a device took would fail there instead of at the app's own declaration.

**Tests:** `device/save-before-sync.test.ts › refuses a declaration whose type gives an inherited field another shape than a type above it, naming the type and the field`.

### `device/declaration-words-thumbnails-refused`

If an app declares a type that gives its status field a word that a type above it gives that field, or that holds a second thumbnail field beside one a type above it gives or it declares, whether that type is in the declaration or one Marfa ships, then a device MUST refuse the declaration `invalid`, naming the type and the word or the field (`types/status-word-redeclared`, `types/thumbnail-one`).

**Reason:** the server refuses these when the type is registered, and a type a device took would fail there instead of at the app's own declaration.

**Tests:** `device/save-before-sync.test.ts › refuses a declaration whose type repeats a status word a type above it gives or holds a second thumbnail, naming the type and the word or the field`.

### `device/declaration-tables-refused`

If an app declares a table that the server refuses under `tables/unknown-key`, `tables/name-grammar`, `tables/column-kind`, `tables/columns-required`, `tables/column-rules`, `tables/adds-up-refused`, `tables/searchable-refused`, `tables/item-unregistered`, `tables/item-values-refused`, `tables/too-many` or `tables/inherit-changed`, or that a type below it in the declaration declares otherwise (`tables/inherit-gained`), then a device MUST refuse the declaration `invalid`, naming the type and the fault.

**Reason:** the server refuses these when the type is registered, and a table a device took would fail there instead of at the app's own declaration.

**Tests:** `device/save-before-sync.test.ts › refuses a declaration of a table the server refuses, naming the type and the fault`.

### `device/declaration-refused-whole`

If a device refuses one type of a declaration, then a device MUST declare none of the declaration's types.

**Tests:** `device/save-before-sync.test.ts › refuses a declaration that names a type of Marfa's, one it cannot read, a parent it does not know, or one type twice`.

### `device/declaration-replaces`

When an app declares types, a device MUST replace every type the app declared before with them.

**Reason:** the declarations are the app's whole set, so a type it no longer declares is no longer held to.

**Tests:** `device/save-before-sync.test.ts › holds the app's latest declarations alone`, `› checks a write against the types the app declares, and holds an unknown one back`.

### `device/declaration-dropped-queued`

When an app stops declaring a type, a device MUST keep a write already queued under it.

**Reason:** the caller was told the save was queued, and a server that lacks the type refuses it with its own verdict.

**Tests:** `device/save-before-sync.test.ts › holds the app's latest declarations alone`.

### `device/hydrate-registers`

When a device hydrates, other than under `device/refill-current`, a device MUST register on the instance each type its app declared that the instance does not hold, where the key may.

**Reason:** a slice can then name the type, and the server holds a write to it to the type's rules. Every declared type is under `app.` (`device/declaration-refused`), so a device registers only an app's own machinery.

**Tests:** `device/save-before-sync-live.test.ts › sends what it saved with no server once it has joined, after registering the type the key may`.

### `device/hydrate-registers-parents`

When a hydration registers declared types, a device MUST register each parent before its children.

**Tests:** `device/save-before-sync.test.ts › registers a declared parent before its child, and fails a hydration whose registration meets a failing server`.

### `device/hydrate-registers-referenced`

When a hydration registers declared types, a device MUST register each type after every other declared type the instance does not hold that a column of its tables names in `type_constraints`.

**Reason:** the server refuses a column naming a type it does not hold (`tables/item-unregistered`), so a type registered before the type its column names would be left unregistered.

**Tests:** `device/save-before-sync-live.test.ts › registers a declared type after a type its table column names, though the declaration names it first`.

### `device/hydrate-needs-cycle`

If declared types the instance does not hold each need another of them registered first, as its parent or in a table column's `type_constraints`, then a device MUST refuse the hydration `invalid`, naming the types, before it registers any declared type.

**Reason:** the server refuses each of them until it holds the others, so no order registers any of them.

**Tests:** `device/save-before-sync-live.test.ts › refuses a hydration whose declared types each need the other registered first, naming them and registering neither`.

### `device/hydrate-register-fails`

If the server answers a registration with a failure that clears on its own, then a device MUST fail the hydration rather than report the type as one the key may not register.

**Tests:** `device/save-before-sync.test.ts › registers a declared parent before its child, and fails a hydration whose registration meets a failing server`.

### `device/hydrate-unregistered-said`

When a hydration could not register a declared type, a device MUST report it with the server's code for the refusal.

**Tests:** `device/save-before-sync-live.test.ts › says which declared types the key could not register, and the server refuses the write that names one`.

### `device/unregistered-write-waits`

Where a declared type is left unregistered, a device MUST keep a write to it queued for the server's own verdict.

**Reason:** a type the instance lacks does not strand what was saved under it.

**Tests:** `device/save-before-sync-live.test.ts › says which declared types the key could not register, and the server refuses the write that names one`.

### `device/declared-type-replaced`

When a hydration finds that the instance holds a declared `app.*` type whose definition, as the server normalizes it (`types/normalize-answer`), differs from the server's normalization of the declaration, a device MUST replace the type on the instance with the declaration, as `PUT /types/{id}` takes it.

**Reason:** an app that adds a field to a type it declared would otherwise see the instance refuse the field for as long as the older definition stands.

**Tests:** `device/declare-replaces.test.ts › replaces a declared app type the instance holds in another definition, and writes none it holds as declared`, `device/declare-replaces-live.test.ts › replaces a type the app changed, and writes none the server already holds as declared, however the app wrote it`.

### `device/hydrate-replace-unchanged`

When a hydration finds that the instance holds a declared `app.*` type in the definition the server normalizes the declaration to, a device MUST NOT write the type.

**Reason:** the server's normalization ignores key order and any default written out or left out, so a declaration written untidily never causes a write, an audit entry or an event.

**Tests:** `device/declare-replaces.test.ts › replaces a declared app type the instance holds in another definition, and writes none it holds as declared`, `device/declare-replaces-live.test.ts › replaces a type the app changed, and writes none the server already holds as declared, however the app wrote it`, `device/declare-replaces-live.test.ts › replaces nothing on a second hydration where a declaration names the creatable a read of its type answers`.

### `device/hydrate-declared-outside-app`

If a copy's store holds a declaration outside `app.*`, then a device MUST report the type in `unregistered_types` as `invalid` when it hydrates, and neither register nor replace it.

**Reason:** a copy an earlier build made may hold a declaration under `user.*` or a publisher's namespace, which `device/declaration-refused` no longer lets an app make. The type belongs to its owner and to whoever else writes there, so a copy that registered or replaced it would change another's work on the strength of a stale declaration. The hydration completes, and the writes the copy queued stay queued.

**Tests:** `device/declare-replaces.test.ts › registers and replaces no type outside app.* that an earlier build stored as declared, says it refused it, and keeps what the copy queued`.

### `device/hydrate-declared-provenance`

If a copy's store holds a declaration that names `provenance`, then a device MUST report the type in `unregistered_types` as `invalid`, naming the key, each time it hydrates, and send the server no request that registers or replaces it.

**Reason:** a copy an earlier build made may hold a declaration that `device/declaration-provenance-refused` no longer lets an app make. The server refuses `provenance` as an unread key (`types/unknown-key`), so sending the stored declaration would cost a request and a refusal on every hydration and never register the type. The declaration stays as the app made it, and it registers once the app declares the type again without the key. The hydration completes, and the writes the copy queued stay queued.

**Tests:** `device/declare-replaces.test.ts › registers and replaces no declaration naming provenance that an earlier build stored, says it refused it each time, and still registers one without the key`.

### `device/hydrate-replace-refused`

If the server refuses to replace a declared type, then a device MUST leave the type as the server holds it, report it in `unreplaced_types` with the server's code and message, and complete the hydration.

**Reason:** a key that may register a type may still not change its fields, and the rest of the slice does not depend on it.

**Tests:** `device/declare-replaces.test.ts › keeps the server's definition of a type it refuses to replace, says why, and finishes the hydration`, `device/declare-replaces-live.test.ts › keeps what the server holds of a type it will not replace, says why, and finishes the hydration`, `› asks the server to replace each held type whose declared parents loop, and finishes the hydration`.

### `device/hydrate-replace-revision`

When a hydration replaces a declared type, a device MUST send as the replacement's `revision` the one `GET /types/{id}` answers it just before.

**Reason:** the server takes a replacement only with the type's `revision` (`types/revision-required`), and replacing a parent changes the `revision` of every type under it.

**Tests:** `device/declare-replaces.test.ts › replaces a declared app type the instance holds in another definition, and writes none it holds as declared`.

### `device/hydrate-replaced-said`

When a hydration replaces a declared type, a device MUST report its id in `replaced_types`.

**Tests:** `device/declare-replaces.test.ts › replaces a declared app type the instance holds in another definition, and writes none it holds as declared`.

### `device/hydrate-replace-fails`

If the server answers a comparison or a replacement of a declared type with a failure that clears on its own, then a device MUST fail the hydration rather than report the type as one the server would not replace.

**Tests:** `device/declare-replaces.test.ts › fails the hydration when the server fails mid-way, and replaces on the next one`.

## Stopping a long call

### `device/stop-canceled`

When a stop is raised during a hydration, a catch-up or a drain, a device MUST end the call `canceled` soon after.

**Tests:** `device/stop.test.ts › ends it between pages, leaving a copy marked partial and a queue that is as it was`, `› ends it while it waits on a stream, keeping the cursor it had`, `› ends it without waiting on the write in flight, which the next drain sends again under its key`, `› ends it without waiting on the natural-key lookup a create asks, leaving the queue as it was`, `› ends it without waiting on the read-back of an accepted write, which stays owed and is read by the next drain`, `device/pages.test.ts › settles the creates a stop left owed from a bulk read, sending none of them again`, `› settles the tags carried by the creates a stop left owed, sending none of them again`.

### `device/stop-hydration-replacing`

When a hydration that has begun replacing the copy is stopped, a device MUST leave a copy that reports its hydration `in_progress` until a hydration completes.

**Tests:** `device/stop.test.ts › ends it between pages, leaving a copy marked partial and a queue that is as it was`.

### `device/stop-hydration-queue`

When a hydration is stopped, a device MUST leave its queue as it was.

**Tests:** `device/stop.test.ts › ends it between pages, leaving a copy marked partial and a queue that is as it was`, `› reports canceled after a stopped head read ends or is refused, without retrying or changing the queue`.

### `device/stop-catch-up-cursor`

When a catch-up is stopped, a device MUST keep the cursor of the last event it took, or, where another program holds the store through every attempt to record it, a cursor no earlier than the last event it applied.

**Reason:** a stop is never turned into a failure by a busy store, and a cursor behind skipped events only makes the next catch-up read them again.

**Tests:** `device/stop.test.ts › ends it while it waits on a stream, keeping the cursor it had`, `› reports canceled after a stopped stream opening is refused, keeping its cursor and queue`, `› commits the cursor of the skipped events it took when it is stopped among them`.

### `device/stop-drain-in-flight`

When a drain is stopped while an upload, or a write whose operation takes an idempotency key, is in flight, a device MUST end the drain without waiting for that write's answer.

**Reason:** a server can hold a write, an upload above all, for longer than an app that closes a copy or cancels a sync can wait. The server answers a keyed write sent again from its record of the key (`items/idempotency-operations`), and takes an upload's bytes as the same blob, so the next drain sends either again without writing twice.

**Tests:** `device/stop.test.ts › ends it without waiting on the write in flight, which the next drain sends again under its key`, `› ends it without waiting on a tag write in flight, which the next drain sends again under its key`.

### `device/stop-drain-in-flight-kept`

When a drain is stopped while an upload, or a write whose operation takes an idempotency key, is in flight, a device MUST leave that write queued with no verdict, under the idempotency key it was sent with.

**Tests:** `device/stop.test.ts › ends it without waiting on the write in flight, which the next drain sends again under its key`, `› ends it without waiting on a tag write in flight, which the next drain sends again under its key`.

### `device/upload-quiet-bounded`

If a send of an upload's body takes no byte for 60 seconds, then a device MUST end the upload as a failure to reach the server.

**Reason:** a connection can go quiet without closing, and a drain that is not stopped would wait on it for ever while it holds the one drain a store allows. The 60 seconds match the server's limit on a body that stops arriving (`blobs/upload-idle`), a blob's answer after its last byte is awaited for 10 minutes, and an upload ended either way stays queued and is sent again as the same blob. A send the system blocks after it takes a few bytes reports them only when its own 60 seconds end, so a quiet upload ends after two or three sends, and the fixture allows 5 minutes.

**Tests:** `device/stop.test.ts › ends an upload once the server has taken no byte of it for 60 seconds, as an unreachable server, leaving it queued for the next drain`.

### `device/stop-drain-late-answer`

When the answer to a write a stopped drain left in flight arrives after the drain ended, a device MUST NOT record it.

**Reason:** the drain has ended, and the next drain sends the write again and records the server's answer from its record of the key.

**Tests:** `device/binding-late-answer.test.ts › records no answer to a write a stopped drain left in flight when it arrives after the drain has ended, and records the server's answer once the next drain sends the write again under its key`.

### `device/stop-drain-no-send`

When a drain is stopped, a device MUST send no write after the stop.

**Tests:** `device/stop.test.ts › ends it without waiting on the write in flight, which the next drain sends again under its key`.

### `device/stop-drain-rest-queued`

When a drain is stopped, a device MUST leave every write it had not sent queued for the next drain.

**Tests:** `device/stop.test.ts › ends it without waiting on the write in flight, which the next drain sends again under its key`.

### `device/stop-before-read-returns`

When a stop is raised before an in-flight read returns, a device MUST end the hydration or the catch-up `canceled`, even where the read then fails.

**Reason:** a failed answer or an ended stream must not replace an explicit stop with a network or replay failure.

**Tests:** `device/stop.test.ts › reports canceled after a stopped head read ends or is refused, without retrying or changing the queue`, `› reports canceled after a stopped stream opening is refused, keeping its cursor and queue`.

### `device/stop-no-retry`

When a hydration's head read is stopped, a device MUST NOT read the head again.

**Tests:** `device/stop.test.ts › reports canceled after a stopped head read ends or is refused, without retrying or changing the queue`.

### `device/stop-first-request`

When a stop is raised while the first request of a hydration, a catch-up, a drain or a read of the server's item types or edge types still waits on the server, a device MUST end the call `canceled` at once.

**Reason:** a server that cannot be reached can hold a request far longer than an app that closes a copy or cancels a sync can wait, and the request left behind is only ever a read: the head read, the catalog read, or the root a drain asks before it sends.

**Tests:** `device/stop.test.ts › ends a hydration at once on Ctrl-C, while its head read still waits`, `› ends a catch-up at once on Ctrl-C, while its catalog read still waits`, `› ends a drain at once on Ctrl-C, while it still asks which instance the server is`, `› ends a read of the server's catalog at once on Ctrl-C, while it still waits`.

### `device/stop-first-request-unchanged`

When a stop ends a hydration, a catch-up, a drain or a read of the server's item types or edge types while its first request still waits on the server, a device MUST leave the copy and the queue as they were.

**Tests:** `device/stop.test.ts › ends a hydration at once on Ctrl-C, while its head read still waits`, `› ends a catch-up at once on Ctrl-C, while its catalog read still waits`, `› ends a drain at once on Ctrl-C, while it still asks which instance the server is`, `› ends a read of the server's catalog at once on Ctrl-C, while it still waits`.

## Names a write carries

### `device/tag-bound`

If a create, a tag add, a metadata replace, a file added with tags, or a folder's scan of a document's tags (`folder-documents/document-name-refusal`) adds a tag that is empty, only Unicode `White_Space`, exactly `.` or `..`, or longer than 128 characters, then a device MUST refuse it `validation`, carrying the server's `validation_error`.

**Reason:** a write the server refuses (`items/tag-text`, `items/tag-dot-segment`) stays in the queue until a drain, long after the person saved it, so the bound is held where the write is made.

**Tests:** `device/name-bounds-live.test.ts › refuses a tag the server refuses, on every door, before it saves or queues anything`, `device/folder-names.test.ts › is flagged with its reason while the files either side of it are saved`.

### `device/tag-count`

If a create, a tag add, a metadata replace, a file added with tags, or a folder's scan of a document's tags (`folder-documents/document-name-refusal`) names more than 100 tags, or would leave the item the copy shows more than 100 tags and more than it held, then a device MUST refuse it `validation`, carrying the server's `validation_error`.

**Reason:** the server holds the same bound (`items/tags-count`), and a write it refuses would come back refused long after the person saved it.

**Tests:** `device/name-bounds-live.test.ts › refuses a write naming more than 100 tags, or leaving an item more than 100 it did not hold, as the server does`, `device/folder-names.test.ts › is flagged with its reason and queues nothing of it, while a swap on a full item and the files after it are saved`.

### `device/tag-bound-nothing-saved`

When a device refuses a tag `validation`, a device MUST save and queue nothing of the write.

**Tests:** `device/name-bounds-live.test.ts › refuses a tag the server refuses, on every door, before it saves or queues anything`, `› refuses a write naming more than 100 tags, or leaving an item more than 100 it did not hold, as the server does`.

### `device/tag-bound-taken`

When a write adds a tag the server takes, a device MUST take it and queue it, a tag of 128 characters and an item of 100 tags included.

**Tests:** `device/name-bounds-live.test.ts › takes a tag the server takes, queues it, and has it accepted when the queue drains`, `› refuses a write naming more than 100 tags, or leaving an item more than 100 it did not hold, as the server does`.

### `device/property-name-empty`

If a create, an edit or a folder's scan of a document (`folder-documents/document-name-refusal`) names a property with no characters, then a device MUST refuse it `validation`, carrying the server's `validation_error`.

**Reason:** the server refuses such a name on every write (`items/property-name-empty`), and a device that took it would hold an item the server never will.

**Tests:** `device/name-bounds-live.test.ts › refuses a property with no name on create and edit, and takes one with a name`, `device/folder-names.test.ts › is flagged with its reason while the files either side of it are saved`.

### `device/property-name-nothing-saved`

When a device refuses a property name `validation`, a device MUST save and queue nothing of the write.

**Tests:** `device/name-bounds-live.test.ts › refuses a property with no name on create and edit, and takes one with a name`.

## Property order

A device shows an item's properties in the order the server answers them, before the server has answered and after.

### `device/order-answered`

When the server answers a write, a device MUST hold the item's properties in the order the answer gives them.

**Reason:** an app shows an item as a document in its properties' order. A write that another device's write reaches first is merged by the server (`items/property-order-merge`), in an order no device can know beforehand, and a natural-key create can land on an item the server already holds, so the answer is what settles the order.

**Tests:** `device/property-order-live.test.ts › shows a create in the order the server answers it, before the answer and after`, `› shows an edit in the order the server answers it, before the answer and after`, `› keeps a whole edit's order through a hydration and onto an answer ahead of it`.

### `device/order-create`

While a device holds a create that the server has not answered, a device MUST hold the fields the type declares first, in the order a read of the type lists them with a parent's fields before its own and a field declared again in the place it first took, then every other property in the order written.

**Reason:** the server answers a create in this order (`items/property-order-create`), so a copy that held another would move a person's fields under them as the queue drained.

**Tests:** `device/property-order-live.test.ts › shows a create in the order the server answers it, before the answer and after`.

### `device/order-array-index`

A device MUST give a property whose name reads as a number no place of its own, ordering it as it orders any other property under `device/order-create`, `device/order-merge` and `device/order-replace`.

**Reason:** the server orders it so (`items/property-order-index`), and a copy that held another order would move a person's fields as the queue drained.

**Tests:** `device/property-order-live.test.ts › holds a property named by a number in the order it was written, as the server answers it`.

### `device/order-merge`

While a device holds an edit that merges properties at the version the copy holds, a device MUST keep each property where the item holds it and hold each property the edit adds after them, in the order sent.

**Reason:** the server merges in this order (`items/property-order-merge`).

**Tests:** `device/property-order-live.test.ts › shows an edit in the order the server answers it, before the answer and after`.

### `device/order-replace`

While a device holds an edit that replaces the properties at the version the copy holds, a device MUST hold them in the order the edit sends them.

**Reason:** the server answers a whole edit in the order sent (`items/property-order-replace`).

**Tests:** `device/property-order-live.test.ts › shows an edit in the order the server answers it, before the answer and after`, `› keeps a whole edit's order through a hydration and onto an answer ahead of it`.

### `device/order-replace-kept`

While an edit that replaces the properties waits to be sent, a device MUST keep the order it was made in through a hydration and when it is moved onto the answer to an earlier write to the item.

**Tests:** `device/property-order-live.test.ts › keeps a whole edit's order through a hydration and onto an answer ahead of it`.

## Tag order

A device answers an item's tags in the order the server keeps them (`items/tags-set`), before the server has answered a write and after.

### `device/tag-order-answered`

When a device holds an item from a hydration, a catch-up or the answer to a write, a device MUST answer the item's tags in the order the server answers them.

**Reason:** an app that shows tags in the order a person wrote them would otherwise show two orders for one item, depending on whether it read online or offline.

**Tests:** `device/tag-order-live.test.ts › answers the tags in the order the server answers them, after a hydration, a catch-up and a write the server answered`.

### `device/tag-order-added`

When a device adds a tag to an item before the write is sent, a device MUST answer the tag after the item's other tags.

**Reason:** the server places a tag it adds last (`items/tags-set`).

**Tests:** `device/tag-order-live.test.ts › places a tag the device adds last, keeps a tag already held where it was, and leaves the others in order when it removes one, before the write is sent and after`.

### `device/tag-order-added-held`

When a device adds a tag an item already holds, a device MUST answer the tag in the place it held it.

**Tests:** `device/tag-order-live.test.ts › places a tag the device adds last, keeps a tag already held where it was, and leaves the others in order when it removes one, before the write is sent and after`.

### `device/tag-order-removed`

When a device removes a tag from an item before the write is sent, a device MUST answer the item's other tags in the order it answered them before.

**Tests:** `device/tag-order-live.test.ts › places a tag the device adds last, keeps a tag already held where it was, and leaves the others in order when it removes one, before the write is sent and after`.

### `device/tag-order-replaced`

When a device replaces an item's tags before the write is sent, a device MUST answer each tag the replace names once, in the order the replace first names it.

**Tests:** `device/tag-order-live.test.ts › answers a local replace of the tags in the order it names them, each once, before the write is sent and after`.

### `device/tag-order-created`

While a device holds a create that the server has not answered, a device MUST answer the item's tags in the order the create names them.

**Tests:** `device/tag-order-live.test.ts › answers an item created offline with its tags in the order they were named, before the write is sent and after`.

## Views read from a copy

### `device/view-read`

When a caller lists views or reads a held view by ID, a device MUST return the held `system.view` items with their IDs, versions, states, and settings without contacting the server, omitting pinned views marked `listed: false` for the credential only from the list.

**Tests:** `device/views.test.ts › reads the saved views and their settings offline`, `device/listing-unlisted-pins.test.ts › leaves a pinned view the server did not list out of the views list, and still reads it by id`.

### `device/view-read-whole`

When a caller reads a held view, a device MUST return its settings as held, including a `group` whose `by` or `bucket` this chapter does not define.

**Reason:** a view saved by a newer app stays readable, listable, and searchable by an older one.

**Tests:** `device/views.test.ts › reads, lists and searches a view with a group this device does not define, and refuses only its groups`.

### `device/view-sort-property`

When a caller reads a view sorted by a property, a device MUST order its items as `search-and-filters/sort-property-ascending`, `search-and-filters/sort-property-descending`, `search-and-filters/sort-property-missing`, and `search-and-filters/sort-property-ties` specify.

**Tests:** `device/views.test.ts › orders mixed property scalars and missing values %s with ascending ID ties`, `› pages a large copy by its sort and counts the whole matching set`, `device/views-live.test.ts › returns the same items in the same order as the server for each shared sort`.

### `device/view-sort-own`

When a caller reads a view sorted by an own field, a device MUST order the items by that field's value, using the type's title field for `title`, the smallest tag in binary lexical order of its UTF-8 bytes for `tags`, with untagged items last, and the source code in binary lexical order of its UTF-8 bytes for `source`, as `views/items-order-source` orders it.

**Tests:** `device/views.test.ts › sorts the own field %s`, `device/views-items-live.test.ts › lists a view's items in the order the server does, for each sort and query`, `device/views-live.test.ts › returns the items of a view sorted by source in the order the server does, across its pages and both directions`.

### `device/view-sort-last-activity`

When a view sorts by `last_activity_at`, a device MUST order its items by the `last_activity_at` it holds in the key's direction, a tie by item ID in the same direction.

**Reason:** the server orders a view's items the same (`device/view-sort-keys`, `tables/last-activity-sort`).

**Tests:** `device/views.test.ts › sorts a view by last_activity_at as the server does, a tie by id in the sort's direction`.

### `device/view-sort-keys`

When a view names several sort keys, a device MUST compare the keys in their declared order with ascending item IDs breaking ties, except for a single timestamp key whose ties follow its direction.

**Tests:** `device/views.test.ts › orders several keys in their declared order and accepts a field no item has`, `device/views-live.test.ts › returns the same items in the same order as the server for each shared sort`.

### `device/view-sort-missing`

When a view sorts by a property no item holds, a device MUST return the matching items in ascending item ID order.

**Tests:** `device/views.test.ts › orders several keys in their declared order and accepts a field no item has`.

### `device/view-sort-pages`

When a caller pages a view's sorted items with a limit and offset, a device MUST return the corresponding consecutive items of the complete sorted result.

**Tests:** `device/views.test.ts › orders mixed property scalars and missing values %s with ascending ID ties`, `device/views-live.test.ts › returns the same items in the same order as the server for each shared sort`.

### `device/view-group-value`

When a caller reads a view's groups by a field with no bucket, a device MUST return one group per distinct scalar value and a null group for missing, null, object, or array values, with each group's item count.

**Tests:** `device/views.test.ts › counts scalar and missing groups`.

### `device/view-group-tags`

When a caller reads a view grouped by tags with no bucket, a device MUST count each item once in every tag group it belongs to and each untagged item once in the null group.

**Tests:** `device/views.test.ts › counts an item in each tag group and honors ordered and hidden groups`.

### `device/view-group-order`

When a caller reads a view's groups, a device MUST return the groups named by `group.order` first in that order, where `null` names the null group, followed by the remaining groups in ascending value order with `false` before `true`, or for a view grouped by `status_group` in the order `device/view-group-status-order` states, and the null group last unless `group.order` names it.

**Tests:** `device/views.test.ts › counts scalar and missing groups`, `› counts an item in each tag group and honors ordered and hidden groups`, `› orders the null group where order names it`.

### `device/view-group-hidden`

When a view names `group.hidden`, a device MUST omit those groups from its group answer, where `null` names the null group, without narrowing the view's item listing.

**Tests:** `device/views.test.ts › counts an item in each tag group and honors ordered and hidden groups`.

### `device/view-group-edge`

Where the copy holds the named edge type whole, when a caller reads a view grouped by `edge[<type>]` or `backref[<type>]`, a device MUST count each item once per distinct outgoing to item or incoming from item respectively, with items having no such edge in the null group.

**Tests:** `device/views.test.ts › groups by each %s other end only with the edge type held whole`.

### `device/view-group-edge-refusal`

If a view groups by an edge type the copy does not hold whole, with or without the `presence` bucket, then a device MUST refuse its groups with `invalid`, naming the edge type and the need to hold it whole.

**Tests:** `device/views.test.ts › groups by each %s other end only with the edge type held whole`, `› groups by presence of a property, tags, an edge and a backref, matching exists`.

### `device/view-group-bucket-field`

If a view's `group.bucket` is `presence` and its `group.by` is not `tags`, `properties.<name>`, `edge[<type>]` or `backref[<type>]`, then a device MUST refuse its groups with `invalid`, naming `group.bucket` and the bucket.

**Reason:** only those fields can lack a value: the system fields always hold one (`search-and-filters/filter-system-presence`), the filter has no `title exists` term, and `status_group` already has a null group.

**Tests:** `device/views.test.ts › groups by presence of a property, tags, an edge and a backref, matching exists`.

### `device/view-group-presence`

When a caller reads a view grouped with the `presence` bucket on `tags`, `properties.<name>`, or an edge type the copy holds whole, a device MUST put in the group `true` each item that `<group.by> exists` selects, and in the group `false` every other item the view lists, with no null group.

**Reason:** a group and the filter it suggests then select the same items, so an empty string, an empty list and an object count as set, and a missing value and a JSON null do not.

**Tests:** `device/views.test.ts › groups by presence of a property, tags, an edge and a backref, matching exists`.

### `device/view-group-status`

When a caller reads a view grouped by `status_group`, a device MUST put each item in the group `"not_started"`, `"in_progress"`, `"completed"`, or `"canceled"` that `device/filter-status-group` resolves for it, and in the null group each item that `status_group not_exists` selects.

**Tests:** `device/views.test.ts › groups by status group across types with different words, with no status last`.

### `device/view-group-status-order`

When a caller reads a view grouped by `status_group`, a device MUST return the groups that `group.order` does not name in the order `not_started`, `in_progress`, `completed`, `canceled`, with the null group last.

**Reason:** ascending text order would put `canceled` first.

**Tests:** `device/views.test.ts › groups by status group across types with different words, with no status last`.

### `device/view-group-source`

When a caller reads a view grouped by `source`, a device MUST put each item in the group named by its source, and return the groups that `group.order` does not name in ascending text order.

**Tests:** `device/views.test.ts › groups by source in ascending text order after the groups group.order names`.

### `device/view-group-unknown`

If a view's `group.by` or `group.bucket` is one that this chapter does not define, then a device MUST refuse its groups with `invalid`, naming that setting and its value.

**Tests:** `device/views.test.ts › reads, lists and searches a view with a group this device does not define, and refuses only its groups`.

### `device/view-group-unknown-items`

If a view's `group.by` or `group.bucket` is one that this chapter does not define, then a device MUST answer the view's item list and search as it answers the view with no `group`.

**Tests:** `device/views.test.ts › reads, lists and searches a view with a group this device does not define, and refuses only its groups`.

### `device/view-date-bucket`

When a view buckets a date field by day, week, month, or year, a device MUST group each value by the day it is on (`search-and-filters/calendar-day`, `search-and-filters/whole-day`) for a reader in the caller's time zone, or in the device's time zone when none is named, identifying each group by its first date as `YYYY-MM-DD`, with weeks beginning on Monday.

**Tests:** `device/views.test.ts › buckets %s by local calendar dates across a DST change`, `› uses the device time zone when a caller names none`, `device/whole-days-live.test.ts › keeps a whole day on its own day in a copy's groups and filters, as the server does`.

### `device/view-date-missing`

When a view buckets a date field, a device MUST count missing or invalid dates in the null group.

**Tests:** `device/views.test.ts › keeps missing and invalid dates in the missing bucket`.

### `device/view-unanswerable`

If a view's query asks for a type or tier outside the slice, `beneath` without `parent-of` held whole, or a `backref` condition on an edge type the copy does not hold whole, then a device MUST refuse its item list, search, and groups with `invalid`, naming the reason.

**Tests:** `device/views.test.ts › refuses an unanswerable view with the reason (%j)`, `› answers a backref condition where the copy holds the edge type whole and refuses it where it does not`.

### `device/view-filter-edge`

When a caller reads a view whose `query.filter` holds an `edge` term or a `source` term, a device MUST list the items the term selects as `edges/filter-edge-full` and `search-and-filters/source-narrows` specify, from the edges the copy holds for them.

**Reason:** a view of one folder's items is `edge[in-folder] eq "<folder id>"`, which a working copy answers without the server.

**Tests:** `device/views.test.ts › lists the items holding an edge to one item and those of one source`.

### `device/relative-date`

When a local list, a local search, or a read of a view's items, search or groups reads a filter that holds a relative date (`search-and-filters/relative-form`), a device MUST select the items that the server selects by that filter when the server's today and time zone are the device's.

**Reason:** a list of what is due reads the same with a working copy and without one.

**Tests:** `device/relative-dates-live.test.ts › selects what the server selects on $name`.

### `device/relative-date-zone`

When a local read counts a relative date from today, a device MUST take today to be the date by its own clock in the time zone the caller names, or in the device's own time zone where the caller names none.

**Tests:** `device/relative-dates-live.test.ts › counts from today in the device's own zone when the caller names none, and in the zone a caller names`.

### `device/time-zone-unknown`

If a caller names, for a local list or search or a read of a view, a time zone that is not the name of an IANA time zone, then a device MUST refuse the read with `invalid`, naming it, whether or not a filter holds a relative date.

**Tests:** `device/relative-dates-live.test.ts › counts from today in the device's own zone when the caller names none, and in the zone a caller names`.

### `device/changes-at`

When a caller asks when the answer of a filter or of a held view next changes by the date alone, a device MUST answer the next instant at which the date changes in the time zone the caller names, or in the device's own where it names none.

**Reason:** an app that keeps a list of what is due open reads it again then, and no write or event tells it to.

**Tests:** `device/binding-changes-at.test.ts › answers the next start of a day in the zone for a filter and a view that hold a relative date, and nothing for one that holds none`.

### `device/changes-at-none`

When a caller asks when the answer of a filter or of a held view next changes by the date alone, and the filter holds no relative date, a device MUST answer that it does not.

**Tests:** `device/binding-changes-at.test.ts › answers the next start of a day in the zone for a filter and a view that hold a relative date, and nothing for one that holds none`.

### `device/view-filter-backref`

Where the copy holds the named edge type whole, when a caller reads a view whose `query.filter` holds a `backref[<type>]` term, a device MUST list the items the term selects, counting the incoming edges the copy holds without checking that the key may read their from items.

**Reason:** the copy holds every edge of the type, so it answers the term as the server does for a key that reads every from item. No check of each from item is needed because a copy never receives an edge from a from item its key cannot read (`edges/read-id-from`, `edges/read-source-filter`), so each edge it counts is one the key may read.

**Tests:** `device/views.test.ts › answers a backref condition where the copy holds the edge type whole and refuses it where it does not`.

### `device/view-layouts-ignored`

When a caller reads a view that holds a `layouts` setting, a device MUST order and group its items by the view's `sort` and `group` alone.

**Reason:** `layouts` is not a setting a view declares (`views/settings`), so nothing in it is a sort or a group.

**Tests:** `device/views.test.ts › reads a view's sort and ignores layouts stored with it`.

### `device/view-incomplete`

If hydration is incomplete, or its copy is stale, then a device MUST refuse to evaluate a view's items, groups or search with `hydration_incomplete`.

**Reason:** partial or out-of-date items or totals would misrepresent the saved view.

**Tests:** `device/views.test.ts › refuses a partially hydrated view's %s with hydration_incomplete instead of reporting partial totals`, `› refuses a stale copy's view %s with hydration_incomplete while the copy itself still answers`.

## Views written through a copy

### `device/view-write-at-once`

When a caller creates, changes, or deletes a view through a working copy, a device MUST send the write to `POST /views`, `PATCH /views/{id}`, or `DELETE /views/{id}` before the call returns.

**Tests:** `device/view-writes-live.test.ts › creates, changes and deletes through the view door, holding each answer and queueing nothing`.

### `device/view-write-unqueued`

When a caller creates, changes, or deletes a view through a working copy, a device MUST NOT queue the write.

**Tests:** `device/view-writes-live.test.ts › creates, changes and deletes through the view door, holding each answer and queueing nothing`, `› fails every write without a reachable or configured server and queues nothing`.

### `device/view-write-held`

When the server accepts a view create or change, a certified read-back succeeds, and the copy's slice or a pin still takes the item without an intervening purge, a device MUST hold the view's ID, version, state, and settings from that read-back before the call returns, unless the copy already holds a newer item.

**Tests:** `device/view-writes-live.test.ts › creates, changes and deletes through the view door, holding each answer and queueing nothing`, `› holds the server's merge of a stale change to a setting nobody changed`.

### `device/view-write-readback-failed`

If the server accepts a view create or change but its read-back fails, then a device MUST return the accepted write's answer.

**Reason:** a read-back failure does not undo an accepted write; the next catch-up can refresh the held item.

**Tests:** `device/view-writes.test.ts › returns an accepted change when its read-back fails, leaving refresh to a later read`.

### `device/view-create-replay`

When a caller retries a view create with the same settings and idempotency key, a device MUST return the same view ID and version without creating another view.

**Tests:** `device/view-writes-live.test.ts › replays a create with the same idempotency key as one view`.

### `device/view-change-version`

When a caller changes a view through a working copy, a device MUST send the version the caller names with the changed settings.

**Tests:** `device/view-writes-live.test.ts › refuses a stale conflicting change without changing the copy or the server`, `› holds the server's merge of a stale change to a setting nobody changed`.

### `device/view-group-clear`

When a caller changes a view through a working copy with `group` as `null`, a device MUST send it to the server as it was given and hold the view the server answers, so that the copy reads the view ungrouped (`views/group-clear`).

**Reason:** a change replaces the settings it names and cannot remove one, so a copy that left `group` out would never clear it.

**Tests:** `device/view-writes-live.test.ts › clears a view's group with null, holding the ungrouped view the server holds`.

### `device/view-change-conflict`

If the server refuses a view change with `409 version_conflict`, then a device MUST report `server` with status `409` and server code `version_conflict`.

**Tests:** `device/view-writes-live.test.ts › refuses a stale conflicting change without changing the copy or the server`.

### `device/view-write-refused-kept`

If the server refuses a view change or delete, then a device MUST preserve the view the working copy held before the call.

**Tests:** `device/view-writes-live.test.ts › refuses a stale conflicting change without changing the copy or the server`, `› preserves a revoked view when its change is refused and permits its deletion`, `› reports a query refusal without changing a held view`, `› reports missing system.view write access for every view write and preserves the copy`.

### `device/view-delete-held`

When the server accepts a view delete through a working copy that has not been replaced while the request was in flight, a device MUST remove the held view before the call returns.

**Tests:** `device/view-writes-live.test.ts › creates, changes and deletes through the view door, holding each answer and queueing nothing`, `› preserves a revoked view when its change is refused and permits its deletion`.

### `device/view-delete-gone`

If the server refuses a view delete because the view is already gone, then a device MUST report `not_found` with server code `item_not_found`.

**Tests:** `device/view-writes-live.test.ts › refuses a second delete as item_not_found with nothing queued`.

### `device/view-change-revoked`

If the server refuses a change to a revoked view with `invalid_transition`, then a device MUST report `validation` with server code `invalid_transition`.

**Tests:** `device/view-writes-live.test.ts › preserves a revoked view when its change is refused and permits its deletion`.

### `device/view-write-query-refused`

If the server refuses a view's query with `validation_error`, then a device MUST report `validation` with server code `validation_error`.

**Tests:** `device/view-writes-live.test.ts › reports a query refusal without changing a held view`.

### `device/view-write-forbidden`

If the server refuses a view create, change, or delete because the caller lacks write access to `system.view`, then a device MUST report `forbidden` with server code `type_not_permitted`.

**Tests:** `device/view-writes-live.test.ts › reports missing system.view write access for every view write and preserves the copy`.

### `device/view-write-offline`

If a view write through a working copy cannot reach the configured server, then a device MUST refuse it with `network`.

**Tests:** `device/view-writes-live.test.ts › fails every write without a reachable or configured server and queues nothing`.

### `device/view-write-no-server`

While no server is configured for a working copy, a device MUST refuse a view create, change, or delete with `no_server`.

**Tests:** `device/view-writes-live.test.ts › fails every write without a reachable or configured server and queues nothing`.

## Folders, read and written from a copy

A working copy reads a `system.folder` that its slice or a pin takes, answers a list or a search in it, and writes its settings through the folder operations.

### `device/folder-system-tier`

Where a slice names a `system.*` type, a device MUST hold that type's items at either tier.

**Reason:** the server gives a `system.folder` the `library` tier, which says nothing about it, and a copy of the feed still needs the folders it shows.

**Tests:** `device/folder-settings-live.test.ts › holds the folders a slice names, at either tier`.

### `device/folder-read`

When a caller reads a folder the copy holds, a device MUST answer its state and its settings, whether the folder is active or revoked.

**Reason:** an app shows every folder a person made by its title, a revoked one among them.

**Tests:** `device/folder-settings-live.test.ts › holds the folders a slice names, at either tier`, `› creates, changes and revokes at once, holding the answer and queueing nothing`.

### `device/folder-list`

When a caller lists or searches in a folder, a device MUST answer the items of the query's types and their subtypes, in the tiers the query holds, in the states it names or `active` and `archived` where it names none, that its `filter` matches, and no hidden item (`items/hidden-types`).

**Reason:** an app uses the same query settings as the folder on disk (`folder-setup/search-match`). The credential's source filter also applies to the app's listing (`device/view-folder-unlisted-pin`).

**Tests:** `device/folder-settings-live.test.ts › lists and searches in a folder what the folder's query holds`.

### `device/folder-list-beneath`

Where the copy holds `parent-of` whole, when a caller lists in a folder whose query names `beneath` an item, a device MUST answer the items that `beneath` holds, the named item among them.

**Tests:** `device/folder-settings-live.test.ts › refuses a folder query its slice cannot answer whole, and a folder it does not hold`.

### `device/folder-unanswerable`

If the copy's slice does not take every type and tier that a folder's query can hold, or the query names `beneath` while the copy does not hold `parent-of` whole, then a device MUST refuse a list or a search in that folder `invalid`.

**Reason:** answered from part of the folder, a list reads as the whole of it, which is the wrong answer hardest to notice.

**Tests:** `device/folder-settings-live.test.ts › refuses a folder query its slice cannot answer whole, and a folder it does not hold`.

### `device/folder-unanswerable-named`

If a device refuses a list in a folder because its slice cannot answer the folder's query, then a device MUST name in the refusal the type, the tier or `parent-of` that the slice lacks.

**Reason:** the remedy is a hydration with what is named.

**Tests:** `device/folder-settings-live.test.ts › refuses a folder query its slice cannot answer whole, and a folder it does not hold`.

### `device/folder-list-revoked`

If a folder is revoked, then a device MUST refuse a list or a search in it `invalid`, naming it revoked.

**Reason:** a revoked folder has no settings to follow.

**Tests:** `device/folder-settings-live.test.ts › creates, changes and revokes at once, holding the answer and queueing nothing`.

### `device/folder-list-not-folder`

If the item a list in a folder names is not a `system.folder`, then a device MUST refuse the list `invalid`, naming `system.folder`.

**Tests:** `device/folder-settings-live.test.ts › refuses a folder query its slice cannot answer whole, and a folder it does not hold`.

### `device/folder-not-held`

If the copy does not hold a folder, then a device MUST refuse a list or a search in it `not_found`, with `not_held` as the envelope's `local` code.

**Reason:** the remedy is to hold the folder, by a pin or by naming `system.folder` in the slice, not to change the slice's types.

**Tests:** `device/folder-settings-live.test.ts › refuses a folder query its slice cannot answer whole, and a folder it does not hold`.

### `device/folder-write-at-once`

When a caller creates, changes or revokes a folder through a working copy, a device MUST send the write to `POST /folders`, `PATCH /folders/{id}` or `POST /folders/{id}/revoke` before the call returns.

**Reason:** the folder operations are the only ones that write a `system.folder` (`items/system-types`), and a drain sends to the item operations, so a folder write kept for later would wait on an operation no drain reaches.

**Tests:** `device/folder-settings-live.test.ts › creates, changes and revokes at once, holding the answer and queueing nothing`.

### `device/folder-write-unqueued`

When a caller creates, changes or revokes a folder through a working copy, a device MUST NOT queue the write.

**Tests:** `device/folder-settings-live.test.ts › creates, changes and revokes at once, holding the answer and queueing nothing`.

### `device/folder-write-offline`

If a folder write through a working copy cannot reach the server, then a device MUST refuse it `network`, leaving nothing queued.

**Reason:** a caller told nothing failed would believe the folder made, and a write kept for later would be sent by no drain.

**Tests:** `device/folder-settings-live.test.ts › refuses settings no folder follows before anything is sent, and fails offline with nothing kept`.

### `device/folder-write-backref`

If folder settings sent through a working copy carry a `backref` condition or a relative date (`search-and-filters/relative-form`), then a device MUST refuse them `invalid` before anything is sent.

**Reason:** the server refuses both in a folder's query (`items/folder-setting-followable`), and a device says so before sending, with no server to reach.

**Tests:** `device/folder-settings-live.test.ts › refuses settings no folder follows before anything is sent, and fails offline with nothing kept`.

### `device/folder-write-grammar`

If folder settings sent through a working copy carry a `filter` the listing grammar refuses, a default tag the server refuses or a `first_placement` directory the server refuses, then a device MUST refuse them `validation` before anything is sent.

**Reason:** the server refuses such a filter (`items/folder-setting-invalid`) and such a directory (`items/folder-setting-followable`), and a default tag the server refuses on an item would be refused on every new file the folder makes.

**Tests:** `device/folder-settings-live.test.ts › refuses settings the server would refuse, or defaults its query would not hold, before anything is sent`.

### `device/folder-write-defaults`

If folder settings sent through a working copy name a default type or a default tier that the folder's query does not hold, then a device MUST refuse them `invalid` before anything is sent.

**Reason:** a new file made with such a default would fall outside its own folder (`folder-documents/default-search-refusal`), and the server takes the settings.

**Tests:** `device/folder-settings-live.test.ts › refuses settings the server would refuse, or defaults its query would not hold, before anything is sent`.

### `device/folder-change-as-stands`

When a caller changes a folder the copy holds, a device MUST check the settings as they will stand after the change.

**Reason:** a change to the defaults alone can be one the query they stand beside does not hold.

**Tests:** `device/folder-settings-live.test.ts › refuses settings the server would refuse, or defaults its query would not hold, before anything is sent`.

### `device/folder-write-held`

When a folder operation accepts a write and the copy's slice or a pin takes the item, a device MUST hold the item as the server answers it before the call returns.

**Reason:** an app that made a folder shows it at once.

**Tests:** `device/folder-settings-live.test.ts › creates, changes and revokes at once, holding the answer and queueing nothing`.

## Tables a device holds

A device holds a table as its slice holds an item: an app names a table by a type, as a slice names a type, and the table's name, and the device holds that table of each item its copy holds. A table it holds is held whole, or not at all. The fixtures run the device in `device/tables-live.test.ts`.

### `device/table-hold`

When an app holds a table by a type and a name, a device MUST hold the table of that name of each item its copy holds whose type the type names, as a slice's type names it, and declares the table.

**Tests:** `device/tables-live.test.ts › holds the table of each item of the type it names, and no table it was not asked to hold`.

### `device/table-hold-own`

When an app holds the table `table` by `core.table`, or by a type below it, a device MUST hold the table that each item its copy holds of a type the type names keeps (`tables/own-table-listed`).

**Tests:** `device/table-writes-live.test.ts › holds, fills, follows, reads and writes the table an item keeps, by the item's columns as they last changed`.

### `device/table-own-columns`

When a device judges a row write to, or answers a read from the copy of, the table an item of `core.table` or of a type below it keeps, a device MUST take the table's columns from the item's `columns` as the copy holds them.

**Reason:** the columns are the item's data, so they change with the item, and the server judges the next batch by them (`tables/own-rows-follow`).

**Tests:** `device/table-writes-live.test.ts › holds, fills, follows, reads and writes the table an item keeps, by the item's columns as they last changed`.

### `device/table-own-order`

When a device answers a read from the copy of the rows of the table an item keeps, with no `sort`, a device MUST order them by the item's `order` as the copy holds it (`tables/own-order`).

**Tests:** `device/table-own-order-live.test.ts › reads an item's own table from the copy in the order it names, as it changes, offline too`.

### `device/table-own-order-stored`

When a device answers a read from the copy of the rows of the table an item keeps, with no `sort`, and the item's `order` as the copy holds it is under `tables/own-order-stored`, a device MUST order the rows by `id`.

**Tests:** `device/table-own-order-live.test.ts › reads the rows of a stored order that names no column as they were made`.

### `device/table-hold-only`

A device MUST NOT hold a row of a table no app has held.

**Reason:** a phone may hold the Steps item without ten years of steps.

**Tests:** `device/tables-live.test.ts › holds the table of each item of the type it names, and no table it was not asked to hold`.

### `device/table-hold-unknown`

If an app holds a table that no type the copy's catalog holds under the type it names declares or keeps under `device/table-hold-own`, then a device MUST refuse it `invalid`, naming the table.

**Tests:** `device/tables-live.test.ts › refuses to hold a table no type it names declares`.

### `device/table-let-go`

When an app lets go of a table it held, a device MUST remove the rows it holds of that table.

**Tests:** `device/tables-live.test.ts › removes the rows of a table it lets go of, and of an item that is purged`.

## How a device fills a table

### `device/table-fill`

When a device starts to hold a table of an item, a device MUST read the table's rows from the server by `id`, a page of at most 1000 rows at a time, until a page answers no `next_cursor`.

**Tests:** `device/tables-live.test.ts › fills a table whole across pages, and answers it from the copy with the server out of reach`.

### `device/table-fill-when`

When a catch-up has applied the events it read, when a follow has no frame waiting, and when an app holds a table, a device MUST fill each table it holds that is not whole.

**Reason:** a hydration reports once its items are whole; the tables of those items fill at the catch-up or follow after it.

**Tests:** `device/tables-live.test.ts › fills a table whole across pages, and answers it from the copy with the server out of reach`, `› applies each rows.changed a follow reads, rows put, patched and deleted`, `› fills a table again each time a follow sees it come back within the cap`, `› fills a table held while a follow holds the stream, with no event to wake the follow, and tells the follow's caller it filled it`.

### `device/table-fill-waited-for`

If a hydration, a catch-up or a follow starts on a working copy while a fill that an app started, by holding a table or by asking for its tables to be filled, is under way, then a device MUST wait for that fill to end, rather than refuse the call or end it because of the fill.

**Reason:** the fill moves no cursor and is the app's own call, so no caller has started two calls that move the cursor. A follow refused here leaves a watch failed until the next hydration or catch-up (`device/watch-failed-holds`).

**Tests:** `device/tables-live.test.ts › waits for a hold's fill, then follows, when a follow starts while the fill runs`, `› waits for a hold's fill, then %s, when one starts while the fill runs`, `device/binding-watch-calls.test.ts › keeps a watch following when a table hold fills as the watch takes its stream back after a catch-up`.

### `device/table-fill-waited-then`

When a fill that a call waited for under `device/table-fill-waited-for` ends, a device MUST answer the call as it would if the call had started at that moment.

**Reason:** another hydration, catch-up or follow may have taken the stream first, and two calls that move the cursor are still one too many.

**Tests:** `device/tables-live.test.ts › waits for a hold's fill, then follows, when a follow starts while the fill runs`, `› waits for a hold's fill, then %s, when one starts while the fill runs`.

### `device/table-fill-wait-stopped`

If a caller stops a hydration, a catch-up or a follow while it waits under `device/table-fill-waited-for`, then a device MUST end it as its stop ends it, having sent nothing and left the copy as it was.

**Tests:** `device/binding-follow.test.ts › ends a %s stopped while it waits for a hold's fill as its stop ends it, having asked the server nothing`.

### `device/table-fill-asked-while-held`

If an app asks a device to fill its tables while a hydration, a catch-up, a follow or another fill holds the working copy's stream, then a device MUST answer at once that it filled no table and leave every table as it was, rather than refuse the call or wait for the stream.

**Reason:** a follow holds the stream for as long as it follows, so a refusal would leave an app that keeps its copy live unable to ask for a fill, and a fill moves no cursor. Each table that is not whole stays for a later follow, catch-up or fill (`device/table-fill-when`): a follow or a catch-up fills it, and a hydration fills none. An app that needs the result reads the held tables, or asks again once the holder ends.

**Tests:** `device/tables-live.test.ts › leaves its tables to the follow, answering null, when asked to fill them while a follow holds the stream`.

### `device/table-fill-failed`

If the server answers a read a device makes to fill one table with an error about that read, such as a `5xx` answer or a refusal, then a device MUST go on to fill its other tables before it reads that table again.

**Reason:** one table whose read keeps failing would otherwise hold back every table after it.

**Tests:** `device/tables-live.test.ts › fills every other table, and ends no catch-up or follow, while one table's page read keeps failing`.

### `device/table-fill-failed-carries-on`

When a device has left a table unfilled under `device/table-fill-failed`, a device MUST go on with the catch-up or the follow whose fill it was.

**Tests:** `device/tables-live.test.ts › fills every other table, and ends no catch-up or follow, while one table's page read keeps failing`.

### `device/table-fill-failed-after-events`

If the fill of the tables a device holds that follows a catch-up whose events have committed fails because the server cannot be reached, then a device MUST answer the catch-up as having succeeded, with the cursor of those events.

**Reason:** the events are committed, so an error would tell a caller that took them to skip the refresh for them, and the tables the fill left owed are filled by the next catch-up or follow. A failure that does not say the server is out of reach, such as a refused credential or an expired copy, is still the catch-up's error, because success would claim what the device does not know.

**Tests:** `device/tables-live.test.ts › answers a catch-up whose events committed as succeeded, naming the failure in tables, when its fill cannot reach the server`.

### `device/table-fill-failed-named`

If the fill of the tables a device holds that follows a catch-up whose events have committed fails because the server cannot be reached, then a device MUST name the failure in `tables.failure` of the catch-up's answer.

**Reason:** `tables` is where a caller reads whether the tables are whole, and a catch-up that answered success without it would claim they are.

**Tests:** `device/tables-live.test.ts › answers a catch-up whose events committed as succeeded, naming the failure in tables, when its fill cannot reach the server`.

### `device/table-fill-failed-again`

While a device holds a stream open, when it has left a table unfilled under `device/table-fill-failed`, a device MUST read the table again on that stream once a wait has passed that starts at 30 seconds and doubles after each failure in a row, up to 10 minutes.

**Reason:** a short `5xx` would otherwise leave the table read from the server rather than the copy until the stream ends, which can be hours, and a read that keeps failing would cost a request each time the stream is idle.

**Tests:** `device/tables-live.test.ts › fills a table again on the same stream once a read that failed for it is answered, after 30 seconds and then twice as long`.

### `device/table-fill-reach`

When a device reads a table's size or its rows to hold them, a device MUST send the read as a conditional read under the copy's reach (`reach.md`).

**Reason:** a key narrowed between two pages of a fill would otherwise leave the device holding rows as an earlier reach answered them, with references the key may no longer read; the read under the reach ends the copy instead (`device/reach-changed`).

**Tests:** `device/tables-live.test.ts › expires its copy when its key narrows between two pages of a fill, and holds the rows withheld once it fills again`.

### `device/table-fill-report`

When a catch-up ends on its live marker, a device MUST report in `tables` how many tables its fill left `whole`, found past the cap as `online`, left `unfilled` and left because its fill `failed`, the last such `failure`, and the `pages` and `rows` it read.

**Tests:** `device/tables-live.test.ts › reads a table past the cap from the server, holding none of its rows, and holds it whole once a delete brings it within`, `› fills every other table, and ends no catch-up or follow, while one table's page read keeps failing`, `device/catch-up.test.ts › reports what a catch-up carried, and refuses one that stopped short`.

### `device/table-fill-resumes`

When a fill was cut off, a device MUST carry it on from the page after the last page it took, keeping the rows the pages it took brought.

**Tests:** `device/tables-live.test.ts › carries on a fill cut off at a page from the page after the last one it took`.

### `device/table-filling-online`

While a device has not read every page of a table it holds, a device MUST answer a read of the table from the server.

**Reason:** a table is held whole or not at all, so a total the copy answers is never the total of part of a table.

**Tests:** `device/tables-live.test.ts › carries on a fill cut off at a page from the page after the last one it took`.

### `device/table-cap`

If the server answers that a table holds more than 100000 rows or more than 67108864 bytes, then a device MUST NOT hold a row of the table.

**Reason:** a bigger table is read online, so a device's store does not grow without bound with one table.

**Tests:** `device/tables-live.test.ts › reads a table past the cap from the server, holding none of its rows, and holds it whole once a delete brings it within`.

### `device/table-cap-passed`

When the rows a device holds of a table pass 100000, or their values pass 67108864 bytes as JSON, a device MUST remove every row it holds of the table.

**Tests:** `device/tables-live.test.ts › reads a table past the cap from the server, holding none of its rows, and holds it whole once a delete brings it within`.

### `device/table-cap-again`

When a `rows.changed` deletes a row of a table a device holds no row of because of its size, a device MUST judge the table against the cap again, by the size the server answers for it.

**Tests:** `device/tables-live.test.ts › reads a table past the cap from the server, holding none of its rows, and holds it whole once a delete brings it within`, `› fills a table again each time a follow sees it come back within the cap`.

## Applying rows.changed

### `device/table-apply`

When a device's stream sends `rows.changed` for a table the device holds, a device MUST hold each row the event carries with `values`, with those values and with the event's `last_activity_at` as its `updated_at`.

**Tests:** `device/tables-live.test.ts › applies each rows.changed a follow reads, rows put, patched and deleted`, `› applies the rows.changed of an undo and of its redo as any batch`.

### `device/table-apply-delete`

When a device's stream sends `rows.changed` for a table the device holds, a device MUST remove each row the event marks `deleted`.

**Tests:** `device/tables-live.test.ts › applies each rows.changed a follow reads, rows put, patched and deleted`, `› applies the rows.changed of an undo and of its redo as any batch`.

### `device/table-apply-ids`

When a device's stream sends `rows.changed` with `values_included` `false` for a table the device holds, a device MUST read the rows it names from the server and hold each as the server answers it, removing each the server no longer holds.

**Reason:** an event past its byte cap carries ids alone (`tables/rows-event-cap`).

**Tests:** `device/tables-live.test.ts › reads the rows a rows.changed names without values, and removes those the server no longer holds`.

### `device/table-withheld`

When the server answers a row, or sends it in `rows.changed`, naming columns in `withheld`, a device MUST hold the row without a value for those columns and answer it with the same `withheld`.

**Reason:** a device never holds a value its key may not read.

**Tests:** `device/tables-live.test.ts › holds a row without the value withheld from its key, and answers it withheld`.

### `device/table-named-purged`

When an item is purged that a value of a row a device holds names, a device MUST read the row from the server again and hold it as the server answers it.

**Reason:** once no item holds the id, the server withholds it from every key that may not read every type (`tables/rows-item-gone`), whether or not the copy held the item.

**Tests:** `device/tables-live.test.ts › answers a row naming a purged item as the server does, withheld unless its key reads every type`.

### `device/table-named-purged-told`

While a device holds a stream open, when reading rows again under `device/table-named-purged` changes a table the device holds, a device MUST tell its caller `rows.changed` with the table's item.

**Reason:** the purged item is often outside the copy, so the purge's own event tells the caller nothing of the rows that changed.

**Tests:** `device/tables-live.test.ts › tells a follow rows.changed for each table that reading rows again after a purge changes`.

### `device/table-read-gone`

If the server answers `404 item_not_found` or `404 table_not_found` to a read a device makes to hold a table's rows, then a device MUST remove the rows it holds of that table.

**Reason:** under the copy's reach the answer is certified, so the rows are no longer the server's to give; a later event or catalog says why.

**Tests:** `device/tables-live.test.ts › carries on past a rows.changed without values whose item is purged before it reads the rows`.

### `device/table-read-gone-carries-on`

When a device has removed a table's rows under `device/table-read-gone` while it applies a `rows.changed`, a device MUST go on to apply the events after it.

**Tests:** `device/tables-live.test.ts › carries on past a rows.changed without values whose item is purged before it reads the rows`.

### `device/table-read-failed`

If the server answers a read a device makes of the rows a `rows.changed` names, or of rows again under `device/table-named-purged`, with an error under the contract other than `401`, `429` or one `device/table-read-gone` covers, such as a `5xx` answer or a `403` refusal, then a device MUST remove the rows it holds of that table and fill it again from its first page.

**Reason:** the rows it holds may be stale, or hold a value its key may no longer read, and a read that keeps failing would otherwise hold back every event after it. A fill that fails leaves the table unfilled under `device/table-fill-failed`.

**Tests:** `device/tables-live.test.ts › empties a table whose rows a rows.changed names it cannot read, fills it again, and applies the events after it`, `› empties a table it cannot read again after a purge, fills it again, and goes on following`.

### `device/table-read-failed-carries-on`

When a device has removed a table's rows under `device/table-read-failed`, a device MUST go on to apply the events after it.

**Tests:** `device/tables-live.test.ts › empties a table whose rows a rows.changed names it cannot read, fills it again, and applies the events after it`, `› empties a table it cannot read again after a purge, fills it again, and goes on following`.

### `device/table-gap`

When a device's copy expires or goes stale, a device MUST remove every row it holds and fill each table it holds again from its first page.

**Reason:** the events the copy missed are not there to apply, so the device reads the table again rather than guess what changed.

**Tests:** `device/tables-live.test.ts › fills its tables again when its cursor ages out, with the rows changed meanwhile`.

### `device/table-item-gone`

When an item a device holds a table of is purged or leaves the copy, a device MUST remove the rows it holds of the item.

**Tests:** `device/tables-live.test.ts › removes the rows of a table it lets go of, and of an item that is purged`.

### `device/table-gone`

When a catch-up or a held stream reaches the head with nothing lost (`device/expire-write-lost`, `device/expire-rows-lost`), and the catalog the device holds does not declare a table it holds of an item, a device MUST remove the rows it holds of that table.

**Reason:** the catalog alone does not say why the table is gone: the owner removed it, or the server was restored to before the type declared it. The log does. A restored server holds another event at the copy's cursor, a log that ends behind it, or no event of a write this device made, and the device finds each before the head, while it still holds the rows to keep (`device/restored-rows-undeclared`). Until then the device refuses a read of the table, as its catalog declares none, and an app that lets go of another table takes none of its rows.

**Tests:** `device/tables-live.test.ts › removes the rows of a table its type no longer declares`, `device/server-restored-catalog-live.test.ts › removes the rows of a table its type stops declaring, whether an event had shown them or not, and queues nothing then or once the table is back`, `› keeps the rows of the table where the app lets go of another before a stream finds the restore`.

## Reading a table on a device

### `device/table-read-held`

When a device answers a read of a table's rows, a row or a table's totals, a device MUST carry `held`, `true` where it answered from the copy and `false` where it answered from the server.

**Tests:** `device/tables-live.test.ts › fills a table whole across pages, and answers it from the copy with the server out of reach`, `› reads a table past the cap from the server, holding none of its rows, and holds it whole once a delete brings it within`.

### `device/table-read-shape`

When a device answers a read of a table's rows, a row or a table's totals from the copy, a device MUST answer the members the server's door answers for the same rows, beside `held`.

**Reason:** an app reads a table one way, whether the device holds it or not.

**Tests:** `device/tables-live.test.ts › pages, filters, sorts and totals from the copy as the server does`.

### `device/table-read-rules`

When a device answers a read of a table from the copy, a device MUST select, order, page and total the rows as `tables/rows-filter`, `tables/rows-sort`, `tables/rows-page`, `tables/rows-default-order`, `tables/totals-meaning`, `tables/totals-own-type` and `tables/totals-empty` say.

**Tests:** `device/tables-live.test.ts › pages, filters, sorts and totals from the copy as the server does`, `› reads a table in its declared order from the copy as the server does`.

### `device/table-read-cursor-short`

When a device answers a page of a table's rows from the copy with a `next_cursor`, a device MUST make the cursor only of letters, digits, `-` and `_`, beginning with a letter, and of at most 100 characters when the rows' sort value is no longer than 24 characters.

**Reason:** a person copies a cursor from a screen into the next command as a separate argument, which a command line reads as a flag if it begins with `-`, and a long one is hard to copy and to read. A cursor holds the sort value of the row it follows.

**Tests:** `device/tables-live.test.ts › pages, filters, sorts and totals from the copy as the server does`.

### `device/table-read-refused`

If a read of a table the copy holds names a `limit`, `filter`, `sort`, `cursor` or `columns` the server would refuse, then a device MUST refuse it `validation` with the code `validation_error`, naming it.

**Tests:** `device/tables-live.test.ts › refuses from the copy what the server refuses`, `› refuses from the copy a columns list the server refuses, naming columns`.

### `device/table-read-columns`

When a read of a table's rows or of a row names `columns`, a device MUST answer the rows as `tables/rows-columns`, `tables/rows-columns-repeated`, `tables/rows-columns-withheld`, `tables/rows-columns-withheld-unnamed` and `tables/rows-columns-selection` say, from the copy and from the server alike.

**Reason:** an app reads a table one way, whether the device holds it or not.

**Tests:** `device/tables-live.test.ts › answers only the columns named from the copy as the server does, a withheld column named in withheld only when it is named`, `› asks the server for the columns when the copy does not hold the table`.

### `device/table-read-columns-cursor`

When a read of a table's rows from the copy continues a listing by a `cursor`, a device MUST take the cursor whether or not the page that answered it named `columns`, and whether or not the read that continues it does, as `tables/rows-columns-cursor` says.

**Tests:** `device/tables-live.test.ts › continues a cursor from the copy whether or not the page that answered it or the read that continues it names columns`.

### `device/table-read-bin`

While an item a device holds a table of is in the bin, a device MUST answer a read of the table from the server.

**Reason:** the server answers the rows of an item in the bin as it answers the item (`tables/rows-bin-read`), and the device keeps the rows it holds, or fills the table again, for when the item comes back.

**Tests:** `device/tables-live.test.ts › answers the table of an item in the bin from the server, and from the copy once it is back`.

### `device/table-groups-held`

When a device answers totals by group of a table, a device MUST carry `held`, `true` where it answered from the copy and `false` where it answered from the server.

**Reason:** a table past the cap, or not yet held whole, is grouped by the server, and an app can say which answer it shows.

**Tests:** `device/table-groups-live.test.ts › groups a table it holds whole from the copy as the server groups it`, `› groups a table past the cap through the server`.

### `device/table-groups-rules`

When a device answers totals by group from the copy, a device MUST answer the `row_count`, `totals` and `groups` that `tables/groups-whole`, `tables/groups-totals`, `tables/groups-nested`, `tables/groups-order`, `tables/groups-equal-numbers`, `tables/groups-null`, `tables/groups-withheld`, `tables/groups-withheld-key`, `tables/groups-bucket`, `tables/groups-zone`, `tables/groups-own-date`, `tables/groups-instant` and `tables/groups-datetime-date` say, beside `held`.

**Reason:** an app groups a table one way, whether the device holds it or not. A copy records no references, so it cannot tell an ID written to a column of type `item` from an ID-shaped text a forced change left there, and keys both, where the server answers the second under `null` (`tables/groups-item-recorded`). That key reveals nothing: the copy holds the value only because the server's row read showed it to the same key.

**Tests:** `device/table-groups-live.test.ts › groups a table it holds whole from the copy as the server groups it`.

### `device/table-groups-unsent`

While a `write_rows` write is waiting, a device MUST group the rows of a table it holds whole as the write's operations leave them.

**Reason:** a total shows the person's edit at once, as a page of rows does (`device/table-write-shown`).

**Tests:** `device/table-groups-live.test.ts › groups the rows a waiting write leaves`.

### `device/table-groups-zone`

If a read of totals by group names no `time_zone`, then a device MUST bucket a `datetime` by its date in the device's time zone, from the copy and from the server.

**Reason:** a person reading their own device expects the month an entry fell in where they are, and the copy and the server then agree.

**Tests:** `device/table-groups-live.test.ts › buckets a datetime in the device's time zone when the read names none`.

### `device/table-groups-refused`

If a read of totals by group of a table the copy holds names a `group`, `filter` or `time_zone` the server would refuse, or meets more than 1000 groups, then a device MUST refuse it `validation` with the code `validation_error`, naming the field, without asking the server.

**Reason:** an app learns from the copy what it would learn from the server, and a refusal costs no request.

**Tests:** `device/table-groups-live.test.ts › refuses from the copy what the server refuses`.

## Writing a table on a device

An app writes a table on a device as `POST /items/{id}/tables/{table}/rows` takes a batch (`tables.md`, "Writing rows"): one write is a batch of `put`, `patch` and `delete` operations for one table of one item, queued as a `write_rows` write (`queue-and-verdicts.md`, "Row writes"). A write is waiting while it has no verdict or is `blocked`. Where the device holds the table whole, it lays each waiting write over the rows it holds. The fixtures run the device in `device/table-writes-live.test.ts`.

### `device/table-write-queued`

When an app writes rows to a table of an item its copy holds, a device MUST queue the batch as one `write_rows` write before the call returns.

**Tests:** `device/table-writes-live.test.ts › queues a write to a table it holds whole and answers it from the copy at once, before any drain`.

### `device/table-write-unheld-item`

If an app writes rows to a table of an item its copy does not hold, then a device MUST refuse the write `not_found` with the code `item_not_found`.

**Reason:** the table a write names is judged against the item's type, which only an item the copy holds gives.

**Tests:** `device/table-writes-live.test.ts › refuses a write to an item the copy does not hold or a table its item does not have`.

### `device/table-write-undeclared`

If an app writes rows to a table that the item does not have, by its type in the copy's catalog or by its own `columns` (`tables/own-table-listed`), then a device MUST refuse the write `not_found` with the code `table_not_found`.

**Tests:** `device/table-writes-live.test.ts › refuses a write to an item the copy does not hold or a table its item does not have`.

### `device/table-write-judged`

If the server would refuse an operation of a batch under `tables/rows-operations-required`, `tables/rows-batch-limit`, `tables/rows-op-refused`, `tables/rows-id-refused`, `tables/rows-op-member-refused`, `tables/rows-values-refused`, `tables/rows-unknown-column`, `tables/rows-value-rules`, `tables/rows-row-limit` or `tables/rows-required`, and the device can tell, then a device MUST refuse the write `validation` with the code `validation_error`, naming the operation.

**Reason:** the device holds the table's columns and the rows it holds, so a write the server cannot take is refused while the person who made it is still there. The rules of a batch and the size of a row are the server's own (`marfa-rules`), so the two never differ.

**Tests:** `device/table-writes-live.test.ts › refuses a write whose operations the server would refuse, naming the operation`, `› refuses a row over the size limit and a put without a required column, as the server does, queueing nothing`.

### `device/table-write-expect-refused`

If an operation of a row write names `expect`, then a device MUST refuse the write `validation` with the code `validation_error`, naming `operations.<index>.expect`.

**Reason:** a device judges a write against the rows it holds and reports a value it replaced as `conflicted` after the server takes it (`queue-and-verdicts/rows-conflicted`), so it never sends `expect`; a patch the server refused `row_changed` would be work the person loses. A delete holds nothing the person typed, and names a `version` instead (`device/table-write-delete-version`). A tool that must not overwrite what it read writes to the server, where `tables/rows-expect-changed` holds.

**Tests:** `device/table-writes-live.test.ts › refuses a write naming expect, naming the operation, queueing nothing`.

### `device/table-write-limit-message`

If a device refuses an operation of a write under `tables/rows-row-limit`, then a device MUST say in the refusal what `tables/rows-row-limit-message` says the server's refusal says.

**Reason:** the size of a row is judged by one rule on the device and on the server, so a person gets the same way past it.

**Tests:** `device/table-writes-live.test.ts › refuses a row over the size limit and a put without a required column, as the server does, queueing nothing`.

### `device/table-write-size-unjudged`

If a device cannot tell the size of the row a `patch` leaves, because it does not hold the row, then a device MUST queue the write for the server to judge.

**Reason:** a device never refuses what the server might take.

**Tests:** `device/table-writes-live.test.ts › queues a patch of a row the copy does not hold for the server to judge its size`.

### `device/table-write-required-unjudged`

If a device cannot tell whether a row it does not hold keeps a value the writing key may not read, then a device MUST queue every `put` of that row in a batch that leaves out a required column of type `item`, up to a `delete` of the row in the batch.

**Reason:** a device never refuses what the server might take, and what one operation of a batch leaves out the next leaves out as well.

**Tests:** `device/table-writes-live.test.ts › queues each put of a batch that leaves out a required item column of a row the copy does not hold, for the server to keep what the key may not read`.

### `device/table-write-withheld`

If an operation of a batch names in `values` a column that the row the device holds names in `withheld`, then a device MUST refuse the write `forbidden`, naming the operation and the column.

**Reason:** the server refuses it (`tables/rows-withheld-write`), and the copy holds no value for the column to show.

**Tests:** `device/table-writes-live.test.ts › refuses a write naming a column the row it holds withholds`.

### `device/table-write-refused-unqueued`

When a device refuses a row write under `device/table-write-unheld-item`, `device/table-write-undeclared`, `device/table-write-judged`, `device/table-write-expect-refused` or `device/table-write-withheld`, a device MUST NOT queue it.

**Tests:** `device/table-writes-live.test.ts › refuses a write to an item the copy does not hold or a table its item does not have`, `› refuses a write whose operations the server would refuse, naming the operation`, `› refuses a write naming expect, naming the operation, queueing nothing`, `› refuses a write naming a column the row it holds withholds`.

### `device/table-write-shown`

While a `write_rows` write is waiting, a device MUST answer a read of a table it holds whole with the rows as the write's operations leave them under `tables/rows-put-replace`, `tables/rows-patch`, `tables/rows-patch-clear`, `tables/rows-delete` and `tables/rows-in-order`.

**Reason:** an app shows the person their edit at once, whether or not the server can be reached.

**Tests:** `device/table-writes-live.test.ts › queues a write to a table it holds whole and answers it from the copy at once, before any drain`, `› lays a waiting write back over each rows.changed it applies beneath it`, `› shows a write queued once the answered ones are cleared over the row they left`.

### `device/table-write-updated-at`

When a device answers a row that a waiting write changed, a device MUST answer as its `updated_at` the time the latest such write was queued.

**Tests:** `device/table-writes-live.test.ts › queues a write to a table it holds whole and answers it from the copy at once, before any drain`.

### `device/table-write-over-server`

When a device takes a row from the server into a table it holds whole, from a `rows.changed` or a read of the rows one names, a device MUST lay every waiting `write_rows` write to that row back over it.

**Tests:** `device/table-writes-live.test.ts › lays a waiting write back over each rows.changed it applies beneath it`.

### `device/table-write-over-fill`

When a fill leaves a table whole, a device MUST lay every waiting `write_rows` write to the table over its rows.

**Tests:** `device/table-writes-live.test.ts › lays writes queued before it held a table over the rows once the table fills`.

### `device/table-write-not-held`

When an app writes rows to a table that the device does not hold whole, a device MUST queue the write without changing a row it holds.

**Reason:** a table is held whole or not at all, so a read of it goes to the server (`device/table-filling-online`), which takes the write once the queue drains.

**Tests:** `device/table-writes-live.test.ts › queues a write to a table it does not hold, or holds past the cap, without a copy, and reads the table from the server`.

### `device/table-write-own-item`

When a device holds a table of an item whose create from this device is waiting, a device MUST hold the table whole with no rows, without reading the server.

**Reason:** the server holds no rows of an item it has not taken, so the rows this device writes to it are its only rows, and they show while the device is offline.

**Tests:** `device/table-writes-live.test.ts › holds the table of an item it created offline whole, shows the rows written to it, and sends them once the create is accepted`.

### `device/table-write-accepted-kept`

When a `write_rows` write is accepted with a `batch`, a device MUST keep its operations laid over the rows it changed until the device applies the `rows.changed` naming that `batch`.

**Reason:** a `rows.changed` the server sent before the batch, applied after its answer, would otherwise show the write undone until the batch's own event arrived.

**Tests:** `device/table-writes-live.test.ts › keeps an accepted write over a rows.changed the server sent before it and applied after its answer`.

### `device/table-write-accepted-unchanged`

When a `write_rows` write is accepted, a device MUST hold each row whose operations in the batch the server answered `unchanged` or `absent` as those operations leave it.

**Reason:** the server already held the row as the write leaves it, and announces no change for it (`tables/rows-put-repeat`), so nothing else would bring the row the write shows.

**Tests:** `device/table-writes-live.test.ts › holds a row an accepted write left unchanged as the write left it`.

### `device/table-write-refused-shown`

When a `write_rows` write is refused or `dead`, a device MUST answer the rows it named as the server last gave them, with the waiting writes laid over them.

**Reason:** the server wrote none of a refused batch (`tables/rows-all-or-none`), and a `dead` write that landed reaches the copy in its own `rows.changed`. The write keeps its body in the queue until a caller discards or releases it.

**Tests:** `device/table-writes-live.test.ts › shows the server's row once a write is refused, and keeps the write in the queue with its body`.

### `device/table-write-undo`

When an app undoes a batch of a table of an item its copy holds, a device MUST queue the undo as one `undo_rows` write.

**Tests:** `device/table-writes-live.test.ts › queues an undo, sends it under its key, and takes the rows it put back from its rows.changed`.

### `device/table-write-undo-unlaid`

When a device queues an `undo_rows` write, a device MUST NOT change a row it holds.

**Reason:** the before-images an undo puts back are in the server's change log, which a device does not hold; the undo's `rows.changed` brings the rows it put back.

**Tests:** `device/table-writes-live.test.ts › queues an undo, sends it under its key, and takes the rows it put back from its rows.changed`.

### `device/table-row-version`

While a device holds a table whole, a device MUST answer each row's `version` as the server last gave it, through the device's waiting writes, and no `version` for a row only a waiting write made.

**Reason:** an app names the version it read when it deletes the row (`tables/rows-delete-version`), and a write the server has not taken makes none.

**Tests:** `device/table-row-versions-live.test.ts › answers each held row's version from a fill and an event, and none for a row only a waiting write made`.

### `device/table-write-delete-version`

When an app queues a `delete` that names no `version`, of a row the server has given the device in a table it holds whole, a device MUST name in the `delete` the version the server last gave the row.

**Reason:** a delete removes only the state the person saw, so a value another writer saved before the delete was sent is kept (`tables/rows-delete-version-changed`).

**Tests:** `device/table-row-versions-live.test.ts › sends a queued delete with the version it read, and keeps a row another writer changed since`.

### `device/table-write-delete-version-named`

When an app queues a `delete` that names a `version`, a device MUST queue the `delete` with that `version`.

**Reason:** an app may have decided on a read older than the copy's, such as one it showed a person before an event changed the row.

**Tests:** `device/table-row-versions-live.test.ts › sends the version a caller names, though the copy holds a later one`.

### `device/table-write-delete-version-none`

When an app queues a `delete` of a row the device has no version for from the server, a device MUST queue the `delete` with no `version` unless the `delete` names one.

**Reason:** a device that holds no row from the server, such as in a table it does not hold whole, has read nothing to name.

**Tests:** `device/table-row-versions-live.test.ts › names no version in a delete of a row only a waiting write made, until the server takes that write`.

### `device/table-write-delete-carried`

When the server takes a batch that left a row, a device MUST name the version the batch made in each unsent later `delete` of that row, where a `put` of the batch wrote the row or the `delete` named the version the batch replaced.

**Reason:** the delete was made on rows that showed the device's own earlier write, so that write alone never has it refused, and a version another writer gave the row between still does.

**Tests:** `device/table-row-versions-live.test.ts › sends a delete queued behind this device's own writes with the version they made`, `› names no version in a delete of a row only a waiting write made, until the server takes that write`, `› refuses a delete queued behind its own patch where another writer changed the row first`.

### `device/table-write-delete-refused`

When the server refuses a device's `delete` for its `version`, a device MUST keep the write `refused` in the queue and answer the row as the server holds it.

**Reason:** the other writer's value stands, and the person's delete is kept where they can send it again on what they now see. The device reads the rows the refusal names from the server, since its copy may hold a version no event will move on, which every later delete would name and the server would refuse; it sets the rows aside first, where `device/restored-checked-before-clear` says, so a write the server took and then lost to a restore is still found. Where that read fails, the next refusal reads them again.

**Tests:** `device/table-row-versions-live.test.ts › sends a queued delete with the version it read, and keeps a row another writer changed since`, `› reads a row again once its delete is refused, so the next delete is taken`.

## A file's size

### `device/file-size`

When a device takes in bytes for a file item by attaching a file to an item or by adding one on its own, a device MUST store their length as `size_bytes` on the file item it saves, where the item's type is `core.file` or inherits from it.

**Reason:** an app lists files from the copy, and before the first drain no server has measured the bytes. The device counts them as it copies them in, so the copy shows the size the server will set from the same bytes (`blobs/file-size-set`).

**Tests:** `device/file-size-live.test.ts › shows a file's size in the copy before it drains, and the server's once it has`.

## A file's reading

### `device/file-bytes-replaced`

When a device queues an edit that changes the `blob_ref` of a file item its copy holds to a different value, a device MUST remove from the copy's item the `extracted_text`, `width`, `height` and `duration` it holds and the edit does not set.

**Reason:** the copy shows what the server will keep once the edit lands (`blobs/file-bytes-replaced`), so a search offline does not match the words of bytes the item no longer names. An edit that leaves the bytes as they are removes nothing.

**Tests:** `device/search-file-text-live.test.ts › stops matching a file by the words of bytes an edit replaces, before the server answers`.

## Purging

A purge goes from a device to `POST /items/{id}/purge` at once, at the version the person was shown: the copy's, or the one a read of the bin answered, which the caller names.

### `device/transition-revoked-refused`

If a caller moves an item to the `revoked` state through a working copy, then a device MUST refuse it `validation` with the code `validation_error`, queueing nothing.

**Reason:** the server refuses the same transition `400 validation_error` naming `state` (`items/transition-unknown-state`), and a value that breaks a rule of the data is `validation`.

**Tests:** `device/binding-queue.test.ts › refuses it as a value that breaks a rule, naming no server, and queues nothing`.

### `device/purge-not-held`

If the copy does not hold an item and the caller names no version for it, then a device MUST refuse to purge it `not_found`, with `not_held` as the envelope's `local` code, sending nothing.

**Reason:** an item the copy does not hold, named with no version, is one nobody can say the person was shown.

**Tests:** `device/purge.test.ts › refuses an item the copy does not hold, sending nothing`.

### `device/purge-not-in-bin`

If the item the copy shows is not in the bin, then a device MUST refuse to purge it `validation` with the code `invalid_transition`, sending nothing.

**Reason:** the copy shows an item with this device's waiting writes laid over it, so a restore it queued shows the item restored while the server still holds it in the bin. Restoring does not move the version, so the server's version check would let the purge destroy what the person brought back.

**Tests:** `device/purge.test.ts › refuses an item the copy shows restored, sending nothing and keeping the restore`, `device/purge-live.test.ts › refuses a purge of an item not in the bin, keeping it`.

### `device/purge-waiting-write`

If a write to an item, a move of an edge to start from the item included, has no answer yet, or is blocked or dead, then a device MUST refuse to purge the item `invalid`, sending nothing, and name in the refusal only the commands that take each waiting write out of its wait, naming for a write held behind another the write that holds it, followed to the write that actually blocks, and that write's commands.

**Reason:** the write would reach an item that is gone, and a write that carried a person's content would be lost to a purge they may not have meant it for. A write with no answer waits for a drain, a write blocked for a reason a release clears waits for a release, and a dead write or one blocked for a reason a withdraw takes waits for a release or a withdraw. A write held behind another waits for that write, so the refusal names the write it waits on, and a drain only where a drain can move that write. A discard takes only a refused write, so the refusal never names it.

**Tests:** `device/purge.test.ts › refuses an item a write to which still waits, sending nothing`, `› refuses an item a blocked write names, sending nothing`, `› names a withdraw for a blocked write a withdraw takes, sending nothing`, `› refuses an item a dead write names with the commands that clear it, and no longer once it is withdrawn`, `› names, for a write held behind another, the write that holds it and that write's commands`.

### `device/purge-waiting-create`

If a create that names an item's `source_id`, under the item's `source` or naming no `source`, has no answer yet or is blocked or dead, then a device MUST refuse to purge the item `invalid`, sending nothing.

**Reason:** the server applies a create that names a held item's natural key to that item (`queue-and-verdicts/landed-accepted-moves`), so the create is a write to the item the purge would destroy. A create naming no `source` takes its key's, which the copy cannot rule out.

**Tests:** `device/trash-several.test.ts › refuses a purge over a create under the item's natural key that is %s`.

### `device/purge-holds-item`

While a purge is out, if a caller writes to its item, a create that names the item's natural key, a move of an edge to start from the item and a change to the item as a view or a folder included, then a device MUST refuse the write `validation` with the code `item_being_removed`, queueing and sending nothing.

**Reason:** the purge checks for waiting writes before it is sent (`device/purge-waiting-write`), and a write made between that check and the call's return would reach a row that is gone. A purge is out from that check until the call returns.

**Tests:** `device/trash-several.test.ts › refuses every write to an item a purge has out, until the purge returns`.

### `device/purge-other-instance`

Where the copy names the instance it was hydrated from, if another instance answers at the copy's origin, then a device MUST refuse a purge `copy_expired`, sending nothing.

**Reason:** a purge cannot be taken back, so nothing is sent while the instance is unconfirmed, as a drain sends nothing.

**Tests:** `device/purge.test.ts › sends nothing to another instance at the same address, and expires the copy`.

### `device/purge-other-instance-expires`

Where the copy names the instance it was hydrated from, if another instance answers at the copy's origin when a purge is asked for, then a device MUST expire the copy.

**Reason:** a copy facing another instance is one that cannot be kept current.

**Tests:** `device/purge.test.ts › sends nothing to another instance at the same address, and expires the copy`.

### `device/purge-at-once`

When a device purges an item, a device MUST send `POST /items/{id}/purge` before the call returns.

**Reason:** a purge held for later would destroy an item long after the person who asked had stopped looking.

**Tests:** `device/purge.test.ts › refuses an item the copy does not hold, sending nothing`, `device/purge-live.test.ts › purges an item in the bin at once, queueing nothing`.

### `device/purge-unqueued`

When a device purges an item, a device MUST NOT queue the purge.

**Tests:** `device/purge.test.ts › refuses an item the copy does not hold, sending nothing`, `device/purge-live.test.ts › purges an item in the bin at once, queueing nothing`.

### `device/purge-version-held`

When a caller purges an item the copy holds and names no version, a device MUST send the version the copy holds.

**Reason:** trashing does not move the version, so an item another device restored and edited since is refused (`items/purge-version`) rather than destroyed.

**Tests:** `device/purge.test.ts › refuses an item the copy does not hold, sending nothing`, `device/purge-live.test.ts › refuses a purge of an item that moved since the copy read it, keeping it`.

### `device/purge-version-named`

When a caller names a version for a purge, a device MUST send that version, whether or not the copy holds the item.

**Reason:** an item read from the bin is not held, and the version the read answered is the one the person was shown.

**Tests:** `device/purge.test.ts › sends the version the caller names over the one the copy holds`, `device/bin-live.test.ts › purges an item read from the bin at the version it was read at`.

### `device/purge-refused-kept`

If the server refuses a purge, then a device MUST leave the copy's items and its queue as they were.

**Reason:** a copy that looked as though it had purged would disagree with the server for good.

**Tests:** `device/purge-live.test.ts › refuses a purge the key may not make, keeping the item`, `› refuses a purge of an item that moved since the copy read it, keeping it`.

### `device/purge-unsent-kept`

If a purge cannot be sent, then a device MUST refuse it `network` and leave the copy's items and its queue as they were.

**Tests:** `device/local-refusals.test.ts › queues no purge, and keeps the item, when the purge cannot be sent`.

### `device/purge-accepted`

When the server accepts a purge, a device MUST take the item, the edges at both its ends and its pin out of the copy.

**Reason:** the acceptance is the server's word that the item is gone.

**Tests:** `device/purge-live.test.ts › takes the item and its pin out once the server accepts, and the event after changes nothing`, `› takes the edges at both ends of a purged item out of the copy`, `device/purge.test.ts › refuses an item the copy does not hold, sending nothing`.

### `device/purge-event-after`

When the `item.purged` event of a purge the copy has taken out reaches the copy, a device MUST change nothing.

**Tests:** `device/purge-live.test.ts › takes the item and its pin out once the server accepts, and the event after changes nothing`.

### `device/purge-unanswered`

If a purge is sent and no answer comes, then a device MUST keep the item and refuse the purge `network`.

**Reason:** the server may have purged the item and the answer been lost. The outcome is unknown, so the copy keeps what it was last told, and the `item.purged` event takes the item out where the server did purge it.

**Tests:** `device/purge.test.ts › keeps the item when a purge that was sent is never answered`.

### `device/trash-waiting-write`

If a write to an item that a several-item trash names, or lists as taken with it, a move of an edge to start from the item included, has no answer yet or is blocked or dead, then a device MUST refuse the trash `validation` with the code `writes_waiting`, sending nothing and leaving the queue as it was.

**Reason:** the write would reach rows that are in the bin, and a write that carried a person's content would be lost. The refusal names the commands that take each waiting write out of its wait, as a purge's does, and lists the writes as `device/trash-waiting-writes-listed` says.

**Tests:** `device/trash-several.test.ts › refuses a trash over %s, sending nothing and keeping the queue`.

### `device/trash-waiting-create`

If a create that names the `source_id` of an item a several-item trash names or lists as taken, under that item's `source` or naming no `source`, has no answer yet or is blocked or dead, then a device MUST refuse the trash `validation` with the code `writes_waiting`, sending nothing and leaving the queue as it was.

**Reason:** the server applies a create that names a held item's natural key to that item (`queue-and-verdicts/landed-accepted-moves`), so the create is a write to a row the trash would put in the bin. A create naming no `source` takes its key's, which the copy cannot rule out.

**Tests:** `device/trash-several.test.ts › refuses a trash over a waiting create under the natural key of %s`.

### `device/trash-waiting-write-cut`

If the preview's `takes` for any item was cut at its limit and a write to any item has no answer yet or is blocked or dead, then a device MUST refuse the trash `validation` with the code `writes_waiting`, sending nothing.

**Reason:** the items a cut `takes` leaves out cannot be checked, so no waiting write can be ruled out.

**Tests:** `device/trash-several.test.ts › refuses a trash whose preview cut what it takes over another item's %s write`.

### `device/trash-waiting-writes-listed`

When a device refuses a several-item trash with the code `writes_waiting`, a device MUST list in the refusal's details each waiting write's `id` and the `item` it waits for.

**Reason:** an app that cannot trash because work is waiting shows the person which work, and clears it, without parsing the message. A create that names a listed item's natural key waits for that listed item, not for the new item it would make. Where the preview was cut, the device lists every waiting write without matching it to a listed item, so each gives the item it is for, and a create gives the new item it makes.

**Tests:** `device/trash-several.test.ts › lists a waiting edit and a waiting create under a listed item's natural key, each with its item`, `› refuses a trash over %s, sending nothing and keeping the queue`, `› refuses a trash whose preview cut what it takes over another item's %s write`.

### `device/trash-preview-bounds`

If a caller previews or trashes no item, or more than 20 distinct items, then a device MUST refuse it `validation` with the code `validation_error`, sending nothing.

**Reason:** the server refuses more than 20 ids, and an id named twice is one item.

**Tests:** `device/trash-several.test.ts › refuses to preview or trash no item or more than twenty, sending nothing`.

### `device/trash-unsent-kept`

If a preview or a several-item trash cannot be sent, then a device MUST refuse it `network` and leave the copy's items and its queue as they were.

**Reason:** a trash is never queued, because its digest binds it to the server's state when the preview was read.

**Tests:** `device/trash-several.test.ts › refuses a preview and a trash it cannot send, keeping the items and the queue`.

### `device/trash-other-instance`

Where the copy names the instance it was hydrated from, if another instance answers at the copy's origin when a preview or a several-item trash is asked for, then a device MUST expire the copy and send nothing further.

**Reason:** a trash sent to another instance would change the wrong data, and the copy would no longer match its server.

**Tests:** `device/trash-several.test.ts › expires the copy and sends nothing further for a %s at another instance`.

### `device/trash-accepted-copy`

When the server accepts a several-item trash, a device MUST NOT return the call until the copy has taken the server's events through the last one its log holds, 5 seconds have passed since the acceptance, or the copy cannot read the log or take its events.

**Reason:** the acceptance carries no versions and names only the items asked for, while the `item.trashed` events carry every item the trash took, listed or not, and the copy takes them through the one cursor that moves events, so none is applied twice or skipped. The wait is bounded so that a slow or unreadable log never holds the call open, and `device/trash-accepted-settled` says how it ended.

**Tests:** `device/trash-several.test.ts › returns only once the copy has taken the server's events through the trash, and answers settled`, `› returns no sooner than five seconds where the log does not answer, saying why the copy is behind`, `› answers not settled, saying why, where the log cannot be read`, `device/trash-several-live.test.ts › previews and trashes several items on a real server, answering settled once the copy shows what the trash took`.

### `device/trash-accepted-settled`

When the server accepts a several-item trash, a device MUST answer `settled`, true only where the copy took the server's events through the last one its log holds before the call returned, and, where `settled` is false, `behind`, saying why.

**Reason:** the trash happened on the server either way, so an error would read as a trash that did not happen. Where the copy is behind, the follow or the next catch-up takes the events.

**Tests:** `device/trash-several.test.ts › returns only once the copy has taken the server's events through the trash, and answers settled`, `› returns no sooner than five seconds where the log does not answer, saying why the copy is behind`, `› answers not settled, saying why, where the log cannot be read`, `device/trash-several-live.test.ts › previews and trashes several items on a real server, answering settled once the copy shows what the trash took`.

### `device/trash-holds-items`

While a several-item trash is out, if a caller writes to an item the trash names or lists as taken, a create that names the item's natural key, a move of an edge to start from the item and a change to the item as a view or a folder included, then a device MUST refuse the write `validation` with the code `item_being_removed`, queueing and sending nothing.

**Reason:** the trash checks for waiting writes before it is sent, and a write made between that check and the call's return would reach a row in the bin. A trash is out from that check until the call returns.

**Tests:** `device/trash-several.test.ts › refuses every write to an item a trash names or takes, until the trash returns`.

### `device/trash-holds-items-cut`

While a several-item trash whose preview cut `takes` is out, if a caller writes to an item that exists, a change to a view or a folder included, or queues a create that names an ID or a natural key, then a device MUST refuse the write `validation` with the code `item_being_removed`, queueing and sending nothing.

**Reason:** the items a cut `takes` leaves out cannot be known, so no write to an item that exists can be ruled out, and a create that names an ID or a natural key can be one of them. A create that names neither is not: the device mints its ID, so it is a new item, and an edge from it to a held item is allowed, as an edge to a held item always is. A new view or folder is likewise new.

**Tests:** `device/trash-several.test.ts › refuses a write to any item, and a create naming an ID or a natural key, while a trash that cut what it takes is out`.

### `device/trash-held-again`

While a several-item trash or a purge is out, if a caller trashes several items or purges an item and any of them is one it holds, then a device MUST refuse it `validation` with the code `item_being_removed`, sending nothing.

**Reason:** the second request would race the first for the same rows, and only one answer can settle them.

**Tests:** `device/trash-several.test.ts › refuses a second trash or purge of an item a %s holds, sending nothing`.

### `device/removal-holds-release`

While a several-item trash or a purge is out, if a caller releases a write to an item it holds, a create that names that item's natural key or a move of an edge to start from that item, then a device MUST refuse the release `validation` with the code `item_being_removed`, leaving the write as it was.

**Reason:** a released write is sent again, so a release between the removal's check for waiting writes and the call's return would reach a row in the bin or one that is gone.

**Tests:** `device/trash-several.test.ts › refuses to release a write to an item a %s holds, leaving it as it was`.

### `device/trash-refused-kept`

If the server refuses a several-item trash, including `trash_plan_changed` for a digest that no longer matches, then a device MUST leave the copy's items and its queue as they were and refuse it with the server's own error.

**Reason:** a copy that looked as though it had trashed would disagree with the server for good.

**Tests:** `device/trash-several.test.ts › passes on a %s refusal, keeping the items and the queue`, `device/trash-several-live.test.ts › passes on a real server's refusal of a plan that changed since the preview`.

### `device/trash-unanswered`

If a several-item trash is sent and no answer comes, then a device MUST leave the copy as it was and refuse the trash `network`.

**Reason:** the server may have trashed the items and the answer been lost, so the `item.trashed` events settle the copy.

**Tests:** `device/trash-several.test.ts › refuses network where a sent trash is never answered, leaving the copy as it was`.

## The bin

### `device/bin-read`

When a caller reads the bin, a device MUST answer the server's bin, a page at a time.

**Reason:** a copy holds an item in the bin only while its slice or a pin takes it, so the whole bin is the server's `GET /items?state=trashed`. The items of it the copy holds answer a local list naming the bin (`device/bin-local`).

**Tests:** `device/bin-live.test.ts › reads the server's bin a page at a time, holding nothing`.

### `device/bin-read-order`

When a caller reads the bin, a device MUST answer it in the server's order for the bin, newest binned first.

**Reason:** a person looks in the bin for what they binned most recently, and the server already orders the bin that way when a listing names no sort (`search-and-filters/bin-order`). A device that named its own order would answer a different sequence from every other client.

**Tests:** `device/bin-live.test.ts › reads the server's bin newest binned first, with when each item went there`.

### `device/bin-unheld`

When a caller reads the bin, a device MUST NOT hold what it reads in the copy.

**Reason:** a page held in the copy would enter items no event keeps current.

**Tests:** `device/bin-live.test.ts › reads the server's bin a page at a time, holding nothing`.

### `device/bin-offline`

If the server cannot be reached when a caller reads the bin, then a device MUST refuse `network`.

**Reason:** a read of the bin names the whole bin, and one answered from the copy offline would read as whole while missing every item outside the slice. A local list naming the bin answers the items the copy holds there, with the server away (`device/bin-local`).

**Tests:** `device/purge.test.ts › refuses to read the bin while the server cannot be reached`.

### `device/bin-held-delete`

When a device puts an item it holds in the bin, a device MUST keep the item in the copy, in the bin.

**Reason:** a person who binned an item offline can find it again and restore it before the server hears.

**Tests:** `device/bin-held.test.ts › holds an item the device puts in the bin, and lists it there with the server away`.

### `device/bin-held-event`

When an event says an item the copy holds went to the bin, a device MUST keep the item in the copy, in the bin.

**Reason:** a slice holds its items in the bin as in any other state, so the bin a copy lists offline holds what another client binned as well as what this device binned.

**Tests:** `device/bin-held.test.ts › holds an item an event puts in the bin, and lists it there with the server away`.

### `device/bin-local`

When a local list names the bin's state, a device MUST answer the items the copy holds in the bin from the copy alone, whether or not the server can be reached.

**Reason:** a person reads and restores what they binned while offline.

**Tests:** `device/bin-held.test.ts › holds an item the device puts in the bin, and lists it there with the server away`, `› holds an item an event puts in the bin, and lists it there with the server away`.

### `device/bin-local-order`

When a local list names the bin's state alone and no sort field, a device MUST order it by each item's `trashed_at`, newest first unless the list names a direction, an item with no `trashed_at` at its `updated_at`, and the id breaking ties.

**Reason:** a local list of the bin answers in the order the server's listing of the bin does (`search-and-filters/bin-order`), so a person sees the same bin offline as online. An item an archive restored to the bin without the time it went there has no `trashed_at`, and its `updated_at` is the nearest time the copy holds.

**Tests:** `device/bin-held.test.ts › orders the bin newest binned first, an item with no time at its updated_at`.

### `device/bin-local-stamp`

When a device puts an item it holds in the bin, a device MUST set the item's `trashed_at` to the time it queued the delete, leaving its `updated_at` as it was.

**Reason:** an item binned offline takes its place in the bin's order at once, and is not answered as changed by the server before the server has heard. A second trip to the bin after a restore takes a new time, as on the server (`items/trashed-at-fresh`).

**Tests:** `device/bin-held.test.ts › records when the device put it there, leaving updated_at, clears it on restore, and takes a new time on a second delete`.

### `device/bin-local-restore`

When a device takes an item it holds out of the bin, a device MUST clear the item's `trashed_at`.

**Reason:** an item outside the bin answers `trashed_at` as null, as the server answers it (`items/trashed-at-null`).

**Tests:** `device/bin-held.test.ts › records when the device put it there, leaving updated_at, clears it on restore, and takes a new time on a second delete`.

### `device/bin-local-server-time`

When the server's item arrives in the bin, a device MUST hold the server's `trashed_at` in place of a time it stamped itself.

**Reason:** the server's time is the one every other client reads, so a copy that kept its own would order its bin otherwise than theirs once the server had answered.

**Tests:** `device/bin-held.test.ts › holds the server's time in place of its own once the server's item arrives`.

### `device/bin-restored-at`

When a device takes an item from the server, a device MUST hold its `restored_at` as the server answered it.

**Reason:** an app reads from the copy whether feed expiry leaves the item alone (`items/restored-at`), offline as online.

**Tests:** `device/restored-at-live.test.ts › holds restored_at as the server answers it, and stamps it on an item the device brings back offline`.

### `device/bin-restored-at-stamp`

When a device takes an item it holds out of the bin, a device MUST set the item's `restored_at` to the time it queued the write.

**Reason:** an item brought back offline is already one that feed expiry will leave alone. The server's time takes its place once the server has answered (`device/bin-restored-at`).

**Tests:** `device/restored-at-live.test.ts › holds restored_at as the server answers it, and stamps it on an item the device brings back offline`.

### `device/bin-parts-follow`

When a device puts an item it holds in the bin, a device MUST leave out of the bin the parts that `edges/parts-trash` takes with it until the server's events move them.

**Reason:** the server decides which parts go over every host, including hosts the copy does not hold. A copy that decided for itself could bin a part that a host it does not hold keeps out of the bin.

**Tests:** `device/parts.test.ts › leaves a host's parts as they are on an offline delete, and bins them when the server's events arrive`.

### `device/bin-restored-one-item`

When one catch-up carries an item's move to the bin and its move out, in either order, a device MUST hold one item for it, in the state the later event gives.

**Reason:** an item that went to the bin and back before the copy heard is one item in one state on the server, and a copy that kept both would show it twice.

**Tests:** `device/bin-held.test.ts › holds one item, in the state the last event gives`.

### `device/pin-trashed`

If a caller pins an item the server holds in the bin, then a device MUST refuse `not_found` with the code `trashed`, pinning nothing.

**Reason:** a read by id answers an item in the bin as one that is gone (`items/get-missing`), so the device asks the bin which it is, and the caller can offer to restore the item rather than report it lost.

**Tests:** `device/bin-live.test.ts › refuses to pin an item in the bin, saying so`, `› keeps an item it holds in the bin when a pin of it is refused`.

### `device/pin-trashed-held`

If a pin of an item is refused because the server holds the item in the bin, then a device MUST keep the item where the copy holds it.

**Reason:** a slice holds its items in the bin as in any other state, and a refused pin is not news that the item is gone.

**Tests:** `device/bin-live.test.ts › keeps an item it holds in the bin when a pin of it is refused`.

### `device/pin-trashed-unread`

If a caller pins an item the server holds in the bin, of a type the key may not read, then a device MUST refuse it `not_found` without the code `trashed`.

**Reason:** the server answers an item of a type the key may not read as a missing one, in the bin too (`keys-and-oauth/unreadable-as-missing`), so the copy tells the key nothing more of it.

**Tests:** `device/bin-live.test.ts › refuses a pin of an item in the bin of a type the key may not read as one that is gone`.

### `device/read-back-trashed-held`

When the read of an item after the server answers or refuses a write to it is answered `404` and the server's bin holds the item, a device MUST hold the item in the bin, as the bin answers it, where the copy's slice or a pin takes it.

**Reason:** a read by id answers an item in the bin as one that is gone (`items/get-missing`), so the device asks the bin which it is. A slice holds its items in the bin as in any other state, and a copy that has already taken the item's `item.trashed` event, or that trashed the item itself, gets no later event that brings the item back.

**Tests:** `device/bin-live.test.ts › keeps an item another client trashed when the read after its refused edit finds it gone by id`, `› keeps an item it trashed itself, held only by its pin, at the server's version once the delete is answered`.

### `device/read-back-trashed-pin`

When the read of an item after the server answers or refuses a write to it finds the item in the server's bin, a device MUST keep the pin the item holds.

**Tests:** `device/bin-live.test.ts › keeps an item it trashed itself, held only by its pin, at the server's version once the delete is answered`.

## An archived item

### `device/write-archived-queued`

When a caller edits, tags, writes an extension of or links an item that the working copy holds archived, a device MUST queue the write as it queues it for an active item.

**Reason:** a device that refuses a write because the item is archived would hold back a write the server takes (`items/write-archived` and `edges/write-archived`).

**Tests:** `device/archived-live.test.ts › queues and sends an edit, tags and an extension for an archived item as for an active one, and leaves its state`, `› queues and sends the creation, change, move and removal of an edge with an archived item at either end, as for an active one`.

### `device/write-archived-sent`

When a device sends a queued write to an item the working copy holds archived, a device MUST send it as it sends a write to an active item.

**Tests:** `device/archived-live.test.ts › queues and sends an edit, tags and an extension for an archived item as for an active one, and leaves its state`, `› queues and sends the creation, change, move and removal of an edge with an archived item at either end, as for an active one`.

### `device/archive-no-cascade`

When a caller moves an item to `archived`, a device MUST NOT change the state of any other item the working copy holds, whatever edges the item holds.

**Reason:** the server changes no other item for a move to the archive (`items/archive-no-cascade`), and a copy that did would show a state the server does not hold.

**Tests:** `device/archived-live.test.ts › moves no other item the copy holds when it archives an item holding parent-of children`.

## A slice of both tiers

### `device/tier-all-hydrate`

Where a slice's tier is `all`, a device MUST hold the items of both tiers that a hydration reads.

**Reason:** an app that shows an inbox, the feed, beside a person's record, the library, needs both in one copy. Held as two copies of one tier each, an item triaged offline leaves the feed's copy at once and cannot enter the library's until a catch-up reads it from the server.

**Tests:** `device/working-copy.test.ts › holds both tiers in a slice of both, hydrated again from one of them`, `device/slice-tiers-live.test.ts › hydrates both tiers, keeps a triage made offline through a restart and its drain, and sees a move made elsewhere`.

### `device/tier-all-listing`

Where a slice's tier is `all`, when a device hydrates, a device MUST ask `GET /items` for `tier=all` (`search-and-filters/tier-both`).

**Reason:** the event stream carries both tiers already, so the listing is the one read that names a tier.

**Tests:** `device/working-copy.test.ts › holds both tiers in a slice of both, hydrated again from one of them`.

### `device/tier-all-move`

Where a slice's tier is `all`, when a local edit, a drain's answer, a catch-up or a held stream moves an item from one tier to the other, a device MUST keep the item and show it at its new tier.

**Reason:** a move of tier inside the slice is not an item leaving it.

**Tests:** `device/catch-up.test.ts › keeps an item that moves between its tiers on a catch-up`, `› keeps an item that moves between its tiers on a held stream`, `device/slice-tiers-live.test.ts › hydrates both tiers, keeps a triage made offline through a restart and its drain, and sees a move made elsewhere`.

## Links and embeds in a body

A body written through a working copy is read by the rule a folder reads a Markdown file's body by (`folder-documents/body-reference` and `folder-documents/embed-edge`). These rules say what a working copy does, which has no directory and no file record.

### `device/body-edges`

When a create or an edit through a working copy changes an item's body, a device MUST queue the edges that the links and embeds of the change name, at the write or, where `device/body-older-version`, `device/body-not-whole` or `device/body-edge-from-copy` says, once the server answers it.

**Reason:** an app on a binding or the command line has no folder, so without this a link it saves names nothing, and every app would need its own copy of the rule.

**Tests:** `device/body-edges-live.test.ts › makes a references edge for a link to a held item, to one created earlier in the queue, and to one only the server holds`, `› makes an embed of an image and of a video, by name and by path, a references edge to the file`.

### `device/body-field`

A device MUST read an item's body from the property `folder-documents/body-property` names: the type's `body_field`, or `body` for a type that names none.

**Reason:** `core.event` keeps its body in `description`, so a link there is a link.

**Tests:** `device/body-edges-live.test.ts › makes no edge for a link to the item itself or in a comment, and reads an event's description as its body`.

### `device/body-unchanged`

When an edit through a working copy leaves the item's body as it was, a device MUST NOT queue an edge write for it.

**Tests:** `device/body-edges-live.test.ts › queues no edge write for an edit that leaves the body as it was`.

### `device/body-link`

When a body carries a link that names one item, a device MUST queue a `references` edge from the item to the item it names.

**Tests:** `device/body-edges-live.test.ts › makes a references edge for a link to a held item, to one created earlier in the queue, and to one only the server holds`, `› reads an alias and a heading as the name before them, and a link in code as text`.

### `device/body-link-by-id`

When a body carries a link by the id of an item the copy holds, a device MUST queue the link's `references` edge as the write is saved.

**Tests:** `device/body-edges-live.test.ts › reports a refused edge write against its link, and keeps the body`.

### `device/body-link-id-first`

When a body carries a link by the id of an item the copy holds, a device MUST answer the link with that item, whatever other items are titled.

**Reason:** an id names one item. An item the body already references, titled with another item's id, must not take a link to that id, because apps link by id to avoid titles that name more than one item.

**Tests:** `device/body-edges-live.test.ts › names the item with an id whatever a referenced item is titled`.

### `device/body-link-id-asked`

If a body's link is the id of an item the copy does not hold, then a device MUST ask the server for that id, whatever other items are titled.

**Tests:** `device/body-edges-live.test.ts › asks the server for an id the copy does not hold, whatever a referenced item is titled`, `› names the item with an id whatever a referenced item is titled`.

### `device/body-link-by-title`

If a body's link names no item by an id the copy holds and no item the item already has a `references` edge to, then a device MUST NOT queue its edge until the server's lookup has answered.

**Reason:** a working copy holds a slice and its pins, so it cannot tell alone that a title names one item.

**Tests:** `device/body-edges-live.test.ts › makes a references edge for a link to a held item, to one created earlier in the queue, and to one only the server holds`, `› makes an edge for a fresh link by a title another item took, once the server has answered`.

### `device/body-link-forms`

When a body carries `[[name|shown]]` or `[[name#part]]`, a device MUST read the link as naming `name`, unless the whole text between the brackets names another item or is itself unsettled, which makes the link ambiguous (`folder-documents/body-link-ambiguity`).

**Tests:** `device/body-edges-live.test.ts › reads an alias and a heading as the name before them, and a link in code as text`.

### `device/body-link-text`

When a body carries a heading-only link, or a link in inline code, a code block or a comment, a device MUST NOT make an edge of it.

**Tests:** `device/body-edges-live.test.ts › reads an alias and a heading as the name before them, and a link in code as text`, `› makes no edge for a link to the item itself or in a comment, and reads an event's description as its body`.

### `device/body-link-self`

When a body carries a link that names its own item, by id or by title, a device MUST NOT make an edge of it.

**Tests:** `device/body-edges-live.test.ts › makes no edge for a link to the item itself or in a comment, and reads an event's description as its body`.

### `device/body-link-queued-create`

When a body carries a link to an item whose create waits in the queue, a device MUST send the link's edge after that create.

**Reason:** this is what lets a link name an item created earlier in the same queue (`queue-and-verdicts/edge-depends-on-ends`).

**Tests:** `device/body-edges-live.test.ts › makes a references edge for a link to a held item, to one created earlier in the queue, and to one only the server holds`.

### `device/body-embed`

When a body carries an embed of a file, by `![[name]]` or `![](path)`, a device MUST queue a `references` edge from the item to the one file item it names.

**Reason:** the embed is how the body says which file it shows, so an app can find the file item and show or play it, and a photo, a recording and a PDF are embedded alike. Showing a file is not owning it: whether the file is part of the item is the `attached-to` edge an attach makes, so an edit to the body never decides whether a file goes to the bin with the item.

**Tests:** `device/body-edges-live.test.ts › makes an embed of an image and of a video, by name and by path, a references edge to the file`.

### `device/body-embed-not-attached`

When a body carries an embed of a file, a device MUST NOT queue an `attached-to` edge for it.

**Reason:** attaching is a separate act (`device/body-embed`).

**Tests:** `device/body-edges-live.test.ts › makes an embed of an image and of a video, by name and by path, a references edge to the file`.

### `device/body-embed-rederived`

When a working copy is whole and has not read its bodies since its device came to read an embed as a `references` edge, a device MUST read once every active or archived body the copy holds that carries an embed, and queue the `references` edge of each embed of a file that the item has none to.

**Reason:** an embed once made the file's `attached-to` edge instead, so a body written before has no reference until it is read again, and reading once keeps a later drain from reading every body. Each embed is read on its own, so a link that names the same file earlier in the body does not stand for the embed's edge. The `attached-to` edge an earlier embed made stays (`device/body-link-removed-only`). Two copies that read at once each send the create, and the second is settled as one edge (`device/body-edge-duplicate`).

**Tests:** `device/body-edges-live.test.ts › adds each embed's reference once on each copy, keeps the attachment an earlier embed made, and settles two copies' references as one`.

### `device/body-embed-note`

When a body carries an embed of a note, a device MUST read it as text and make no edge of it.

**Tests:** `device/body-edges-live.test.ts › makes an embed of an image and of a video, by name and by path, a references edge to the file`.

### `device/body-edge-own-write`

When a body's change names an edge, a device MUST queue the edge as a write of its own, with its own verdict.

**Reason:** a refused edge then leaves the body saved, and the body's write is refused alone where the server refuses it (`queue-and-verdicts/sidecars-own-writes`).

**Tests:** `device/body-edges-live.test.ts › makes a references edge for a link to a held item, to one created earlier in the queue, and to one only the server holds`, `› reports a refused edge write against its link, and keeps the body`.

### `device/body-pin`

When a body's link names an item only the server holds, a device MUST pin that item before it queues the edge.

**Reason:** a copy holds no edge to an item it does not hold, and the pin lets the copy say offline what the link names, as a folder pins the other end of a line (`folder-documents/edge-pin-held`).

**Tests:** `device/body-edges-live.test.ts › pins an item only the server holds before its edge is queued, and lets the pin go once no edge needs it`.

### `device/body-pin-release`

When no `references` edge reaches an item a body's link or embed pinned, and no `attached-to` edge leaves it, a device MUST let that pin go, unless the caller or a folder has pinned the item since, or a pinned create has been answered with it since (`device/pin-create-lasts`).

**Reason:** the pin was made for the edge alone, and a file attached to an item is held for that item.

**Tests:** `device/body-edges-live.test.ts › pins an item only the server holds before its edge is queued, and lets the pin go once no edge needs it`.

### `device/body-edge-held`

When a body names an edge of a type and ends the copy holds already, a device MUST NOT queue another.

**Reason:** one triple is one edge (`edges/create-duplicate`), so a body naming an item twice, or naming an item a folder, an attach or another device linked already, makes none.

**Tests:** `device/body-edges-live.test.ts › makes a references edge for a link to a held item, to one created earlier in the queue, and to one only the server holds`, `› makes an embed of an image and of a video, by name and by path, a references edge to the file`, `› embeds an attached file by the text the attach answers, and references it beside the attachment`, `› agrees with a folder on the same item, and neither repeats the other's edge`.

### `device/body-edge-refused`

If the server refuses a body's edge write, then a device MUST keep the refused write in the queue until it is discarded or a folder clears it (`folder-sync/clears-satisfied-edge-refusal`, `folder-sync/clears-repeated-edge-refusal`).

**Reason:** a refused write is kept as any refused write is (`queue-and-verdicts/clear-keeps-content` and `queue-and-verdicts/discard-refused`).

**Tests:** `device/body-edges-live.test.ts › reports a refused edge write against its link, and keeps the body`.

### `device/body-edge-duplicate`

When the server refuses a body's edge create because the edge exists, a device MUST take that create out of the queue.

**Reason:** two writers that make the same edge before either hears of the other each send a create, and the second is refused as a duplicate. The edge it asked for stands, so keeping the refusal would report as failed a link that works. The copy takes the server's edge from the event log.

**Tests:** `device/body-edges-live.test.ts › settles an edge two copies both made as one, and leaves no refusal`.

### `device/body-edge-lost`

When the write a body's edges were made from is answered `conflicted` on the body, or the device keeps that write as a conflicted copy (`device/conflicted-copy-door`), a device MUST take those edge writes out of the queue unsent.

**Reason:** the server kept another body on the item and wrote this one to a conflicted copy (`queue-and-verdicts/success-conflicted`), so the edges this body asked for are not the item's: a link taken out of the losing body would delete an edge the kept body names. The server draws the edges of a conflicted copy with the copy.

**Tests:** `device/body-edges-live.test.ts › sends no edge write whose body lost to another device's, and keeps the edge the kept body names`, `device/behind-a-create-live.test.ts › draws a link in text that became a conflicted copy from the copy alone`, `device/late-edit-after-type-move-live.test.ts › draws no link from the event for text that went to a conflicted note`.

### `device/body-edge-followed-copy`

When the write a body's edges were made from is sent to a conflicted copy (`queue-and-verdicts/edit-follows-copy`), a device MUST take those edge writes out of the queue unsent.

**Reason:** the body is then the conflicted copy's, not the item's, so an edge it asked for from the item would name what the item's body does not hold.

**Tests:** `device/body-edges-live.test.ts › sends no edge write from a body sent to the conflicted copy an edit ahead of it made, and keeps the edge the kept body names`.

### `device/body-name-saved`

When a link or an embed in a body names no item the copy can resolve, a device MUST save the body as typed.

**Reason:** an app has a person's save in its hand whatever the network is doing, so a name waits rather than refusing the save or being dropped.

**Tests:** `device/body-edges-live.test.ts › reports a name it cannot resolve, keeps the body as typed, and resolves it once the item arrives by catch-up`.

### `device/body-name-drain`

When a drain reaches the server, a device MUST resolve the pending names of the bodies it holds and send their edges in that drain.

**Tests:** `device/body-edges-live.test.ts › makes a references edge for a link to a held item, to one created earlier in the queue, and to one only the server holds`, `› waits offline, and resolves and sends at the drain after reconnecting`.

### `device/body-name-arrives`

When an item that a waiting name names reaches the copy by a catch-up or a hydration, a device MUST make the name's edge by the next drain.

**Tests:** `device/body-edges-live.test.ts › reports a name it cannot resolve, keeps the body as typed, and resolves it once the item arrives by catch-up`, `› resolves a waiting name at the next hydration`.

### `device/body-name-pending`

While a device has not asked the server about a name in a body, a device MUST answer the name `pending` when a caller reads the item's links and embeds.

**Tests:** `device/body-edges-live.test.ts › makes a references edge for a link to a held item, to one created earlier in the queue, and to one only the server holds`, `› makes an embed of an image and of a video, by name and by path, a references edge to the file`, `› waits offline, and resolves and sends at the drain after reconnecting`.

### `device/body-name-missing`

When the server's lookup names no item for a name in a body, a device MUST answer the name `missing` and make no edge.

**Tests:** `device/body-edges-live.test.ts › reports a name it cannot resolve, keeps the body as typed, and resolves it once the item arrives by catch-up`, `› resolves a waiting name at the next hydration`.

### `device/body-name-ambiguous`

When the server's lookup names more than one item for a name in a body, a device MUST answer the name `ambiguous` and make no edge.

**Tests:** `device/body-edges-live.test.ts › reports an ambiguous name and makes no edge`.

### `device/body-name-refused`

If the server refuses a body's edge write, then a device MUST answer the link `refused`, other than as `device/body-link-refused-met` says.

**Tests:** `device/body-edges-live.test.ts › reports a refused edge write against its link, and keeps the body`.

### `device/body-link-refused-met`

When a device takes from the copy stream a `references` edge event whose ID is greater than the `details.log_head` the server named in refusing a body link's edge, from the instance the copy follows, and the link's name answers that edge's to item alone in the copy, a device MUST answer the link with that item, other than an embed or a link whose item a file shows a `references` line to that item.

**Reason:** the edge the link asked for was made after the refusal, so the link names an item it references, as an accepted link does. A file that shows the line as well keeps the refusal, as `folder-sync/refused-edge-line-met` keeps the file's.

**Tests:** `device/folders-refused-met.test.ts › answers its target once the copy takes its edge from an event after the refusal's log head`.

### `device/body-links-read`

When a caller reads an item's links and embeds, a device MUST answer each link and each embed of a file in its body, in the order of the body, with its text as typed, the name it reads and the item it names or the reason it names none.

**Reason:** an app shows a link it can follow and an embedded file it can show or play, and has to show a name that resolves to nothing as unresolved rather than guess. The CLI reads them with `device items links`.

**Tests:** `device/body-edges-live.test.ts › reads an alias and a heading as the name before them, and a link in code as text`, `› makes an embed of an image and of a video, by name and by path, a references edge to the file`.

### `device/body-links-offline`

When a caller reads an item's links and embeds, a device MUST answer from the copy alone.

**Tests:** `device/body-edges-live.test.ts › waits offline, and resolves and sends at the drain after reconnecting`.

### `device/body-link-removed`

When a write takes a link or an embed out of a body, a device MUST queue the delete of the `references` edge the body named through it.

**Reason:** taking a link out removes its edge as in a folder (`folder-files/body-link-removal`). The body before the write is read against the same edges as the body after it, so a link both carry reads alike in both and is never removed by an edit elsewhere in the body.

**Tests:** `device/body-edges-live.test.ts › takes the edge with a link taken out, and leaves edges of another type and ones no body named`, `› makes an embed of an image and of a video, by name and by path, a references edge to the file`, `› agrees with a folder on the same item, and neither repeats the other's edge`.

### `device/body-link-removed-only`

When a write takes a link or an embed out of a body, a device MUST NOT delete an edge of another type between the same items, or a `references` edge no body named.

**Reason:** a body makes only `references`, so any other edge, an `attached-to` edge included, was made by somebody else. Taking an embed out leaves the file attached.

**Tests:** `device/body-edges-live.test.ts › takes the edge with a link taken out, and leaves edges of another type and ones no body named`, `› embeds an attached file by the text the attach answers, and references it beside the attachment`.

### `device/body-edge-waits`

When a body's change names an edge, a device MUST queue the edge's write to wait on the write that changed the body.

**Reason:** what waits on a refused write is refused with it (`queue-and-verdicts/dependency-refused`), so an edge never lands for a body the server refused.

**Tests:** `device/body-edges-live.test.ts › queues a body's edge to wait on the write that changed the body`.

### `device/body-retype`

When an edit moves an item to another type, a device MUST read the body before the edit from the old type's body property and the body after it from the new type's.

**Reason:** a body that a retype only moves makes no change to the item's edges.

**Tests:** `device/body-edges-live.test.ts › reads a retyped item's body in the property its new type keeps it in`.

### `device/body-edge-from-copy`

When an edit sent to a conflicted copy (`queue-and-verdicts/edit-follows-copy`, `queue-and-verdicts/own-text-copy`) changes its body, a device MUST queue the edges that the links and embeds of the change name from the conflicted copy, once the server has answered the edit and the working copy holds the conflicted copy.

**Reason:** the server draws a conflicted copy's edges only as it makes the copy, and the text is the conflicted copy's from then on.

**Tests:** `device/body-edges-live.test.ts › draws the links of text sent to a conflicted copy from that copy`, `device/late-edit-after-type-move-live.test.ts › draws a link typed behind text that conflicted from the conflicted note alone`.

### `device/body-older-version`

When an edit based on a version older than the one the copy holds changes an item's body, a device MUST read the body's edges from the item the server answers the edit with, once it answers.

**Reason:** the server merges such an edit (`queue-and-verdicts/as-read-sent-on-read`), and the copy cannot tell what the merge makes of the body until it is answered.

**Tests:** `device/body-edges-live.test.ts › reads an edit based on an older version once the server answers it, and sends its edges at the next drain`.

### `device/body-not-whole`

While a hydration has started and not completed, or its copy is stale, when a create or an edit changes an item's body, a device MUST read the body's edges from the item the server answers the write with, once it answers, and queue no edge write before then.

**Reason:** a copy that is not whole takes no edge write (`device/write-edge-refused-incomplete`), and a name in the body may answer to an item still to arrive. A queued write is sent only once the copy is whole, so its answer is read against a whole copy.

**Tests:** `device/refill.test.ts › queues a body edit with links while the copy is stale, and reads its links once the server answers it`.

### `device/body-link-renamed`

While the edge a body's link made stands, and the device held the body and that edge before the item the link named was renamed, a device MUST answer the link with that item.

**Reason:** a body and the edges another device made from it carry no record of which link made which edge. A device records it from the names it holds just before one of them changes, and before a hydration replaces what it holds, so a body and edge that reach it only after the rename are read by the names it holds then.

**Tests:** `device/body-edges-live.test.ts › takes the edge of a link to an item renamed since, when the link is taken out`, `› answers a link with the item it named when another item takes the old title, and a link to that item is added or taken out`, `› answers a link from another device with the item it named after a rename, when another item takes the old title`, `› keeps what a link from another device named through a hydration that lands its item renamed`, `› answers a link this device left missing with the item another device linked it to, after that item is renamed`.

### `device/body-link-kept`

While a body's link has a recorded item on a device and the edge to that item stands, a device MUST keep answering the link with that item when another link is added to the body or taken out of it, whatever items are then titled the same as the link's name.

**Reason:** a person did not edit the link, so it must not come to name another item because a later link makes a second item answer to its text. The edge is the record of what the link named, so it is read before any title.

**Tests:** `device/body-edges-live.test.ts › answers a link with the item it named when another item takes the old title, and a link to that item is added or taken out`.

### `device/body-link-typed-afresh`

When a write types a link whose spelling the body before the write did not carry, a device MUST NOT resolve the link from the record of what an earlier link of that spelling named.

**Reason:** a person who replaces a link with a new spelling chose it deliberately. A record left from a body that carried the spelling earlier, and since lost it, would otherwise send the new link to the old item and keep that item's edge.

**Tests:** `device/body-edges-live.test.ts › answers a link typed afresh by the titles, not by an earlier link of that spelling another device took out`.

### `device/body-link-taken-out-elsewhere`

When a body from the server lands on an item that no write of the device waits on, a device MUST NOT answer a link in a later body from the record of what a link of that spelling named, where the landed body does not carry that spelling.

**Reason:** another device that takes a link out and puts it back types it afresh, so the link names what its text names then, as `device/body-link-typed-afresh` says for a write on the device. An edit based on an older version waits until its answer is read (`device/body-older-version`), so it counts as a write that waits: that reading needs the record of every link the body carried before the edit.

**Tests:** `device/body-edges-live.test.ts › reads a link another device takes out and puts back by the titles, not by the item the link taken out named`, `› takes the edge of a link to a renamed item out with an edit based on an older version`.

### `device/body-link-renamed-removed`

When a write takes out of a body a link to an item renamed since its edge was made, a device MUST queue the delete of that edge.

**Tests:** `device/body-edges-live.test.ts › takes the edge of a link to an item renamed since, when the link is taken out`, `› answers a link with the item it named when another item takes the old title, and a link to that item is added or taken out`, `› takes the edge of a link to a renamed item out with an edit based on an older version`.

### `device/body-name-dropped`

If a body no longer carries a name that waits, whoever changed the body, then a device MUST NOT make the name's edge when an item it names arrives.

**Tests:** `device/body-edges-live.test.ts › stops waiting on a name once another writer takes it out of the body`.

### `device/embed-attached-first`

When an embed's name answers to a file attached to the item and to other file items, a device MUST resolve the embed to the attached file.

**Reason:** an embed is read against the item's attachments first, so an attach's embed text names the file it attached whatever else shares its name. A folder reads a document's embeds by the same rule, so a file the document references under the same name does not make the embed name nothing.

**Tests:** `device/body-edges-live.test.ts › reads an embed as the file attached to the item before other file items of that name`.

### `device/attach-embed`

When a device attaches a file to an item under a title that names it alone among the item's attachments, a device MUST answer the attach with the text that embeds it, `![[title]]`.

**Reason:** an app attaches a photo and writes its embed into the body, and saving that body references the file item the attach made, not a second file item, while the attach alone makes the file part of the item.

**Tests:** `device/body-edges-live.test.ts › embeds an attached file by the text the attach answers, and references it beside the attachment`.

### `device/embed-text`

When a caller asks for the text that embeds a file attached to an item, a device MUST answer `![[title]]` where the file's title names it alone among the item's attachments.

**Reason:** an app can write the embed of a file attached earlier. The CLI asks with `device items embed`.

**Tests:** `device/body-edges-live.test.ts › embeds an attached file by the text the attach answers, and references it beside the attachment`.

### `device/embed-text-not-file`

If the item named for an embed text is not a file item, then a device MUST refuse `invalid`.

**Tests:** `device/body-edges-live.test.ts › embeds an attached file by the text the attach answers, and references it beside the attachment`.

### `device/embed-text-not-attached`

If the file named for an embed text is not attached to the item named, then a device MUST refuse `invalid`.

**Reason:** an embed is read against the item's attachments first, and only those can be told apart offline.

**Tests:** `device/body-edges-live.test.ts › embeds an attached file by the text the attach answers, and references it beside the attachment`.

### `device/embed-table-pipe`

When an embed in a body, `![[name\|size]]`, sits inside a table cell, including a table in a quote or a callout, a device MUST read each `\|` in the embed as `|` before reading its name.

**Reason:** a table cell cannot hold a bare `|`, so an editor writes the size of a picture there as `![[t.png\|200]]`, which Obsidian shows as the file `t.png`. The text as written is what the embed is recorded and answered as.

**Tests:** `device/body-edges-live.test.ts › binds an embed with a size in a table cell, and one with a Markdown escape in its path, to its file`, `device/folders-frontmatter.test.ts › reads an embed's path as Obsidian reads one`.

### `device/destination-end`

When an embed, an image or a link gives its destination without angle brackets, a device MUST end the destination at the first whitespace or at the first `)` that closes no `(` of the destination, a backslash-escaped parenthesis opening and closing none, and read no embed where more than 32 `(` of the destination are open at once.

**Reason:** an editor writes `image%20(copy).png`, and an address can end `_(bar)`. CommonMark keeps balanced and escaped parentheses in a destination (https://spec.commonmark.org/0.31.2/#link-destination).

**Tests:** `device/body-edges-live.test.ts › binds an embed with a size in a table cell, and one with a Markdown escape in its path, to its file`, `device/folders-frontmatter.test.ts › reads an embed's path as Obsidian reads one`, `device/binding-item-display.test.ts › names and previews every shared case from the copy's catalog, without asking the server`.

### `device/embed-path-markdown-escape`

When an embed names a path, `![alt](path)`, a device MUST read the path in this order: first a backslash followed by an ASCII punctuation character as that character, then cut the path at the first `?` or `#`, then each percent escape as its byte.

**Reason:** an editor escapes an underscore in a file name, so `![](my\_pic.png)` shows `my_pic.png`. A path is a URL, so an escaped `?` or `#` is literal in the destination and still starts a query or a fragment: `![](a\?b.png?x=1)` names `a`. A file whose name holds `#` or `?` is written `a%23b.png` or `a%3Fb.png`, which the percent step reads after the cut. Percent escapes come last, so `%5C` stays a backslash that escapes nothing, and `![](my%5C_pic.png)` names `my\_pic.png`. A `![[name]]` embed is no path and is not unescaped, as Obsidian does not.

**Tests:** `device/body-edges-live.test.ts › ends an embed path at an escaped question mark or hash and keeps a percent-encoded one in the name`, `device/body-edges-live.test.ts › binds an embed with a size in a table cell, and one with a Markdown escape in its path, to its file`, `device/folders-frontmatter.test.ts › reads an embed's path as Obsidian reads one`.

### `device/embed-path-other-backslash`

When an embed names a path and a backslash in it is followed by anything but an ASCII punctuation character, a device MUST read the backslash as part of the path.

**Reason:** `![](a\b.png)` names `a\b.png`, as the Markdown rule for an escape leaves it.

**Tests:** `device/body-edges-live.test.ts › binds an embed with a size in a table cell, and one with a Markdown escape in its path, to its file`.

### `device/attach-title`

When a file is attached to an item under no title its caller gave, a device MUST title the file item with the first of its name, `name 2.ext`, `name 3.ext` that no other attachment of the item answers to.

**Reason:** two attachments of one item under one name would make an embed of either name both, which is the usual case for pasted images, all called `image.png`.

**Tests:** `device/body-edges-live.test.ts › embeds an attached file by the text the attach answers, and references it beside the attachment`.

### `device/attach-title-given`

When a file is attached to an item under a title its caller gives, a device MUST title the file item with that title.

**Tests:** `device/body-edges-live.test.ts › keeps a title its caller gives, and answers no embed text where that title is shared`.

### `device/attach-embed-shared`

If a file is attached to an item under a title another of the item's attachments answers to, then a device MUST answer the attach with no embed text.

**Reason:** an embed of a shared title would name both attachments.

**Tests:** `device/body-edges-live.test.ts › keeps a title its caller gives, and answers no embed text where that title is shared`.

## A link's parts and what it could name

An editor shows a link's parts where they sit in its text and offers the items a link could name, read from the device so that no app keeps a copy of the link grammar.

### `device/link-parts`

When a caller asks for the links in a text, a device MUST answer each link in the order of the text, repeats included, with its text as written, the text between its brackets trimmed and read by `device/link-table-pipe`, and its name, its heading and its alias.

**Reason:** an editor highlights every link it shows, including a repeat and a link to a heading of the same text, which makes no edge. The CLI reads them with `device items link-parts`.

**Tests:** `device/link-parts.test.ts › splits a link into its name, heading and alias, placed in UTF-16 code units`, `› closes a link at the last opening on its line, so an unclosed one takes nothing after it`.

### `device/link-parts-blank`

When a caller asks for the links in a text, a device MUST NOT answer brackets that hold only white space, such as `[[ ]]`, as a link.

**Reason:** blank brackets name nothing, and a body makes no edge of them.

**Tests:** `device/link-parts.test.ts › reads a blank pair of brackets as no link`.

### `device/link-parts-positions`

When a caller asks for the links in a text, a device MUST place each link and each of its parts as a range of UTF-16 code units in the text.

**Reason:** Swift's `NSString`, TextKit and a JavaScript string count text in UTF-16 code units, so an editor can use a range as it is answered.

**Tests:** `device/link-parts.test.ts › splits a link into its name, heading and alias, placed in UTF-16 code units`.

### `device/link-parts-split`

When a caller asks for the links in a text, a device MUST read each link's name as the text before the first `|` or `#`, the heading as the text from a `#` that comes before any `|` up to the next `|`, and the alias as the text after that `|`, each trimmed, with an empty heading or alias answered as none.

**Reason:** the name is what `device/body-link-forms` binds a link by, so an editor highlights the part that names the item.

**Tests:** `device/link-parts.test.ts › splits a link into its name, heading and alias, placed in UTF-16 code units`, `› reads the alias as everything after a bar that comes before any hash`.

### `device/link-parts-row`

When a caller asks for the links in a text, a device MUST answer a heading that begins with `^` as the link's row, the text after the `^` trimmed, and answer no heading for that link.

**Reason:** `[[item#^row]]` names a row of the item, as Obsidian names a block (`tables.md`, "Linking to a row"), so an editor can show the row a link points at.

**Tests:** `device/link-parts.test.ts › reads a heading that begins with a caret as the row the link names`.

### `device/body-link-row`

When a body carries `[[name#^row]]`, a device MUST make the link's `references` edge to the item that `name` names, whatever row it names.

**Reason:** a link to a row stays a link to its item; rows have no edges.

**Tests:** `device/body-edges-live.test.ts › makes the edge of a link to a row to the row's item, and none for a link to a row alone`.

### `device/body-link-row-only`

When a body carries a link that names only a row, `[[#^row]]`, a device MUST NOT make an edge of it.

**Tests:** `device/body-edges-live.test.ts › makes the edge of a link to a row to the row's item, and none for a link to a row alone`.

### `device/link-parts-text`

When a caller asks for the links in a text, a device MUST NOT answer an embed, or a link in inline code, a code block or a comment.

**Reason:** these are the places `device/body-link-text` reads as text, so an editor shows as a link only what can make an edge.

**Tests:** `device/link-parts.test.ts › reads a link in code, a comment or an embed as text`.

### `device/link-bounds`

A device MUST read a link or an embed, in a body or in a text a caller asks about, as running from the last `[[` before its `]]` on the same line, so that a `[[` with no `]]` after it on its line opens nothing.

**Reason:** a `[[` typed and not yet closed would otherwise take the text after it, and the links in it, into one name. An embed is bounded the same way, so one span of text is never read as both an embed and a link.

**Tests:** `device/link-parts.test.ts › closes a link at the last opening on its line, so an unclosed one takes nothing after it`, `› reads a long text with many unclosed links`, `› reads a body's edges by the same bounds, so an unclosed link takes nothing after it`.

### `device/link-bounds-pairs`

A device MUST read the `[` characters of a line as pairs from the start of the line, so that a `[` left over after a `[[` is part of the link's name: `[[[b]]` names `[b`.

**Reason:** an opening is found where a pair starts, not at every `[`, so a run of three brackets opens once.

**Tests:** `device/link-parts.test.ts › closes a link at the last opening on its line, so an unclosed one takes nothing after it`.

### `device/link-bounds-code`

A device MUST read a link's name, heading and alias from the text as written, code included, between brackets found outside inline code, code blocks and comments, so a name that holds a code span keeps that code span, and a closing pair of brackets inside a code span closes no link.

**Reason:** the brackets follow `device/body-link-text`, while the name is what the person typed between them.

**Tests:** `device/link-parts.test.ts › finds the brackets outside code but takes the name with the code in it`.

### `device/link-backslash`

A device MUST read a backslash in a link, or before its brackets, as part of the text, except that `device/link-table-pipe` reads `\|` in a link in a table cell as `|`.

**Reason:** Marfa defines no other escape in a link, so an editor and the edges read `\[[name]]` alike. The one escape is the pipe of a link's alias in a table cell, which a table needs.

**Tests:** `device/link-parts.test.ts › keeps a backslash as part of the text`, `device/link-parts.test.ts › keeps a backslash outside a table cell, where a line with no delimiter row is no table`.

### `device/link-table-pipe`

When a link in a body, or in a text a caller asks about, sits inside a table cell, including a table in a quote or a callout, a device MUST read each `\|` in the link as `|` before reading its name, its heading and its alias.

**Reason:** a table cell cannot hold a bare `|`, so an editor writes a link's alias there as `[[Plan\|Label]]`, which Obsidian shows as a link to `Plan`. A line is in a cell by the same reading as `device/embed-table-pipe`, so a line with no delimiter row under its header is no table, and code in a cell stays unread. The text as written is what the link is answered as.

**Tests:** `device/link-parts.test.ts › reads an escaped pipe in a link in a cell of %s as the bar, placed where it was written`, `device/link-parts.test.ts › leaves code in a table cell unread, and a table in a fence is no table`, `device/body-edges-live.test.ts › makes the edge of a link with an escaped pipe in a cell of %s`, `device/body-edges-live.test.ts › holds a link with an escaped pipe in a table cell under its name, until the item arrives`, `device/body-edges-live.test.ts › keeps the backslash of a link outside a table, whose name then matches nothing`.

### `device/link-parts-no-copy`

When a caller asks for the links in a text, a device MUST answer without a working copy.

**Tests:** `device/link-parts.test.ts › splits a link into its name, heading and alias, placed in UTF-16 code units`.

### `device/link-candidates`

When a caller asks what a link could name, a device MUST answer every item the copy holds outside the bin that the link's name answers to by id, title or file path, without regard to case or Unicode normalization form.

**Reason:** an editor offers the items a link could name as it is typed, and as `folder-documents/edge-name-normalization` reads a name. The CLI asks with `device items link-candidates`.

**Tests:** `device/link-parts.test.ts › lists every item a name answers to, without regard to case or Unicode form`, `› binds an id the copy holds, and lists no item the copy does not hold`.

### `device/link-candidates-whole`

When a caller asks what a link with a heading or an alias could name, a device MUST answer the items its whole text answers to as well as those its name answers to.

**Reason:** the whole text naming another item makes the link ambiguous (`folder-documents/body-link-ambiguity`).

**Tests:** `device/link-parts.test.ts › lists both readings where the whole text and the name before a mark each answer`.

### `device/link-candidates-ambiguous`

When more than one item the copy holds answers to a link a caller asks about, and none binds it, a device MUST answer the link `ambiguous`.

**Tests:** `device/link-parts.test.ts › lists every item a name answers to, without regard to case or Unicode form`, `› lists both readings where the whole text and the name before a mark each answer`.

### `device/link-candidates-bound`

When a caller asks what a link in an item's body could name, a device MUST answer the link `bound`, with the item, where saving the link in that body would bind it to that item without asking the server, making its edge or keeping the one it has.

**Reason:** an editor shows a link as followable only where the device binds it without the server, by `device/body-link-by-id`, `device/body-link-id-first` and the item's existing `references` edges.

**Tests:** `device/link-parts.test.ts › answers a link in an item's body as saving it there would bind it`.

### `device/link-candidates-id`

When a caller asks what a link by the id of an item the copy holds outside the bin could name, a device MUST answer the link `bound`, with that item.

**Tests:** `device/link-parts.test.ts › binds an id the copy holds, and lists no item the copy does not hold`.

### `device/link-candidates-unresolved`

If no item binds a link a caller asks about and at most one item the copy holds answers to it, then a device MUST answer the link `unresolved`.

**Reason:** the copy holds a slice, so it cannot tell that an item it holds is the only one, and an item outside the slice is not listed; the server's lookup decides once the link is saved (`device/body-link-by-title`).

**Tests:** `device/link-parts.test.ts › lists every item a name answers to, without regard to case or Unicode form`, `› binds an id the copy holds, and lists no item the copy does not hold`.

### `device/link-candidates-bin`

When a caller asks what a link could name, a device MUST NOT answer an item in the bin, by id, title or file path, or as the item the link's existing edge names.

**Reason:** the server's lookup names no item in the bin, so a link never binds one, and saving a body never binds a link to one either.

**Tests:** `device/link-parts.test.ts › never lists an item in the bin`.

### `device/link-candidates-offline`

When a caller asks what a link could name, a device MUST answer from the copy alone.

**Tests:** `device/link-parts.test.ts › lists every item a name answers to, without regard to case or Unicode form`, `› answers a link in an item's body as saving it there would bind it`.

### `device/link-candidates-host`

If a caller asks what a link in the body of an item the copy does not hold could name, then a device MUST refuse `not_found`.

**Tests:** `device/link-parts.test.ts › answers a link in an item's body as saving it there would bind it`.

## Ids a caller names

### `device/id-format`

When a caller creates an item through a working copy under an id of its own, a device MUST refuse an id that is not a lowercase UUIDv7 `validation` with the code `invalid_id`, before it saves or queues anything.

**Reason:** the server refuses such an id (`items/create-id-format` and `items/get-malformed-id`). A copy that queued one would show an item that can never reach the server, and could not read the item back to put itself right when the create was refused.

**Tests:** `device/local-refusals.test.ts › refuses a create or an edge naming an id the server refuses, before it saves or queues anything`.

### `device/edge-id-format`

When a caller creates an edge through a working copy under an id of its own, a device MUST refuse an id that is not a lowercase UUIDv7 `validation` with the code `invalid_id`, before it saves or queues anything.

**Reason:** the server refuses such an id on `POST /edges` as on `POST /items`.

**Tests:** `device/local-refusals.test.ts › refuses a create or an edge naming an id the server refuses, before it saves or queues anything`.

### `device/read-back-invalid-id`

When the server answers a read-back by id `400 invalid_id`, a device MUST take the answer as the server holding no such item.

**Reason:** an id the server could never have given an item names no item, as plainly as a `404` says so. Read as a failure, the read-back would stay owed, the item the create showed would stay in the copy, and a discard of the create would be refused while the read-back waited.

**Tests:** `device/verdicts.test.ts › refused: takes a read-back answered 400 invalid_id as the server holding no such item`.

## Items only their own operation writes

### `device/system-write-refused`

If a caller creates an item of a `system.*` type through a working copy, retypes an item to one, or edits, deletes, restores or moves to another state a `system.*` item the copy holds, then a device MUST refuse it `forbidden`, carrying the server's `403 type_not_permitted`.

**Reason:** the server refuses every such write through the item operations to every key (`items/system-types`), and a copy that queued one would show a change that never lands until a drain says so. A restore of an item the copy does not hold names no type the copy knows, so it is queued and left to the server.

**Tests:** `device/local-refusals.test.ts › refuses an item write to a system item on every door, before it saves or queues anything`.

### `device/system-write-nothing-saved`

When a device refuses a write to a `system.*` item `type_not_permitted`, a device MUST save and queue nothing of the write.

**Tests:** `device/local-refusals.test.ts › refuses an item write to a system item on every door, before it saves or queues anything`.

### `device/system-folder-refusal-message`

When a device refuses a write to a `system.folder` item `type_not_permitted`, a device MUST name the folder operations in the refusal's message.

**Reason:** a folder is written through its own operations (`items/folder-create`), which a working copy sends at once.

**Tests:** `device/local-refusals.test.ts › refuses an item write to a system item on every door, before it saves or queues anything`.

## Before a first hydration

### `device/drain-no-cursor`

If a caller drains a working copy that has never completed a hydration, then a device MUST refuse the drain `no_cursor`, sending nothing and leaving the queue as it was.

**Reason:** each answer is read back under the reach a hydration gives the copy (`queue-and-verdicts/success-read-again` and `queue-and-verdicts/refused-read-again`), so a copy without one would send its first write, fail to settle the answer, and fail the same way at every later drain.

**Tests:** `device/save-before-sync-live.test.ts › refuses a drain before its first hydration, sending nothing and keeping the queue`.

### `device/drain-incomplete`

If a caller drains a working copy whose hydration is in progress or was interrupted, and the copy is not stale (`device/stale-kept`), then a device MUST refuse the drain `hydration_incomplete`, sending nothing and leaving the queue as it was.

**Tests:** `device/working-copy.test.ts › takes writes to new items only after an interrupted hydration, and sends none`, `device/refill.test.ts › takes writes to the items it holds and new ones, sending none until it is whole`.

### `device/drain-expired`

If a caller drains a working copy whose cursor has aged out, then a device MUST refuse the drain `copy_expired`, sending nothing.

**Tests:** `device/working-copy.test.ts › reports complete for a copy whose cursor aged out until a catch-up learns it, asking nothing to report`, `device/refill.test.ts › queues writes while it refills, sends none, and lays a newer page under them`.

### `device/stale-refused-reason`

If a caller drains or catches up a stale copy (`device/stale-kept`), whether or not a refill has started, then a device MUST refuse it `copy_expired` with the reason `catchup_too_old`, sending nothing.

**Reason:** the advice that fits is to fill the copy again, which keeps what it holds, rather than to wait for a hydration nobody started.

**Tests:** `device/refill.test.ts › queues writes while it refills, sends none, and lays a newer page under them`, `› answers stale through an interrupted refill, sweeping nothing, and carries on in place`.

### `device/catalog-served`

Where a working copy names a server, when a caller reads the server's item types or edge types, a device MUST answer the types the server lists, before a first hydration as after it.

**Reason:** a slice of every type the key reads names each namespace under `.*`, and an app learns the namespaces from the catalog before it hydrates.

**Tests:** `device/save-before-sync-live.test.ts › reads the server's catalog before its first hydration, leaving the copy's own as it was`.

### `device/catalog-served-unheld`

When a device reads the server's item types or edge types, a device MUST leave the copy's own catalog, its catalog version and its declared types as they were.

**Reason:** holding the server's catalog would replace the declared types the copy checks saves against while it is offline.

**Tests:** `device/save-before-sync-live.test.ts › reads the server's catalog before its first hydration, leaving the copy's own as it was`.

### `device/catalog-no-server`

Where a working copy names no server, if a caller reads the server's item types or edge types, then a device MUST refuse `no_server`.

**Reason:** an answer from the copy's own catalog would pass the shipped and declared types off as the server's.

**Tests:** `device/save-before-sync.test.ts › refuses a read of the server's catalog with no_server, answering no types from its own`.

## Type names in a local read

### `device/type-grammar`

If a local list or search names a `type`, or a type list with an entry, outside the server's type grammar (`types/id-grammar` and `types/id-reserved-scope-root`), then a device MUST refuse it `validation` with the code `validation_error`.

**Reason:** a local read that answered an empty list would say the type holds nothing where the server says the name is no type at all, so a mistyped name would go unnoticed offline and fail only online. One bad entry refuses the whole list, as on the server (`search-and-filters/type-list`).

**Tests:** `device/local-refusals.test.ts › refuses a list or a search naming a type outside the server's grammar`, `device/read-lists.test.ts › refuses the list for an entry it would refuse alone`, `› refuses the global wildcard, alone or in a list`.

### `device/type-unknown`

If a local list or search names a `type`, or a type list with an entry, that is a well-formed concrete type identifier (`device/type-grammar`) and the working copy's catalog does not hold it, then a device MUST refuse it with the code `unknown_type`.

**Reason:** an empty page is the one answer a caller cannot tell from a type that holds nothing, so a mistyped name, a type registered under another handle and a type deleted since the copy last read the catalog would read as nothing here offline and fail only online, where the server refuses them (`search-and-filters/type-unknown`). The copy holds the server's whole registry whatever its key reads, so a registered type the key may not read is not refused here, and a wildcard is not refused, because what it names may be nothing (`search-and-filters/type-wildcard-none`). A copy answers by the catalog it last read: a type registered since is refused until the copy reads the catalog again.

**Tests:** `device/local-refusals.test.ts › refuses a list or a search naming a type its catalog does not hold, as the server does`, `device/read-lists.test.ts › refuses the list for an entry it would refuse alone`.

## Search, matched as the server matches

The rules below correspond to the `search-and-filters` rules of the same names. A hit for a table row is the server's search's alone (`tables/search-row-hit`).

### `device/search-no-rows`

A device MUST NOT answer a local search with a hit for a row of a table, whether or not the copy holds the table's rows.

**Reason:** a copy holds the rows of only the tables it was asked to hold whole, and only up to a cap, so a hit for a row would depend on what the copy holds where the server's answer does not.

**Tests:** `device/tables-live.test.ts › answers a local search with the items alone, though the copy holds the rows the server's search answers`.

### `device/search-stem`

A device MUST reduce every word of the indexed text and of a query to its stem, so that `run` followed by another word matches `running` and `runs` and not `runner`.

**Reason:** a device that matched whole words only would lose an item that the server finds (`search-and-filters/search-stem`).

**Tests:** `device/search-live.test.ts › answers the server's hits, in the server's order: $name: $query`.

### `device/search-all-words`

When a query is not wholly inside double quotes, a device MUST match only the items in which every whitespace-separated word of it matches, in any order and in any column.

**Tests:** `device/search-live.test.ts › answers the server's hits, in the server's order: $name: $query`.

### `device/search-last-prefix`

When a query is not wholly inside double quotes, a device MUST match its last word as the start of a word.

**Tests:** `device/search-live.test.ts › answers the server's hits, in the server's order: $name: $query`.

### `device/search-earlier-whole`

When a query is not wholly inside double quotes, a device MUST match every word of it but the last as a whole stem.

**Reason:** a prefix on every word would match `marshland` for `marsh landscape`, which the server does not.

**Tests:** `device/search-live.test.ts › answers the server's hits, in the server's order: $name: $query`.

### `device/search-phrase`

When a query begins and ends with a double quote and holds at least one character between them, a device MUST match the text between them as a phrase, with its words adjacent and in order.

**Tests:** `device/search-live.test.ts › answers the server's hits, in the server's order: $name: $query`.

### `device/search-phrase-whole`

When a query is a phrase, a device MUST match the last word of the phrase as a whole stem and not as a prefix.

**Tests:** `device/search-live.test.ts › answers the server's hits, in the server's order: $name: $query`.

### `device/search-quote-text`

When a double quote in a query is not the first and the last character of a phrase, a device MUST read it as text.

**Tests:** `device/search-live.test.ts › answers the server's hits, in the server's order: $name: $query`.

### `device/search-trim`

When a query has Unicode `White_Space` around it, a device MUST ignore it.

**Tests:** `device/search-live.test.ts › answers the server's hits, in the server's order: $name: $query`.

### `device/search-syntax-text`

A device MUST read an operator word, a column name before a colon, a star, a leading minus and a double quote inside a word of a query as words to match, and never as search syntax.

**Tests:** `device/search-live.test.ts › answers the server's hits, in the server's order: $name: $query`.

### `device/search-no-word`

When a query holds only spaces, a device MUST match nothing.

**Tests:** `device/search-live.test.ts › answers the server's hits, in the server's order: $name: $query`.

### `device/search-q-bound`

If a local search names a query longer than 500 characters once its surrounding whitespace is trimmed, or one not wholly inside double quotes with more than 16 distinct whitespace-separated words, then a device MUST refuse it `validation`, carrying the server's `validation_error`.

**Reason:** a character outside the Basic Multilingual Plane counts once (`search-and-filters/search-q-length`), and a repeated word does not count again (`search-and-filters/search-repeated-word`).

**Tests:** `device/local-refusals.test.ts › refuses a search query past the server's bound, and takes one at it`.

### `device/tags-bound`

If a local list or a local search names more than 100 distinct tags, or a tag longer than 128 characters, then a device MUST refuse it `validation`, carrying the server's `validation_error`.

**Reason:** blank entries and repeats do not count (`search-and-filters/tags-count`).

**Tests:** `device/local-refusals.test.ts › refuses tags past the server's bound on a list and a search, and takes them at it`.

### `device/index-fields`

While an item is not in the bin, a device MUST match a query against the item's `title`, `body`, `description` and `name` where each is a string, every other string property its type declares or inherits, and its tags.

**Tests:** `device/search-live.test.ts › answers the server's hits, in the server's order: $name: $query`, `device/restore-search.test.ts › finds an item moved from the bin to active`, `› finds an item by a tag added here and not by one removed here`.

### `device/index-order`

When a query is a phrase, a device MUST read the string properties of an item beyond the four core ones in the order of their names, and its tags in byte order.

**Tests:** `device/search-live.test.ts › answers the server's hits, in the server's order: $name: $query`.

### `device/index-unsearchable`

A device MUST NOT match a property that its type declares as a string with `searchable: false`.

**Reason:** the properties a person marked private stay unmatched.

**Tests:** `device/search-live.test.ts › answers the server's hits, in the server's order: $name: $query`.

### `device/index-undeclared`

A device MUST NOT match a property that the item's type does not declare.

**Tests:** `device/search-live.test.ts › answers the server's hits, in the server's order: $name: $query`.

### `device/index-file-text`

When a device holds a file item that is not in the bin and whose `extracted_text` the server has written, a device MUST match a query against that text as it matches every other string property the item's type declares or inherits.

**Reason:** a working copy finds a file by its text offline as the server does online (`search-and-filters/search-file-text`).

**Tests:** `device/search-file-text-live.test.ts › answers the server's hits, in the server's order, once its copy holds the extracted text`.

### `device/index-file-text-pending`

While the copy of a file item that a device holds carries no `extracted_text`, a device MUST match the item by its other searchable properties and its tags alone.

**Tests:** `device/search-file-text-live.test.ts › answers the server's hits, in the server's order, once its copy holds the extracted text`.

### `device/index-type-change`

A device MUST match each item it holds by what the types of its current catalog mark searchable, so a changed catalog that the device takes changes what its items match.

**Reason:** what an item contributes to the index is decided when it is written, so without this an item would keep answering by the fields its type had.

**Tests:** `device/search-live.test.ts › holds a changed type's searchable fields against items it already holds`.

### `device/rank-bm25`

A device MUST order hits by BM25 over the `title`, `body`, `description`, `name`, extra properties and tags, best first, counting a word in the `title` three times as much as the same word in any other of them.

**Reason:** a person names a thing by its title, so an item that holds the query in its title comes before one that holds it only elsewhere, other things equal. BM25 is relative to the items of the index it ranks in, so a device that holds a slice of the instance scores by that slice: its order equals the server's only where the items they hold are the same.

**Tests:** `device/search-live.test.ts › answers the server's hits, in the server's order: $name: $query`.

### `device/rank-ties`

A device MUST order hits of equal rank by item identifier, ascending.

**Tests:** `device/search-live.test.ts › answers the server's hits, in the server's order: $name: $query`.

### `device/excerpt-words`

When a hit's text matches the query, a device MUST write an excerpt of at most 32 words.

**Tests:** `device/search-live.test.ts › excerpts a match as the server does, from the column that holds it`.

### `device/excerpt-column`

A device MUST draw the excerpt of a hit from the column that matches it best.

**Tests:** `device/search-live.test.ts › excerpts a match as the server does, from the column that holds it`.

### `device/excerpt-mark`

A device MUST wrap each matched word of an excerpt in `<mark>` and `</mark>`.

**Tests:** `device/search-live.test.ts › excerpts a match as the server does, from the column that holds it`.

### `device/excerpt-cut`

When an excerpt cuts the text, a device MUST write `...` where it is cut.

**Tests:** `device/search-live.test.ts › excerpts a match as the server does, from the column that holds it`.

### `device/excerpt-escaped`

A device MUST write an excerpt as HTML in which every `&`, `<`, `>`, `"` and `'` of the item's text is escaped as `&amp;`, `&lt;`, `&gt;`, `&quot;` and `&#39;`.

**Reason:** an app shows the excerpt as HTML, and an item's text is never markup for that app to render.

**Tests:** `device/search-live.test.ts › escapes the item's text in an excerpt as the server does`.

### `device/excerpt-markup`

A device MUST NOT put markup in an excerpt other than pairs of `<mark>` and `</mark>`, each pair opened before it closes.

**Tests:** `device/search-live.test.ts › escapes the item's text in an excerpt as the server does`.

## The codes a refusal carries

A refusal the CLI reports carries one `code`, a lowercase snake case word. The first table lists the codes the working copy gives, which an app built on a binding switches on, and the second the codes only the CLI adds.

| Code                   | Meaning                                                                                                                                                                                                                                                                                                                 |
| ---------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `not_found`            | Nothing is at what the call named: a server answered `404`, or the working copy does not hold it. The envelope's `server` or `local` member says which.                                                                                                                                                                 |
| `unauthorized`         | The credential was refused: a server answered `401`, or a credential the working copy relied on was.                                                                                                                                                                                                                    |
| `forbidden`            | The credential lacks a permission the call needs: a server answered `403`, or the copy's own reading of what the credential reaches refused it.                                                                                                                                                                         |
| `validation`           | A value the caller gave breaks a rule of the data: a property, a tag, a link, an id, an edge, a batch of table rows, a table read or a query that the type or the server's rules do not take. A server answered `400` or `422`, or the copy applied the same rule itself. `server.code` or `local.code` names the rule. |
| `invalid`              | The call is wrong for this device whatever the data: an argument that cannot be read, a path or a file that cannot be used, or a state that does not allow the call. No rule of the data is named, and a refusal the copy makes carries no server code.                                                                 |
| `unknown_type`         | The call names a type the catalog does not hold, or a server answered `unknown_type`.                                                                                                                                                                                                                                   |
| `rate_limited`         | A server answered `429`, or asked the device to wait.                                                                                                                                                                                                                                                                   |
| `server`               | A server answered a status that no other code names.                                                                                                                                                                                                                                                                    |
| `io`                   | Reading or writing a file or a stream failed.                                                                                                                                                                                                                                                                           |
| `network`              | The server could not be reached, or the connection failed or timed out.                                                                                                                                                                                                                                                 |
| `unnamed_answer`       | An answer named no contract, so it came from something in front of the server.                                                                                                                                                                                                                                          |
| `decoding`             | An answer or a stored value could not be read as the shape the contract describes.                                                                                                                                                                                                                                      |
| `store`                | The working copy's store failed for a reason of its own.                                                                                                                                                                                                                                                                |
| `store_busy`           | Another program's write holds the store, and a fresh attempt may clear it.                                                                                                                                                                                                                                              |
| `storage_full`         | The volume that holds the store or the file cache is full.                                                                                                                                                                                                                                                              |
| `signed_out`           | The sign-in the call used has ended, so only a new one lets it through.                                                                                                                                                                                                                                                 |
| `renewal_refused`      | The app renewed the credential and the renewal failed without ending the sign-in: the server refused it, answered a redirect, or answered what the app could not read. Queued writes stay, and the next refusal renews again.                                                                                           |
| `no_keychain`          | The credential store cannot be used.                                                                                                                                                                                                                                                                                    |
| `redirect`             | The server answered a redirect, which the device does not follow.                                                                                                                                                                                                                                                       |
| `no_server`            | The call needs a server and none is configured.                                                                                                                                                                                                                                                                         |
| `no_cursor`            | The copy holds no event cursor, so it must hydrate first.                                                                                                                                                                                                                                                               |
| `hydration_incomplete` | The copy is not whole: a hydration is under way or unfinished.                                                                                                                                                                                                                                                          |
| `no_catalog`           | The copy has never held the server's type catalog.                                                                                                                                                                                                                                                                      |
| `reading_handle`       | The handle is a reading handle, and another process holds the writer.                                                                                                                                                                                                                                                   |
| `wrong_schema`         | The store was made by another build of the core, which only that build can read.                                                                                                                                                                                                                                        |
| `store_damaged`        | The store's file cannot be read whole: part of it is damaged, or it is empty beside a log that holds writes.                                                                                                                                                                                                            |
| `unsent_differs`       | A store's removal was refused, because the unsent writes it holds are not those its confirmation was given with.                                                                                                                                                                                                        |
| `copy_expired`         | The copy can no longer be kept current, and is rebuilt from the server.                                                                                                                                                                                                                                                 |
| `stream_incomplete`    | The event stream ended before it finished.                                                                                                                                                                                                                                                                              |
| `wrong_server`         | The file belongs to another server.                                                                                                                                                                                                                                                                                     |
| `bytes_absent`         | The bytes of a file are not held and cannot be fetched.                                                                                                                                                                                                                                                                 |
| `no_room`              | A file would not fit in the room left on the volume that holds the file cache.                                                                                                                                                                                                                                          |
| `contract_mismatch`    | An answer was on a contract this build does not speak.                                                                                                                                                                                                                                                                  |
| `server_too_old`       | The server runs a release older than the oldest this build works with, so nothing was sent past its root.                                                                                                                                                                                                               |
| `canceled`             | The caller's stop was raised before the call finished.                                                                                                                                                                                                                                                                  |
| `first_sync_waiting`   | A folder's first sync waits for confirmation, and nothing is written or sent until it is given.                                                                                                                                                                                                                         |
| `sync_paused`          | A directory's sync is paused, so nothing is read from the server's side or written on either side until it resumes.                                                                                                                                                                                                     |
| `not_answerable`       | The copy does not hold what a count needs, so only the server can answer it. No other failure carries it, so a caller that asks the server on it never repeats a request that failed for another reason.                                                                                                                |
| `fault`                | The core itself failed, and a panic it caught ended the call.                                                                                                                                                                                                                                                           |

| Code                     | Meaning                                                                                                                       |
| ------------------------ | ----------------------------------------------------------------------------------------------------------------------------- |
| `usage`                  | The command line or the profile file was wrong.                                                                               |
| `watch`                  | The folder watch failed.                                                                                                      |
| `instance_changed`       | A folder's server answers as another Marfa instance, which holds neither the folder nor its key.                              |
| `server_restored`        | A folder's own server was rolled back to an earlier point, so the folder stopped until it is removed and added again.         |
| `install`                | The service manager, Docker, Tailscale or the server did not do what `marfa server` needs.                                    |
| `no_store`               | The command names no working copy, or none is at the path it names.                                                           |
| `no_credential`          | No credential is held for the server.                                                                                         |
| `key_command`            | A profile's key command gave no key.                                                                                          |
| `device_code_ended`      | The device code `login` waits on is no longer valid, and a new `login` replaces it.                                           |
| `sign_in_ended`          | The sign-in that `plugins sign-in --wait` or `plugins install` waits on failed, expired or was replaced, so no token was set. |
| `preview_ended`          | The mapping preview `plugins mapping preview --wait` waits on failed, or ended before the connector answered.                 |
| `blobs_missing`          | An archive lacks blobs its manifest names.                                                                                    |
| `docs_page_not_found`    | The docs site has no page at the path.                                                                                        |
| `docs_section_not_found` | The docs page has no heading of that name.                                                                                    |
| `docs_unreachable`       | The docs site cannot be read.                                                                                                 |
| `conflict`               | A server answered `409` to a command.                                                                                         |
| `too_large`              | A server answered `413` to a command.                                                                                         |
| `plugins_unreachable`    | The plugins release, or the address `MARFA_PLUGINS_URL` names, could not be read.                                             |
| `connector_host`         | The connector host couldn't be set up on this computer, or its program isn't running.                                         |
| `apple_bridge`           | The Apple bridge couldn't be set up on this Mac, or the plugin that needs it can't be set up from this computer.              |
| `first_run_failed`       | The first run of a plugin's connector, which `plugins install` waited for, failed.                                            |
| `plugins_unproven`       | The plugins release has no tag or no proof, or its proof does not show the plugins release workflow made it at that tag.      |
| `release_check_failed`   | The server's check for a new release, which `update check` asked for, failed.                                                 |
| `file_name_mismatch`     | A file in a plugin's source folder is not named after the id it defines.                                                      |
| `cloud_link_failed`      | A Marfa Cloud link the command waited on ended as failed, or ended before it was made.                                        |

### `device/error-codes-closed`

The CLI MUST give the `code` of every refusal it reports as one of the codes in the two tables of this section.

**Reason:** an app or a script branches on the code, so a code outside the tables is one nobody was told of.

**Tests:** `device/error-codes.test.ts › gives representative refusals codes from the contract's tables`.

### `device/error-codes-help`

The CLI MUST list in its help, as the codes a refusal can carry, exactly the codes of the two tables of this section.

**Reason:** a code the core or the CLI adds without a line here fails this rule, so the tables stay the whole set.

**Tests:** `device/error-codes.test.ts › lists in its help exactly the codes the contract lists`.

### `device/refusal-server-answered`

If a server answered the request a call is refused for, then a device MUST carry the answer's `status`, `code` and `details` as the refusal's `server` member, whatever code it names the refusal by.

**Reason:** the member is what an app reads to tell the server's word from the device's own, and the same answer reads the same through the command line and a binding.

**Tests:** `device/refusal-answers.test.ts › names the answer behind a copy a hydration expired, with the details the server sent`, `› names the answer a server gave a refused read of its types`, `› names the answer a server gave for a folder it does not hold, where a folder is added`, `device/folders-contract-a.test.ts › names the answer a server gave when it accepts a settings edit and then does not return the folder`.

### `device/refusal-server-absent`

If no server answered the request a call is refused for, then a device MUST carry no `server` member on the refusal.

**Reason:** an app that read a status from a refusal the working copy made on its own would conclude that the server was asked.

**Tests:** `device/refusal-answers.test.ts › carries no server answer on a refusal the copy made without asking`.

## What the real server cannot be made to produce

The device fixtures drive a scripted server where the precondition cannot be arranged over the wire against the real one. `device/fidelity.test.ts` asserts that every scripted answer the real server can also give matches the real one's shape; these are the answers it cannot check.

- **Invalid copy proof.** The real server does not omit or forge its certificate, listing classification or completion marker, so scripted answers exercise fail-closed decoding.
- **A type with a missing or unrecognized origin.** The real server always includes an origin from its contract, so `device/catalog.test.ts` scripts the missing and unrecognized values to exercise `device/catalog-type-provenance`.
- **A transport failure.** A dropped connection, a refused connection and a read that times out are properties of the network between the device and the server. Nothing the API offers provokes one.
- **A server at rest.** Offline and reconnect need the server to stop answering and start again under a device that is still running. Stopping the suite's own server ends the run.
- **A revoked credential mid-queue.** Revoking the running key would take the rest of the file's fixtures with it, and the refusal is asserted for its effect on the queue rather than for the server's answer, which `keys-and-oauth/revoke-immediate` already covers.
- **A `409 version_conflict` answered to a write that asked the server to resolve.** The server resolves such a write inside its own transaction (`versions/auto-resolved`), so the refusal a device has to classify (`queue-and-verdicts/conflict-blocks`) is one the real server does not give for a write it can resolve. A write carrying only `edges` and a stale version is refused rather than resolved, because there is nothing to merge, but that is not a write that asked for resolution.
- **An answer on another contract, or a success naming none.** The run's server names the contract the binary was built for on every answer, and nothing over the wire asks it for another.
- **A `5xx`.** The server answers one for a fault, and a fault it can be made to have is a defect rather than a fixture. Contention on the write lock is the other `5xx` it answers, and that one is the contract rather than a fault: `503 write_contention`, which a device retries without counting it against the write (`errors/contention`). It is provoked from outside this suite, by holding the lock from another process.
- **A `429`.** Rate limiting is off on the run's server, because a run's own key minting would spend the key operations' allowance (`conformance/TARGET-INTERFACE.md`, "What `marfa:up` does"). The real server does answer one, and `keys-and-oauth/keys-rate-cap` asserts it against a server booted with the limiter on.
- **A read answered before an event the copy has since taken.** A follow and a drain on one core race, and an event applied between a read's request and its write leaves the read older than the item the copy holds (`device/server-item-order`). The run's server answers a read with the item as it stands when it is asked, so the scripted server answers with the older item, standing for the read that lost the race.
- **A placement path with a leading separator.** The edge operation refuses one (`edges/folder-path`), so only a path written past it carries one; the fixture serves one to hold the folder to reading it from its root (`folder-files/placement-root-relative`).
- **An aged-out cursor.** A cursor is too old only when the event after it has been retired (`events/catchup-too-old`), and an event is retired only once it is older than the retention, an hour at the shortest: a request can run the sweep but cannot age an event, so the terminal `catchup_too_old` frame cannot be provoked against the run's server. `compliance/catchup-too-old.test.ts` asserts the frame's shape against a server of its own, whose clock it moves past the retention before it runs the sweep.
- **Another instance at the copy's origin.** The run has one server, and a device cannot be put in front of a second at its address while it runs. A server restored behind the copy is reachable: the `cursor_ahead` frame a cursor past the head gets is held against the real server's (`device/fidelity.test.ts`).
- **A create queued under an id the server cannot hold.** A device refuses such an id before it queues it (`device/id-format`), so only a store an earlier build made carries one. `device/verdicts.test.ts` scripts the refusal and the read-back that follow it (`device/read-back-invalid-id`).
- **An ordinary unkeyed create refused `ancestor_unavailable`.** The server gives this refusal to a conditional natural-key create, whose receipt is terminal. The scripted refusal of an ordinary create exercises the generic classifier and the withdrawal of the writes held for it, without claiming that the server gives that combination: `device/classification.test.ts › refuses unsent the writes held for a withdrawn create, and never releases them`, `› clears with the answered writes those only a withdrawn write was keeping, but for one carrying content`.
