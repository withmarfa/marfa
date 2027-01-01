# The queue and its verdicts

A device does not write to the server directly. It writes to its working copy, queues the write, and drains the queue when it can. The server's answer to each queued write gives the write one of six verdicts: `accepted`, `merged`, `conflicted`, `refused`, `blocked` or `dead`.

`device.md` states the working copy the queue writes into, and the answers the scripted server gives that the real server cannot be made to give; `device/fidelity.test.ts` holds every scripted answer the real server can also give to the real one. The server behavior a verdict is read from is in `versions.md`, `items.md`, `edges.md` and `errors.md`. The CLI runs each drain in a process of its own, so a fixture that drains more than once drains across a restart of the device.

## The queue

A device queues a write before it sends it, and the queue outlives the process that made it.

### `queue-and-verdicts/json-depth-limit`

When a caller queues an item create, item update, edge create, edge update or extension write whose request body contains at most 64 nested arrays or objects, counting the request wrapper and excluding brackets inside strings, a device MUST accept that nesting depth.

**Tests:** `device/json-depth.test.ts › accepts 64 containers and refuses 65 without changing the queue or held items`.

### `queue-and-verdicts/json-depth-refusal`

If an item create, item update, edge create, edge update or extension write would nest its request body beyond 64 arrays or objects, counting the request wrapper and excluding brackets inside strings, then a device MUST refuse it `invalid` before changing the queue or held items.

**Reason:** the server refuses a request body beyond this bound (`items/json-depth`), so queuing it would show a write that cannot reach the server.

**Tests:** `device/json-depth.test.ts › accepts 64 containers and refuses 65 without changing the queue or held items`.

### `queue-and-verdicts/queue-survives-restart`

When the process that queued a write ends before the write is answered, a device MUST report the same write, with the same id and idempotency key, to the next process that opens the store.

**Reason:** a write a caller was told was queued, and that went with the process, would be lost with nothing to say so.

**Tests:** `device/queue.test.ts › keeps the queue across a restart`.

### `queue-and-verdicts/queue-sends-in-order`

When a drain sends more than one queued write, a device MUST send them in the order they were queued.

**Reason:** a write held for a write ahead of it is not sent in that drain, so a later write that waits on nothing goes before it. Creates sent in a page are the other exception: a page goes before the writes it does not carry, so a write queued ahead of a create that a page takes is sent after it (`queue-and-verdicts/create-pages`). The create of an edge held for the answers of its ends goes in a page in the same drain, after them: so after a write queued behind it that neither names it, follows it nor waits on it, nor names either end, nor deletes or trashes any item, nor makes an item under a source key with edges of its type, and ahead of any write that does (`queue-and-verdicts/page-waits-for-its-ends`). So does the create of an item held for its upload, ahead of any write that waits on it (`queue-and-verdicts/page-waits-for-its-uploads`).

**Tests:** `device/queue.test.ts › sends queued writes in the order they were queued`, `› drains in order on reconnect`.

### `queue-and-verdicts/queue-number-rises`

When a caller queues a write, a device MUST give it a `seq` greater than the `seq` of every write queued before it in the same store, including a write since cleared from the queue and a write queued before a restart or a hydration.

**Reason:** a caller tells which of its writes came first by this number. A write's times cannot say so once the device's clock is set back, and a number given again would make a later write read as an earlier one. A store saved by a release that did not show `seq` numbers each write it holds by its place in the queue when it is upgraded, and numbers on from the highest, since no caller holds a number from before.

**Tests:** `device/queue-number.test.ts › numbers each write above every write the store queued before, across a clear, a restart and a hydration`, `device/server-restored-live.test.ts › keeps the queue number of a row write queued before the restore when the kept rows go ahead of it, and numbers the kept write above it`.

### `queue-and-verdicts/queue-number-kept`

While a write is queued, a device MUST NOT change its `seq`.

**Reason:** a caller holds the number a write was given and compares it with other writes' numbers and with an answer's `answered_after_seq`. The number is not the order a device sends writes in: row writes queued under `device/restored-rows-kept` go before the row writes to their table queued earlier (`device/restored-rows-first`), and are numbered above them.

**Tests:** `device/server-restored-live.test.ts › keeps the queue number of a row write queued before the restore when the kept rows go ahead of it, and numbers the kept write above it`.

### `queue-and-verdicts/queue-number-carried`

When a damaged store is set aside, a device MUST give each write it then queues in the new store a `seq` greater than the `seq` of every write the damaged store carried over and every `seq` the damaged store records having given.

**Reason:** the new store carries the writes under their numbers, and a caller may still hold the number of a write the damaged store had cleared. Where the damaged store's record of the numbers it gave cannot be read, the writes it still holds are all that says how far it numbered.

**Tests:** `device/queue-number.test.ts › numbers a write queued after a damaged store is set aside above every write the damaged store gave, cleared ones included`.

### `queue-and-verdicts/answer-queue-number`

When an answer to a queued write is stored, a device MUST record with it, as `answered_after_seq`, the highest `seq` it has given a write in that store.

**Reason:** a write whose `seq` is at most the answer's `answered_after_seq` was queued before the answer was stored, and one whose `seq` is greater was queued after it, whatever the device's clock said at either moment. A verdict a device gives without a server answer, such as `blocked`, is stored the same way. An answer stored before the device recorded the number has none, and no number is given to it later.

**Tests:** `device/queue-number.test.ts › records with each answer the highest number the store had given, so a write queued after it numbers higher whatever the clock says`, `device/binding-queue.test.ts › gives each write its queue number and records with an answer the highest number given, as numbers`, `device/server-restored-live.test.ts › keeps the queue number of a row write queued before the restore when the kept rows go ahead of it, and numbers the kept write above it`.

### `queue-and-verdicts/queue-while-offline`

While the server cannot be reached, a device MUST queue a write a caller asks for, as it does while the server can be reached.

**Tests:** `device/queue.test.ts › queues writes while the server is unreachable`.

### `queue-and-verdicts/queue-before-hydration`

A device MUST report its queue from a store that has never been hydrated.

**Reason:** the queue is a record of what a caller asked for, not a view on the copy, and the moment a caller most needs it is the moment the server cannot be reached.

**Tests:** `device/queue.test.ts › reports an empty queue on a store that has never been written to`.

### `queue-and-verdicts/unanswered-no-verdict`

A device MUST report a write that no drain has sent, held or settled, or whose last attempt met an environmental failure, with no verdict.

**Reason:** no verdict is the absence of one, not a seventh verdict; an environmental failure adds no refusal to the write's count (`queue-and-verdicts/environmental-uncounted`).

**Tests:** `device/queue.test.ts › queues writes while the server is unreachable`, `device/classification.test.ts › retries an environmental failure past the ceiling without counting it`.

### `queue-and-verdicts/kinds-closed`

A device MUST queue each write as exactly one of these kinds: `create_item`, `update_item`, `delete_item`, `trash_named_item`, `restore_item`, `transition_item`, `create_edge`, `update_edge`, `delete_edge`, `replace_tags`, `add_tag`, `remove_tag`, `write_extension`, `delete_extension`, `upload_blob`, `write_rows` and `undo_rows`.

**Reason:** a purge is sent at once or refused, never queued (`device/purge-unqueued` and `device/purge-at-once`), and a bulk operation is the server's way of doing many things in one request, not a write a device holds.

**Tests:** `device/queue.test.ts › holds one kind per write, from the closed set`.

### `queue-and-verdicts/sidecars-own-writes`

A device MUST queue an edge write, a tag write, a metadata write and an extension write each as a write of its own, answered with a verdict of its own.

**Reason:** none of them is part of an item's properties, so none of them collides with an edit to those properties: a title changed on one device and a tag added on another both land.

**Tests:** `device/queue.test.ts › queues an edge, a tag and an extension as writes of their own`, `› reads the answer its own door gives, not an item's`.

### `queue-and-verdicts/create-tags-own-writes`

When a caller creates an item naming tags, a device MUST queue one `add_tag` write for each tag, each depending on the create.

**Tests:** `device/queue.test.ts › queues an edge, a tag and an extension as writes of their own`.

### `queue-and-verdicts/create-body-no-tags`

When a drain sends a create on its own door whose caller named tags, a device MUST send the create's body without `tags`.

**Reason:** a create carrying its tags would be answered with one verdict for the item and its tags, and a device could not say which of them landed. A page entry is answered on its own, and an entry the server did not write wrote none of its tags (`items/bulk-errored-wrote-nothing`), so a page carries them (`queue-and-verdicts/page-carries-tags`).

**Tests:** `device/queue.test.ts › queues an edge, a tag and an extension as writes of their own`.

### `queue-and-verdicts/own-operation-success-read`

When the server answers a write with the success its own operation gives, whether an item, an edge, the tags or extensions it changed, `{"ok": true}` or the hash of the bytes an upload sent, a device MUST give the write a verdict without counting a refusal against it.

**Reason:** a tag, a metadata write, an extension, an edge or a delete read against an item's shape would be counted as an answer the device cannot read, sent again, and made `dead` at the ceiling, although the server took it.

**Tests:** `device/queue.test.ts › reads the answer its own door gives, not an item's`, `› queues an upload and sends its bytes when it drains`.

### `queue-and-verdicts/whole-values-sent`

When a drain sends an update, a device MUST send each property the update names with the whole value its caller gave, but where `queue-and-verdicts/edit-drops-unchanged`, `queue-and-verdicts/edit-drops-placed` or `queue-and-verdicts/whole-moved-onto-answer` says otherwise.

**Reason:** a device does not merge inside a property, and it does not assume the server will: whether a body is ever merged line by line is not settled. A property is never sent in part. A moved edit sends a property it names whole or leaves it out, and one that sends its properties whole sends the properties of the answer it is moved onto with the caller's changes laid over them.

**Tests:** `device/verdicts.test.ts › answers about whole fields, never about part of one`.

### `queue-and-verdicts/local-read-shows-write`

While a write is unanswered, a device MUST answer a local read and a local search with the item as the write leaves it.

**Tests:** `device/queue.test.ts › shows an unanswered local write to a local read`.

## Idempotency keys

A queued write carries an idempotency key, so the server answers a repeat of it from its record instead of writing it twice (`items/idempotency-replay`).

### `queue-and-verdicts/key-minted-at-queue`

When a caller queues a write, a device MUST give it an idempotency key at once and report the key in the queue.

**Reason:** a key minted for each send would let a retry of a write whose answer was lost write it twice.

**Tests:** `device/queue.test.ts › keeps the queue across a restart`, `› retries under the key it was queued with, and is answered from the record rather than written twice`.

### `queue-and-verdicts/key-kept-on-retry`

When a drain sends a write again that it sent before, a device MUST send it under the idempotency key it carried, unless a caller released it in between.

**Reason:** an attempt whose answer the device never read may have taken effect, and only the same key lets the server answer the next attempt from its record. A release mints a fresh key only where the server holds an answer under the key that applied none of the write (`queue-and-verdicts/release-fresh-key`, `queue-and-verdicts/rows-release-key-spent`, `queue-and-verdicts/undo-release-key-spent`). A server on another contract version says whether that answer applied the write (`queue-and-verdicts/contract-changed-accepted`, `queue-and-verdicts/contract-changed-key-spent`).

**Tests:** `device/queue.test.ts › retries under the key it was queued with, and is answered from the record rather than written twice`, `device/contract.test.ts › ends a drain on an answer from another contract, and sends the write again under its key`, `device/grant-recovery.test.ts › keeps an edit blocked for $kind $level until its grant returns`, `device/versioned-deletes-live.test.ts › replays a lost delete answer without deleting a restored newer item`, `device/stop.test.ts › ends it without waiting on the write in flight, which the next drain sends again under its key`, `device/resend-credential-live.test.ts › sends again under the same key an edit and a delete whose answers were lost, and the server answers each from its record`.

### `queue-and-verdicts/resend-read-first`

When a drain comes to a write it sent before under a credential other than its current one, a renewed access token counting as the credential it replaced, a device MUST read what the server holds of the write's subject before it sends the write again, unless the write is a create that names its id and no `source_id`, an edge create, a write to a table's rows or an upload.

**Reason:** the server holds an idempotency key to the credential that sent it (`items/idempotency-credential`), so under another credential the same key runs the write afresh: an edit the server applied would be applied again, and a delete refused as one of an item already in the bin. A renewed token is the same credential (`items/idempotency-signed-in`). A create that names its id and no natural key and an edge create are answered for what they made whoever repeats them (`items/create-repeat`, `edges/id-repeat`), a row write is answered by its row keys and values (`tables/rows-put-repeat`), and an upload is sent again under its own rule (`queue-and-verdicts/upload-sent-as-writer`), so these go again unread. A create that names its id and a natural key is applied as an upsert onto the item its key resolves (`items/create-id-and-natural-key`), so sent again it would replace what was written to that item since it landed. A create by natural key is read by that key, under the source the server stamped it with.

**Tests:** `device/resend-credential-live.test.ts › settles an edit and a delete whose answers were lost under a replaced key from what the server holds, writing neither again`, `› sends again under the replaced key's successor an edit and a delete the server never received, and each is applied once`, `device/server-restored-live.test.ts › keeps another client's edit to a kept item whose create's answer was lost, draining again under a key of another source that claims the item's`.

### `queue-and-verdicts/resend-create-by-id`

When a device reads a create that names its id for `queue-and-verdicts/resend-read-first`, a device MUST read the item by that id.

**Reason:** only a create naming an id makes an item under it, so the server holds an item there only where the create landed. A read by natural key would find the item only while its key is unchanged.

**Tests:** `device/server-restored-live.test.ts › keeps another client's edit to a kept item whose create's answer was lost, draining again under a key of another source that claims the item's`.

### `queue-and-verdicts/resend-read-holds`

When the read of `queue-and-verdicts/resend-read-first` finds that the server holds what the write asks for, a device MUST give the write the verdict `accepted` without sending it again.

**Reason:** the write was applied under the credential that sent it. An edit is held when its subject's version is past the one it was based on and each field it sends has the value it sent. A delete is held when its subject is in the bin, a restore when its subject is out of it, a lifecycle move when the item is in the state it names, a tag or extension write when the server has the tags or the document it sent, and an edge edit when the edge's version is past the one it was based on with each value it sent. A create that names its id is held when the server holds an item under that id, whatever has been written to it since. A create by natural key is held when an item has that key and each field it sends, and, where it made the item rather than merged into one, the state and place it sends; each edge type it names holds exactly the targets it sends, read to the end of the listing that continues a block of the item read (`edges/hydrate-cursor`). A write the server does not hold goes again (`queue-and-verdicts/resend-names-version`), except where `queue-and-verdicts/resend-create-elsewhere` or `queue-and-verdicts/resend-create-hidden` holds it.

**Tests:** `device/resend-credential-live.test.ts › settles an edit and a delete whose answers were lost under a replaced key from what the server holds, writing neither again`, `› settles a move to the bin whose answer was lost under a replaced key from the item it finds in the bin, sending nothing again`, `› settles a create whose edge type holds more targets than one block of an item read carries from every page, sending nothing again`, `device/server-restored-live.test.ts › keeps another client's edit to a kept item whose create's answer was lost, draining again under a key of another source that claims the item's`.

### `queue-and-verdicts/resend-read-any-state`

When a device reads an item for `queue-and-verdicts/resend-read-first`, a device MUST ask for it in every state.

**Reason:** the server answers a read by id `404` for an item in the bin (`items/get-missing`), so a delete or a move to the bin that landed would read as one the server never received, and sent again it is refused as a move from the bin to the bin.

**Tests:** `device/resend-credential-live.test.ts › settles a move to the bin whose answer was lost under a replaced key from the item it finds in the bin, sending nothing again`, `› settles an edit and a delete whose answers were lost under a replaced key from what the server holds, writing neither again`.

### `queue-and-verdicts/resend-removal-unseen`

If the read of `queue-and-verdicts/resend-read-first` answers `404` for the subject of a delete, an edge delete or a move to the bin, then a device MUST leave the write unsent in that drain and count one refusal against it.

**Reason:** the server answers `404` for a subject that is gone and for one the credential may not read (`items/get-missing`), so the read cannot tell a removal that landed from one that never did, and an `accepted` would tell the person an item is gone that may still be there. The fifth refusal makes the write `dead` (`queue-and-verdicts/refusal-ceiling-dead`), which the person withdraws, and only a drain under the credential that sent it sends it again under its key.

**Tests:** `device/resend-credential-live.test.ts › leaves a delete unsettled and unsent where the replaced key's successor cannot read the item it deletes`.

### `queue-and-verdicts/resend-removal-failure`

When a device leaves a write unsent under `queue-and-verdicts/resend-removal-unseen`, a device MUST give the write `404` as its last failure.

**Tests:** `device/resend-credential-live.test.ts › leaves a delete unsettled and unsent where the replaced key's successor cannot read the item it deletes`.

### `queue-and-verdicts/resend-create-elsewhere`

If the read of `queue-and-verdicts/resend-read-first` does not find that the server holds a create by natural key that names no source, and the device knows only one of the current credential's own source and the source the server stamped the create with when it was first sent, or knows both and they differ, then a device MUST leave the write unsent in that drain and count one refusal against it.

**Reason:** the server stamps a create that names no source with the sending credential's own source (`items/source-own`), so sent again under a credential of another source, a create that landed would make a second item under the same natural key. The read can miss a create that landed: the item may have moved since, or hold what this credential may not read. A device learns a credential's own source from `GET /keys/current`, which does not name one for a signed-in app's token (`keys-and-oauth/current-key-app`). Where it knows neither source, both credentials are taken as tokens of one app, which the server stamps with that app's source, so the create goes again: the server answers it from its record of the key for the same app and person (`items/idempotency-signed-in`), and otherwise merges it into the item by its natural key. A copy moved between the tokens of two different apps sends it under another source, and a create that landed then makes a second item. The fifth refusal makes the write `dead` (`queue-and-verdicts/refusal-ceiling-dead`), which the person withdraws, and only a drain under the credential that sent it sends it again under its key.

**Tests:** `device/resend-credential-live.test.ts › leaves a create naming no source unsent where the replaced key's successor has another source, making no second item`, `› sends again under a new sign-in of the same app a create naming no source whose answer was lost, and settles it with the one item the server answers from its record`.

### `queue-and-verdicts/resend-create-hidden`

If the read of `queue-and-verdicts/resend-read-first` finds a create by natural key's item with each field the create sends, and an edge type the create names shows only some of the targets the create sends and no other target, then a device MUST leave the write unsent in that drain and count one refusal against it.

**Reason:** the server leaves out of a read an edge the credential may not read (`edges/hydrate`), so a missing target may be hidden rather than absent. Sent again, the create would replace edges this credential cannot see, or, on an item it merged into, meet a version the create itself moved and be blocked as a conflict.

**Tests:** `device/resend-credential-live.test.ts › leaves a create unsent where the replaced key's successor may not read an edge type it names`.

### `queue-and-verdicts/resend-names-version`

When a device sends again, after the read of `queue-and-verdicts/resend-read-first` found its subject, a tag write that adds or removes one tag, a lifecycle move, a restore, or a create by natural key on an item it held when it first sent the create, a device MUST name the version of the subject it held when it first sent the write, on that send and every later send under the same key.

**Reason:** under the new credential the server runs the write afresh, so without a version it would act on an item changed in a way the copy had not read when it first sent the write; named, the server answers `409 version_conflict` and the write is blocked `conflict_unresolved` (`queue-and-verdicts/conflict-blocks`). The server's fingerprint of a key covers the query and body, so every send under the key names the same version. An item's version tracks its properties and type. A transition checks the state it read (`queue-and-verdicts/transition-names-from`), and an extension write can check the revision it read (`queue-and-verdicts/extension-names-read-revision`). A tag write that replaces every tag names the tags it read instead (`queue-and-verdicts/replace-tags-names-read`).

**Tests:** `device/resend-credential-live.test.ts › sends a tag the server never received again naming the version it was sent at, and blocks it as a conflict once the item has moved`.

### `queue-and-verdicts/resend-read-unanswered`

If the read of `queue-and-verdicts/resend-read-first` gets no answer, then a device MUST NOT send the write in that drain.

**Reason:** without the read the device cannot tell an applied write from one the server never received. The write keeps no verdict and a later drain reads its subject again.

**Tests:** `device/resend-credential-live.test.ts › leaves an edit whose answer was lost under a replaced key unsent and waiting while the read of what the server holds gets no answer`.

### `queue-and-verdicts/sent-write-unchanged`

A device MUST NOT change the body, the version or the idempotency key of a write once it has sent the write, short of a release, an answer of `409 instance_changed` to it (`queue-and-verdicts/instance-changed-afresh`), or a refusal that sends its batch's other writes on in a batch of their own (`queue-and-verdicts/rows-refused-others`).

**Reason:** a server that answers the key from its record would refuse a changed body as the key reused, and a delete moved onto a later version after its first attempt could remove an item the person never saw.

**Tests:** `device/queue.test.ts › never changes the body of an edit that went out unanswered when a write ahead of it lands`, `device/versioned-deletes-live.test.ts › replays a lost delete answer without deleting a restored newer item`.

### `queue-and-verdicts/replayed-reported`

When the server answers a write with `Idempotency-Replayed: true`, or with `acknowledged: true` in its body, a device MUST report the write's verdict as replayed.

**Reason:** a caller can then tell a write that landed now from one that had already landed or changed nothing.

**Tests:** `device/queue.test.ts › retries under the key it was queued with, and is answered from the record rather than written twice`, `› sends an edit of its own create on the version that create made where the server answers a repeat of it`, `device/unchanged-write-live.test.ts › accepts a drained edit the server answers as unchanged, reports it replayed, and keeps the item at the version it held`.

## Creates sent in pages

A first sync of a folder, or an import, queues thousands of creates. Sent one at a time, each create and its read-back is two requests against the server's request limit; sent in pages, a page of up to a thousand is one request and its read-back a request for each hundred.

### `queue-and-verdicts/create-pages`

When a drain finds 50 or more item creates, or 50 or more edge creates, each never sent, ready to send, held behind no earlier write to the same item or edge, with no environmental failure since it was queued or last answered, with a body that names the id it was queued with and holds only keys a page entry takes, and no larger than the lower of 1048576 bytes and the server's limit, a device MUST send them through `POST /items/bulk` or `POST /edges/bulk` with `mode: "create_only"`, `atomic: false` and `enable_fanout: true`, each entry naming the id it was queued with.

**Reason:** a page entry naming an id the server holds is skipped rather than written again (`items/bulk-create-only-id`, `edges/bulk-repeat-id`), as a single create naming it is answered as a repeat (`items/create-repeat`, `edges/id-repeat`), so a page needs no idempotency key; `enable_fanout` gives each entry the effects a single create has (`items/single-write-fanout`). Fewer than 50 go on their own doors, where a page saves too little to be worth its own path. Every other create goes on its own door too: one sent before is answered only under its key (`queue-and-verdicts/page-never-sent`); one waiting on an answer, or held behind a write to the same item, cannot go yet (an item waiting only on its uploads, or an edge waiting only on answers this drain has yet to make, goes in a page after them: `queue-and-verdicts/page-waits-for-its-uploads`, `queue-and-verdicts/page-waits-for-its-ends`); one that met an environmental failure goes where its own door's retry says; a page settles an entry only by the id it names, and its entry takes fewer keys than a single create; and a page has a cap of its own, 16 MiB by default (`items/bulk-body-cap`), so a create the server would refuse on its own door `413 request_too_large` must meet that answer there and not succeed in a page. A page does not wait for the writes ahead of its creates: a create's id is new, an edge to an item in the bin is refused when it is queued (`queue-and-verdicts/edge-end-in-bin-refused`), a create waiting on a write is held for it, and an entry the server refuses only because a write ahead of it is not yet sent, such as a delete that would clear a duplicate edge or a restore of its end, goes on its own door after that write in the same drain (`queue-and-verdicts/page-entry-alone`). A device holds every create in a page to 1048576 bytes, the default, and to the limit the root names where that is lower (`queue-and-verdicts/request-over-limit-page`).

**Tests:** `device/pages.test.ts › sends the creates that wait in pages, edges after both their ends, and reads them back a hundred at a time`, `› sends fewer than fifty creates of a kind on their own doors`, `› sends creates in a page past a write queued before them that is not a create`, `› sends the delete of an edge removed before the drain after the page that creates it, and pages the rest`, `› pages no edge whose end the page it went in did not create`, `› sends its files and their placements in pages, in one push`, `› sends a file larger than a single request may carry on its own door, and the rest in pages`, `cli/first-sync-pages.test.ts › pushes a first sync of hundreds of tagged files in one push, within the request limit`.

### `queue-and-verdicts/page-waits-for-its-ends`

When a drain with no move of an edge's from item and no change of an item's type to send finds 50 or more edge creates that would go in a page but for waiting on writes the drain has not answered yet, or that are ready and not yet sent, and that have no write queued after them that names them, follows them, waits on them, names either of their ends, deletes or trashes any item, or makes an item under a source key with edges of their type, a device MUST send them through `POST /edges/bulk` in the same drain, after the writes they wait for are answered.

**Reason:** an edge from or to an item whose create goes on its own door, such as a note created in a state a page entry cannot carry, waits for that create. Left to its own door, each such edge is a write and a read back against the server's request limit, so a first sync of linked notes would send every link alone. An edge with a write behind it that names it or an end, such as an edit of the edge or the delete of an end, goes in queue order, so that write never reaches the server first: the server refuses an edge to an end already deleted (`edges/create-end-in-bin`). So does an edge with a delete, or a move into the bin, of any item behind it, even one that names neither end: that write takes into the bin every item a cascading edge reaches from the item, at every depth (`items/trash-cascade`), which may be an end. So does an edge with the create of an item under a source key behind it that names edges of its type: that create can land on the row the edge is from, whose edges of those types it replaces. The create of another edge between other ends names neither, so the links of one note page together. Where fewer than 50 would go in a page after the answers, a page saves too little, and each goes in queue order on its own door (`queue-and-verdicts/queue-sends-in-order`). A move of an edge's from item or a change of a type can leave the copy expired at the end of its drain (`queue-and-verdicts/edge-from-move-one-expiry`), and creates held back past one would wait for the next drain, so a drain with one to send holds none back.

**Tests:** `device/pages.test.ts › sends the edges of creates it sent on their own doors in pages, once those creates are answered, in the same drain`, `› sends an edge with an edit queued behind it on its own door, ahead of the edit, and pages the rest`, `› sends the delete of an end queued after its links after those links, and creates every link`, `› sends the delete of an item no link names after every link, as the delete takes an end into the bin with it`, `› sends the edges of a deferred page whose answer was lost again one at a time, under each write's key, and writes none twice`, `device/pages-live.test.ts › lands an item made with links to a file waiting on its upload and to an older note, and each kind of write queued behind it`.

### `queue-and-verdicts/page-waits-for-its-uploads`

When a drain with no move of an edge's from item and no change of an item's type to send finds 50 or more item creates that would go in a page but for waiting on uploads the drain has not answered yet, that no write queued after them names without waiting on them, and that nothing waits on, directly or through another write, but added tags and creates of edges that `queue-and-verdicts/page-waits-for-its-ends` does not keep in queue order, a device MUST send them through `POST /items/bulk` in the same drain, after the uploads they wait for are answered.

**Reason:** the bytes of each file go in a request of their own, so a create sent as soon as its upload is answered would go alone, and its read back too: three requests against the server's request limit for each attachment of a first sync, where the upload is the only one that needs to be. A first sync queues tags and edges behind its files, and those wait for the create wherever it goes. Any other write held back with a create could reach the server after one queued behind it that needs it done first, as an item made with an edge to a file and to a note would go after the delete of the note, and be refused. So a create that such a write waits on goes in queue order, whatever is queued behind that write (`queue-and-verdicts/queue-sends-in-order`).

**Tests:** `device/pages.test.ts › sends the creates of files in a page after their uploads, with their tags and edges, in the same drain`, `› sends the creates of files on their own doors, ahead of the delete queued behind their edges`, `device/pages-live.test.ts › lands an item made with links to a file waiting on its upload and to an older note, and each kind of write queued behind it`, `› lands an item made with links to a file waiting on its upload and to a note made offline too, and each kind of write queued behind it`, `device/pages.test.ts › pages the creates of files whose uploads a limit cut short once the next drain has sent the rest`, `› pages the creates of files whose uploads a stop cut short in the next drain`, `cli/first-sync-requests.test.ts › sends one request for each attachment of a first sync, and its creates and placements in pages`.

### `queue-and-verdicts/page-sent-as-uploads-go`

While a drain holds item creates for the uploads they wait on, when the server has taken 500 uploads since the drain began or last sent creates it held, or has taken one or more and five minutes have passed since then, a device MUST send the held creates whose uploads are taken: in pages, ahead of the next upload, where 50 or more are ready, and each at its place in the queue where fewer are.

**Reason:** the uploads of a large folder can take hours. Until the creates go, the owner's other devices show none of its files, and where the device does not come back, the server holds bytes that no item names, which it clears (`stores/orphan-purges-after-grace`). A page for every 500 uploads adds a few requests to them. On a slow line fewer than 50 creates can be ready after five minutes, and those go on their own doors (`queue-and-verdicts/create-pages`), so one queued behind uploads still to be sent goes after them.

**Tests:** `device/binding-folders-uploads.test.ts › sends the creates of the files uploaded so far, and their placements, once five minutes have passed, and then the other uploads`, `› counts every write a limit left after the creates of the first uploads were sent, and sends each once in the next push`, `device/pages.test.ts › has the items of its first five hundred uploads on the server when it is cut short at the next, and sends the rest in the next push`, `cli/first-sync-requests.test.ts › has the items and placements of a first sync's first five hundred attachments on the server before it uploads the rest`.

### `queue-and-verdicts/page-held-past-a-failure`

While a drain holds creates for the answers they wait on, if a write fails without the server being unavailable, limiting requests or refusing the credential, then a device MUST send the held creates whose answers came in the same drain.

**Reason:** one file whose bytes cannot be read says nothing of the others, and would otherwise keep every other attachment of a first sync from the server until it is mended.

**Tests:** `device/pages.test.ts › pages the other files' creates when the bytes of one cannot be read, and tries those bytes once in the drain`, `› refuses the create of a file whose upload is refused, and pages the others`.

### `queue-and-verdicts/page-held-sends-once`

When a drain sends the creates it held for the answers they wait on, a device MUST NOT send again a write that failed, or that was blocked `credential_refused`, earlier in that drain.

**Reason:** nothing has changed since that would answer it otherwise, and an upload sent again carries all its bytes. The next drain sends it (`queue-and-verdicts/blocked-retried-itself`).

**Tests:** `device/pages.test.ts › uploads no file twice in a drain where the credential may not`, `› pages the other files' creates when the bytes of one cannot be read, and tries those bytes once in the drain`, `device/binding-folders-uploads.test.ts › tries once in the drain the bytes of a file it cannot read, and pages the others as their uploads go`.

### `queue-and-verdicts/page-carries-tags`

When a drain puts an item create in a page, a device MUST send in its entry, as `tags`, the tag of each `add_tag` write queued behind the create that adds one tag, depends on the create alone, has never been sent and has no environmental failure since it was queued, up to the first other write to the item, where the entry with all of those tags stays within the page's limits.

**Reason:** each tag on its own door is a write and a read back against the server's request limit, so a first sync of notes that each carry two tags would spend four requests on every note beside its page and meet the limit long before it ends. The tags stop at the first other write to the item, so a write queued between a tag and its create still lands before that tag.

**Tests:** `device/pages.test.ts › sends the tags queued with a create in its page entry, not on their own doors`, `cli/first-sync-pages.test.ts › pushes a first sync of hundreds of tagged files in one push, within the request limit`.

### `queue-and-verdicts/page-tags-answered`

When a page answers an entry `created` under the id it was queued with and the device settles its create, a device MUST give each `add_tag` write the entry carried the verdict `accepted`, with the entry's answer as its answer.

**Reason:** the server writes an entry's item and its tags in one step, so an entry it created holds every tag it carried (`items/bulk-errored-wrote-nothing`).

**Tests:** `device/pages.test.ts › sends the tags queued with a create in its page entry, not on their own doors`.

### `queue-and-verdicts/page-tags-alone`

When a page answers an entry with anything but `created` under the id it was queued with, or the device leaves the entry's create to its own door, a device MUST send each `add_tag` write the entry carried on its own door, under its idempotency key, after the create.

**Reason:** an entry the server did not create holds none of its tags (`items/bulk-errored-wrote-nothing`), and where the device cannot say what the page did, a tag sent again on its own door adds what is already there, so it costs a request and changes nothing.

**Tests:** `device/pages.test.ts › sends the tags of an entry the page does not create on their own doors, after its create`.

### `queue-and-verdicts/page-never-sent`

A device MUST NOT put in a page a write it has sent before, other than one that the answer to its page left unsent (`queue-and-verdicts/page-refused-whole`, `queue-and-verdicts/page-limited`, `queue-and-verdicts/page-not-authorized`).

**Reason:** a write sent and not answered may have landed, and only its own door, under its idempotency key, answers it from the server's record (`queue-and-verdicts/key-kept-on-retry`). A page carries no idempotency key, so the server keeps no answer for it: a page whose answer was lost is answered, write by write, on the server's state when each is sent again, not on an answer kept from the first attempt.

**Tests:** `device/pages.test.ts › sends a page whose answer was lost again one write at a time, under each write's key`, `› sends the part whose answer was lost again one write at a time, and the parts not sent in a page`.

### `queue-and-verdicts/page-entry-alone`

When a page answers an entry with anything but `created` under the id it was queued with, a device MUST send that write on its own door, under its idempotency key, in the same drain.

**Reason:** the page's answer for one entry is not a verdict on the write; its own door gives the answer every other write gets, including a replay of a write an earlier page took.

**Tests:** `device/pages.test.ts › sends an entry the page does not create under its own id on its own door, under its key, in the same drain`, `› sends an edge entry the page does not create on its own door, under its key, and settles the rest of the page`.

### `queue-and-verdicts/page-refused-whole`

When the server answers a page `400` or `413` naming its contract, a device MUST leave every write in the page unanswered, uncounted and unsent.

**Reason:** the server judges a page's form, its size, how deep it nests and the names in it before it writes any entry, so such an answer proves that it wrote none, and the writes can go in a page again. Any other refusal, an answer naming no contract and an answer that never came prove no such thing (`queue-and-verdicts/page-never-sent`).

**Tests:** `device/pages.test.ts › leaves every write of a refused page unsent when a part of it is limited or refused for its credential, so they go in a page again`, `› sends the parts of a refused page a stop or the end of the process left unsent in a page by the next drain`.

### `queue-and-verdicts/page-refused-named`

When the server answers a page `400` or `413` naming its contract and `details.errors` names entries of the page by their `path`, a device MUST send the page's other writes in a page again in the same drain, where more than one is left.

**Reason:** the entry the refusal names goes on its own door, where the server judges it alone, and the others are not refused for it.

**Tests:** `device/pages.test.ts › sends an entry the refusal names on its own door, and the rest of the page in a page again, with its tags`.

### `queue-and-verdicts/page-refused-halved`

When the server answers a page `400` or `413` naming its contract and names no entry, a device MUST send each half of the page that holds more than one write as a page of its own in the same drain.

**Reason:** a file whose frontmatter nests 61 levels is within the server's limit of 64 on its own door and past it in a page, which adds two, and the refusal does not say which entry it is. Halved until that entry is alone, a page of 1,000 costs up to 40 requests with its reads, where 1,000 writes on their own doors would cost 2,000. A half may hold fewer than the 50 that `queue-and-verdicts/create-pages` asks of a page.

**Tests:** `device/pages.test.ts › halves a page refused with no entry named until the entry it is refused for goes alone, and pages the rest and the edges`, `cli/first-sync-requests.test.ts › pages a first sync past a file whose frontmatter nests as deep as only a request of its own may`.

### `queue-and-verdicts/page-refused-bound`

When the refusals of a page and its parts by `400` or `413` come to ten more than the parts of it the server took, a device MUST send the writes of it still unsent on their own doors.

**Reason:** a part the server takes costs, with its read and one refusal, no more than its writes would alone, so a page never costs more than ten requests over sending each of its writes on its own door, whatever the server refuses. Three entries it is refused for, wherever they are, are found before that.

**Tests:** `device/pages.test.ts › sends the rest of a page on its own doors after ten refusals with nothing taken, and goes on with the next page and the edges`.

### `queue-and-verdicts/page-refused-goes-on`

When the server answers a page `400` or `413` naming its contract, a device MUST send the creates that wait in its other pages, and the edges after them, in pages as `queue-and-verdicts/create-pages` says.

**Reason:** a refusal of one page says nothing of the next. Were paging to end there, every note, tag and link left of a first sync would go alone, most with a read back, and one file would multiply its requests by ten or more.

**Tests:** `device/pages.test.ts › sends the rest of a page on its own doors after ten refusals with nothing taken, and goes on with the next page and the edges`, `› sends an entry the refusal names on its own door, and the rest of the page in a page again, with its tags`.

### `queue-and-verdicts/page-limited`

When the server answers a page with `429`, a device MUST leave every write in the page unanswered, uncounted and unsent.

**Reason:** a limited request was not taken, so the next drain can send the same writes in a page again rather than one at a time.

**Tests:** `device/pages.test.ts › leaves every write of a page the server limits unanswered, unsent and uncounted`.

### `queue-and-verdicts/page-not-authorized`

If the server answers a page with `401` and the device cannot renew its credential, then a device MUST leave every write in the page uncounted and unsent.

**Reason:** a request refused for its credential was not taken, so once the device can sign in the same writes go in a page again rather than one at a time under keys the server never saw.

**Tests:** `device/pages.test.ts › leaves every write of a page the server refuses the credential for unsent, so it goes in a page again`.

### `queue-and-verdicts/page-credential-blocks-queue`

When the server answers a page `401` naming its contract, a device MUST block every write with no verdict `credential_refused`.

**Reason:** the page's `401` is the refusal `queue-and-verdicts/credential-blocks-queue` says of a write: every queued write carries the same credential.

**Tests:** `device/pages.test.ts › leaves every write of a page the server refuses the credential for unsent, so it goes in a page again`.

### `queue-and-verdicts/page-credential-stops-drain`

When the server answers a page `401` naming its contract, a device MUST send no write after it in that drain.

**Reason:** a write of the page sent on its own door would meet the same refusal under a key the server never saw, and a write sent before goes in no later page (`queue-and-verdicts/page-never-sent`).

**Tests:** `device/pages.test.ts › leaves every write of a page the server refuses the credential for unsent, so it goes in a page again`.

### `queue-and-verdicts/page-read-back`

When a page creates a write, a device MUST read it back through `POST /items/bulk-get`, at most 100 ids to a request, and settle it on that read as `queue-and-verdicts/success-read-again` says.

**Reason:** a read for each created item would spend the request limit the page saved; the server takes at most 100 ids to a request (`items/bulk-get-cap`).

**Tests:** `device/pages.test.ts › sends the creates that wait in pages, edges after both their ends, and reads them back a hundred at a time`, `› ends the drain where the read of a page meets a changed reach, with no write answered`, `› sends an edge the read of its from item does not hold on its own door, under its key, answered as a repeat`.

### `queue-and-verdicts/page-read-back-listing`

When the read back of an edge a page created does not find it among the edges of its type in the first page of its from item's edges, and that page names a cursor, a device MUST read the item's edges of that type from the cursor before it sends the edge on its own door.

**Reason:** the answer to a read of an item holds at most 50 edges of a type (`edges/hydrate-cap`), so an item with more links than that would otherwise have each edge past the first 50 sent again and read by id, a write and a read for every link.

**Tests:** `device/pages.test.ts › reads an edge past the first page of its source's edges from the rest of the listing, and sends none on its own door`.

### `queue-and-verdicts/page-read-back-failed`

If the read back of writes a page created meets an environmental failure, then a device MUST record each of those writes accepted and send none of them again.

**Reason:** the server took the page, so each write landed; sent again it would be a second attempt that only its own door may make (`queue-and-verdicts/page-never-sent`), so the device keeps the page's answer as the verdict and reads the items back before the next drain sends anything (`queue-and-verdicts/owed-read-first`).

**Tests:** `device/pages.test.ts › keeps the verdicts of a page whose read-back the server limits, and sends none of its writes again`, `› settles an edge the owed read of its from item leaves out by a read of the edge, and sends it no more`.

### `queue-and-verdicts/page-owed-read-refused`

If the server refuses the read that writes a page created owe, other than by an environmental failure or a refusal that ends the drain, then a device MUST keep each write's verdict and its read owed, and go on with the drain.

**Reason:** a read owed by a write on its own door is kept the same way: the refusal is of the read, not of the writes the server took, and a write sent again would be a second attempt (`queue-and-verdicts/page-never-sent`).

**Tests:** `device/pages.test.ts › keeps the read of a page's writes owed where the server refuses it, and sends the rest of the queue`, `› keeps the read of an edge owed where the server refuses it, and sends the rest of the queue`.

## Row writes

A `write_rows` write is one batch an app made for one table of one item (`device.md`, "Writing a table on a device"). A drain sends it on the table's row door under its key, together with the writes to the same table queued straight after it, so the edits a person made offline land in few requests. The server writes all of a batch or none of it (`tables/rows-all-or-none`), so a drain answers each write of a batch on its own. The fixtures run the device in `device/table-writes-live.test.ts`.

### `queue-and-verdicts/rows-write-sent`

When a drain sends a `write_rows` write, a device MUST send its operations as `POST /items/{id}/tables/{table}/rows` under the idempotency key of the first write of the batch it goes in.

**Tests:** `device/table-writes-live.test.ts › sends consecutive writes to one table in one batch under the first write's key, and records each write's own results`.

### `queue-and-verdicts/rows-joined`

When a drain sends a `write_rows` write it has not sent before, a device MUST send in the same batch, in queue order, each `write_rows` write to the same table of the same item queued straight after it that it has not sent before and that is ready to send, while the batch holds at most 1000 operations and no more bytes than the lower of 1048576 and the server's limit.

**Reason:** a write with no verdict queued between two writes is not jumped (`queue-and-verdicts/queue-sends-in-order`), and the bounds are the server's own (`tables/rows-batch-limit`, `queue-and-verdicts/request-limit-read`).

**Tests:** `device/table-writes-live.test.ts › sends consecutive writes to one table in one batch under the first write's key, and records each write's own results`, `› sends no write in another write's batch past a write queued between them`.

### `queue-and-verdicts/rows-joined-again`

When a drain sends again a batch it sent before, a device MUST send the same writes in it, in the same order, under the same key, unless a caller released the batch from a block that gives it a fresh key (`queue-and-verdicts/rows-release-key-spent`).

**Reason:** the server may have taken the batch, and only its record under the key answers the batch sent again; a `patch` applied twice would overwrite a change made between the two sends.

**Tests:** `device/store-busy-live.test.ts › ends the drain store_busy when another program writes to the store at every attempt to record a batch's answer, and the next drain sends the same batch under its key, keeping a change made between`, `device/table-writes-live.test.ts › sets a batch whose answer was lost aside whole under its key, telling each write once, and sends it again as it went once a caller releases one of its writes`, `› releases every write of a dead batch when a caller releases one, and sends the batch again as it went under its key`.

### `queue-and-verdicts/rows-results`

When the server answers a batch `200`, a device MUST record with each of its writes the `batch` and the `results` of that write's own operations, in order.

**Tests:** `device/table-writes-live.test.ts › sends consecutive writes to one table in one batch under the first write's key, and records each write's own results`.

### `queue-and-verdicts/rows-conflicted`

When the server answers a batch `200`, a device MUST give the verdict `conflicted` to each write of a table it holds whole that set a column, or deleted a row, whose value the copy last took from the server before the batch's own `rows.changed` differs both from the value the copy showed when the write was made and from the value the write sets, a number being the same as another when it reads as the same value.

**Reason:** the later write takes a column (`tables/rows-patch`), and the value it replaced stays in the batch's change log, where an undo of the batch puts it back (`tables/undo`), together with every other write the device sent in that batch. A write that sets the value another writer already set replaced nothing, however it writes a number. A `delete` that names a `version` the row no longer has is refused instead (`tables/rows-delete-version-changed`), so a deleted row is judged only where its `delete` named none, or a version later than the copy had applied. A copy that holds a stream can apply the batch's own event before the answer arrives, so it keeps the value the batch replaced until the write is answered, withdrawn or discarded, whether it waits, is `blocked` or `dead`, or was released, and the verdict does not depend on which arrives first, within the bound `queue-and-verdicts/rows-conflict-unjudged` sets.

**Tests:** `device/table-writes-live.test.ts › records a write conflicted where it replaced a value the copy had not shown, and the value it replaced stays in the batch's change log`, `› names only the column whose value it replaced, where another writer set the other column to the value the write sets`, `› names no column whose value another writer set to the value the write sets, the number written another way`, `› holds a row an accepted write left unchanged as the write left it`, `› reports a write conflicted where a following copy applies the write's own rows.changed before the server's answer`, `› reports a write conflicted where its own rows.changed came while it was dead, and its answer came after it was released`.

### `queue-and-verdicts/rows-caught-up-first`

When a drain comes to send its first `write_rows` write for a table a device holds whole, a device MUST first apply every event its copy stream carries up to the head of the server's event log as the device reads that head then.

**Reason:** a device judges a clash by the value the copy last took from the server, so a write sent before the copy applied another writer's batch is reported `accepted` or `conflicted` by timing alone. The head is read when the write is reached, not when a stream went live, so a batch that reached the log after a held stream went live is waited for too. The device waits for a held stream to apply the events or catches up itself, in a drain the CLI runs, in a drain a held stream starts (`device/follow-drains-reachable`) and in a folder's sync. A queue with no such write is sent with the stream not asked.

**Tests:** `device/table-writes-live.test.ts › reports a write conflicted where a drain with no catch-up before it replaced another writer's value`, `› reports a write conflicted where a held stream drains it once its server is back`, `› reports a write conflicted where another writer's batch reaches a following copy after its stream went live`, `› asks the stream for nothing where no row write waits for a table the copy holds whole`.

### `queue-and-verdicts/rows-caught-up-once`

When a drain sends a `write_rows` write for a table a device holds whole after the drain's first such write, a device MUST judge it by the events the copy has applied by then, without reading the head of the server's event log again.

**Reason:** one wait holds a drain back by at most 5 seconds however many tables it writes to (`queue-and-verdicts/rows-caught-up-unreached`). A batch another writer adds after the head was read is judged by whether the copy has applied it, and an unreported clash loses nothing: the value the write replaced stays in the batch's change log (`tables/undo`).

**Tests:** `device/table-writes-live.test.ts › waits once in a drain, before its first row write, and judges each row write by the value the copy showed when it was made`, `› waits once in a drain whose stream's head cannot be had, however many row writes it sends`.

### `queue-and-verdicts/rows-caught-up-keeps-read`

When a device applies the stream's events before a `write_rows` write, a device MUST keep, as the value the copy showed when the write was made, the value the copy showed before it applied them.

**Reason:** the copy lays a waiting write over each `rows.changed` it applies (`device/table-write-over-server`), so it shows the write's own value afterwards, and a write judged by that would never be `conflicted`.

**Tests:** `device/table-writes-live.test.ts › reports a write conflicted where a drain with no catch-up before it replaced another writer's value`, `› waits once in a drain, before its first row write, and judges each row write by the value the copy showed when it was made`.

### `queue-and-verdicts/rows-caught-up-ahead`

When a drain waits to apply the stream's events before a `write_rows` write, a device MUST send before the wait each write queued ahead of that write that is ready to send.

**Reason:** an item write gains nothing from the catch-up, so it is not held by it.

**Tests:** `device/table-writes-live.test.ts › sends the writes queued ahead of a row write before it waits, and sends the row write once 5 seconds pass without the stream's head`.

### `queue-and-verdicts/rows-caught-up-restored`

If the stream a device opens to read the head of the server's event log before a `write_rows` write ends `copy_expired` because the server was restored to an earlier point (`device/expire-log-went-back`, `device/expire-log-behind`), then a device MUST end the drain `copy_expired` without sending the write.

**Reason:** the copy may hold what the restored server lost, and a write sent to it would be judged against content that is gone. The write stays queued, and the next hydration keeps what the server lost (`device/restored-kept`).

**Tests:** `device/server-restored-live.test.ts › sends no row write to a restored server that has written past the copy's cursor, and ends the drain copy_expired`, `› sends no row write to a server restored to before the copy's cursor, and ends the drain copy_expired`.

### `queue-and-verdicts/rows-caught-up-unchecked`

If the stream a device opens to read the head of the server's event log before a `write_rows` write ends under `device/resume-checked-required` or `device/marker-fingerprint-required`, then a device MUST end the drain `stream_incomplete` without sending the write.

**Reason:** the device cannot tell whether the server was restored, so the write stays queued until a drain whose stream the server compared.

**Tests:** `device/server-restored-live.test.ts › sends no row write where something on the way strips the fingerprint header from the stream that reads the head`.

### `queue-and-verdicts/rows-caught-up-unreached`

If a device cannot read the head of the server's event log for a reason other than those `queue-and-verdicts/rows-caught-up-restored` and `queue-and-verdicts/rows-caught-up-unchecked` name, or has not applied the events up to it 5 seconds after it began to read it, then a device MUST send the `write_rows` write that waits on it and judge it as `queue-and-verdicts/rows-conflicted` states, by what the copy has applied.

**Reason:** holding a person's edit until a slow or unreadable stream catches up would leave it, and every write queued behind it, unsent for as long as the stream stays so, and an unreported clash loses nothing: the value the write replaced stays in the batch's change log (`tables/undo`).

**Tests:** `device/table-writes-live.test.ts › sends the write and judges it by what the copy has applied where the stream cannot be had or ends before it is live`, `› sends the writes queued ahead of a row write before it waits, and sends the row write once 5 seconds pass without the stream's head`, `› ends the wait 5 seconds after it began where the stream is slow to answer, whether it reads the head or catches up to it`, `› ends the wait 5 seconds after it began where a read of a table's rows the catch-up makes is slow`, `› keeps an accepted write over a rows.changed the server sent before it and applied after its answer`.

### `queue-and-verdicts/rows-conflict-unjudged`

When a device takes a row from the server by a read or a fill after a `write_rows` write that names the row was sent, or applies the `rows.changed` of 8 more batches that change the row after the write's own batch and before its answer, a device MUST NOT give that write the verdict `conflicted` for the row.

**Reason:** a row read once the write may have reached the server can hold the write itself, so it says nothing of the value the write replaced. A `rows.changed` that carries its rows says what each batch left in turn, so it stays the device's evidence, but a device keeps the row as such a batch found it for only the 8 latest batches that change the row while a write that names it waits for its answer, each up to the 65,536 bytes a row holds, so a write left unanswered for long holds a bounded store. A real clash in either case goes unreported: after a read, claiming one could tell a person that their own edit replaced someone else's, and past the bound, the device no longer holds what the batch replaced. The value the write replaced stays in the batch's change log for `row_log_retention_days`, and an undo of the batch puts it back once every later batch that changed the row is undone (`tables/undo`, `tables/undo-conflict`).

**Tests:** `device/table-writes-live.test.ts › judges no conflict from a fill made after a write was sent whose answer was lost, taking the write as its own`, `› judges a write whose own rows.changed came first by the row its batch replaced while 7 later batches changed the row, and judges no conflict after 8`.

### `queue-and-verdicts/rows-evidence-let-go`

When the last `write_rows` write on a table that a device sent and holds no answer for is answered, withdrawn or discarded, a device MUST keep none of the earlier rows or applied batches it kept to judge such a write on that table.

**Reason:** a write the device holds no answer for, whether it waits, is `blocked` or `dead`, keeps what it is judged by (`queue-and-verdicts/rows-conflicted`), and every batch another writer applies to the table adds to that. Kept no longer than a write needs it, and at most 8 states of each row (`queue-and-verdicts/rows-conflict-unjudged`), it costs the store nothing once the queue is answered.

**Tests:** `device/table-writes-live.test.ts › keeps at most 8 earlier states of a row while a write that changes it waits for its answer, and none once no sent write waits`.

### `queue-and-verdicts/rows-conflicts-named`

When a device gives a `write_rows` write the verdict `conflicted`, a device MUST name in the drain and in the queue, under `conflicts`, each row and column whose value the write replaced unseen.

**Tests:** `device/table-writes-live.test.ts › records a write conflicted where it replaced a value the copy had not shown, and the value it replaced stays in the batch's change log`.

### `queue-and-verdicts/rows-conflicts-no-sibling`

When a device gives a `write_rows` write the verdict `conflicted`, a device MUST give the verdict no sibling item id.

**Reason:** a row write conflicts over cells, which no sibling item holds, so the verdict stays one of the six and names the cells instead.

**Tests:** `device/table-writes-live.test.ts › records a write conflicted where it replaced a value the copy had not shown, and the value it replaced stays in the batch's change log`.

### `queue-and-verdicts/conflicted-item-sibling`

When a device gives an item write the verdict `conflicted`, a device MUST give the verdict the id of the sibling item that holds the values the server replaced, and no rows under `conflicts`.

**Tests:** `device/binding-queue.test.ts › names the sibling item an item write conflicted into and lists no rows`.

### `queue-and-verdicts/rows-refused-operation`

If the server refuses a batch the device had not sent before, or answers a batch with a refusal from its record, naming in `details.operation` an operation of one of its writes, then a device MUST refuse that write with the server's code, naming in its refusal's `details.operation` the operation's place in that write.

**Tests:** `device/table-writes-live.test.ts › refuses only the write whose operation the server refuses, and sends the batch's other writes again in the same drain`, `› refuses only the write whose operation the server refuses from its record for a batch it sent before, and sends the others again in the same drain`.

### `queue-and-verdicts/rows-refused-numbering`

When a device refuses a write under `queue-and-verdicts/rows-refused-operation`, a device MUST number the refused operation by its place in that write wherever the server's refusal carries it for that operation: as `/operations/<n>` in each `details.errors` path and as `operations.<n>` in the message the server built from that path.

**Reason:** the write holds the operations the person made, not the batch the device joined it to. An app shows the refusal, and a path or a message that names an operation the write does not have points the person at the wrong one. A path or a message that does not name the refused operation is not the device's to change.

**Tests:** `device/table-writes-live.test.ts › keeps a refused write's refusal numbered by the write's own operation, in its message and in every error's path`.

### `queue-and-verdicts/rows-refused-versions`

When a device refuses a write under `queue-and-verdicts/rows-refused-operation` for the versions its deletes name, a device MUST keep in the refusal's `details.rows` only the entries of that write, each `operation` the operation's place in that write.

**Reason:** the server names every such row of the batch (`tables/rows-delete-version-changed`); an entry of another write is told when that write is sent again.

**Tests:** `device/table-row-versions-live.test.ts › sends a queued delete with the version it read, and keeps a row another writer changed since`.

### `queue-and-verdicts/rows-refused-others`

When the server refuses a batch the device had not sent before, or answers a batch with a refusal from its record, naming an operation of one of its writes, a device MUST send the batch's other writes again in the same drain, in a batch of their own under a fresh key.

**Reason:** the server wrote none of the batch in the request it refused (`tables/rows-all-or-none`). A refusal answered from the record (`items/idempotency-replay`) is the only answer the server kept under the key since it made the record, and a success is kept in the transaction that writes it, so no attempt under the key wrote any of the batch in that time. One write's refusal then says nothing of the others, and an edit refused only for sharing a batch would be lost.

**Tests:** `device/table-writes-live.test.ts › refuses only the write whose operation the server refuses, and sends the batch's other writes again in the same drain`, `› refuses only the write whose operation the server refuses from its record for a batch it sent before, and sends the others again in the same drain`.

### `queue-and-verdicts/rows-refused-resent`

If the server refuses a batch the device sent before naming an operation of it, in an answer not from its record, then a device MUST settle each write of the batch as that answer settles a write sent on its own.

**Reason:** the server answers a batch sent again under its key from its record while it keeps one, so such a refusal comes only once that record is gone, and says nothing of what an earlier attempt wrote. A write sent again apart, under a new key, could be written twice over a change made since.

**Tests:** `device/table-writes-live.test.ts › refuses every write of a batch it sent before that the server refuses naming an operation, sending none of it again`.

### `queue-and-verdicts/rows-refused-whole`

If the server refuses a batch naming no operation of it, then a device MUST settle each write of the batch as that answer settles a write sent on its own.

**Tests:** `device/table-writes-live.test.ts › refuses every write of a batch the server refuses naming no operation, and discards them all when a caller discards one`.

### `queue-and-verdicts/rows-settled-together`

When a drain records what the server answered a batch, a device MUST record the outcome of every write of the batch in one transaction with the others.

**Reason:** a write whose batch was answered without it would wait on a write the device no longer sends, and be neither sent nor told again.

**Tests:** `device/table-writes-live.test.ts › counts a refusal against every write of a batch whose answer the store fails to record at a later write, and sends the same batch again under its key`, `› settles every write of a batch the server refuses whole once a store failure at a later write is behind it, leaving none waiting on the first`.

### `queue-and-verdicts/rows-answer-unread`

If the server answers a batch `2xx` with a body that does not hold in `results`, for each operation of the batch in order, the operation's row and an outcome `tables/rows-write` gives that operation, or that names a `batch` other than where a result changed a row, then a device MUST count one refusal against each write of the batch as `queue-and-verdicts/counted-failures` says.

**Reason:** the device cannot say from such an answer what the server wrote, so it keeps every write and the rows it shows, and the next drain sends the batch again under its key for the server to answer.

**Tests:** `device/table-writes-live.test.ts › counts a refusal against every write of a batch answered 200 with a body that is not the batch's answer, keeping the rows it shows, and sends it again under its key`.

### `queue-and-verdicts/undo-answer-unread`

If the server answers an undo `2xx` with a body whose `results` do not each name a row and an outcome `tables/undo-outcomes` names, or that names a `batch` and undoes a batch other than the one the undo names, then a device MUST count one refusal against the undo as `queue-and-verdicts/counted-failures` says.

**Tests:** `device/table-writes-live.test.ts › counts a refusal against an undo answered 200 with a body that is not an undo's answer, and sends it again under its key`.

### `queue-and-verdicts/rows-told-once`

When a drain answers the writes of a batch, a device MUST name each write once in the drain's `verdicts`, with the last verdict the drain gave it.

**Tests:** `device/table-writes-live.test.ts › sets a batch whose answer was lost aside whole under its key, telling each write once, and sends it again as it went once a caller releases one of its writes`.

### `queue-and-verdicts/rows-set-aside-whole`

When a drain sets aside the first write of a batch under `queue-and-verdicts/stuck-write-set-aside`, a device MUST set aside every other write of the batch as `failing_alone` with it, keeping each in the batch.

**Reason:** the batch may have reached the server under its key, as after an answer lost on its way back, and only that key lets the server answer it from its record rather than write it again over a change made since.

**Tests:** `device/table-writes-live.test.ts › sets a batch whose answer was lost aside whole under its key, telling each write once, and sends it again as it went once a caller releases one of its writes`.

### `queue-and-verdicts/rows-released-whole`

When a caller releases a write of a batch, a device MUST release every write of the batch, keeping each in the batch.

**Reason:** the server may hold the batch under its key, so the batch goes again only as it went (`queue-and-verdicts/rows-joined-again`).

**Tests:** `device/table-writes-live.test.ts › sets a batch whose answer was lost aside whole under its key, telling each write once, and sends it again as it went once a caller releases one of its writes`, `› releases every write of a dead batch when a caller releases one, and sends the batch again as it went under its key`, `› releases every write of a batch blocked key_spent when a caller releases one, and sends the batch as it went under a fresh key`.

### `queue-and-verdicts/rows-release-key`

When a caller releases a `write_rows` write that is not `blocked` `key_spent`, `conflict_unresolved` or `ancestor_unavailable`, other than a write `device/restored-release-fresh-key` sends again after a refusal, a device MUST keep the key its batch went under.

**Reason:** the device never read an answer that says whether the batch took effect, so the server may hold it under that key, and a fresh key would let the server write it twice. A kept row write whose last send was refused after a restore read that answer, and the server holds the refusal under the key, so it goes under a fresh one.

**Tests:** `device/table-writes-live.test.ts › sets a batch whose answer was lost aside whole under its key, telling each write once, and sends it again as it went once a caller releases one of its writes`, `› releases every write of a dead batch when a caller releases one, and sends the batch again as it went under its key`, `device/server-restored-live.test.ts › keeps a released row write blocked on the row another writer changed since, and sends it again on that row only when released alone`.

### `queue-and-verdicts/rows-release-key-spent`

When a caller releases a `write_rows` write `blocked` `key_spent`, `conflict_unresolved` or `ancestor_unavailable`, a device MUST send its batch again under a key no request has carried.

**Reason:** the server holds under the key another request, or a refusal of the whole batch that applied none of it, and it would answer the key the same way again.

**Tests:** `device/table-writes-live.test.ts › releases every write of a batch blocked key_spent when a caller releases one, and sends the batch as it went under a fresh key`, `› sends a batch blocked conflict_unresolved as it went under a fresh key once a caller releases one of its writes`.

### `queue-and-verdicts/rows-withdrawn-whole`

When a caller withdraws a write of a batch, a device MUST withdraw every write of the batch.

**Reason:** the server may hold the batch under its key, and a write left behind could go again only in another request, which the server would write a second time.

**Tests:** `device/table-writes-live.test.ts › withdraws every write of a batch set aside whole when a caller withdraws one of them`.

### `queue-and-verdicts/rows-discarded-whole`

When a caller discards a write of a batch, a device MUST discard every write of the batch.

**Reason:** the server refused the batch whole, so no write of it goes again, and a write left behind would point at a batch the queue no longer holds.

**Tests:** `device/table-writes-live.test.ts › refuses every write of a batch the server refuses naming no operation, and discards them all when a caller discards one`.

### `queue-and-verdicts/rows-instance-changed-apart`

When the server answers a batch `409 instance_changed`, a device MUST take every write of the batch out of it, so that a drain sends each as a write it has not sent before.

**Reason:** the instance that refused the batch took none of it, and the instance now at the address has seen no attempt of it (`queue-and-verdicts/instance-changed-afresh`).

**Tests:** `device/table-writes-live.test.ts › marks every write of a batch another instance answers unsent and out of the batch, and sends them together again`.

### `queue-and-verdicts/undo-write-sent`

When a drain sends an `undo_rows` write, a device MUST send it as `POST /items/{id}/tables/{table}/batches/{batch}/undo` under its idempotency key, in no batch with another write.

**Tests:** `device/table-writes-live.test.ts › queues an undo, sends it under its key, and takes the rows it put back from its rows.changed`.

### `queue-and-verdicts/undo-release-key`

When a caller releases an `undo_rows` write that is not `blocked` `key_spent`, `conflict_unresolved` or `ancestor_unavailable`, a device MUST keep its idempotency key.

**Reason:** unless the server refused it under the key, the server may have applied it under that key and answers it again from its record. Under a fresh key the server would apply the undo again, putting back a row deleted since, or refuse it `undo_conflict` although it landed.

**Tests:** `device/table-writes-live.test.ts › sends a dead undo again under its key once a caller releases it, so the server answers it from its record and puts back no row deleted since`.

### `queue-and-verdicts/undo-release-key-spent`

When a caller releases an `undo_rows` write `blocked` `key_spent`, `conflict_unresolved` or `ancestor_unavailable`, a device MUST send it again under a key no request has carried.

**Reason:** the server holds under the key another request, or a refusal that applied none of the undo, and it would answer the key the same way again.

**Tests:** `device/table-writes-live.test.ts › sends an undo blocked key_spent under a fresh key once a caller releases it`.

## The version a write carries

An update names the version it was made against, and a delete names the version it removes, so the server can tell whether the item has moved since (`versions.md`).

### `queue-and-verdicts/transition-names-from`

When a caller queues a transition of an item the copy holds, a device MUST carry in the write, as `from`, the state the copy showed the item in when the write was queued, this device's own earlier writes to it included, so that every send of the write names it.

**Reason:** a state change leaves the item's version unchanged. An offline Unarchive must still name `archived` when it reaches the server, so it leaves an item in the bin if another device trashed it (`items/transition-from`).

**Tests:** `device/transition-from-live.test.ts › refuses a queued unarchive once another device has trashed the item, and leaves it and what its trash took in the bin`, `› refuses a queued undo to active once another device has restored and archived the item, which stays archived`.

### `queue-and-verdicts/transition-from-refused`

When the server answers a transition `409 state_conflict`, other than a write `device/restored-lifecycle-changed` keeps blocked, a device MUST give the write the verdict `refused` with the reason `state_conflict`.

**Tests:** `device/transition-from-live.test.ts › refuses a queued unarchive once another device has trashed the item, and leaves it and what its trash took in the bin`, `› refuses a queued undo to active once another device has restored and archived the item, which stays archived`.

### `queue-and-verdicts/transition-from-shows-server`

When the server answers a transition `409 state_conflict`, other than a write `device/restored-lifecycle-changed` keeps blocked, and a read-back of the item succeeds, a device MUST show the item in the state that read-back holds.

**Reason:** the copy showed the move while the write waited, and a copy that kept showing it would offer the person an item the server holds elsewhere, such as one in the bin. A refusal produces no event, so only a read-back tells the copy the server's state. Until one succeeds, the copy keeps the state it showed (`queue-and-verdicts/refused-read-fails`), and a later drain reads the item again.

**Tests:** `device/transition-from-live.test.ts › refuses a queued unarchive once another device has trashed the item, and leaves it and what its trash took in the bin`, `› refuses a queued undo to active once another device has restored and archived the item, which stays archived`, `› goes on showing the item archived after a refused undo to active, where the device had heard that another one %s`, `device/verdicts.test.ts › refused: keeps the copy's state after a transition refused state_conflict until a read-back succeeds`, `› refused: shows a transition out of the bin as it was asked until a read-back succeeds, and then the archived item the server holds, older than the copy's`.

### `queue-and-verdicts/write-in-bin-refused`

If a caller writes the tags or an extension namespace of an item the copy holds in the bin, or queues a `delete_item` or `trash_named_item` write of such an item, then a device MUST refuse it in the `not_found` class carrying the server's code `item_not_found`, queueing nothing.

**Reason:** the server refuses each such write `404 item_not_found` (`items/write-in-bin`), so queued it could only be refused. A copy that still shows the item in the bin after another writer restored it refuses too, as it refuses any write it judges from its copy; the write can be made again once the copy hears of the restore.

**Tests:** `device/edge-checks-live.test.ts › refuses a tag, an extension and a move to the bin of an item the copy holds in the bin, queueing nothing, as the server does`.

### `queue-and-verdicts/transition-invalid-refused`

If a caller queues a transition of an item the copy holds to a state the server's graph does not move it to from the state the copy shows it in, that state included, then a device MUST refuse it in the `validation` class carrying the server's code `invalid_transition`, queueing nothing.

**Reason:** the server moves an item only along its graph (`items/transition`) and answers any other move `400 invalid_transition` (`items/transition-invalid`). The state the copy shows takes in this device's own earlier writes to the item, which reach the server first. A `from` other than that state is refused first (`queue-and-verdicts/transition-from-held`), as the server judges `from` before the graph. A copy that still shows a state another writer has since moved the item out of refuses too, as it refuses any write it judges from its copy; the move can be made again once the copy hears of the change.

**Tests:** `device/edge-checks-live.test.ts › refuses a move the server's graph does not hold, out of the bin to archived and to the state an item is in, queueing nothing`.

### `queue-and-verdicts/transition-from-held`

If a caller queues a transition naming a `from` other than the state the copy shows the item in, then a device MUST refuse it `state_conflict`, queueing nothing.

**Reason:** a caller names the state the person saw, and a copy that has heard of a change since must not move the item on a decision made about a state it has left.

**Tests:** `device/transition-from-live.test.ts › refuses, queueing nothing, a transition whose expected state the copy does not show`.

### `queue-and-verdicts/replace-tags-names-read`

When a caller queues a tag replace of an item the copy holds, a device MUST carry in the write, as `read_tags`, the tags the copy held for the item when the write was queued, this device's own earlier tag writes included, so that every send of the write names them.

**Reason:** a tag write leaves an item's version as it is (`versions/metadata-keeps-version`), so a version cannot show that another writer changed the tags since the copy read them. The server refuses a replace whose `read_tags` are not the tags it holds (`items/tags-replace-read-stale`), and a replace made behind this device's own tag writes names the tags they leave, so it does not conflict with them. The body is part of what the server fingerprints a key by, so every send under a key names the same tags.

**Tests:** `device/tags-read-live.test.ts › sends a tag replace naming the tags it read, and blocks it as a conflict once another key has changed them`, `› sends a tag replace queued behind this device's own tag write, update and create on the tags those writes leave`, `› sends a tag replace of an item whose content another key changed since the read when its tags did not change`.

### `queue-and-verdicts/replace-tags-released-unconditional`

When a caller releases a tag replace blocked `key_spent`, `conflict_unresolved` or `ancestor_unavailable`, a device MUST send it under a fresh key with no `read_tags`.

**Reason:** a released write is meant to land, and the tags the replace read may no longer be the item's, so it makes the tags what the copy holds, as it would with no `read_tags`; sent with them, the server would refuse it again for as long as the tags differ, and nothing could release the block.

**Tests:** `device/tags-read-live.test.ts › sends a tag replace naming the tags it read, and blocks it as a conflict once another key has changed them`.

### `queue-and-verdicts/extension-names-read-revision`

When a caller queues an extension write or delete naming the namespace's revision it read, a device MUST name that revision as `read_revision` on every send of the write.

**Reason:** the copy holds no extension namespaces, so only the caller knows what it read. The server refuses a write whose `read_revision` is not the namespace's revision now (`items/extension-read-revision-stale`), and the device blocks it `conflict_unresolved` with the person's value in the queue. The query is part of what the server fingerprints a key by, so every send under a key names the same revision.

**Tests:** `device/extension-revision-live.test.ts › sends an extension write and delete naming the revision the caller read, and blocks each as a conflict once another key has changed the namespace, keeping the person's value`.

### `queue-and-verdicts/extension-resend-taken`

If a device sends again an extension write or delete whose earlier answer it never read, and the server answers `409 version_conflict` with `current` holding the document the write leaves, or no document for a delete, then a device MUST record the write `accepted`.

**Reason:** a send whose answer was lost may have taken, and once the server no longer keeps the answer under the write's key, the write sent again meets the revision its own first send made.

**Tests:** `device/extension-revision-live.test.ts › accepts a guarded extension write and delete sent again after a lost answer, once the server keeps no answer under the key, where the namespace holds what the write leaves`.

### `queue-and-verdicts/extension-released-unconditional`

When a caller releases an extension write or delete blocked `key_spent`, `conflict_unresolved` or `ancestor_unavailable`, a device MUST send it under a fresh key with no `read_revision`.

**Reason:** a released write is meant to land over the namespace as it now stands; sent with the revision it read, the server would refuse it again for as long as the namespace differs.

**Tests:** `device/extension-revision-live.test.ts › sends an extension write and delete naming the revision the caller read, and blocks each as a conflict once another key has changed the namespace, keeping the person's value`.

### `queue-and-verdicts/update-needs-version`

If a caller queues an update that names no version, then a device MUST refuse it, queueing and sending nothing.

**Reason:** the server refuses an update that names no version (`versions/update-version-missing` and `edges/update-version-required`), so a device that sent one would learn only later that it could never land.

**Tests:** `device/queue.test.ts › refuses an update queued with no version`.

### `queue-and-verdicts/update-version-held`

If a caller queues an update naming a version other than the one the copy holds, and does not say it was read, then a device MUST refuse it `invalid`, queueing nothing, unless it is queued exact on an earlier version (`queue-and-verdicts/exact-update-held`).

**Reason:** nothing then tells a version read from a guess. An update said to be read follows `queue-and-verdicts/as-read-sent-on-read`.

**Tests:** `device/queue.test.ts › sends an edit on the earlier version it says it read, where the copy has caught up since`, `› refuses an update on a version the copy does not hold, queueing nothing`.

### `queue-and-verdicts/create-version-sent`

When a drain sends a create whose caller named a version, a device MUST send that version in the create's body.

**Reason:** a create carrying a version is conditional on it where its natural key resolves a live item (`versions/create-stale-merges`).

**Tests:** `device/queue.test.ts › sends a create with the version it was based on`.

### `queue-and-verdicts/create-no-version`

When a drain sends a create whose caller named no version, a device MUST send the create with no `version`.

**Reason:** the server assigns every version, so a version the device supplied would be one it made up.

**Tests:** `device/queue.test.ts › sends a create with the version it was based on`.

### `queue-and-verdicts/delete-sends-version`

When a drain sends a delete, a device MUST send as its `version` the version of the item the copy held when the delete was queued, or the version a later answer moved it onto under `queue-and-verdicts/delete-follows-answer` or a release under `queue-and-verdicts/delete-released-current`.

**Reason:** the server refuses a delete whose version the item has left (`items/delete-version`), so a delete never removes content its person never saw.

**Tests:** `device/versioned-deletes-live.test.ts › guards a queued delete through %s`, `› replays a lost delete answer without deleting a restored newer item`, `› takes the %s another writer's edit raced, a trash once released on the version and fingerprint the refusal carried`.

### `queue-and-verdicts/delete-follows-answer`

When this device's earlier write of an item is answered `accepted` or `merged` with the item at a version past that of a later unsent delete of the item, holding the content the delete read or being the first answer to this device's own create, a device MUST send the delete on the version of that answer.

**Reason:** the content the delete was made against is then exactly what the item holds. The content compared is the properties, type, tier, source, natural key, time and schema version. Of a delete made on this device's own create, the schema version, and the source, tier and time where the create named none, are taken from the answer, since the server chose them and the copy showed only a guess; a time left to the server is the item's creation time (`items/occurred-at-default`), so a time of its own another writer set still differs. A create that names a natural key and no id can land on an item another writer made, which is not a create this device minted, so a delete behind it keeps what it read.

**Tests:** `device/versioned-deletes-live.test.ts › guards a queued delete through %s`, `device/queue.test.ts › refuses unsent a delete behind a keyed create that merged onto another writer's item at version 3, though the item holds the properties the delete read`, `› refuses unsent a delete behind a keyed create that landed unchanged on another writer's item at version 1, though the item holds the properties the delete read`, `device/classification.test.ts › sends a delete held for a create withdrawn while blocked key_spent on the version the read finds past 1, where the create named no time or source and the item holds what the delete read`, `› refuses unsent a delete held for a create withdrawn while blocked key_spent that named no time, where the read finds the item past 1 with a time of its own`.

### `queue-and-verdicts/delete-released-current`

When a caller releases by its ID a delete of an item or an edge, a `trash_named_item` write or an edit of an edge, blocked `conflict_unresolved` whose answer carried as `current` the item or edge the write names, a device MUST send it naming the version `current` gives and the fingerprint `current` gives, or no fingerprint where `current` gives `null`.

**Reason:** the version the write named is one the item has left, so the server refuses it the same way on every send, and a release that sent it again could never land. The person released the write after the refusal showed the item as another writer left it, so the release puts that item in the bin, removes that edge or lays the edit over it, and a change made after the refusal is still refused. The server has no version of an edge to merge an edit against, as it has of an item. An archive or a restore names no version (`queue-and-verdicts/transition-names-from`), so another writer's edit never stops one. `current` gives `null` where the server withholds the fingerprint or has not filled it (`versions/fingerprint-unfilled-null`), and a delete that names none is judged by its version alone. An item someone binned or purged since is refused `404 item_not_found`, as for any delete.

**Tests:** `device/versioned-deletes-live.test.ts › takes the %s another writer's edit raced, a trash once released on the version and fingerprint the refusal carried`, `device/behind-a-create-live.test.ts › keeps a link another writer gave properties where a removal of it, drawn with a keyed create, waits behind the create, and removes it once the removal is released`, `› keeps the properties another writer gave a link where an edit of that link, drawn with a keyed create, waits behind the create, and lays the edit over them once it is released`.

### `queue-and-verdicts/delete-released-reason-kept`

When a caller releases by reason the writes blocked `conflict_unresolved`, a device MUST send each delete, `trash_named_item` write and edit of an edge among them naming the version and fingerprint it named before.

**Reason:** a release by reason takes every write blocked that way, and the person who asks for it has looked at none of the items another writer changed, so a delete or an edit of an edge is not moved onto content its person never saw. The server refuses it again, and it stays blocked for the person to release by its ID or withdraw.

**Tests:** `device/versioned-deletes-live.test.ts › keeps a %s another writer's edit raced on its own version and fingerprint when it is released by reason`.

### `queue-and-verdicts/delete-unseen-content-kept`

When an answer to an earlier write of an item carries content its later unsent delete did not read, a device MUST leave the delete on the version it carried.

**Reason:** the server then refuses the delete, and content another device wrote is not put in the bin by a person who never saw it.

**Tests:** `device/versioned-deletes-live.test.ts › guards a queued delete through %s`.

### `queue-and-verdicts/delete-unconfirmed-refused`

If a delete comes to be sent with no version the server confirmed, then a device MUST refuse it without sending it.

**Reason:** a delete of this device's own create that the server answered as a repeat holds only the placeholder version a local create carries, which no server mints. A delete behind a create that the server answered with an item another writer made holds the same placeholder, since that item is not what the person deleted.

**Tests:** `device/queue.test.ts › refuses unsent a delete whose version no answer confirmed`, `› refuses unsent a delete behind a keyed create that merged onto another writer's item at version 3, though the item holds the properties the delete read`, `› refuses unsent a delete behind a keyed create that landed unchanged on another writer's item at version 1, though the item holds the properties the delete read`, `device/classification.test.ts › refuses unsent a delete held for a create withdrawn while blocked key_spent, where the read finds the item past 1 with content the delete did not read`, `› refuses unsent a delete held for a create withdrawn while blocked key_spent that named no time, where the read finds the item past 1 with a time of its own`.

### `queue-and-verdicts/trash-named-queued`

When a caller asks to delete an item alone, a device MUST queue one `trash_named_item` write carrying the version of the item the copy holds, whether or not it reaches a server.

**Tests:** `device/trash-named-live.test.ts › queues offline, sends only the named item and leaves its children and parts`.

### `queue-and-verdicts/trash-named-local`

When a device queues a `trash_named_item` write, a device MUST show no item but the one it names as moved by it.

**Tests:** `device/trash-named-live.test.ts › queues offline, sends only the named item and leaves its children and parts`.

### `queue-and-verdicts/trash-named-sent`

When a drain sends a `trash_named_item` write, a device MUST send it as `POST /items/trash-named` naming only the write's item, with the write's version.

**Tests:** `device/trash-named-live.test.ts › queues offline, sends only the named item and leaves its children and parts`.

### `queue-and-verdicts/trash-named-never-delete`

A device MUST NOT send `DELETE /items/{id}`, `POST /items/trash` or a transition for a `trash_named_item` write, whether it sends the write first, again or after a release.

**Reason:** each of them takes what hangs from the item, which is what the caller asked the device to leave.

**Tests:** `device/trash-named-live.test.ts › queues offline, sends only the named item and leaves its children and parts`, `› sends again only as a named delete after a lost reply and under a replaced key`, `device/server-restored-live.test.ts › puts back a trash that named an item alone as one, from what the copy held of it`, `› puts back a trash that named an item alone as one, where only the answer to it remembers the trash`.

### `queue-and-verdicts/trash-named-as-delete`

A device MUST hold, judge and move onto a later version a `trash_named_item` write as it does a `delete_item` write.

**Reason:** the two differ only in what the server moves with the item.

**Tests:** `device/trash-named-live.test.ts › refuses a held trash of an item alone whose version moved, and keeps the item`, `› reports a block edge that refuses it, and keeps the item`, `› moves a waiting one onto the version this device's earlier edit was answered with`, `› sends again only as a named delete after a lost reply and under a replaced key`.

### `queue-and-verdicts/merge-null-leaves`

Where the copy's catalog holds an item's type, when a caller queues an update that merges and carries a null for a property the type does not require, a device MUST leave that property as the copy holds it.

**Reason:** the server leaves such a property untouched (`items/update-null-merge`), so a copy that cleared it would show what the server never holds.

**Tests:** `device/null-properties-live.test.ts › leaves a property a merging null names, as the server does`, `device/versioned-deletes-live.test.ts › guards a queued delete through %s`.

### `queue-and-verdicts/replace-null-clears`

When a caller queues an update based on the version the copy holds that sends its properties whole and carries a null for a property, a device MUST show that property cleared.

**Reason:** the server takes a null under properties sent whole as a property left out (`items/update-null-replace`).

**Tests:** `device/versioned-deletes-live.test.ts › guards a queued delete through %s`.

### `queue-and-verdicts/update-sends-nulls`

When a drain sends an update that carries a null, a device MUST send the null as its caller gave it.

**Reason:** the server judges the value, so the queued request keeps what the caller gave rather than what the copy shows.

**Tests:** `device/queue.test.ts › sends a null an update carries as its caller gave it`.

### `queue-and-verdicts/update-asks-auto`

When a drain sends an update of an item, other than the edit `device/restored-release-merge` sends, a device MUST send it with `conflict=auto`.

**Reason:** a device resolves nothing itself (`device/conflict-blocked`); the flag asks the server to resolve in the same write rather than refuse.

**Tests:** `device/queue.test.ts › sends every update with the server asked to resolve`, `device/server-restored-live.test.ts › sends a merge of an edit the restored server lost without asking the server to resolve`.

### `queue-and-verdicts/clear-property-sent`

When a caller queues an update that names properties to clear, a device MUST send their names in `clear_properties`, in the same body as its properties and the version it is based on (`items/update-clear`).

**Reason:** the server removes only what the body names, so a property the caller could not read, or one another device added since, is never lost to a removal.

**Tests:** `device/clear-properties-live.test.ts › shows a clear at once, sends it as clear_properties, and keeps every property it does not name`, `› sends a clear made on a version read earlier, and the server judges it there`, `› lands a queued clear over another writer's change to a different property`, `› keeps another writer's change to the property a queued clear names`.

### `queue-and-verdicts/clear-property-shown`

While an update that clears properties waits, a device MUST show the item without each property the update clears, and with every other property as the item holds it.

**Tests:** `device/clear-properties-live.test.ts › shows a clear at once, sends it as clear_properties, and keeps every property it does not name`, `› sends a clear made on a version read earlier, and the server judges it there`.

### `queue-and-verdicts/clear-property-set-refused`

If a caller queues an update that names a property both to set and to clear, then a device MUST refuse it `validation_error` without queuing it.

**Reason:** the server refuses the same body (`items/update-clear-set`), so a copy that queued it would show a change that never lands.

**Tests:** `device/clear-properties-live.test.ts › refuses a property both set and cleared, and a required field, queuing nothing`.

### `queue-and-verdicts/clear-property-required-refused`

If a caller queues an update that names to clear a field the item's type, or the type the update moves it to, requires, then a device MUST refuse it `invalid_properties` without queuing it, whatever version the update is based on.

**Reason:** whatever the server holds when the update lands, the field ends up empty, which the server refuses (`items/update-clear-required`).

**Tests:** `device/clear-properties-live.test.ts › refuses a property both set and cleared, and a required field, queuing nothing`.

### `queue-and-verdicts/clear-property-move-drops-unread`

When a device sends an unsent edit that clears properties on a version other than the one it was queued on, a device MUST drop from `clear_properties` each property the edit read no value for.

**Reason:** on that version the server would remove a value another device wrote since, which the edit never saw (`versions/merge-clear-unread`).

**Tests:** `device/clear-properties-live.test.ts › drops from a moved clear a property it read no value for`.

## Writes that wait for other writes

A write depends on the create of the item or edge it names, and follows the write queued ahead of it to the same item or edge. A drain does not send a write while either holds it.

### `queue-and-verdicts/depends-on-create`

When a caller queues a write to an item whose create from this device has no verdict, is `blocked` or `dead`, or was refused onto an item its natural key names that no read has found yet, a device MUST name that create in the write's `depends_on`.

**Reason:** the server holds no such item yet. A write sent past a blocked create is refused `item_not_found`, after which the copy forgets the item the write was queued against.

**Tests:** `device/queue.test.ts › holds a write whose create has not been answered`, `› holds a write made to a refused create's item until a read finds the item its natural key names`, `device/classification.test.ts › blocks a create naming a source its key does not claim, and sends it once the key does`, `device/table-writes-live.test.ts › holds the table of an item it created offline whole, shows the rows written to it, and sends them once the create is accepted`.

### `queue-and-verdicts/edge-depends-on-ends`

When a caller queues an edge create, a device MUST name in its `depends_on` the create from this device of each of its ends that has no verdict, is `blocked` or `dead`, or was refused onto an item its natural key names that no read has found yet.

**Tests:** `device/queue.test.ts › waits for the creates of both ends of an edge it creates`, `› holds a write made to a refused create's item until a read finds the item its natural key names`, `device/classification.test.ts › blocks a create naming a source its key does not claim, and sends it once the key does`.

### `queue-and-verdicts/edge-write-depends-on`

When a caller queues an update or a delete of an edge whose create from this device has no verdict, or is `blocked` or `dead`, a device MUST name that create in the write's `depends_on`.

**Tests:** `device/classification.test.ts › blocks a create naming a source its key does not claim, and sends it once the key does`.

### `queue-and-verdicts/held-for-dependency`

While a write names in `depends_on` a write that has no verdict or is `blocked`, or a create refused onto an item its natural key names that no read has found yet, a device MUST NOT send it in a drain.

**Tests:** `device/queue.test.ts › waits for the creates of both ends of an edge it creates`, `› goes on with the queue while a refused create's natural-key target cannot be read`, `› holds a write made to a refused create's item until a read finds the item its natural key names`.

### `queue-and-verdicts/held-reason`

When a drain comes to a write whose `follows` names a write the drain held, or sent without an answer, in that pass, or whose first write in `depends_on` not answered `accepted`, `merged` or `conflicted` has no verdict, is `blocked`, is missing from the queue, or is a create refused onto an item its natural key names that no read has found yet, a device MUST give it the verdict `blocked` with the reason `awaiting_dependency`.

**Tests:** `device/queue.test.ts › holds a write whose create has not been answered`, `› holds an edit behind one that went out unanswered, and sends it on that answer`, `› sends a delete of an item only once the edits of it ahead are answered`.

### `queue-and-verdicts/binding-shows-waiting`

Where an app reads the queue through a binding, a device MUST present a write blocked `awaiting_dependency` as waiting, with no verdict.

**Reason:** nothing outside the queue has to change for such a write to go, and an app showing each verdict would show an ordinary wait as a stop.

**Tests:** `device/binding-queue.test.ts › presents a write held behind one the server has not answered as waiting with no verdict, and gives it a verdict once it is answered`.

### `queue-and-verdicts/held-released-same-pass`

When the last write a held write depends on is answered `accepted`, `merged` or `conflicted` in a drain, a device MUST send the held write in that drain, the write it follows allowing.

**Reason:** a held write is released by the write it waits for being answered, and by nothing a caller does.

**Tests:** `device/classification.test.ts › releases a held write when its dependency is answered`.

### `queue-and-verdicts/dependency-refused`

When a drain that has not ended and has confirmed the server's instance comes to a write that the write it follows does not hold, and the first write in its `depends_on` not answered `accepted`, `merged` or `conflicted` is `refused` or `dead` and is not a create refused onto an item its natural key names that no read has found yet, a device MUST give it the verdict `refused` without sending it, with a reason naming the kind of the write it waited for and that write's verdict.

**Reason:** nothing that depended on an item the server never took is sent.

**Tests:** `device/verdicts.test.ts › refuses the writes that were waiting on a create the server refused`, `device/classification.test.ts › counts the writes it settled without sending apart from those the server answered`, `device/waiting-projections.test.ts › sends an unsent dependent edit after release in %s order`.

### `queue-and-verdicts/follows-write-ahead`

When a caller queues a write to an item or an edge, a device MUST name in the write's `follows` the latest earlier write to that item or edge that has no verdict, or is `refused`, `blocked` or `dead`.

**Reason:** a refused write counts, because one the drain refused without sending can still be released.

**Tests:** `device/queue.test.ts › names in follows the write ahead that was refused, and none that was accepted`, `› sends a delete of an item only once the edits of it ahead are answered`, `› holds an edit behind one the server failed to answer, even one queued while that was blocked`, `› sends an edge edit behind a blocked or refused one as it stands`.

### `queue-and-verdicts/held-behind-ahead`

While the write a write follows has no verdict, or is `blocked` with the reason `awaiting_dependency` or `credential_refused`, a device MUST NOT send the later write.

**Reason:** sent beside an edit that had no answer, an edit would go on the version both were queued against, and a body sent under its key is never moved afterwards; a delete would put the item in the bin before the edits ahead of it reached it. A credential refusal can hide the answer to a write the server already committed, so the write behind it keeps its body unsent until that answer arrives.

**Tests:** `device/queue.test.ts › holds an edit behind one that went out unanswered, and sends it on that answer`, `› holds an edit behind one the server failed to answer, even one queued while that was blocked`, `› sends a delete of an item only once the edits of it ahead are answered`, `› holds a second metadata replace, and a restore, behind the write of the item ahead that had no answer`, `› holds an edit behind a dead one released and sent again without an answer`, `device/grant-recovery.test.ts › holds a later edit while an earlier receipt lacks a grant after catch-up to %s`, `device/edge-replay.test.ts › keeps an edge receipt safe with grant blocked $grantBlocked and catch-up version $caughtUpVersion`, `device/folders-placement.test.ts › holds a file's second move behind its first, which had no answer, though the bytes between them are refused`, `› holds a file's move behind an edit of its bytes that waits on their upload`, `› holds a file's move behind an edit of its bytes that cannot be opened for now`, `device/classification.test.ts › holds a write behind a create blocked with another for a source its key does not claim`.

### `queue-and-verdicts/answer-frees-follower`

When the write a write follows is answered `accepted`, `merged`, `conflicted` or `refused`, is `blocked` for a reason other than `awaiting_dependency` or `credential_refused`, or is `dead`, a device MUST NOT hold the later write for it, other than a row write behind one queued under `device/restored-rows-kept` (`device/restored-rows-first`).

**Reason:** `follows` orders writes and decides nothing else: an edit behind a refused or blocked edit of the same edge still goes, and the server judges it.

**Tests:** `device/queue.test.ts › sends an edge edit behind a blocked or refused one as it stands`, `› sends an edge edit queued behind two blocked ones, which hold nothing`, `› holds an edit behind one the server answered unreadably, and sends it as it stands once that one is dead`.

### `queue-and-verdicts/keyed-create-follows-item`

When a caller queues a create carrying the natural key of an item the copy holds under another id, a device MUST name in the create's `follows` the latest write to that item that has no verdict, or is `refused`, `blocked` or `dead`.

**Reason:** the server lands such a create on that item (`items/natural-key-upsert`), so it is a write to the item.

**Tests:** `device/queue.test.ts › orders a create carrying the natural key of an item the copy holds behind that item's edit still waiting`.

### `queue-and-verdicts/item-write-follows-keyed`

When a caller queues a write to an item the copy holds after a create carrying that item's natural key that has no verdict, or is `refused`, `blocked` or `dead`, and no write to the item was queued after that create, a device MUST name that create in the write's `follows`.

**Tests:** `device/queue.test.ts › holds an edit of an item behind a create carrying its natural key that had no answer`.

### `queue-and-verdicts/landed-writes-follow`

When a create's answer moves the writes waiting on it onto an item the copy holds, a device MUST order them behind that item's own writes still waiting, in the order all of them were queued, but where `device/restored-create-first` says otherwise.

**Tests:** `device/queue.test.ts › orders the writes a create moves onto an item behind that item's own writes still waiting`, `› orders a tag a refused create moves onto an item behind that item's own edit still waiting`.

### `queue-and-verdicts/queue-names-what-holds`

A device MUST report in the queue each write's `depends_on` and `follows`.

**Tests:** `device/queue.test.ts › sends a delete of an item only once the edits of it ahead are answered`, `› says in words which writes hold a queued write`.

### `queue-and-verdicts/depends-on-kept`

When a write a queued write depends on is answered, a device MUST keep it in the queued write's `depends_on`, unless the answer is a refused create's that moves the queued write onto the item its natural key names.

**Reason:** the queue records what a write waited for, which a release of a write refused for its dependency reads.

**Tests:** `device/queue.test.ts › says in words which writes hold a queued write`.

### `queue-and-verdicts/upload-sent-as-writer`

Where the copy still holds an upload's bytes, when a device drains with a credential other than the one it sent that upload with, a renewed access token counting as the credential it replaced, and a write that waits on the upload has no verdict or is `blocked` for `credential_refused` or `awaiting_dependency`, a device MUST send the upload again with its current credential before it sends that write.

**Reason:** the server takes a file write only from a credential that sent its bytes or may read them (`blobs/proof-file-refused`), so a file queued under a key that was then replaced would be refused, and its item never made. A renewed token is the same credential, since the server credits an app's upload to its grant. A device writes a renewal down when it happens or, where the copy is busy then, as a drain starts or ends. A renewal during another call, in a process that exits before it next drains, is lost, so that drain sends each upload a waiting write names once more, which the server takes (`blobs/upload-repeat`). A write blocked for another reason, `dead`, or refused before it was sent because a write it waits on was refused or `dead`, is not sent until a release, after which this statement covers it, so the copy keeps the bytes of every upload such a write waits on while a release can still send it.

**Tests:** `device/upload-credential-live.test.ts › sends a taken upload again under the key that replaced its sender, before the file waiting on it`.

### `queue-and-verdicts/upload-again-bytes-absent`

Where the copy still holds the bytes of a taken upload that a write waits on, when the server answers that write `404 blob_not_found`, a device MUST send the upload again before it sends that write again, unless the uploads the write waits on already went again for an earlier such answer to it.

**Reason:** a stalled write can outlive its upload's orphan grace (`stores/orphan-upload-kept`), and a credential that neither sent the bytes nor may read them gets the same answer (`blobs/proof-file-refused`). Sending the bytes again can cure either refusal without changing the write's key (`items/idempotency-unproven-file-not-kept`); the one-resend limit prevents a loop, and `device/file-trim-keeps-queued` protects the local copy.

**Tests:** `device/upload-again-live.test.ts › sends a file's bytes again once the server has purged them, and the file item lands`, `device/pages.test.ts › sends the bytes of a file the server no longer holds again, then its create, in the drain that paged it`.

## What a drain reports

A drain is one pass over the queue. Its report says what became of each write the pass came to, in counts and in an entry for each write it settled or sent.

### `queue-and-verdicts/report-sent-write`

When a drain sends a write, a device MUST report an entry for it in `verdicts` with its id, its kind, its verdict or none, the refusals counted against it, and the item it names in `item_id`, which for an edge write is the edge's from item.

**Tests:** `device/queue.test.ts › reports a verdict for every write it sent`, `› names the edge in the verdict of an edge write`, `device/classification.test.ts › retries an environmental failure past the ceiling without counting it`.

### `queue-and-verdicts/report-edge-id`

When a drain reports an entry for an edge write, a device MUST name the edge in its `edge_id`.

**Tests:** `device/queue.test.ts › names the edge in the verdict of an edge write`.

### `queue-and-verdicts/report-unsent-verdicts`

When a drain gives a write a verdict without sending it, other than a write it holds or a refused credential parks, a device MUST report an entry for that write in `verdicts`.

**Reason:** a write refused for a write it waited for, or settled by another write's answer, is one a caller has to hear of as much as one the server answered.

**Tests:** `device/verdicts.test.ts › refuses the writes that were waiting on a create the server refused`, `device/classification.test.ts › blocks a create naming a source its key does not claim, and sends it once the key does`.

### `queue-and-verdicts/report-held-unlisted`

When a drain holds a write, a device MUST NOT report an entry for it in `verdicts`.

**Tests:** `device/grant-recovery.test.ts › holds a later edit while an earlier receipt lacks a grant after catch-up to %s`, `device/edge-replay.test.ts › keeps an edge receipt safe with grant blocked $grantBlocked and catch-up version $caughtUpVersion`.

### `queue-and-verdicts/report-agrees-with-queue`

When a drain ends, a device MUST report in the queue the same verdict for each write as the drain reported, other than a write a refused credential parked later in the pass.

**Tests:** `device/queue.test.ts › reports a verdict for every write it sent`.

### `queue-and-verdicts/count-answered`

A device MUST count in a drain's `answered` each write the drain sent that had an answer the device did not take as an environmental failure, whatever the answer, and each write the drain sent and set aside as `failing_alone`.

**Reason:** a write that went out and met no answer is never counted as answered: a report that counted it would read the same whether the server took it or could not be reached, so an app could not tell offline from saved. A write set aside after it was sent has a verdict the drain reports, and a pass that set one aside has carried on (`queue-and-verdicts/stuck-write-carries-on`), so it is not left undelivered. An upload set aside because its bytes could not be opened was never sent, so it is counted `undelivered` (`queue-and-verdicts/count-undelivered`) and not here.

**Tests:** `device/classification.test.ts › counts only the writes the server answered, and says why the rest were not delivered`, `› ends the pass at a read the server cannot answer, sending nothing after it`, `device/queue.test.ts › reports a verdict for every write it sent`, `device/stuck-write.test.ts › sets the write aside as failing_alone only five minutes on, once the server takes the write behind it and it fails again`.

### `queue-and-verdicts/count-held`

A device MUST count in a drain's `held` each write the drain held for a write it depends on or follows.

**Tests:** `device/queue.test.ts › holds a write whose create has not been answered`, `device/grant-recovery.test.ts › holds a later edit while an earlier receipt lacks a grant after catch-up to %s`.

### `queue-and-verdicts/count-undelivered`

A device MUST count in a drain's `undelivered` the write an environmental failure met without a verdict, each write the pass came to after a write or a read met an environmental failure, each write from the one at which the drain failed to confirm the server's instance, and each upload whose held bytes could not be opened, whether or not the drain set it aside as `failing_alone`, but not a write it held.

**Tests:** `device/classification.test.ts › ends the pass at the first write the server cannot take, leaving the rest untried and uncounted`, `› counts only the writes the server answered, and says why the rest were not delivered`, `device/queue.test.ts › sends nothing while the server cannot say which instance it is`, `› leaves an upload whose held bytes cannot be opened unanswered, and says why`.

### `queue-and-verdicts/count-unsent`

A device MUST count in a drain's `unsent` each write the drain gave a verdict without sending it, other than a write it held, a refused credential parked or an upload set aside because its held bytes could not be opened.

**Tests:** `device/classification.test.ts › counts the writes it settled without sending apart from those the server answered`, `device/queue.test.ts › refuses an upload whose bytes are no longer held`.

### `queue-and-verdicts/count-unmade`

A device MUST count in a drain's `unmade` each write whose request the device could not make.

**Tests:** `device/folders-placement.test.ts › a folder push counts every request it could not make`.

### `queue-and-verdicts/counts-account-for-pass`

A device MUST count each write a drain comes to in exactly one of `answered`, `held`, `undelivered`, `unsent` and `unmade`, but a write that a refused credential parks.

**Reason:** the writes a refused credential parks are counted in the sentence `stopped` gives (`queue-and-verdicts/credential-stop-said`). An upload whose bytes could not be opened is counted `undelivered` only, though the drain may give it a verdict: the count says what the pass did with the write, and the pass sent nothing.

**Tests:** `device/classification.test.ts › counts the writes it settled without sending apart from those the server answered`, `› ends the pass at the first write the server cannot take, leaving the rest untried and uncounted`, `device/pages.test.ts › counts no create held for its upload as undelivered once the credential is refused, and pages them in the next drain`.

### `queue-and-verdicts/report-unavailable`

When a drain ends early because of an environmental failure, or cannot confirm the server's instance, a device MUST say why in the report's `unavailable`.

**Tests:** `device/classification.test.ts › ends the pass at the first write the server cannot take, leaving the rest untried and uncounted`, `device/queue.test.ts › queues writes while the server is unreachable`.

### `queue-and-verdicts/report-retry-after`

When the server answers a write in a drain with `Retry-After`, or answers a read the drain makes `429` with `Retry-After`, a device MUST report in `retry_after_seconds` the longest such wait of the pass, and no more than 300 seconds.

**Reason:** a caller draining in a loop would otherwise ask again at once, and a wait without a bound would let one answer park a client for good.

**Tests:** `device/classification.test.ts › retries a 5xx and a 429 without counting them`, `› passes on the wait a read reconciling a refusal was asked for (contract %s)`, `device/queue.test.ts › reads the item a create landed on again after a failure that clears on its own`, `device/classification.test.ts › passes on at most 300 seconds of the wait a write was asked for`.

## The six verdicts

Every write the server answers, and every write a drain settles without sending, carries one verdict from a closed set. What a device does not do on meeting one is `device/conflict-blocked`.

### `queue-and-verdicts/verdicts-closed`

A device MUST give every write it settles exactly one of the verdicts `accepted`, `merged`, `conflicted`, `refused`, `blocked` and `dead`, and no other.

**Reason:** an answer a device cannot classify is a defect in the device, not a seventh verdict.

**Tests:** `device/verdicts.test.ts › answers every write with one of the six verdicts`.

### `queue-and-verdicts/success-no-resolution`

When the server answers a write `2xx` with a body the device reads as its operation's answer and no `conflict_resolution`, a device MUST give it the verdict `accepted`, but where `device/upload-answer-hash`, `queue-and-verdicts/trashed-ack-refused` or `queue-and-verdicts/rows-conflicted` says otherwise.

**Reason:** the three verdicts a success can carry are told apart by what the answer reports about resolving, never by comparing the item that came back with the item sent: every answer carries fields the server stamps.

**Tests:** `device/verdicts.test.ts › tells the three successful verdicts apart by the resolution the answer carries`, `› accepted: adopts the item the server returned`, `device/natural-key-expired-live.test.ts › lands a keyed create on a new item where the feed's expiry binned the item and the copy has caught up, and frees the key on the binned one`, `› lands a keyed create on a new item where the feed's expiry binned the item and the copy has not caught up, and frees the key on the binned one`.

### `queue-and-verdicts/success-merged`

When the server answers a write `2xx` with a `conflict_resolution` that names no `conflicted_copy_id`, a device MUST give it the verdict `merged` and report the properties the resolution names in `merged_fields`.

**Tests:** `device/verdicts.test.ts › tells the three successful verdicts apart by the resolution the answer carries`, `› merged: adopts the item a resolution returned`.

### `queue-and-verdicts/success-conflicted`

When the server answers a write `2xx` with a `conflict_resolution` that names a `conflicted_copy_id`, a device MUST give it the verdict `conflicted` and report that id in the drain and in the queue as `conflicted_copy_id`.

**Reason:** the answer is the only place the copy set aside is named, and without it the losing edit exists and nothing reaches it.

**Tests:** `device/verdicts.test.ts › tells the three successful verdicts apart by the resolution the answer carries`, `› conflicted: names the sibling the server wrote`, `device/link-conflict-live.test.ts › lands a queued edit's other fields where both writers set the same link`.

### `queue-and-verdicts/upsert-repeat-accepted`

When the server answers a create as a natural-key upsert onto an item it holds, or as a repeat it answers from its record, with no `conflict_resolution`, a device MUST give it the verdict `accepted`, but where `queue-and-verdicts/trashed-ack-refused` says otherwise.

**Reason:** the server took the write. What the item now holds is read again (`queue-and-verdicts/success-read-again`), since the answer does not prove the key may still read the item.

**Tests:** `device/verdicts.test.ts › accepted: takes an upsert and a replayed repeat as accepted`, `› accepted: takes %s as accepted`.

### `queue-and-verdicts/success-not-resent`

When a write is answered `accepted`, `merged` or `conflicted`, a device MUST NOT send it again.

**Tests:** `device/verdicts.test.ts › sends nothing again for a write answered accepted, merged or conflicted`.

### `queue-and-verdicts/success-read-again`

When the server answers a write to an item or an edge `2xx`, a device MUST read that item or edge again and hold what the read returns, with the writes still waiting laid over it, rather than the item or edge the answer carried.

**Reason:** a receipt settles the write, not what the key may read now (`device/read-back-keeps-verdict`).

**Tests:** `device/verdicts.test.ts › holds the item a fresh read returns where it differs from the item the answer carried`, `device/queue.test.ts › holds the edge a fresh read returns where it differs from the edge the answer carried`, `› keeps the later item a catch-up brought over an older answer replayed after it`, `› keeps the later edge a catch-up brought over an older edge answer replayed after it`.

### `queue-and-verdicts/success-read-fails`

If the read after a `2xx` meets an environmental failure, then a device MUST keep the write's verdict as recorded, counting no refusal against it.

**Reason:** the verdict is recorded before the read, so a read that fails, or a process that ends before the read, never sends the write a second time.

**Tests:** `device/verdicts.test.ts › keeps an accepted write accepted, counts nothing and reads it again at the next drain when the read after it fails`.

### `queue-and-verdicts/owed-read-first`

When a drain starts after the read that follows a write's answer has failed, a device MUST make that read again before it sends any write.

**Reason:** a write sent before it would be based on a copy that still shows what the earlier answer settled, and a retried read never sends the settled write again.

**Tests:** `device/verdicts.test.ts › keeps an accepted write accepted, counts nothing and reads it again at the next drain when the read after it fails`, `device/classification.test.ts › ends the pass at a read the server cannot answer, sending nothing after it`.

### `queue-and-verdicts/later-item-kept`

When a read after an answer returns an item or an edge older than the one the copy holds, by version or, at the same version, by when it was stamped, a device MUST keep the one the copy holds.

**Reason:** a catch-up can bring a later version before the answer to a repeat arrives, and adopting the older one would take the copy back under the writes since and base the next edit on a version the item has left.

**Tests:** `device/queue.test.ts › keeps the later item a catch-up brought where the read after an answer returns an older one`, `› keeps the later edge a catch-up brought where the read after an edge answer returns an older one`, `device/verdicts.test.ts › refused: keeps the item the copy holds where the read-back answers an older one`.

### `queue-and-verdicts/sibling-from-stream`

When a write is answered `conflicted`, a device MUST NOT hold the copy the server set aside until an event, a read or a hydration brings it.

**Reason:** the answer carries only the item written to, so a caller reads the copy set aside once the working copy has caught up past its event.

**Tests:** `device/verdicts.test.ts › conflicted: the sibling reaches the copy with a later event, not with the answer`.

### `queue-and-verdicts/sibling-link-held`

When the working copy holds a copy the server set aside, a device MUST hold its `derived-from` edge to its original (`versions/copy-link`), whether or not it holds the original, from a catch-up and from a hydration, and after the store is opened again.

**Reason:** an app finds the original from the copy, and the copies from the original, by reading edges from either end (`device/edges-to` and `device/edges-whole-either-end`), after a restart as before it.

**Tests:** `device/verdicts.test.ts › holds the link with the sibling after the verdict's catch-up, and after the store is reopened`, `› holds the link a catch-up brings where the copy does not hold the original`, `› holds the link a hydration reads with the sibling, where the copy does not hold the original`.

### `queue-and-verdicts/refused-contract`

When the server answers a write with a `4xx` naming its contract, other than `408`, `425`, `429` and the answers `queue-and-verdicts/credential-blocks-queue`, `queue-and-verdicts/grant-blocks`, `queue-and-verdicts/unclaimed-source-blocks`, `queue-and-verdicts/key-spent-blocks`, `queue-and-verdicts/ancestor-blocks`, `queue-and-verdicts/conflict-blocks`, `queue-and-verdicts/in-flight-counted`, `queue-and-verdicts/not-retained-accepted`, `queue-and-verdicts/contract-changed-accepted`, `queue-and-verdicts/contract-changed-key-spent` and `queue-and-verdicts/upload-again-bytes-absent` name, and the answers `device/restored-lifecycle-changed`, `device/restored-edge-changed`, `device/restored-edge-gone`, `device/restored-edge-gone-occupied`, `device/restored-original-occupied`, `device/restored-release-collision`, `device/restored-release-refused`, `device/conflicted-copy-refused`, `device/restored-rows-patch-gone` and `device/restored-rows-changed` keep blocked or keep as a copy, a device MUST give it the verdict `refused` on the first such answer, with the server's code as its reason, or `unknown` where the answer names none.

**Reason:** the same request sent again is the same request: a device that retried it would spend the ceiling on identical refusals.

**Tests:** `device/classification.test.ts › refuses a contract failure on the first answer`, `› refuses on the first answer a %i %s that names the contract`, `device/verdicts.test.ts › refused: carries the server's code and is not sent again`, `› takes idempotency_result_not_retained naming a first %i as %s, and sends the write waiting on it only after a success`.

### `queue-and-verdicts/not-retained-accepted`

When the server answers a write `422 idempotency_result_not_retained` with a `details.original_status` from `200` to `299`, and the write is not a create that names no `id`, a device MUST give it the verdict `accepted` and read again the item or edge it wrote, as `queue-and-verdicts/success-read-again` states for a `2xx`.

**Reason:** the server ran the write and kept only the status of its answer (`errors/idem-not-retained-status`), so the writes that wait on it can go. The answer carries no item, so a read by id takes its place. A create that names no `id` lands on the item its natural key resolves, and no read by id finds that item, so `queue-and-verdicts/refused-contract` refuses it.

**Tests:** `device/verdicts.test.ts › takes idempotency_result_not_retained naming a first %i as %s, and sends the write waiting on it only after a success`.

### `queue-and-verdicts/contract-changed-accepted`

When the server answers a write `422 idempotency_contract_changed` with a `details.original_status` from `200` to `299`, and the write is not a create that names no `id`, a device MUST give it the verdict `accepted` and read again the item or edge it wrote, as `queue-and-verdicts/success-read-again` states for a `2xx`.

**Reason:** the server ran the write under the contract it spoke before and cannot replay that answer (`errors/idem-contract-changed-status`). Under a fresh key it would run the write a second time, over any change made since.

**Tests:** `device/classification.test.ts › takes idempotency_contract_changed naming a first %i as %s`, `device/release-key-live.test.ts › takes a write the server applied before it moved to another contract version as accepted, and never writes it again`.

### `queue-and-verdicts/contract-changed-key-spent`

When the server answers a write `422 idempotency_contract_changed` with a `details.original_status` from `400` to `599`, a device MUST block it `key_spent` on that first answer.

**Reason:** the server keeps under the key a refusal that applied none of the write, and answers the key the same way again, so the write can go only under a fresh key (`queue-and-verdicts/release-fresh-key`).

**Tests:** `device/classification.test.ts › takes idempotency_contract_changed naming a first %i as %s`.

### `queue-and-verdicts/refused-not-resent`

When a write is `refused`, a device MUST NOT send it again unless a caller releases it.

**Reason:** only a write the drain refused without sending can be released (`queue-and-verdicts/release-sent-refused`).

**Tests:** `device/verdicts.test.ts › refused: carries the server's code and is not sent again`, `device/classification.test.ts › refuses a contract failure on the first answer`.

### `queue-and-verdicts/refused-envelope-kept`

When the server refuses a write, a device MUST keep its answer whole in the queue as the write's `answer`.

**Tests:** `device/verdicts.test.ts › refused: carries the server's code and is not sent again`.

### `queue-and-verdicts/refused-read-again`

When the server refuses a write to an item or an edge, a device MUST hold what a fresh read of that item or edge returns once the refusal is recorded, where the copy's slice or a pin takes it, with the writes still waiting laid over it.

**Reason:** a refused write produces no event, so a copy that kept the edit would answer a change that never happened on every later read.

**Tests:** `device/verdicts.test.ts › refused: preserves the local item until a fresh read succeeds at the next drain`, `device/queue.test.ts › keeps a waiting write through the reconcile of a refused one`.

### `queue-and-verdicts/refused-read-fails`

If the read after a refusal meets an environmental failure, then a device MUST keep the item as the copy showed it and the refusal as recorded.

**Reason:** the refusal is recorded before the read, so a read that fails never sends the write again, and the copy changes only on a read the server answered (`device/read-back-keeps-verdict`).

**Tests:** `device/verdicts.test.ts › refused: preserves the local item until a fresh read succeeds at the next drain`, `› refused: keeps the copy's state after a transition refused state_conflict until a read-back succeeds`, `› refused: shows a transition out of the bin as it was asked until a read-back succeeds, and then the archived item the server holds, older than the copy's`.

### `queue-and-verdicts/refused-item-absent`

When the read after a refusal is answered `403` or `400 invalid_id`, or `404` for an edge or for an item the server's bin does not answer either, a device MUST let go of the item or edge, where nothing wrote it in the copy while the read was out and `device/read-back-missing-kept` does not keep it.

**Reason:** the server holds no such item, as a create the server refused leaves it. An item the bin answers is held (`device/read-back-trashed-held`), and one the server gave the copy is kept until the stream says why it is gone (`device/read-back-missing-kept`).

**Tests:** `device/verdicts.test.ts › refused: takes a read-back answered 400 invalid_id as the server holding no such item`, `› refused: lets the item go where the read-back is answered %s`, `device/bin-live.test.ts › keeps an item neither a read by id nor the bin holds after its refused edit until the stream shows its purge`.

### `queue-and-verdicts/absent-read-keeps-written`

When a read after an answer or a refusal finds no item or edge, and something wrote that item or edge in the copy while the read was out, a device MUST keep the item or edge as it was written.

**Reason:** what was written while the read was out is later than the read, so letting it go would take the copy back under a change already applied.

**Tests:** `device/binding-queue.test.ts › keeps an item something wrote in the copy while the read after an answer was out and found no item`.

### `queue-and-verdicts/refusal-parts`

When a device reports a refusal, whether the server refused a write or blocked it `credential_refused` with an answer, a device MUST read into it the server's `code` and `message`, each entry of `details.errors` naming a `path` with its `message`, and the missing grant in `details.grant` as a `kind`, a `name` and a `level`.

**Reason:** read once, by the device, so every app does not decode the server's text its own way to say which property was wrong.

**Tests:** `device/verdicts.test.ts › refused: reads the server's code, message, fields and missing grant into the refusal`, `device/grant-recovery.test.ts › keeps an edit blocked for $kind $level until its grant returns`.

### `queue-and-verdicts/refusal-in-bin`

When the server's refusal of a write carries `details.trashed` true, a device MUST report the refusal with `trashed` true.

**Reason:** an app can then offer to restore the item with the edit, which a `404` naming no bin cannot offer.

**Tests:** `device/verdicts.test.ts › refused: says when the item a write named is in the bin`, `device/versioned-deletes-live.test.ts › keeps the text and binned-item reason of an edit refused after another delete`.

### `queue-and-verdicts/refusal-same-in-queue`

A device MUST report a refusal in the queue as the drain reported it.

**Tests:** `device/verdicts.test.ts › refused: reads the server's code, message, fields and missing grant into the refusal`.

### `queue-and-verdicts/refusal-part-absent`

When the server's envelope does not carry a part of a refusal that `queue-and-verdicts/refusal-parts` names, or carries it in another shape, a device MUST report that part as absent.

**Reason:** an app reads a part it is given, and never one guessed from a shape the contract does not name.

**Tests:** `device/verdicts.test.ts › refused: reads the server's code, message, fields and missing grant into the refusal`, `device/grant-recovery.test.ts › keeps a permanent fence terminal when its details are %j`.

### `queue-and-verdicts/refusal-parked`

When a device blocks a write `credential_refused` because the server answered another request `401`, a device MUST report no refusal of that write, whatever the server answered an earlier send of it.

**Reason:** the server has said nothing of the write under the credential it now refuses. An app that read the earlier refusal would send the person to grant or claim something when a sign-in is all the write waits for.

**Tests:** `device/classification.test.ts › reports no refusal of a write a refused credential parks, though the server refused it for its source before`.

### `queue-and-verdicts/refusal-drain-made`

When a drain refuses a write without sending it, a device MUST report the refusal with its reason and with no code, message, fields, bin or grant.

**Reason:** the server said nothing about the write, so only the drain's reason is known.

**Tests:** `device/verdicts.test.ts › refuses the writes that were waiting on a create the server refused`.

### `queue-and-verdicts/blocked-reasons-closed`

A device MUST give a `blocked` write exactly one of the nine reasons `credential_refused`, `key_spent`, `ancestor_unavailable`, `conflict_unresolved`, `awaiting_dependency`, `failing_alone`, `instance_changed`, `record_unread` and `server_restored`, and no other.

**Reason:** `failing_alone` names a write that keeps meeting an environmental failure while others are taken (`queue-and-verdicts/stuck-write-set-aside`). `instance_changed` names a write made against an instance other than the one the copy is now built from (`device/queue-other-instance-held`). `record_unread` names a write without a record that decides how it is sent, whether carried from a damaged store (`device/set-aside-record-unread`) or kept after a restore (`device/restored-record-unread`). `server_restored` names a write the device queued to put back what it held that a server restored to an earlier point no longer holds (`device/restored-kept-blocked`). `awaiting_dependency` is kept so the queue says why a drain held a write (`queue-and-verdicts/held-reason`), though nothing outside the queue stops such a write: a binding shows it as waiting (`queue-and-verdicts/binding-shows-waiting`), and no caller releases it (`queue-and-verdicts/release-reason-held`, `queue-and-verdicts/release-held-by-id`).

**Tests:** `device/classification.test.ts › reports one of the nine blocked reasons and no other`.

### `queue-and-verdicts/blocked-not-counted`

When a write is blocked, a device MUST count no refusal against it.

**Reason:** a block is not a failure: counted, a write would die waiting for a person.

**Tests:** `device/verdicts.test.ts › blocked: is passed over by a drain and reported with its reason`, `device/classification.test.ts › blocks the whole queue on a refused credential, and stops the drain`, `› blocks a spent key on the first refusal rather than spending the ceiling`, `device/stuck-write.test.ts › sets the write aside as failing_alone only five minutes on, once the server takes the write behind it and it fails again`.

### `queue-and-verdicts/blocked-passed-over`

While a write is blocked `key_spent`, `ancestor_unavailable`, `conflict_unresolved`, `failing_alone`, `instance_changed`, `record_unread` or `server_restored`, a device MUST NOT send it in a drain.

**Reason:** each clears only when a caller releases or withdraws the write. The first three are refused the same way however often they are sent. A write blocked `instance_changed` goes to the instance now at the address only when a person sends it there, one blocked `record_unread` goes without the record that decides how it is sent only when a person sends it, and one blocked `server_restored` puts back on a restored server what it lost only when a person chooses to. A write blocked `failing_alone` is sent again only when a person has looked at it: taken back by the drain, it would cost every later drain its test and its second send again (`queue-and-verdicts/stuck-write-suspect`).

**Tests:** `device/verdicts.test.ts › blocked: is passed over by a drain and reported with its reason`, `device/classification.test.ts › sends nothing in a later drain for a write blocked conflict_unresolved or key_spent`, `device/stuck-write.test.ts › does not take a write set aside back at the start of a drain`, `device/queue.test.ts › holds the writes queued against another instance once hydrated from the one now there, sending none until released`, `device/damaged-store.test.ts › holds a carried write whose record of how it is sent does not read, until a person releases or withdraws it`.

### `queue-and-verdicts/blocked-retried-itself`

When a drain starts, a device MUST take every write blocked `credential_refused` or `awaiting_dependency` back to no verdict, so the drain sends it again where nothing else holds it.

**Reason:** each clears without a release, once the credential is replaced, the grant or the claim restored, or the write waited for answered.

**Tests:** `device/queue.test.ts › holds an edit behind one the server failed to answer, even one queued while that was blocked`, `device/grant-recovery.test.ts › keeps an edit blocked for $kind $level until its grant returns`, `device/classification.test.ts › blocks a create naming a source its key does not claim, and sends it once the key does`.

### `queue-and-verdicts/blocked-keeps-item`

When a write is blocked, a device MUST keep it laid over the item or edge it names, without reading that item or edge again, except effects superseded under `queue-and-verdicts/blocked-covered-effects` or `queue-and-verdicts/undone-bin-covered`.

**Tests:** `device/classification.test.ts › withdraws a write blocked ancestor_unavailable or conflict_unresolved, and puts the item back as the server holds it`.

### `queue-and-verdicts/refusal-ceiling-dead`

When a fifth refusal is counted against a write, a device MUST give it the verdict `dead`.

**Reason:** the ceiling is a number this contract fixes, not configuration.

**Tests:** `device/classification.test.ts › reaches the ceiling on the fifth refusal`, `device/verdicts.test.ts › dead: is terminal once the ceiling is reached`.

### `queue-and-verdicts/dead-not-resent`

While a write is `dead`, a device MUST NOT send it in a drain.

**Tests:** `device/verdicts.test.ts › dead: is terminal once the ceiling is reached`, `device/classification.test.ts › reaches the ceiling on the fifth refusal`.

### `queue-and-verdicts/dead-no-reason`

A device MUST report a `dead` write with no reason.

**Tests:** `device/classification.test.ts › releases by reason the writes blocked for it, and never a dead one`, `› reports a write the store failed to record at the ceiling dead, with no reason`.

### `queue-and-verdicts/count-refusals-only`

A device MUST count against a write only the failures `queue-and-verdicts/counted-failures`, `queue-and-verdicts/in-flight-counted` and `queue-and-verdicts/store-failure-counted` name, never an attempt that met an environmental failure.

**Reason:** a device that could not ask has not been refused, so a week offline does not exhaust the ceiling.

**Tests:** `device/classification.test.ts › counts refusals rather than attempts, so a long outage does not exhaust the ceiling`, `› retries an environmental failure past the ceiling without counting it`.

## Which failures retry

The split is the whole of the classification, and it is closed. A device that retries the wrong class either loops on a refusal it will always get or strands a good write behind a network that came back.

### `queue-and-verdicts/environmental-uncounted`

When a write meets a dropped connection, a read that timed out, a `5xx`, a `408`, a `425` or a `429`, a device MUST leave it unanswered and uncounted for the next drain.

**Reason:** each is a statement about the environment rather than about the write, and clears without anybody doing anything; counted, it would strand a valid write behind an outage and then need a person to release it.

**Tests:** `device/classification.test.ts › retries an environmental failure past the ceiling without counting it`, `› retries a 5xx and a 429 without counting them`, `› retries a %i without counting it`, `› retries a write the server never answers, without counting it`, `› ends the pass at the first write the server cannot take, leaving the rest untried and uncounted`.

### `queue-and-verdicts/unnamed-refusal-environmental`

When the server's answer to a write is not a success and names no contract, whatever its status, a device MUST take it as an environmental failure, a `401` among them.

**Reason:** a refusal naming no contract comes from something in front of the server, a proxy, a tunnel or an access gateway, and says nothing of the write or the key (`device/unnamed-environmental` and `device/unnamed-not-server-word`). Refused on its word, a write the server never saw would end for good; counted, a proxy restarting under a watch that drains each second would make every queued write `dead` within seconds.

**Tests:** `device/contract.test.ts › takes a refusal that names no contract as the network's, ending the pass uncounted`.

### `queue-and-verdicts/unnamed-refusal-said`

When a drain ends at an answer naming no contract, a device MUST say in `unavailable` that the answer named no contract.

**Reason:** a refusal repeating so while the server otherwise answers is one losing the contract header on the way.

**Tests:** `device/contract.test.ts › takes a refusal that names no contract as the network's, ending the pass uncounted`.

### `queue-and-verdicts/environmental-ends-pass`

When a write meets an environmental failure, a device MUST send no write after it in that drain, except a write that tests it as a suspect (`queue-and-verdicts/stuck-write-tested`) and the writes after it once it is set aside (`queue-and-verdicts/stuck-write-carries-on`).

**Reason:** gone on to the next write, a drain against a server that cannot be reached would wait out a connection timeout for every write in the queue, and a server that asked for a wait would be asked again at once by every write behind the one it answered.

**Tests:** `device/classification.test.ts › ends the pass at the first write the server cannot take, leaving the rest untried and uncounted`, `device/contract.test.ts › takes a refusal that names no contract as the network's, ending the pass uncounted`, `device/stuck-write.test.ts › sets nothing aside in an outage that fails every write, however long it lasts`.

### `queue-and-verdicts/read-failure-ends-pass`

When a read a drain makes after an answer, or the lookup of a create's natural key, meets an environmental failure, a device MUST send no write after it in that drain.

**Reason:** the read a refusal is reconciled against, made again from an earlier drain or made in this one, the read of the item a create landed on, and the lookup a create waits on (`queue-and-verdicts/keyed-create-lookup`), are asked of the same server as the writes.

**Tests:** `device/classification.test.ts › ends the pass at a read the server cannot answer, sending nothing after it`, `device/queue.test.ts › holds a create whose natural key the server cannot look up now, and sends it once a lookup answers`.

### `queue-and-verdicts/streak-counted`

When a write meets an environmental failure in a drain, a device MUST add one to the number of drains in a row in which that write met one, its environmental streak, and record the time of the first failure of the run, unless the answer is a `429`, the failure came before the write was answered, or the failure is the answer to a suspect sent again after its test (`queue-and-verdicts/stuck-write-set-aside`).

**Reason:** an environmental failure says nothing of one write, and a write a gateway refuses in particular words looks the same as a server that is down. Only a write that meets one drain after drain, over minutes, while others are tried, can be told from an outage, and the streak and the time its run began are how long. It counts for a write sent to test a suspect as for any write (`queue-and-verdicts/stuck-write-tested`), so that each stuck write reaches the streak as the test passes through the queue. A `429` asks every request for a wait rather than naming the write, so it adds nothing. A failure of the credential's renewal, a full disk or a read of the device's own files came before the write was answered, so it says nothing of the write. The run is timed by the device's own clock, so a clock set back only delays the time the run is long enough (`queue-and-verdicts/streak-run-restarts`).

**Tests:** `device/stuck-write.test.ts › sets the write aside as failing_alone only five minutes on, once the server takes the write behind it and it fails again`, `› sets nothing aside while a server fails every write for a few drains and then recovers`, `› sets nothing aside while the server limits requests, and sends nothing behind the write`, `› shows a 429 as the last answer a write met, without adding to its streak, and a failure after it in its place`, `› sets the write aside only when the write sent to test it was not itself met by a failure`, `› sets nothing aside for a gateway that flaps for two minutes, however many drains it fails`, `› sends at most two requests a drain, and sets nothing aside, in an outage that fails ten queued writes`.

### `queue-and-verdicts/streak-run-restarts`

When a write meets an environmental failure that is counted and the write's previous environmental failure was more than 15 minutes before it, or is later than the device's clock now reads, a device MUST set the write's environmental streak to one and record this failure as the first of a new run.

**Reason:** a failure from long ago says nothing of the one now. A write that failed once and then went unsent for an hour, because the device was offline or the app closed, would otherwise stand at a streak of one when a gateway flaps for a few seconds, and be set aside on the strength of two drains seconds apart. A previous failure later than the clock reads came from a clock set forward and corrected, and would hold the run's start ahead of the clock until the clock caught up. The run begins again at the first failure after the correction, so the delay is bounded: a suspect is reached on the usual terms (`queue-and-verdicts/stuck-write-suspect`). The cost is that a device that drains less often than every 15 minutes never sets a write aside, since no streak of its writes passes one.

**Tests:** `device/stuck-write.test.ts › starts the run again for a failure more than fifteen minutes after the last, so a write that failed once and went unsent for an hour is not set aside`, `› sets the write aside when no gap between its failures is more than fifteen minutes, though it never met three in five minutes`, `› starts the run again at the first failure more than fifteen minutes after the last, however often it happens`, `› starts the run again when the first failure was met with the clock far ahead, so a suspect is reached within the usual five minutes`, `› keeps the test moving through the queue when the clock is set back`.

### `queue-and-verdicts/streak-cleared`

When a write is answered in a way that is not an environmental failure and not a `409 idempotency_key_in_flight` that counts nothing (`queue-and-verdicts/in-flight-counted`), or is released, a device MUST clear its environmental streak and the times of the first and the latest failure of its run.

**Reason:** the streak counts drains in a row, so a drain in which the write was answered ends the run.

**Tests:** `device/stuck-write.test.ts › sets nothing aside while a server fails every write for a few drains and then recovers`, `› sends a write set aside again when it is released, under the streak counted afresh`, `› sets nothing aside when the outage ends between the suspect and the write sent to test it`.

### `queue-and-verdicts/stuck-write-suspect`

When a drain sends a write, other than to test a suspect, and the write meets an environmental failure other than a `429` that brings its environmental streak to three or more, the first failure of the run being five minutes or more before this one, a device MUST make it a suspect for the rest of that drain.

**Reason:** a gateway that refuses one write in the words of an outage would otherwise end every pass at that write for good, and hold back every write behind it. A write that has met the failure in three drains in a row is the one to ask about, and not before the run has lasted five minutes: a gateway restarting or flapping is over by then, and drains made close together, as an app makes them, can bring a streak to three in seconds. The failures of the run are no more than 15 minutes apart (`queue-and-verdicts/streak-run-restarts`), so a device that drains less often than that never makes a write a suspect, and a write is never set aside on failures that are hours apart. A suspect is not yet set aside: only the answer to another write, and the suspect failing again, shows that the failure is the suspect's alone (`queue-and-verdicts/stuck-write-set-aside`).

**Tests:** `device/stuck-write.test.ts › sets the write aside as failing_alone only five minutes on, once the server takes the write behind it and it fails again`, `› sets nothing aside while a server fails every write for a few drains and then recovers`, `› sets nothing aside for a gateway that flaps for two minutes, however many drains it fails`, `› sends at most two requests a drain, and sets nothing aside, in an outage that fails ten queued writes`, `device/contract.test.ts › takes a refusal that names no contract as the network's, ending the pass uncounted`.

### `queue-and-verdicts/stuck-write-tested`

While a drain holds a suspect, a device MUST send, before any other write, the ready write after the suspect that does not depend on the suspect, directly or through another write, and was sent least recently, counting a write never sent as the least recent and, among writes never sent, taking the earlier in the queue.

**Reason:** a write that does not depend on the suspect is one the server's answer can tell apart: if the server takes or refuses it, the server can be reached. A write that waits on the suspect could not be sent without it. One write tests the suspect, so an outage costs a drain the suspect and that write, and no more. The streak does not choose the test: after an outage every queued write can stand at three or more, and a test that skipped them would leave a stuck write at the head with none. The order is the order of the sends the device has made, kept in the store, and not the time of a send, so a clock moved does not change it. The write sent least recently takes its turn, so the test passes through the queue, and a good write behind any number of stuck ones is the test within as many drains as there are writes ahead of it to try.

**Tests:** `device/stuck-write.test.ts › sets the write aside as failing_alone only five minutes on, once the server takes the write behind it and it fails again`, `› never depends on that write, so the writes waiting on an upload stay waiting`, `› never sends a write that waits on the second stuck upload to test it, and holds it once the second upload is set aside`, `› sets the first of 4 stuck uploads aside in the 7th drain, when the note behind them lands`, `› takes the note behind one stuck upload, and sets the upload aside, though the note has met the failure three times`, `› takes the note behind four stuck uploads within four drains, and sets the first aside`, `› keeps the test moving through the queue when the clock is set back`, `› sends at most two requests a drain, and sets nothing aside, in an outage that fails ten queued writes`, `› ends the pass at a write sent to test them that the server limits, adding nothing to its streak`.

### `queue-and-verdicts/stuck-write-test-unsent`

If the write chosen to test a suspect is not sent, because the device holds no bytes it can open for it, then a device MUST choose the next write by `queue-and-verdicts/stuck-write-tested`.

**Reason:** a write that never reached the server tells nothing of it, and one that is stuck for another reason must not hold the test for good. Once a request to test has been made, the server's answer to it decides, and no second write is sent to test the same suspect: it would make an outage cost a drain more than the suspect and one write.

**Tests:** `device/stuck-write.test.ts › goes on to the next write when the one chosen to test has no bytes to send, and sends one test to the server`.

### `queue-and-verdicts/stuck-write-test-unmade`

If the write sent to test a suspect meets a failure that is neither an answer nor an environmental failure, because its request cannot be made or its bytes cannot be read once it was chosen, then a device MUST count a refusal against that write as `queue-and-verdicts/counted-failures` says, end the pass, and leave the suspect with no verdict.

**Reason:** the test never reached the server, so it shows nothing of the server, and a second write sent to test the same suspect would make an outage cost a drain more than the suspect and one write (`queue-and-verdicts/stuck-write-test-unsent`). The write that could not be made is counted so that it reaches the ceiling and stops being chosen, but the pass does not go on behind it as it does for any other counted write (`queue-and-verdicts/counted-goes-on`), and the suspect keeps the streak and last answer its failure gave it.

**Tests:** `device/stuck-write.test.ts › ends the pass with nothing set aside, and sends no other write to test the same suspect`.

### `queue-and-verdicts/stuck-write-resent`

When a write sent to test a suspect has an answer that is not an environmental failure, including a refusal, a device MUST send the suspect once more in that drain.

**Reason:** a server that has answered a write that does not depend on the suspect can be reached. The server may also have mended itself since the suspect failed, as when an outage ends between the two sends, and a write set aside on the strength of the earlier failure would be kept from a server that would now take it.

**Tests:** `device/stuck-write.test.ts › sets the write aside as failing_alone only five minutes on, once the server takes the write behind it and it fails again`, `› sets nothing aside when the outage ends between the suspect and the write sent to test it`, `› sets nothing aside for a single failure in a drain where an earlier write was answered`.

### `queue-and-verdicts/stuck-write-set-aside`

When a suspect sent again after its test meets an environmental failure other than a `429`, a device MUST give the suspect the verdict `blocked` with the reason `failing_alone`.

**Reason:** the server is reachable and answers a write that does not depend on the suspect, and the suspect meets the failure in the same drain once more, so what fails is the suspect alone. Left queued it would be sent first in every drain and end it. This send adds nothing to the streak, which the first failure of the drain counted. A `429`, or a failure that came before the write was answered, says nothing of the write: the pass ends with the suspect left queued, showing that answer as its last.

**Tests:** `device/stuck-write.test.ts › sets the write aside as failing_alone only five minutes on, once the server takes the write behind it and it fails again`, `› sets aside a create the server answers with a 500 it names its contract for`, `› shows a write whose connection dies every time as having had no answer`, `› sets the first of 2 stuck uploads aside in the 5th drain, when the note behind them lands`, `› sets nothing aside when the server limits requests as the suspect is sent again, and shows that as its last answer`.

### `queue-and-verdicts/stuck-write-resend-answered`

When a suspect sent again after its test has an answer that is not an environmental failure, a device MUST settle the suspect as that answer says, as it would any write, and not as `failing_alone`.

**Reason:** the server took the write or refused it by name, so the write was never failing alone, and the streak is cleared (`queue-and-verdicts/streak-cleared`).

**Tests:** `device/stuck-write.test.ts › sets nothing aside when the outage ends between the suspect and the write sent to test it`, `› sets nothing aside for a single failure in a drain where an earlier write was answered`.

### `queue-and-verdicts/stuck-write-carries-on`

When a suspect is given the verdict `failing_alone`, a device MUST go on with the drain in queue order from the suspect, sending each ready write the drain has not sent.

**Reason:** the server has been shown to take writes, so the writes ahead of the test in the queue that the drain has not sent are sent in the order they were queued, and the drain does not leave them for a later one.

**Tests:** `device/stuck-write.test.ts › sets the write aside as failing_alone only five minutes on, once the server takes the write behind it and it fails again`, `› sets the first of 3 stuck uploads aside in the 6th drain, when the note behind them lands`, `› never sends a write that waits on the second stuck upload to test it, and holds it once the second upload is set aside`.

### `queue-and-verdicts/stuck-write-short-streak`

If a drain sends a write that meets an environmental failure other than a `429` and the write does not become a suspect, because its streak is below three or its run began less than five minutes ago, then a device MUST end the pass and leave the write with no verdict, whether or not another write has had an answer in that drain.

**Reason:** a failure met in fewer than three drains in a row, or over less than five minutes, is not shown to be the write's own, and a server that failed one write once cannot be told from one that is stuck. The write stays queued with its streak counted, and is set aside in a later drain (`queue-and-verdicts/stuck-write-suspect`) once it has met the failure in three over five minutes.

**Tests:** `device/stuck-write.test.ts › sets the first of 2 stuck uploads aside in the 5th drain, when the note behind them lands`, `› sets nothing aside for a gateway that flaps for two minutes, however many drains it fails`, `› sets nothing aside for a single failure in a drain where an earlier write was answered`, `› leaves the uploads behind the first queued, two requests a drain, and sets one more aside for each note that lands behind them`.

### `queue-and-verdicts/stuck-write-sent-only`

A device MUST NOT give a write the reason `failing_alone` in a drain unless that drain sent it, and it met an environmental failure before its test and again after it, in that drain, other than an upload whose held bytes cannot be opened (`queue-and-verdicts/stuck-upload-unopened`).

**Reason:** a write the drain did not send was not shown to fail. Set aside unsent, a write the server would take, such as one that failed only while the server was down, would be kept from it until a person released it. When a drain cannot open an upload's held bytes, it cannot test that upload by sending it. The repeated local failure instead supplies the evidence to set it aside.

**Tests:** `device/stuck-write.test.ts › sets the write aside only when the write sent to test it was not itself met by a failure`, `› sends two requests a drain in an outage once every queued write has met the failure in three drains, and still sets nothing aside`, `› sets the first of 6 stuck uploads aside in the 9th drain, when the note behind them lands`.

### `queue-and-verdicts/stuck-write-test-failed`

If a write sent to test a suspect meets an environmental failure, including a `429`, then a device MUST end the pass and leave the suspect with no verdict.

**Reason:** the failure may be an outage or a gateway failing, which the streak was counted to rule out, and no answer to a write that does not depend on the suspect has shown it is not. The write that tested has its streak counted as any write has (`queue-and-verdicts/streak-counted`), and is not made a suspect. The suspect keeps the streak and last answer its failure gave it, and a stop of the drain while the test is in flight loses neither.

**Tests:** `device/stuck-write.test.ts › sets the write aside only when the write sent to test it was not itself met by a failure`, `› ends the pass at a write sent to test them that the server limits, adding nothing to its streak`, `› keeps the streak of a suspect when the drain is stopped while the write sent to test it is in flight`, `› sends at most two requests a drain, and sets nothing aside, in an outage that fails ten queued writes`.

### `queue-and-verdicts/stuck-write-test-refused`

If the write sent to test a suspect is answered with a refused credential, then a device MUST park the queue as it does for any refused credential, and leave the suspect's environmental streak as its failure in that drain made it.

**Reason:** a credential refused is a fact about the credential and not about any write, so the suspect is parked with the rest and judged again once it is replaced. The refusal adds nothing to the suspect's run, which stands as it was when the suspect failed.

**Tests:** `device/stuck-write.test.ts › parks the queue on a refused credential the test meets, and sets nothing aside`.

### `queue-and-verdicts/stuck-write-alone`

If a drain holds a suspect and no write after it is both ready and independent of the suspect, depending on it neither directly nor through another write, then a device MUST end the pass and leave the suspect with no verdict.

**Reason:** nothing can show the failure is the suspect's own. The suspect stays queued with its streak counted, and a write queued later is the test.

**Tests:** `device/stuck-write.test.ts › leaves the write queued, and the pass ending as before, where no other write could go`, `› leaves the uploads behind the first queued, two requests a drain, and sets one more aside for each note that lands behind them`, `› never sends a write that waits on the second stuck upload to test it, and holds it once the second upload is set aside`.

### `queue-and-verdicts/stuck-upload-unopened`

If the bytes an upload holds fail to open, for a reason other than that they are no longer held, in three drains in a row for the same reason, the first five minutes ago, then a device MUST give the upload the verdict `blocked` with the reason `failing_alone`.

**Reason:** a file locked for a moment opens in a later drain, so no one drain's failure is counted against the write. A cause that stays, such as a permission, would otherwise leave the upload with no verdict at every drain, with nothing a person can do to the queue but wait. No other write is sent to test it, because no answer from the server is involved. Set aside, the upload is withdrawn (`queue-and-verdicts/withdraw-takes-out`) or, once the cause is fixed, released.

**Tests:** `device/queue.test.ts › sets an upload aside as failing_alone when its held bytes fail to open alike in three drains over five minutes, and withdraws it`.

### `queue-and-verdicts/stuck-upload-unopened-shows`

When a device gives an upload the verdict `blocked` with the reason `failing_alone` because its bytes failed to open, a device MUST report in the queue, as the write's last failure, no status and the text naming the bytes and the cause.

**Reason:** the cause is one a person can usually fix, and the queue is where they look.

**Tests:** `device/queue.test.ts › sets an upload aside as failing_alone when its held bytes fail to open alike in three drains over five minutes, and withdraws it`.

### `queue-and-verdicts/failing-alone-holds-dependants`

While a write is blocked `failing_alone`, a device MUST keep each write that depends on it `blocked` with the reason `awaiting_dependency`.

**Reason:** a write that depends on it cannot be sent without it, so it is held and not refused: a person who releases the write takes the rest with it.

**Tests:** `device/stuck-write.test.ts › never depends on that write, so the writes waiting on an upload stay waiting`.

### `queue-and-verdicts/failing-alone-withdraw-dependants`

When a caller withdraws a write blocked `failing_alone`, a device MUST refuse without sending each write that waits for it, one sent before included, with the reason `the <kind> it waits for was withdrawn`.

**Reason:** the write the others wait for is gone, so they could never be sent. A write sent before waits on an upload only once the device sends that upload again (`queue-and-verdicts/upload-again-bytes-absent`, `queue-and-verdicts/upload-sent-as-writer`), and without the upload no drain can send it again. Its content stays in the queue until it is discarded.

**Tests:** `device/stuck-write.test.ts › never depends on that write, so the writes waiting on an upload stay waiting`, `› refuses the file sent before when its bytes sent again are set aside and withdrawn, and sends nothing for it after`.

### `queue-and-verdicts/queue-shows-last-failure`

When a write has met an environmental failure, a `429` included, and no other outcome since, a device MUST report in the queue the HTTP status of that answer, or no status where there was no answer, with the start of the answer's body when the body is text, at most 200 characters on one line.

**Reason:** a person finds why a write was set aside, and which gateway refused it, without a log. A body that is not text, or has control characters, is kept as no text, and a long page is cut so a queue stays readable. A `429` is shown though it adds nothing to the streak, so that a write waiting on a limit says so. A failure that came before the write was answered, such as a credential that could not be renewed, is not the write's, and leaves what the queue showed as it was.

**Tests:** `device/stuck-write.test.ts › shows what a write set aside last met, bounded, in the queue`, `› keeps only the start of a long body, and nothing of one made of control characters`, `› shows a write whose connection dies every time as having had no answer`, `› shows a 429 as the last answer a write met, without adding to its streak, and a failure after it in its place`, `› sets nothing aside while the server limits requests, and sends nothing behind the write`.

### `queue-and-verdicts/counted-failures`

When a write is answered `2xx` with a body the device cannot read as its operation's answer, or its request cannot be made, a device MUST count one refusal against it and leave it with no verdict until the ceiling.

**Reason:** each is a failure a further attempt might clear and nothing clears on its own, and this is the class the ceiling exists for: without it `dead` is a verdict nothing reaches.

**Tests:** `device/classification.test.ts › retries an answer it cannot read, and counts it`, `› counts a write whose answer the copy cannot take, and goes on to the next`, `› counts a write whose request cannot be made, and makes it dead at the ceiling`.

### `queue-and-verdicts/in-flight-counted`

When the server answers a write `409 idempotency_key_in_flight`, a device MUST leave the write unblocked and uncounted until the server's claim on its key could have lapsed, measured from the latest send of that key whose answer was lost where there is one and otherwise from the first send answered so since the write's last answer of any other kind, and count a refusal against it with each such answer after that.

**Reason:** the status alone does not decide: this `409` is neither of the two that block, and the server finishing with the key clears it. The device gets its answer at once, so five drains in a few seconds are one claim answering five times, and counting each would make a write the server is about to finish `dead`. The claim lasts 60 seconds (`marfa_rules::idempotency::CLAIM_MILLIS`), and the server takes it only once it has read the whole request body, so a send can be claimed as late as the longest it stays on the wire. A device gives a write that carries an `Idempotency-Key` one deadline of 5 minutes for connecting, sending the body and waiting for the answer, and counts a timeout against that deadline as it counts any other (`queue-and-verdicts/streak-counted`). A claim a send took has therefore lapsed 6 minutes after that send. The anchor is a send, not an answer: a device notes the time of each send before the request goes out, and a send answered with nothing, because the app ended or an error that ends a drain came first, is the anchor of the next in-flight answer, since it may have taken a lapsed claim over. A send answered with anything else is no anchor, because a proxy can answer `503` before the server has claimed the key: the answer ends the anchor, and the first send answered in flight after it begins the next. An in-flight answer never moves the anchor, so a key that stays held counts with every answer once the anchor has lapsed and the write reaches the ceiling instead of retrying for good. A fresh key, a release, a verdict and a write sent back unsent end the anchor, and a write batched under another's key takes the anchor of that key. An anchor ahead of the device's clock, which a clock set back leaves, stays where it is: the write is counted no earlier than 6 minutes after the send in real time, and the clock passes it. An in-flight answer that counts nothing leaves the environmental streak as it was, so a write that times out and is held in flight in turn still reaches the streak that sets it aside (`queue-and-verdicts/stuck-write-set-aside`).

**Tests:** `device/classification.test.ts › leaves a write whose key the server reports in flight waiting while the claim can stand, counting nothing`, `› counts a key the server still reports in flight once the claim has lapsed, and marks the write dead at the ceiling`, `› begins the count of a key held in flight again after a send that met another answer, which may have taken the claim over`, `› measures the claim of a key held in flight from the first in-flight answer after a send that met another answer, not from that send`, `› measures the claim of a key held in flight from the send whose answer was lost, not from the answer before it`.

### `queue-and-verdicts/counted-goes-on`

When a drain counts a refusal against a write, other than one sent to test a suspect (`queue-and-verdicts/stuck-write-test-unmade`), a device MUST go on to the writes behind it in the same drain.

**Reason:** ended there, the write would be retried uncounted for good, and every write behind it would wait on it.

**Tests:** `device/classification.test.ts › counts a write whose answer the copy cannot take, and goes on to the next`, `› counts a write whose answer the store failed to record, and goes on to the next`.

### `queue-and-verdicts/store-failure-counted`

If the store fails, other than by filling or by another program's writes, as a device takes the answer to a write that has no verdict, then a device MUST count a refusal against the write and leave it with no verdict until the ceiling.

**Reason:** a further attempt may clear it and nothing clears it on its own; ended there instead, the write would be retried uncounted for good, and every write behind it would wait on it.

**Tests:** `device/classification.test.ts › counts a write whose answer the store failed to record, and goes on to the next`.

### `queue-and-verdicts/store-full-ends-drain`

If the store is full as a device takes the answer to a write, before the write has a verdict, then a device MUST end the drain `storage_full`, leaving the write with no verdict and no refusal counted.

**Reason:** a full store says nothing of the write and clears once there is room, when the write goes again under its key.

**Tests:** `device/classification.test.ts › ends the drain storage_full when the store fills as it takes an answer, counting nothing`.

### `queue-and-verdicts/store-busy-answer-again`

If another program's commit to the store refuses a device's record of the server's answer to a write, then a device MUST make that record again from its first read.

**Reason:** the server holds the write, and only a record made from fresh reads can say so.

**Tests:** `device/store-busy-live.test.ts › records the server's answer to a write again when another program wrote to the store as the device recorded it`.

### `queue-and-verdicts/store-busy-ends-drain`

If another program's writes to the store refuse a device's record of the answer to a write at each of a bounded number of attempts, before the write has a verdict, then a device MUST end the drain `store_busy`, leaving the write with no verdict and no refusal counted.

**Reason:** contention says nothing of the write, and the next drain sends it again under its key, which the server answers as the write it already took.

**Tests:** `device/store-busy-live.test.ts › ends the drain store_busy when another program writes to the store at every attempt to record an answer, counting nothing, and accepts the write on the next drain`.

## A body over the server's request limit

The root names the largest body a server takes in one request. A server closes the connection on a larger body with the rest unread, and that close can destroy its `413` before a client still sending reads it. A link that drops, or a proxy or server that restarts, looks the same, so a write that meets the close is an environmental failure like any other, and a device holds a write over the limit itself rather than send it.

### `queue-and-verdicts/request-limit-read`

When a device reads the root to confirm its instance, a device MUST take the description's `max_request_bytes` as the server's limit until it next reads the root.

**Reason:** a drain with work reads the root once, so a limit raised or lowered on the server is followed by the next such drain, with nothing for a person to do.

**Tests:** `device/pages.test.ts › follows the limit the root names at each drain, raised or lowered`, `cli/request-size.test.ts › lets a held file go once the server takes it, with no edit`.

### `queue-and-verdicts/drain-nothing-left`

When a drain finds no write to send, no read owed after an answer, no answer to apply to the copy and no link in a body to settle, a device MUST send no request, but as `queue-and-verdicts/request-limit-refused-read` says.

**Tests:** `device/queue.test.ts › moves the copy onto the item a create landed on at the next drain, though a catch-up brought that item and nothing else waits, and asks nothing after`.

### `queue-and-verdicts/request-limit-refused-read`

When a drain finds nothing to send and a write was refused for its size since a device last read the root, a device MUST read the root.

**Reason:** a limit raised on the server would otherwise go unseen, because a refused write leaves nothing to send and a drain with nothing to send reads nothing. A root that does not answer fails no such drain, and the next one reads it.

**Tests:** `cli/request-size.test.ts › reads the root at a drain with nothing to send, after a write was refused for its size`.

### `queue-and-verdicts/request-limit-unknown`

While the root names no `max_request_bytes`, a device MUST send a write whatever its size.

**Reason:** a device claims only what it knows. What such a write meets stays what the server or the link answers.

**Tests:** `device/pages.test.ts › sends a large write to a server that names no limit`.

### `queue-and-verdicts/request-over-limit-unsent`

If the JSON body of a write never sent is larger in bytes than the server's limit, then a device MUST NOT send that write.

**Reason:** the bytes counted are the bytes sent, so escapes and multi-byte text count. A body of exactly the limit goes.

**Tests:** `device/pages.test.ts › refuses unsent a write one byte past the limit, and sends one at it`, `cli/request-size.test.ts › holds a file past the limit, sends none of it and delivers what is beside it`, `› sends a file at the limit and holds one a byte past it`.

### `queue-and-verdicts/request-over-limit-said`

When a device does not send a write under `queue-and-verdicts/request-over-limit-unsent`, a device MUST refuse it unsent with a reason naming the size of its request and the server's limit.

**Tests:** `device/pages.test.ts › refuses unsent a write one byte past the limit, and sends one at it`.

### `queue-and-verdicts/request-over-limit-numbers`

When a device refuses a write under `queue-and-verdicts/request-over-limit-said`, a device MUST give the refusal the size of the request and the server's limit as two numbers of bytes.

**Reason:** an app tells a person how much to remove from the numbers.

**Tests:** `device/binding-queue.test.ts › tells an app the size and the limit as numbers, and carries the code a refused direct write carries`.

### `queue-and-verdicts/request-over-limit-code`

When a device refuses a write under `queue-and-verdicts/request-over-limit-said`, a device MUST give the refusal the `code` `over_request_limit`, the code a write refused as it is made carries.

**Reason:** an app then handles a queued write and a direct one that the size refused in the same way. The code is the device's own, so the refusal still names no reason the server did not give (`queue-and-verdicts/request-over-limit-own-word`).

**Tests:** `device/binding-queue.test.ts › tells an app the size and the limit as numbers, and carries the code a refused direct write carries`.

### `queue-and-verdicts/request-over-limit-own-word`

When a device refuses a write under `queue-and-verdicts/request-over-limit-said`, a device MUST NOT give it the reason `request_too_large`.

**Reason:** `request_too_large` is the server's answer. This is what the device decided, and the server was not asked.

**Tests:** `device/pages.test.ts › refuses unsent a write one byte past the limit, and sends one at it`.

### `queue-and-verdicts/request-over-limit-sent`

While a write sent before has no answer, a device MUST send it again under its key whatever its size.

**Reason:** an earlier attempt may have landed under a limit since lowered, so only the server can say what became of it.

**Tests:** `device/pages.test.ts › sends again under its key a write sent before the limit fell`.

### `queue-and-verdicts/request-over-limit-page`

If the body of a create is larger in bytes than the server's limit, then a device MUST NOT send that create in a page.

**Reason:** a page has a cap of its own, so a create the server would refuse on its own door would otherwise succeed or fail by what else waits.

**Tests:** `device/pages.test.ts › keeps out of a page a create past the limit, and pages the rest`, `› sends no page where a create past the limit leaves fewer than 50`.

## Refusals that park a write

### `queue-and-verdicts/request-too-large-body-unread`

When the server answers a write `413` naming its contract and the body of the answer cannot be read, a device MUST take the answer as `413 request_too_large`.

**Reason:** the server closes the connection as it answers a body over its cap, which can cut the answer short after its status. The status was heard, so this is the server's refusal, and a failure to retry would send the same bytes to the same answer.

**Tests:** `device/pages.test.ts › takes a 413 whose body cannot be read as the refusal it is`.

### `queue-and-verdicts/credential-blocks-queue`

When the server answers a write `401` naming its contract, a device MUST block that write and every other write with no verdict `credential_refused`.

**Reason:** it is the one refusal that looks environmental and is not: it clears only when a person replaces the credential, and every queued write carries the same credential.

**Tests:** `device/classification.test.ts › blocks the whole queue on a refused credential, and stops the drain`.

### `queue-and-verdicts/credential-stops-drain`

When the server answers a write `401` naming its contract, a device MUST send no write after it in that drain.

**Reason:** the drain stops rather than spend a request on every write in a queue none of which can succeed.

**Tests:** `device/classification.test.ts › blocks the whole queue on a refused credential, and stops the drain`.

### `queue-and-verdicts/credential-stop-said`

When a refused credential parks the queue in a drain, a device MUST say so in the report's `stopped`.

**Tests:** `device/classification.test.ts › blocks the whole queue on a refused credential, and stops the drain`, `device/cli-outcomes.test.ts › keeps the complete $label drain report with exit $exit`.

### `queue-and-verdicts/grant-blocks`

When the server refuses a write `403` naming in `details.grant` a missing grant with a `kind` of `type`, `edge_type` or `extension`, a `name`, and a `level` of `read` or `write`, a device MUST block that write `credential_refused`.

**Reason:** restoring the grant lets the write land without a release, and a person sees the content waiting rather than refused.

**Tests:** `device/grant-recovery.test.ts › keeps an edit blocked for $kind $level until its grant returns`, `› keeps a grant-blocked create and its edit until the grant returns`, `device/grant-recovery-live.test.ts › sends a real %s after its key's grant is restored`.

### `queue-and-verdicts/grant-malformed-refused`

When the server refuses a write `403` naming its contract, other than as `queue-and-verdicts/unclaimed-source-blocks` says, with a `details.grant` that is missing, lacks a part, or names a `kind` or `level` outside those `queue-and-verdicts/grant-blocks` names, a device MUST refuse it.

**Reason:** a permanent fence carrying no missing grant stays shut whatever grant is restored.

**Tests:** `device/grant-recovery.test.ts › keeps a permanent fence terminal when its details are %j`.

### `queue-and-verdicts/grant-block-goes-on`

When a write is blocked for a missing grant, a device MUST go on in that drain to the writes behind it that do not wait for it.

**Tests:** `device/grant-recovery.test.ts › sends an unrelated write behind a grant-blocked one in the same drain`.

### `queue-and-verdicts/grant-block-keeps`

While a write is blocked for a missing grant, a device MUST keep its content in the queue and laid over the item the copy shows, and keep the writes waiting on it.

**Tests:** `device/grant-recovery.test.ts › keeps an edit blocked for $kind $level until its grant returns`, `› keeps a grant-blocked create and its edit until the grant returns`, `device/grant-recovery-live.test.ts › keeps a folder's edit and create and sends both when its grant returns`.

### `queue-and-verdicts/grant-retry-same-key`

When a drain sends again a write it blocked for a missing grant, a device MUST send it under the idempotency key it was refused under.

**Reason:** a refusal of a replay may follow a write that already committed, so the device neither assumes it was unwritten nor mints another key.

**Tests:** `device/grant-recovery.test.ts › keeps an edit blocked for $kind $level until its grant returns`, `› holds a later edit while an earlier receipt lacks a grant after catch-up to %s`.

### `queue-and-verdicts/key-spent-blocks`

When the server answers a write `422 idempotency_key_reused`, a device MUST block it `key_spent` on that first answer.

**Reason:** the key has been answered for another body, so it is the key that is spent, not the write; sending the same key again cannot clear it.

**Tests:** `device/classification.test.ts › blocks a spent key on the first refusal rather than spending the ceiling`.

### `queue-and-verdicts/ancestor-blocks`

When the server answers a write `409 ancestor_unavailable`, other than the edit `device/restored-release-exact` or `device/restored-release-merge` sends, a device MUST block it `ancestor_unavailable`, unless it is a create carrying a natural key whose answer names another item.

**Reason:** the server no longer holds the version the write names, so the same write is refused identically however often it is sent. A create carrying a natural key is `queue-and-verdicts/landed-refused`.

**Tests:** `device/classification.test.ts › blocks a write whose base version the server no longer holds`.

### `queue-and-verdicts/conflict-blocks`

When the server answers a write `409 version_conflict`, other than the edit `device/restored-release-exact` or `device/restored-release-merge` sends or a write `device/restored-edge-changed` or `device/restored-lifecycle-changed` keeps blocked, a device MUST block it `conflict_unresolved`, unless it is a create carrying a natural key whose answer names another item, a create `queue-and-verdicts/keyed-create-edges-again` sends again or an update queued exact (`queue-and-verdicts/exact-update-refused`).

**Reason:** the server resolves a colliding update in the same write (`versions/auto-resolved`) but for one that also moves the type (`versions/auto-type-move`) or whose link it cannot keep (`items/link-keep-both-collision`, `items/link-keep-both-required`), and refuses a delete of an item that has moved; a device cannot resolve it itself and the same request is refused the same way. A delete blocked so keeps the newer item intact.

**Tests:** `device/classification.test.ts › blocks a conflict the server declined to resolve`, `device/verdicts.test.ts › reports a conflict rather than resolving it`, `device/versioned-deletes-live.test.ts › guards a queued delete through %s`, `device/queue.test.ts › blocks a move that collides with a write it did not read, keeping it`, `device/tags-read-live.test.ts › sends a tag replace naming the tags it read, and blocks it as a conflict once another key has changed them`, `device/link-conflict-live.test.ts › keeps a queued edit of a link another writer changed, until a person withdraws it or sets the link again on the item as it now stands`.

## A renewal a drain meets

A token from a sign-in is renewed when the server answers a write `401` under it. These rules say what a drain does when that renewal fails.

### `queue-and-verdicts/renewal-environmental`

If renewing the credential after a write's `401` meets an environmental failure, then a device MUST take the write's answer as that environmental failure.

**Reason:** a token endpoint that cannot be reached for now says nothing of the write or the key, so the write waits, uncounted, for the next drain (`queue-and-verdicts/environmental-uncounted`).

**Tests:** `device/cli-outcomes.test.ts › takes a renewal the network stopped as an environmental failure, counting nothing`.

### `queue-and-verdicts/renewal-ends-drain`

If renewing the credential after a write's `401` fails other than by an environmental failure or a `401`, then a device MUST end the drain with that failure as its error.

**Reason:** the person is signed out, or the credential cannot be read or renewed, and no write behind it could go under the same credential either. A renewal refused `401` leaves the write's own `401`, which `queue-and-verdicts/credential-blocks-queue` takes.

**Tests:** `device/cli-outcomes.test.ts › ends the drain on a renewal that ends locally, keeping the answers before it and the write it met`.

### `queue-and-verdicts/renewal-keeps-answers`

When a failed renewal ends a drain, a device MUST keep the verdict of every write the drain answered before it.

**Tests:** `device/cli-outcomes.test.ts › ends the drain on a renewal that ends locally, keeping the answers before it and the write it met`.

### `queue-and-verdicts/renewal-write-untouched`

When a failed renewal ends a drain, a device MUST leave the write whose `401` started the renewal with no verdict, no refusal counted, and the body and idempotency key it had.

**Reason:** the server refused the credential, not the write, so nothing is known of the write that a verdict could say.

**Tests:** `device/cli-outcomes.test.ts › ends the drain on a renewal that ends locally, keeping the answers before it and the write it met`.

## A source the credential's key does not claim

### `queue-and-verdicts/unclaimed-source-blocks`

When the server refuses a create `403 forbidden` with `details` holding `source` alone, naming the source the create sent, a device MUST block the create `credential_refused`.

**Reason:** the refusal is the server's for a source the key does not claim (`items/source-unclaimed`); one naming more, such as the type and the list a source allow-list refuses for (`types/source-allowlist`), is refused as any other `403`.

**Tests:** `device/classification.test.ts › blocks a create naming a source its key does not claim, and sends it once the key does`.

### `queue-and-verdicts/unclaimed-blocks-others`

When a create is blocked for an unclaimed source, a device MUST block with it every create with no verdict that names the same source.

**Reason:** each carries the same credential and would be refused the same way, one request each.

**Tests:** `device/classification.test.ts › blocks a create naming a source its key does not claim, and sends it once the key does`.

### `queue-and-verdicts/unclaimed-goes-on`

When a create is blocked for an unclaimed source, a device MUST go on in that drain to the writes that do not wait for it and name no source or another.

**Tests:** `device/classification.test.ts › blocks a create naming a source its key does not claim, and sends it once the key does`.

### `queue-and-verdicts/unclaimed-keeps-item`

When a create is blocked for an unclaimed source, a device MUST keep the item the create shows and every write waiting on it.

**Reason:** refused instead, the item would be forgotten, and a claim granted afterwards would send nothing.

**Tests:** `device/classification.test.ts › blocks a create naming a source its key does not claim, and sends it once the key does`, `› keeps a create blocked for its source, and the writes queued on it before the drain`.

### `queue-and-verdicts/unclaimed-reported`

When a drain blocks a create for an unclaimed source, a device MUST name the source in the report's `unclaimed_sources`.

**Reason:** `credential_refused` alone reads as a key that no longer works.

**Tests:** `device/classification.test.ts › blocks a create naming a source its key does not claim, and sends it once the key does`.

## Releasing, withdrawing and discarding

A caller can release a write that has stopped, withdraw one that can never be sent, and discard one the server refused, and clear the writes that are done with.

### `queue-and-verdicts/release-stopped`

When a caller releases a write that is `dead`, or `blocked` for a reason other than `awaiting_dependency`, other than one it holds for the instance as it is released (`device/record-unread-instance-changed`), a device MUST take it back to no verdict so the next drain sends it.

**Reason:** a device does not judge what the server would now answer, so it releases a write blocked for any of these reasons. One the server answers as before is blocked again for the reason of that answer (`queue-and-verdicts/ancestor-blocks`, `queue-and-verdicts/conflict-blocks`).

**Tests:** `device/classification.test.ts › sends a released write again under a fresh key`, `› releases by reason the writes blocked for it, and never a dead one`, `device/stuck-write.test.ts › sends a write set aside again when it is released, under the streak counted afresh`, `› releases a write set aside by its reason`.

### `queue-and-verdicts/release-fresh-key`

When a caller releases a write other than a `write_rows` or `undo_rows` write that is `blocked` `key_spent`, `conflict_unresolved` or `ancestor_unavailable`, a device MUST give it a fresh idempotency key.

**Reason:** the server holds under the key an answer that applied none of the write: another request's, or a refusal it keeps, whatever contract version it now speaks. Sent again under that key, the write would be answered from that record, which is the answer that stopped it.

**Tests:** `device/classification.test.ts › sends a released write again under a fresh key`, `device/release-key-live.test.ts › sends a write blocked conflict_unresolved again under a fresh key once a caller releases it, so the server judges it again`.

### `queue-and-verdicts/release-keeps-key`

When a caller releases a write other than a `write_rows` or `undo_rows` write that is `dead`, or `blocked` for a reason other than `key_spent`, `conflict_unresolved` or `ancestor_unavailable`, other than a write `device/restored-release-fresh-key` sends again after a refusal, a device MUST keep the idempotency key it went under.

**Reason:** the device never read an answer that says whether the write took effect, so the server may hold it applied under that key. Under a fresh key the server would apply it a second time, and a tag or extension write, which checks what was read only when it names it, would undo a change made since. A row write keeps its batch's key (`queue-and-verdicts/rows-release-key`) and an undo its own (`queue-and-verdicts/undo-release-key`) on the same rule. A write kept after a restore whose last send was refused read that answer, and the server holds the refusal under the key, so it goes under a fresh one.

**Tests:** `device/release-key-live.test.ts › sends a set-aside write again under its key once a caller releases it, so the server answers it from its record and keeps the change made since`, `› sends a dead write again under its key once a caller releases it`, `device/classification.test.ts › releases by reason the writes blocked for it, and never a dead one`, `device/stuck-write.test.ts › sets aside a create the server answers with a 500 it names its contract for`, `device/folder-health.test.ts › keeps dead file effects current until an accepted replacement, survives clear and restart, and restores them on release`, `device/server-restored-live.test.ts › keeps an edge update blocked where another writer removed the edge, and makes the edge again on the next release`.

### `queue-and-verdicts/release-resets-count`

When a caller releases a write, a device MUST clear the refusals counted against it.

**Reason:** kept, the next counted failure of a released `dead` write would make it `dead` again at once.

**Tests:** `device/classification.test.ts › sends a released write again under a fresh key`, `› releases by reason the writes blocked for it, and never a dead one`.

### `queue-and-verdicts/release-clears-streak`

When a caller releases a write, a device MUST clear its environmental streak, the time its run began and the answer it last met.

**Reason:** kept, a released write would be set aside again by its first environmental failure, without the drains in a row, over minutes, that tell a write from an outage.

**Tests:** `device/stuck-write.test.ts › sends a write set aside again when it is released, under the streak counted afresh`.

### `queue-and-verdicts/release-by-reason`

When a caller releases by a blocked reason alone, a device MUST release every write blocked for that reason, other than one it holds for the instance as it is released (`device/record-unread-instance-changed`), and no other.

**Reason:** a reason names blocked writes only, so a release by reason never takes a `dead` write, which carries no reason and is released by its id.

**Tests:** `device/classification.test.ts › releases by reason the writes blocked for it, and never a dead one`.

### `queue-and-verdicts/release-if-blocked`

When a caller supplies a write ID and a blocked reason, a device MUST apply the release rules for that ID (`queue-and-verdicts/release-fresh-key`, `queue-and-verdicts/rows-released-whole`) only if the write is blocked for that reason in the transaction that releases it.

**Reason:** hydration can change a write's reason after an app reads the queue.

**Tests:** `device/conditional-release.test.ts › releases only the named write still blocked for the expected reason after hydration`.

### `queue-and-verdicts/release-if-blocked-no-match`

If no write with the supplied ID is blocked for the supplied reason, then a device MUST report that it released nothing, leaving the queue and working copy unchanged.

**Tests:** `device/conditional-release.test.ts › releases only the named write still blocked for the expected reason after hydration`, `› reports a missing write or a different reason even when another queued payload is unreadable`.

### `queue-and-verdicts/release-reason-held`

If a caller releases by the reason `awaiting_dependency`, then a device MUST refuse the release, releasing nothing.

**Reason:** a held write is released by the answer to the write it waits for, and by nothing a caller does (`queue-and-verdicts/held-released-same-pass`).

**Tests:** `device/classification.test.ts › releases no write held behind another, by the reason it waits under or by its id`.

### `queue-and-verdicts/release-held-by-id`

When a caller releases by its id a write `blocked` with the reason `awaiting_dependency`, a device MUST leave the write as it was and answer that it released nothing.

**Reason:** a fresh key would let a write that was sent before, and whose answer never came, go out a second time under a key the server has no record of.

**Tests:** `device/classification.test.ts › releases no write held behind another, by the reason it waits under or by its id`.

### `queue-and-verdicts/release-unsent-refused`

When a caller releases a write the drain refused without sending it, other than one refused because a write it waited for was withdrawn or discarded, a device MUST take it back to no verdict so the next drain sends it.

**Tests:** `device/waiting-projections.test.ts › sends an unsent dependent edit after release in %s order`.

### `queue-and-verdicts/release-takes-dependants`

When a caller releases a write, a device MUST release with it every write the drain refused without sending because that write was refused or dead.

**Reason:** no caller would know to release them.

**Tests:** `device/waiting-projections.test.ts › sends an unsent dependent edit after release in %s order`.

### `queue-and-verdicts/release-sent-refused`

If a caller releases a write the server refused, then a device MUST answer that nothing was released and keep the write `refused`, whatever the write depends on.

**Reason:** what separates the two refusals is whether the write was sent, which a caller cannot read in the queue, so a caller releases and is told whether it took.

**Tests:** `device/classification.test.ts › will not release a write the server itself refused, dependency or not`.

### `queue-and-verdicts/release-lays-over`

When a caller releases writes, a device MUST lay each of them back over the copy before the release returns.

**Tests:** `device/waiting-projections.test.ts › sends an unsent dependent edit after release in %s order`, `› keeps a %s edit visible after a newer server item arrives`.

### `queue-and-verdicts/release-keeps-server-row`

When a caller releases a write, a device MUST NOT take a value of the write for the server's own at the version the copy held before the write.

**Reason:** the copy shows the write over the item or edge (`queue-and-verdicts/release-lays-over`) at the version the server gave. The server's own value at that version is another, so a device that compared the write's value with it would take the server for one that was put back.

**Tests:** `device/folders-rolled-back-live.test.ts › goes on after a person releases a picture's change that Marfa had set aside, where the change %s, and the server keeps the change`.

### `queue-and-verdicts/withdraw-refused-reasons`

When a caller withdraws a write that is not `dead` and not `blocked` `key_spent`, `ancestor_unavailable`, `conflict_unresolved`, `failing_alone`, `instance_changed`, `record_unread` or `server_restored`, other than one `device/restored-kept-waits-withdrawn` takes out, a device MUST answer that it withdrew no write, changing nothing.

**Reason:** an unanswered write may yet land, a write blocked `credential_refused` or `awaiting_dependency` clears on its own or is released, and an answered write has been written.

**Tests:** `device/classification.test.ts › will not withdraw a write that may yet land or be released`, `› withdraws a dead write, and puts the item back as the server holds it`.

### `queue-and-verdicts/withdraw-names-writes`

When a caller withdraws a write, a device MUST answer the id of every write it took out of the queue.

**Reason:** a write of a batch leaves with the others (`queue-and-verdicts/rows-withdrawn-whole`), and each carries values a person typed, so a caller not told which writes went would not know which values have gone.

**Tests:** `device/classification.test.ts › withdraws a write blocked ancestor_unavailable or conflict_unresolved, and puts the item back as the server holds it`, `› withdraws a dead write, and puts the item back as the server holds it`, `device/table-writes-live.test.ts › withdraws every write of a batch set aside whole when a caller withdraws one of them`.

### `queue-and-verdicts/withdraw-unknown`

If a caller withdraws an id the queue does not hold, then a device MUST refuse it `not_found`.

**Tests:** `device/classification.test.ts › will not withdraw a write that may yet land or be released`.

### `queue-and-verdicts/withdraw-takes-out`

When a caller withdraws a write that is `dead` or blocked `key_spent`, `ancestor_unavailable`, `conflict_unresolved`, `failing_alone`, `instance_changed`, `record_unread` or `server_restored`, a device MUST take it out of the queue.

**Reason:** a write blocked `key_spent` goes again only under a fresh key (`queue-and-verdicts/release-fresh-key`), so the server would run it a second time, and an app that has already given its text back to the person needs it gone unsent. A release sends a write again on the version it already names. The server refuses a `conflict_unresolved` write the same way every time, because versions only advance, and an `ancestor_unavailable` write the same way unless the credential it is sent with has come to read the snapshot it names. Meanwhile the write stays laid over its item and the copy goes on showing what the server will never take. A write that fails alone is one a person has judged will never go, a write made against another instance is one a person has judged does not belong on this one, a write carried without its record is one a person has judged should not go without it, and a write that would put back what a restored server lost is one a person has judged should stay lost. A `dead` write has met a failure that counts five times, and where the cause stays it is `dead` again five drains after a release, so only a withdraw ends it for a person who gives up on it.

**Tests:** `device/classification.test.ts › withdraws a write blocked ancestor_unavailable or conflict_unresolved, and puts the item back as the server holds it`, `› withdraws a dead write, and puts the item back as the server holds it`, `› withdraws a dead create, which a later edit of its item waited for, and keeps that edit refused`, `device/stuck-write.test.ts › withdraws a write set aside, and sends nothing for it after`, `device/queue.test.ts › holds the writes queued against another instance once hydrated from the one now there, sending none until released`, `device/damaged-store.test.ts › holds a carried write whose record of how it is sent does not read, until a person releases or withdraws it`, `device/classification.test.ts › withdraws a write blocked key_spent without sending it, and the write behind it goes as it stands`.

### `queue-and-verdicts/withdraw-puts-back`

When a caller withdraws a write, a device MUST hold the item or edge it names as a fresh read of the server returns it, where the read finds it and the copy's slice or a pin takes it, with the writes still waiting laid over it.

**Tests:** `device/classification.test.ts › withdraws a write blocked ancestor_unavailable or conflict_unresolved, and puts the item back as the server holds it`, `› lays a write still waiting back over the item a withdraw puts back`.

### `queue-and-verdicts/withdraw-read-first`

If a withdraw cannot read the server, then a device MUST refuse the withdraw and leave the queue and the copy as they were.

**Reason:** the read comes before anything changes.

**Tests:** `device/classification.test.ts › changes nothing when it cannot read the item back`.

### `queue-and-verdicts/withdraw-refuses-held`

When a caller withdraws a create that is not a create of an item the withdraw's read finds on the server, a device MUST refuse without sending every write that has no verdict or is `blocked` and waits for it, and every such write that waits for one of those in turn, with the reason `the <kind> it waits for was withdrawn`.

**Reason:** the dependent writes cannot rely on a create the caller has withdrawn. A read that finds no item, or that the server refuses to the current credential, does not show that the create landed, so nothing waiting for it is sent.

**Tests:** `device/classification.test.ts › refuses unsent the writes held for a withdrawn create, and never releases them`, `› settles a transitive edge dependency with its item create %s`, `› refuses unsent the writes held for a create withdrawn while blocked key_spent`.

### `queue-and-verdicts/withdraw-landed-create`

When a caller withdraws a create of an item and the withdraw's read finds that item on the server, a device MUST keep unrefused every write that has no verdict or is `blocked` and waits for the create, and send each to that item in a later drain, other than a delete that `queue-and-verdicts/delete-unconfirmed-refused` refuses.

**Reason:** a create blocked `key_spent` is usually one whose first send landed, and was refused only when it was sent again naming a version (`queue-and-verdicts/resend-names-version`). The item the read finds is the one that create made, under the id the device minted for it, so the writes made to it have an item to go to. Refused, they would take back from the person edits to an item the server holds.

**Tests:** `device/classification.test.ts › sends the writes held for a create withdrawn while blocked key_spent to the item the create made, where the read finds it`.

### `queue-and-verdicts/withdraw-landed-create-keeps-copy`

When a caller withdraws a create of an item and the withdraw's read finds that item on the server, a device MUST go on holding each item and edge that a write waiting for the create makes, as that write makes it.

**Reason:** the waiting writes stay queued as they were (`queue-and-verdicts/withdraw-landed-create`) and no send of them has been read, so the server holding none of what they make says only that they have not gone yet.

**Tests:** `device/classification.test.ts › keeps an item created over a create withdrawn while blocked key_spent, where the read finds the create's item`, `› keeps an edge created from a create withdrawn while blocked key_spent, where the read finds the create's item`.

### `queue-and-verdicts/withdraw-landed-create-version`

When a caller withdraws a create of an item and the withdraw's read finds that item on the server, a device MUST send each edit of the item that was made on the create with the version `1`, unless the read finds the item past version `1`, the edit is not queued exact, and the item holds, for every property the edit changed, what the copy held when the edit was made.

**Reason:** version `1` is the version the create made, which is what the edit was made from. Sent on that version, an edit meets any change another device made since as a conflict the server resolves, never as content it overwrites unread.

**Tests:** `device/classification.test.ts › sends the writes held for a create withdrawn while blocked key_spent to the item the create made, where the read finds it`, `› sends an edit held for a create withdrawn while blocked key_spent on version 1, where the read finds the item past 1 with the property the edit changed changed`.

### `queue-and-verdicts/withdraw-landed-create-version-found`

When a caller withdraws a create of an item and the withdraw's read finds that item past version `1`, holding, for every property an edit of the item made on the create and not queued exact changed, what the copy held when the edit was made, a device MUST send that edit with the version the read found.

**Reason:** there the edit changes only what the person changed, and another writer's change since stands, as for a create a page made (`queue-and-verdicts/page-create-edit-rebased`).

**Tests:** `device/classification.test.ts › sends an edit held for a create withdrawn while blocked key_spent on the version the read finds past 1, where the item holds what the edit read`.

### `queue-and-verdicts/withdraw-landed-create-delete`

When a caller withdraws a create of an item and the withdraw's read finds that item at version `1`, a device MUST send each delete of the item that was made on the create with the version `1`.

**Reason:** the read is the first answer to this device's own create, which confirms the version the delete was made against (`queue-and-verdicts/delete-follows-answer`). Left on the version a local create carries, the delete would be refused unsent (`queue-and-verdicts/delete-unconfirmed-refused`) and the item the person deleted would stay on the server.

**Tests:** `device/classification.test.ts › sends a delete held for a create withdrawn while blocked key_spent on version 1, where the read finds the item at version 1`.

### `queue-and-verdicts/withdraw-landed-create-delete-found`

When a caller withdraws a create of an item and the withdraw's read finds that item past version `1`, holding the content a delete of the item made on the create read, a device MUST send the delete with the version the read found.

**Reason:** the item the read finds is then exactly what the person deleted. The content compared is the one `queue-and-verdicts/delete-follows-answer` compares; an item holding content the delete did not read leaves the delete with no version the server confirmed (`queue-and-verdicts/delete-unconfirmed-refused`).

**Tests:** `device/classification.test.ts › sends a delete held for a create withdrawn while blocked key_spent on the version the read finds past 1, where the item holds what the delete read`, `› sends a delete held for a create withdrawn while blocked key_spent on the version the read finds past 1, where the create named no time or source and the item holds what the delete read`.

### `queue-and-verdicts/withdraw-landed-create-edges`

When a caller withdraws a create that names `edges` and the withdraw's read finds the item on the server, a device MUST read the item's edges of each type the create named before a later drain sends a write, and hold each edge the read brings in place of the one it showed.

**Reason:** the read of the item carries no edges, so it settles none of those the device showed under ids it made (`device/create-edges-read-rest`). Until the device holds the server's edge, an edit or delete of the edge is held unsent (`device/edge-write-waits-projected`).

**Tests:** `device/classification.test.ts › reads the edges of a create withdrawn while blocked key_spent, where the read finds the item, and holds the server's edge in place of the one it showed`.

### `queue-and-verdicts/withdraw-landed-create-time`

When a caller withdraws a create of an item after an edit asked to clear the item's `occurred_at`, no edit of the item made after the clear named an `occurred_at`, and the withdraw's read finds the item live with an `occurred_at` that differs from its `created_at`, a device MUST send, in a later drain, one edit that sets the item's `occurred_at` to the `created_at` the read found.

**Reason:** the create named its time when it was first sent, so the item the read finds can carry it, and the person asked to clear it. The device learns the time to send only from the read, as for a create answered after the clear (`device/edit-occurred-at-clear-sent`).

**Tests:** `device/classification.test.ts › clears the own time of the item a create withdrawn while blocked key_spent made, to the creation time the read finds`.

### `queue-and-verdicts/withdraw-keeps-followers`

When a caller withdraws a write, a device MUST leave as it was each write that names it in `follows` and does not wait for it in `depends_on`.

**Reason:** `follows` orders writes and decides nothing else (`queue-and-verdicts/answer-frees-follower`), so such a write was never held for the withdrawn one and may already be sent or answered; the server judges it as it stands.

**Tests:** `device/classification.test.ts › withdraws a write blocked key_spent without sending it, and the write behind it goes as it stands`.

### `queue-and-verdicts/withdrawn-never-released`

If a caller releases a write refused because a write it waited for was withdrawn or discarded, then a device MUST answer that nothing was released.

**Reason:** released, it would wait on a write the queue no longer holds.

**Tests:** `device/classification.test.ts › refuses unsent the writes held for a withdrawn create, and never releases them`, `› settles a transitive edge dependency with its item create %s`, `device/queue.test.ts › discards a refused create no read can land, refusing unsent the writes waiting on it`.

### `queue-and-verdicts/withdraw-keeps-caught-up`

When a catch-up brings an item while a withdraw's read of it is out, a device MUST keep the item the catch-up brought, with the writes still waiting laid over it.

**Reason:** the item a catch-up brought is later than the read, and put back over it the read would take the copy back under a change whose event is already behind the cursor.

**Tests:** `device/binding-queue.test.ts › keeps the item a catch-up brought while a withdraw's read of it was out, with the writes still waiting laid over it`.

### `queue-and-verdicts/drain-keeps-refusal`

If a withdraw refuses a write while a drain runs, then a device MUST keep that refusal through the rest of the drain.

**Reason:** held instead, the write would wait on a write the queue no longer holds, and nothing would release it. A discard of a create waits for a running drain to end before it refuses the writes held for that create, so it never refuses one during a drain.

**Tests:** `device/binding-queue.test.ts › keeps the refusal a withdraw recorded for a write held behind a create while a drain ran, rather than holding the write again`.

### `queue-and-verdicts/clear-answered`

When a caller clears the answered writes, a device MUST take out of the queue each write that was answered `accepted`, `merged` or `conflicted`, or that the server refused carrying no content, and that no unanswered, `blocked`, `dead` or unsent `refused` write depends on, other than an upload that a write in the queue the server has not taken depends on or whose bytes such a write names in its body, an edge create, edit or delete queued behind a create by natural key that waits or was refused unsent, or behind an unsent delete of an edge a create drew, other than one refused because that create was refused once sent, where that earlier write was queued while the copy showed an edge to the same to item that the server had not answered for, and a write whose read after its answer has failed or, for a create refused onto an item its natural key names, has not yet found that item.

**Reason:** the queue alone tells an edge this device made since from the one the earlier write was made against, and whether this device took it away again (`queue-and-verdicts/keyed-create-keeps-edges`, `queue-and-verdicts/removal-overtaken`), so these writes stay until the earlier one is settled.

**Tests:** `device/queue.test.ts › keeps a refused write's body through a clearing, until it is discarded by id`, `device/classification.test.ts › clears with the answered writes those only a withdrawn write was keeping, but for one carrying content`, `device/upload-again-live.test.ts › keeps the bytes of a file whose item the server refused, through a clearing and a budget of zero, until the item is discarded`, `device/create-edges-read-live.test.ts › keeps a link made after a create by natural key that waits, and after a removal of the link it drew, though the queue is cleared between them`.

### `queue-and-verdicts/clear-keeps-content`

When a caller clears the answered writes, a device MUST keep every `refused` write that carried content: an item's create or edit, a metadata write, an extension written, a table rows write, and an edge's create or edit, other than one a folder clears (`folder-sync/clears-satisfied-edge-refusal`, `folder-sync/clears-repeated-edge-refusal`).

**Reason:** cleared with the answered writes, the words of an edit, or the rows of a table write, that the server refused because another device deleted the item would be gone with nothing saying so.

**Tests:** `device/queue.test.ts › keeps a refused write's body through a clearing, until it is discarded by id`, `device/versioned-deletes-live.test.ts › keeps the text and binned-item reason of an edit refused after another delete`, `device/classification.test.ts › clears with the answered writes those only a withdrawn write was keeping, but for one carrying content`, `device/table-writes-live.test.ts › keeps a refused row write through a clearing, and takes it out only when a caller discards it`.

### `queue-and-verdicts/clear-keeps-releasable`

When a caller clears the answered writes, a device MUST keep every write that is `blocked` or `dead`, or that the drain refused without sending and a release can still send.

**Tests:** `device/classification.test.ts › clears with the answered writes those only a withdrawn write was keeping, but for one carrying content`.

### `queue-and-verdicts/clear-withdrawn-leftovers`

When a caller clears the answered writes, a device MUST take out of the queue each write carrying no content that the drain refused without sending and that depends on a write the queue no longer holds, where no write still waiting depends on it.

**Tests:** `device/classification.test.ts › clears with the answered writes those only a withdrawn write was keeping, but for one carrying content`.

### `queue-and-verdicts/clear-named-only`

When a caller clears named writes, a device MUST keep every write the caller did not name, whatever its verdict.

**Reason:** an app reads answers from a drain report and clears what it read. A drain running at the same time can record another answer between the app's read and its clear; cleared with the named ones, that answer is lost unread.

**Tests:** `device/queue.test.ts › clears only the answered writes it is told to, and keeps every other answered write`, `device/classification.test.ts › clears a named write refused unsent behind a withdrawn write, and keeps the one carrying content even when named`.

### `queue-and-verdicts/clear-named-rules`

When a caller clears named writes, a device MUST take out of the queue only a named write that `queue-and-verdicts/clear-answered` or `queue-and-verdicts/clear-withdrawn-leftovers` takes out.

**Tests:** `device/queue.test.ts › clears only the answered writes it is told to, and keeps every other answered write`, `device/classification.test.ts › clears a named write refused unsent behind a withdrawn write, and keeps the one carrying content even when named`.

### `queue-and-verdicts/clear-named-unknown`

If a caller names an id that no write in the queue carries, then a device MUST ignore that id and clear the other writes named as it otherwise would.

**Tests:** `device/queue.test.ts › clears only the answered writes it is told to, and keeps every other answered write`.

### `queue-and-verdicts/take-answered`

When a caller takes the answered writes, a device MUST take out of the queue exactly the writes that clearing the answered writes would take out at that moment.

**Reason:** a take is a clear that also returns what it cleared, so it keeps what a clear keeps, such as a refused write that carried content (`queue-and-verdicts/clear-keeps-content`).

**Tests:** `device/binding-queue.test.ts › takes out of the queue what a clearing takes, returns each as the queue showed it, and keeps a refused write's content`, `› takes a refused write that carried no content, and leaves a write the drain has not answered`, `› clears what clearing the answered writes clears, on a second device in the same state`.

### `queue-and-verdicts/take-returns-taken`

When a caller takes the answered writes, a device MUST return each write it took out of the queue, as the queue reported it before the take, and no other write.

**Tests:** `device/binding-queue.test.ts › takes out of the queue what a clearing takes, returns each as the queue showed it, and keeps a refused write's content`.

### `queue-and-verdicts/take-once`

When two callers take the answered writes at the same time, a device MUST return each write taken to only one of them.

**Reason:** two windows, or a drain report and a refresh, that each read the answers and then clear them can both show one answer, or clear one the other has not shown yet.

**Tests:** `device/binding-queue.test.ts › returns each answer to only one of two takes at once, and every answer to one of them`.

### `queue-and-verdicts/queue-shows-body`

A device MUST report in the queue the body each write carries, as it was or will be sent.

**Reason:** a refused write's content can then be read back and made again.

**Tests:** `device/queue.test.ts › keeps a refused write's body through a clearing, until it is discarded by id`, `device/grant-recovery.test.ts › keeps an edit blocked for $kind $level until its grant returns`.

### `queue-and-verdicts/discard-refused`

When a caller discards a `refused` write that no unsent write with no verdict, or `blocked`, depends on, other than one whose read after its answer has failed or a create refused onto an item its natural key names that no read has found yet (`queue-and-verdicts/discard-unlanded-takes-out`), a device MUST take it out of the queue, changing nothing in the copy.

**Reason:** the refusal already put the copy back.

**Tests:** `device/queue.test.ts › keeps a refused write's body through a clearing, until it is discarded by id`, `device/verdicts.test.ts › refused: takes a read-back answered 400 invalid_id as the server holding no such item`.

### `queue-and-verdicts/discard-only-refused`

If a caller discards a write that is not `refused`, then a device MUST answer that nothing was discarded and keep the write.

**Tests:** `device/queue.test.ts › keeps a refused write's body through a clearing, until it is discarded by id`.

### `queue-and-verdicts/discard-waited-kept`

If a caller discards a `refused` write that an unsent write with no verdict, or `blocked`, depends on, other than a create refused onto an item its natural key names that no read has found yet, then a device MUST answer that nothing was discarded and keep the write.

**Reason:** discarded, it would leave that write waiting on a write the queue no longer holds. Such a create refuses what waits on it instead (`queue-and-verdicts/discard-unlanded-refuses-held`).

**Tests:** `device/queue.test.ts › keeps a refused write a write still waiting depends on through a discard`.

### `queue-and-verdicts/discard-unlanded-takes-out`

When a caller discards a create refused onto an item its natural key names that no read has found yet, a device MUST take the create out of the queue, whatever waits on it.

**Reason:** a discard is the way a refused write leaves the queue, and until a read finds that item, which may never happen (`queue-and-verdicts/landed-absent-goes-on`), nothing else would take the create, or the writes waiting on it, out of the queue.

**Tests:** `device/queue.test.ts › discards a refused create no read can land, refusing unsent the writes waiting on it`.

### `queue-and-verdicts/discard-unlanded-refuses-held`

When a caller discards a create refused onto an item its natural key names that no read has found yet, a device MUST refuse without sending every write that has no verdict or is `blocked` and waits for the create, and every such write that waits for one of those in turn, with the reason `the <kind> it waits for was discarded`.

**Reason:** each names an item under an id the server never held, so sent it could only be refused, which is what a drain does to a write behind an ordinary refused create (`queue-and-verdicts/dependency-refused`). Refused, each that carries content stays in the queue with it until it is discarded in turn (`queue-and-verdicts/clear-keeps-content`), and each that carries none goes at the next clearing (`queue-and-verdicts/clear-withdrawn-leftovers`).

**Tests:** `device/queue.test.ts › discards a refused create no read can land, refusing unsent the writes waiting on it`.

### `queue-and-verdicts/discard-unlanded-forgets-item`

When a caller discards a create refused onto an item its natural key names that no read has found yet, a device MUST let go of the item under the id it minted for the create, with every edge to or from that item.

**Reason:** the server never held that id, and no write waiting to be sent names it any more.

**Tests:** `device/queue.test.ts › discards a refused create no read can land, refusing unsent the writes waiting on it`.

### `queue-and-verdicts/discard-unlanded-not-read`

While no queued write names the item the natural key of a discarded create named and the copy holds no item under that id, a device MUST NOT read that item at a later drain.

**Reason:** the read was owed only to land the create, which is gone.

**Tests:** `device/queue.test.ts › discards a refused create no read can land, refusing unsent the writes waiting on it`.

### `queue-and-verdicts/discard-unlanded-pin-read`

Where the item under the id a device minted for a create refused onto an item its natural key names that no read has found yet is pinned, when a caller discards the create, a device MUST let the pin go at the first later drain whose read finds no item under the minted id.

**Reason:** a pin goes only on a read that says the server holds no such item (`device/pin-refused-create`), and with the create discarded nothing else would read it, so the pin would have every hydration ask for an item the server never held.

**Tests:** `device/queue.test.ts › discards a refused create no read can land, refusing unsent the writes waiting on it`.

## Offline, reconnect and hydrating again

### `queue-and-verdicts/rehydration-keeps-queue`

When a copy is hydrated again, a device MUST keep every queued write, with its id and idempotency key.

**Reason:** a copy that expires, whether its cursor aged out, its server was restored behind it or another instance answers at its origin, is pulled again, cleared first unless the copy is filled in place (`device/expire-aged-cursor`, `device/expire-log-behind`, `device/instance-marker` and `device/refill-in-place`), and a queue cleared with it would drop writes a caller was told were queued.

**Tests:** `device/queue.test.ts › keeps the queue through a re-hydration`, `device/catch-up.test.ts › hydrates again when the server's log ends behind its cursor, keeping the queue`.

### `queue-and-verdicts/other-instance-sends-nothing`

When a drain finds another instance at the copy's origin, a device MUST send no queued write and keep the queue.

**Tests:** `device/queue.test.ts › sends nothing to another instance at the same address, keeping the queue`.

### `queue-and-verdicts/unconfirmed-sends-nothing`

While a drain cannot confirm which instance the server is, a device MUST send no queued write, leaving each unanswered and uncounted.

**Reason:** a restart is when another instance appears at an address (`device/instance-drain-expires`).

**Tests:** `device/queue.test.ts › sends nothing while the server cannot say which instance it is`, `› queues writes while the server is unreachable`.

### `queue-and-verdicts/instance-named`

Where a copy names the instance it was hydrated from, a device MUST name that instance in `X-Marfa-Instance-Id` on each write a drain sends, an upload among them.

**Reason:** a drain confirms the instance once, before it sends, and another instance can take the address while a long pass runs; named, each write is refused where it lands (`instance/write-names-other`).

**Tests:** `device/queue.test.ts › names the copy's instance on each write a drain sends, an upload among them`.

### `queue-and-verdicts/instance-changed-expires`

If the server answers a write a drain sends, or the lookup it asks for a create's natural key, `409 instance_changed`, then a device MUST end the drain `copy_expired` with the reason `instance_changed`, expiring the copy.

**Tests:** `device/queue.test.ts › ends the drain copy_expired where another instance refuses a write, sending nothing more and keeping the queue`, `› expires the copy where another instance refuses the lookup a keyed create asks, sending the create nowhere`, `device/edge-move.test.ts › ends at once where another instance refuses a write behind a from item move the server took`, `device/retype-drain.test.ts › ends at once where another instance refuses a write behind a retype the server took`.

### `queue-and-verdicts/instance-changed-sends-nothing`

When the server answers a write a drain sends, or the lookup it asks for a create's natural key, `409 instance_changed`, a device MUST send no further write in that drain, whether or not the server took a move of an edge's from item or a change of an item's type earlier in it.

**Reason:** a write behind a move or a change of type is sent as it would have been had the copy not expired (`queue-and-verdicts/edge-from-move-carries-on`), and this refusal is about the server at the address, not about the write.

**Tests:** `device/queue.test.ts › ends the drain copy_expired where another instance refuses a write, sending nothing more and keeping the queue`, `› expires the copy where another instance refuses the lookup a keyed create asks, sending the create nowhere`, `device/edge-move.test.ts › ends at once where another instance refuses a write behind a from item move the server took`, `device/retype-drain.test.ts › ends at once where another instance refuses a write behind a retype the server took`.

### `queue-and-verdicts/instance-changed-keeps-write`

When the server answers a write a drain sends `409 instance_changed`, a device MUST keep the write in the queue under its idempotency key, with no verdict and no refusal counted.

**Reason:** the instance that refused it never held the items it was made against and did not apply it. The write is held for the person once the copy is hydrated from that instance (`device/queue-other-instance-held`).

**Tests:** `device/queue.test.ts › ends the drain copy_expired where another instance refuses a write, sending nothing more and keeping the queue`, `› expires the copy where another instance refuses the lookup a keyed create asks, sending the create nowhere`, `device/edge-move.test.ts › ends at once where another instance refuses a write behind a from item move the server took`, `device/retype-drain.test.ts › ends at once where another instance refuses a write behind a retype the server took`.

### `queue-and-verdicts/instance-changed-afresh`

When a drain sends a write the server last answered `409 instance_changed`, a device MUST decide its body as for a write it has never sent, its natural key's lookup and its tier included.

**Reason:** the copy is built again from the instance now at the address, which has seen no attempt of the write, whatever an earlier attempt did on the instance that was there before.

**Tests:** `device/queue.test.ts › judges afresh a keyed create another instance refused, though an earlier attempt went unanswered`.

## Writes laid over the copy

A write waits until it is answered, and a `blocked` or `dead` write remains available for release. The local projection retains unresolved effects; a later write that is answered `accepted`, `merged` or `conflicted`, or that takes an item out of the bin, can supersede effects of a `blocked` or `dead` write without removing its recoverable body.

### `queue-and-verdicts/waiting-over-answer`

When a device takes an item or an edge from the answer to a write, or from the read after it, a device MUST lay every write still waiting to that item or edge back over it, except effects superseded under `queue-and-verdicts/dead-covered-effects`, `queue-and-verdicts/blocked-covered-effects` or `queue-and-verdicts/undone-bin-covered`.

**Reason:** a copy that took the answer to a create over the edit queued after it would show the edit as undone while the queue still sends it, and a tag or a delete answered later would never come back, because their answers carry no item to take.

**Tests:** `device/queue.test.ts › keeps the writes it has not had answered through the answer to an earlier one`, `› keeps a waiting edge edit through the answer to the edge's create`, `› keeps a waiting write through the reconcile of a refused one`.

### `queue-and-verdicts/waiting-over-event`

When a device applies an event to an item or an edge, by a catch-up or on a held stream, a device MUST lay every write still waiting to that item or edge back over it, except effects superseded under `queue-and-verdicts/dead-covered-effects`, `queue-and-verdicts/blocked-covered-effects` or `queue-and-verdicts/undone-bin-covered`.

**Tests:** `device/catch-up.test.ts › applies an event beneath a write it has not had answered`, `› applies an edge event beneath an edge edit it has not had answered`, `› applies an event beneath a blocked write, which a release sends again`, `› applies an event on a held stream beneath a write it has not had answered`, `› applies an edge event on a held stream beneath an edge edit it has not had answered`.

### `queue-and-verdicts/laid-update-unchanged`

When a device lays a waiting update that merges its properties over a version of the item other than the one it is based on, a device MUST NOT lay a property the update carries at the value it read, or a clear of a property it read no value for.

**Reason:** an app that saves a whole form sends back what its person left alone. Laid over what another writer has made since, that value would show in place of the writer's, and the person's next save would send it back over a value they never saw. The device drops it from an update it moves for the same reason (`queue-and-verdicts/edit-drops-unchanged`).

**Tests:** `device/behind-a-create-live.test.ts › shows what another writer changed beneath a waiting save of the whole form, and sends no old value back over it`.

### `queue-and-verdicts/dead-over-event`

When a later item or edge from the server comes beneath a `dead` write, a device MUST keep its unresolved effects laid over it, except effects superseded under `queue-and-verdicts/dead-covered-effects` or `queue-and-verdicts/undone-bin-covered`.

**Tests:** `device/waiting-projections.test.ts › keeps a %s edit visible after a newer server item arrives`, `› keeps a dead edge edit over a newer edge event`, `› keeps a dead edge create over an existing server edge`, `device/waiting-projections-live.test.ts › keeps a dead %s visible over real later changes and on release`.

### `queue-and-verdicts/dead-covered-effects`

When a later queued write to the same item or edge is answered `accepted`, `merged` or `conflicted` while an earlier update, tag change, metadata replacement, state change, or edge deletion is `dead`, a device MUST omit from the dead attempt's local projection only those effects on fields or state that the later write sets.

**Reason:** a later edit the server took takes precedence over an older failed edit, whether the item or a conflicted copy holds it, while unresolved content remains available; an item's merge-mode null applies no change (`queue-and-verdicts/merge-null-leaves`), while an edge update stores null (`edges/update-merge`).

**Tests:** `device/folder-health.test.ts › keeps dead file effects current until an accepted replacement, survives clear and restart, and restores them on release`, `› preserves accepted %s membership when projecting dead metadata intent`, `device/folders-second-save-live.test.ts › shows a later save over an older dead one once the server takes it: %s`.

### `queue-and-verdicts/dead-covered-persistent`

When a caller clears answered writes or reopens a working copy, a device MUST preserve the suppression of dead effects established by `queue-and-verdicts/dead-covered-effects` or `queue-and-verdicts/undone-bin-covered`.

**Reason:** removing an accepted receipt from the queue does not make its older superseded content current again.

**Tests:** `device/folder-health.test.ts › keeps dead file effects current until an accepted replacement, survives clear and restart, and restores them on release`, `› preserves accepted %s membership when projecting dead metadata intent`.

### `queue-and-verdicts/dead-covered-release`

When a caller releases a dead write whose effects were superseded, a device MUST restore the original write's full effects to the local projection independently of answers the server replays to attempts already queued when it was released.

**Reason:** explicit release renews the caller's intent without changing the original recoverable body (`queue-and-verdicts/release-lays-over` and `queue-and-verdicts/queue-shows-body`). The server judges the released write against the newer content by the type's merge policy: it keeps the older text in a conflicted copy, or takes the older value and keeps the newer one in the item's history.

**Tests:** `device/folder-health.test.ts › keeps dead file effects current until an accepted replacement, survives clear and restart, and restores them on release`, `› preserves accepted %s membership when projecting dead metadata intent`.

### `queue-and-verdicts/blocked-covered-effects`

When a later queued write to the same item or edge is answered `accepted`, `merged` or `conflicted` while an earlier update, tag change, metadata replacement, state change, or edge deletion is `blocked`, a device MUST omit from the blocked write's local projection only those effects on fields or state that the later write sets, a value `queue-and-verdicts/waiting-copy-unchanged` puts in the later write not among them.

**Reason:** the server holds the later edit, so a copy that laid the older blocked write over it would show content the server no longer holds, and an app that edits from that copy would send the older content again. The blocked write keeps its verdict and body for a release or a withdraw, and a withdraw cannot read the item back while the server cannot be reached.

**Tests:** `device/classification.test.ts › shows the later edit the server took over a write blocked %s to the same field, and lays the write whole again on release`, `device/stuck-write.test.ts › shows the later edit the server took over a write set aside to the same field, and keeps the write set aside`.

### `queue-and-verdicts/blocked-covered-persistent`

When a caller clears answered writes or reopens a working copy, a device MUST preserve the suppression of blocked effects established by `queue-and-verdicts/blocked-covered-effects` or `queue-and-verdicts/undone-bin-covered`.

**Reason:** removing an accepted receipt from the queue does not make the older content it superseded current again.

**Tests:** `device/classification.test.ts › shows the later edit the server took over a write blocked %s to the same field, and lays the write whole again on release`, `device/undone-bin-live.test.ts › shows a note taken out of the bin again after its move there was blocked, by a %s and a %s`.

### `queue-and-verdicts/blocked-covered-release`

When a caller releases a blocked write whose effects were superseded under `queue-and-verdicts/blocked-covered-effects` or `queue-and-verdicts/undone-bin-covered`, a device MUST lay the write's full effects over the copy again.

**Reason:** a release renews the caller's whole intent, and the write is sent with the body it carries (`queue-and-verdicts/queue-shows-body`).

**Tests:** `device/classification.test.ts › shows the later edit the server took over a write blocked %s to the same field, and lays the write whole again on release`, `device/undone-bin-live.test.ts › shows a note taken out of the bin again after its move there was blocked, by a %s and a %s`.

### `queue-and-verdicts/undone-bin-covered`

When the server refuses a restore of an item, or a transition of it from `trashed`, while an earlier move of the item into the bin is `blocked` or `dead`, a device MUST omit that move from the local projection, unless a caller released the move after the restore or transition was queued and the server's answer is a replay.

**Reason:** the person took the item out of the bin after they put it there. The server refuses that where it never took the earlier move, since the item is not in the bin (`items/restore-live`, `items/transition-from`), so a copy that laid the earlier move over it would hide an item its person asked to keep. The earlier move keeps its verdict and body, as under `queue-and-verdicts/blocked-covered-effects`. A replay can repeat a refusal the server gave before the release, which the release overrides, so no replay covers a move released after the restore was queued. Where the server first refused the restore after the release and that answer was lost, the item therefore stays hidden on the device, although the server has it, until it is taken out of the bin again or the move is withdrawn.

**Tests:** `device/undone-bin-live.test.ts › shows a note taken out of the bin again after its move there was blocked, by a %s and a %s`, `› shows a note taken out of the bin again where its blocked move there is released by %s before the restore is sent`, `› shows a note taken out of the bin again before any of it was sent, with no server reachable`, `› shows a note taken out of the bin again after the answer to its move there was lost, which the server %s`, `› keeps a note out of sight once it is moved into the bin again after it was taken out`, `› shows a note and its child once the note is taken out of the bin again after its move there was blocked`.

### `queue-and-verdicts/laid-transition-from`

When a device lays a waiting transition over an item that, as laid so far, is in a state other than the write's `from`, a device MUST NOT move the item.

**Reason:** the server will refuse the write (`items/transition-from`), so a copy that showed the move would show a state the server never takes.

**Tests:** `device/transition-from-live.test.ts › shows the server's state beneath a waiting transition whose from the item has left`.

### `queue-and-verdicts/waiting-over-hydration`

When a copy is hydrated again, a device MUST lay every write still waiting back over the items and edges the hydration pulled, except effects superseded under `queue-and-verdicts/dead-covered-effects`, `queue-and-verdicts/blocked-covered-effects` or `queue-and-verdicts/undone-bin-covered`.

**Tests:** `device/queue.test.ts › keeps the writes it has not had answered through a re-hydration`, `› keeps a blocked write through a re-hydration`, `device/undone-bin-live.test.ts › shows a note taken out of the bin again after its move there was blocked, by a %s and a %s`.

### `queue-and-verdicts/rehydrated-own-create`

When a copy is hydrated again, a device MUST hold again the item or edge of each of its own creates still waiting, unless it is an edge of a type the slice does not hold whole whose from item the copy no longer holds.

**Tests:** `device/queue.test.ts › keeps the writes it has not had answered through a re-hydration`, `› keeps a blocked write through a re-hydration`, `device/waiting-projections.test.ts › keeps a dead create visible through hydration`.

### `queue-and-verdicts/rehydrated-create-time`

When a hydration holds again an item of this device's own create still waiting that names no `occurred_at`, a device MUST give it the time the create was queued as its `created_at`.

**Tests:** `device/queue.test.ts › keeps the writes it has not had answered through a re-hydration`.

### `queue-and-verdicts/waiting-edge-outside-slice`

When a hydration leaves the copy without the from item of an edge create still waiting, of a type the slice does not hold whole, a device MUST NOT hold the edge again, nor its answer.

**Reason:** the copy never holds an edge whose from item it does not hold (`device/edge-from-left-unheld`).

**Tests:** `device/queue.test.ts › holds no waiting edge whose from item a re-hydration left outside the slice, nor its answer`.

## The version a later write is sent on

An edit is queued against the version the copy holds, and an edit waiting in the queue is laid over the copy without moving that version, so edits made one after another before a drain are all based on the version the first was. Sent as they stand, the server would merge each against the one before as though another device had written it. These rules move an unsent edit onto the answer to the write ahead of it where that answer is exactly what the edit was made against, and nowhere else.

### `queue-and-verdicts/own-create-edit-on-answer`

When this device's create of an item or an edge is answered, a device MUST send each later unsent edit of it based on version 0 on the version the answer names, but where `queue-and-verdicts/create-merged-over`, `queue-and-verdicts/keyed-create-edit-unshown`, `queue-and-verdicts/keyed-create-edit-unshown-exact`, `queue-and-verdicts/create-repeat-edit-rebased`, `queue-and-verdicts/resend-held-edit-rebased` or `queue-and-verdicts/page-create-edit-rebased` says otherwise.

**Reason:** an item or edge of this device's own unanswered create is at version 0, which the server never mints (`versions/create-claim-none`), so sent as it stands the edit names a snapshot no server holds and is blocked `ancestor_unavailable`.

**Tests:** `device/queue.test.ts › sends an edit of its own unanswered create based on the version that create was answered with`, `device/behind-a-create-live.test.ts › sends every edit behind a keyed create that made its item on the version it made`, `device/queue.test.ts › sends an edit of its own unanswered edge based on the version that edge was answered with`, `› rebases the edits of its own unanswered create onto each answer in turn`, `› moves the copy onto the item a create lands on, with every write waiting on it`.

### `queue-and-verdicts/create-merged-over`

When a create carrying a version above 0 is answered more than one version past it, or any version past it with `acknowledged: true`, and not as a repeat of a create that named the item's `id`, a device MUST send each later unsent edit of the item based on version 0 on the version the create carried, unless the edit is not queued exact and the answer holds, for every property the edit changed, what the copy held when the edit was made.

**Reason:** the server merged the create over another device's write (`versions/create-stale-merges`), which an edit made from the copy never read; on the version the create read, the server merges or conflicts on the edit as the type's policy says.

**Tests:** `device/queue.test.ts › sends an edit of its own create on the version the create was based on where the server applied it over another device's write`.

### `queue-and-verdicts/create-merged-over-apart`

When a create carrying a version above 0 is answered more than one version past it, or any version past it with `acknowledged: true`, and not as a repeat of a create that named the item's `id`, with an answer holding, for every property a later unsent edit based on version 0 and not queued exact changed, what the copy held when the edit was made, a device MUST send that edit on the version of the answer, but where `queue-and-verdicts/edit-not-on-moved-type` says otherwise.

**Reason:** there it changes what the person changed, and the other device's write stands.

**Tests:** `device/queue.test.ts › sends an edit of its own create on the answer where the server applied it over another device's write that left what the edit changed alone`.

### `queue-and-verdicts/keyed-create-edit-unshown`

When this device's create carrying a natural key and no version above 0 is answered with a status other than `201`, and not as a repeat of a create that named the item's `id`, with an item that holds, for a property a later unsent edit based on version 0 and not queued exact changed, a value neither `queue-and-verdicts/keyed-create-edit-shown` nor `queue-and-verdicts/keyed-create-edit-same` names, a device MUST base that edit on version 1 with the fingerprint of the item as the copy showed the create, and send it as `device/unproven-edit-released` sends a released one.

**Reason:** the item can be one another writer made, whose text the copy never showed. Where version 1 holds what the copy showed, this device made the item, and the server merges or conflicts on the edit against it. Anywhere else the edit becomes a conflicted copy at once, with nobody asked: the item keeps the other writer's text, and the copy shows it. Sent on the version answered, or on version 1 with no fingerprint, the server could take the edit over a value that has stood since.

**Tests:** `device/behind-a-create-live.test.ts › keeps the edits of text the copy never showed, behind a keyed create that landed on it, as one conflicted copy at once, and bases the next edit on the writer's text`.

### `queue-and-verdicts/keyed-create-edit-unshown-exact`

When this device's create carrying a natural key and no version above 0 is answered with a status other than `201`, and not as a repeat of a create that named the item's `id`, with an item that holds, for a property a later unsent edit based on version 0 and queued exact changed, a value `queue-and-verdicts/keyed-create-edit-shown` does not name, a device MUST send that edit on version 1 with the fingerprint of the item as the copy showed the create.

**Reason:** the server refuses it `409 version_conflict` (`queue-and-verdicts/exact-update-refused`), as an edit queued exact asks where another writer has written.

**Tests:** `device/behind-a-create-live.test.ts › refuses an exact edit behind a keyed create that landed on text the copy never showed`.

### `queue-and-verdicts/copy-kept-edits-follow`

Where a store follows no folder, when a device keeps an update of an item as a conflicted copy under `device/conflicted-copy-door`, a device MUST send to that copy, on version 1, each later unsent edit of the item that `queue-and-verdicts/edit-follows-copy` sends to a copy the server made.

**Reason:** the later edits go on from the text the copy keeps, so several edits of one body make one conflicted copy that holds the whole text.

**Tests:** `device/behind-a-create-live.test.ts › keeps the edits of text the copy never showed, behind a keyed create that landed on it, as one conflicted copy at once, and bases the next edit on the writer's text`, `› keeps an edit that goes on from text waiting to become a conflicted copy off the writer's text`, `› makes one conflicted copy with the whole text whichever answer is lost on the way`.

### `queue-and-verdicts/copy-kept-edits-shown`

Where a store follows no folder, when a device keeps an update of an item as a conflicted copy under `device/conflicted-copy-door`, and the item, once each later edit ahead is laid over it, holds, for every property a later unsent edit that names the update's version and fingerprint and does not follow the copy changed, what the copy held when the edit was made or, where the edit is not queued exact, the value it sends, a device MUST send that edit on the version of the item.

**Reason:** the edit then replaces only what its person saw.

**Tests:** `device/behind-a-create-live.test.ts › keeps an edit that goes on from text waiting to become a conflicted copy off the writer's text`.

### `queue-and-verdicts/copy-kept-edits-unshown`

Where a store follows no folder, when a device keeps an update of an item as a conflicted copy under `device/conflicted-copy-door`, a device MUST NOT move onto the version of the item a later unsent edit that names the update's version and fingerprint, and that neither `queue-and-verdicts/copy-kept-edits-follow` nor `queue-and-verdicts/copy-kept-edits-shown` moves.

**Reason:** the item holds text its person never saw, so the edit becomes a conflicted copy of its own, or is refused where it is queued exact.

**Tests:** `device/behind-a-create-live.test.ts › keeps an edit that goes on from text waiting to become a conflicted copy off the writer's text`.

### `queue-and-verdicts/waiting-copy-version`

Where a store follows no folder, while an edit of an item waits to become a conflicted copy (`device/conflicted-copy-door`) or for the server to judge its base (`device/unproven-edit-released`, `device/write-unproven-blocked`, `queue-and-verdicts/keyed-create-edit-unshown`, `queue-and-verdicts/keyed-create-edit-unshown-exact`), a device MUST show the item at minus the version of the server's item beneath it, such as −3 over version 3.

**Reason:** the copy shows the edit's text over the server's item, which no version of the server's holds. A save names the version it was read at, so one made on this text and queued after the copy is made, or after a catch-up moved the item, can be told from one made on what the copy shows then.

**Tests:** `device/behind-a-create-live.test.ts › shows an item at a version of its own while text over it waits to become a conflicted copy, and refuses a save that names it once the copy is made or the item moves`.

### `queue-and-verdicts/waiting-copy-version-queued`

When a caller queues an update naming the version `queue-and-verdicts/waiting-copy-version` shows an item at, a device MUST take it as made on what the copy shows.

**Tests:** `device/behind-a-create-live.test.ts › lands only what a save of the whole form changed while the copy shows text waiting to become a conflicted copy`, `device/behind-a-create-live.test.ts › keeps an edit that goes on from text waiting to become a conflicted copy off the writer's text`.

### `queue-and-verdicts/waiting-copy-late-save`

If a caller queues an update naming a version below 0 that the copy does not show the item at, then a device MUST refuse it `invalid`, or `version_conflict` where it is queued exact, queueing nothing, but where `queue-and-verdicts/waiting-copy-late-save-kept` keeps it as a conflicted copy or `queue-and-verdicts/own-text-copy` sends it to one.

**Reason:** the item shows other text than the person who made the save saw. Where the server makes the conflicted copy itself, the item's version moves, and an update on the version before it is refused the same way unless it is said to be read there.

**Tests:** `device/behind-a-create-live.test.ts › shows an item at a version of its own while text over it waits to become a conflicted copy, and refuses a save that names it once the copy is made or the item moves`, `› keeps a save said to be read at a version the copy no longer shows as a conflicted copy, once the copy is made or the item moves`.

### `queue-and-verdicts/waiting-copy-late-save-kept`

Where a store follows no folder, when a caller queues an update said to be read, and not queued exact, of an item the copy shows at another version than 0, and the update names a version below 0 that the copy does not show the item at, or names version 0 of an item of which the device has kept an edit as a conflicted copy since it answered the item's create, a device MUST keep the update as a conflicted copy (`device/conflicted-copy-door`), unless `queue-and-verdicts/own-text-copy` sends it to one or the server's item holds what the update sends.

**Reason:** an editor can hold the version it opened the item at for as long as its text is unsaved, so a refusal would meet each of its saves, and the text would never leave the editor. The version names text over the server's item that no version of the item holds, so the server has nothing to merge the save against.

**Tests:** `device/behind-a-create-live.test.ts › keeps a save said to be read at a version the copy no longer shows as a conflicted copy, once the copy is made or the item moves`.

### `queue-and-verdicts/waiting-copy-edit-shown`

Where a store follows no folder, when a caller queues an update of an item while an edit of an item waits to become a conflicted copy (`device/conflicted-copy-door`) or for the server to judge its base (`device/unproven-edit-released`, `device/write-unproven-blocked`, `queue-and-verdicts/keyed-create-edit-unshown`, `queue-and-verdicts/keyed-create-edit-unshown-exact`), and the server's item beneath the waiting writes, once each of them that waits for no copy is laid over it, holds, for every property the update changes, what the copy showed or, where the update is not queued exact, the value it sends, a device MUST send the update on the version of that item.

**Reason:** a title typed while a body waits to become a copy replaces only a title the person saw.

**Tests:** `device/behind-a-create-live.test.ts › lands only what a save of the whole form changed while the copy shows text waiting to become a conflicted copy`, `device/behind-a-create-live.test.ts › holds what is typed over text whose conflicted copy the server refused, and keeps both in one copy once a release makes it`.

### `queue-and-verdicts/waiting-copy-edit-unshown`

Where a store follows no folder, when a caller queues an update of an item while an edit of an item waits to become a conflicted copy (`device/conflicted-copy-door`) or for the server to judge its base (`device/unproven-edit-released`, `device/write-unproven-blocked`, `queue-and-verdicts/keyed-create-edit-unshown`, `queue-and-verdicts/keyed-create-edit-unshown-exact`), and `queue-and-verdicts/waiting-copy-edit-shown` does not send the update on the version of the server's item, a device MUST base it on the version and fingerprint the waiting edit names, and send it, where it is not queued exact, as `device/unproven-edit-released` sends a released one.

**Reason:** the update goes on from text the server's item does not hold, so on the version of that item it would replace text the person never saw. It follows the waiting edit to its copy (`queue-and-verdicts/copy-kept-edits-follow`) or becomes one of its own, and an update queued exact is refused.

**Tests:** `device/behind-a-create-live.test.ts › keeps an edit that goes on from text waiting to become a conflicted copy off the writer's text`, `device/behind-a-create-live.test.ts › holds what is typed over text whose conflicted copy the server refused, and keeps both in one copy once a release makes it`.

### `queue-and-verdicts/waiting-copy-unchanged`

Where a store follows no folder, when a caller queues an update of an item while an edit of an item waits to become a conflicted copy (`device/conflicted-copy-door`) or for the server to judge its base (`device/unproven-edit-released`, `device/write-unproven-blocked`, `queue-and-verdicts/keyed-create-edit-unshown`, `queue-and-verdicts/keyed-create-edit-unshown-exact`), or queues one that is not exact and names a version the copy showed with this device's text over the server's item, a device MUST NOT send over a value of the server's item a value the update carries as the copy showed it.

**Reason:** an app that saves a whole form sends back what its person left alone. That is no change of theirs, and sent as one it would put this device's text over the server's.

**Tests:** `device/behind-a-create-live.test.ts › lands only what a save of the whole form changed while the copy shows text waiting to become a conflicted copy`, `device/open-editor-live.test.ts › sends no own text back over the text it hid when an editor saves the whole form`, `› makes no conflicted copy again once it is purged, when an editor saves the whole form after its answered writes were cleared`.

### `queue-and-verdicts/refused-copy-holds-edits`

While an edit is blocked or dead because the server refused its conflicted copy (`device/conflicted-copy-refused`), a device MUST hold each later unsent edit of the item that is sent as `device/unproven-edit-released` sends a released one, `blocked` with the reason `awaiting_dependency`.

**Reason:** what the person types next goes on from the text of the refused copy, and would be refused with it. Held, it follows that text to the copy a release makes.

**Tests:** `device/behind-a-create-live.test.ts › holds what is typed over text whose conflicted copy the server refused, and keeps both in one copy once a release makes it`.

### `queue-and-verdicts/keyed-create-edit-shown`

When this device's create carrying a natural key and no version above 0 is answered with a status other than `201`, and not as a repeat of a create that named the item's `id`, with an item that holds, once each later edit ahead is laid over it, for every property a later unsent edit based on version 0 changed, what the copy held when the edit was made or what the copy showed of an item under that key when the create was queued, a device MUST send that edit on the version the answer names, an edit queued exact among them, but where `queue-and-verdicts/edit-not-on-moved-type` says otherwise.

**Reason:** the edit then replaces only what the copy showed. An answer that changed nothing carries `acknowledged: true` for another writer's item as for a repeat of this device's create, and version 1 of another writer's item is one the copy never showed and the server may have thinned. An app that saves an item again by its natural key and then edits it made the edit on the new create, which shows less than the item the copy held. The server's value beneath one of this device's own waiting writes was not shown: a catch-up can have brought it since the person wrote over it.

**Tests:** `device/behind-a-create-live.test.ts › sends each edit behind a keyed create that landed on an item the copy never showed on the version answered, where the item holds what the edits change as the copy showed it`, `› sends an edit behind a keyed create on the version answered where the item holds what the copy held of it when the create was queued`, `› lands a title saved with the unchanged body behind a keyed create, and makes one conflicted copy`.

### `queue-and-verdicts/keyed-create-edit-same`

When this device's create carrying a natural key and no version above 0 is answered with a status other than `201`, and not as a repeat of a create that named the item's `id`, with an item that holds, for every property a later unsent edit based on version 0 and not queued exact changed, the value the edit sends or one `queue-and-verdicts/keyed-create-edit-shown` names, a device MUST send that edit on the version the answer names, but where `queue-and-verdicts/edit-not-on-moved-type` says otherwise.

**Reason:** the edit replaces no value with another, so an app that saves again what the server already holds leaves nothing in the queue for a person to decide.

**Tests:** `device/behind-a-create-live.test.ts › empties its queue each time an app saves items by natural key and then sends each one's unchanged body`.

### `queue-and-verdicts/create-repeat-edit-rebased`

When the server answers this device's create of an edge, or of an item under the `id` the create named, as a repeat it had already taken, a device MUST send each later unsent edit of it based on version 0 on version 1.

**Reason:** a repeat is answered with the item or edge as it stands, whoever has written it since (`items/create-repeat` and `edges/id-repeat`); version 1 is the one that create made, and the server merges an item's edit against it, or refuses an edge's edit as stale wherever the edge has moved on.

**Tests:** `device/queue.test.ts › sends an edit of its own create on the version that create made where the server answers a repeat of it`.

### `queue-and-verdicts/resend-held-edit-rebased`

When a device gives this device's create naming its id the verdict `accepted` under `queue-and-verdicts/resend-read-holds`, a device MUST send each later unsent edit of the item based on version 0 on version 1.

**Reason:** the read answers the item as it stands, whoever has written it since; version 1 is the one that create made, and the server merges the edit against it, so the edit neither replaces another writer's change nor is replaced by it.

**Tests:** `device/server-restored-live.test.ts › keeps another client's edit to a kept item whose create's answer was lost, draining again under a key of another source that claims the item's`.

### `queue-and-verdicts/page-create-edit-rebased`

When a create a page made is settled on a read that finds the item or edge past version 1, a device MUST send each later unsent edit of it based on version 0 on version 1, unless the edit is not queued exact and the read finds an item holding, for every property the edit changed, what the copy held when the edit was made.

**Reason:** a page create makes version 1, and the read that settles it can come a drain later (`queue-and-verdicts/page-read-back-failed`), after another device has written the item or edge; on version 1 the server merges or conflicts on the edit as the type's policy says, rather than taking it over a write it never read.

**Tests:** `device/pages.test.ts › sends an edit queued behind a page's create on the version the page made, so another device's edit since meets a conflict`.

### `queue-and-verdicts/edit-on-answer`

When this device's edit of an item is answered `accepted` or `merged` at version N, a device MUST send each later unsent edit of the item based on an earlier version than N on N, where N holds, for every property the later edit changed, what the copy held when the later edit was made, but where `queue-and-verdicts/exact-update-behind-own` or `queue-and-verdicts/edit-not-on-moved-type` says otherwise.

**Reason:** the item at N is then exactly what the later edit was made against: the version it read with the earlier edit laid over it. The version is the one the earlier edit was answered with, not the one the server holds when the later edit goes, so a change another device makes between the two sends is merged or conflicted as N says.

**Tests:** `device/queue.test.ts › sends a second edit of an item on the version the first was answered with`, `› rebases a chain of three edits one answer at a time`, `› sends an edit on the answer to one merged over another device's write where that write left what it carries alone`, `› sends an edit on the answer to one the server answered merged, where the collision left what it carries alone`, `› sends each of three edits on the answer ahead of it, the first merged over another device's write`, `› sends an edit made after a catch-up on the version the edit ahead of it was answered with`, `› leaves a change another device makes between two edits for the server to merge or conflict`, `› sends the edit made after one said to be read on that one's answer`, `device/folders-placement.test.ts › sends a file edited twice before a push as two edits, not a conflict with itself`, `device/server-restored-answers-live.test.ts › sends the next save of an open editor on the one the restored server took, where the server had lost an edit of the item`.

### `queue-and-verdicts/edit-not-on-unheld-answer`

When an answer to an earlier edit of an item at version N does not hold, for a property that a later unsent edit based on an earlier version than N changed, what the copy held when the later edit was made, a device MUST NOT send the later edit on N.

**Reason:** the earlier edit was applied over another device's write that touched what the later edit changed (`versions/merge-stale`), and sent on N the later edit would be taken over content this device never read.

**Tests:** `device/queue.test.ts › sends an edit on its own base where the edit ahead of it was applied over another device's write`, `› sends an edit on its own base where another device touched only the later of the two properties it changed`.

### `queue-and-verdicts/edit-not-on-moved-type`

If an answer gives an item at version N, moved by another writer from the type the copy showed when a later unsent edit of the item was made to one that neither declares nor inherits a `string` property the edit gives a new value, neither null nor an empty string, then a device MUST NOT send the edit on N.

**Reason:** the server takes text sent on N as meant for that type, and stores it where no app shows it. Sent on the version it was made on, the text goes to a conflicted copy (`versions/left-text-keep-both`).

**Tests:** `device/late-edit-after-type-move-live.test.ts › keeps text typed behind an unsent title in the conflicted note, and gives the event the title`, `› moves its own note to an event with edits made before and after the move, and makes no copy`.

### `queue-and-verdicts/edit-drops-unchanged`

When a device sends an unsent edit that merges its properties on a version other than the one it was queued on, a device MUST drop from the edit each property it carries at the value it read.

**Reason:** a property carried at the value read is no change of the person's, so a move never asserts it over another device's write.

**Tests:** `device/queue.test.ts › drops from a moved edit a property it carries at the value it read`.

### `queue-and-verdicts/edit-drops-placed`

When this device's edit of an item is answered, a device MUST drop each property the edit sent, where the answer names no conflict on it or the answer's conflicted copy holds it as the edit sent it, from each later unsent edit of the item that merges its properties, or that a folder made from a whole file, sends the same value, was made on that value or on the one the answered edit was made on, and is neither queued exact nor said to be read, unless an edit that waits between the two sends the property at another value, was made on neither of those two values, or has no record of what it was made on, where an edit that `queue-and-verdicts/edit-follows-copy` sends to the copy counts as part of the answered edit.

**Reason:** a save repeats what an earlier one changed while the server can still refuse that one. Once the change is delivered, the server would judge the repeat as a new edit and make another conflicted copy of the same text. An edit made from a whole file then goes as what it changes, because the server clears a property left out of a whole edit. Two limits remain, and neither loses text. Saves that each change both the text and a property leave two copies, because one edit can't go to the item and to the copy. A corrected value sent together with more text leaves one copy, although the item also gets the text.

**Tests:** `device/folders-second-save-live.test.ts › leaves one conflicted copy of saves made with no connection: %s`.

### `queue-and-verdicts/edit-drops-placed-rest`

When a device drops a property from an edit under `queue-and-verdicts/edit-drops-placed`, a device MUST choose the version it sends the rest of the edit on as if the edit had never changed that property.

**Tests:** `device/folders-second-save-live.test.ts › leaves one conflicted copy of saves made with no connection: %s`.

### `queue-and-verdicts/edge-edit-on-answer`

When this device's edit of an edge is answered `accepted` or `merged` at version N, a device MUST send each later unsent edit of the edge based on N − 1 on N.

**Reason:** an edge is never merged, so its answer is the edit applied to the version it named.

**Tests:** `device/queue.test.ts › sends a second edit of an edge on the version the first was answered with`, `› holds an edit behind one that went out unanswered, and sends it on that answer`.

### `queue-and-verdicts/edge-delete-on-answer`

When this device's edit of an edge is answered `accepted` or `merged` at version N, a device MUST send each later unsent delete of the edge that names version N − 1 on N, with the fingerprint of the answer.

**Reason:** a delete of an edge a create drew names a version (`device/create-edge-edit-base`), and the version it named is gone once this device's own edit lands.

**Tests:** `device/behind-a-create-live.test.ts › keeps a link another writer gave properties where a removal of it, drawn with a keyed create, waits behind the create, and removes it once the removal is released`.

### `queue-and-verdicts/removal-overtaken`

When the server's edge comes in place of an edge the copy showed for a create (`device/create-edge-edit-base`), and an edge create this device queued after a delete of the edge shown made the server's edge, or was refused as its duplicate or sent and left unanswered, `blocked` or `dead` while no write queued after that create deletes an edge of that type between those items or moves one to other ends and not back, a device MUST give that delete, and each write to the edge shown that was queued before it, the verdict `accepted` without sending it.

**Reason:** a delete is of the edge the person saw when it was queued. A link made again after it can reach the server before the create that drew the first, in a page or while that create is blocked, and the create's answer then names the later link. Where the answer to the later link never came back, the server may hold it. A later link the person took away again is not one they want, and an edge another writer made is still deleted, since the person was shown it as their own.

**Tests:** `device/create-edges-read-live.test.ts › keeps a link made again after a removal of the one a create by natural key drew, in a page or not, and removes one nobody made again`, `› keeps another writer's link this device made again after removing it, and removes one it made again and removed, while a create by natural key waits`.

### `queue-and-verdicts/removal-beside-edit`

When the server's edge comes in place of an edge the copy showed for a create by natural key, a device MUST give the unsent writes of an edge that end in a delete, and that would go to the server's edge, the verdict `accepted` without sending them, where the copy shows another edge that is now the server's and that either holds an edit queued since the create or was the server's before the create.

**Reason:** while the create waits, the copy shows the item's edge and the create's own as two, though the server holds one. A person who removes one of them still sees the other, with what is written on it, so it stays. A person who removes the create's edge beside an edge to another item, and leaves that one alone, took the save's link away, so the delete is sent.

**Tests:** `device/create-edges-read-live.test.ts › leaves an item that holds one link with the one the person last put, behind a create by natural key that gives it another, in a page or not`, `› moves a link that had moved before, or that holds a note the copy showed, behind a create by natural key that names the item it leads to, and leaves it where only the create's own is removed`.

### `queue-and-verdicts/replaced-edge-write-follows`

When the server's edge comes in place of an edge the copy showed for a create by natural key, of a type that lets a from item hold one edge, and no later create by that key that names edges of the type waits, a device MUST send each unsent edit queued since the create of another edge the item held or was shown with when the create was queued to the server's edge, on the base `device/create-edge-edit-base` gives, the first with the properties the copy showed the other edge with, and each naming the to item it left its edge at where the writes of the create's edge end in a delete, unless a later write deletes the other edge, a write moves the from item of either or `queue-and-verdicts/replaced-edge-words-kept` leaves the edit as it stands.

**Reason:** the item holds one edge of the type, so the server let the other go when it took the create, and would refuse the edit `edge_not_found`. The person made the edit after the save, on a link they still saw, so the last move decides where the item's link leads, and what was written on either edge stays with it. A create queued after the edit replaces the link in its turn, so such an edit is sent as it stands: the server refuses it, and the queue keeps what the person wrote. An edge moved to another from item is no longer the item's.

**Tests:** `device/create-edges-read-live.test.ts › leaves an item that holds one link with the one the person last put, behind a create by natural key that gives it another, in a page or not`, `› moves the link a create by natural key made where its answer was lost and the person then moved the one it replaced`, `› moves the link a create by natural key made, which the copy took from the event before the create's answer was settled, after a removal of the one the copy showed for it`, `› keeps in the queue what the person wrote on the link an item held before the last of two creates by natural key, which leave it out`, `› leaves alone a link that runs from another item since a create by natural key gave its item another`.

### `queue-and-verdicts/replaced-edge-words-kept`

When a device sends the edits of an edge that a create by natural key replaced to the server's edge (`queue-and-verdicts/replaced-edge-write-follows`), and a property is named by an unsent write of another edge so replaced or, unless the writes of the create's edge end in a delete, is held by the server's edge or named by a write of the create's edge, a device MUST send every edit of the edge as it stands where one of them names that property, and otherwise leave the property out of those the copy showed the edge with.

**Reason:** the copy showed both edges, each with its own value, and one would replace the other on the server without the person knowing. The server refuses an edit sent as it stands, so the queue keeps what it wrote.

**Tests:** `device/create-edges-read-live.test.ts › leaves an item that holds one link with the one the person last put, behind a create by natural key that gives it another, in a page or not`, `› keeps in the queue what the person wrote on the link an item held, where they wrote in the same field of the one a create by natural key gave it`.

### `queue-and-verdicts/replaced-edge-let-go`

When the server's edge comes in place of an edge the copy showed for a create by natural key, of a type that lets a from item hold one edge, a device MUST stop answering each other edge of that type the item held or was shown with when the create was queued, unless a write of that edge still waits or another writer moved its from item.

**Reason:** the server let it go when it took the create, and an edit the person made of it before the next catch-up would be refused.

**Tests:** `device/create-edges-read-live.test.ts › leaves an item that holds one link with the one the person last put, behind a create by natural key that gives it another, in a page or not`, `› leaves alone a link that runs from another item since a create by natural key gave its item another`.

### `queue-and-verdicts/edit-on-answer-kept`

When an earlier edit of an item or an edge is answered `accepted` or `merged` at the version a later unsent edit is already based on, and for an item that version holds what the later edit read, a device MUST leave the later edit on that version.

**Reason:** a catch-up can already have brought the version the answer confirms, and the later edit read its values there.

**Tests:** `device/edge-replay.test.ts › keeps an edge receipt safe with grant blocked $grantBlocked and catch-up version $caughtUpVersion`, `device/grant-recovery.test.ts › holds a later edit while an earlier receipt lacks a grant after catch-up to %s`, `device/edge-replay-live.test.ts › sends an edge edit after catching up an earlier write whose real answer was lost`.

### `queue-and-verdicts/edit-not-onto-older`

When an earlier edit of an item or an edge is answered at a version older than the one a later unsent edit is based on, a device MUST NOT send the later edit on the answer's version.

**Reason:** an answer at an older version does not make a newer edit safe to send over what came since.

**Tests:** `device/queue.test.ts › never moves an edit made on the version a catch-up brought back onto an older answer`, `device/edge-replay.test.ts › keeps an edge receipt safe with grant blocked $grantBlocked and catch-up version $caughtUpVersion`.

### `queue-and-verdicts/edit-not-on-unlanded`

When an earlier edit of an item or an edge is answered `conflicted` or `refused`, is blocked for a reason other than `credential_refused`, or is `dead`, a device MUST NOT send a later unsent edit on a version that answer names.

**Reason:** a `conflicted` edit left the server's value on the item where it collided, a refused or blocked one did not land, and a `dead` one is not known to have; sent on such a version, a later edit would be taken over content this device never read.

**Tests:** `device/queue.test.ts › sends the edit behind a conflicted one on its own base, not the version the conflict came back with`, `› sends the edit behind a refused or blocked one on its own base`, `› holds an edit behind one the server answered unreadably, and sends it as it stands once that one is dead`.

### `queue-and-verdicts/edit-back-to-base`

When an earlier edit of an item or an edge is answered, blocked for a reason other than `credential_refused`, or made `dead`, and a later unsent edit that carries a property the earlier one carries is based on a later version than the earlier one and is not sent on the answer, a device MUST send the later edit on the earlier edit's version, but where `queue-and-verdicts/edit-follows-copy` sends it to the conflicted copy, the later edit waits to become a conflicted copy or for the server to judge its base (`queue-and-verdicts/waiting-copy-version`), or the earlier edit names a base `queue-and-verdicts/keyed-create-edit-unshown`, `queue-and-verdicts/keyed-create-edit-unshown-exact` or `queue-and-verdicts/waiting-copy-edit-unshown` gave it.

**Reason:** the later edit was made, for every property the earlier one carries, against that edit's value laid over the copy, not the server's, so on its own base the server would take the earlier value it carries as newer than the item's and apply it without a word; on the earlier base the server merges or conflicts on it, and refuses one queued exact (`queue-and-verdicts/exact-update-refused`).

**Tests:** `device/queue.test.ts › sends an edit made after a catch-up back onto the base of the edit it was made against where that one conflicted`, `device/update-exact-live.test.ts › refuses a queued exact edit made over this copy's own waiting text once another writer's change lies beneath it`, `device/edge-replay.test.ts › keeps an edge receipt safe with grant blocked $grantBlocked and catch-up version $caughtUpVersion`, `device/behind-a-create-live.test.ts › keeps a save said to be read at a version the copy no longer shows as a conflicted copy, once the copy is made or the item moves`.

### `queue-and-verdicts/edit-follows-copy`

When this device's edit of an item is answered `conflicted` with a conflicted copy, a device MUST send each later unsent edit of the item that merges its properties, or that a folder made from a whole file, is not queued exact, carries nothing but properties, was made on what the copy held, changes a field the answer's `strategy` gives `keep_both_copies`, changes each such field from the value the conflicted copy holds, and changes no other field unless it was said to be read, to the conflicted copy on version 1, taking the values of each edit sent there as the values the next is checked against.

**Reason:** the server keeps the conflicted edit's values of those fields on the conflicted copy, and the later edit was made over them, so the conflicted copy is the item it continues; sent to the item it would conflict again, and the person's text would be spread over a conflicted copy for each edit. An edit said to be read on a version the copy did not show those values at is never moved, because its editor may not have read them. The copy holds no value of the type's `link_field` (`items/link-keep-both`), so an edit that changes the link from any value but none stays on the item. An edit that also changes another field, such as the title, stays an edit of the item and may make a conflicted copy of its own, because sending part of one edit to the item and part to the copy would scatter one save over two items. One said to be read goes to the copy whole, because its editor goes on naming the version it opened, and each of its saves would make a conflicted copy (`queue-and-verdicts/own-text-copy`). An edit made from a whole file goes as what it changes, so the copy keeps its other properties.

**Tests:** `device/queue.test.ts › sends an edit made against the body a conflicted one set aside to the copy the server wrote, not to the item`, `› sends each edit made after a catch-up against the body a conflicted one set aside to the copy, each on the answer ahead of it`, `› sends an edit said to be read on an earlier version to the item, not to the copy a conflicted one ahead of it made`, `› sends an edit made over a conflicted one's values $kind`, `› sends the edit behind a conflicted one on its own base, not the version the conflict came back with`, `› sends an edit made after a catch-up back onto the base of the edit it was made against where that one conflicted`, `device/folders-second-save-live.test.ts › goes to the one copy with every save made before the server answered, send-only: %s`, `device/open-editor-live.test.ts › keeps every save of an editor that goes on naming the version it opened in one conflicted copy`, `device/late-edit-after-type-move-live.test.ts › keeps all that an open editor goes on typing in the one conflicted note`.

### `queue-and-verdicts/copy-of-earlier-type`

When the server answers this device's edit with a conflicted copy of another type than the item's (`versions/left-text-copy-type`) and this device's slice takes the copy's type, a device MUST hold the copy once it has caught up, whether or not its slice takes the item's type.

**Reason:** another device moved the item to a type without the text's field, and the copy is the one place where the person's words show.

**Tests:** `device/late-edit-after-type-move-live.test.ts › keeps text typed on a closed note in a conflicted note that the device lists, where another device moved the note to an event`, `› holds the conflicted note where the device takes notes and no events`.

### `queue-and-verdicts/edit-apart-as-stands`

When an earlier edit of an item is answered `conflicted` or `refused`, blocked for a reason other than `credential_refused`, or made `dead`, a device MUST NOT move the version of a later unsent edit of the item that carries no property the earlier one carries.

**Reason:** such an edit read the server's value of everything it carries, so its own base is what it was made against.

**Tests:** `device/queue.test.ts › sends an edit made after a catch-up that shares no property with a conflicted one ahead of it on its own base`, `› sends the edit behind a refused or blocked one on its own base`.

## An edit made against an earlier read

An editor holding an item while the copy takes in another device's write has what its person read, not what the copy has caught up to. Based on the version the copy holds, its save would carry every value it read as current, and the server would apply them over that write without a word (`versions/update-step`).

### `queue-and-verdicts/as-read-sent-on-read`

When a caller queues an update said to be read at a version above 0 and earlier than the one the copy holds, a device MUST send it on the version it was read at, but where `queue-and-verdicts/edit-back-to-base` or `queue-and-verdicts/own-text-base` sends it on an earlier one, `queue-and-verdicts/own-text-copy` sends it to a conflicted copy or `queue-and-verdicts/exact-update-held` refuses it.

**Reason:** the server then merges it against that version (`versions/merge-stale`): a property only this edit changed lands, one only the other write changed stands, and one both changed goes as its merge policy says.

**Tests:** `device/queue.test.ts › sends an edit on the earlier version it says it read, where the copy has caught up since`, `› keeps both where another device changed the property an edit said it read`, `device/folders-placement.test.ts › bases a stale file's edit on the version written in it`.

### `queue-and-verdicts/as-read-bounds`

If a caller queues an update said to be read at version 0 while the copy holds a later version, or at a version later than the one the copy holds, then a device MUST refuse it `invalid`, queueing nothing, but where `queue-and-verdicts/as-read-own-create` sends it on the version its create made or `queue-and-verdicts/waiting-copy-late-save-kept` keeps it as a conflicted copy.

**Reason:** no server mints 0 (`versions/create-claim-none`), and a version the copy has not reached was not read.

**Tests:** `device/queue.test.ts › sends an edit on the earlier version it says it read, where the copy has caught up since`.

### `queue-and-verdicts/as-read-own-create`

When a caller queues an update said to be read at version 0 of an item this device created under the id its create named, and the copy either has yet to settle the server's answer to that create or has held the item ever since it did, a device MUST send it on the version that create made, but where `queue-and-verdicts/waiting-copy-late-save-kept` keeps it as a conflicted copy.

**Reason:** the copy shows its own create at version 0 until the server answers it, so an editor that read the item then read at least what that create made, and the copy cannot tell what more; on that version the server merges the edit (`versions/merge-stale`), or conflicts on it, against anything written since, this device's own later edits and anything a catch-up brought before the create's answer included. A copy that let the item go after settling the answer keeps no record of the create, so an item that left the copy and came back falls under `queue-and-verdicts/as-read-bounds`, as does a create a natural key resolved to an item made elsewhere.

**Tests:** `device/queue.test.ts › sends an edit read at version 0 of its own create on the version that create made`, `› keeps both where another device changed the property an edit read at version 0 of its own create changed`, `› holds an edit read at version 0 of its own create that a catch-up brought before its answer, and sends it on the version that create made`, `› keeps both where another device changed the property an edit read at version 0 of its own create changed before the create was answered`.

### `queue-and-verdicts/as-read-own-create-exact`

When a caller queues an update exact and said to be read at version 0 of an item whose create this device has yet to see answered, and the copy holds a later version, a device MUST queue it on the version that create made with `version_match` `exact`.

**Reason:** the server refuses it `409 version_conflict`, merging none of it, if the item has moved past that version, which a catch-up that brought another device's change before the create's answer has already done (`queue-and-verdicts/exact-update-refused`). Where nothing moved the item, the server takes it.

**Tests:** `device/queue.test.ts › queues an exact edit read at version 0 of its own unanswered create on the version that create made, which the server refuses once another device has changed the item`.

### `queue-and-verdicts/as-read-held-ordinary`

When a caller queues an update said to be read at the version the copy holds, a device MUST queue and move it as it does any update, but where `queue-and-verdicts/own-text-base` sends it on an earlier version.

**Tests:** `device/queue.test.ts › moves an edit said to be read on the version the copy holds onto the answer ahead of it, as any edit`, `device/open-editor-live.test.ts › lands what is typed on text just read, where the event of a write came before its answer`.

### `queue-and-verdicts/as-read-laid-whole`

While an update said to be read at an earlier version waits, a device MUST lay its properties over the item as a merge without moving the version the copy holds.

**Reason:** the copy does not hold the version it was read at, so the edit records nothing it was made against, and a value it carries unchanged since the read shows over what came in meanwhile.

**Tests:** `device/queue.test.ts › sends an edit on the earlier version it says it read, where the copy has caught up since`, `› keeps a whole edit's clear showing through a catch-up, and lays one said to be read earlier over as a merge`.

### `queue-and-verdicts/as-read-never-moved`

When the write ahead of an update said to be read at an earlier version is answered, and the copy did not show that write's values at that version, a device MUST NOT send the update on the answer's version.

**Reason:** moved, it would be taken as made against content it never read.

**Tests:** `device/queue.test.ts › never moves an edit said to be read onto the answer to an edit ahead of it`.

### `queue-and-verdicts/own-text-base`

Where a store follows no folder, when a caller queues an update that is not exact and changes a property for which the copy showed, at the version the update names and since the device last found the server restored, the value of an earlier edit of this device's over another value of the server's, a device MUST base the update on the version and fingerprint that earlier edit names, but where the server's item now holds the value shown or `queue-and-verdicts/own-text-copy` sends the update to a conflicted copy.

**Reason:** the person never saw the server's value at that version, so on that version the server would take the update over it without a word. The earlier edit can have been answered without that value, refused, withdrawn or blocked since, and an editor goes on naming the version it opened the item at. Based where the text was typed, the server keeps both. A restored server uses its version numbers again, for other text.

**Tests:** `device/queue.test.ts › bases what is typed over text the server did not take on the version that text was typed on, where it hides another device's`, `device/open-editor-live.test.ts › keeps another writer's text from what is typed over an older value a whole-form save showed in its place`, `device/grant-recovery.test.ts › holds a later edit while an earlier receipt lacks a grant after catch-up to %s`, `device/server-restored-live.test.ts › keeps what is typed over a restored edit's text in a conflicted copy where another writer changed the text since, and sends it to the item otherwise`, `› lands what is typed on the text a restored server holds at a version that showed this device's own text before`, `device/server-restored-answers-live.test.ts › sends what the person types over an edit offered back, where %s had changed the item since`.

### `queue-and-verdicts/own-text-copy`

Where a store follows no folder, when a caller queues an update said to be read that is not exact, merges its properties and carries nothing else, and a conflicted copy that is neither in the bin nor purged keeps the value an earlier edit of this device's gave a property the update changes, and the copy showed the item only with that value at the version the update names, or that edit was itself said to be read there and its answer gave the item a later version, a device MUST send the whole update to that conflicted copy, on the version the last write sent there made.

**Reason:** the editor goes on from the text the conflicted copy keeps, and names the version it opened for as long as it is open. Sent to the item, its save would replace a value its person never saw or make a conflicted copy for each save. A version does not tell two editors of one device apart: where both opened the item at one version, the later save goes over the earlier one's text on the conflicted copy, whose history keeps it.

**Tests:** `device/open-editor-live.test.ts › sends a save from an editor that showed this device's own text over another writer's to the conflicted copy of that text`, `› keeps every save of an editor that goes on naming the version it opened in one conflicted copy`, `› keeps a save in a new conflicted copy once the one that kept its text is in the bin or purged`, `device/behind-a-create-live.test.ts › keeps a save said to be read at a version the copy no longer shows as a conflicted copy, once the copy is made or the item moves`.

## An edit refused where the item has moved

A caller queues an update exact when its person decided on the item as the copy showed it, such as a move to the feed, and a merge onto what another writer made since would act on something they never saw.

### `queue-and-verdicts/exact-update-sent`

When a caller queues an update exact, a device MUST carry `version_match: exact` in the write, beside the version it is based on, so that every send of the write names both.

**Reason:** the server then refuses the update `409 version_conflict`, merging none of it, once the item has moved past that version, `conflict=auto` included (`versions/exact-match`).

**Tests:** `device/update-exact-live.test.ts › refuses a queued move to the feed once another device has edited the item, which keeps that device's change`, `› lands a queued exact edit where nothing moved the item but this copy's own edit ahead of it`.

### `queue-and-verdicts/exact-update-refused`

When the server answers an update queued exact `409 version_conflict`, other than the edit `device/restored-release-exact` or `device/restored-release-merge` sends, a device MUST give the write the verdict `refused` with the reason `version_conflict`.

**Reason:** blocked, the update would stay laid over the copy, and released, it would meet the same refusal. The answer the write keeps carries the item as the server holds it (`versions/exact-envelope`).

**Tests:** `device/update-exact-live.test.ts › refuses a queued move to the feed once another device has edited the item, which keeps that device's change`.

### `queue-and-verdicts/exact-update-shows-server`

When the server answers an update queued exact `409 version_conflict`, other than the edit `device/restored-release-exact` or `device/restored-release-merge` sends, and a read-back of the item succeeds, a device MUST show the item as that read-back holds it.

**Reason:** a refusal produces no event, so only a read-back tells the copy what the other writer made. Until one succeeds, the copy keeps what it showed (`queue-and-verdicts/refused-read-fails`), and a later drain reads the item again.

**Tests:** `device/update-exact-live.test.ts › refuses a queued move to the feed once another device has edited the item, which keeps that device's change`.

### `queue-and-verdicts/exact-update-held`

If a caller queues an update exact on a version earlier than the one the copy holds, then a device MUST refuse it `version_conflict`, queueing nothing, but where `queue-and-verdicts/as-read-own-create-exact` queues it on the version this device's own unanswered create made.

**Reason:** the copy has already heard of the change the server would refuse it for, so the person can be told before the update is queued. Behind this device's own unanswered create, the copy cannot tell what the item holds beyond that create, so the server decides. A version the copy has not reached is `queue-and-verdicts/as-read-bounds`.

**Tests:** `device/update-exact-live.test.ts › refuses, queueing nothing, an exact edit on a version older than the copy holds`.

### `queue-and-verdicts/laid-update-exact`

When a device lays a waiting update queued exact over a version of the item other than the one it is based on, with no create or update of the item from this device ahead of it that the server has yet to answer, a device MUST NOT change the item.

**Reason:** the server will refuse it there, and a copy that showed it would show the person a change that does not land over what the other writer made.

**Tests:** `device/update-exact-live.test.ts › shows the server's item beneath a waiting exact edit the item has moved past`.

### `queue-and-verdicts/exact-update-behind-own`

When this device's edit of an item is answered `accepted` or `merged` at version N, a device MUST NOT send a later unsent update of the item queued exact on N unless that update is based on N − 1.

**Reason:** N one past what the person saw holds only this device's own edit, while a later N holds another writer's change too, which the server merged and the person never saw.

**Tests:** `device/update-exact-live.test.ts › refuses a queued exact edit behind this copy's own edit that the server merged with another writer's change`, `› lands a queued exact edit where nothing moved the item but this copy's own edit ahead of it`.

## An edit that sends its properties whole

### `queue-and-verdicts/whole-sent-replace`

When a caller queues an update that sends its properties whole, a device MUST send it with `properties_mode` `replace` (`items/update-replace`).

**Tests:** `device/queue.test.ts › sends an edit's properties whole, and shows what it cleared`, `device/folders-frontmatter.test.ts › clears a property whose line was taken out of a versioned file`, `device/fidelity.test.ts › holds the scripted folder door's whole-properties edits, moves and lifecycle to the server's`.

### `queue-and-verdicts/whole-shows-clear`

While an update that sends its properties whole, queued on the version the copy held, waits, a device MUST show the item with each property the update changed set as it sets it, each property it leaves out that it read cleared, and every other property as the item holds it.

**Reason:** a property another device added since the edit was made stays showing through a catch-up.

**Tests:** `device/queue.test.ts › sends an edit's properties whole, and shows what it cleared`, `› keeps a whole edit's clear showing through a catch-up, and lays one said to be read earlier over as a merge`.

### `queue-and-verdicts/whole-moved-onto-answer`

When a device moves an update that sends its properties whole onto the answer to an edit ahead of it, a device MUST send the answer's properties with the update's changes laid over them, and take that answer as what the update was made against for any later move.

**Reason:** a property dropped from a whole edit is one it clears, so a second move keeps what the first answer landed.

**Tests:** `device/queue.test.ts › moves a whole edit onto each answer ahead of it, keeping what each landed`, `device/folders-placement.test.ts › sends a file saved twice as two edits where another machine retitled the note meanwhile`, `device/folders-frontmatter.test.ts › keeps every save of three scanned before one drain`.

## An edit that moves an item

### `queue-and-verdicts/move-sent-as-retype`

When a caller queues an update naming another type or another tier than the item shows, a device MUST send `type` with `retype: true`, and `tier`, in the same body as its properties and the version it is based on (`items/retype` and `items/update-tier`).

**Reason:** a `type` sent without `retype` is a check the server refuses on a mismatch rather than a move.

**Tests:** `device/queue.test.ts › sends a retype and a tier change as an edit`, `device/fidelity.test.ts › matches a retype and a tier move sent as one update`.

### `queue-and-verdicts/move-same-not-sent`

When a caller queues an update naming the type or the tier the item already shows, a device MUST send neither that `type` nor that `tier`.

**Reason:** the drain reads a type or a tier sent in an edit as a move, and lets the item go where its answer is outside the slice.

**Tests:** `device/queue.test.ts › sends no retype naming the type the item already has`, `› sends no tier naming the tier the item already has, and keeps an item held outside the slice`, `› sends neither a retype nor a tier where the edit names neither`.

### `queue-and-verdicts/move-unknown-type`

If a caller queues an update moving an item to a type the copy's catalog does not hold, then a device MUST refuse it `unknown_type`, queueing nothing.

**Tests:** `device/queue.test.ts › refuses a retype to a type the catalog does not hold, before queueing it`.

### `queue-and-verdicts/move-shown-waiting`

While an update moving an item to another type or tier waits, a device MUST show the item at that type and tier over whatever puts the server's item back, a catch-up or the answer to an edit ahead of it.

**Tests:** `device/queue.test.ts › sends a retype and a tier change as an edit`, `› keeps showing a waiting move over the item a catch-up brings`, `› keeps showing a move queued behind an edit once that edit is answered`, `› blocks a move that collides with a write it did not read, keeping it`.

### `queue-and-verdicts/move-answer-held`

When a move is answered, or refused and read back, a device MUST hold the item as the server's answer or read gives it.

**Tests:** `device/queue.test.ts › holds an item moved within the slice to its answer`, `› holds a refused move to the item the server reads back`, `device/late-edit-after-type-move-live.test.ts › lands its own move of the text to the event's field where another device moved the type alone`.

### `queue-and-verdicts/move-out-lets-go`

When the read after an answer or a refusal returns an item outside the copy's slice, a device MUST let the item go, with the edges it draws but those of a type the slice holds whole, unless the item is pinned or a write to it still waits.

**Reason:** the copy lets the item go as a catch-up would on the same item (`device/catch-up-leaves-slice`); an attachment's file item, held outside the slice, is pinned when it is made, so an edit of it keeps it.

**Tests:** `device/queue.test.ts › lets an item go once its retype out of the slice is answered`, `› keeps a pinned item its own answered move takes out of the slice`, `› keeps a pinned item outside the slice when its refused move is read back`, `› keeps the edges of a type held whole on an item its answered move lets go`, `› keeps the edges of a type held whole on an item its refused move, read back, lets go`, `› keeps an item held outside the slice when an edit to it is answered`, `› sends no tier naming the tier the item already has, and keeps an item held outside the slice`.

### `queue-and-verdicts/move-out-stays-out`

When a move ahead has let an item go, a device MUST NOT hold the item again for the answer to, or the refusal of, an edit behind the move.

**Tests:** `device/queue.test.ts › does not put back an item a move answered ahead let go, when an edit behind it is refused`, `› does not put back an item a move answered ahead let go, when an edit behind it is answered`.

## A create that lands on an item the server holds

A create carrying a natural key, a `source` with a `source_id`, lands on the item the key resolves where the server holds one (`items/natural-key-upsert`), whose id is not the one the device minted.

### `queue-and-verdicts/keyed-create-no-id`

When a drain sends a create carrying a natural key whose caller named no id, a device MUST send it without the id the device minted.

**Reason:** the server refuses a body `id` that is not the item the key resolves, so a minted id sent with a key another device's create already landed under is a create refused on every device but the first.

**Tests:** `device/queue.test.ts › sends a create carrying a natural key without the id it minted, and holds the item the answer names`.

### `queue-and-verdicts/plain-create-sends-id`

When a drain sends a create carrying no natural key, a device MUST send it with the id the item has in the copy.

**Reason:** the server keeps an id a create names (`items/create-client-id`), so the item keeps one id before the answer and after it.

**Tests:** `device/queue.test.ts › sends a create carrying a natural key without the id it minted, and holds the item the answer names`, `› sends queued writes in the order they were queued`.

### `queue-and-verdicts/landed-accepted-moves`

When a create is answered with an item under another id than the one it was queued under, a device MUST move the copy onto that item once a fresh read of it succeeds: the item under the minted id goes, and every unsent write that named it names the answered item instead, including a to item in the `edges` of a create waiting unsent.

**Reason:** left alone, each would address an id the server never held, and the copy would hold one item twice.

**Tests:** `device/queue.test.ts › sends a create carrying a natural key without the id it minted, and holds the item the answer names`, `› moves the copy onto the item a create lands on, with every write waiting on it`, `› sends a create drawn to a create accepted onto another item onto that item, with its edge`, `device/verdicts.test.ts › accepted: takes an upsert and a replayed repeat as accepted`.

### `queue-and-verdicts/landed-not-on-catch-up`

While the read that follows a create's answer naming another item has not succeeded, a device MUST keep the item under the minted id and every write that names it, whatever a catch-up brings, but where `device/restored-create-answered-id` says otherwise.

**Reason:** only that read says the key may read the item now; a catch-up that brought the item says nothing of the writes still naming the minted id.

**Tests:** `device/queue.test.ts › moves the copy onto the item a create was answered with only at the read after it, though a catch-up brought that item first`.

### `queue-and-verdicts/landed-reported-item`

When a create's answer moves the copy onto another item, a device MUST report the create's entry with that item in `item_id`.

**Tests:** `device/queue.test.ts › sends a create carrying a natural key without the id it minted, and holds the item the answer names`, `› refuses a create whose natural key names an item, and moves the copy onto that item`.

### `queue-and-verdicts/landed-refused`

When the server refuses a create carrying a natural key `409 version_conflict` or `409 ancestor_unavailable` with `current.id` naming another item than the create's own, a device MUST give it the verdict `refused` with the server's code as its reason, but where `queue-and-verdicts/keyed-create-edges-again` sends it again or `queue-and-verdicts/keyed-create-edges-landed` takes it as landed.

**Reason:** the envelope names the item the key resolved (`versions/create-names-item`), which exists, and the same create sent again meets the same refusal, so there is nothing for a release to send. A blocked create would leave the copy holding one item twice, and an edit of the minted item refused `item_not_found`.

**Tests:** `device/queue.test.ts › refuses a create whose natural key names an item, and moves the copy onto that item`, `› adopts the fresh certified item after a create is refused with version_conflict`.

### `queue-and-verdicts/landed-refused-moves`

When a create carrying a natural key is refused naming another item, a device MUST move the copy onto that item once a fresh read of it succeeds, as `queue-and-verdicts/landed-accepted-moves` says.

**Tests:** `device/queue.test.ts › refuses a create whose natural key names an item, and moves the copy onto that item`, `› adopts the fresh certified item after a create is refused with version_conflict`.

### `queue-and-verdicts/landed-adds-follow`

When a create carrying a natural key is refused naming another item and a fresh read of that item succeeds, a device MUST send onto that item each write waiting on the create that only adds to it: a tag added, an edge made to or from it, an edge's end moved to it, and an item created with an edge to it.

**Tests:** `device/queue.test.ts › refuses the writes behind a landed create that would take from the item, and sends those that add`, `› sends a create drawn to a create refused naming another item onto that item, with its edge`, `› refuses a create whose natural key names an item, and moves the copy onto that item`, `› holds a write made to a refused create's item until a read finds the item its natural key names`, `device/edge-move.test.ts › holds a move onto its own create refused onto an item no read has found yet, and sends it naming that item once found`.

### `queue-and-verdicts/landed-takes-refused`

When a create carrying a natural key is refused naming another item and a fresh read of that item succeeds, a device MUST refuse without sending each write waiting on the create that replaces, removes or moves the item's state: an update, a delete, a restore or a transition, a metadata write, a tag removed, and an extension written or deleted.

**Reason:** each was made against the item this device created; sent to the server's item it would do to another device's item, one this device never read, what was meant for this one.

**Tests:** `device/queue.test.ts › refuses the writes behind a landed create that would take from the item, and sends those that add`, `› refuses a create whose natural key names an item, and moves the copy onto that item`, `› holds a write made to a refused create's item until a read finds the item its natural key names`.

### `queue-and-verdicts/landed-ancestor-read`

When a create carrying a natural key is refused `409 ancestor_unavailable` naming another item, a device MUST hold that item as a read of it by id returns it, so a write made from it next is based on that version.

**Reason:** the version the create read, if any, is one the server no longer holds, which is as good as never read: a write made from the item next replaces content this device never read as the last writer, and nothing here protects that content. Kept as the base instead, a thinned version would have every edit of the item refused the same way.

**Tests:** `device/queue.test.ts › refuses a create whose natural key names an item, and moves the copy onto that item`, `› holds the item a read returns after a create refused ancestor_unavailable, not the item the envelope named`.

### `queue-and-verdicts/landed-target-unreadable`

When the read of the item a refused create's natural key names finds no item the key reads, a device MUST keep the refusal, the item under the minted id and the writes waiting on the create as they are, reading the item again at each later drain until a caller discards the create (`queue-and-verdicts/discard-unlanded-takes-out`).

**Reason:** whether what waits on the create goes to that item or is refused is not known until a read finds the item.

**Tests:** `device/queue.test.ts › preserves a refused create while its natural-key target cannot be read`, `› goes on with the queue while a refused create's natural-key target cannot be read`, `› holds a write made to a refused create's item until a read finds the item its natural key names`.

### `queue-and-verdicts/landed-absent-goes-on`

When the read of the item a refused create's natural key names finds no item the key reads, a device MUST go on to the writes that do not wait on the create, in that drain and in every later one.

**Reason:** an item in the bin, or one the key no longer reads, may never be found again, and the rest of the queue does not wait on it.

**Tests:** `device/queue.test.ts › goes on with the queue while a refused create's natural-key target cannot be read`.

### `queue-and-verdicts/landed-read-retried`

If the read of the item a create landed on meets an environmental failure, then a device MUST keep the create's verdict and refusal count as recorded and read the item again at the next drain, whatever a catch-up brings before it, without sending the create again.

**Reason:** a catch-up that brings the item does not move the copy onto it (`queue-and-verdicts/landed-not-on-catch-up`), so until that read the copy holds one item twice, though nothing else may wait to be sent.

**Tests:** `device/queue.test.ts › reads the item a create landed on again after a failure that clears on its own`, `› moves the copy onto the item a create landed on at the next drain, though a catch-up brought that item and nothing else waits, and asks nothing after`.

### `queue-and-verdicts/landed-read-contract-expires`

If the server answers the read of the item a create landed on `401` naming its contract, then a device MUST expire the copy, keeping the create's verdict and every other queued write as they were.

**Tests:** `device/queue.test.ts › expires the copy without changing a settled receipt when the landed read loses its credential`.

### `queue-and-verdicts/landed-waiting-laid-over`

When the copy moves onto the item a refused create's natural key names, a device MUST lay each write still waiting that moved with it over that item.

**Tests:** `device/queue.test.ts › holds a write still waiting behind a landed create on the item it landed on`.

### `queue-and-verdicts/landed-pin-moves`

When the copy moves onto the item a refused create's natural key names, a device MUST move the pin the create's item held onto that item.

**Reason:** the pin follows the item a create of an item the slice does not take is answered with (`device/pin-holds`), and a refusal naming the item is that answer; left on the minted id, it would hold nothing and the landed item would go at its next event.

**Tests:** `device/queue.test.ts › moves the pin of a create the slice does not hold onto the item a refusal names its natural key under`.

### `queue-and-verdicts/trashed-ack-refused`

When the server answers a create carrying a natural key `2xx` with `acknowledged: true` and the item it names in the bin, a device MUST give it the verdict `refused` with the reason `trashed`.

**Reason:** the server writes nothing for such a create (`items/natural-key-trashed` and `versions/create-trashed-version`). Taken as `accepted`, the copy would move onto an item in the bin and take what the create carried as written, dropped with nothing saying so. A keyed create names no id of its own, so such an answer is never a repeat of this device's earlier create.

**Tests:** `device/queue.test.ts › refuses a create whose natural key names an item somebody trashed, and forgets its item`.

### `queue-and-verdicts/trashed-ack-forgets`

When a create is refused `trashed`, a device MUST let go of the item the create was queued as once the read after the refusal finds no such item on the server.

**Tests:** `device/queue.test.ts › refuses a create whose natural key names an item somebody trashed, and forgets its item`.

### `queue-and-verdicts/trashed-ack-in-bin`

When a create is refused `trashed`, a device MUST report the refusal as about an item in the bin.

**Reason:** an app can then offer to restore the item, as it can for an edit refused for an item in the bin (`queue-and-verdicts/refusal-in-bin`).

**Tests:** `device/queue.test.ts › refuses a create whose natural key names an item somebody trashed, and forgets its item`.

## The tier of a create

### `queue-and-verdicts/create-slice-tier`

When a caller creates an item naming no tier, and its natural key names neither an item the copy holds from the server nor this device's own create still waiting, a device MUST show the create at the tier the copy's slice holds, `library` for a slice of both tiers.

**Reason:** left out, the server gives a new item its credential's `default_tier` (`items/tier-new`), or for a plugin's connector key its mapping's tier (`items/tier-connector`), which need not be the slice's, and the copy would show the item at one tier and get it back at another. In a slice of both, `library` is the tier a create naming none takes on the server.

**Tests:** `device/queue.test.ts › sends a create naming no tier with the tier the slice holds`, `› sends a create naming no tier from a slice of both tiers at the library, and one naming the feed at the feed`, `› asks the server about a create's natural key before it sends it, and sends no tier where an item holds the key`, `device/slice-tiers-live.test.ts › creates offline at each tier in a slice of both, and the server holds each where it was shown`, `› re-saves an item moved to the feed by its natural key from a copy of the library without moving it`.

### `queue-and-verdicts/unkeyed-create-tier`

When a device sends a create that a caller made naming no tier and that carries no `source_id`, a device MUST send it at the tier the copy shows it at.

**Reason:** left out, the server gives the item its credential's `default_tier` (`items/tier-new`) or its mapping's tier (`items/tier-connector`), and the copy would show the item at one tier and get it back at another.

**Tests:** `device/queue.test.ts › sends a create naming no tier with the tier the slice holds`, `› sends a create naming no tier from a slice of both tiers at the library, and one naming the feed at the feed`, `device/slice-tiers-live.test.ts › creates offline at each tier in a slice of both, and the server holds each where it was shown`.

### `queue-and-verdicts/create-named-tier`

When a caller creates an item naming a tier, a device MUST send and show the create at that tier.

**Tests:** `device/queue.test.ts › sends a create naming no tier from a slice of both tiers at the library, and one naming the feed at the feed`, `device/slice-tiers-live.test.ts › creates offline at each tier in a slice of both, and the server holds each where it was shown`.

### `queue-and-verdicts/keyed-create-keeps-tier`

When a caller creates an item naming no tier whose natural key names an item the copy holds from the server, a device MUST send the create with no `tier`, and show it at that item's tier.

**Reason:** the server leaves the tier of an item a key resolves as it stands (`items/tier-upsert`), so an item a person moved to the feed stays there through the next re-save, where a tier sent would move it back.

**Tests:** `device/queue.test.ts › sends no tier with a create whose natural key names an item the copy holds, and shows it at that item's tier`, `device/slice-tiers-live.test.ts › re-saves a feed item by its natural key in a slice of both without moving it`.

### `queue-and-verdicts/keyed-create-own-tier`

When a caller creates an item naming no tier whose natural key names this device's own create still waiting, a device MUST show the create at that create's tier.

**Reason:** if the create ahead is refused, this one makes the item, and it is sent at the tier it is shown at where the server holds no item under the key (`queue-and-verdicts/keyed-create-lookup-none`).

**Tests:** `device/queue.test.ts › sends a create naming no tier whose natural key names its own create still waiting at that create's tier`.

### `queue-and-verdicts/keyed-create-lookup`

When a device first sends a create that a caller made naming no tier, carrying a `source_id` whose natural key names no item the copy holds from the server, a device MUST first ask `POST /items/lookup` whether an item on the server holds that natural key.

**Reason:** a copy holds no item at a tier its slice leaves out, nor one in the bin or of a type outside its slice, so it cannot tell a new key from one naming an item a person moved to the other tier. The keys of several such creates of one type and source are asked together, in requests of at most 500 keys and 256 KiB.

**Tests:** `device/queue.test.ts › asks the server about a create's natural key before it sends it, and sends no tier where an item holds the key`, `› sends a create naming no tier whose natural key names its own create still waiting at that create's tier`, `› looks a create naming no source up under its credential's own, and sends it with no tier where that cannot be learned`, `device/slice-tiers-live.test.ts › re-saves an item moved to the feed by its natural key from a copy of the library without moving it`.

### `queue-and-verdicts/keyed-create-own-source`

When a device looks up the natural key of a create that names no `source`, a device MUST look it up under the `source` that `GET /keys/current` answers for the credential it sends with.

**Reason:** the server stamps a create naming no source with its credential's own (`items/source-own`), so that is the source its natural key falls under. A source is known only for the credential it was read for, at a hydration or a drain, so a create made under another credential is looked up rather than matched to an item held under the first one's source.

**Tests:** `device/queue.test.ts › looks a create naming no source up under its credential's own, and sends it with no tier where that cannot be learned`.

### `queue-and-verdicts/keyed-create-lookup-found`

When the lookup of a create's natural key answers an item, in any state, a device MUST send the create with no `tier`.

**Reason:** the server leaves the tier of an item a key resolves as it stands (`items/tier-upsert`), so an item a person moved to the feed stays there through a re-save from a copy of the library. The copy shows the create at the tier it chose until the answer, and the read-back that follows lets the item go where the slice does not hold its tier.

**Tests:** `device/queue.test.ts › asks the server about a create's natural key before it sends it, and sends no tier where an item holds the key`, `device/slice-tiers-live.test.ts › re-saves an item moved to the feed by its natural key from a copy of the library without moving it`.

### `queue-and-verdicts/keyed-create-lookup-none`

When the lookup of a create's natural key answers no item, a device MUST send the create at the tier the copy shows it at.

**Reason:** left out, the new item would take the credential's `default_tier` (`items/tier-new`) or its mapping's tier (`items/tier-connector`). An item another writer makes under the key between the lookup and the send takes this tier; it is new, so no person has moved it.

**Tests:** `device/queue.test.ts › asks the server about a create's natural key before it sends it, and sends no tier where an item holds the key`, `› sends a create naming no tier whose natural key names its own create still waiting at that create's tier`, `› asks again in halves when a lookup of several keys is refused, and sends a key refused alone with no tier`, `device/slice-tiers-live.test.ts › re-saves an item moved to the feed by its natural key from a copy of the library without moving it`.

### `queue-and-verdicts/keyed-create-lookup-unknown`

If the server refuses the lookup of a create's natural key with a status no retry clears, `400`, `403`, `404` and `413` among them, but for a `400` or `413` to a lookup of more than one key (`queue-and-verdicts/keyed-create-lookup-halves`), or answers it in a shape the device cannot read, or the key names an empty `source` or `source_id`, or `GET /keys/current` will not name the source of a create naming none and no answer has told it (`queue-and-verdicts/keyed-create-source-learned`), then a device MUST send the create with no `tier`.

**Reason:** the copy cannot say whether an item holds the key. Sent with no tier, an item a person placed keeps its tier as it stands (`items/tier-upsert`), and a new item takes the credential's `default_tier` or its mapping's tier (`items/tier-connector`); moving an item a person placed is the harm, and a new item at another tier the lesser one. A refusal that no retry clears would otherwise hold the queue for good.

**Tests:** `device/queue.test.ts › sends a create with no tier where a lookup cannot say whether an item holds its key`, `› asks again in halves when a lookup of several keys is refused, and sends a key refused alone with no tier`, `› looks a create naming no source up under its credential's own, and sends it with no tier where that cannot be learned`.

### `queue-and-verdicts/keyed-create-lookup-halves`

If the server refuses a lookup of more than one natural key `400` or `413`, then a device MUST ask again for each half of those keys.

**Reason:** one key the server refuses, or a body over its cap, refuses the whole request, and the keys beside it would otherwise go without an answer.

**Tests:** `device/queue.test.ts › asks again in halves when a lookup of several keys is refused, and sends a key refused alone with no tier`.

### `queue-and-verdicts/keyed-create-lookup-unanswered`

If the lookup of a create's natural key, or the read of its credential's own source, meets a dropped connection, a read that timed out, a `5xx`, a `408`, a `425`, a `429` or an answer naming no contract, then a device MUST leave the create unsent and uncounted for the next drain.

**Reason:** sent without the answer, the create could move an item a person moved. The body a create is sent with is decided once, before its first send, so a retry under its idempotency key sends the same body (`queue-and-verdicts/sent-write-unchanged`).

**Tests:** `device/queue.test.ts › holds a create whose natural key the server cannot look up now, and sends it once a lookup answers`.

### `queue-and-verdicts/keyed-create-lookup-credential`

If the server answers the lookup of a create's natural key `401` naming its contract, then a device MUST block that create and every other write with no verdict `credential_refused`.

**Reason:** the lookup is the first step of sending the create, and its `401` is that write's, as `queue-and-verdicts/credential-blocks-queue` says of a write. Released, the create is looked up again, since it was never sent.

**Tests:** `device/queue.test.ts › parks the queue when the lookup of a create's natural key refuses the credential`.

### `queue-and-verdicts/keyed-create-edges-lookup`

When a device first sends a create that carries a `source_id` and names `edges`, a device MUST first ask `POST /items/lookup` with `include: ["edges"]` for the item that holds the natural key.

**Reason:** the server replaces the edges of each type such a create names (`items/update-inline-edges-all`), so the device asks which edges stand, whether or not the create names a tier and whether or not the copy holds the item. The keys of several such creates of one type and source are asked together, in requests of at most 100 keys and 256 KiB, since each answer carries up to 50 edges of each type. A create never sent is asked about again in a later drain, and one whose key this device's own write may have moved is asked about again in the same drain. No page carries such a create (`queue-and-verdicts/create-pages`), so a first sync of them sends one request more for each hundred.

**Tests:** `device/create-edges-read-live.test.ts › keeps each edge the copy did not show with a create by natural key, and lands the rest of the create and the edits behind it`, `› takes a create by natural key that names every edge its item holds, with or without another, whether or not the copy holds the item`, `› reads the edges under a natural key again once an edit in the queue ahead has moved another item onto it`.

### `queue-and-verdicts/keyed-create-names-edges`

When a device first sends a create that carries a `source_id` and names `edges`, a device MUST name under `read_edges`, for each edge type the create names, each of the item's edges of that type the lookup gives, by its `id` and `version`, but one `queue-and-verdicts/keyed-create-edge-alone` leaves out.

**Reason:** the server refuses the create `409 version_conflict` where the item holds any other edge of the type (`edges/inline-read-upsert-stale`), one drawn after the lookup among them, so the create never deletes an edge the device has not judged.

**Tests:** `device/create-edges-read-live.test.ts › takes a create by natural key that names every edge its item holds, with or without another, whether or not the copy holds the item`, `› removes an edge the copy showed when a create by natural key left it out`, `› takes a create by natural key behind this device's own writes to the edges it replaces`, `› reads every edge of an item that holds more than one page of them before it sends a create by its natural key`, `› sends a create by natural key whose answer was lost again as it first went, and it is taken`.

### `queue-and-verdicts/keyed-create-keeps-edges`

When a device first sends a create that carries a `source_id` and names `edges`, a device MUST list under `edges`, beside the to items the create names, the to item of each edge the lookup gives of an item out of the bin that the copy did not show the item with, under the same properties and, where the server had answered for the edge shown, the same `id`, when the create was queued, or, on a type that lets a from item hold more than one edge, that an unsent write queued after the create edits or deletes, unless a later create by that key that names edges of the type waits, but one `queue-and-verdicts/keyed-create-edge-alone` leaves out.

**Reason:** a listed edge stays with its `id` and properties (`items/update-inline-edges-keep`), so nobody loses an edge the person never saw, and the rest of the create and the edits behind it land with nobody asked. An edge the copy showed and the create leaves out is removed, but one the person edited or removed after the last such save is left to that later write. An edge the copy held beneath one of this device's own waiting writes counts as shown, and one another writer has changed since does not. An edge under another `id` is another edge, so one this device made after the create stays, though the copy had shown an edge to the same item. An edge that the server has not answered for can stand there under an `id` another writer gave it, so any edge to the same item under the same properties counts as that one, but for one that a create queued later made or may have met: refused as its duplicate, or sent and left unanswered, `blocked` or `dead`, with no write queued after that create that deletes an edge of that type between those items or moves one to other ends and not back. Where the create names no source and the device did not know its credential's when the create was queued, it keeps what the copy showed of each item under the `source_id`, and judges by the one of that source once it is known. A create lands on no item in the bin, and one the server makes in its place takes none of its edges. An edge to an item whose type the credential may not read cannot be listed (`edges/end-to-hidden`), so the server refuses that create `404 item_not_found` and the edge stays.

**Tests:** `device/create-edges-read-live.test.ts › keeps each edge the copy did not show with a create by natural key, and lands the rest of the create and the edits behind it`, `› keeps an edge the copy did not show to an item in the bin`, `› keeps an edge another writer changed since the copy showed it with a create by natural key`, `› removes a link this device made and another client made first, when a create by natural key behind it leaves it out`, `› keeps a link this device made after a create by natural key, though the copy had shown another to the same item and the link's answer is let go before the create lands`, `› keeps a link made after a create by natural key that waits, and after a removal of the link it drew, though the queue is cleared between them`, `› keeps the edges of both devices where two save one natural key offline with different edges`, `› removes an edge it kept with a create by natural key made again once the copy shows it`, `› replaces the edges the copy showed with a create queued before the device knew its key's source`, `device/create-edges-read-live.test.ts › saves an item twice with a key that cannot read the item an unseen edge leads to, and keeps the edge`, `› keeps a link this device moved or wrote on after a create by natural key that leaves it out, on a type that lets the item hold several`, `› keeps in the queue what the person wrote on the link an item held before the last of two creates by natural key, which leave it out`, `› replaces no link another writer moved or wrote on since this device's own change of it, with a create by natural key that leaves it out`.

### `queue-and-verdicts/keyed-create-edge-alone`

If the item holds an edge the copy did not show, of a type that lets a from item hold one edge, and the create names another to item for that type, then a device MUST name that edge neither under `edges` nor under `read_edges`.

**Reason:** the two edges cannot both stand, so the server refuses the create `409 version_conflict` and the item keeps the edge it holds. Once the copy shows that edge, the same create made again, or released where it is blocked, replaces it.

**Tests:** `device/create-edges-read-live.test.ts › refuses a create by natural key whose edge cannot stand beside one the copy did not show, until the copy shows it`.

### `queue-and-verdicts/keyed-create-edges-again`

If the server refuses `409 version_conflict` a create that names `read_edges`, and a fresh lookup gives edges for which the device would name others, then a device MUST send the create again under a fresh idempotency key, naming those, up to three times in a drain.

**Reason:** another writer can draw or change an edge between the lookup and the send. The refusal wrote nothing, and the person has nothing to decide that the device cannot. A create refused for another reason, or with edges the credential cannot read, is given the same edges by the lookup, so it is not sent again.

**Tests:** `device/create-edges-read-live.test.ts › reads the edges again and sends a create by natural key again where another writer draws one after the read, and stops after four sends`.

### `queue-and-verdicts/keyed-create-source-learned`

When the server names no source for a device's credential, and answers a create that carries a `source_id` and names no `source` or `id` with an item, or refuses it `409 version_conflict` naming one, a device MUST look the credential's later creates up under that item's source.

**Reason:** `GET /keys/current` answers no app's token (`keys-and-oauth/current-key-app`), and such a create resolves only an item under the credential's own source (`items/source-own`). A renewed token keeps the source.

**Tests:** `device/create-edges-read-live.test.ts › saves an item by natural key under an app's token, which the server names no source for, keeping the edges the copy did not show`.

### `queue-and-verdicts/keyed-create-edges-unread`

If the server refuses the lookup `queue-and-verdicts/keyed-create-edges-lookup` describes with a status no retry clears, or nothing has told the device the source of a create naming none, then a device MUST name an empty list under `read_edges` for each edge type the create names.

**Reason:** the device cannot say which edges the item holds. The server makes a new item from the create as from any other (`edges/inline-read-create-match`), and refuses one that would replace an edge.

**Tests:** `device/queue.test.ts › names no edge as read in a create that names edges where a lookup cannot say which its item holds`.

### `queue-and-verdicts/keyed-create-edges-landed`

If the server refuses `409 version_conflict` a create that names `read_edges` and was sent before without an answer, and a read of the item the answer names finds each property, tier and own time the create sent, each edge it listed, and none it read and left out, then a device MUST give the create the verdict `accepted`.

**Reason:** the server keeps the answer under an `Idempotency-Key` only for a time (`items/idempotency-expired`). After that, the create meets the edges its own first send drew. An edge another writer has drawn since does not undo it. The server takes no state and no place on an item a create lands on, so neither is compared.

**Tests:** `device/create-edges-read-live.test.ts › accepts a create by natural key sent again once the server keeps no answer under its key, where the item holds what the create sent, and refuses one another writer overtook`.

### `queue-and-verdicts/keyed-create-edges-released`

When a caller releases a create that names `read_edges` and is blocked `conflict_unresolved`, a device MUST send it naming the edges `queue-and-verdicts/keyed-create-names-edges` and `queue-and-verdicts/keyed-create-keeps-edges` give for what the copy shows at the release.

**Reason:** a create that names the `id` of the item its natural key holds is blocked rather than refused. The person who releases it decides on the edges the copy shows them then.

**Tests:** `device/create-edges-read-live.test.ts › refuses a create by natural key whose edge cannot stand beside one the copy did not show, until the copy shows it`.

### `queue-and-verdicts/create-outside-pinned`

When a caller creates an item the copy's slice does not take, by its type, its tier or its slice's query, a device MUST pin it when it is queued.

**Reason:** the copy then holds what it shows through the answer and the event that follow, an attachment's file item of a type outside the slice among them; the pin follows the item as `device/pin-holds` says. A create the copy showed and then let go at its own event reads as saved and then lost.

**Tests:** `device/queue.test.ts › holds a create the slice does not hold through its answer and its event`, `› sends a create naming no tier from a slice of both tiers at the library, and one naming the feed at the feed`, `› pins a create of a type the slice does not take when it is queued`, `device/folders-copy-shrink.test.ts › pins a create the query does not show, and holds it past its echo`.

## Drains that overlap

### `queue-and-verdicts/second-process-no-drain`

If a process asks for a drain of a store that another process holds open as its writer, then a device MUST refuse the drain with `reading_handle`, sending nothing.

**Reason:** a second process opening the store is a reading handle (`device/reader-not-writer`). So no write is sent twice by two drains at once, and each drain reports only the writes it had answered.

**Tests:** `device/queue.test.ts › refuses a drain from a second process while one runs, and sends each write once`.

### `queue-and-verdicts/drains-in-one-process`

When a drain is asked for in a process while another runs on the same store, a device MUST wait for that one to end and then send only what is still unanswered.

**Reason:** two drains at once, an app's after a write and its timer's, would each send every unanswered write: the server answers the repeats from its record, so the data comes out right, but every write costs a request per drain and every drain reports writes another sent.

**Tests:** `device/binding-queue.test.ts › makes a drain asked for while another runs wait for it, and send only what is still unanswered`.

## Local checks of an item's properties

A device checks an item write against the type catalog the copy holds before it changes the copy or the queue, so an item shown as queued never holds a value the type it holds already proves invalid. Permissions, strict mode, uniqueness and recurrence remain the server's to judge, and a type the copy does not hold is `device/unknown-type-write`.

### `queue-and-verdicts/check-refuses-invalid`

If a caller queues an item create or update that leaves out a property its type requires, or changes a property to a value a field of its type refuses, as the held catalog declares the type, then a device MUST refuse it in the `validation` class with the server's code `invalid_properties` and a message naming the property, changing neither the copy nor the queue and sending nothing.

**Tests:** `device/property-validation.test.ts › refuses missing and invalid fields atomically and accepts their boundary neighbours`, `device/property-validation-live.test.ts › matches a real server's field decisions and keeps queued writes across a catalog change`, `device/property-validation.test.ts › judges current merge, replace, retype and version zero while leaving stale results to the server`.

### `queue-and-verdicts/check-as-server`

When a device judges a property value against a field of the held catalog, a device MUST judge the field's kind, enum membership, length in characters, array length, a NUL in a bounded string, and the `url`, `email`, `date`, `datetime` and `thumbnail` rules as the server does (`types.md`).

**Tests:** `device/property-validation-live.test.ts › matches a real server's field decisions and keeps queued writes across a catalog change`, `device/property-validation.test.ts › refuses missing and invalid fields atomically and accepts their boundary neighbours`.

### `queue-and-verdicts/check-array-items`

When a device judges an array property against a field of the held catalog, a device MUST judge each element as a field of the array's `items_type` judges a value, and the elements of `attachments` and `links`, which every type takes, as `object` and `string`.

**Reason:** the server holds an array to its `items_type` (`types/array-items`), and a write the device queued that the server would refuse comes back refused after the person has gone on.

**Tests:** `device/property-validation.test.ts › refuses missing and invalid fields atomically and accepts their boundary neighbours`, `device/property-validation-live.test.ts › matches a real server's field decisions and keeps queued writes across a catalog change`.

### `queue-and-verdicts/check-status-word`

If a caller queues an item create, update or keyed create that would leave the item's status field holding a value that is not a word the held catalog gives the item's type for that field, its own or inherited, and the write is a create that names the value, changes the held item's value, or moves the item to another type, then a device MUST refuse it in the `validation` class with the server's code `invalid_properties` and a message naming the property, changing neither the copy nor the queue and sending nothing.

**Reason:** the server refuses the same write (`types/status-write-refused`).

**Tests:** `device/status-groups.test.ts › refuses a write that changes a status word to one the type does not declare, and not one that leaves a stored word alone`, `› refuses a move into a type that does not declare the item's status word`.

### `queue-and-verdicts/check-status-held`

If an item in the copy holds a value in its status field that its type, as the held catalog declares it, does not declare, then a device MUST NOT refuse an update of the item for that value unless the update changes the field's value or moves the item to another type.

**Reason:** the server takes the same update (`types/status-word-held`), and a synced file sends every property back on any edit.

**Tests:** `device/status-groups.test.ts › refuses a write that changes a status word to one the type does not declare, and not one that leaves a stored word alone`.

### `queue-and-verdicts/check-value-held`

If an item in the copy holds a value in a field that its type, as the held catalog declares it, does not admit, then a device MUST NOT refuse an update of the item for that value unless the update changes the property's value or moves the item to another type.

**Reason:** the server takes the same update (`types/field-tightened-held`), and a synced file sends every property back on any edit. A value is unchanged where it names the same number or the same text, list or object as the held one. A field the item lacks and its type requires is judged on the whole item, whatever the update changes.

**Tests:** `device/property-validation.test.ts › judges a held value its field does not admit only where the edit changes it`.

### `queue-and-verdicts/check-inherited-nearest`

When a device judges a property its type inherits, a device MUST judge it as the nearest type in the chain that declares it declares it, and a status field with every word its chain declares (`types/status-inherit`).

**Reason:** a subtype may redeclare an inherited field required (`types.md`), and a grandchild that declares nothing of its own takes that.

**Tests:** `device/property-validation.test.ts › judges an inherited field as the nearest type in the chain declares it`.

### `queue-and-verdicts/check-accepts`

When a device judges an item write against the held catalog, a device MUST accept a null for a field its type does not require, a property its type does not declare, a string under an annotation-only format, and an array element under an `items_type` that names no field type.

**Reason:** the server's field validator accepts each of them; strict mode on the server can still refuse an undeclared property.

**Tests:** `device/property-validation.test.ts › refuses missing and invalid fields atomically and accepts their boundary neighbours`.

### `queue-and-verdicts/check-current-result`

When an update names the version the copy holds, of an item other than this device's own unanswered create carrying a natural key, a device MUST judge the properties its merge, replace or retype leaves on the item against the type it leaves the item at, a value only where the update changes it (`queue-and-verdicts/check-value-held`).

**Tests:** `device/property-validation.test.ts › judges current merge, replace, retype and version zero while leaving stale results to the server`.

### `queue-and-verdicts/check-stale-supplied`

When an update names an earlier version than the copy holds, or names version 0 of this device's own unanswered create carrying a natural key, a device MUST judge only the values it carries, a value only where it changes the one the copy holds (`queue-and-verdicts/check-value-held`), requiring no field.

**Reason:** only the server holds the version a stale edit was made against and the item an unseen natural key resolves, so only the server can judge what the write leaves.

**Tests:** `device/property-validation.test.ts › judges current merge, replace, retype and version zero while leaving stale results to the server`, `› keeps repeated creates and edits to an unanswered keyed placeholder unresolved`.

### `queue-and-verdicts/check-create-whole`

When a caller queues a create carrying no natural key, a device MUST judge every property of the new item, requiring each field its type requires.

**Tests:** `device/property-validation.test.ts › refuses missing and invalid fields atomically and accepts their boundary neighbours`.

### `queue-and-verdicts/check-known-upsert`

When a caller queues a create whose natural key names an item the copy holds from the server, of the same type, with no version or the version the copy holds, a device MUST judge that item's properties with the create's laid over them, a value only where the create changes it (`queue-and-verdicts/check-value-held`).

**Tests:** `device/property-validation.test.ts › checks known upserts and supplied values on unresolved or stale targets`, `› judges a known upsert by the item it leaves, and a stale or other-type one by what it supplies`.

### `queue-and-verdicts/check-unknown-target`

When a caller queues a create carrying a natural key that does not name an item of the same type the copy holds from the server, at the version the create carries if it carries one, a device MUST judge only the values it carries, a value only where it changes the one the copy holds (`queue-and-verdicts/check-value-held`), requiring no field.

**Reason:** an item the copy has not seen may hold every field the create leaves out.

**Tests:** `device/property-validation.test.ts › checks known upserts and supplied values on unresolved or stale targets`, `› keeps repeated creates and edits to an unanswered keyed placeholder unresolved`, `› judges a known upsert by the item it leaves, and a stale or other-type one by what it supplies`.

### `queue-and-verdicts/catalog-change-kept`

When the catalog changes after a write is queued, a device MUST keep the write, unjudged again, for the server's verdict.

**Reason:** it was admitted against the catalog held when it was queued. A refusal keeps its content and its typed field details (`queue-and-verdicts/clear-keeps-content` and `queue-and-verdicts/refusal-parts`).

**Tests:** `device/property-validation.test.ts › keeps a queued write and its typed server refusal after the server catalog changes`, `device/property-validation-live.test.ts › matches a real server's field decisions and keeps queued writes across a catalog change`.

## A null a create carries

### `queue-and-verdicts/create-null-optional`

When a create carries a null for a field its type declares and does not require, or for `attachments` or `links`, a device MUST hold the new item without that field.

**Reason:** the server makes the item without it (`items/create-null-optional`), and a copy showing the null would show a field the server never holds.

**Tests:** `device/null-properties-live.test.ts › leaves out a create's null on a declared optional field, as the server does`.

### `queue-and-verdicts/create-null-undeclared`

When a create carrying no natural key carries a null for a property its type does not declare, a device MUST hold the new item with that property set to null.

**Reason:** the server holds such a null as a value.

**Tests:** `device/null-properties-live.test.ts › leaves out a create's null on a declared optional field, as the server does`.

## A placement a folder gives way from

### `queue-and-verdicts/folder-gives-way`

When a folder gives way to another machine's placement of a file (`folder-files/placement-give-way-queue`), a device MUST take out of the queue every write to that `in-folder` edge that is not `accepted`, a create refused as a duplicate among them, without a caller's withdraw or discard, other than a write queued after the move it gives way from (`folder-files/placement-give-way-newer-kept`).

**Reason:** the refused create carries only a path the folder chose, from the item's title or where its file sat; the item and the file both stay, and the pull moves the file to the placement the server holds. Kept until discarded, the create would leave a refusal to discard for nearly every item two machines both pulled.

**Tests:** `device/folders-placement.test.ts › follows the placement another Mac made first, and leaves no refusal behind`, `› follows another Mac's move of the same file, giving its own way`, `› keeps a move made after the one it gives way from`.

## A restore by id

### `queue-and-verdicts/restore-by-id`

When a caller restores an item the copy does not hold, a device MUST queue the restore by the item's id.

**Reason:** an item read from the bin (`device/bin-unheld`) is not held, and nor is one the slice never took or a page still to arrive brings, yet the person restoring it is restoring an item the server holds. Queued, the restore waits out a network, a copy that is not whole and a restart as any write does.

**Tests:** `device/bin-live.test.ts › restores an item read from the bin that the copy does not hold`, `device/refill.test.ts › queues a restore of an item it does not hold part way through a first fill, sending it once the copy is whole`, `› queues a restore of an item it does not hold while the copy is stale, sending it once the copy is whole`.

### `queue-and-verdicts/restore-expired-by-id`

While its copy is expired and not stale, when a caller restores an item its copy holds, a device MUST queue the restore by the item's id.

**Reason:** the row such a copy holds was read from a log the server no longer continues, so it gives the restore no version to trust. The next hydration fills the copy from empty and lays the waiting restore over the item where a page brings it (`device/write-laid-over-page`).

**Tests:** `device/refill.test.ts › queues a restore by id while the copy is expired, of an item it holds or not, and sends it once the copy is whole`.

### `queue-and-verdicts/restore-not-entered`

When a caller restores an item the copy does not hold, a device MUST NOT enter the item on the restore alone.

**Reason:** an item entered before the answer would be one the copy holds no read of, and a refusal would leave nothing to put it back to. The item enters by its `item.restored` event where the slice or a pin takes it, and not by the read after the answer (`device/read-back-not-held`).

**Tests:** `device/bin-live.test.ts › restores an item read from the bin that the copy does not hold`, `device/refill.test.ts › queues a restore of an item it does not hold part way through a first fill, sending it once the copy is whole`, `› queues a restore of an item it does not hold while the copy is stale, sending it once the copy is whole`.

### `queue-and-verdicts/restore-once`

If a caller restores an item the copy does not hold, or any item while the copy is expired and not stale, while a restore of it already waits, then a device MUST refuse it `invalid`, queueing nothing.

**Reason:** the bin goes on listing the item until the restore is answered, so a person can ask twice, and the second restore would come back a refusal for an item that was restored.

**Tests:** `device/bin-live.test.ts › restores an item read from the bin that the copy does not hold`, `device/refill.test.ts › queues a restore of an item it does not hold part way through a first fill, sending it once the copy is whole`, `› queues a restore of an item it does not hold while the copy is stale, sending it once the copy is whole`, `› queues a restore by id while the copy is expired, of an item it holds or not, and sends it once the copy is whole`.

## An edit that moves an edge's end

### `queue-and-verdicts/edge-move-one-update`

When a caller edits an edge naming a new from item or a new to item, a device MUST queue the move as one `update_edge` write carrying the end it moves, the properties the edit names and the version the copy holds, never a delete and a create.

**Reason:** the server moves one end of an edge in one write, judged without the edge being moved (`edges/move-to`, `edges/move-from` and `edges/move-cardinality`). A delete and a create are two writes with two verdicts: offline, the delete can be accepted and the create refused, and the end that stays is left with no edge, a child with no parent.

**Tests:** `device/edge-move.test.ts › sends a move as one update of the edge, on the version the copy holds`, `device/edge-move-live.test.ts › re-parents a note offline in one write a real server takes, never leaving it without a parent`.

### `queue-and-verdicts/edge-move-held-end`

When a caller edits an edge naming an end as the copy holds it, a device MUST leave that end out of the update.

**Reason:** the server judges a named end against the edge it holds, which a move still waiting ahead may not leave where the copy shows it: sent, it would ask again for a move the server may refuse, or read as a move of both ends.

**Tests:** `device/edge-move.test.ts › refuses a move the server refuses whatever its items hold, queueing nothing`, `› queues nothing for an edge edit that changes nothing, and sends only the property of one that names the end the edge holds`.

### `queue-and-verdicts/edge-edit-no-change`

When a caller edits an edge naming no property and no end other than the ends the copy holds, a device MUST queue no write.

**Reason:** the server writes an edge whose update names `properties` or moves an end, however little it changes (`edges/update-version` and `edges/update-announced`): the edge's version goes up and `edge.updated` is announced, so another device would see a change that never happened.

**Tests:** `device/edge-move.test.ts › queues nothing for an edge edit that changes nothing, and sends only the property of one that names the end the edge holds`.

### `queue-and-verdicts/edge-move-shown`

While a move of an edge waits, a device MUST show the edge at its new end, read from either end, over whatever puts the server's edge back, a catch-up or the answer to a write ahead of it.

**Reason:** a local read would otherwise show the old parent still drawing a child the person has moved.

**Tests:** `device/edge-move.test.ts › shows a waiting move at its new end from both ends, over the answer to the edit ahead of it`, `device/edge-move-live.test.ts › re-parents a note offline in one write a real server takes, never leaving it without a parent`, `device/catch-up.test.ts › lays its own waiting move of an edge's to item over the server's change to the edge`, `› keeps an edge whose from item moved outside the slice while a move of its own waits`.

### `queue-and-verdicts/edge-move-refused-back`

When the server refuses a move of an edge, a device MUST hold the edge where the server holds it.

**Tests:** `device/edge-move-live.test.ts › puts the edge back at its old parent when the server refuses the move for a cycle`.

### `queue-and-verdicts/edge-from-move-expires`

If the read after the server's answer to a move of an edge's from item or to a change of an item's type finds the reach changed, then a device MUST expire the copy, whatever items the copy holds.

**Reason:** under a source filter each changes the reach by itself (`reach/moves-edge-from-filtered`, `reach/moves-retype-filtered`), and another client can change it before the read. Nothing the server answers tells a device which items the change touched, so the next hydration holds each where the server does. An edit that names the type the item already has moves nothing, and a device queues none (`queue-and-verdicts/move-same-not-sent`, `reach/keeps-same-type`).

**Tests:** `device/edge-move-live.test.ts › re-parents several notes in one drain a real server takes, and one hydration covers them where the key has a source filter`, `device/edge-move.test.ts › sends every move queued and expires the copy once, at the end`, `device/retype-drain.test.ts › sends the writes queued behind it and expires the copy once, at the end`.

### `queue-and-verdicts/edge-from-move-keeps-copy`

When the server takes a move of an edge's from item that a drain sent and the read after the answer finds the reach as it was, a device MUST leave the copy complete.

**Reason:** a key that may send the move reads both from items, so the move alone leaves its reach as it was, except for a plugin's connector key or a key whose source filter names a type (`reach/keeps-edge-from-within`).

**Tests:** `device/edge-move-live.test.ts › re-parents a note offline in one write a real server takes, never leaving it without a parent`, `› re-parents several notes in one drain a real server takes, and keeps the copy`, `› holds a move onto its own unanswered create, and sends it naming the item the create landed on`.

### `queue-and-verdicts/retype-keeps-copy`

When the server takes a change of an item's type that a drain sent and the read after the answer finds the reach as it was, a device MUST leave the copy complete.

**Reason:** a key that may send the change reads both types, so the change alone leaves its reach as it was (`reach/keeps-retype-within`).

**Tests:** `device/reach-live.test.ts › sends the writes queued behind a retype in one drain a real server takes, and keeps the copy`.

### `queue-and-verdicts/edge-from-move-carries-on`

When a device expires the copy for a move of an edge's from item or a change of an item's type, a device MUST send the writes queued behind it in the same drain, each judged as it would have been had the copy not expired.

**Reason:** only the copy is stale; the writes are the person's, and each is judged by the server on the version it names, so stopping at the write would cost a hydration for every move or retype a batch holds.

**Tests:** `device/edge-move.test.ts › sends every move queued and expires the copy once, at the end`, `› judges each write behind the move as it would have been`, `device/edge-move-live.test.ts › re-parents several notes in one drain a real server takes, and one hydration covers them where the key has a source filter`, `device/retype-drain.test.ts › sends the writes queued behind it and expires the copy once, at the end`.

### `queue-and-verdicts/edge-from-move-reads-owed`

While a drain goes on after a move of an edge's from item or a change of an item's type changed the reach, a device MUST leave the read after each answer owed, asking the server for none.

**Reason:** the server refuses each such read under the reach the write changed, and the hydration that follows reads every item again.

**Tests:** `device/edge-move.test.ts › sends every move queued and expires the copy once, at the end`, `› judges each write behind the move as it would have been`, `device/retype-drain.test.ts › sends the writes queued behind it and expires the copy once, at the end`.

### `queue-and-verdicts/edge-from-move-one-expiry`

When a drain has expired the copy under `queue-and-verdicts/edge-from-move-expires`, and ends with no wait, no unavailable server, no credential stop and no write left undelivered, a device MUST end the drain `copy_expired` once, after the last write it sent.

**Reason:** one hydration then covers the batch (`device/reach-changed`).

**Tests:** `device/edge-move.test.ts › sends every move queued and expires the copy once, at the end`, `device/edge-move-live.test.ts › re-parents several notes in one drain a real server takes, and one hydration covers them where the key has a source filter`, `device/retype-drain.test.ts › sends the writes queued behind it and expires the copy once, at the end`.

### `queue-and-verdicts/edge-from-move-report-kept`

If a drain that expired the copy for a move of an edge's from item or a change of an item's type ends with a wait, an unavailable server, a credential stop or a write left undelivered, then a device MUST return the drain's report, with the copy expired.

**Reason:** the report holds what a caller must act on, the wait among it (`queue-and-verdicts/report-retry-after`), and the next call is refused `copy_expired`.

**Tests:** `device/edge-move.test.ts › returns the report with the wait the server asked for, the copy expired`, `device/retype-drain.test.ts › returns the report with the wait the server asked for after a retype, the copy expired`.

### `queue-and-verdicts/edge-from-move-error-wins`

If a drain that expired the copy for a move of an edge's from item or a change of an item's type ends in an error of its own, a redirect or a stop among them, then a device MUST end the drain with that error, leaving the copy expired.

**Reason:** a stop ends the call `canceled` (`device/stop-canceled`) whatever else the drain learned; the expiry then shows as the copy's state and as the refusal of the next call.

**Tests:** `device/edge-move.test.ts › ends with the error of its own where a redirect meets the drain after the move`, `› ends canceled where a stop meets the drain after the move, the copy expired`, `device/retype-drain.test.ts › ends with the error of its own where a redirect meets the drain after a retype, the copy expired`.

### `queue-and-verdicts/edge-from-move-refused-keeps-copy`

If the server refuses every move of an edge's from item and every change of an item's type a drain sends, then a device MUST NOT expire the copy on account of those writes.

**Reason:** a refused write changes nothing on the server, so its reach stands (`reach/keeps-on-rollback`). A change made by another client is met by the rule that ends the drain (`queue-and-verdicts/reach-change-ends-drain`).

**Tests:** `device/edge-move.test.ts › leaves the copy current where the server refuses every move`, `device/retype-drain.test.ts › leaves the copy current where the server refuses every retype`.

### `queue-and-verdicts/reach-change-ends-drain`

If a drain meets a changed reach anywhere but in the read after the answer it has just had to a move of an edge's from item or to a change of an item's type, then a device MUST end the drain `copy_expired` at once, sending no further write.

**Reason:** a change met in the read after such a write is taken as that write's, so the writes behind it still go; a change from any other cause, or met by a read an earlier drain left owed, is news the drain had no part in, and the caller learns of it before more is sent.

**Tests:** `device/edge-move.test.ts › ends at once where the read of a write that moves no from item meets a changed reach`, `› ends at once where a read owed from an earlier drain meets a changed reach`, `› expires the copy where another client changed the reach during a drain whose moves were all refused`, `device/retype-drain.test.ts › ends at once where the read of an edit that retypes nothing meets a changed reach`, `› expires the copy where another client changed the reach during a drain whose retypes were all refused`.

### `queue-and-verdicts/edge-move-waits-new-end`

When a caller moves an edge's end to an item of this device's own create that has no verdict, is `blocked` or `dead`, or was refused onto an item its natural key names that no read has found yet, a device MUST name that create in the move's `depends_on`.

**Reason:** the server holds no such item and would refuse the move `404 item_not_found`; a refused create refuses the move with it, and the edge stays at its old end.

**Tests:** `device/edge-move-live.test.ts › holds a move onto its own unanswered create, and sends it naming the item the create landed on`, `device/edge-move.test.ts › holds a move onto its own create refused onto an item no read has found yet, and sends it naming that item once found`.

### `queue-and-verdicts/edge-move-names-landed`

When the create a waiting move names as its new end is answered with another item, or is refused onto another item its natural key names that a read then finds, a device MUST send the move naming that item.

**Reason:** a create carrying a natural key lands on the item its key resolves, whose id is not the one the device minted, and a move still naming the minted id would be refused for an item the server never made.

**Tests:** `device/edge-move-live.test.ts › holds a move onto its own unanswered create, and sends it naming the item the create landed on`, `device/edge-move.test.ts › holds a move onto its own create refused onto an item no read has found yet, and sends it naming that item once found`.

### `queue-and-verdicts/edge-move-always-refused`

If an edge edit moves both ends, or moves an end of a type whose end that stays may hold more than one edge of it where the held catalog names that type, then a device MUST refuse it in the `validation` class carrying the server's code `validation_error`, queueing nothing.

**Reason:** the server refuses either body `400 validation_error` whatever its items hold (`edges/move-many` and `edges/move-both-ends`). A refusal that turns on items the copy holds is the copy's to give (`queue-and-verdicts/edge-endpoint-refused` to `queue-and-verdicts/edge-judged-held`); a new end the copy does not hold is left to the server.

**Tests:** `device/edge-move.test.ts › refuses a move the server refuses whatever its items hold, queueing nothing`.

### `queue-and-verdicts/edge-self-loop`

If an edge create or an edge move would leave the edge running from an item to itself, then a device MUST refuse it in the `validation` class carrying the server's code `edge_cycle` and the server's `details` for it other than `log_head`, the `edge_type`, queueing nothing.

**Reason:** the server refuses a self-loop `400 edge_cycle` on every edge type, because one edge closes it (`edges/cycle-self-loop` and `edges/move-cycle-self`).

**Tests:** `device/edge-move.test.ts › refuses a move the server refuses whatever its items hold, queueing nothing`, `device/edge-checks-live.test.ts › refuses locally an edge that closes a cycle through edges the copy holds, with the server's code`, `› refuses an inline edge of a create and a move of an edge as the server refuses them`.

## An edge the server would refuse

A device judges an edge write from the catalog, items and edges its copy holds, as the server judges it, so a caller offline learns of a refusal when it writes and not at the next drain. An edge write here is an edge create, a move of an edge's end and an inline edge of an item create. A device judges from its copy rather than at a place in the server's event log, so it has no `log_head` to name (`edges/create-refused-log-head`).

### `queue-and-verdicts/edge-endpoint-refused`

If an edge write would leave an end the copy holds, or the item a create makes, of a type that the held catalog says the edge type does not admit at that end, by type, by a type above it or by a role it plays (`edges/endpoint-from`, `edges/endpoint-to` and `edges/endpoint-subtype`), then a device MUST refuse it in the `validation` class carrying the server's code `edge_constraint_violation` and the server's `details` for it other than `log_head`, the `edge_type`, the end's `from_type` or `to_type` and the `allowed` constraints, queueing nothing.

**Tests:** `device/edge-checks-live.test.ts › refuses locally each edge the server refuses for its ends, with the server's code`, `› refuses an inline edge of a create and a move of an edge as the server refuses them`.

### `queue-and-verdicts/edge-nesting-refused`

If an edge write would leave an edge of a type the held catalog marks `flat` running from an end the copy holds, or from the item a create makes, whose type the edge type's `to_type_constraints` admit (`edges/collection-no-nesting`), then a device MUST refuse it in the `validation` class carrying the server's code `edge_constraint_violation` and the server's `details` for it other than `log_head`, `details.constraint` `nesting` with the `edge_type`, `from_id` and `from_type`, queueing nothing.

**Tests:** `device/edge-checks-live.test.ts › refuses locally each edge the server refuses for its ends, with the server's code`, `› refuses an inline edge of a create and a move of an edge as the server refuses them`.

### `queue-and-verdicts/edge-end-in-bin-refused`

If an edge write would leave its from end at an item the copy holds in the bin, or its to end at such an item where the held catalog gives the edge type a `cascade_on_delete` other than `with-hosts`, then a device MUST refuse it in the `not_found` class carrying the server's code `item_not_found`, queueing nothing.

**Reason:** the server answers such an end as it answers one no item holds (`edges/create-end-in-bin` and `edges/move-end-in-bin`). A copy that still shows an item in the bin after another writer restored it refuses too, as it refuses any write it judges from its copy; the write can be made again once the copy hears of the restore.

**Tests:** `device/edge-checks-live.test.ts › refuses locally each edge the server refuses for its ends, with the server's code`.

### `queue-and-verdicts/edge-part-late-queued`

When an edge write would leave an edge of a type the held catalog gives `cascade_on_delete` `with-hosts` from an item out of the bin to an item the copy holds in the bin, a device MUST NOT refuse it for that end's being in the bin.

**Reason:** the server writes such an edge, a part that arrives late, and moves the part into the bin with its host (`edges/parts-late-accepted` and `edges/parts-late-binned`), so a comment or a file written offline is not lost to its host's trash.

**Tests:** `device/edge-checks-live.test.ts › queues a comment on a host the copy holds in the bin, which the server takes into the bin with its host`.

### `queue-and-verdicts/edge-duplicate-refused`

If an edge write would leave a second edge of one type between one from item and one to item, beside an edge the copy holds or another inline edge of the same item create, then a device MUST refuse it in the `validation` class carrying the server's code `edge_constraint_violation` and the server's `details` for it other than `log_head`, `details.constraint` `duplicate` with the `edge_type`, `from_id` and `to_id`, queueing nothing.

**Reason:** the server refuses a second edge of a triple (`edges/create-duplicate`), and `details.constraint` is how an idempotent writer tells a duplicate, which it may treat as success, from a full end. An edge create that names the id of the edge the copy holds with that triple is not a second edge, since the server acknowledges it by its id (`edges/id-repeat`).

**Tests:** `device/edge-checks-live.test.ts › refuses locally a duplicate, and an edge onto each end a cardinality holds to one, with the server's code`, `› counts an edge waiting to be sent, and frees the end a waiting delete leaves, as the server does once they reach it`.

### `queue-and-verdicts/edge-cardinality-refused`

If an edge write would leave a second edge of a type at an end the held catalog holds that type to one edge at, beside an edge the copy holds or another inline edge of the same item create, then a device MUST refuse it in the `validation` class carrying the server's code `edge_constraint_violation` and the server's `details` for it other than `log_head`, `details.constraint` `cardinality` with the `edge_type` and the full end's `from_id` or `to_id`, queueing nothing.

**Reason:** the server holds the from item of a `one-to-one` or `many-to-one` type to one outbound edge and the to item of a `one-to-one` or `one-to-many` type to one inbound edge (`edges/card-from-held`, `edges/card-to-held`, `edges/card-inline` and `edges/move-cardinality`). A move does not count the edge it moves. An item create does not count the edges of a type it names that the item it lands on holds, since the server replaces them.

**Tests:** `device/edge-checks-live.test.ts › refuses locally a duplicate, and an edge onto each end a cardinality holds to one, with the server's code`, `› counts an edge waiting to be sent, and frees the end a waiting delete leaves, as the server does once they reach it`, `› refuses a move onto a full end, checked or made, and finds nothing against a move onto the edge's own end`.

### `queue-and-verdicts/edge-counted-as-sent`

When a device judges a duplicate, cardinality, a cycle or a move of an item to another type, a device MUST count the edges as the server will hold them once the writes waiting ahead reach it: an edge a waiting create or move makes where that write leaves it, no edge a waiting delete removes, and, while a write the server refused still owes the read of its edge or of its item, no edge that write shows, being the edge of a refused edge create, move or other edge edit, or an inline edge of a refused item create.

**Reason:** the writes ahead of an edge write reach the server first, so a waiting delete frees the end it leaves. The copy shows a refused write's effect until the read of the server's edge lands (`queue-and-verdicts/refused-read-fails`), and the server does not hold that effect: counting it could refuse a write the server takes, while leaving it out can only let through a write the server may refuse, which is kept with its verdict. Once the read lands, the copy shows the server's edge and counts it as it is, so a later write of the same edge counts again.

**Tests:** `device/edge-checks-live.test.ts › counts an edge waiting to be sent, and frees the end a waiting delete leaves, as the server does once they reach it`, `› does not count an edge whose create the server refused`.

### `queue-and-verdicts/edge-refusal-order`

When an edge write breaks more than one of the rules in this section, a device MUST give the refusal the server gives first: an end in the bin, an end's type or nesting, then a duplicate, then cardinality, then a cycle.

**Reason:** the server judges an edge in that order (`edges/create-order`), so a device that checks first gives the same answer the write would meet.

**Tests:** `device/edge-checks-live.test.ts › answers a duplicate before a full end, and a full end before a cycle, as the server does`.

### `queue-and-verdicts/edge-cycle-refused`

If an edge write would leave an edge of a type the held catalog marks `acyclic` closing a cycle through other edges of that type the copy holds, its own waiting writes among them, then a device MUST refuse it in the `validation` class carrying the server's code `edge_cycle` and the server's `details` for it other than `log_head`, the `edge_type`, `from_id` and `to_id`, queueing nothing.

**Reason:** the server refuses such an edge `400 edge_cycle` (`edges/cycle` and `edges/move-cycle`), and every edge the copy holds is one the server holds or one the copy will send before it.

**Tests:** `device/edge-checks-live.test.ts › refuses locally an edge that closes a cycle through edges the copy holds, with the server's code`, `› refuses an inline edge of a create and a move of an edge as the server refuses them`.

### `queue-and-verdicts/edge-parts-cycle-refused`

If an edge write of a type the held catalog gives `cascade_on_delete` `with-hosts` would close a cycle through `with-hosts` edges of any type the copy holds, its own waiting writes among them, then a device MUST refuse it in the `validation` class carrying the server's code `edge_cycle` and the server's `details` for it other than `log_head`, the `edge_type`, `from_id` and `to_id`, queueing nothing.

**Reason:** the server refuses such an edge `400 edge_cycle` (`edges/parts-cycle`), and every edge the copy holds is one the server holds or one the copy will send before it.

**Tests:** `device/edge-checks-live.test.ts › refuses locally an edge that would make an item a part of its own part, across edge types, with the server's code`.

### `queue-and-verdicts/edge-judged-held`

Where the copy does not hold the edge type, the type of an end, an end, or an edge that a cycle runs through, a device MUST queue an edge write for the server to judge rather than refuse it for what the copy does not hold.

**Reason:** a slice holds part of the server, so the server stays the judge; refusing on a guess would refuse writes the server takes. A write queued this way and refused by the server is kept with its verdict, as any other refused write is.

**Tests:** `device/edge-checks-live.test.ts › queues an edge whose cycle closes through an edge outside the copy, and the server refuses it`, `device/edge-move-live.test.ts › puts the edge back at its old parent when the server refuses the move for a cycle`.

### `queue-and-verdicts/retype-edge-refused`

If an item update moves an item to a type that an edge the copy holds at the item would not admit, at either end or as nesting (`edges/retype-endpoint` and `edges/retype-nesting`), then a device MUST refuse it in the `validation` class carrying the server's code `edge_constraint_violation` and the server's `details` for it, queueing nothing.

**Tests:** `device/edge-checks-live.test.ts › refuses locally a move to a type an edge at the item does not admit, with the server's code`.

### `queue-and-verdicts/edge-check`

When a caller asks whether an edge can be written, or whether one end of an edge it holds can be moved to an item, a device MUST answer with the refusal the edge create or the move would give, whatever version the move would carry, or that it finds none, without queuing anything.

**Reason:** an app can disable a control before the person tries it, such as a drop target that would give an item a second parent, and learns of a refusal without a write to undo. A move onto the end the edge holds already changes nothing, so the device finds nothing against it.

**Tests:** `device/edge-checks-live.test.ts › refuses locally each edge the server refuses for its ends, with the server's code`, `› refuses an inline edge of a create and a move of an edge as the server refuses them`, `› refuses a move onto a full end, checked or made, and finds nothing against a move onto the edge's own end`.
