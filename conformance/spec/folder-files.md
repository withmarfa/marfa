# Files on disk

A folder is a `system.folder` item on the instance, with its settings, query and ID. A directory is a place on a machine's disk that follows a folder, with a working copy and a queue. A statement about what a device does on disk says directory; one about what the instance holds says folder. The device and queue rules also apply (`device.md`, `queue-and-verdicts.md`).

This chapter holds what a file on disk is to a folder: its identity and placement, how a folder writes, recovers and deletes files, how it treats paths and links, and how it treats a file another directory on the machine holds.

What Marfa promises for a synced directory is short. Each promise names the statements that carry it.

Marfa always:

- **Keeps a change it hasn't sent** until the server takes it or the person drops it (`queue-and-verdicts/queue-survives-restart`, `queue-and-verdicts/rehydration-keeps-queue`, `queue-and-verdicts/clear-keeps-content`, `folder-sync/pull-keeps-unsent-edit`, `folder-files/departed-unsent-edit-kept`).
- **Keeps a copy of text it replaces:** in the file (`folder-files/write-editor-race`, `folder-files/write-displaced-put-back`), in a conflicted copy (`folder-files/unproven-different-copy`, `versions/copy-written`) or in the item's history (`versions/snapshot-written`), which the server thins as it ages (`housekeeping/thinning-policy`).
- **Moves a deleted file's item to the bin** on a computer with one synced directory (`folder-files/missing-file-trashed`), or holds the file and says why (`folder-files/missing-file-held-reported`). Where the computer has another synced directory, or still remembers one that it had (`folder-files/unlisted-missing-deferred`), every deleted file is held until the person settles it with `marfa folders held` (`folder-files/missing-file-held`). A directory that the person removed is remembered until the next whole pass ends (`folder-files/removed-folder-dropped`), and one that's gone until the person tells Marfa to forget it (`folder-files/forget-remembered`). A large removal waits for the owner (`folder-guards/removal-threshold`, `folder-guards/disk-removal-paused-deletions-unsent`).
- **Says "in step" only when that's true** (`folder-guards/status-files`, `folder-sync/report-full-success`, `folder-documents/refused-edit-status`), and tells the owner when a directory reports that it can't sync, in `folders status` (`folder-sync/status-unavailable`) and in `marfa attention` (`folder-sync/report-unavailable`, `instance/attention-concerns`). A computer that sends no report, such as one that's off or whose sign-in ended, shows only by the age of its last one (`folder-status/read`).
- **Stops a folder once it finds that its server was put back to an earlier copy,** and says how to go on (`folder-setup/restored-stops`, `folder-setup/restored-nothing-sent`, `folder-setup/restored-said`).

Marfa doesn't promise:

- Which name or place wins when two computers change one file at the same time.
- That nobody sees a conflicted copy that wasn't needed. A file that moves between two directories with an unsent change keeps both texts.
- What `device.md` lists under "A server restored to an earlier point". It names the three cases in which text can go without a notice.

In every other case a device keeps both texts, or stops and says so.

## File identity

### `folder-files/markdown-extensions`

When a file with a `.md` or `.markdown` extension in any letter case is not bound to a file item, a device MUST read its Markdown metadata.

**Tests:** `device/folders-identity.test.ts › reads the id of a Markdown file whatever the case of its extension`, `device/folders-placement.test.ts › reads a new note written where a moved file item was as a note`.

### `folder-files/id-rename`

When a Markdown file moves with its `marfa_id` line intact and no stronger binding identifies another item, a device MUST retain the named item.

**Tests:** `device/folders-identity.test.ts › follows a rename by the id the file carries, and sends no edit of the item for it`.

### `folder-files/id-missing-binding`

When a bound file is saved without its `marfa_id` line, a device MUST retain its item by its existing identity or path binding.

**Tests:** `device/folders-identity.test.ts › keeps the item when a save drops the id line`, `device/folders-identity.test.ts › keeps a binding for every file after a swap that also edits both`.

### `folder-files/id-minted`

When an unbound document has no usable item ID, a device MUST create it under a newly minted ID without a natural key or version.

**Tests:** `device/folders-identity.test.ts › creates a file under the device's id and writes the id back once it lands`.

### `folder-files/id-after-create`

When a document's create lands, its bytes have not changed since scan and no program holds it open for writing, a device MUST write the accepted `marfa_id` into the file.

**Tests:** `device/folders-identity.test.ts › creates a file under the device's id and writes the id back once it lands`, `device/folders-open-writer.test.ts › writes the id into a new file once the program writing it closes it`.

### `folder-files/id-before-create`

While a document's create is unanswered, a device MUST preserve its existing file bytes.

**Tests:** `device/folders-identity.test.ts › creates a file under the device's id and writes the id back once it lands`.

### `folder-files/id-concurrent-save`

When a file changes after scan, a device MUST preserve the later save rather than writing metadata over it.

**Tests:** `device/folders-identity.test.ts › does not write back into a file changed since its scan`.

### `folder-files/id-not-property`

When a device sends a document create or edit, a device MUST omit `marfa_id` from the item properties.

**Tests:** `device/folders-identity.test.ts › keeps its id line out of what it sends the server`.

### `folder-files/id-removal-no-edit`

When a save only removes `marfa_id`, a device MUST NOT send an item edit.

**Tests:** `device/folders-identity.test.ts › sends nothing for a save that only drops the id line`.

### `folder-files/id-removal-restored`

When a save only removes `marfa_id`, a device MUST restore the ID line at the next pull.

**Tests:** `device/folders-identity.test.ts › sends nothing for a save that only drops the id line`.

### `folder-files/id-checkout`

When an unbound Markdown file names an existing document in the copy that no other file is bound to, a device MUST judge the file against that item as `folder-files/unproven-same-adopted`, `folder-files/unproven-behind` and `folder-files/unproven-different-copy` give, never sending it as an edit of the item.

**Reason:** an unbound file has no record, so its base is unproven whatever its `marfa_version` line names. A file that names an item another file is bound to is a copy of that file, and becomes a new item (`folder-files/copy-new-item`). Another directory on this machine lends its record only to its own file: one moved from it (`folder-files/moved-refused-change`) or, where both follow one folder, one holding the bytes it recorded. Any other file naming the item is judged, though that directory's record proves its own file.

**Tests:** `device/folders-identity.test.ts › keeps a checked-out file that differs from the item its id names as a conflicted copy of it, and sends nothing for one in step`, `device/folders-unproven.test.ts › adopts a file whose text equals the item's current text, whatever version it names, and sends nothing`, `device/folders-unproven-copies.test.ts › judges a file put into another directory of the folder on this Mac before its first pull, and neither replaces the item nor removes its tags`, `cli/folder-instance-changed.test.ts › sends a directory's unsent changes to the instance a backup was restored into, with marfa commands alone and no item twice`.

### `folder-files/id-vacated-path`

When a renamed file leaves its old path to a newly created file in the same scan, a device MUST create a separate item for the new file.

**Tests:** `device/folders-identity.test.ts › does not write a new file's body onto the item whose name it took`.

### `folder-files/atomic-editor-save`

When an editor replaces a bound file at the same path, a device MUST treat its changed content as an edit of the same item.

**Tests:** `device/folders-identity.test.ts › keeps an agent's whole-file rewrite the same item`.

### `folder-files/atomic-editor-unchanged`

When an editor replaces a bound file with equivalent content at the same path, a device MUST NOT create or edit an item for the replacement.

**Tests:** `device/folders-identity.test.ts › keeps an unchanged rewrite the same item`.

### `folder-files/atomic-editor-follow`

When an editor replaces a bound file at the same path and then renames it, a device MUST follow the replacement as the same item.

**Tests:** `device/folders-identity.test.ts › keeps an unchanged rewrite the same item`.

### `folder-files/copy-binding-precedence`

When files in one directory claim the same item ID, a device MUST prefer the file identified by the existing binding.

**Tests:** `device/folders-identity.test.ts › keeps the id with the file its binding names`, `device/folders-identity.test.ts › keeps the id with the original an editor saved without its line, over a copy carrying it`.

### `folder-files/copy-older-precedence`

When unbound files claim the same item ID and have distinct birth times, a device MUST prefer the file with the earlier birth time.

**Tests:** `device/folders-identity.test.ts › keeps the id with the older of two unbound files that carry it`.

### `folder-files/copy-new-item`

When a file copies another file's item ID, a device MUST create a separate item for the copy under a fresh ID, unless it is an old buffer of that item's file as `folder-documents/moved-save-taken` says.

**Tests:** `device/folders-identity.test.ts › makes a copy a new item with a fresh id`, `device/folders-placement.test.ts › makes a later copy at the old name a new item, and leaves the note as it was`.

### `folder-files/id-line-names-other-note`

When a file at the path of a file bound to one item, or carrying that file's identity, carries the ID line of another item, well-formed or not, a device MUST NOT send the file as an edit of the bound item, unless the bound item is a conflicted copy of the named item (`folder-files/unproven-copy-bound`), an item made in the directory from that file whose ID a pull has not yet written into it (`folder-files/copy-new-item`), or an item that traded files with the named item: the named item is bound in the directory, another file is at its path or carries its file's identity, no other file carries its ID or carries its file's identity with no other ID line, and either the file at its path carries the bound item's ID or the file does not carry the bound item's file's identity.

**Reason:** the ID line says whose file it is. A program saving an old buffer of one note over another note's file would otherwise replace the other note's text, with no flag, on every computer. A copy is a duplicate the person can delete; a replaced text is lost. A file that names an item the folder holds, whose own file is gone, is that item's own file arriving, such as a file moved over another from another directory of the folder (`folder-files/unproven-copy-moved-over`), and the rules for a moved file judge it. A conflicted copy, and a copy whose ID a pull has not yet written, still name the original, even once the server has taken the copy, so a later scan would otherwise judge each again and make another copy. Two notes that trade files, through new files or with `cp` over one in place, each have the other's file, so neither file is a copy. A save in place over the bound item's file is no trade, even where the named item's own file lost its ID line.

**Tests:** `device/folders-placement.test.ts › makes a copy of an old buffer whose version line is newer than the note's, and keeps the other note and its file`, `device/folders-placement.test.ts › makes a copy of a note's file the person copied over another note's file, and gives the other note its file again`, `device/folders-placement.test.ts › swaps two notes' names through new files, and makes no copy of either`, `device/folders-placement.test.ts › trades two notes' texts when a program swaps their files with cp over one in place, and makes no copy of either`, `device/folders-placement.test.ts › makes a copy of an old buffer of a note another client put in the bin, and keeps the other note's text and file`, `device/folders-placement.test.ts › makes a copy of an old buffer of a note that left the folder, and keeps the other note's text and file`, `device/folders-placement.test.ts › makes a copy of a file naming a note the copy never held, saved over another note's file, and asks the server nothing`.

### `folder-files/id-line-names-other-note-judged-here`

When a file at the path of a file bound to one item, or carrying that file's identity, carries the ID line of another item, and no exception of `folder-files/id-line-names-other-note` applies, a device MUST judge whose the file is from what its copy holds, without reading the named item from the server, and make the file a new item when the copy does not hold that item, the item is in the bin, or the folder's query does not hold it.

**Reason:** a read the server answers slowly, or not at all, would leave the file between two notes, and a device that holds only part of the store cannot tell a note that left the folder from one it never held. A copy keeps every text, and the person can delete it.

**Tests:** `device/folders-placement.test.ts › makes a copy of an old buffer of a note that left the folder, and keeps the other note's text and file`, `device/folders-placement.test.ts › makes a copy of a file naming a note the copy never held, saved over another note's file, and asks the server nothing`.

### `folder-files/replaced-file-written-again`

When a file saved over the file of an item is taken as another item's, a device MUST write the item's file again, at its path where that is free and otherwise at the first free numbered name beside it as `folder-files/placement-collision-number` numbers it.

**Reason:** the item holds its text on the server and on every other computer, and a file the program overwrote is no reason to lose it.

**Tests:** `device/folders-placement.test.ts › takes an old buffer of a note moved %s as that note's save when another note took its path, and keeps the other note and its file (%s)`, `device/folders-placement.test.ts › makes a copy of a note's file the person copied over another note's file, and gives the other note its file again`, `device/folders-placement.test.ts › holds an old buffer saved over another note's file while the moved note holds an unsent edit, and gives the other note its file again`, `device/folders-placement.test.ts › gives the other note a numbered file when a second old buffer is held at its path before its file is written`, `device/folders-placement.test.ts › gives the other note its file in the push after a send-only run held an old buffer, and sends nothing for it once the buffer is deleted`, `device/folders-placement.test.ts › makes a copy of an old buffer of a note another client put in the bin, and keeps the other note's text and file`.

### `folder-files/replaced-file-none-free`

If a device would write an item's file again beside its path under `folder-files/replaced-file-written-again` and every name numbered from 2 to 10001 beside the path is excluded by the folder lists or taken by another file or placement, then a device MUST leave the item's placement edge at its path.

**Reason:** the item then waits, unwritten, for its path or a number to come free, and the file at the path stays the person's.

**Tests:** `device/folders-placement.test.ts › keeps the other note's placement where a held old buffer is at its path and no numbered name beside it is free`.

### `folder-files/replaced-file-name-followed`

When another computer writes an item's file again at a numbered name because a file saved over its file stays at its path, a device MUST move the item's file to that numbered name.

**Reason:** the name is the item's placement, which every computer follows as it follows `folder-files/placement-collision-number`. The item keeps the numbered name when the saved file goes away, because moving it back would add a second way of naming a file for a rare case.

**Tests:** `device/folders-placement.test.ts › follows, on another Mac, the numbered name a note's file is written again at beside a held old buffer`.

### `folder-files/replaced-file-stop`

If a device stops after a file saved over the file of an item is kept as another item's, then a device MUST write the item's file again once it runs.

**Reason:** a stop between the steps must leave the item a way to its file, or it would stay without one.

**Tests:** `device/folders-placement.test.ts › keeps the other note's file through a stop while a copy is made over it`, `device/folders-placement.test.ts › keeps the other note's file through a stop while an old buffer is held beside it`.

### `folder-files/replaced-file-not-missing`

When a file saved over the file of an item is taken as another item's, a device MUST NOT count the item's file missing.

**Reason:** a missing file is deleted once the grace for a rename is over, and the item would go to the bin though the person never meant to delete it.

**Tests:** `device/folders-placement.test.ts › counts nothing missing when it is cut off after taking an old buffer saved over another note's file`, `device/folders-placement.test.ts › gives the other note its file in the push after a send-only run held an old buffer, and sends nothing for it once the buffer is deleted`, `device/folders-placement.test.ts › follows, on another Mac, an old buffer taken over another note's file, and loses neither note`.

### `folder-files/copy-write-id`

When a copied document's create lands, a device MUST write the fresh ID into the copy.

**Tests:** `device/folders-identity.test.ts › makes a copy a new item with a fresh id`.

### `folder-files/copy-binding-kept`

While a copy still carries its original's ID line after its own create lands, a device MUST retain the copy's own binding even if the original file disappears.

**Tests:** `device/folders-identity.test.ts › keeps a copy its own item once the original goes, before its id line is rewritten`.

### `folder-files/id-unknown-new`

When an unbound document names an ID absent from the copy, a device MUST replace that ID with a fresh document ID on creation.

**Tests:** `device/folders-identity.test.ts › gives a fresh id to a file whose id names nothing`.

### `folder-files/new-file-scan-stopped`

If a scan stops at any point while it takes in a new file, then a device MUST make no more than one item for the file across that scan and the scans after it.

**Reason:** a second item would put a second file beside the first, under a numbered name, and stopping a large first sync is enough to cause it.

**Tests:** `device/folders-identity.test.ts › makes one item for a new file whose scan a crash cut off: %s`.

### `folder-files/id-system-ignored`

When an unbound document names a hidden item (`items/hidden-types`) as its ID, a device MUST create a separate document item.

**Tests:** `device/folders-identity.test.ts › reads no id from a file naming the folder's own settings`.

### `folder-files/id-file-item-ignored`

When an unbound document names a file item as its ID, a device MUST create a separate document item.

**Tests:** `device/folders-identity.test.ts › reads no id from a .txt file or from a document naming a file item`.

### `folder-files/raw-text-body`

When a file with a `.txt` extension in any letter case is not bound to a file item, a device MUST treat its complete text as the document body without reading or writing frontmatter.

**Tests:** `device/folders-identity.test.ts › reads a .txt file that opens with a --- block as a body`, `device/folders-identity.test.ts › reads a .txt file whatever the case of its extension`, `device/folders-identity.test.ts › follows a rename by device, inode and birth time`.

### `folder-files/identity-rename`

When a file's unique filesystem identity survives a rename, a device MUST retain the same item.

**Tests:** `device/folders-identity.test.ts › follows a rename by device, inode and birth time`.

### `folder-files/identity-rename-stopped`

If a device stops while it scans files that a person renamed, then a device MUST send each rename as its item's own at its next scan.

**Reason:** the stopped scan can have written a note's new title into its file, and files that exchanged names stand at each other's old paths, so a later scan could read the rename as an edit, a new item or a conflicted copy.

**Tests:** `device/folders-renamed-meanwhile-live.test.ts › ends %s that a stopped push began`.

### `folder-files/identity-unusable`

When an unbound file has no unique usable filesystem identity, a device MUST treat it as new rather than infer a rename from another missing file.

**Tests:** `device/folders-identity.test.ts › treats a file with no usable identity as new rather than guessing`.

### `folder-files/identity-admitted-files`

When deciding whether file identities are unique, a device MUST consider only files the directory admits.

**Tests:** `device/folders-identity.test.ts › resolves identity over the files it holds, not every file in the tree`.

### `folder-files/identity-equivalent-save`

When a bound file is replaced with the same bytes and then renamed, a device MUST retain its item.

**Tests:** `device/folders-identity.test.ts › follows the rename of a file saved again with the same bytes`.

### `folder-files/identity-unread-rename`

When a renamed bound file has empty or unreadable bytes, a device MUST retain its item at the renamed path.

**Tests:** `device/folders-placement.test.ts › keeps a renamed file's item while its bytes are %s`.

### `folder-files/identity-unread-replacement`

When an unreadable renamed file leaves a replacement at its previous path, a device MUST preserve the renamed file's ownership of its item.

**Tests:** `device/folders-placement.test.ts › keeps unread rename ownership over a replacement at the old path: %s`.

### `folder-files/identity-placement-bytes`

When an unbound raw-text or file-item file matches the path and rendered bytes of an otherwise unbound item held by the query, or of an otherwise unbound file item attached to a document the query holds whose file in the directory embeds that path, a device MUST bind it to that item.

**Reason:** A pull writes the attachments of the documents a folder holds even when its query holds no file type, so a folder added again over such a file holds it as the item it was, not as a new item beside a second copy. Before a folder's first pull, its copy holds no such attachment, so the device reads it from the server before it binds the file, whether or not the first sync was planned before it was confirmed.

**Tests:** `device/folders-placement.test.ts › takes back the files it holds by placement and bytes when it is added again over them`, `device/folders-placement.test.ts › takes back an empty text file rendered from a missing body`, `device/folders-frontmatter.test.ts › takes each back as its own item by placement and bytes, and plans and sends nothing`, `device/folders-frontmatter.test.ts › takes back the file a note embeds when the add confirms its first sync at once`, `device/folders-frontmatter.test.ts › keeps a file whose bytes changed while it was away as a conflicted copy, sends one that holds the bytes of a file placed elsewhere as new, and loses neither item's bytes`.

### `folder-files/identity-placement-bytes-base`

When a device binds a file to an item under `folder-files/identity-placement-bytes`, a device MUST record as the file's base the version and fingerprint of the item whose bytes it matched.

**Reason:** a `.txt` note or a file item carries no ID line or version line, so a folder added again finds it by its path and its bytes, and the item it matched holds the content the file was made from.

**Tests:** `device/folders-placement.test.ts › bases the first save of a file taken back by placement and bytes on the version and fingerprint of the item it matched`.

### `folder-files/identity-placement-unread-attachment`

If a device's read of an item attached to a document the query holds fails for a reason other than that the server does not hold the item, will not show it or ends the drain, and that document's file in the directory embeds the path of an unbound file, then a device MUST hold that file, flagged `waiting`, without making an item of it.

**Reason:** The item may be the file's own, and a pull writes it beside a new item as a second copy. Each scan that meets the file reads the item again, so the file is bound to it once the read succeeds, and the scan goes on with every other file meanwhile. A failure that ends the drain ends the scan instead, since it is no one file's and the push after the scan would meet it too: a refused credential, which ends the copy, a renewal of the credential that fails other than by an environmental failure, no sign-in or no keychain, a redirect, an answer naming another contract, a full store, an expired copy, a working copy that changed during the scan, a stream cut short, or a stopped run. An environmental failure, such as no network or a renewal that cannot reach its keychain, holds the file.

**Tests:** `device/folders-frontmatter.test.ts › holds a file a note embeds while the item attached there cannot be read, sends the rest, and takes it back once it can`.

### `folder-files/identity-takeback-search`

When a file matches the old placement and bytes of an item the query no longer holds, and no document the query holds whose file in the directory embeds that path has that item attached, a device MUST create a new item for that file.

**Tests:** `device/folders-placement.test.ts › takes back by placement and bytes only an item its query holds`.

### `folder-files/identity-takeback-peer`

When a registered directory that follows another `system.folder` holds a file of an item, a device MUST NOT take back that item by its bytes for a file at this directory's former placement of it.

**Tests:** `device/folders-one-mac-moves.test.ts › takes no file back by its bytes for an item another folder on the Mac holds a file of`.

### `folder-files/watch-file-equivalence`

When equivalent new files are present at startup or arrive while watching, a device MUST create equivalent item types and content.

**Tests:** `device/folders-identity.test.ts › binds the same file to the same item whether it was present at start or arrived while running`.

### `folder-files/copy-birth-tie`

When unbound files claim one item ID and their birth times are equal, a device MUST give the item to the first file in path order.

**Tests:** `device/folders-contract-extra-c.test.ts › uses path order when copied IDs have the same birth time and no binding`.

### `folder-files/copy-identity-binding`

While another file keeps the ID carried in a copy's text, a device MUST retain the copy's own item when its binding identifies it at a new path.

**Tests:** `device/folders-contract-extra-c.test.ts › keeps a copied file's own binding after it moves while its old ID has a keeper`.

### `folder-files/copy-delete-path-kept`

When a file is copied elsewhere and deleted from its bound path before a replacement appears there ahead of the next scan, a device MUST keep the replacement at the bound path as that item.

**Tests:** `device/folders-contract-extra-c.test.ts › keeps the old path's replacement as the item after a copy-and-delete move`.

### `folder-files/identity-placement-different`

When an unbound raw-text or binary file at an item's placement contains different bytes from that item, a device MUST judge the file against that item as `folder-files/unproven-behind` and `folder-files/unproven-different-copy` give, never as a new item.

**Reason:** a file at an item's placement whose bytes differ from the item's may hold a change the server never took, as after a folder is removed and added again, so it is kept beside the item rather than as an unrelated item. A file with no version line is compared with every snapshot the server's history holds, so a file deliberately put back to an older version's exact bytes, as from a backup of the disk, is bound as behind and the next pull writes the item over it; the bytes it held stay in the item's history.

**Tests:** `device/folders-contract-extra-c.test.ts › holds a raw file with different bytes at an unbound placement to be judged against that item, never as a new item`, `device/folders-contract-extra-c.test.ts › holds a binary file with different bytes at an unbound placement to be judged against that item, never as a new item`.

## A file whose base is unproven

A bound file's base is unproven where a save from it names no generation the folder's record identifies (`folder-documents/version-buffer-identified`, `folder-documents/version-line-unproven`), or the server refused the base its edit named (`folder-documents/version-ancestor-unproven`).

### `folder-files/unproven-held`

While a bound file's base is unproven, a device MUST NOT send anything the file holds of its item, neither content, state, tags, links nor placement, nor a delete, move or rename of the item for the file.

**Reason:** the file may be from another generation than the one it names, so what it adds, lacks or moves may undo another writer's work. The file stays on disk as the person left it, and a move of it on disk is followed without being sent.

**Tests:** `device/folders-placement.test.ts › keeps a save whose line names a version the folder never wrote into the file as a conflicted copy`, `device/folders-contract-a.test.ts › holds a save whose line names a version ahead of the copy`, `device/folders-placement.test.ts › keeps a file as a conflicted copy once the server no longer holds the version its edit names`.

### `folder-files/unproven-flagged`

While a device holds a file under `folder-files/unproven-held`, a device MUST list the file among the folder's flagged files, held, with a reason that says why.

**Tests:** `device/folders-contract-a.test.ts › holds a save whose line names a version ahead of the copy`, `device/folders-unproven.test.ts › keeps a file held after its edit's base is gone through later saves until it is judged`.

### `folder-files/unproven-current-adopted`

When a file a device holds under `folder-files/unproven-held` shows its item as the copy holds it now, no write of the item waits and the server has not refused the base an edit from the file named, a device MUST record the copy's current version and fingerprint as the file's base, ending the hold without sending an edit.

**Reason:** the content is the same, so nothing is lost and nothing is sent, whatever version the file's line names. A file whose edit the server refused for its base stays held until the device judges it.

**Tests:** `device/folders-contract-a.test.ts › ends the hold on a file once it shows the item as the copy holds it`.

### `folder-files/unproven-held-later-save`

While a device holds a file under `folder-files/unproven-held`, when a program saves the file again, a device MUST keep holding it until the device judges it.

**Reason:** a later save of a held file is based on what the person read before it was held, which no record proves, so it is held as the first save was, and the pull writes nothing over it.

**Tests:** `device/folders-unproven.test.ts › keeps a file held after its edit's base is gone through later saves until it is judged`.

### `folder-files/unproven-same-adopted`

When a device judges a file it holds under `folder-files/unproven-held` and the file's versioned content equals the content of the item the server last gave the copy, a device MUST bind the file to the item at that version and its fingerprint, sending no edit of the item's content.

**Reason:** the content is the same, so nothing is lost and nothing is sent, whatever version the file's line names; content that went from A to B and back to A is adopted at the current version. A file's versioned content is what it represents of the item's `type`, `tier`, `occurred_at` and `properties`, read as a scan reads it, apart from the ID line, the version line and the `executable` property; its tags, edge lines, links, placement and state are judged on their own, and those the item lacks are added (`folder-files/unproven-adds-only`). The item compared is the server's, never one a blocked write of the file still shows over it.

**Tests:** `device/folders-unproven.test.ts › adopts a file whose text equals the item's current text, whatever version it names, and sends nothing`, `device/folders-unproven.test.ts › keeps a file held after its edit's base is gone through later saves until it is judged`, `device/folders-readded-live.test.ts › overwrites no item and removes no tag, keeps each text the instance lacks as a conflicted copy, and adopts each file the instance holds the same`.

### `folder-files/unproven-behind`

When a device judges a file it holds under `folder-files/unproven-held` and the file's versioned content equals the content of an earlier snapshot that the server's history holds with a fingerprint, at the version the file's version line names, or for a file with no version line at any version, a device MUST bind the file to the item at that snapshot's version and fingerprint, sending no edit of the item's content.

**Reason:** the file is only behind the item, as when a directory is added again after the item was edited elsewhere, so the next pull brings it up to date and no conflicted copy is made of work the server already holds. A snapshot the history leaves out, or one with no fingerprint, matches nothing.

**Tests:** `device/folders-unproven.test.ts › binds a file only behind the item at the version it names, and makes no copy`, `device/folders-readded-live.test.ts › overwrites no item and removes no tag, keeps each text the instance lacks as a conflicted copy, and adopts each file the instance holds the same`.

### `folder-files/unproven-different-copy`

When a device judges a file it holds under `folder-files/unproven-held` and the file's versioned content equals neither the item's under `folder-files/unproven-same-adopted` nor a snapshot's under `folder-files/unproven-behind`, a device MUST keep the file as a conflicted copy of the item (`device/conflicted-copy-door`), leaving the item as the server holds it.

**Reason:** the file may hold work the server never took, and the item may hold work the file never saw, so neither overwrites the other, and the person compares them. A file whose version line names a version the item never reached, or whose edit the server refused for its base, is judged the same way.

**Tests:** `device/folders-unproven.test.ts › keeps a file whose text the item never held as a conflicted copy, bound to an id made for it, and leaves the original alone`, `› keeps as a copy a file whose text differs from the item's at its number and now, its number %s than the item's`, `device/folders-unproven.test.ts › makes a copy of a file whose version line names a version ahead of the item`, `device/folders-identity.test.ts › keeps a checked-out file that differs from the item its id names as a conflicted copy of it, and sends nothing for one in step`, `device/folders-unproven-copies.test.ts › makes a copy on each of two Macs whose files at one path differ, keeps every file's text, and asks for no third`, `device/folders-readded-live.test.ts › overwrites no item and removes no tag, keeps each text the instance lacks as a conflicted copy, and adopts each file the instance holds the same`.

### `folder-files/unproven-copy-bound`

When a device keeps a file as a conflicted copy under `folder-files/unproven-different-copy`, a device MUST bind the file to the ID it makes for the copy in the same step that queues the request for it, and keep that binding whatever the file's ID line names until a pull writes the copy's ID into the file.

**Reason:** the file still names the original until the copy lands, so a scan that read it as the original's would judge it again and make a second copy; the copy is asked for once (`versions/copy-asked-repeat`).

**Tests:** `device/folders-unproven.test.ts › keeps a file whose text the item never held as a conflicted copy, bound to an id made for it, and leaves the original alone`, `device/folders-unproven.test.ts › asks again under a fresh id when the server says the copy's id is another item's`, `device/folders-unproven-restores.test.ts › keeps the copy for a file renamed while it waits, and moves nothing to the bin`, `› makes one copy bound to the person's file after a crash %s`.

### `folder-files/unproven-copy-edges`

When a conflicted copy a device asked for under `folder-files/unproven-copy-bound` lands, a device MUST queue as edges of the copy the edge lines and links its file holds that the copy lacks, before the pull writes the copy into the file.

**Reason:** the request for the copy carries no edges (`versions/copy-asked-fields`), and the pull writes the file from the copy, so a line the file holds would otherwise be lost. The server gives the copy the original's edges (`versions/copy-edges-own`) in its answer, so a line the original also holds is not asked for twice.

**Tests:** `device/folders-unproven-restores.test.ts › adds the edge lines of a judged file the restored item lacks, when it holds %s, and keeps them in the file`.

### `folder-files/unproven-copy-refused`

If the server refuses the conflicted copy a device asks for under `folder-files/unproven-copy-bound`, then a device MUST keep the file bound to the ID it recorded for the copy, asking for no other copy and making no new item of the file, until the person settles the file (`folder-sync/conflict-use-item`, `folder-sync/conflict-use-file`) or deletes it (`folder-files/unproven-copy-deleted`).

**Reason:** the content stays a blocked write (`device/conflicted-copy-refused`), and a release asks for the copy again under the same ID with a fresh idempotency key (`device/conflicted-copy-released`).

**Tests:** `device/folders-unproven.test.ts › keeps the file bound to its copy when the server refuses the copy, and asks for no other`, `device/folders-second-save-live.test.ts › settles a file whose conflicted copy the server refused: %s`.

### `folder-files/unproven-copy-withdrawn`

When the person withdraws the request for a conflicted copy a device asked for under `folder-files/unproven-copy-bound` before it was answered, a device MUST bind the file to the original again and hold it under `folder-files/unproven-held` until the file changes.

**Reason:** a withdrawal says the person does not want that copy, not that the file is a new item or an edit of the original, so the file is judged afresh only once the person saves it again.

**Tests:** `device/folders-unproven.test.ts › goes back to the original, held, when its copy is withdrawn, and judges the file again once it changes`.

### `folder-files/unproven-copy-pending`

While a conflicted copy a device asked for under `folder-files/unproven-copy-bound` has not landed, a device MUST NOT write the copy's original in the directory.

**Reason:** the person sees the original in Marfa meanwhile. Once the copy lands, the ordinary order (`folder-files/placement-collision-order`) gives the path to one of the two and writes the other beside it, moving the person's file with its binding where the original takes the path. Where the original has no placement in the folder, or its placement names another path (`folder-files/unproven-copy-placed`), the person's file keeps its path. In another directory, where the original's file is already written, the original keeps its path and the copy is written beside it. A program that holds a buffer of the file from before it became a copy and saves it at the old path saves an edit of whichever item's file is then there: where that is the original and the original's version equals the buffer's version line, as after the directory is added again following a restore, the save replaces the original's text, which stays in its history, while the buffer's earlier text is in the copy; where the line differs, the save is judged and becomes another copy.

**Tests:** `device/folders-unproven.test.ts › keeps the file bound to its copy when the server refuses the copy, and asks for no other`, `device/folders-unproven.test.ts › keeps a file whose text the item never held as a conflicted copy, bound to an id made for it, and leaves the original alone`, `device/folders-unproven-copies.test.ts › leaves the person's file at its path and writes no original while a copy that never landed is held, though the original's placement names the path`, `› moves the person's file to a numbered path once its copy lands, and writes the original at the path its placement names`, `› keeps the person's file at its path once its copy lands where the original has no placement here, and writes the original beside it`, `› never moves the original on another Mac, whose old buffer of it then saves an edit of the original`, `device/folders-unproven.test.ts › places the copy of a file added again naming %s at the numbered path it lands at, and leaves the original one placement`.

### `folder-files/unproven-copy-placed`

When a conflicted copy a device asked for under `folder-files/unproven-copy-bound` lands holding no placement in the folder, or one that names a path other than the path of the copy's file, a device MUST ask to place the copy at the path of the copy's file.

**Reason:** the server gives a copy the original's placement (`versions/copy-edges-own`), which names where the original stood, as at a point a restore put back, not where the person's file is. The answer to the copy's create carries that placement, so the device decides from the placement the copy holds once it lands, on whichever pass that is. The person's file is not moved to a number of the original's path. Once the copy's placement is settled, another device's later move of it is followed as for any item (`folder-files/placement-give-way-later`).

**Tests:** `device/folders-unproven.test.ts › keeps the person's file at its path and places its copy there when it is added again naming %s with the original placed at another path`, `› follows another Mac's later move of a settled copy's placement as it follows the original's, when it was added again naming %s with the original placed at another path`, `device/folders-unproven-moved.test.ts › places its copy at the file's path in the directory it moved to while its request is unanswered, where the original is placed at another path`.

### `folder-files/unproven-copy-placed-landed`

While a conflicted copy a device asked for under `folder-files/unproven-copy-bound` has not landed, a device MUST NOT ask to place the copy, including after the person moves the copy's file.

**Reason:** a request asked before the copy lands is sent after it, where it meets the placement the server gave the copy from its original (`versions/copy-edges-own`) as a duplicate. Once the copy lands, the device asks once, for the path the file then has (`folder-files/unproven-copy-placed`).

**Tests:** `device/folders-unproven.test.ts › sends no placement write for a copy whose create is unanswered, and places it where the person moved its file once it lands, when it is added again naming %s with the original placed at another path`.

### `folder-files/unproven-copy-placed-held`

While a device has not shown that the placement of a conflicted copy it asked for under `folder-files/unproven-copy-bound` names the path of the copy's file, a device MUST keep the copy's file at its path.

**Reason:** the device shows it by reading back a placement at that path with no request to place the copy unanswered, or by recording the placement as refused (`folder-files/unproven-copy-placed-newer`, `folder-files/placement-refused-file-kept`). The device records that the copy's placement is unshown in the same step as it binds the file to the copy, so a device that stops after binding the copy, or after the copy lands and before it asks to place it, keeps the file at its path on every later pass until it is shown. A file bound to a copy another directory or device asked for (`folder-files/unproven-copy-shared`) is not kept this way: it follows the copy's placement as any item's file does, since the device that asked for the copy places it, and a second device asking for its own path would undo the person's later move of the copy there.

**Tests:** `device/folders-unproven.test.ts › keeps the person's file at its path and places its copy there when it is added again naming %s with the original placed at another path, and the device ends after binding the copy and before sending it`, `› keeps the person's file at its path and places its copy there on the next pass when it is added again naming %s with the original placed at another path, and the device stops after the copy lands and before it moves the copy's placement`, `› sends no placement write for a copy whose create is unanswered, and places it where the person moved its file once it lands, when it is added again naming %s with the original placed at another path`, `device/folders-unproven-copies.test.ts › moves a file it binds to a copy another directory made to the path the copy's placement names, and asks to place the copy nowhere`.

### `folder-files/unproven-copy-placed-newer`

If the server answers a request to place a conflicted copy whose file a device keeps under `folder-files/unproven-copy-placed-held` with a duplicate or a version conflict, then a device MUST keep the copy's file at its path, sending no other request to place the copy until its placement changes again.

**Reason:** the placement the device then reads may be another directory's number for the placement the server gave the copy, or a person's move on another Mac, and neither is shown to be the copy's own. Every request to place the copy that the device sends while it keeps the file names the path of the copy's file, so the answer to any of them shows the same thing. The device records the placement it read as refused, so once it changes the copy follows it as any item does (`folder-files/placement-refusal-cleared`).

**Tests:** `device/folders-unproven.test.ts › keeps the person's file at its path and asks nothing more when it is added again naming %s with the original placed at another path, the server is unavailable for the copy's first move, and another Mac moves the copy's placement before the move is sent again`.

### `folder-files/unproven-copy-later-save`

When a program saves a file after the device bound it to a conflicted copy under `folder-files/unproven-copy-bound`, a device MUST send the save as an edit of the copy.

**Reason:** the save is the person's next edit of the content the copy holds, even while the file still names the original, so it is neither a copy of the copy nor lost. Its tags are judged under `folder-files/unproven-copy-tags-kept` and its edge lines under `folder-files/unproven-copy-lines-kept`, so no tag or edge the copy took from the original is removed because the file lacks it.

**Tests:** `device/folders-unproven.test.ts › sends a later save of a file bound to its copy as an edit of the copy`, `device/folders-unproven-restores.test.ts › sends each save of a buffer that never reloads as an edit of the copy, across the copy landing and the pull writing its id`, `device/folders-unproven-moved.test.ts › keeps its copy when moved %s, asks for no second, and sends a later save of a buffer that never reloads as an edit of it`.

### `folder-files/unproven-copy-link-kept`

When a program saves a file bound to a conflicted copy under `folder-files/unproven-copy-bound` from a buffer whose ID line still names the original, a device MUST NOT remove the copy's link to its original (`versions/copy-link`) because the buffer lacks the link's edge line.

**Reason:** the buffer was read before the copy was asked for, so it never showed the link, and its lack is not the person's choice. A save of the file the pull wrote, which names the copy and shows the line, removes the link when the person takes the line out.

**Tests:** `device/folders-unproven-moved.test.ts › keeps the copy's link to its original on a save of a buffer read before the copy was asked for, from a file left %s`, `› removes the copy's link to its original when a save of the file the pull wrote takes its line out`.

### `folder-files/unproven-copy-lines-kept`

When a device keeps a file as a conflicted copy under `folder-files/unproven-different-copy`, or a program saves a file bound to a conflicted copy under `folder-files/unproven-copy-bound` from a buffer whose ID line still names the original, a device MUST NOT delete an edge of the copy because the file lacks its line.

**Reason:** the copy takes the original's edges (`versions/copy-edges-own`) and can take others later, and a pull writes their lines into the file, but a buffer read before then never showed them. Such a save only adds, as a file judging binds does (`folder-files/unproven-adds-only`), so it never takes away a line the person did not see. The person removes a line from the copy in Marfa, or in the copy's file once a pull writes the copy's ID into it. The device flags each line it leaves (`folder-documents/old-buffer-edges-flagged`).

**Tests:** `device/folders-old-buffer-edges.test.ts › removes no edge, tag or state of a conflicted copy on a later save of a buffer naming the original, when the copy came from a save whose base the server refused, and says to make the change in Marfa`, `device/folders-unproven-moved.test.ts › keeps the edges a copy took from its original on a save of a buffer read before the copy was asked for, from a file left %s`, `› keeps the edges its copy took from the original when moved %s, on a later save of a buffer that never reloads`, `› keeps an edge another client gave the copy after the pull wrote its id, on a save of a buffer read before the copy was asked for`, `device/folders-unproven-moved.test.ts › keeps an edge a save naming the original made on the copy, on a later save of an earlier buffer naming the original`.

### `folder-files/unproven-copy-tags-kept`

When a program saves a file bound to a conflicted copy under `folder-files/unproven-copy-bound` from a buffer whose ID line still names the original, a device MUST NOT remove a tag of the copy because the buffer lacks it.

**Reason:** the copy carries the `conflicted-copy` tag and its original's tags, and can gain others, and a pull writes them into the file, but a buffer read before then never showed them, and the copy's version can reach the buffer's version line, so the line alone cannot tell. Such a save only adds, as `folder-files/unproven-copy-lines-kept` says for edges, and the device flags each tag it leaves (`folder-documents/old-buffer-tags-flagged`).

**Tests:** `device/folders-unproven-moved.test.ts › keeps the copy's conflicted-copy tag on a later save of a buffer naming the original at the copy's version`, `device/folders-old-buffer-edges.test.ts › removes no edge, tag or state of a conflicted copy on a later save of a buffer naming the original, when the copy came from a save whose base the server refused, and says to make the change in Marfa`.

### `folder-files/unproven-copy-state-kept`

When a program saves a file bound to a conflicted copy under `folder-files/unproven-copy-bound` from a buffer whose ID line still names the original, a device MUST NOT change the copy's state from the buffer's state line.

**Reason:** the buffer was read before the copy existed, so the state it names is the original's as it stood then, not a choice about the copy. The person changes the copy's state in Marfa, or in the copy's file once a pull writes the copy's ID into it.

**Tests:** `device/folders-old-buffer-edges.test.ts › removes no edge, tag or state of a conflicted copy on a later save of a buffer naming the original, when the copy came from a save whose base the server refused, and says to make the change in Marfa`.

### `folder-files/unproven-copy-original-line`

When a program saves a file bound to a conflicted copy under `folder-files/unproven-copy-bound` from a buffer whose ID line still names the original, a device MUST identify the buffer's version line only among the edits sent from the file and their answers, never among the versions of the copy a pull wrote into the file.

**Reason:** the buffer's version line counts the original's versions, and the copy's versions reuse the same small numbers, so line `2` from the original can name the copy's version 2, which another writer may have made. Read as the copy's, the save would replace that writer's text whole. Where a pull wrote only the copy's ID and version lines over the content the copy was made from, the copy's answered version stays the buffer's base, so continued saves from a buffer that never reloads are edits of the copy.

**Tests:** `device/folders-unproven-restores.test.ts › sends each save of a buffer that never reloads as an edit of the copy, across the copy landing and the pull writing its id`, `› records version 1 for a copy the server acknowledges after it moved on elsewhere, and sends no whole replace over it`, `device/folders-unproven-copies.test.ts › judges a file while a folder watch runs, and sends the saves that follow as edits of its copy`.

### `folder-files/unproven-copy-shared`

When a device judges a file it holds under `folder-files/unproven-held` and the file's versioned content equals a conflicted copy of its item that the copy holds and no other file in the directory is bound to, a device MUST bind the file to that copy, asking for no other copy.

**Reason:** two directories or devices holding the same text the item never held then make one copy, not one each. The device catches up with the server before it judges, so it finds a copy another directory made since its last pass.

**Tests:** `device/folders-unproven-copies.test.ts › makes one copy where two directories hold the same differing text`.

### `folder-files/unproven-copy-taken`

When a device judges a file it holds under `folder-files/unproven-held` and the file's versioned content equals a conflicted copy of its item that another file in the directory is bound to, whether the copy has landed or is still asked for, a device MUST keep holding the file, binding it to neither item and asking for no copy.

**Reason:** a second binding of one item would let a later delete of the stray file put the item in the bin, and a second copy would hold the same text twice. The file is flagged so the person can remove it; once its text changes, it is judged again.

**Tests:** `device/folders-unproven-copies.test.ts › holds a file equal to a copy another file here is bound to, binds no second file to it, and asks for no other copy`, `› holds a file equal to the file another copy here waits on, and asks for no second copy`.

### `folder-files/unproven-copy-deleted`

When a file bound to a conflicted copy under `folder-files/unproven-copy-bound` is gone before the device sent the request for the copy, or after the server refused the request, a device MUST withdraw the request and its placement, sending nothing for the original or the copy.

**Reason:** the copy holds nothing but what the person deleted, and the original was never changed. A request the server refused would otherwise wait with no file to settle it, and a copy that an earlier send of it made stays an item of its own. A request the device sent and has no answer for may have made the copy, so it is kept; once the copy lands, a delete of its file is a delete of the copy, which goes to the bin with its text, and the original is never put in the bin.

**Tests:** `device/folders-unproven-restores.test.ts › withdraws the copy of a file deleted before its request was sent, and moves nothing to the bin`, `› keeps the copy of a file deleted after its request went unanswered, which the server may have made, and moves nothing to the bin`, `device/folders-second-save-live.test.ts › asks no more for a conflicted copy the server refused once its file is deleted, and writes the item's file again`.

### `folder-files/unproven-held-moved`

When a file a device holds under `folder-files/unproven-held` is moved into another directory of the same folder on the device, a device MUST hold it under `folder-files/unproven-held` in that directory until that directory judges it.

**Reason:** the move does not prove the file's base, so the record it brings keeps its hold, and that directory's pull writes nothing over it.

**Tests:** `device/folders-unproven-copies.test.ts › keeps a held file held when it is moved into another directory of the folder on this Mac, and that directory's pull writes nothing over it`.

### `folder-files/unproven-copy-moved`

When a file bound to a conflicted copy under `folder-files/unproven-copy-bound` is moved into another directory of the same folder on the device, and when the directory it moved to judges the file, the directory it left holds the request for the copy unanswered, holds no file at the path the file left and does not hold the file flagged, and the directory it moved to does not hold the copy, a device MUST bind the file to that copy in that directory, asking for no other copy.

**Reason:** the copy holds the file's content once its request is answered, so a second copy would hold the same text twice. The directory it moved to asks for the copy again under the same ID, and the server answers a repeat with the copy as it stands (`versions/copy-asked-repeat`).

**Tests:** `device/folders-unproven-moved.test.ts › keeps its copy when moved %s, asks for no second, and sends a later save of a buffer that never reloads as an edit of it`, `› asks for the same copy and no other, and makes no item of the file, when the server refuses the copy after the move`, `› keeps its copy when moved while one folder watch runs over both directories`, `› keeps its copy when moved into a directory below the other directory's root`, `› keeps its copy under a free name, and keeps the file it replaced, when moved over a file the other directory holds and the directory it moved to looks first`, `› keeps its copy when saved in the other directory with a type this Mac does not hold before that directory looks`.

### `folder-files/unproven-copy-moved-edit`

When a file saved after it was bound to a conflicted copy under `folder-files/unproven-copy-bound` is moved into another directory of the same folder on the device, a device MUST keep the saved text in that directory and send it, as an edit of the copy or in a conflicted copy of its own.

**Reason:** the save is the person's latest text. A second copy that holds it can be deleted; a save written over by the copy cannot be got back.

**Tests:** `device/folders-unproven-moved.test.ts › keeps an edit %s after its copy was asked for, when the file then moves while the server is busy`, `› keeps an edit queued behind the request for its copy when the copy lands before the file moves and before a pull writes the copy's id`.

### `folder-files/unproven-copy-moved-afresh`

When a file whose ID line names the original of a conflicted copy it was bound to under `folder-files/unproven-copy-bound` is moved into another directory of the same folder on the device, and the directory it moved to does not bind it to that copy under `folder-files/unproven-copy-moved`, a device MUST judge the file in that directory as a file it holds under `folder-files/unproven-held`, even where that asks for a second copy of the same text.

**Reason:** once the directory the file left has its answer, or has withdrawn the request under `folder-files/unproven-copy-deleted`, the move does not prove the file's base. Nor does it while a file stands at the path the file left, which may be the same file saved again by an editor that did not follow the move, while the directory it left holds the file flagged, or once the directory it moved to holds the copy. A second copy is kept rather than risk writing the copy over the file.

**Tests:** `device/folders-unproven-moved.test.ts › keeps its text in a second copy when moved once the copy landed and before a pull wrote its id into the file`, `› makes one copy under a new ID when the directory the file left notices the move before it sent the request for the copy%s`, `› keeps its text in a second copy under a free name, and keeps the file it replaced, when moved over a file the other directory holds and the directory it left looks first`, `› keeps both texts in two copies when a file is saved at the path it left before the directory it moved to looks`.

### `folder-files/unproven-copy-moved-over`

When a file bound to a conflicted copy under `folder-files/unproven-copy-bound` is moved over a file that another directory of the same folder on the device holds, a device MUST keep both texts, writing the moved file under a free name and the replaced file's item at the path, with no item put in the bin.

**Reason:** the move replaced a file the person did not mean to delete.

**Tests:** `device/folders-unproven-moved.test.ts › keeps its copy under a free name, and keeps the file it replaced, when moved over a file the other directory holds and the directory it moved to looks first`, `› keeps its text in a second copy under a free name, and keeps the file it replaced, when moved over a file the other directory holds and the directory it left looks first`.

### `folder-files/unproven-copy-moved-handed`

When a directory of the same folder that the device's list of folders names binds a file that moved there from a directory where it was bound to a conflicted copy under `folder-files/unproven-copy-bound`, to that copy or to its original after the person withdrew the copy there, while the directory the file left holds the request for the copy unanswered, a device MUST withdraw every request for the copy that the directory the file left holds, sent or not.

**Reason:** the directory that bound the file asks for the copy under the same ID, or holds the person's withdrawal of it (`folder-files/unproven-copy-withdrawn`), so a request kept where the file was could make a copy the person withdrew.

**Tests:** `device/folders-unproven-moved.test.ts › goes back to the original, held, when the copy is withdrawn in the directory the file moved to`, `› asks for the same copy and no other, and makes no item of the file, when the server refuses the copy after the move`, `› makes no copy the person withdrew in the directory the file moved to, when the directory it left noticed the move first`, `› makes no copy the person withdrew in the directory the file moved to, when a later look of the directory it left no longer reaches the folder the file was in`.

### `folder-files/unproven-copy-moved-handed-waiting`

When a device withdraws a request for a conflicted copy under `folder-files/unproven-copy-moved-handed`, a device MUST withdraw with it every write of the copy that waits on the request, leaving no refused write of the copy in the queue of the directory the file left.

**Reason:** the directory that bound the file places the copy where the file now is and sends the file's text itself, so a refused placement or edit kept where the file was would name nothing the person needs back.

**Tests:** `device/folders-unproven-moved.test.ts › leaves no refused write in the directory the file left once the directory it moved to takes its copy%s`.

### `folder-files/unproven-copy-moved-kept`

When a file bound to a conflicted copy under `folder-files/unproven-copy-bound` leaves the directory after the device sent the request for the copy, and no directory of the same folder that the device's list of folders names has bound it under `folder-files/unproven-copy-moved-handed`, a device MUST keep the request and send it until it is answered.

**Reason:** the request may have made the copy, which then holds the file's text, so it is never held back for a directory that may not take the file. A request sent before the device looks again can make a copy the person withdrew elsewhere, which the person can delete.

**Tests:** `device/folders-unproven-moved.test.ts › sends the request for its copy when moved %s`, `› at worst makes a copy the person withdrew, and loses no text, when the directory the file left sends its request before it looks again`.

### `folder-files/unproven-adds-only`

When a device binds a file it judged under `folder-files/unproven-same-adopted`, `folder-files/unproven-behind` or `folder-files/unproven-copy-shared`, a device MUST add only the tags, edge lines and links the file holds that the item lacks, other than those `folder-files/unproven-adds-taken-out` names, and a placement where the item has none in this folder, removing no tag, edge or link and moving no placement.

**Reason:** what the file names may be older than the item, so it adds the person's work without taking another writer's away. A later pull writes the file from the item, so a line the file holds that the item lacks would otherwise be lost.

**Tests:** `device/folders-unproven.test.ts › adds the tags a judged file holds that the item lacks, and removes none and moves no state`, `device/folders-unproven-restores.test.ts › adds the edge lines of a judged file the restored item lacks, when it holds %s, and keeps them in the file`, `device/folders-readded-live.test.ts › overwrites no item and removes no tag, keeps each text the instance lacks as a conflicted copy, and adopts each file the instance holds the same`.

### `folder-files/unproven-adds-taken-out`

When a device binds a file it judged under `folder-files/unproven-same-adopted`, `folder-files/unproven-behind` or `folder-files/unproven-copy-shared`, asks for a conflicted copy under `folder-files/unproven-different-copy`, adds the edge lines of a file it kept as a conflicted copy under `folder-files/unproven-copy-edges`, or saves such a file from a buffer whose ID line still names the original under `folder-files/unproven-copy-lines-kept`, and the file shows a tag or an edge line that the record the directory keeps for the item, or what a copy keeps of its original's record, shows a pull took out of the file, a device MUST NOT add that tag, ask for the copy with it, or create the edge that line represents.

**Reason:** a buffer read before that pull still shows the line, which the person did not add, so adding it would undo another writer's removal. The directory keeps the record for each item until the item is purged, apart from any file bound to it, so judging the file, a save of the same buffer and a file that comes back after its item left the directory all meet it. Where the file carries the version line the record proves, only a line a pull took out under that line counts (`folder-documents/old-buffer-edges-removed`), whether the record is the item's or a copy's. A copy keeps its original's record as it stood when the copy was asked for, and nothing written to the original's record after: from then on the copy is an item of its own, holding the lines the person's editor showed, so a line taken out of the original's file later, and the original's purge, change nothing the copy refuses. The change goes when made again once the folder writes the file at a version after the record's line; changing the text moves the item to a new version.

**Tests:** `device/folders-old-buffer-edges.test.ts › does not make again a removed edge when a second save of the same old buffer is judged, and flags it`, `› does not make again a removed edge when a file showing its line comes back after its binding ended and is judged as its item`, `› makes the tag a judged old buffer adds that no pull took out, and not one another client removed`, `› gives a conflicted copy no edge line a pull took out of its original's file, when a second save of the same old buffer becomes the copy`, `› gives a conflicted copy no tag a pull took out of its original's file, when a second save of the same old buffer becomes the copy`, `› gives a conflicted copy no edge line a pull took out of its original's file, when a later save of the same old buffer names the original after it is purged`.

### `folder-files/unproven-adds-taken-out-flagged`

When a device leaves a tag or an edge line unmade under `folder-files/unproven-adds-taken-out` or `folder-files/unproven-copy-lines-taken-out`, a device MUST flag the file `behind` naming each.

**Tests:** `device/folders-old-buffer-edges.test.ts › does not make again a removed edge when a second save of the same old buffer is judged, and flags it`, `› does not make again a removed edge when a file showing its line comes back after its binding ended and is judged as its item`, `› makes the tag a judged old buffer adds that no pull took out, and not one another client removed`, `› gives a conflicted copy no edge line a pull took out of its original's file, when a second save of the same old buffer becomes the copy`, `› gives a conflicted copy no tag a pull took out of its original's file, when a second save of the same old buffer becomes the copy`, `device/folders-unproven-moved.test.ts › gives a conflicted copy no edge another client removed from it, on a later save of a buffer naming the original that still shows its line`.

### `folder-files/unproven-copy-lines-taken-out`

When a program saves a file bound to a conflicted copy under `folder-files/unproven-copy-bound` from a buffer whose ID line still names the original, after the device sent the edge lines of the copy's file under `folder-files/unproven-copy-edges`, and the buffer shows an edge line that a pull took out of the copy's own file and no later pull wrote back, a device MUST NOT create the edge that line represents.

**Reason:** a buffer naming the original was read before any pull wrote the copy's file, so a line a pull took out of that file was taken out by another writer, not by the person. Until the copy's lines are sent, a line a pull leaves out of the copy's file may be one of the file's own lines not sent yet, so none is refused then. The device flags the line under `folder-files/unproven-adds-taken-out-flagged`.

**Tests:** `device/folders-unproven-moved.test.ts › gives a conflicted copy no edge another client removed from it, on a later save of a buffer naming the original that still shows its line`.

### `folder-files/unproven-state-kept`

When a device binds a file it judged under `folder-files/unproven-same-adopted` or `folder-files/unproven-behind`, a device MUST NOT change the item's state from the file's state line.

**Tests:** `device/folders-unproven.test.ts › adds the tags a judged file holds that the item lacks, and removes none and moves no state`.

### `folder-files/unproven-executable-left`

While a device holds a file under `folder-files/unproven-held`, a device MUST NOT send the `executable` property of the item from the file's permissions.

**Reason:** equal bytes do not prove that the file's permission is the item's, and an unbound file has no record of a permission the person changed.

**Tests:** `device/folders-contract-extra-c.test.ts › holds a binary file with different bytes at an unbound placement to be judged against that item, never as a new item`.

### `folder-files/unproven-executable-baseline`

When a device binds a file item's file it met with no record, a device MUST record the file's permission on disk as the permission the bound file last held, sending it only once it changes.

**Reason:** a scan sends `executable` for a bound file whose permission changed (`folder-files/executable-updated`), so without the permission recorded at binding the next scan would send one the person never changed, which `folder-files/unproven-executable-left` forbids.

**Tests:** `device/folders-contract-extra-c.test.ts › takes back a binary file by its bytes without sending its permission, and sends a permission changed after`.

### `folder-files/unproven-deleted`

When a file a device holds under `folder-files/unproven-held` is gone before the device judges it, a device MUST let go of its binding, sending nothing for the item.

**Reason:** a delete of a file whose base is unproven is no evidence about the item, so the item is not put in the bin; the next pull writes it again.

**Tests:** `device/folders-unproven.test.ts › lets go of a file deleted while it waits to be judged, and moves nothing to the bin`.

## Placement

### `folder-files/placement-path`

When an item has an `in-folder` edge to the folder, a device MUST place its file at the edge's root-relative `path`.

**Tests:** `device/folders-placement.test.ts › places an item where its in-folder edge says, on every Mac`.

### `folder-files/placement-existing-name`

When a file item's `in-folder` edge names a path, a device MUST keep the item's file at that path, whether or not the name ends in the extension `folder-documents/file-extension-added` would add.

**Reason:** a file an earlier build named with no extension keeps that name, so no app loses track of it. Only a file named for the first time gets the extension.

**Tests:** `device/folders-placement.test.ts › keeps the name of a file an older build wrote with no extension`.

### `folder-files/placement-edge-type`

When another edge points to the folder's item, a device MUST NOT treat it as placement.

**Tests:** `device/folders-placement.test.ts › reads no other edge to the folder as a placement`.

### `folder-files/placement-remote-move`

When another device changes an item's placement path, a device MUST move the file to that path at the next pull.

**Tests:** `device/folders-placement.test.ts › places an item where its in-folder edge says, on every Mac`.

### `folder-files/placement-moved-meanwhile`

If anything other than a pull changes an item's placement in the working copy after that pull read it, then a device MUST NOT write a placement for the item in that pull.

**Reason:** the pull chose the file's path from the older placement, so writing it would take back a rename that a person made on another device. The next pull follows the newer placement (`folder-files/placement-remote-move`).

**Tests:** `device/folders-renamed-meanwhile-live.test.ts › keeps the new place of %s that reaches a watch while its pull runs`.

### `folder-files/placement-before-title`

When a person moves and renames a note's file in one step, a device MUST send the item's new placement before its new title.

**Reason:** another device that has only the new title renames the file in its old directory (`folder-documents/title-renames-file`). If the server had that placement first, the person's move would be the stale one and would be lost.

**Tests:** `device/folders-renamed-meanwhile-live.test.ts › keeps the directory a note was moved to when another device syncs before the push that renames it ends`.

### `folder-files/placement-remote-move-any-tags`

When another device changes a note's placement path, a device MUST move the note's file to that path at the next pull, whatever tags the note carries.

**Reason:** the device keeps records of its own for a file, and a tag a person chose, such as one named like a record, never changes how the device treats the note.

**Tests:** `device/folders-placement.test.ts › follows another Mac's move of a note whatever tags it carries`.

### `folder-files/placement-first-type`

When a newly encountered item has no placement, a device MUST derive its path from its title under the most specific first-placement type or ancestor, or the root if none matches.

**Tests:** `device/folders-placement.test.ts › places a new item from elsewhere under its type's first placement`, `device/folders-placement.test.ts › places a new item under the most specific first placement naming its type`.

### `folder-files/placement-create`

When a device gives an unplaced item a file, a device MUST create the item's `in-folder` edge with that path.

**Tests:** `device/folders-placement.test.ts › places a new item from elsewhere under its type's first placement`, `device/folders-placement.test.ts › writes the in-folder edge for a file made in the folder`, `device/folders-placement.test.ts › pushes a file that is not a document as a file item, its bytes uploaded first`.

### `folder-files/placement-checkout`

When a checked-out document is first bound and its item has no placement in the folder, a device MUST place its item where the file sits.

**Reason:** a checked-out file has no record, so a placement its item already has in the folder is left as it is (`folder-files/unproven-adds-only`).

**Tests:** `device/folders-placement.test.ts › places a checked-out file where it sits where its item has no placement, and moves no placement its item has`.

### `folder-files/placement-rename-only`

When a file is moved or renamed without a content change, a device MUST send only its placement change, unless it is a Markdown document whose new name is not in step with its title (`folder-documents/rename-title`) or a file item whose title is its old file name or the name `folder-documents/file-extension-added` makes from its title.

**Tests:** `device/folders-placement.test.ts › sends only the placement for a move under the same name`, `› sends only the placement for a rename of a document that is not Markdown`, `› sends a renamed file item's new name as its title, with the extension only where the person typed one`.

### `folder-files/placement-not-document`

When a device renders a file, a device MUST omit its `in-folder` edge from frontmatter and body links.

**Reason:** the `in-folder` edge type's `written_from` is `none` (`folder-documents/edge-written-nowhere`), since a file's place is where it sits.

**Tests:** `device/folders-placement.test.ts › writes the in-folder edge for a file made in the folder`.

### `folder-files/placement-give-way-duplicate`

When another device's existing placement causes this device's placement create to be refused as a duplicate, a device MUST follow the accepted placement, except where `folder-files/placement-saved-wins` moves it.

**Tests:** `device/folders-placement.test.ts › follows the placement another Mac made first, and leaves no refusal behind`, `device/fidelity.test.ts › matches the refusal of a second placement of one item in one folder`.

### `folder-files/placement-saved-wins`

If the server refuses as a duplicate the placement a device queued with the item it made from a person's new file, and the placement the server holds is still at its first version, then a device MUST move that placement to the file's path.

**Reason:** the server takes the item before its placement, so another device that hears of the item in between places it by its title. The place where a person saved the file wins over that one. A placement at a later version was changed since it was made, as when a person moved the file on the other device, so the device follows it. A file that a pull wrote has no place a person chose, so two devices that pull one unplaced item never move its placement in turn.

**Tests:** `device/folders-placement.test.ts › keeps a new note in the directory it was saved in when another Mac placed it before this Mac's placement landed`, `› follows the directory a person moved a new note to on another Mac before this Mac's placement landed`.

### `folder-files/placement-saved-unanswered`

While the server has not accepted or refused the placement a device queued with the item it made from a person's new file, or has refused it as a duplicate and the device has not read the placement the server holds, a device MUST keep the file where the person put it, whatever other placement of the item the device hears of.

**Reason:** the server's answer, and after a duplicate the version of the placement it holds, decides which placement stands. To follow the other one first would move a new file out of the directory it was saved in, and the device would then take that place for the person's.

**Tests:** `device/folders-placement.test.ts › keeps a new note in the directory it was saved in when another Mac placed it before this Mac's placement landed`, `› keeps a new note in the directory it was saved in while it cannot read the placement another Mac made first`.

### `folder-files/placement-give-way-stale`

When another device's accepted placement causes this device's move to be refused as stale, a device MUST follow the accepted placement.

**Tests:** `device/folders-placement.test.ts › follows another Mac's move of the same file, giving its own way`, `› settles two Macs that rename one note's file for one new title`.

### `folder-files/placement-give-way-count`

When a device gives way to another device's placement, a device MUST count the result as `gave_way`.

**Tests:** `device/folders-placement.test.ts › follows the placement another Mac made first, and leaves no refusal behind`, `device/folders-placement.test.ts › follows another Mac's move of the same file, giving its own way`.

### `folder-files/placement-give-way-queue`

When a device gives way to another device's placement, a device MUST remove its obsolete refused or blocked placement writes from the queue.

**Tests:** `device/folders-placement.test.ts › follows the placement another Mac made first, and leaves no refusal behind`, `device/folders-placement.test.ts › follows another Mac's move of the same file, giving its own way`.

### `folder-files/placement-give-way-later`

When a folder drains while its queue holds one of its placement writes that the server answered as stale or refused as a duplicate, a device MUST give way to the server's placement in that drain, or move it where `folder-files/placement-saved-wins` says so, whichever drain the answer came in, unless that drain found the server unable to answer or was stopped by a refused credential, an earlier give-way read in that drain met an environmental failure, or a watch waits to read for that write again (`folder-files/placement-give-way-watch-throttled`).

**Reason:** a give-way whose read failed is finished by a later drain that can read the server, so the copy does not keep showing a move the server answered as stale. Against a server that is failing, each further read would wait out its own timeout.

**Tests:** `device/folders-placement.test.ts › finishes giving way at a later drain when the read it gives way from fails`, `› keeps a move it cannot give way from while the read is refused %i, and fails no drain`, `› follows the placement another Mac made first, and leaves no refusal behind`.

### `folder-files/placement-give-way-read-fails`

If the read a device gives way from fails with an environmental failure or is refused, then a device MUST keep the placement write in the queue as the server answered it, and the working copy as it was.

**Reason:** only a read of the server's placement says where the file goes. A read refused `403` or `404` can be answered once the key or the item changes, so the write stays where the person can see it, withdraw it (`queue-and-verdicts/withdraw-takes-out`) or discard it, and a later drain reads again (`folder-files/placement-give-way-later`).

**Tests:** `device/folders-placement.test.ts › finishes giving way at a later drain when the read it gives way from fails`, `› keeps a move it cannot give way from while the read is refused %i, and fails no drain`.

### `folder-files/placement-give-way-drain-goes-on`

If the read a device gives way from fails with an environmental failure or is refused, then a device MUST complete the folder's drain and report every verdict it reached.

**Reason:** one placement the server cannot or will not let it read does not stop the rest of the folder from syncing.

**Tests:** `device/folders-placement.test.ts › finishes giving way at a later drain when the read it gives way from fails`, `› keeps a move it cannot give way from while the read is refused %i, and fails no drain`.

### `folder-files/placement-give-way-newer-kept`

When a device gives way from moves of an `in-folder` edge that the server answered as stale, a device MUST keep in the queue each write to that edge queued after the last of those moves.

**Reason:** a move made after the copy heard of the other machine's placement is based on it, and is the person's latest word on where the file goes.

**Tests:** `device/folders-placement.test.ts › keeps a move made after the one it gives way from`.

### `folder-files/placement-give-way-watch`

While a watch holds a placement write whose give-way read failed, a device MUST read for it again at most once a minute.

**Reason:** a watch drains at every pass, and a pass can start every second while changes wait, so a read refused for good, made again at each drain, would spend the key's rate limit. The exact threshold needs a fixture-controlled clock.

**Tests:** `device/binding-folders-placement.test.ts › suppresses a failed give-way reread before sixty seconds and reads again afterwards`.

### `folder-files/placement-give-way-watch-throttled`

While a watch holds a placement write whose give-way read failed, a device MUST suppress repeated reads for it across successive passes.

**Tests:** `device/folders-placement.test.ts › reads for a placement it could not give way from again at most once a minute while watching`.

### `folder-files/placement-newer-copy`

When a device gives way to another machine's placement, a device MUST retain a newer placement already held in its working copy instead of replacing it with the older placement read from the server.

**Tests:** `device/folders-placement.test.ts › follows a move it heard of after the read it gives way from`.

### `folder-files/placement-give-way-atomic`

When a device gives way to another machine's placement, a device MUST expose the server's placement and withdrawal of its own placement writes as one change to the working copy.

**Reason:** A concurrent caller must not observe the withdrawn local move without the placement that replaces it.

**Tests:** `device/binding-folders-placement.test.ts › exposes the accepted placement and withdrawal together while a reader observes the transaction`.

### `folder-files/placement-forget-unchanged`

When a placement read during giving way finds an edge missing from the server, a device MUST remove that edge from its working copy only if the edge has not changed in the copy since the read began.

**Tests:** `device/binding-folders-placement.test.ts › forgets a missing placement only if the copy has not changed since the read began (%s)`.

### `folder-files/placement-collision-order`

When several items claim one path, a device MUST rank existing placements by the later of the edge's creation time and the item's `restored_at`, and then by edge ID, ahead of unplaced items.

**Reason:** an item in the bin keeps its placement (`folder-files/placement-kept-bin`), and a file that the server placed at its path before the restore keeps the path. Every directory reads the same times from the server, so one that never heard the item was in the bin gives the path to the same item.

**Tests:** `device/folders-restored-live.test.ts › numbers a restored item's file beside the one that took its path, on each directory, whatever it heard`, `› keeps a picture that took the path of one in the bin`, `device/folders-placement.test.ts › places a file whose placement another item holds beside it, and writes none where its placement is unsafe`, `device/folders-placement.test.ts › gives a contested path to a placed item before an unplaced one, and to a file already there before a new one`, `device/folders-placement.test.ts › gives a path two Macs made a file at to the item placed there first, the same on every Mac`, `device/folders-contract-extra-c.test.ts › orders equal-time placement collisions by edge ID`.

### `folder-files/placement-embed-taken`

When a document's embed gives a file one path, and the file's `in-folder` edge names a numbered sibling of that path, a device MUST write the file at the path its edge names.

**Reason:** the file was numbered because another took the path, and the document still names that path. Without this rule, a picture nobody touched would lose its name when its own note is deleted and restored, and two directories could number the pictures differently and move them without end. The file keeps its number when the path is free again: a directory that slept meanwhile might then have to exchange two files, which `folder-files/placement-swap-waits` forbids.

**Tests:** `device/folders-restored-live.test.ts › keeps each picture's name when the note of the one at the plain name is deleted and restored before a directory hears`, `› follows the placement of a picture numbered beside the path its note names`, `› gives two pictures one pair of names on a directory that slept while the note of one was deleted and restored`.

### `folder-files/placement-collision-number`

When an item cannot keep a contested path, a device MUST use the first available numbered sibling name after removing any existing number suffix.

**Tests:** `device/folders-placement.test.ts › places a file whose placement another item holds beside it, and writes none where its placement is unsafe`, `device/folders-placement.test.ts › counts the free number past a file on disk, a path another item is placed at, and its own file`.

### `folder-files/placement-collision-free`

When choosing a numbered sibling path, a device MUST exclude paths occupied by other files or reserved by other placements while allowing the item's own file.

**Tests:** `device/folders-placement.test.ts › counts the free number past a file on disk, a path another item is placed at, and its own file`.

### `folder-files/placement-collision-none-free`

If a pull would write an item at a numbered sibling path, every name numbered from 2 to 10001 is excluded by the folder lists or not free under `folder-files/placement-collision-free`, and the item's file is not already at the path it would give up, then a device MUST leave the item unwritten and count it `unwritten`.

**Reason:** a search with no end would stop the whole pull over one item, and ten thousand numbers leave room for any folder a person keeps.

**Tests:** `device/folders-placement.test.ts › leaves an item unwritten where the folder has no free numbered name beside its path, and writes the others`.

### `folder-files/placement-collision-none-free-reason`

When a device leaves an item unwritten under `folder-files/placement-collision-none-free`, a device MUST give the item's `unwritten` flag a reason that says no free numbered name is beside the path.

**Tests:** `device/folders-placement.test.ts › leaves an item unwritten where the folder has no free numbered name beside its path, and writes the others`.

### `folder-files/placement-collision-none-free-rest`

When a device leaves an item unwritten under `folder-files/placement-collision-none-free`, a device MUST write the folder's other items in the same pull.

**Tests:** `device/folders-placement.test.ts › leaves an item unwritten where the folder has no free numbered name beside its path, and writes the others`.

### `folder-files/placement-collision-none-free-settled`

If a pull would write an item at a numbered sibling path, every name numbered from 2 to 10001 is excluded by the folder lists or not free under `folder-files/placement-collision-free`, and the item's file is already at the path it would give up, then a device MUST keep writing the item at that path.

**Reason:** the item that claims the path has no file there yet, so keeping the written item in place stops one contested name from leaving both items without changes.

**Tests:** `device/folders-placement.test.ts › keeps a written item at its path and leaves the item placed there first unwritten where no numbered name beside it is free`, `device/folders-placement.test.ts › numbers the item placed there first at its own numbered name where a written item keeps its path`.

### `folder-files/placement-collision-none-free-claimant`

When a device leaves an item's file at its path under `folder-files/placement-collision-none-free-settled` and no name numbered from 2 to 10001 beside the path is free under `folder-files/placement-collision-free` for the item that claimed the path, a device MUST leave that item unwritten and count it `unwritten`.

**Tests:** `device/folders-placement.test.ts › keeps a written item at its path and leaves the item placed there first unwritten where no numbered name beside it is free`.

### `folder-files/placement-collision-claimant-reason`

When a device leaves an item unwritten under `folder-files/placement-collision-none-free-claimant`, a device MUST give the item's `unwritten` flag a reason that says another item's file is at the path.

**Reason:** the file there is the folder's own, so the reason for a file the folder did not write would send the person looking for a stray file.

**Tests:** `device/folders-placement.test.ts › keeps a written item at its path and leaves the item placed there first unwritten where no numbered name beside it is free`.

### `folder-files/placement-bound-elsewhere-reason`

When a pull leaves an item unwritten because another item's bound file is at the item's path, and `folder-files/placement-collision-held-reason` does not apply, a device MUST give the item's `unwritten` flag a reason that says another item's file is at the path.

**Reason:** the file there is the folder's own, so the reason for a file the folder did not write would send the person looking for a stray file.

**Tests:** `device/folders-placement.test.ts › says another item's file is at the path for an item placed at the path of an item left unwritten`.

### `folder-files/placement-collision-same-bytes`

When a pull writes an item at a path equal to the path of another item's bound file without regard to case or Unicode normalization, the device has not journaled that file as deleted, and that file holds the bytes the item would be written with, a device MUST keep that file bound to the other item.

**Reason:** two file items can hold the same bytes, and matching bytes do not make one item's file the other's.

**Tests:** `device/folders-placement.test.ts › moves a written file item beside its path and writes the item placed there first, where both hold the same bytes (%s)`.

### `folder-files/placement-collision-count`

When a pull assigns a numbered sibling path, a device MUST count the item as `beside`.

**Tests:** `device/folders-placement.test.ts › places a file whose placement another item holds beside it, and writes none where its placement is unsafe`, `device/folders-placement.test.ts › gives a path two Macs made a file at to the item placed there first, the same on every Mac`, `device/folders.test.ts › writes notes that arrive with the name of a held file beside it, keeps the held file's bytes, and leaves a note placed at its path ahead of it unwritten`.

### `folder-files/placement-collision-held`

While a file in the folder is held, when an item whose placement edge ranks ahead of the held file's item under `folder-files/placement-collision-order` is to be written at a path equal to the held file's path without regard to case or Unicode normalization, a device MUST leave the held file at its path and count the item `unwritten`.

**Reason:** the person's held file cannot move, and numbering the item would rewrite a placement that wins the path once the file is fixed.

**Tests:** `device/folders.test.ts › writes notes that arrive with the name of a held file beside it, keeps the held file's bytes, and leaves a note placed at its path ahead of it unwritten`.

### `folder-files/placement-collision-held-reason`

When a device leaves an item unwritten under `folder-files/placement-collision-held`, a device MUST give the item's `unwritten` flag a reason that says a held file is at the path.

**Reason:** the file there is bound to an item, so the reason for an unbound file would send the person looking for a stray file instead of fixing the held one.

**Tests:** `device/folders.test.ts › writes notes that arrive with the name of a held file beside it, keeps the held file's bytes, and leaves a note placed at its path ahead of it unwritten`.

### `folder-files/placement-collision-write`

When a pull assigns a numbered sibling path, a device MUST move the item's placement edge to that path.

**Tests:** `device/folders-placement.test.ts › places a file whose placement another item holds beside it, and writes none where its placement is unsafe`, `device/folders-placement.test.ts › gives a path two Macs made a file at to the item placed there first, the same on every Mac`.

### `folder-files/placement-settles`

When devices have received the same accepted placements and settled path conflicts, a device MUST stop sending unchanged placements.

**Tests:** `device/folders-placement.test.ts › gives a path two Macs made a file at to the item placed there first, the same on every Mac`, `› settles two Macs that rename one note's file for one new title`.

### `folder-files/placement-outside`

When a placement is excluded by the folder lists, is inside a package, contains `..` or escapes through a symbolic link, a device MUST count it `outside`.

**Tests:** `device/folders-placement.test.ts › places a file whose placement another item holds beside it, and writes none where its placement is unsafe`, `device/folders.test.ts › does not walk into a package`.

### `folder-files/placement-outside-no-write`

When a placement is excluded by the folder lists, contains `..`, or escapes through a symbolic link, a device MUST NOT write the file at that path.

**Tests:** `device/folders-placement.test.ts › places a file whose placement another item holds beside it, and writes none where its placement is unsafe`.

### `folder-files/placement-outside-edge-kept`

When a placement is outside the paths the folder writes, a device MUST leave the edge's path unchanged.

**Tests:** `device/folders-placement.test.ts › places a file whose placement another item holds beside it, and writes none where its placement is unsafe`.

### `folder-files/placement-unsuited`

When a placement extension would change a document into a non-document or a file item into another MIME type, a device MUST count it `unsuited`.

**Tests:** `device/folders-placement.test.ts › writes no file where its placement would make it another kind of file`.

### `folder-files/placement-unsuited-no-write`

When a placement would make a file another kind of item, a device MUST NOT write the file at that path.

**Tests:** `device/folders-placement.test.ts › writes no file where its placement would make it another kind of file`.

### `folder-files/placement-filesystem-failure`

When the filesystem refuses a placement, a device MUST count the affected item `unwritten`.

**Tests:** `device/folders-placement.test.ts › skips a placement the filesystem refuses, and keeps the file where it was`.

### `folder-files/placement-filesystem-keeps`

When the filesystem refuses a placement, a device MUST retain the file at its previous path.

**Tests:** `device/folders-placement.test.ts › skips a placement the filesystem refuses, and keeps the file where it was`.

### `folder-files/placement-filesystem-continues`

When the filesystem refuses one placement, a device MUST continue processing other files.

**Tests:** `device/folders-placement.test.ts › skips a placement the filesystem refuses, and keeps the file where it was`.

### `folder-files/placement-refusal-no-repeat`

While a refused placement's path, settings, key ID, grant, and prior placement remain unchanged, a device MUST NOT resend that placement.

**Tests:** `device/folders-placement.test.ts › sends a placement the server refused once, until the settings or the key change`, `device/folders-placement.test.ts › takes a key it could not read when a placement was refused as unchanged, and does not send the placement again`, `device/folders-unproven.test.ts › keeps the person's file at its path when it is added again naming %s with the original placed at another path and the server refuses %s`.

### `folder-files/placement-refusal-new-path`

When a file moves after its placement was refused, a device MUST try the new path.

**Tests:** `device/folders-placement.test.ts › sends a placement the server refused once, until the settings or the key change`.

### `folder-files/placement-key-push`

When a push holds a refused placement, a device MUST reread the key's current grant before deciding whether to retry.

**Tests:** `device/folders-placement.test.ts › sends a refused placement again once the key's grant is restored, and not while the key cannot be read`.

### `folder-files/placement-key-watch`

While a watch holds refused placements, a device MUST limit key rereads, including failed reads, to at most once per minute.

**Reason:** The exact one-minute threshold needs a fixture-controlled clock; real-time watch fixtures prove suppression between passes and eventual recovery.

**Tests:** `device/binding-folders-placement.test.ts › suppresses a refused placement's key reread before sixty seconds and reads again afterwards, including failed reads (%s)`.

### `folder-files/placement-grant-restored`

When a watch observes that the placement grant has been restored, a device MUST retry the refused placement.

**Tests:** `device/folders-placement.test.ts › sends a refused placement again while watching, once the key's grant is restored, reading the key at most once a minute`.

### `folder-files/placement-key-unreadable`

When the key cannot be read, a device MUST treat it as unchanged for retrying refused placements.

**Tests:** `device/folders-placement.test.ts › sends a refused placement again once the key's grant is restored, and not while the key cannot be read`, `device/folders-placement.test.ts › takes a key it could not read when a placement was refused as unchanged, and does not send the placement again`.

### `folder-files/placement-refusal-cleared`

When a later placement for an item lands, a device MUST release that item's earlier placement refusal.

**Reason:** a later version of the same placement that names the same path, such as the device's own write of a file's form, is not a later placement, so the file stays where `folder-files/placement-refused-file-kept` keeps it.

**Tests:** `device/folders-placement.test.ts › follows another Mac's move of an item whose move it was refused`, `device/folders-placement.test.ts › sends a refused move again once a later placement of the item lands`.

### `folder-files/purged-placement-refusal`

When a refused placement belongs to an item no longer held in the working copy, a device MUST stop reporting that placement as refused.

**Tests:** `device/folders-identity.test.ts › lets go of a refused placement once its item is purged`.

### `folder-files/placement-refused-file-kept`

While a file's placement move is refused, a device MUST leave the file at the person's chosen path.

**Tests:** `device/folders-placement.test.ts › keeps a file where the person moved it when the server refuses the move`, `device/folders-unproven.test.ts › keeps the person's file at its path when it is added again naming %s with the original placed at another path and the server refuses %s`.

### `folder-files/placement-unplaced-count`

When a pull holds refused placements, a device MUST report their count as `unplaced`.

**Tests:** `device/folders-placement.test.ts › sends a placement the server refused once, until the settings or the key change`.

### `folder-files/placement-watch-notice`

While a refused-placement count is unchanged, the CLI MUST NOT repeat its watch notice for each eventful pass.

**Tests:** `device/folders-placement.test.ts › says the placements it holds back once while watching`.

### `folder-files/placement-add-permission`

If a key lacks `edge.in-folder:write`, then the CLI MUST refuse `folders add` naming that permission.

**Tests:** `device/folders-placement.test.ts › names the permission a key without in-folder write lacks, when it is added`, `device/fidelity.test.ts › matches the key a folder asks about when it is added`.

### `folder-files/placement-add-cleanup`

When `folders add` is refused for lacking placement permission, a device MUST remove every directory and file it created for the failed add.

**Tests:** `device/folders-placement.test.ts › names the permission a key without in-folder write lacks, when it is added`.

### `folder-files/placement-add-cleanup-keeps`

When `folders add` is refused for lacking placement permission, a device MUST keep every directory and file that existed before the add.

**Reason:** A directory being added often already holds the person's files, or the empty state directory that removing a folder leaves.

**Tests:** `device/folders-placement.test.ts › names the permission a key without in-folder write lacks, when it is added`.

### `folder-files/placement-not-membership`

When evaluating folder membership, a device MUST use the query independently of whether an item has a placement edge to the folder.

**Tests:** `device/folders-placement.test.ts › does not let placement decide what it holds`.

### `folder-files/placement-current-path`

When an item has a file bound in the directory but no placement edge, a device MUST keep that file at its current path.

**Tests:** `device/folders-contract-extra-c.test.ts › keeps an unplaced file at its checked-out path instead of its title`.

### `folder-files/placement-swap-waits`

When two remote placements swap paths occupied by each other's files, a device MUST leave both files unchanged.

**Tests:** `device/folders-contract-extra-c.test.ts › leaves both files intact when their remote placements swap`.

### `folder-files/placement-swap-count`

When two remote placements swap paths occupied by each other's files, a device MUST count both items as `unwritten`.

**Tests:** `device/folders-contract-extra-c.test.ts › leaves both files intact when their remote placements swap`.

### `folder-files/placement-move-publish-first`

If writing a moved file at its new placement fails, then a device MUST leave the file whole with the bytes it had, at its previous path where the rename that moves it has not been made and at its new path where it has.

**Tests:** `device/folders-contract-extra-c.test.ts › keeps the moved file whole when writing it at its new placement fails, and leaves emptied directories after success`, `device/folders-placement.test.ts › keeps a file at its old path, whole, when the rename that moves it is refused`.

### `folder-files/placement-empty-directories`

When a file moves to a new placement, a device MUST retain the directories emptied by that move.

**Tests:** `device/folders-contract-extra-c.test.ts › keeps the moved file whole when writing it at its new placement fails, and leaves emptied directories after success`.

### `folder-files/placement-add-non-key`

When `GET /keys/current` answers `403 forbidden` for a credential that is not a key, a device MUST allow folder addition without requiring a key's `in-folder` grant.

**Tests:** `device/folders-contract-extra-c.test.ts › accepts a non-key credential when the current-key door answers forbidden`.

### `folder-files/placement-key-watch-throttled`

When a watch cannot read the current key, a device MUST suppress repeated key requests across successive passes.

**Tests:** `device/folders-placement.test.ts › asks a key it could not read again at most once a minute while watching`.

## The file's form

A document's form is how its frontmatter is written, apart from what it says: its top-level keys in order, which of them are empty, and each value's style (plain, single-quoted, double-quoted, a block of text, a date written as a day, or a flow or block list, with the style of the list's items). The item's `in-folder` edge carries it as `form` (`edges/folder-form-kept`), so a directory that never had the file writes it as the directory that made it did.

### `folder-files/form-sent`

Where the server's `in-folder` edge type declares a `form`, when a device places a document it read from its directory, a device MUST send the document's form as the `form` of the item's `in-folder` edge.

**Tests:** `device/folders-form-live.test.ts › sends a file's form on its placement, holding each key's style and no value or comment`.

### `folder-files/form-no-value`

A device MUST NOT send a frontmatter value or a frontmatter comment in a `form`.

**Reason:** the item already holds the values, and a value kept on the edge would outlive the item's own change.

**Tests:** `device/folders-form-live.test.ts › sends a file's form on its placement, holding each key's style and no value or comment`.

### `folder-files/form-refused-key`

If a document shows a key whose value the item does not hold, because the server or the device refused that change, then a device MUST leave the key out of the `form` it sends.

**Reason:** a form names only what the item took, so a key the server refused never reaches the edge or another directory.

**Tests:** `device/folders-form-live.test.ts › leaves a key whose change was refused out of a file's form`.

### `folder-files/form-changed`

When a person changes a document so that its form differs from the `form` its `in-folder` edge holds, a device MUST send the new form once the server has taken the change to the item.

**Tests:** `device/folders-form-live.test.ts › sends a changed form from the directory where the file changed, and rewrites no file elsewhere for it`.

### `folder-files/form-filled`

When a device reads a document whose `in-folder` edge holds no `form`, and whose form differs from the one a device writes for the item where its edge holds none, a device MUST send the document's form once.

**Reason:** a directory that followed the folder before forms existed fills them in without a change to the files.

**Tests:** `device/folders-form-live.test.ts › fills the form of a placement that holds none once, from a directory where a person wrote the file`.

### `folder-files/form-fill-unformed`

If a document's `in-folder` edge holds no `form` and the document's form is the one a device writes for the item where its edge holds none, then a device MUST NOT send the document's form.

**Reason:** such a file stands for no person's way of writing it, so a directory that only holds files Marfa wrote leaves the form to the directory where a person wrote the file.

**Tests:** `device/folders-form-live.test.ts › fills the form of a placement that holds none once, from a directory where a person wrote the file`.

### `folder-files/form-written`

When a device writes a document its directory does not hold and the item's `in-folder` edge holds a `form`, a device MUST write the frontmatter keys in the form's order, each value in the form's style where that style shows the value the item holds.

**Reason:** two directories of one folder then hold the same bytes for the same item.

**Tests:** `device/folders-form-live.test.ts › writes each file new to a second directory as the directory that made it wrote it`.

### `folder-files/form-beyond`

When a device writes a document its directory does not hold and the item's `in-folder` edge holds a `form`, a device MUST write each key the form does not hold after the form's keys, in the style it uses for an item no file has shown.

**Reason:** the form says nothing of such a key, so it is written as every directory writes it.

**Tests:** `cli/folder.test.ts › names a conflicted edit and the file its text went to, in words`.

### `folder-files/form-empty`

When a device writes a document its directory does not hold, a device MUST write each key that the `form` of the item's `in-folder` edge holds as empty, and that the item holds no value for, as an empty key.

**Tests:** `device/folders-form-live.test.ts › writes each file new to a second directory as the directory that made it wrote it`.

### `folder-files/form-day`

If the `form` of the item's `in-folder` edge writes a date as a day, and the item's value is not exactly midnight UTC, then a device MUST write the value's full time.

**Reason:** a day alone is read back as midnight UTC, so writing a later time as a day would change it.

**Tests:** `device/folders-form-live.test.ts › writes a day only for a time that is midnight in UTC, and the full time otherwise`.

### `folder-files/form-unread`

If the `form` of an item's `in-folder` edge is larger than the limit a device sends a form within, or puts a block list's items further right than that limit, then a device MUST write the item's document as it writes one whose edge holds no `form`.

**Reason:** any credential that may write the edge can set its `form`, so a device follows only a form it could have sent itself, and one bad form never stops a pull.

**Tests:** `device/folders-form-live.test.ts › writes a file as with no form where its placement holds a form beyond the limits a device sends one within`.

### `folder-files/form-none`

When a device writes a document its directory does not hold and the item's `in-folder` edge holds no `form`, a device MUST write the frontmatter in the order and styles it uses for an item no file has shown.

**Tests:** `device/folders-form-live.test.ts › writes each file new to a second directory as the directory that made it wrote it`.

### `folder-files/form-alone-no-rewrite`

When only the `form` of an item's `in-folder` edge changes, a device MUST NOT rewrite the item's file.

**Reason:** a form says how a file is written, not what it says, so a directory's own copy stays as it is.

**Tests:** `device/folders-form-live.test.ts › sends a changed form from the directory where the file changed, and rewrites no file elsewhere for it`.

### `folder-files/form-older-server`

Where the server's `in-folder` edge type declares no `form`, a device MUST NOT send a `form`.

**Reason:** an older server refuses an `in-folder` property it does not declare, and the placement still goes without it.

**Tests:** `device/folders-form-live.test.ts › sends no form to a server whose in-folder edge type declares none`.

## Ending a placement

### `folder-files/placement-end-departure`

When a file leaves a folder because its item left the query's states, other than for the bin, a device MUST delete that folder's `in-folder` edge for the item.

**Tests:** `device/folders-identity.test.ts › ends a folder's placement of an item that leaves by state, and places it again when it returns`, `device/folders.test.ts › lets a paused file whose item left by state go when the removal is put back, rather than journaling it again`.

### `folder-files/placement-kept-bin`

When an item whose file a folder holds goes to the bin, by a delete of its file or otherwise, a device MUST keep the folder's `in-folder` edge for the item.

**Reason:** the edge is the only record of the file's path and form that every directory of the folder reads, so the file can go back where it was once the item is restored.

**Tests:** `device/folders-identity.test.ts › keeps a folder's placement of an item that is trashed, and writes its file there again on restore`, `device/folders-identity.test.ts › keeps a folder's placement of an item whose file the person deleted`, `device/folders-contract-c-retry.test.ts › keeps the placement of a missing file already trashed on another device`, `cli/folder.test.ts › keeps a folder's placement of an item put in the bin, and writes its file there again on restore`.

### `folder-files/placement-bin-no-name`

While an item is in the bin, a device MUST count the path its `in-folder` edge names as free.

**Reason:** the path holds no file, so a file a person makes or renames there keeps the name they gave it.

**Tests:** `device/folders-restored-live.test.ts › gives a retitled note the plain name of an item in the bin`.

### `folder-files/placement-end-transfer`

When a file moves to another directory on the machine and its original folder's query no longer holds its item, a device MUST delete the original folder's `in-folder` edge for the item.

**Tests:** `device/folders-one-mac-moves.test.ts › ends a folder's placement of an item whose file the person moved to the folder that holds it, and keeps it for a file it keeps`, `cli/folder.test.ts › ends a folder's placement of an item whose file the person moved to the folder that holds it, and no sooner`.

### `folder-files/placement-last-binding`

When a bound file moves or is renamed within its directory and its placement edge still exists, a device MUST update that `in-folder` edge rather than end it and create another.

**Reason:** A move changes the placement path without creating a new relationship.

**Tests:** `device/binding-folders-placement.test.ts › keeps the existing placement edge when its file moves, and when the file is deleted`.

### `folder-files/placement-end-retry`

If ending a departing file's placement fails locally, then a device MUST retain the file's binding so a later pass can retry ending the placement.

**Tests:** `device/folders-identity.test.ts › keeps the file and the placement where ending the placement fails, and ends it at the next push`, `device/folders-one-mac-moves.test.ts › ends the placement of a file moved to another folder at the next push where ending it fails`.

### `folder-files/placement-purge-no-delete`

When an item's purge removes its placement from the working copy, a device MUST NOT send a separate deletion of that placement.

**Tests:** `device/folders-identity.test.ts › sends nothing to end the placement of a purged item, which the purge took with it`.

### `folder-files/placement-held-transfer`

When a file moves to a directory whose folder does not hold its item but its original folder's query still holds the item, a device MUST retain the original folder's placement.

**Tests:** `device/folders-one-mac-moves.test.ts › keeps a file moved to a folder that does not hold its item there, unmatched, and the folder it left writes its file again and keeps its placement`.

### `folder-files/placement-unmatched-kept`

While a folder retains an item's file as `unmatched`, a device MUST retain that folder's placement of the item.

**Tests:** `device/folders-identity.test.ts › keeps a folder's placement of an item whose file stays where it is`.

### `folder-files/placement-restore-new`

When a folder's query holds an item again after its placement ended, a device MUST place the item using the current first-placement setting or title as for a new item.

**Tests:** `device/folders-identity.test.ts › ends a folder's placement of an item that leaves by state, and places it again when it returns`.

### `folder-files/placement-end-count`

When a pull queues the end of a placement, a device MUST count that end in the pull report's `ended` field.

**Tests:** `device/folders-one-mac-moves.test.ts › ends a folder's placement of an item whose file the person moved to the folder that holds it, and keeps it for a file it keeps`, `device/folders-identity.test.ts › ends a folder's placement of an item that leaves by state, and places it again when it returns`.

### `folder-files/placement-end-same-push`

When a folder sync's pull ends a placement, a device MUST send that end in the same sync unless `folder-sync/push-server-unavailable`, `folder-sync/push-credential-stopped` or `folder-sync/push-undelivered` prevents a further drain.

**Tests:** `device/folders-one-mac-moves.test.ts › ends a folder's placement of an item whose file the person moved to the folder that holds it, and keeps it for a file it keeps`, `device/folders-identity.test.ts › ends a folder's placement of an item that leaves by state, and places it again when it returns`.

### `folder-files/placement-end-already-gone`

When the server answers a placement's deletion with `edge_not_found`, a device MUST treat that placement as ended.

**Tests:** `device/folders-identity.test.ts › takes the end of a placement another machine ended first as done`.

### `folder-files/placement-end-refused-queue`

When the server refuses a placement's deletion for the key's grant, a device MUST retain the refused deletion in the queue.

**Tests:** `device/folders-identity.test.ts › asks once for the end of a placement the server refuses, and reports it`.

### `folder-files/placement-end-refused-once`

While a refused placement deletion remains in the queue, a device MUST NOT queue another deletion of the same placement.

**Tests:** `device/folders-identity.test.ts › asks once for the end of a placement the server refuses, and reports it`.

## File writes and recovery

### `folder-files/write-no-echo`

When a scan follows a device's own file write, a device MUST NOT treat that write as a user create or edit.

**Tests:** `device/folders-placement.test.ts › does not read its own writes back as changes`.

### `folder-files/write-whole`

When a device writes a document, file item or settings file, a device MUST publish complete bytes or leave the previous file intact.

**Tests:** `device/folders-identity.test.ts › writes a file whole beside it and renames it over, so a failed write leaves the old one`, `device/folders-identity.test.ts › keeps its settings file its own when a crash cuts off writing it`, `device/folders-placement.test.ts › writes a file item's bytes as its file, and reports them absent where it cannot fetch them`.

### `folder-files/write-attributes`

When a device replaces an existing file, a device MUST retain its supported extended attributes.

**Tests:** `device/folders-identity.test.ts › writes a file whole beside it and renames it over, so a failed write leaves the old one`.

### `folder-files/write-creation-date`

When a device on macOS replaces an existing file whose birth time is after the Unix epoch, a device MUST keep the file's creation date where the file system can set one.

**Reason:** Finder and other apps sort files by that date. A file with a birth time of zero or earlier has no identity a scan can use, so its replacement takes the current date.

**Tests:** `device/folders-identity.test.ts › writes a file whole beside it and renames it over, so a failed write leaves the old one`.

### `folder-files/write-crash-no-edit`

When a file write crashes before its new bytes land, a device MUST NOT send the previous file content as a user edit during recovery.

**Tests:** `device/folders-identity.test.ts › keeps a file a crash cut off writing as its own, and sends nothing for it`, `device/folders-identity.test.ts › restores a styled file's agreement after a pull crashes before landing`.

### `folder-files/write-crash-new-no-delete`

When a new file write crashes before the file lands, a device MUST NOT journal that absent file as a user deletion.

**Tests:** `device/folders-identity.test.ts › journals no delete for a new file a crash cut off writing`.

### `folder-files/write-crash-status`

When a write crashes before replacing an unchanged existing file, the CLI MUST report that file as `in_step` during recovery.

**Tests:** `device/folders-identity.test.ts › keeps a file a crash cut off writing as its own, and sends nothing for it`.

### `folder-files/write-crash-temporary-cleanup`

When a crashed writer is no longer running, a device MUST remove its abandoned temporary files from the directories it walks at the next scan.

**Tests:** `device/folders-identity.test.ts › keeps a file a crash cut off writing as its own, and sends nothing for it`.

### `folder-files/write-crash-settings`

When a settings-file write crashes before landing, a device MUST retain the old file as its own prior write rather than send it as an edit.

**Tests:** `device/folders-identity.test.ts › keeps its settings file its own when a crash cuts off writing it`.

### `folder-files/write-crash-move-kept`

When a pull's move of a file is cut off after the file is renamed and before the move is recorded, a device MUST NOT queue deletion of the item while its file is at the new path.

**Tests:** `device/folders-placement.test.ts › keeps the item when %s cuts off another Mac's move after the rename`.

### `folder-files/write-editor-race`

When a person changes or replaces a file after a pull last read it, a device MUST NOT overwrite or remove that change.

**Tests:** `device/folders-identity.test.ts › leaves a file it would take away or rewrite where the person saved it %s its last look`, `device/folders-placement.test.ts › keeps a save made while a move writes the file, in the moved file`.

### `folder-files/write-displaced-put-back`

If a person's save takes a file's path after a device last read the file and before the device replaces or removes it, then a device MUST put that save back at the path.

**Reason:** an editor saves by renaming a new file over the old one, so the file a device moves out of the path can be the person's save rather than the file it read.

**Tests:** `device/folders-identity.test.ts › leaves a file it would take away or rewrite where the person saved it %s its last look`, `device/folders-placement.test.ts › keeps a save made to the moved file %s the last look while an old buffer is taken over it`.

### `folder-files/write-displaced-kept-beside`

If another file takes the path of a file outside the folder's `.marfa` directory while a device puts a person's save back at it, then a device MUST move the save to the first free numbered name beside the path, as `folder-files/placement-collision-number` numbers it.

**Tests:** `device/folders-contract-extra-c.test.ts › keeps a second save made as the first goes back beside the file, and reports it`, `device/folders-placement.test.ts › keeps a save made to the moved file under a numbered name where another file took its path meanwhile`.

### `folder-files/write-displaced-none-free`

If a device would move a person's save to a numbered name beside a path under `folder-files/write-displaced-kept-beside`, `folder-files/write-retained-beside` or `folder-documents/moved-save-kept-beside`, and no name numbered from 2 to 10001 beside the path is free, then a device MUST keep the save under its name of the form `.marfa-kept-<id>.tmp`.

**Reason:** the save is the person's, and a search with no end would stop the folder while it holds the save outside its path.

**Tests:** `device/folders-contract-extra-c.test.ts › keeps a second save under its kept name where no numbered name beside the file is free, and reports it`, `device/folders-open-writer.test.ts › keeps what a program wrote to a file it set aside under its kept name, where a person saved over the path and no numbered name beside it is free`.

### `folder-files/write-displaced-settings-kept`

If another file takes the path of the folder's settings file while a device puts a person's save back at it, then a device MUST keep the save in the folder's root under a name of the form `.marfa-kept-<id>.tmp`.

**Reason:** a device reads no other file in `.marfa` as settings, and clears what else is there.

**Tests:** `device/folders-contract-extra-c.test.ts › keeps a second save of the folder's settings file in the folder's root, and reports it`.

### `folder-files/write-kept-reported`

When a device keeps a person's file beside its path or under a name of the form `.marfa-kept-<id>.tmp`, other than a text it keeps under `folder-sync/conflict-use-item-kept`, a device MUST report that file in `flagged` with the flag `kept`.

**Tests:** `device/folders-contract-extra-c.test.ts › keeps a second save made as the first goes back beside the file, and reports it`, `device/folders-contract-extra-c.test.ts › keeps and reports a file under a name kept for a file moved out of its path, while cleaning an abandoned one`, `device/folders-contract-extra-c.test.ts › keeps a second save of the folder's settings file in the folder's root, and reports it`, `device/folders-contract-extra-c.test.ts › keeps the file it moved out, and does not bring it back, where the person deleted the file a cut-off pull left`, `device/folders-contract-extra-c.test.ts › keeps a second save under its kept name where no numbered name beside the file is free, and reports it`.

### `folder-files/write-retained-not-swept`

While a file has a name of the form `.marfa-kept-<id>.tmp`, a device MUST NOT remove it when a scan cleans up abandoned temporary files.

**Reason:** a device moves a file out of its path under such a name before it knows whether the file holds a person's save.

**Tests:** `device/folders-contract-extra-c.test.ts › keeps and reports a file under a name kept for a file moved out of its path, while cleaning an abandoned one`.

### `folder-files/write-crash-displaced-kept`

When a device stops after it moved a file out of its path and before it settled what it moved, where its record of the move names only directories in the folder, a device MUST, at its next scan or pull, put a person's save it moved back at the path or beside it.

**Tests:** `device/folders-contract-extra-c.test.ts › puts a save back when a pull is cut off after moving it out of its path`, `device/folders-placement.test.ts › counts nothing missing when it finishes taking an old buffer after a crash`.

### `folder-files/write-crash-delete-kept`

If a person deletes the file a device wrote at a path before the device settles the file it moved out of that path, then a device MUST NOT put the moved file back at the path.

**Reason:** a device moves a file out of a path by exchanging it with the new one, or, where the volume cannot exchange names, puts the moved file back only while its own new file still waits under its temporary name, so once the new file has taken the path, an empty path is the person's delete.

**Tests:** `device/folders-contract-extra-c.test.ts › keeps the file it moved out, and does not bring it back, where the person deleted the file a cut-off pull left`, `device/folders-contract-extra-c.test.ts › keeps the file it moved out where the person deleted the file a cut-off pull left on a volume with no exchange`.

### `folder-files/write-crash-no-exchange-restored`

Where a volume cannot exchange two names in one step, if a device stops after it moved a file out of its path and before its new file took the path, then a device MUST put the moved file back at the path at its next scan or pull.

**Tests:** `device/folders-contract-extra-c.test.ts › puts the file back where a pull on a volume with no exchange was cut off before the new file took the path`.

### `folder-files/write-crash-displaced-followed`

If a directory moves within the folder after a device moved a file in it out of its path and before the device settled that file, then a device MUST put a person's save it moved back at the file's path in the directory where it now is.

**Tests:** `device/folders-contract-extra-c.test.ts › puts a save back in its directory where that directory moved after a pull was cut off`.

### `folder-files/write-crash-displaced-binding-followed`

If a directory moves within the folder after a pull moved a file in it out of its path and before the device settled that file, then a device MUST keep the file's item bound to the file at its path in the directory where it now is.

**Reason:** the scan after the settlement then finds the item's file moved, as it would had the pull not stopped, and binds no other file to the item.

**Tests:** `device/folders-contract-extra-c.test.ts › keeps an item bound to its file where its directory moved after a pull was cut off %s`.

### `folder-files/write-crash-displaced-remounted`

If the volume that holds the folder is mounted again after a device moved a file out of its path and before the device settled that file, then a device MUST settle that file as `folder-files/write-crash-displaced-kept` says.

**Reason:** a volume mounted again can carry another device number, while each directory and file keeps its inode number.

**Tests:** `device/folders-contract-extra-c.test.ts › puts a save back where the volume was mounted again after a pull was cut off`.

### `folder-files/write-crash-displaced-not-replaced`

If another directory takes the name of a directory in which a device moved a file out of its path before the device settled that file, then a device MUST NOT put back or remove a file in the other directory.

**Tests:** `device/folders-contract-extra-c.test.ts › puts a save back in its directory where that directory moved after a pull was cut off`.

### `folder-files/write-crash-displaced-moved-listed-once`

While a file that a device moved out of its path and has not settled is in a directory that moved within the folder, a device MUST list that file in the folder's status only at the path where it now is.

**Tests:** `device/folders-contract-extra-c.test.ts › lists a save it moved out of its path once, where its directory moved within the folder`.

### `folder-files/write-crash-displaced-unfound-reported`

When a full scan walks the whole folder and does not find a file that a device moved out of its path and has not settled under a record that names only directories in the folder, a device MUST report that file in `flagged` with the flag `kept` and a reason that says the file is no longer in the folder.

**Reason:** the file's directory left the folder or was deleted, so a device cannot put the file back. Where the directory went, the file stays under its `.marfa-kept-<id>.tmp` name.

**Tests:** `device/folders-contract-extra-c.test.ts › reports a save it moved out of its path once, after the directory it was in left the folder`.

### `folder-files/write-crash-displaced-unfound-once`

When a full scan has reported a file as `folder-files/write-crash-displaced-unfound-reported` says, if the folder does not hold that file, then a device MUST NOT report it again.

**Reason:** only a walk of the whole folder shows that the file is in none of it, and a report repeated at every pass would never end.

**Tests:** `device/folders-contract-extra-c.test.ts › reports a save it moved out of its path once, after the directory it was in left the folder`.

### `folder-files/write-crash-displaced-unfound-status`

While a device cannot find in the folder the directory of a file it moved out of its path and has not settled under a record that names only directories in the folder, and no full scan has reported that file as `folder-files/write-crash-displaced-unfound-reported` says, a device MUST list that file in the folder's status as `held` with the flag `kept`.

**Tests:** `device/folders-contract-extra-c.test.ts › reports a save it moved out of its path once, after the directory it was in left the folder`.

### `folder-files/write-no-exchange`

Where a volume cannot exchange two names in one step, if a file appears at a file's path while a device replaces that file, then a device MUST leave the file that appeared and count the item `unwritten`.

**Tests:** `device/folders-contract-extra-c.test.ts › leaves a file made at the path while a volume with no exchange has the old file moved aside`.

### `folder-files/write-no-exchange-no-replace`

If a volume can neither exchange two names in one step nor rename a file without replacing, then a device MUST leave an existing file it would replace unchanged and count its item `unwritten`.

**Reason:** with neither, a device cannot replace a file without risking a save the person makes as it does so.

**Tests:** `device/folders-contract-extra-c.test.ts › leaves a file unwritten where the volume can neither exchange names nor rename without replacing`, `device/folders-contract-b.test.ts › leaves an existing file unwritten, and a trashed item's file in place, on an exFAT volume`.

### `folder-files/write-no-replace-removal`

If a volume cannot rename a file without replacing, then a device MUST leave a file a pull would remove in place and count its item `unwritten`.

**Reason:** a device removes a file by renaming it out of its path, and a rename that can replace could carry away a save the person makes as it goes.

**Tests:** `device/folders-contract-extra-c.test.ts › leaves a trashed item's file in place where the volume cannot rename without replacing`, `device/folders-contract-b.test.ts › leaves an existing file unwritten, and a trashed item's file in place, on an exFAT volume`.

### `folder-files/write-new-target-race`

When a file appears after an absent target was checked, a device MUST leave the appearing file untouched.

**Tests:** `device/folders-identity.test.ts › keeps a file that appears after an absent landing target was checked`.

### `folder-files/write-failure-binding`

When a replacement landing fails, a device MUST retain the previous item's binding and deletion journal at that path.

**Tests:** `device/folders-placement.test.ts › restores another item's binding and journal when a landing fails`.

### `folder-files/write-render-report`

When a document cannot be rendered safely, a device MUST report its path, item, and reason in `flagged`.

**Tests:** `cli/folder.test.ts › preserves %s edits and continues pulling another document`.

### `folder-files/write-render-continues`

When one document cannot be rendered safely, a device MUST continue writing other documents.

**Tests:** `cli/folder.test.ts › preserves %s edits and continues pulling another document`.

### `folder-files/write-settings-failure`

When a settings file cannot be written, a device MUST report `settings.unwritten`.

**Tests:** `device/folders-identity.test.ts › reports a settings file it cannot write, and goes on`.

### `folder-files/write-settings-continues`

When a settings file cannot be written, a device MUST continue the folder pass.

**Tests:** `device/folders-identity.test.ts › reports a settings file it cannot write, and goes on`.

### `folder-files/write-permissions`

When a device replaces an existing file, a device MUST retain its permission bits except where the item's executable property requires changing executable bits.

**Tests:** `device/folders-contract-extra-c.test.ts › preserves a replaced file's permission bits`.

### `folder-files/write-live-temporary`

While the process that owns a temporary publication file is running, a device MUST NOT remove that temporary file during scan cleanup.

**Tests:** `device/folders-contract-extra-c.test.ts › retains temporary files owned by a live process while cleaning an abandoned one`.

### `folder-files/write-no-replace-unavailable`

If atomic no-replace publication is unavailable for an absent target, then a device MUST fail that write without falling back to a replacing rename.

**Tests:** `device/folders-contract-extra-c.test.ts › fails an unsupported no-replace publication safely and succeeds once it is available`.

### `folder-files/write-no-replace-recovery`

When atomic no-replace publication becomes available after a failed write, a device MUST retry the file at a later pull.

**Tests:** `device/folders-contract-extra-c.test.ts › fails an unsupported no-replace publication safely and succeeds once it is available`.

### `folder-files/write-render-unwritten`

When a document cannot be rendered safely, a device MUST count it `unwritten`.

**Tests:** `cli/folder.test.ts › preserves %s edits and continues pulling another document`.

### `folder-files/write-read-only`

When an existing file is read-only, a device MUST leave it unchanged during a pull.

**Tests:** `device/folders-contract-a.test.ts › keeps a read-only document unchanged when another device changes its item`.

## Files a program holds open for writing

A device looks at which programs hold a file open for writing before it replaces or removes the file. On macOS it sees only the programs of the account it runs under, so a program of the root account or of another account is outside these rules there.

### `folder-files/write-open-writer-kept`

When a device finds that a program holds a file open for writing, a device MUST NOT replace or remove the file, including to change only its `marfa_id` or `marfa_version` line.

**Reason:** a program that holds a file open keeps writing to the file it opened, so a write that moves another file into the path loses everything the program writes after it.

**Tests:** `device/folders-open-writer.test.ts › leaves the file while the program holds it, and sends what the program wrote after the push`, `› writes the id into a new file once the program writing it closes it`.

### `folder-files/write-open-writer-reported`

When a pull leaves a file because a program holds it open for writing, a device MUST count the file in the report's `busy` and report it in `flagged` with the flag `busy`.

**Tests:** `device/folders-open-writer.test.ts › leaves the file while the program holds it, and sends what the program wrote after the push`.

### `folder-files/write-open-writer-retried`

When a pull left a file because a program held it open for writing and the program has since closed it, a device MUST write the file at its next pull.

**Tests:** `device/folders-open-writer.test.ts › leaves the file while the program holds it, and sends what the program wrote after the push`, `› writes the id into a new file once the program writing it closes it`.

### `folder-files/write-open-writer-sent`

When a program writes to a file through a descriptor it held open across a pull, a device MUST send what the program wrote at the next push.

**Tests:** `device/folders-open-writer.test.ts › leaves the file while the program holds it, and sends what the program wrote after the push`, `› writes the id into a new file once the program writing it closes it`.

### `folder-files/write-retained-held`

When a device replaces or removes a file and cannot tell that no program holds it open for writing, a device MUST keep the file it moved out under a name of the form `.marfa-kept-<id>.tmp`.

**Reason:** a device cannot always tell, as on a network volume, inside a sandboxed app or when a program opens the file during the pull.

**Tests:** `device/folders-open-writer.test.ts › keeps a file it set aside where it cannot tell whether a program writes to it, and puts back what the program wrote`, `› keeps a file it set aside while a program holds it open, and deletes it once the program closes it unchanged`.

### `folder-files/write-retained-put-back`

When a program writes to a file a device keeps under a name of the form `.marfa-kept-<id>.tmp` under a record that names only directories in the folder, and the path the file came from holds the file the device wrote there, a device MUST move the kept file back to that path at its next scan or pull.

**Tests:** `device/folders-open-writer.test.ts › keeps a file it set aside where it cannot tell whether a program writes to it, and puts back what the program wrote`.

### `folder-files/write-retained-put-back-version`

When a device sends what a program wrote to a file with a `marfa_version` line that it moved back from a name of the form `.marfa-kept-<id>.tmp`, a device MUST send it as an edit of the version the file showed when the device moved it out: the version its `marfa_version` line named, or the version of the device's own edit where the device moved the file out only to rewrite that line after the edit landed.

**Reason:** what the program wrote is based on the file it held, not on the file the pull wrote, so an edit another machine made since then meets it as any concurrent edit does, and neither is lost.

**Tests:** `device/folders-open-writer.test.ts › sends what a program wrote to a file it set aside as an edit of the version the file held, so another machine's edit meanwhile is kept`, `› keeps a file it set aside where it cannot tell whether a program writes to it, and puts back what the program wrote`, `› sends what a program wrote to a document set aside under a record an earlier release kept with no base as an edit of the version its line names`.

### `folder-files/write-retained-base-apart`

When a device moves a `.txt` note or a file item out to a name of the form `.marfa-kept-<id>.tmp`, a device MUST keep the version and fingerprint the folder's record held for it apart from the base it records for the file a pull writes in its place.

**Reason:** the kept file and its replacement are two generations of the item, and the program's buffer was made from the first, so recording the replacement's base over it would send the buffer as an edit of a version it never saw. The device keeps them before it moves the file, so a device that stops part way still has them.

**Tests:** `device/folders-open-writer.test.ts › sends what a program wrote to a .txt note it set aside as an edit of the version and fingerprint the folder held, so another machine's edit meanwhile is kept`, `› keeps what a program wrote to a file item it set aside as a conflicted copy, where another machine changed its bytes meanwhile`, `› sends what a program wrote to a .txt note it set aside on the version the folder held, where %s`.

### `folder-files/write-retained-put-back-kinds`

When a device sends what a program wrote to a `.txt` note or a file item that it moved back from a name of the form `.marfa-kept-<id>.tmp`, and none of `folder-files/write-retained-put-back-bytes`, `folder-files/write-retained-put-back-unproven` and `folder-files/write-retained-put-back-no-base` applies, a device MUST send it as an edit of the version and fingerprint the folder's record held for the file when the device moved it out, or, where the record then held only the device's own edit still waiting for an answer, as an edit of the version and fingerprint the answer to that edit gave.

**Reason:** neither carries a `marfa_version` line, so the record is the only mark of the version the program's buffer was made from. An edit another machine made since then meets the program's as any concurrent edit does: the server merges the two, or keeps both texts where both changed the note's body (`versions/auto-keep-both`). A buffer read from the device's own edit is read from the version that edit made, which only the answer names.

**Tests:** `device/folders-open-writer.test.ts › sends what a program wrote to a .txt note it set aside as an edit of the version and fingerprint the folder held, so another machine's edit meanwhile is kept`, `› sends what a program wrote to a .txt note it set aside on the version the folder held, where %s`, `device/folders-put-back-live.test.ts › keeps the other writer's edit and the program's text, as a conflicted copy where both changed the note`, `› sends the program's save as a plain edit where no other writer changed the note`.

### `folder-files/write-retained-put-back-bytes`

If a program wrote to a file item that a device moved out to a name of the form `.marfa-kept-<id>.tmp`, and the device cannot show from the folder's record that the item holds the bytes the file held when the device moved it out, then a device MUST keep what the program wrote as a conflicted copy of the item, as `folder-files/unproven-different-copy` keeps a file.

**Reason:** a file item's bytes take the last writer's under its type's merge policy (`types/merge-policy`), so an edit of the older version would replace the other writer's bytes, which would then survive only in the item's history. The record shows the bytes the item holds only where a pull wrote them, or where the answer to the device's own edit merged no other change; an answer that merged another writer's change does not show that the item kept the bytes the edit sent.

**Tests:** `device/folders-open-writer.test.ts › keeps what a program wrote to a file item it set aside as a conflicted copy, where another machine changed its bytes meanwhile`.

### `folder-files/write-retained-put-back-unproven`

If a file a device keeps under a name of the form `.marfa-kept-<id>.tmp` leaves that name before the device records moving it back, as a stop after the move leaves it, and the path it came from holds a file the device cannot prove is either the kept file or the file the device wrote there, then a device MUST hold the file at the path as `folder-files/unproven-held` holds a file whose base is unproven.

**Reason:** a file saved again in place of the one moved back, as an editor's safe save does, or a new file that takes the freed inode, may hold what the program wrote, and sending it on the version the pull wrote would replace another writer's edit. The device proves the file by its device, inode and birth time together, because an inode is reused once its file is deleted.

**Tests:** `device/folders-open-writer.test.ts › holds what a program wrote to a .txt note it moved back and then found as a new file after a stop, and keeps it as a copy rather than send it on the pull's version`.

### `folder-files/write-retained-put-back-no-base`

If a device moves a `.txt` note or a file item back from a name of the form `.marfa-kept-<id>.tmp` under a record that holds no version the file was moved out at, then a device MUST hold the file as `folder-files/unproven-held` holds a file whose base is unproven.

**Reason:** a record an earlier release wrote, or one kept for a file whose own record named no generation, leaves nothing that proves which version the program's buffer was made from, and the version a pull wrote since is not it.

**Tests:** `device/folders-open-writer.test.ts › holds what a program wrote to a .txt note set aside under a record an earlier release kept with no base, and keeps it as a copy`.

### `folder-files/write-retained-beside`

If a program writes to a file a device keeps under a name of the form `.marfa-kept-<id>.tmp` under a record that names only directories in the folder, and the path the file came from holds a file other than the one the device wrote, then a device MUST move the kept file to the first free numbered name beside the path, as `folder-files/placement-collision-number` numbers it.

**Tests:** `device/folders-open-writer.test.ts › keeps what a program wrote to a file it set aside beside the path, where a person saved over the path meanwhile`.

### `folder-files/write-retained-discarded`

When a file a device keeps under a name of the form `.marfa-kept-<id>.tmp` under a record that names only directories in the folder is unchanged since the device moved it out and no program holds it open for writing, a device MUST delete it at its next scan or pull.

**Reason:** a change to the file's mode, times or extended attributes alone, as a tag in Finder makes, leaves it unchanged.

**Tests:** `device/folders-open-writer.test.ts › keeps a file it set aside while a program holds it open, and deletes it once the program closes it unchanged`, `› keeps a file it set aside whose mode and times alone changed as unchanged, and deletes it once no program holds it`.

### `folder-files/write-retained-unknown-week`

Where a device cannot tell whether a program holds open for writing a file it keeps under a name of the form `.marfa-kept-<id>.tmp` under a record that names only directories in the folder, a device MUST delete the file at its first scan or pull once seven days have passed since it moved the file out with the file unchanged.

**Reason:** a device that cannot tell would otherwise keep every file it replaces there for ever.

**Tests:** `device/folders-open-writer.test.ts › deletes a file it set aside unchanged a week after it could not tell whether a program writes to it`.

### `folder-files/write-retained-reported`

While a device keeps a file in a directory of the folder under a name of the form `.marfa-kept-<id>.tmp` because a program may still write to it, a device MUST list the file in the folder's status with the flag `kept` and a reason that says why it is kept.

**Tests:** `device/folders-open-writer.test.ts › lists a file it keeps for a program that might still write to it, and deletes it when the owner discards it`.

### `folder-files/write-retained-listed`

A device MUST list, in `folders kept` and through a binding, each file a folder keeps because a program may still write to it, with the path it came from where its record names it, and whether the last look found a program holding it open, could not tell, or has not looked yet.

**Tests:** `device/folders-open-writer.test.ts › lists a file it keeps for a program that might still write to it, and deletes it when the owner discards it`, `› keeps a file it set aside while a program holds it open, and deletes it once the program closes it unchanged`, `› lists through a binding a file a folder keeps, and discards it %s as folders kept does`.

### `folder-files/write-retained-discard`

When the owner confirms `folders kept --discard`, or an app discards a folder's kept files through a binding, a device MUST settle each file the folder keeps under a record it can read and that names only directories in the folder as `folder-files/write-retained-put-back`, `folder-files/write-retained-beside` and `folder-files/write-retained-discarded` settle it, taking it that no program holds the file open for writing.

**Tests:** `device/folders-open-writer.test.ts › lists a file it keeps for a program that might still write to it, and deletes it when the owner discards it`, `› puts back a file it kept that a program wrote to, when the owner discards the files it keeps`, `› lists through a binding a file a folder keeps, and discards it %s as folders kept does`.

### `folder-files/write-retained-unread-listed`

A device MUST list, in `folders kept` and through a binding, each file a folder keeps under a name of the form `.marfa-kept-<id>.tmp` under a record it cannot read and whose readable part names no place outside the folder, with the reason `Marfa could not read its record`.

**Reason:** a device cannot tell whether a program wrote to such a file, so it keeps the file until the owner decides.

**Tests:** `device/folders-open-writer.test.ts › lists a file it keeps under a record it cannot read, and deletes it when the owner discards it`, `› lists through a binding a file kept under a record it cannot read, and discards it only %s as set aside`.

### `folder-files/write-retained-unread-discard`

When the owner confirms `folders kept --discard`, or an app discards a folder's kept files through a binding, a device MUST delete each file the folder keeps under a name of the form `.marfa-kept-<id>.tmp` under a record it cannot read and whose readable part names no place outside the folder, where the file holds the bytes the record says were set aside.

**Tests:** `device/folders-open-writer.test.ts › lists a file it keeps under a record it cannot read, and deletes it when the owner discards it`, `› lists through a binding a file kept under a record it cannot read, and discards it only %s as set aside`.

### `folder-files/write-retained-unread-written-kept`

When the owner confirms `folders kept --discard`, or an app discards a folder's kept files through a binding, a device MUST NOT delete a file the folder keeps under a record it cannot read where the file's bytes differ from the bytes the record says were set aside, or the record holds no hash of them.

**Reason:** a program may have written to the file after it was set aside, and with its record unread the device cannot put the file back, so it keeps the file listed for the owner to look at.

**Tests:** `device/folders-open-writer.test.ts › keeps a file it keeps under a record it cannot read when a program wrote to it, though the owner discards`, `› lists through a binding a file kept under a record it cannot read, and discards it only %s as set aside`.

### `folder-files/write-retained-discard-written-meanwhile`

If a program writes to a file a folder keeps under a name of the form `.marfa-kept-<id>.tmp` after the owner's discard begins and before the device's last look at the file, then a device MUST NOT delete the file.

**Reason:** the owner agreed to lose the file as it was, not a save made as the discard ran. The device moves the file to a name of its own before that last look, so a save by name after it reaches no file the device deletes. A file it does not delete is listed where it is (`folder-files/write-retained-discard-left-listed`) and settled as `folder-files/write-retained-discard` and `folder-files/write-retained-unread-written-kept` say.

**Tests:** `device/folders-open-writer.test.ts › never deletes a kept file a program writes to as the owner discards it, where its record %s`.

### `folder-files/write-retained-discard-left-listed`

If a discard leaves a kept file under a name other than the one it was listed at, as when the device stops or cannot delete the file, then a device MUST list the file in `folders kept` at the name that holds it, whether or not it can read its record of the discard, until the file is put back, proved gone (`folder-files/write-retained-discard-proved-gone`) or its record is forgotten (`folder-files/write-retained-forget`).

**Reason:** the owner needs the file's current name to recover or delete it.

**Tests:** `device/folders-open-writer.test.ts › lists a kept file under the name it is left at where a discard %s, until it is deleted`, `› lists a file a stopped discard left under a record it cannot read until the owner forgets the record once the file is gone`.

### `folder-files/write-retained-discard-proved-gone`

If a discard stops after it moved a kept file to a name of its own, then a device MUST end its record of the file only once it finds that name empty in the directory the discard used.

**Reason:** a directory with the same name may be another directory, and the file may still be in the one that moved away. A record the device made without the directory's identity, or cannot read, is ended only by the owner (`folder-files/write-retained-forget`).

**Tests:** `device/folders-open-writer.test.ts › stops listing a file a stopped discard left once it is gone from the directory the discard used`, `› keeps listing a file a stopped discard left once another directory takes its directory's name, until the owner forgets it`.

### `folder-files/write-retained-discard-unproved-listed`

If a device cannot prove that the file a stopped discard left is gone, as when the directory the discard used is no longer at its path, another directory has that directory's name or the device cannot read its record of the discard, and the record names only directories in the folder, then a device MUST list the file's path in `folders kept` with a reason that names `marfa folders kept --forget`.

**Reason:** the owner can find and delete the file, and only the owner can say the record is no longer needed. A file, a symbolic link or a symbolic link loop at the directory's path means the directory is no longer at its path: the device follows no link there.

**Tests:** `device/folders-open-writer.test.ts › keeps listing a file a stopped discard left once another directory takes its directory's name, until the owner forgets it`, `› keeps listing a file a stopped discard left once %s takes its directory's path, until the owner forgets it`, `› lists a file a stopped discard left under a record it cannot read until the owner forgets the record once the file is gone`.

### `folder-files/write-retained-discard-unreadable-listed`

If a device cannot read the directory a stopped discard used, and the record names only directories in the folder, then a device MUST list the file the discard left in `folders kept` with a reason that says the device cannot read that directory.

**Reason:** the directory is still at its path, so the file may still be in it. The owner learns what stops the device from settling the record, and once the device can read the directory it settles the record as `folder-files/write-retained-discard-proved-gone` says.

**Tests:** `device/folders-open-writer.test.ts › keeps listing a file a stopped discard left while it cannot read the directory the discard used, and forgets its record only once it can`.

### `folder-files/write-retained-forget`

When the owner confirms `folders kept --forget` for a path, a device MUST clear its record of a stopped discard at that path only where `folders kept` lists that record and the device finds nothing at the path.

**Reason:** a path that holds a file, or that names a file the device still keeps, is not a record the owner can drop without losing track of a file. Where the directory the path names is no longer at its path, nothing is at the path. Where the device cannot read that directory, it cannot find that nothing is there, so it refuses with that reason.

**Tests:** `device/folders-open-writer.test.ts › lists a file a stopped discard left under a record it cannot read until the owner forgets the record once the file is gone`, `› forgets no file it keeps and no path it holds no record for`, `› keeps listing a file a stopped discard left once another directory takes its directory's name, until the owner forgets it`, `› keeps listing a file a stopped discard left once %s takes its directory's path, until the owner forgets it`, `› keeps listing a file a stopped discard left while it cannot read the directory the discard used, and forgets its record only once it can`.

### `folder-files/write-retained-forget-no-delete`

When the owner confirms `folders kept --forget`, a device MUST NOT delete any file.

**Tests:** `device/folders-open-writer.test.ts › keeps listing a file a stopped discard left once another directory takes its directory's name, until the owner forgets it`, `› keeps listing a file a stopped discard left once %s takes its directory's path, until the owner forgets it`, `› forgets no file it keeps and no path it holds no record for`.

## A record that names a place outside the folder

A record of a file a device moved out of its path, kept because a program may still write to it, or began to discard names a place outside the folder where that place is not a relative path of plain names, such as an absolute path or one with a `..` component.

### `folder-files/write-crash-outside-untouched`

A device MUST NOT open, change, move or delete anything at a place that a record of a file it moved out of its path, kept or began to discard names outside the folder.

**Reason:** nothing a device can read shows that the directory at that path is the one the record named, so acting there can change or delete another directory's files.

**Tests:** `device/folders-outside-records.test.ts › leaves a file a record keeps outside the folder, and reports it at every scan and pull`, `› settles the same record when it names a place in the folder, the witness`, `› lists a kept file outside the folder with no date, and leaves it through folders kept --discard and a binding`, `› deletes the same kept file at folders kept --discard where its record names a place in the folder, the witness`.

### `folder-files/write-crash-outside-kept`

If a record of a file a device moved out of its path, kept or began to discard names a place outside the folder, then a device MUST keep that record, whatever is at that place, whether or not the device can read the rest of the record, and whatever a discard or seven days would do to a file kept in the folder.

**Reason:** nothing at the path does not prove the file gone, because the volume that holds it may not be mounted.

**Tests:** `device/folders-outside-records.test.ts › leaves a file a record keeps outside the folder, and reports it at every scan and pull`, `› lists a kept file outside the folder with no date, and leaves it through folders kept --discard and a binding`.

### `folder-files/write-crash-outside-reported`

When a scan that may change files, or a pull, settles a folder's records, a device MUST report in `flagged`, with the flag `kept`, the file each record that names a place outside the folder sets aside, at its full path as the record names it, with a reason that names that path and says Marfa does not change files outside the folder.

**Tests:** `device/folders-outside-records.test.ts › leaves a file a record keeps outside the folder, and reports it at every scan and pull`, `› lists a kept file outside the folder with no date, and leaves it through folders kept --discard and a binding`.

### `folder-files/write-retained-outside-undated`

A device MUST list, in `folders kept` and through a binding, each file a folder keeps under a record it can read that names a place outside the folder and that a stopped discard did not leave, with no date of deletion, as not looked at, and with a reason that says Marfa does not change files outside the folder.

**Tests:** `device/folders-outside-records.test.ts › lists a kept file outside the folder with no date, and leaves it through folders kept --discard and a binding`.

## Deletion, purges and missing directories

### `folder-files/delete-grace`

When a bound file disappears, a device MUST defer its item deletion for the five-second rename grace.

**Reason:** The exact grace boundary requires a fixture-controlled clock; real-time fixtures assert deferral and cancellation but not the threshold.

**Tests:** `device/binding-folders-clock.test.ts › defers a missing file until the five-second rename grace ends`.

### `folder-files/delete-grace-keeps-watch-awake`

While the rename grace of a missing file in a watched directory runs, a device MUST go on running passes until a pass has decided the file's deletion.

**Reason:** a pass that measures the grace once at its sweep and again at its end can pass the file over and then rest, so no pass decides the deletion until a file event or the next full pass.

**Tests:** `device/binding-folders-clock.test.ts › sends the delete of a file whose grace ends after the sweep passed it over, with no event to wake the watch`.

### `folder-files/delete-rename-cancels`

When a file returns at its own path or a new name within the rename grace, a device MUST cancel its journaled deletion.

**Tests:** `device/folders-placement.test.ts › takes the old path out of the journal when the file comes back under a new name`, `device/folders-placement.test.ts › takes a file out of the journal when it comes back under its own name`, `device/folders-placement.test.ts › defers a delete past the rename grace`.

### `folder-files/delete-remote-revives`

When another device changes a deleted item in content its file shows during the rename grace and no other registered directory holds the file's move, a device MUST restore the file from the changed item.

**Reason:** A file another folder holds as this one moved is the item's file there, and written back here it would read there as a copy (`folder-files/moved-not-revived`, `folder-files/uncertain-move-no-replacement`). A file whose move cannot be told yet comes back once the sweep finds it in no folder (`folder-files/missing-file-changed-revives`), or when the person keeps it and writes it back (`folder-files/missing-file-held-write-back`). A file whose folders both hold its item is not a move (`folder-files/item-in-folders-delete`), so it is written back.

**Tests:** `device/folders-identity.test.ts › writes a deleted file back when another device changes its item inside the grace, and sends no delete`, `device/folders-retitled-links.test.ts › comes back where its file was deleted and another device's edit arrives with its rewritten links`, `device/folders-pass-writeback.test.ts › writes a remote change into a file in place, and brings back a file deleted after the scan once its delete is journaled`, `device/folders-one-mac-moves.test.ts › still writes back a file deleted where both folders hold its item when another device changes it`, `device/folders-held-links.test.ts › writes back a deleted held file when another device changes its item inside the grace`.

### `folder-files/refused-delete-restores`

If the server refuses the deletion a folder queued for a missing file's item, then a device MUST restore the file from the item at the next pull, where the folder still holds the item.

**Reason:** The person sees the file again and can delete it again. The deletion leaves the folder's queue, also where another write would wait for its grant (`queue-and-verdicts/blocked-retried-itself`), since one left there would keep the file away and could put the item in the bin weeks later. A server that failed to answer the deletion, or that refused the credential, has not refused the deletion. Where the item changed elsewhere before the deletion reached the server, the folder no longer holds what the file showed, so any change of version wins. A change heard inside the grace wins only where the file shows it (`folder-files/delete-remote-revives`, `folder-files/delete-unshown-change`).

**Tests:** `device/folders-restored-live.test.ts › brings back a deleted file whose item changed elsewhere before the deletion reached the server, and says so`, `device/folders-identity.test.ts › says that the deletion of a deleted file's item was refused, and writes the file back: %s`.

### `folder-files/refused-delete-behind`

If the deletion a folder queued for a missing file's item waits for an earlier change of the item that the server refused for a missing grant, then a device MUST restore the file from the item at the next pull, with that change, where the folder still holds the item.

**Reason:** The deletion needs a grant too, so it would keep the file away for as long as the change waits.

**Tests:** `device/folders-identity.test.ts › says that the deletion of a deleted file's item was refused, and writes the file back: %s`.

### `folder-files/refused-delete-same-push`

When the CLI waits out a rate limit that refused a request for restoring a file under `folder-files/refused-delete-restores`, the CLI MUST restore the file in the same command.

**Tests:** `device/folders-identity.test.ts › says a refused deletion once and writes the file back in the same push, where a rate limit refused the read after it`.

### `folder-files/refused-delete-said`

If the deletion a folder queued for a missing file's item does not stand under `folder-files/refused-delete-restores` or `folder-files/refused-delete-behind` and the item is not in the bin, then the CLI MUST say once in the command's report that the item was not trashed and why.

**Tests:** `device/folders-identity.test.ts › says that the deletion of a deleted file's item was refused, and writes the file back: %s`, `› says a refused deletion once and writes the file back in the same push, where a rate limit refused the read after it`.

### `folder-files/delete-credential-refused-waits`

If the server refuses the credential of a folder that has queued the deletion of a missing file's item, then a device MUST keep the deletion queued until a working credential is kept.

**Tests:** `device/folders-restored-live.test.ts › calls no item trashed whose deletion waits for a working credential, and trashes it once there is one`.

### `folder-files/delete-credential-refused-said`

If the server refuses the folder's credential in the run that queues the deletion of a missing file's item, then the CLI MUST say that the deletion waits and that the item was not trashed.

**Tests:** `device/folders-restored-live.test.ts › calls no item trashed whose deletion waits for a working credential, and trashes it once there is one`.

### `folder-files/delete-conflicted-save-restores`

When a save of a file that has since been deleted goes to a conflicted copy, a device MUST restore the file from its item at the next pull, where the folder still holds the item.

**Reason:** The item kept another writer's text, which the file never showed. The person's text is in the conflicted copy.

**Tests:** `device/folders-second-save-live.test.ts › writes a file deleted while its save waited, where that save then goes to a conflicted copy`.

### `folder-files/delete-revived-cancels`

When a deleted file is revived by a visible remote change, a device MUST cancel its journaled deletion.

**Tests:** `device/folders-identity.test.ts › writes a deleted file back when another device changes its item inside the grace, and sends no delete`.

### `folder-files/delete-revived-count`

When a deleted file is revived by a visible remote change, a device MUST count it `revived`.

**Tests:** `device/folders-identity.test.ts › writes a deleted file back when another device changes its item inside the grace, and sends no delete`, `device/folders-one-mac-moves.test.ts › holds files deleted while another folder could not be read, and writes back the items another device changed once the person keeps them`.

### `folder-files/delete-unshown-change`

When a deleted item advances in version without changing content its file shows, other than the names of wiki links and edge lines that still name the same items, a device MUST retain the journaled deletion.

**Reason:** each device writes an item's new title into the links that name it (`folder-documents/body-link-retitled`) and into edge lines, so a changed name alone is nobody's edit of the deleted document. Any other change beside it is one, and so is a name whose item the device cannot tell (`folder-files/delete-remote-revives`).

**Tests:** `device/folders-retitled-links.test.ts › stays deleted where its file was deleted before its links named the item by its new title`, `device/folders-identity.test.ts › sends a person's delete of a file whose item moved on elsewhere in nothing the file shows`, `device/folders-identity.test.ts › keeps a deleted raw-text file gone after a version step even when its body looks like YAML`.

### `folder-files/delete-before-first-write`

When a person deletes a bound file before a device first writes its `marfa_id` line into it, a device MUST retain the journaled deletion while the item has not changed in content the file showed.

**Reason:** The lines a device adds on its first write, such as `marfa_id`, `type` and `tier`, were never content the file showed, so their absence from the deleted file is no change made elsewhere.

**Tests:** `device/folders-pass-writeback.test.ts › does not write back a file deleted after the scan, and journals the delete`, `device/binding-folders-clock.test.ts › writes back no file deleted between a watch pass's scan and its pull, and sends its delete after the grace`.

### `folder-files/delete-of-found-render`

When a person deletes a bound file that a device found holding exactly its item's rendered bytes, a device MUST retain the journaled deletion while the item has not changed in content the file showed.

**Reason:** A folder added over files an earlier copy wrote binds them without writing them, so it holds no version line of its own for them. The file showed the version line its bytes carry, and its absence from what the device would write now is no change made elsewhere. A render over a file keeps its comments, empty properties and formatting, so the deletion is the person's own whatever of those the file held, and the item goes to the bin with its values.

**Tests:** `device/folders-identity.test.ts › trashes the item of a file it found as its item renders once the person deletes it`.

### `folder-files/missing-held-line-unchanged`

When a person deletes a bound file that a device holds because a name on one of its edge lines matched no item, matched more than one item, or could not be looked up, a device MUST retain the journaled deletion while the item has not changed in content the file showed, counting that line as unchanged while the item still has every edge the device last recorded for the line and names no item the line did not name.

**Reason:** The held name never reached the item, so its absence from what the device would write now is no change made elsewhere. Counted as one, the deletion could not stand and the file could not come back either, since a held file's bytes are the person's to mend, and the missing file would stay in the folder's record for good. An item made since under the held name does not count either, because the line never reached the item. An edge another device removed from the line, or a name it added, is a change made elsewhere, and the file comes back under `folder-files/missing-file-changed-revives` or `folder-files/delete-remote-revives`, written as the item renders, without the held name.

**Tests:** `device/folders-held-links.test.ts › trashes the item of a deleted file held for a parent no item is named for`, `› trashes the item of a deleted held file once an item of the held name appears`, `› writes back a deleted held file when another device removes an edge its held line made`, `› writes back a deleted held file when another device adds an edge to its held line`.

### `folder-files/missing-refused-edit-unchanged`

When a person deletes a bound file whose edit the server refused, a device MUST retain the journaled deletion while the item has not changed in content the file showed, counting the refused edit as unchanged while the item is still at the version the file showed and no other write of the device's to the item waits.

**Reason:** The refused edit never reached the item, and the device reads back the item in its place, so its absence from what the device would write now is no change made elsewhere. Counted as one, a pull would write the file back inside the grace and the person's delete of their own file would never stand. A refused edit spends no version, so a change another device makes to the item's properties moves its version and brings the file back under `folder-files/missing-file-changed-revives`. The server changes tags, state and edges without a version step, so they are still compared, a refused tag or state change aside. A write of the device's own that the server has not answered sits in the working copy at the version it was based on, so while one waits the whole item is compared.

**Tests:** `device/folders-held-links.test.ts › trashes the item of a deleted file whose edit the server refused`, `› writes back a deleted file whose edit the server refused when another device archives its item`, `device/folders-refused-bytes-live.test.ts › leaves a picture, $name, deleted whose new bytes the server refused, and writes it again, no longer refused, once its item changes`, `› writes back a picture renamed and then deleted, rather than trash bytes it never showed`.

### `folder-files/missing-refused-line-unchanged`

When a person deletes a bound file with a `type`, `tier` or `occurred_at` line that the server refused, a device MUST retain the journaled deletion while the item has not changed in other content the file showed.

**Reason:** a later save of the text lands and moves the item's version, so the refused line can't be told from a change made elsewhere by the version (`folder-files/missing-refused-edit-unchanged`).

**Tests:** `device/folders-refused-edit-live.test.ts › leaves a note deleted whose type the server refused, after a later save of its text landed`.

### `folder-files/missing-refused-edit-revived`

When a pull writes back a missing file that held a refused edit, tag, state or edge line, a device MUST stop flagging the file `refused` for that change.

**Reason:** the file then shows the item and none of what was refused, and a file still held would take no later change.

**Tests:** `device/folders-refused-bytes-live.test.ts › leaves a picture, $name, deleted whose new bytes the server refused, and writes it again, no longer refused, once its item changes`.

### `folder-files/pull-missing-file-not-written`

If a folder pull reaches an item whose bound file is missing from a path the folder's lists take outside any nested folder, neither journaled as deleted nor put back by a restore of a paused removal, then a device MUST NOT write the item's file.

**Reason:** A file gone since the scan read it was moved or deleted by the person, and only the next scan can tell which. Written back, a moved file reads as its copy and becomes a second item, and a deleted one returns. Once the next scan journals a deletion, `folder-files/delete-remote-revives` and `folder-files/moved-not-revived` decide whether the file comes back; a restore asks for it back under `folder-guards/restore-disk-files`. No scan reaches a path the lists no longer take or one inside a nested folder, so nothing there would tell a move from a delete, and the item's file is written where the item wants it.

**Tests:** `device/folders-pass-writeback.test.ts › does not write back a file moved after the scan, and the next scan follows the move`, `› does not write back a file renamed with its title line after the scan, and keeps its item`, `› does not write back a file deleted after the scan, and journals the delete`, `› keeps the edit of a file moved and edited after the scan, and makes no second item`, `› writes back none of a burst of files moved and deleted after the scan`, `› writes a remote change into a file in place, and brings back a file deleted after the scan once its delete is journaled`, `› counts a file the pull wrote itself and deleted after the scan as unwritten, not unchanged`, `device/folders-one-mac-moves.test.ts › does not write back a file moved to another folder between a pass's scan and its pull`, `device/binding-folders-clock.test.ts › writes back no file moved between a watch pass's scan and its pull, and follows the move on the next pass`, `› writes back no file deleted between a watch pass's scan and its pull, and sends its delete after the grace`, `device/folders.test.ts › holds the files of a directory it cannot read, and goes on with the rest`.

### `folder-files/pull-missing-file-unwritten-count`

When a folder pull does not write an item's file under `folder-files/pull-missing-file-not-written`, a device MUST count the item as `unwritten`.

**Tests:** `device/folders-pass-writeback.test.ts › does not write back a file moved after the scan, and the next scan follows the move`, `› does not write back a file deleted after the scan, and journals the delete`, `› writes back none of a burst of files moved and deleted after the scan`, `› counts a file the pull wrote itself and deleted after the scan as unwritten, not unchanged`, `device/folders-one-mac-moves.test.ts › does not write back a file moved to another folder between a pass's scan and its pull`.

### `folder-files/pull-missing-file-moved-keeps-item`

When a bound file moves within a directory between a folder scan and the pull that follows it, a device MUST bind the moved file to the same item at the next scan.

**Tests:** `device/folders-pass-writeback.test.ts › does not write back a file moved after the scan, and the next scan follows the move`, `› does not write back a file renamed with its title line after the scan, and keeps its item`, `› keeps the edit of a file moved and edited after the scan, and makes no second item`, `› writes back none of a burst of files moved and deleted after the scan`, `device/binding-folders-clock.test.ts › writes back no file moved between a watch pass's scan and its pull, and follows the move on the next pass`.

### `folder-files/delete-path-reused`

When another item takes a deleted file's path, a device MUST retain the original item's journaled deletion.

**Tests:** `device/folders-placement.test.ts › keeps a person's journaled delete when another item is placed at its path`.

### `folder-files/delete-left-by-state`

When a locally deleted item leaves the folder query by state during the grace, a device MUST send its deletion after the grace.

**Tests:** `device/folders-identity.test.ts › sends a person's journaled delete of an item that leaves by state, and none for one trashed elsewhere`.

### `folder-files/delete-already-trashed`

When a locally deleted item is already trashed, a device MUST NOT send another item deletion.

**Tests:** `device/folders-identity.test.ts › sends a person's journaled delete of an item that leaves by state, and none for one trashed elsewhere`.

### `folder-files/delete-at-startup`

When a tracked file is absent at startup, a device MUST journal its deletion as it would a file removed while running.

**Tests:** `device/folders-placement.test.ts › journals a delete that happened while it was not running`.

### `folder-files/root-gone-no-delete`

While the directory is missing or replaced by another directory, a device MUST NOT trash its items because the original files cannot be read.

**Tests:** `device/folders-identity.test.ts › trashes nothing while its directory is gone, and says so`, `device/folders-identity.test.ts › reads, writes and trashes nothing in a copy put in its directory's place`.

### `folder-files/root-gone-watch`

While the directory is missing, the CLI MUST report that the directory cannot be found.

**Tests:** `device/folders-identity.test.ts › trashes nothing while its directory is gone, and says so`.

### `folder-files/root-gone-watch-continues`

While the directory is missing, the CLI MUST keep the watch running.

**Tests:** `device/folders-identity.test.ts › trashes nothing while its directory is gone, and says so`.

### `folder-files/root-return-watch`

When the directory returns, a device MUST resume the running watch's work.

**Tests:** `device/folders-identity.test.ts › trashes nothing while its directory is gone, and says so`.

### `folder-files/root-no-recreate`

When the root directory disappears during a pull, a device MUST NOT recreate it.

**Tests:** `device/folders-identity.test.ts › does not make its directory anew when it goes away during a pull`.

### `folder-files/root-write-count`

When the root directory disappears before a file write, a device MUST count the blocked write `unwritten`.

**Tests:** `device/folders-identity.test.ts › does not make its directory anew when it goes away during a pull`.

### `folder-files/walk-directory-gone`

When a directory that a device walks disappears during the walk, a device MUST report it in `directories` with flag `gone`.

**Tests:** `device/folders-identity.test.ts › journals no missing file in a pass a directory went away from while it was walked`.

### `folder-files/walk-gone-no-journal`

When a folder inventory is incomplete because an entry cannot be read or identified, a device MUST NOT journal missing files from that incomplete inventory.

**Tests:** `device/folders-identity.test.ts › journals no missing file in a pass a directory went away from while it was walked`.

### `folder-files/root-gone-scan-report`

When a scan detects that the directory has been replaced since the directory was opened, a device MUST report the reason in `root_gone`.

**Tests:** `device/folders-contract-a.test.ts › reports root_gone and ignores a replacement directory while watching`.

### `folder-files/root-gone-no-replacement-edit`

While the opened directory is replaced by a different directory, a device MUST NOT send item or settings edits read from that replacement.

**Tests:** `device/folders-contract-a.test.ts › reports root_gone and ignores a replacement directory while watching`.

### `folder-files/root-gone-no-replacement-write`

While the opened directory is replaced by a different directory, a device MUST leave the replacement's files unchanged.

**Tests:** `device/folders-contract-a.test.ts › reports root_gone and ignores a replacement directory while watching`.

### `folder-files/root-gone-pull-report`

When a pull detects that the root directory disappeared or was replaced after the directory was opened, a device MUST report the reason in `root_gone`.

**Tests:** `device/binding-folders-placement.test.ts › reports root_gone when a retained folder's directory is replaced before its pull`.

### `folder-files/root-gone-command-refusal`

When the directory is missing, the CLI MUST refuse `folders status`, `folders confirm`, and `folders restore` with the reason.

**Tests:** `device/folders-contract-a.test.ts › refuses status and removal decisions while the folder directory is missing`.

### `folder-files/walk-gone-no-deletion`

When a folder inventory is incomplete because an entry cannot be read or identified, a device MUST defer already journaled item deletions until a complete walk succeeds.

**Tests:** `device/folders-contract-a.test.ts › sends no journaled deletion from an incomplete walk and resumes after a complete walk`, `device/folders-one-mac-moves.test.ts › holds cross-directory moves and older deletions behind an unidentified %s`.

### `folder-files/walk-prior-directory-removal`

When a directory was deleted before a walk began, a device MUST journal its tracked files as missing.

**Tests:** `device/folders-contract-a.test.ts › journals files from a directory removed before the walk begins`.

### `folder-files/delete-trashed-status`

When a locally missing file's item has already been trashed elsewhere, the CLI MUST report that file as waiting on `scan` rather than `delete`.

**Tests:** `device/folders-contract-a.test.ts › reports a locally missing item already trashed elsewhere as waiting on scan`.

### `folder-files/delete-missing-not-pull-removal`

When a pull encounters files already deleted locally, a device MUST exclude those absent files from its `removed` and `kept` counts.

**Tests:** `device/folders-contract-a.test.ts › reports a locally missing item already trashed elsewhere as waiting on scan`.

### `folder-files/purged-file-remove`

When a catch-up has applied an item's purge, its file's path remains admitted, its bytes remain those the device wrote, it is not kept by `folder-files/departed-unsent-edit-kept` or `folder-files/reread-departed-file-kept`, and no large-removal pause applies (`folder-guards/pull-removal-paused`), a device MUST remove that file at the next pull where the filesystem permits removal.

**Tests:** `device/folders-identity.test.ts › removes a purged item's file where its bytes are the folder's own, and says so`.

### `folder-files/purged-file-count`

When a pull removes a purged item's file, a device MUST count that file in both `removed` and `purged`.

**Tests:** `device/folders-identity.test.ts › removes a purged item's file where its bytes are the folder's own, and says so`.

### `folder-files/purged-edit-preserve`

When a purged item's file has changed since the device last wrote it, a device MUST preserve that file during a pull.

**Tests:** `device/folders-identity.test.ts › keeps a purged item's file the person changed since the folder wrote it, and says so`.

### `folder-files/purged-edit-count`

When a pull preserves a purged item's changed file, a device MUST count that file as `kept`.

**Tests:** `device/folders-identity.test.ts › keeps a purged item's file the person changed since the folder wrote it, and says so`.

### `folder-files/purged-removal-report`

When `folders pull` or `folders watch` reports removed files, the CLI MUST distinguish files removed because their items were purged from files removed because their items were trashed or left by state.

**Tests:** `device/folders-identity.test.ts › says in words that a purged item's file was removed`, `device/folders-identity.test.ts › says while watching that a purged item's file was removed`.

## Paths, links and files

### `folder-files/placement-root-relative`

When a device reads a folder placement path, a device MUST resolve the path from the directory's root after discarding leading separators, empty components and `.` components.

**Tests:** `device/folders-placement.test.ts › reads a placement path with a leading separator from the folder's root`.

### `folder-files/parent-component-refused`

When a folder placement contains a `..` component, a device MUST report the item as `outside` even when the path would return inside the directory.

**Tests:** `device/folders-contract-b.test.ts › refuses every parent component in a placement even when it climbs back inside`.

### `folder-files/parent-component-refused-file-unwritten`

When a folder placement contains a `..` component, a device MUST NOT write the item’s file even when the path would return inside the directory.

**Tests:** `device/folders-contract-b.test.ts › refuses every parent component in a placement even when it climbs back inside`.

### `folder-files/symlink-write-refused`

When a folder placement traverses a symbolic link, a device MUST report the item as `outside`.

**Tests:** `device/folders.test.ts › refuses to write a file outside the folder`.

### `folder-files/symlink-write-refused-target-preserved`

When a folder placement traverses a symbolic link, a device MUST NOT write through the link.

**Tests:** `device/folders.test.ts › refuses to write a file outside the folder`.

### `folder-files/symlink-scan-excluded`

When a folder scan encounters a symbolic link to a file or directory, a device MUST NOT admit that link.

**Tests:** `device/folders-contract-b.test.ts › does not scan a symlinked file or directory even when included`.

### `folder-files/symlink-not-traversed`

When a folder scan encounters a symbolic link to a file or directory, a device MUST NOT traverse the link’s target.

**Tests:** `device/folders-contract-b.test.ts › does not scan a symlinked file or directory even when included`.

### `folder-files/body-link-removal`

When a folder document removes a body link it previously carried and no frontmatter reference still names that item, a device MUST queue deletion of the corresponding `references` edge.

**Tests:** `device/folders.test.ts › takes the edge with a link the body no longer names`.

### `folder-files/unseen-reference-kept`

When a folder document is scanned before a `references` edge has ever appeared in its file, a device MUST NOT delete that edge because the file does not name it.

**Tests:** `device/folders.test.ts › keeps an edge the file never carried, whoever made it`.

### `folder-files/other-edge-kind-kept`

When a folder document removes a body link, a device MUST NOT delete an edge of a kind other than `references` merely because it connects the same items.

**Tests:** `device/folders.test.ts › keeps an edge of a kind it could not have made`.

### `folder-files/unresolved-removals-held`

While a folder document contains an unresolved body link, a device MUST defer every `references` edge removal from that document.

**Tests:** `device/folders.test.ts › removes no edge at all when a link in the body names nothing`, `device/folders-frontmatter.test.ts › reports missing body links and preserves removals until all links resolve`.

### `folder-files/deferred-removals-retried`

When every remaining body link in a folder document resolves after reference removals were deferred, a device MUST queue the deferred removals.

**Tests:** `device/folders.test.ts › removes no edge at all when a link in the body names nothing`, `device/folders.test.ts › remembers a link it stood down over, so a later removal still lands`, `device/folders-frontmatter.test.ts › reports missing body links and preserves removals until all links resolve`.

### `folder-files/body-reference-not-repeated`

When a folder pull renders a `references` edge already represented by a body link, a device MUST NOT repeat that reference in frontmatter.

**Tests:** `device/folders.test.ts › takes the edge with a link the body no longer names`.

### `folder-files/unowned-path-preserved`

When a folder pull encounters a file at an item’s placement whose bytes it cannot adopt as that unbound item’s rendered bytes, a device MUST leave the file untouched.

**Tests:** `device/folders.test.ts › does not write over a file it never wrote`.

### `folder-files/unowned-path-preserved-unwritten-count`

When a folder pull encounters a file at an item’s placement whose bytes it cannot adopt as that unbound item’s rendered bytes, a device MUST report the item as `unwritten`.

**Tests:** `device/folders.test.ts › does not write over a file it never wrote`.

### `folder-files/rendered-file-adopted`

When an unbound folder item’s placement already holds exactly its rendered bytes, a device MUST bind the existing file to that item.

**Tests:** `device/folders.test.ts › takes back a file of its own the mapping had lost`, `device/folders-placement.test.ts › takes back the files it holds by placement and bytes when it is added again over them`, `device/folders-placement.test.ts › takes back an empty text file rendered from a missing body`, `device/folders-one-mac-moves.test.ts › adopts the item's own bytes at its path, and holds a previous file's delete for the person, while another folder keeps its file ($mode, previous file $previous)`, `device/folders-readded-live.test.ts › overwrites no item and removes no tag, keeps each text the instance lacks as a conflicted copy, and adopts each file the instance holds the same`.

### `folder-files/rendered-file-adopted-bytes-unchanged`

When an unbound folder item’s placement already holds exactly its rendered bytes, a device MUST NOT rewrite the existing file.

**Tests:** `device/folders.test.ts › takes back a file of its own the mapping had lost`, `device/folders-placement.test.ts › takes back the files it holds by placement and bytes when it is added again over them`, `device/folders-placement.test.ts › takes back an empty text file rendered from a missing body`.

### `folder-files/adopted-file-previous-journal-kept`

When a device binds an existing file to an unbound item under `folder-files/rendered-file-adopted` at a path where another item's file was journaled as deleted, a device MUST keep the other item's deletion journal entry.

**Reason:** the bytes at the path are the arriving item's, so the other item's file is still gone.

**Tests:** `device/folders-one-mac-moves.test.ts › adopts the item's own bytes at its path, and holds a previous file's delete for the person, while another folder keeps its file ($mode, previous file $previous)`.

### `folder-files/unowned-file-admitted`

When a folder scan encounters an unbound file whose bytes differ from the item that wanted its path, a device MUST admit the file as a new item.

**Tests:** `device/folders.test.ts › does not write over a file it never wrote`.

### `folder-files/same-scan-link-resolution`

When files arriving in the same folder scan name one another in links or frontmatter edge lines, a device MUST resolve those names against all files admitted by that scan.

**Tests:** `device/folders.test.ts › makes an edge between two files that arrive together`.

### `folder-files/new-search-member`

When an item starts matching a folder’s query through a tag, property, state, edge or `beneath` change received by the copy, a device MUST write its file at the next pull.

**Tests:** `device/folders.test.ts › adds an item that starts to match`.

### `folder-files/departed-file-removed`

When an item is trashed or leaves the states held by a folder's query, its file is not held by a document that embeds it or that it is attached to (`folder-documents/embed-held`), its path remains admitted, its bytes remain those the device wrote, or those it found before it first wrote the file that are exactly what it would write for the item at the version line and state the file shows and whose frontmatter holds no comment and no empty property the item does not hold, it is not kept by `folder-files/departed-unsent-edit-kept` or `folder-files/reread-departed-file-kept`, and no large-removal pause applies (`folder-guards/pull-removal-paused`), a device MUST remove that file at the next pull where the filesystem permits removal, except a file kept under `folder-files/new-file-outside-state-kept`.

**Reason:** A folder added over files an earlier copy wrote binds them without writing them, at the version line and state they were written at, which differ from the item's once the item changes in something no file shows or leaves the folder by its state. A render over a file keeps the file's comments, empty properties and formatting, so a found file can match a render and still hold something the person added. A comment or an empty property is something the item does not hold, so a file with one is kept. Formatting alone, such as quoting, key order or spacing, is not told apart from the earlier copy's own: it can be lost when such a file is removed, while its values go to the bin with the item. A change to a file the device wrote is the person's, even a reformatting that a render would keep.

**Tests:** `device/folders-identity.test.ts › removes a trashed item's file and brings it back on restore`, `device/folders-identity.test.ts › removes the file of an item that leaves by state`, `device/folders-identity.test.ts › removes the file of an item put in the bin that it found as its item renders, and brings it back on restore`, `device/folders-identity.test.ts › removes the file of an item put in the bin that it found as its item renders at an older version line, and brings it back on restore`, `device/folders-identity.test.ts › keeps the file of an item put in the bin that it found as its item renders with a comment the person added`, `device/folders-identity.test.ts › keeps the file of an item put in the bin that it found as its item renders with an empty property the person added`.

### `folder-files/departed-binding-released`

When a folder pull removes a departed item’s file, a device MUST release the file’s binding.

**Tests:** `device/folders-identity.test.ts › removes a trashed item's file and brings it back on restore`, `device/folders-identity.test.ts › removes the file of an item that leaves by state`.

### `folder-files/departed-item-not-deleted`

When a folder pull removes a departed item’s file, a device MUST NOT queue deletion of the item.

**Tests:** `device/folders-identity.test.ts › removes a trashed item's file and brings it back on restore`, `device/folders-identity.test.ts › removes the file of an item that leaves by state`.

### `folder-files/restored-file-written`

When an item that was in the bin is in a folder’s query again, a device MUST write its file at the next pull, at the path its `in-folder` edge names, except as `folder-files/placement-collision-number` and `folder-files/placement-outside-no-write` say.

**Reason:** the file goes back to the subdirectory it was in, under the name it had, on every directory of the folder.

**Tests:** `device/folders-restored-live.test.ts › writes the file of a restored item at its earlier path on each directory`, `› writes a file the person deleted at its earlier path once its item is restored`, `› writes the file of an item restored and then archived at its earlier path once the folder holds it again`, `device/folders-identity.test.ts › removes a trashed item's file and brings it back on restore`, `device/folders-identity.test.ts › removes the file of an item put in the bin that it found as its item renders, and brings it back on restore`, `device/folders-identity.test.ts › removes the file of an item put in the bin that it found as its item renders at an older version line, and brings it back on restore`.

### `folder-files/missing-departure-not-pulled`

When a departed folder item’s file is already missing from disk, a device MUST leave its deletion for the scan rather than count it as removed by the pull.

**Tests:** `device/folders-identity.test.ts › sends a person's journaled delete of an item that leaves by state, and none for one trashed elsewhere`.

### `folder-files/returned-file-journal-cleared`

When a folder pull removes a departed item’s file that returned after its deletion was journaled, a device MUST clear that journal entry.

**Tests:** `device/folders-identity.test.ts › takes away a file put back after its delete was journaled, once its item leaves by state, and sends no delete`.

### `folder-files/returned-item-not-deleted`

When a folder pull removes a departed item’s file that returned after its deletion was journaled, a device MUST NOT queue deletion of the item.

**Tests:** `device/folders-identity.test.ts › takes away a file put back after its delete was journaled, once its item leaves by state, and sends no delete`.

### `folder-files/departed-edited-file-kept`

When a departed folder item’s file contains bytes changed since the folder wrote it, a device MUST preserve the file.

**Tests:** `device/folders-identity.test.ts › keeps a file the person changed after its item left, and says so`, `device/folders-identity.test.ts › keeps a file the folder never wrote whose create was refused, inside one push`.

### `folder-files/departed-edited-file-kept-kept-count`

When a departed folder item’s file contains bytes changed since the folder wrote it, a device MUST count the file as `kept`.

**Tests:** `device/folders-identity.test.ts › keeps a file the person changed after its item left, and says so`, `device/folders-identity.test.ts › keeps a file the folder never wrote whose create was refused, inside one push`.

### `folder-files/departed-unsent-edit-kept`

While an edit, a tag, a state or an edge read from a departed folder item's file waits to be sent, is set aside, or was refused and not discarded (`folder-files/refusal-discarded`), a device MUST preserve the file.

**Reason:** a pull that writes a change made elsewhere writes the unsent one with it, so the file can hold the bytes the device wrote and still be the only place with something the server never took. A refused edit or edge can be discarded for as long as it is refused. A refused tag or state leaves the queue as the folder's next drain begins (`folder-sync/clears-recorded-answers`), which discards nothing: from then on no discard can name it, and the file stays until the person changes or deletes it.

**Tests:** `device/folders-identity.test.ts › keeps the file of an item put in the bin while the edit a pull wrote back into it is unsent or refused, until the edit is discarded`.

### `folder-files/departed-unsent-edit-kept-count`

While an edit, a tag, a state or an edge read from a departed folder item's file waits to be sent, is set aside, or was refused and not discarded (`folder-files/refusal-discarded`), a device MUST count the file as `kept`.

**Tests:** `device/folders-identity.test.ts › keeps the file of an item put in the bin while the edit a pull wrote back into it is unsent or refused, until the edit is discarded`.

### `folder-files/refusal-discarded`

When a caller discards a refused edit, tag, state or edge read from a folder's file, or the refused upload of a file item's new bytes (`queue-and-verdicts/discard-refused`), a device MUST stop flagging the file `refused` for that write, other than a file larger than the server takes (`folder-guards/over-limit-held`).

**Reason:** the discard lets go of what the file holds and the server refused, so the next pull treats the file as one with nothing unsent: it writes the item over the file, or removes the file where the item has left the folder. A write that leaves the queue any other way ends no flag, because nobody let go of it. A file that is too large is flagged for what it holds now, not for one write.

**Tests:** `device/folders-identity.test.ts › lets go of a refused %s once its write is discarded, and writes the item over the file`, `device/folders-refused-bytes-live.test.ts › keeps the bytes a person saved where the server refuses $refused, until the file is $settled`.

### `folder-files/reread-file-not-overwritten`

When a pull would write over or move a Markdown file whose bytes are the ones the folder recorded, and the device reads in those bytes a body other than the one it recorded or frontmatter it cannot read, a device MUST leave the file as it is.

**Reason:** a device records what a file says beside its bytes. Where a later build reads the same bytes in another way (`folder-documents/frontmatter-closing-space`), the file holds text its item lacks, and an unchanged file is otherwise the folder's to write over.

**Tests:** `device/folders-frontmatter.test.ts › sends the text an earlier build read past before a pull writes over the file, and keeps the file once its item is in the bin`.

### `folder-files/reread-file-sent`

When a scan reads a file that a pull left under `folder-files/reread-file-not-overwritten` and that it can read as a document, a device MUST send the file as an edit of its item.

**Tests:** `device/folders-frontmatter.test.ts › sends the text an earlier build read past before a pull writes over the file, and keeps the file once its item is in the bin`.

### `folder-files/reread-departed-file-kept`

When a pull would remove a departed item's Markdown file whose bytes are the ones the folder recorded, and the device reads in those bytes a body other than the one it recorded or frontmatter it cannot read, a device MUST preserve the file.

**Tests:** `device/folders-frontmatter.test.ts › sends the text an earlier build read past before a pull writes over the file, and keeps the file once its item is in the bin`.

### `folder-files/departed-unreadable-file`

When a folder pull cannot read a departed item’s file to verify its bytes, a device MUST preserve the file.

**Tests:** `device/folders-identity.test.ts › holds the file of an item that leaves by state where it cannot be read, and does not call it kept`.

### `folder-files/departed-unreadable-file-unwritten-count`

When a folder pull cannot read a departed item’s file to verify its bytes, a device MUST count the item as `unwritten` rather than `kept`.

**Tests:** `device/folders-identity.test.ts › holds the file of an item that leaves by state where it cannot be read, and does not call it kept`.

### `folder-files/unmatched-file-kept`

When an item leaves a folder’s query for a reason other than its state or purge, a device MUST retain the bound file.

**Tests:** `device/folders-identity.test.ts › keeps a file whose item no longer matches, flagged`, `device/folders-identity.test.ts › keeps the file of an item a narrowed query leaves out, flagged, and sends its edits to it`, `device/folders-identity.test.ts › keeps the file of an item retyped out of its query elsewhere, flagged, and sends its edits to it`.

### `folder-files/unmatched-same-folder-kept`

When an item leaves a folder's query for a reason other than its state or purge and another registered directory that follows the same `system.folder` holds a file of the item, a device MUST retain the bound file.

**Reason:** Directories that follow the same folder can read a query change at different times.

**Tests:** `device/folders-one-mac-moves.test.ts › keeps a file as unmatched in both directories of one folder when its query narrows`, `› keeps a file as unmatched when its query narrows while the other directory of the folder cannot be read, and once it can`.

### `folder-files/new-file-outside-state-kept`

When a device creates an item from a new file of a folder, whether a document or a file's bytes, the state of the item at creation (the file's `state` line, or active where it has none) is not one of the states held by the folder's query, and no pull has since found the item in a state the query holds with no write to the item waiting to be sent (a queued write the server has not answered, or one that is blocked or dead, but not a refused one), a device MUST retain the file at every pull, whether its bytes are those the device wrote or not, unless the item is trashed or purged.

**Reason:** The item never entered the folder, so it did not leave it. After the create, the server can answer the create before the state change that follows it, which shows the item active for a moment. An item that leaves the query's states after being found in them is an existing member and still leaves with its file. The record ends at the first pull that finds the item in a held state with nothing waiting to be sent, whether the person edited the `state` line, another device changed the state, or the query changed to hold it, and when the item is unbound, trashed or purged. A copy that does not hold the item, as while a replaced store fills again, ends nothing, since it cannot say where the item stands. A rename of the file, or another device following the folder, changes nothing: the record belongs to the item, and a device that never wrote the file has nothing to remove.

**Tests:** `device/folders-identity.test.ts › keeps a new file whose state the query does not hold, and counts it unmatched`, `device/folders-identity.test.ts › keeps the file made for a file item outside the query's states`.

### `folder-files/new-file-outside-state-unmatched`

When a device retains a file under `folder-files/new-file-outside-state-kept`, a device MUST count the file as `unmatched` at each pull.

**Tests:** `device/folders-identity.test.ts › keeps a new file whose state the query does not hold, and counts it unmatched`, `device/folders-identity.test.ts › keeps the file made for a file item outside the query's states`.

### `folder-files/new-file-outside-state-not-rewritten`

When a device retains a file under `folder-files/new-file-outside-state-kept`, a device MUST NOT rewrite the file's bytes while the item is outside the query's states or has a write waiting to be sent.

**Reason:** The server answers a create before the state change that follows it, so the copy can show the item active for a moment. Rewriting then would drop the file's `state` line, and a later edit of the file would read as a move back to active.

**Tests:** `device/folders-identity.test.ts › keeps a new file whose state the query does not hold, and counts it unmatched`, `device/folders-identity.test.ts › keeps a new file whose item waits to be told its state, as the person wrote it, and does not rewrite it`.

### `folder-files/new-file-outside-state-removable`

When removal of unmatched files names a file retained under `folder-files/new-file-outside-state-kept`, a device MUST remove it as it removes any unmatched file, while its bytes are those the device last read or wrote and no write to its item waits, and end the record of the item.

**Reason:** The bytes of such a file are the person's, which the device never wrote, so the bytes it last read stand for what it wrote. The item keeps them.

**Tests:** `device/folders-unmatched.test.ts › takes away a new file whose item the query's states do not hold, as it takes any, and ends its record`.

### `folder-files/unmatched-file-kept-unmatched-count`

When an item leaves a folder’s query for a reason other than its state or purge, a device MUST count the file as `unmatched`.

**Tests:** `device/folders-identity.test.ts › keeps a file whose item no longer matches, flagged`, `device/folders-identity.test.ts › keeps the file of an item a narrowed query leaves out, flagged, and sends its edits to it`, `device/folders-identity.test.ts › keeps the file of an item retyped out of its query elsewhere, flagged, and sends its edits to it`.

### `folder-files/unmatched-file-edits`

When a bound file’s item no longer matches the query, a device MUST continue sending edits to that item.

**Tests:** `device/folders-identity.test.ts › keeps a file whose item no longer matches, flagged`, `device/folders-identity.test.ts › keeps the file of an item a narrowed query leaves out, flagged, and sends its edits to it`, `device/folders-identity.test.ts › keeps the file of an item retyped out of its query elsewhere, flagged, and sends its edits to it`.

### `folder-files/unmatched-file-updated`

When a bound unmatched folder item changes, a device MUST keep its existing file current under the same preservation rules as a query member’s file.

**Tests:** `device/folders-identity.test.ts › keeps an unmatched file current, so its second edit keeps another device's change`.

### `folder-files/replaced-binding-unpinned`

When another item takes a bound file’s path, a device MUST release the old item’s binding pin unless another file or edge still requires it.

**Tests:** `device/folders-identity.test.ts › lets go of the pin of an item whose file's path another item takes`.

### `folder-files/embedded-archive-kept`

When an embedded or attached file item becomes archived outside the folder’s query, a device MUST keep its file while a document in the folder still embeds it or it is still attached to one.

**Tests:** `device/folders-frontmatter.test.ts › sends an embedded file with its file`, `device/folders-frontmatter.test.ts › keeps an embedded file archived elsewhere where its query holds active items only`, `› is kept archived elsewhere while its document is held, where the query holds active items only`.

### `folder-files/binary-created`

When a nonempty non-document file is admitted by a folder’s query or an embed, a device MUST create a file item typed from its MIME type, or `core.file` where the held catalog holds no type for it, whose create waits for the bytes’ upload.

**Tests:** `device/folders-placement.test.ts › pushes a file that is not a document as a file item, its bytes uploaded first`, `device/folders-frontmatter.test.ts › sends an embedded file with its file`.

### `folder-files/binary-webpage`

When a nonempty file at an `.html`, `.htm` or `.xhtml` name, in any letter case, is admitted by a folder's query or an embed and the held catalog holds `core.file.webpage`, a device MUST create a file item of type `core.file.webpage`.

**Reason:** an agent that writes a page into a folder Marfa follows expects the page kept as a page, with no step of its own to type it.

**Tests:** `device/folders-placement.test.ts › pushes a file that is not a document as a file item, its bytes uploaded first`.

### `folder-files/binary-edited`

When the bytes of a bound file item change in a folder, a device MUST queue an upload followed by an item update naming the new bytes regardless of the file’s extension.

**Tests:** `device/folders-placement.test.ts › pushes a file that is not a document as a file item, its bytes uploaded first`, `device/folders-placement.test.ts › sends an edited file item named like a document as bytes`.

### `folder-files/binary-title-named`

When a bound file item's file is renamed from the name `folder-documents/file-extension-added` made from its title, a device MUST send the new name, with the extension only where the person typed one, as the item's title.

**Tests:** `device/folders-placement.test.ts › sends a renamed file item's new name as its title, with the extension only where the person typed one`.

### `folder-files/binary-title-preserved`

When a bound file item is renamed and its title differs from its old file name, and from the name `folder-documents/file-extension-added` makes from its title, a device MUST retain the item’s title.

**Tests:** `device/folders-placement.test.ts › keeps a title somebody set when the file moves`.

### `folder-files/blob-file-written`

When a folder pull can obtain a file item’s bytes, a device MUST write those bytes as the file.

**Tests:** `device/folders-placement.test.ts › writes a file item's bytes as its file, and reports them absent where it cannot fetch them`.

### `folder-files/blob-absent`

When a folder pull cannot obtain a file item’s bytes for an environmental or local read failure, a device MUST report the item as `absent`.

**Tests:** `device/folders-placement.test.ts › writes a file item's bytes as its file, and reports them absent where it cannot fetch them`, `device/folders-placement.test.ts › counts absent the bytes a failing server, a rate limit or an unreadable held copy cannot give`.

### `folder-files/blob-absent-no-placeholder`

When a folder pull cannot obtain a file item’s bytes for an environmental or local read failure, a device MUST NOT write a placeholder file.

**Tests:** `device/folders-placement.test.ts › writes a file item's bytes as its file, and reports them absent where it cannot fetch them`, `device/folders-placement.test.ts › counts absent the bytes a failing server, a rate limit or an unreadable held copy cannot give`.

### `folder-files/blob-retry`

When a later folder pull can obtain bytes previously reported as absent, a device MUST retry writing the file.

**Tests:** `device/folders-placement.test.ts › writes a file item's bytes as its file, and reports them absent where it cannot fetch them`, `device/folders-placement.test.ts › keeps the file of an item whose new bytes cannot be had`, `device/folders-placement.test.ts › counts absent the bytes a failing server, a rate limit or an unreadable held copy cannot give`.

### `folder-files/old-blob-file-kept`

When a folder pull cannot obtain a file item’s changed bytes, a device MUST preserve the previous file’s bytes.

**Tests:** `device/folders-placement.test.ts › keeps the file of an item whose new bytes cannot be had`.

### `folder-files/blob-credential-refused`

When the server refuses the credential while a folder pull fetches file bytes, a device MUST fail the pull rather than count each file as absent.

**Tests:** `device/folders-placement.test.ts › ends a pull whose credential is refused, rather than counting each file absent`.

### `folder-files/blob-cache-released`

When a file holds its item’s bytes and no pending upload needs them, a device MUST release any duplicate copy of those bytes kept beside the working copy.

**Tests:** `device/folders-placement.test.ts › keeps no copy beside the store of bytes its file holds, and fetches them again when asked`.

### `folder-files/nonfile-blob-document`

When an item outside the file types carries `blob_ref`, a device MUST render it as a document rather than writing the referenced blob as its file.

**Tests:** `device/folders-placement.test.ts › writes an item carrying a blob_ref outside the file types as a document`.

### `folder-files/lost-item-file-kept`

When a file’s create is refused and the copy loses the item, a device MUST preserve the person’s file.

**Tests:** `device/folders-identity.test.ts › keeps a file the folder never wrote whose create was refused, inside one push`.

### `folder-files/lost-item-edit-retried`

When the person changes or moves a file whose item the copy no longer holds and whose binding has no refused state change, a device MUST queue the file as a new item under a new device-minted ID.

**Tests:** `device/folders-identity.test.ts › queues a file whose item the copy lost again once it changes, and says so`, `device/folders-identity.test.ts › queues a file whose item the copy lost again once it moves`.

### `folder-files/lost-item-unchanged-held`

While a file whose item the copy no longer holds stays unchanged at its path and its binding has no refused state change, a device MUST report the file as lost.

**Tests:** `device/folders-identity.test.ts › queues a file whose item the copy lost again once it changes, and says so`, `device/folders-identity.test.ts › keeps a file the folder never wrote whose create was refused, inside one push`, `device/folders.test.ts › pulls again after a rebuild at the drain after the pull, writing what the new reach holds and keeping a file it no longer reads`.

### `folder-files/lost-create-not-repeated`

While a file whose item the copy no longer holds stays unchanged at its path, a device MUST NOT queue another create.

**Tests:** `device/folders-identity.test.ts › queues a file whose item the copy lost again once it changes, and says so`, `device/folders-identity.test.ts › keeps a file the folder never wrote whose create was refused, inside one push`.

### `folder-files/lost-item-binding-ownership`

When a live file has taken a lost file’s former path, a device MUST preserve the live file’s binding.

**Tests:** `device/folders-identity.test.ts › keeps a live file's binding when it takes a lost file's old name`, `device/folders-identity.test.ts › keeps a live file's binding when it takes a lost file's old name, across a push`.

### `folder-files/lost-file-requeued`

When a live file has taken a lost file’s former path, a device MUST requeue the lost file as a new item.

**Tests:** `device/folders-identity.test.ts › keeps a live file's binding when it takes a lost file's old name`, `device/folders-identity.test.ts › keeps a live file's binding when it takes a lost file's old name, across a push`.

### `folder-files/lost-item-watch-notice`

While a file stays bound to an item the copy no longer holds, the CLI MUST say its lost-item watch notice only once.

**Tests:** `device/folders-identity.test.ts › says in words when a file is bound to an item that is gone, once while watching`.

### `folder-files/own-conflict-file-kept`

When a folder save conflicts with the same device’s earlier save, a device MUST preserve the file’s newer bytes rather than overwrite them with the item’s earlier value.

**Tests:** `device/folders-placement.test.ts › keeps a file whose newest save conflicted with its own earlier one, and sends it again`.

### `folder-files/own-conflict-retried`

When a file’s newer save was set aside against the same device’s earlier save, a device MUST submit the retained bytes at the next scan as an edit based on the item’s current version.

**Tests:** `device/folders-placement.test.ts › keeps a file whose newest save conflicted with its own earlier one, and sends it again`.

## Directory roots, linked paths and directory capability

### `folder-files/admitted-directory-capability`

When a directory is admitted, a device MUST retain that opened directory as the authority for traversal, reads, writes, publication, storage, and cleanup until the operation ends.

**Reason:** A pathname can name a replacement directory after admission.

**Tests:** `device/folders-contract-a.test.ts › ignores a replacement installed at %s`, `device/folders-contract-a.test.ts › leaves replacement state untouched when the root changes before its store opens`, `device/folders-contract-a.test.ts › ignores replacement settings installed immediately before their read`, `device/folders-contract-a.test.ts › leaves every replacement byte intact at %s`.

### `folder-files/directory-components-no-follow`

When opening a directory or any directory below it, a device MUST refuse a symbolic link at the directory's own entry, in every path component below it, and in every path component that a later `..` climbs back out of.

**Tests:** `device/folders-one-mac-held.test.ts › admits parent components without skipping a preceding symlink`, `device/folders-one-mac-held.test.ts › refuses a folder reached through a symlink and preserves its registry identity`, `device/folders-contract-b.test.ts › does not scan a symlinked file or directory even when included`, `cli/folder.test.ts › adds a folder named through a linked directory where it resolves, and follows no link inside it`, `cli/folder.test.ts › refuses a folder named through a link that a later parent component climbs back out of`.

### `folder-files/root-linked-ancestor-resolved`

When a directory is added through a path in which every symbolic link is a directory above the directory that no later `..` climbs back out of, and every directory that a `..` climbs back out of exists, a device MUST admit the directory at the path with those links resolved.

**Reason:** The directories above a directory are outside it and belong to the person, and the operating system links some of them, such as `/var` and `/tmp` on macOS.

**Tests:** `cli/folder.test.ts › adds a folder named through a linked directory where it resolves, and follows no link inside it`.

### `folder-files/linked-path-reaches-folder`

When a command other than an add or a removal names an existing directory by a path that the machine’s folder registry does not list, in which every symbolic link is a directory above the directory that no later `..` climbs back out of, every directory that a `..` climbs back out of exists, and no listed directory's path reaches the same directory only through a symbolic link, a device MUST work the directory at the path with those links resolved.

**Tests:** `cli/folder.test.ts › adds a folder named through a linked directory where it resolves, and follows no link inside it`.

### `folder-files/ambiguous-path-refused`

If a command other than an add or a removal names a directory by a path that the machine’s folder registry does not list, and a listed directory's path reaches the same directory only through a symbolic link, then a device MUST refuse the path with `invalid`.

**Reason:** The path could mean the directory at that directory or the listed directory whose directory the link replaced.

**Tests:** `cli/folder.test.ts › refuses every other spelling of a listed folder whose directory became a link, and removes nothing it leads to`.

### `folder-files/listed-link-refused`

If a symbolic link now stands in the path at which the machine’s folder registry lists a directory, then a device MUST refuse every command other than an add or a removal that names the directory by that path with `invalid`.

**Tests:** `cli/folder.test.ts › refuses every other spelling of a listed folder whose directory became a link, and removes nothing it leads to`.

### `folder-files/listed-link-refusal-names-other`

If a device refuses a path because a symbolic link now stands in the path at which the machine’s folder registry lists a directory, and that listed path now leads to another listed directory, then a device MUST name the other directory's listed path in the refusal's message.

**Reason:** The person can then tell that the directory the link leads to holds another directory, not the one the path names.

**Tests:** `cli/folder.test.ts › refuses every other spelling of a listed folder whose directory became a link, and removes nothing it leads to`, `cli/folder.test.ts › names the listed folder a link has replaced, and the other folder it leads to, when refusing its path`.

### `folder-files/listed-link-refusal-no-redirect`

If a device refuses a path because the path's own directory entry, or one that a later `..` climbs back out of, is a symbolic link, and a path at which the machine’s folder registry lists a directory reaches some directory only through a symbolic link, then a device MUST NOT give that directory, or a directory inside it, in the refusal's message as the one to name instead.

**Reason:** Where a link has replaced the listed directory's directory or a directory above it, the listed path, and any link or chain of links the person made to it or to a directory inside it, can lead to another directory's directory. A person following the advice would then work on that directory, such as by removing its state.

**Tests:** `cli/folder.test.ts › names the listed folder a link has replaced, and the other folder it leads to, when refusing its path`, `cli/folder.test.ts › never offers the directory a relinked listing now leads to when refusing a link to that listing`, `cli/folder.test.ts › never offers a folder inside the directory a relinked listing now leads to when refusing a link into that listing`.

### `folder-files/root-link-refused-invalid`

If a directory is named through a path with a symbolic link at the directory's own entry, in a path component below it, or in a path component that a later `..` climbs back out of, other than to remove the directory by the path at which the machine’s folder registry lists it, then a device MUST refuse the path with `invalid`.

**Tests:** `cli/folder.test.ts › adds a folder named through a linked directory where it resolves, and follows no link inside it`, `cli/folder.test.ts › refuses a folder named through a link that a later parent component climbs back out of`.

### `folder-files/root-link-refusal-named`

If a directory is named through a path with a symbolic link at the directory's own entry, in a path component below it, or in a path component that a later `..` climbs back out of, other than to remove the directory by the path at which the machine’s folder registry lists it, and no earlier `..` climbs back out of a directory that does not exist, then a device MUST name the first such link in the refusal's message.

**Tests:** `cli/folder.test.ts › adds a folder named through a linked directory where it resolves, and follows no link inside it`, `cli/folder.test.ts › refuses a folder named through a link that a later parent component climbs back out of`.

### `folder-files/root-missing-climb-refused`

If a directory is named through a path in which a `..` climbs back out of a directory that does not exist, then a device MUST refuse the path with `invalid`.

**Reason:** Such a path cannot be checked without creating the directory it climbs out of.

**Tests:** `cli/folder.test.ts › refuses a path that climbs out of a directory that does not exist, and makes nothing`.

### `folder-files/root-missing-climb-creates-nothing`

If a directory is named through a path in which a `..` climbs back out of a directory that does not exist, then a device MUST NOT create any directory on that path.

**Tests:** `cli/folder.test.ts › refuses a path that climbs out of a directory that does not exist, and makes nothing`.

### `folder-files/replacement-root-no-deletion`

While the admitted root or its state directory is absent or replaced, a device MUST suppress missing-file and deletion conclusions.

**Tests:** `device/folders-contract-a.test.ts › ignores a replacement installed at %s`, `device/folders-contract-a.test.ts › reports root_gone and ignores a replacement directory while watching`.

### `folder-files/cleanup-retains-empty-directories`

When a folder's removal deletes its administrative state, a device MUST clear the state's files through retained directories without removing the directory entries themselves.

**Reason:** Checking a child's identity and then removing its pathname cannot atomically exclude a replacement child. Empty administrative directories retain no folder state.

**Tests:** `device/folders-contract-a.test.ts › leaves every replacement byte intact at %s`, `device/folders.test.ts › is canceled by removing the folder, which leaves its files`.

### `folder-files/empty-state-not-nested-folder`

When a directory contains an empty `.marfa` directory without `core.sqlite`, a device MUST admit its eligible contents as ordinary directory contents.

**Tests:** `device/folders-contract-a.test.ts › admits contents beside empty administrative directories`.

### `folder-files/root-birth-identity-required`

When a directory's root has no usable nonzero birth timestamp, a device MUST refuse admission before creating administrative state.

**Reason:** Reopening an entry by device and inode alone cannot exclude inode reuse after the original descriptor closes.

**Tests:** `device/folders-contract-a.test.ts › refuses a root with %s birth identity before creating administrative state`.

## Executable files, permissions and quarantine

### `folder-files/executable-created`

When a directory admits a file item on a volume preserving executable permissions, a device MUST set `executable: true` if its owner can execute it and omit the property otherwise.

**Tests:** `device/folders.test.ts › keeps a file's executable permission`, `compliance/types.test.ts › declares executable on core.file, which every file type inherits`.

### `folder-files/executable-updated`

When a bound file’s executable permission changes on a volume preserving permissions, other than while the file holds a refused edit (`folder-documents/refused-edit-kept`), a device MUST queue an update carrying the new `executable` value even if the file’s bytes do not change.

**Reason:** the next save of a file with a refused edit carries its permission too, and the next scan sends it once the refusal is discarded.

**Tests:** `device/folders.test.ts › keeps a file's executable permission`, `device/folders-refused-bytes-live.test.ts › keeps the bytes a person saved where the server refuses $refused, until the file is $settled`.

### `folder-files/executable-pulled`

Where a device has established that the volume preserves executable permissions and the filesystem permits the change, when a folder pull writes a file item or updates an unchanged scanned file's permission, a device MUST apply the item's executable value by adding execute bits wherever read bits are set or clearing all execute bits after any quarantine marking required by `folder-files/quarantine-download` or `folder-files/quarantine-in-place` succeeds.

**Tests:** `device/folders.test.ts › gives a pulled file the permission its item holds`, `device/folders-contract-b.test.ts › applies execute bits only where each read bit is set`.

### `folder-files/executable-owner-edit-kept`

When a bound file’s executable permission changes after the directory scan read it, a device MUST preserve the person’s permission through a pull for the next scan to send.

**Tests:** `device/folders.test.ts › gives a pulled file the permission its item holds`.

### `folder-files/permission-probe-failed`

Where a volume does not preserve executable permissions or the directory cannot establish that it does, a device MUST leave executable permissions unchanged on the item.

**Tests:** `device/folders-contract-b.test.ts › leaves executable permissions alone when its permission probe fails`, `device/folders-contract-b.test.ts › leaves file and item executable values alone on an exFAT volume`.

### `folder-files/permission-probe-failed-file-preserved`

Where a volume does not preserve executable permissions or the directory cannot establish that it does, a device MUST leave executable permissions unchanged on the file.

**Tests:** `device/folders-contract-b.test.ts › leaves executable permissions alone when its permission probe fails`, `device/folders-contract-b.test.ts › leaves file and item executable values alone on an exFAT volume`.

### `folder-files/permission-write-refused`

When the filesystem refuses a folder pull’s executable-permission change, a device MUST leave the file’s permissions as they are.

**Tests:** `device/folders-contract-b.test.ts › keeps a file's permissions when a permission change is refused and continues pulling`.

### `folder-files/permission-write-refused-pull-continues`

When the filesystem refuses a folder pull’s executable-permission change, a device MUST continue pulling other files.

**Tests:** `device/folders-contract-b.test.ts › keeps a file's permissions when a permission change is refused and continues pulling`.

### `folder-files/quarantine-in-place`

Where a device runs on macOS, when a folder pull makes an existing file runnable, a device MUST apply quarantine before enabling execution.

**Tests:** `device/folders-identity.test.ts › gives each file a pull writes from the server's bytes the quarantine mark on macOS`.

### `folder-files/quarantine-failure-new-file`

Where a device runs on macOS, when quarantine marking fails for downloaded file bytes, a device MUST refuse to publish the file.

**Tests:** `device/folders-contract-b.test.ts › refuses a new downloaded file when quarantine marking fails and retries it`.

### `folder-files/quarantine-failure-unwritten`

Where a device runs on macOS, when quarantine marking fails for downloaded file bytes, a device MUST count the file as `unwritten`.

**Tests:** `device/folders-contract-b.test.ts › refuses a new downloaded file when quarantine marking fails and retries it`.

### `folder-files/quarantine-failure-existing-file`

Where a device runs on macOS, when quarantine marking fails before making an existing file runnable, a device MUST retain the file’s existing permissions.

**Tests:** `device/folders-contract-b.test.ts › keeps an existing file nonexecutable when quarantine marking fails`.

### `folder-files/quarantine-download`

Where a device runs on macOS, when a folder pull writes a file item from server bytes, a device MUST apply `com.apple.quarantine` before the file lands.

**Tests:** `device/folders-identity.test.ts › gives each file a pull writes from the server's bytes the quarantine mark on macOS`.

### `folder-files/document-not-quarantined`

Where a device runs on macOS, when a folder pull renders a document, a device MUST NOT mark the document with download quarantine.

**Tests:** `device/folders-identity.test.ts › gives each file a pull writes from the server's bytes the quarantine mark on macOS`.

## Moved and missing files

### `folder-files/saved-back-binding`

When a file is saved back at a path whose binding remains after the person moved its file to another directory, a device MUST treat it as the bound item until that binding is released.

**Tests:** `device/folders-one-mac-moves.test.ts › keeps a file saved back where the person moved the item's file to another folder from as the item's while its binding lasts`.

### `folder-files/moved-file-not-trashed`

When a missing file is found in another registered directory as the same file by identity, carried ID or unambiguous bytes, a device MUST release the missing file’s binding, unless `folder-files/moved-binding-kept` keeps it.

**Tests:** `device/folders-one-mac-moves.test.ts › does not trash a file moved to another folder`, `device/folders-one-mac-gone-folders.test.ts › finds a file moved into a dot-led directory the other folder includes`, `device/folders-one-mac-held.test.ts › follows a move by copy and delete, by id and by bytes`, `device/folders-one-mac-held.test.ts › takes a file moved in by copy and delete by the bytes the folder it left bound`, `device/folders-one-mac-held.test.ts › does not trash a file moved to another folder and saved there anew`, `device/folders-one-mac-held.test.ts › does not trash an unmatched file moved by copy and delete into a folder that holds its item`, `device/folders-one-mac-held.test.ts › follows identical files moved by identity, and makes identical copies new items`, `device/folders-one-mac-held.test.ts › takes a file item at a document name moved to another folder as that item, and holds one found in no folder until the person trashes it`, `device/folders-one-mac-held.test.ts › keeps one item when a file item both folders hold moves between them and the %s folder scans first`.

### `folder-files/moved-file-not-trashed-item-preserved`

When a missing file is found in another registered directory as the same file by identity, carried ID or unambiguous bytes, a device MUST NOT trash the item.

**Tests:** `device/folders-one-mac-moves.test.ts › does not trash a file moved to another folder`, `device/folders-one-mac-gone-folders.test.ts › finds a file moved into a dot-led directory the other folder includes`, `device/folders-one-mac-held.test.ts › follows a move by copy and delete, by id and by bytes`, `device/folders-one-mac-held.test.ts › takes a file moved in by copy and delete by the bytes the folder it left bound`, `device/folders-one-mac-held.test.ts › does not trash a file moved to another folder and saved there anew`, `device/folders-one-mac-held.test.ts › does not trash an unmatched file moved by copy and delete into a folder that holds its item`, `device/folders-one-mac-held.test.ts › follows identical files moved by identity, and makes identical copies new items`, `device/folders-one-mac-held.test.ts › takes a file item at a document name moved to another folder as that item, and holds one found in no folder until the person trashes it`, `device/folders-one-mac-held.test.ts › keeps one item when a file item both folders hold moves between them and the %s folder scans first`.

### `folder-files/moved-file-count`

When a scan releases a missing file’s binding because it found the file in another registered directory, a device MUST count the file as `moved_away`.

**Tests:** `device/folders-one-mac-moves.test.ts › does not trash a file moved to another folder`, `device/folders-one-mac-held.test.ts › follows a move by copy and delete, by id and by bytes`, `device/folders-one-mac-held.test.ts › takes a file item at a document name moved to another folder as that item, and holds one found in no folder until the person trashes it`, `device/folders-one-mac-held.test.ts › keeps one item when a file item both folders hold moves between them and the %s folder scans first`.

### `folder-files/moved-carried-id-utf16`

When a file in another registered directory starts with a UTF-16 byte-order mark, or with a frontmatter fence encoded as UTF-16 and no mark, a device MUST read the file's carried ID as UTF-16 text.

**Reason:** An editor that saves a moved file again as UTF-16 changes both its identity and its bytes, so its carried ID is all that shows where it came from. Read as UTF-8, the move is taken for a deletion and the item is deleted on the server.

**Tests:** `device/folders-one-mac-gone-folders.test.ts › keeps a file moved to another folder and saved again as UTF-16`.

### `folder-files/moved-file-unique`

When a file in another registered directory has a missing file's identity, carries its note's ID or has its bytes, and another file in the other registered directories has that identity or carries that ID, a file matched by its bytes alone shares them with another file there or in this directory, one of the other registered directories has a directory the device cannot list, another file there that the device cannot read could carry that ID or, for a file matched by its bytes alone, have those bytes, or the other directory binds that file as a file of its own, a device MUST NOT identify any of those files as the missing file's move.

**Reason:** a move is told only where one file, in one other folder, can be the file that went, and only one file here can be the one it was. A guess that is wrong trashes a note the person kept or joins two notes into one. A file that is the same file on the disk is still not told from a copy that carries the same ID, and a folder read in part may hold such a copy. The moved file itself, where the device cannot read it, is still told by its identity, and a file that cannot be read gives no doubt about a file matched by its identity unless it is a Markdown file that could carry the same ID. A hard link is one file at two names, so a folder that binds the other name binds this same file, not one moved into it (`folder-files/hard-link-no-identity`). Files here with the same bytes matter only where another folder has those bytes too: with no such file, the missing file is decided as one found nowhere (`folder-files/missing-file-trashed`). A file the device cannot place is held for the person (`folder-files/missing-file-held`).

**Tests:** `device/folders-one-mac-held.test.ts › holds missing notes while two other folders are on the Mac, a note copied into both of them included, until the person trashes them`, `device/folders-one-mac-held.test.ts › holds a delete whose file another folder holds as its own through a hard link`, `device/folders-one-mac-held.test.ts › holds both deletes of two files with the same bytes when another folder has one file with them`, `device/folders-one-mac-held.test.ts › holds a delete where several files in another folder have its bytes`, `device/folders-one-mac-gone-folders.test.ts › holds a delete whose file moved to another folder beside a copy of it`, `device/folders-one-mac-gone-folders.test.ts › holds a delete whose file moved into another folder that cannot be read whole`, `device/folders-one-mac-moves.test.ts › keeps an unreadable file moved to another folder before its next scan`.

### `folder-files/hard-link-no-identity`

When a device binds a file that has another name on the disk, a device MUST NOT record the file's identity in the binding.

**Reason:** the other name can be in another folder, which then holds a file with the identity this binding remembers. Once the person deletes this name, that file would read as this one moved, and the device would release a binding the person deleted.

**Tests:** `device/folders-one-mac-held.test.ts › holds a delete whose file another folder holds as its own through a hard link`.

### `folder-files/peer-owned-bytes-not-move`

When another directory’s equal bytes belong to a different item, a device MUST NOT identify that file as the missing file’s move.

**Tests:** `device/folders-one-mac-moves.test.ts › does not take another folder's file with the same bytes for a moved one`.

### `folder-files/both-folders-copy`

When two folder queries both hold an item and each directory has its own bound file, a device MUST NOT interpret either file as the other’s move.

**Tests:** `device/folders-one-mac-moves.test.ts › tells a copy into another folder from a move`.

### `folder-files/missing-file-trashed`

When a missing file’s deletion grace expires in a scan that read the whole directory, the device can read its folder registry and neither lists nor remembers another directory, no other file present in the same directory is bound to its item or, under a name other than the missing file's name followed by a suffix, carries the missing file's identity or its item's ID, none of `folder-files/missing-file-link-held`, `folder-files/missing-file-volume-held` and `folder-files/missing-file-volume-waits` keeps the file, and `folder-files/missing-file-changed-revives` does not restore it, a device MUST queue deletion of its item.

**Reason:** with no other folder on the computer, the file cannot have moved into one, so the missing file is the person's delete. The registry and the remembered directories are read again in the step that queues the deletion, so a folder added while the sweep decides holds the file instead (`folder-files/missing-file-held`). Another file here with the same bytes does not show where the file went. The files of one sweep are decided before any of them is trashed, so files deleted together are all trashed, whichever the sweep reaches first and whether they link one another. A link line in a file shows the note it names by title, and a note already trashed by the same sweep would otherwise read as a change made elsewhere.

**Tests:** `device/folders-one-mac-held.test.ts › trashes a deleted note's item where the Mac has no other folder, and says so`, `device/folders-one-mac-gone-folders.test.ts › trashes an unchanged file item's missing file from a scan with no server, whose bytes it no longer holds`, `device/folders-one-mac-gone-folders.test.ts › trashes a deleted file item where the Mac has no other folder, though another file in its folder has its bytes`, `device/folders-placement.test.ts › keeps the item when %s cuts off another Mac's move after the rename`.

### `folder-files/missing-file-trashed-path-reported`

When a scan queues deletion of a missing file's item under `folder-files/missing-file-trashed`, a device MUST name the path in the scan report’s `trashed`, unless `folder-files/refused-delete-said` or `folder-files/delete-credential-refused-said` applies in the same run.

**Tests:** `device/folders-one-mac-held.test.ts › trashes a deleted note's item where the Mac has no other folder, and says so`, `device/folders-one-mac-gone-folders.test.ts › trashes an unchanged file item's missing file from a scan with no server, whose bytes it no longer holds`, `device/folders-restored-live.test.ts › brings back a deleted file whose item changed elsewhere before the deletion reached the server, and says so`.

### `folder-files/missing-file-held`

When a missing file’s deletion grace expires or a paused removal of it is confirmed, no other directory holds the moved file, and `folder-files/missing-file-trashed` does not apply, a device MUST NOT queue deletion of its item.

**Reason:** the device cannot tell the person's delete from a move into another folder that has let the file go, cannot be read, or holds a file it cannot tell apart from others, and a delete sent for a move trashes the note the person kept. A note is held as any other file is: its ID line shows where it went only while another folder holds a file with that line, and a folder that let the file go, or an editor that saved it again without the line, leaves nothing to find. The person settles each held file (`folder-files/missing-file-held-trash`, `folder-files/missing-file-held-keep`).

**Tests:** `device/folders-one-mac-moves.test.ts › holds a missing note found in no folder on the Mac while another folder is on it, and says why`, `device/folders-one-mac-held.test.ts › holds missing notes while two other folders are on the Mac, a note copied into both of them included, until the person trashes them`, `cli/folder.test.ts › holds a note moved to another folder and saved there without its ID line, and once the person trashes it keeps the file there and the item's history in the bin`, `device/folders-one-mac-held.test.ts › holds a file moved to another folder that lets it go when its item is archived, until the person keeps its item`, `device/folders-one-mac-held.test.ts › holds a file moved to another folder whose unmatched files are then removed, until the person keeps its item and writes it back`, `device/folders-one-mac-held.test.ts › holds a file moved to another folder that is then removed from the Mac, and trashes a file deleted for real only once the person says so`, `device/folders-one-mac-held.test.ts › holds a file item moved to another folder that then saves new bytes over it, until the person keeps its item`, `device/folders-one-mac-held.test.ts › holds a note moved to another folder by copy and delete when that folder's query comes to hold it, until the person keeps its item`, `device/folders-one-mac-held.test.ts › holds a file an earlier release took into another folder that then takes it away when its item is archived, until the person keeps its item`, `device/folders-one-mac-held.test.ts › holds a file item deleted where both folders hold it, and trashes it once the person says so`, `device/folders-one-mac-gone-folders.test.ts › holds the files of a confirmed removal it cannot tell from a move while another folder is paused, until the person trashes them`, `device/folders-one-mac-gone-folders.test.ts › holds a confirmed removal of file items while another folder is on the Mac, and sends their deletes without pausing again once the person trashes them`, `cli/folder.test.ts › holds the original item of a new note moved to another folder before its ID line, and trashes it once the person says so`.

### `folder-files/missing-file-link-held`

When a scan that finds a bound file, or the file that carries an item, under no name in the directory finds a symbolic link on the path the file was last read at, the file's own name included, a device MUST hold the file for the person as `folder-files/missing-file-held-stays` says.

**Reason:** a person who moves a file or a directory to another disk and leaves a link in its place has deleted nothing. The hold does not wait for the rename grace. It outlives the link, which goes before the files are put back, because a copy of a large directory can take longer than the grace. A directory in the file's place does not show that the person moved the file.

**Tests:** `device/folders-detached.test.ts › holds the notes of a directory replaced by a symbolic link until the directory is back`, `› holds a note replaced by a symbolic link until the note is back`.

### `folder-files/missing-file-volume-held`

When the first scan that finds a bound file, or the file that carries an item, under no name in the directory finds that the nearest directory that stands on the file's path is on another volume than the one the file was last read on, or on that volume mounted at another directory, a device MUST hold the file for the person as `folder-files/missing-file-held-stays` says.

**Reason:** the file is on the volume that is not there, or beneath the one that is, so nothing shows that the person deleted it. Each file has its own record, so one file that is away never decides for another. A volume is known by the ID the system gives it, not by its device number, which changes as it is mounted again, so a file deleted from a volume that was mounted again, or from a directory that is itself on one, is still the person's delete. A copy of a volume made block by block has the same ID and reads as the volume. In a store that an earlier release made, a file has no record of its volume until a scan reads the file, so a volume that is away at the first scan is not seen.

**Tests:** `device/folders-detached.test.ts › holds the notes on a volume mounted in the directory until the volume is back`, `› holds a note gone from a volume mounted above its old directory until the volume is back there`.

### `folder-files/missing-file-volume-back`

When a scan finds that a file held under `folder-files/missing-file-volume-held` is not at its path and that nothing under that statement holds it any more, a device MUST end the hold and count the file as missing from that scan on.

**Reason:** the scan can read the place, so a file that is not there is the person's delete, as anywhere else in the directory. The grace and the pause of a large removal apply from then on.

**Tests:** `device/folders-detached.test.ts › trashes the notes deleted from a volume before and while it was away once the volume is back`.

### `folder-files/missing-file-volume-waits`

While `folder-files/missing-file-volume-held` would hold a file that an earlier scan found missing at a place it could read, and no scan has since read the file's volume at another directory, a device MUST leave the file's deletion as that earlier scan left it.

**Reason:** the file was gone before the volume was, so there is nothing to ask the person. Whether it is still gone shows once a scan can read the volume, and a confirm of a paused removal waits for that too.

**Tests:** `device/folders-detached.test.ts › trashes the notes deleted from a volume before and while it was away once the volume is back`.

### `folder-files/missing-file-directory-listed`

When a device holds files under `folder-files/missing-file-link-held` or `folder-files/missing-file-volume-held` that the person has not kept, a device MUST list the directory that is the link, that holds the link in a file's place, or that the volume was mounted on, once for each reason with the flag `away` in the `directories` of the scan report and of `folders status`.

**Tests:** `device/folders-detached.test.ts › holds the notes of a directory replaced by a symbolic link until the directory is back`, `› holds the notes on a volume mounted in the directory until the volume is back`.

### `folder-files/missing-file-directory-named`

When a device holds a file under `folder-files/missing-file-link-held` or `folder-files/missing-file-volume-held`, a device MUST name the directory of `folder-files/missing-file-directory-listed` in the file's `directory` wherever it names the file.

**Tests:** `device/folders-detached.test.ts › holds the notes of a directory replaced by a symbolic link until the directory is back`.

### `folder-files/missing-file-directory-said`

When a scan holds files under `folder-files/missing-file-link-held` or `folder-files/missing-file-volume-held` that the person has not kept, the CLI MUST say so in one line for each directory, with the number of its files, and in none for a file.

**Reason:** a volume can hold thousands of files, and one cause holds them all.

**Tests:** `device/folders-detached.test.ts › leaves the notes kept for a symbolic link in place and names them only as held until the directory is back`.

### `folder-files/missing-file-away-binned`

While a device holds a file under `folder-files/missing-file-link-held` or `folder-files/missing-file-volume-held`, when the file's item goes to the bin on another device, a device MUST NOT make a new item of the file once it is back.

**Reason:** the device keeps the file's binding, so the file leaves the directory as any file of a binned item does once it can be read.

**Tests:** `device/folders-detached.test.ts › makes no new item of a note whose item went to the bin while its file was away`.

### `folder-files/missing-file-detached-moved`

When a scan that is not a quick pass finds, as a move under `folder-files/moved-file-unique`, a file that a device holds under `folder-files/missing-file-link-held` or `folder-files/missing-file-volume-held`, a device MUST stop holding the file and keep its item.

**Reason:** the link can lead into another folder on the computer, which then binds the files.

**Tests:** `device/folders-detached.test.ts › lets go of a note held for a symbolic link once another folder has its file`.

### `folder-files/missing-file-held-reported`

When a device holds a missing file that the person has not kept, a device MUST name the file's path and the reason in the scan report's `unsure` and in the list `folders held` shows.

**Tests:** `device/folders-one-mac-held.test.ts › holds a file moved to another folder that lets it go when its item is archived, until the person keeps its item`, `device/folders-one-mac-held.test.ts › holds a file moved to another folder that is then removed from the Mac, and trashes a file deleted for real only once the person says so`, `device/folder-health.test.ts › shows a held delete as held and counts it as a held file until the person settles it`, `device/folder-health.test.ts › keeps a held delete when the note's file that took its path moves away, and holds both notes once that file goes missing there too`.

### `folder-files/missing-file-held-names-folders`

When a device holds a missing file only because the computer lists or remembers another directory, a device MUST give as the reason that directory's path where it is the only one, and the number of other directories where there are more.

**Reason:** the person learns which folder the file may have gone to, and looks there before settling the hold.

**Tests:** `device/folders-one-mac-moves.test.ts › holds a missing note found in no folder on the Mac while another folder is on it, and says why`, `device/folders-one-mac-held.test.ts › holds missing notes while two other folders are on the Mac, a note copied into both of them included, until the person trashes them`.

### `folder-files/missing-file-held-status`

While a device holds a missing file, a device MUST show the file in `folders status` as `held` with the flag `unsure` once for each item held at its path, also where another item's file now stands at the path.

**Reason:** the device's report then counts it under `held_file` (`folder-sync/report-held-files`), so the person sees a file that waits on them. A file of another item at the path is listed beside it, so the hold is not hidden behind that file, and where that file goes missing too, both items are held and shown. A file found missing only by a pass that could not read the whole folder is not held: that pass journals no deletion, and status lists the file as waiting with `delete`.

**Tests:** `device/folder-health.test.ts › shows a held delete as held and counts it as a held file until the person settles it`, `device/folder-health.test.ts › shows a held delete whose path another note's file took as held, and keeps the hold when that file stops its write-back`, `device/folder-health.test.ts › keeps a held delete when the note's file that took its path moves away, and holds both notes once that file goes missing there too`, `device/folders-one-mac-gone-folders.test.ts › holds a delete as a held file while a folder no longer listed cannot be read or is gone`, `device/folders-one-mac-gone-folders.test.ts › keeps a confirmed removal held as unsure while the file's own directory cannot be read`.

### `folder-files/missing-file-held-stays`

While a device holds a missing file, a device MUST NOT queue deletion of its item or write its file again in a scan or a pull.

**Reason:** a later scan knows no more than the one that held it, unless a volume is back: a folder that let the moved file go still holds no file, so nothing a scan sees makes the delete safe. Another item's file that takes the path does not settle it either, so a pull writes no file of the held item elsewhere, and that file moving on or going missing too leaves the hold with its own item. The hold ends when the person settles it other than under `folder-files/missing-file-held-keep-away` or forgets every folder it waits on (`folder-files/forget-releases-held`), a file comes back at its path, `folder-files/missing-file-volume-back` or `folder-files/missing-file-detached-moved` ends it, or its item is trashed or gone, unless `folder-files/missing-file-away-binned` keeps it.

**Tests:** `device/folders-one-mac-held.test.ts › holds a file moved to another folder that lets it go when its item is archived, until the person keeps its item`, `device/folder-health.test.ts › keeps a held delete when the note's file that took its path moves away, and holds both notes once that file goes missing there too`, `device/folders-one-mac-moves.test.ts › holds files deleted while another folder could not be read, and writes back the items another device changed once the person keeps them`, `device/folders-contract-b.test.ts › keeps confirmed missing files unsure while another registered folder is unavailable`, `device/binding-folders-clock.test.ts › holds a delete it could not tell from a move through every later pass of a watch, until the person trashes it through the binding`, `device/folders-one-mac-held.test.ts › answers moved for a held delete whose path another note's file took once another folder holds its file, and keeps that note's file`, `device/folders-one-mac-gone-folders.test.ts › keeps a delete held for a folder no longer listed once its store is listed at another directory, until the person trashes it`.

### `folder-files/missing-file-held-unread-pass`

While a device holds a missing file, when a pass cannot read the directory the file was in, a device MUST keep holding the file.

**Reason:** a pass that reads less than the one that held the file knows less, so it neither settles nor ends the hold. It cannot see the file come back and go again either, so a later pass that reads the whole folder does not settle it. Only the person settles it, or a file that a pass reads at its path.

**Tests:** `device/folders-one-mac-held.test.ts › keeps a held delete through a scan that cannot read its directory`, `device/folders-one-mac-gone-folders.test.ts › keeps a confirmed removal held as unsure while the file's own directory cannot be read`, `device/folders-one-mac-gone-folders.test.ts › keeps a held delete whose file came back and went again while its directory could not be read, until the person trashes it`.

### `folder-files/missing-file-held-trash`

When the person trashes a held file with `folders held --trash` or a binding's `trash_held`, and no other directory that can be read holds the file as a move under `folder-files/moved-file-unique`, a device MUST queue deletion of its item.

**Tests:** `device/folders-one-mac-held.test.ts › holds a file moved to another folder that is then removed from the Mac, and trashes a file deleted for real only once the person says so`, `device/folders-contract-b.test.ts › keeps confirmed missing files unsure while another registered folder is unavailable`, `device/folder-health.test.ts › shows a held delete as held and counts it as a held file until the person settles it`, `cli/folder.test.ts › holds the original item of a new note moved to another folder before its ID line, and trashes it once the person says so`, `device/binding-folders-clock.test.ts › holds a delete it could not tell from a move through every later pass of a watch, until the person trashes it through the binding`, `device/folders-one-mac-gone-folders.test.ts › holds a confirmed removal of file items while another folder is on the Mac, and sends their deletes without pausing again once the person trashes them`.

### `folder-files/missing-file-held-trash-moved`

When the person trashes a held file and another directory that can be read now holds the file as a move under `folder-files/moved-file-unique`, a device MUST NOT queue deletion of its item.

**Reason:** the person asked for the delete of a file they took to be gone, and the move found since shows it is not. `folders held` names the file in `moved`. A directory that cannot be read is no reason to keep a delete the person asked for, so only those read whole are looked in.

**Tests:** `device/folders-one-mac-held.test.ts › holds a delete when the registry it was listed in is gone, lists itself again, and finds the file moved when the person settles it`, `device/folders-one-mac-held.test.ts › holds a delete while a listed folder is missing, and finds the file moved there when the person settles it once the folder lists itself again`, `device/folders-one-mac-held.test.ts › answers moved for a held delete whose path another note's file took once another folder holds its file, and keeps that note's file`.

### `folder-files/missing-file-held-path-kept`

When the person settles a held file whose path another item's file has taken, a device MUST keep that file's binding.

**Reason:** the file at the path is another note's, and letting it go would make it a new item or send its delete.

**Tests:** `device/folders-one-mac-held.test.ts › answers moved for a held delete whose path another note's file took once another folder holds its file, and keeps that note's file`.

### `folder-files/missing-file-held-trash-confirmed`

When `folders held --trash` runs without `--yes` anywhere but at a terminal, or with `--json`, the CLI MUST NOT queue deletion of any item.

**Tests:** `device/folders-one-mac-held.test.ts › holds a file moved to another folder that is then removed from the Mac, and trashes a file deleted for real only once the person says so`.

### `folder-files/missing-file-held-keep`

When the person keeps a held file with `folders held --keep` or a binding's `keep_held`, a device MUST NOT queue deletion of its item.

**Reason:** unless `folder-files/missing-file-held-keep-away` keeps them, the folder's binding and placement of the file end instead, so the item stays in Marfa as it is, wherever its file went. While the folder's query holds the item, a later pull writes its file again, as it does for any item the folder holds without a file; `--write-back` does so at once.

**Tests:** `device/folders-one-mac-held.test.ts › holds a file moved to another folder that lets it go when its item is archived, until the person keeps its item`, `device/folders-one-mac-held.test.ts › holds a file item moved to another folder that then saves new bytes over it, until the person keeps its item`, `device/folders-one-mac-held.test.ts › holds a note moved to another folder by copy and delete when that folder's query comes to hold it, until the person keeps its item`, `device/folders-one-mac-held.test.ts › holds a file an earlier release took into another folder that then takes it away when its item is archived, until the person keeps its item`.

### `folder-files/missing-file-held-keep-away`

When the person keeps, without `--write-back`, a file that a device holds under `folder-files/missing-file-link-held` or `folder-files/missing-file-volume-held`, a device MUST leave the file held, with its binding and the folder's placement of its item as they are.

**Reason:** the file is still the item's file, and only this computer cannot read it. A change, a rename or a delete made meanwhile on either side then reaches the other as for any file once the file can be read, and the person's other devices keep the file where it is.

**Tests:** `device/folders-detached.test.ts › leaves the notes kept for a symbolic link in place and names them only as held until the directory is back`.

### `folder-files/missing-file-held-keep-quiet`

While a device holds a file that the person kept under `folder-files/missing-file-held-keep-away`, a device MUST NOT name the file, or list its directory for it, in the report of a scan or a pull.

**Reason:** the person has answered, so asking again at each sync tells them nothing.

**Tests:** `device/folders-detached.test.ts › leaves the notes kept for a symbolic link in place and names them only as held until the directory is back`.

### `folder-files/missing-file-held-keep-listed`

While a device holds a file that the person kept under `folder-files/missing-file-held-keep-away`, a device MUST show the file in the list `folders held` shows, with `kept` true.

**Reason:** the person can change their mind, and trash the file or write it back.

**Tests:** `device/folders-detached.test.ts › leaves the notes kept for a symbolic link in place and names them only as held until the directory is back`.

### `folder-files/missing-file-held-beneath`

When the person settles held files with `folders held` or a binding's `trash_held` or `keep_held`, a device MUST read a path that names a directory, which `.` does for the folder's own, as every held file beneath it.

**Tests:** `device/folders-detached.test.ts › leaves the notes kept for a symbolic link in place and names them only as held until the directory is back`.

### `folder-files/missing-file-held-write-back`

When the person keeps a held file with `--write-back`, the folder's query holds its item, no other item's file stands at the held path and no symbolic link leads the path out of the directory, a device MUST write the item's file again at the held path.

**Tests:** `device/folders-one-mac-held.test.ts › holds a file moved to another folder whose unmatched files are then removed, until the person keeps its item and writes it back`, `device/folders-one-mac-moves.test.ts › holds files deleted while another folder could not be read, and writes back the items another device changed once the person keeps them`.

### `folder-files/missing-file-held-write-back-kept`

If a keep of a held file with `--write-back` fails or stops before its pull writes the file again, then a device MUST NOT delete that file's item at a later push.

**Reason:** the person kept the item and asked for its file, so the file still missing is one the device has not yet written, not one the person deleted.

**Tests:** `device/folders.test.ts › keeps a held file kept to be written back out of the bin when the write-back's pull %s, and writes it at the next pull`.

### `folder-files/missing-file-held-write-back-retried`

When a pull runs after a keep of a held file with `--write-back` failed or stopped before its pull wrote the file again, the folder's query holds its item and no other item's file stands at the held path, a device MUST write the item's file again at the held path.

**Tests:** `device/folders.test.ts › keeps a held file kept to be written back out of the bin when the write-back's pull %s, and writes it at the next pull`.

### `folder-files/missing-file-held-write-back-released`

If a keep of a held file with `--write-back` fails or stops before its pull writes the file again, and the item is then in the bin, purged or in a state outside the folder's query, then a device MUST release the held path's binding at its next pull.

**Reason:** no pull writes the file of an item the folder no longer holds, and the scan never reads the missing file as deleted, so nothing else ends its binding.

**Tests:** `device/folders.test.ts › lets go of a held file a stopped keep did not write back once its item goes to the bin`.

### `folder-files/missing-file-held-settled`

When the person settles a held file and the device queues its item's deletion, finds it moved, finds its item gone, ends the folder's binding of the file, or records the file to be written back, a device MUST stop holding it.

**Reason:** `folders held` no longer lists it, and no later scan decides it again. A keep ends the hold in the same step that ends the binding or records the write-back, so a failure between them leaves the file held rather than neither held nor kept.

**Tests:** `device/folders-one-mac-held.test.ts › holds a file moved to another folder that lets it go when its item is archived, until the person keeps its item`, `device/folders-one-mac-held.test.ts › holds a file moved to another folder that is then removed from the Mac, and trashes a file deleted for real only once the person says so`, `device/folder-health.test.ts › shows a held delete as held and counts it as a held file until the person settles it`.

### `folder-files/missing-file-held-unsettled`

When the person settles a held file and the device does none of what `folder-files/missing-file-held-settled` lists, because a file is at its path again, another item's file stands where `--write-back` would write or a symbolic link leads that path out of the directory, or its item changed while the device decided, a device MUST keep holding the file and name it in `not_settled` with why.

**Reason:** the person's answer could not be carried out as given, so the file waits on them still, and `folders held` shows it until it is settled.

**Tests:** `device/folder-health.test.ts › shows a held delete whose path another note's file took as held, and keeps the hold when that file stops its write-back`.

### `folder-files/missing-file-carried`

While a file in the directory that the scan holds for a clash with another file's name, or does not send, and whose name is not the missing file's name followed by a suffix, carries the missing file's identity, or is held for such a clash and carries the ID of its item, a device MUST NOT queue deletion of the missing file's item.

**Reason:** a file the scan does not read is still in the folder, and its item's history and links would otherwise point at the bin. The device follows the file once it can read it, and lets the item go once no file carries it. The device does not read the ID line of a file it does not send, so a note saved by replacing its file and then renamed to such a name before a scan goes to the bin, where it can be restored.

**Tests:** `device/folders-contract-b.test.ts › trashes no item whose file moved to a name the folder does not send`, `› keeps the item of a paused removal's file that returned under a name another file holds`, `› trashes a note saved by replacing its file and then renamed to a name the folder does not send`.

### `folder-files/missing-file-carried-count`

While a file in the directory that the scan holds for a clash with another file's name, or does not send, and whose name is not the missing file's name followed by a suffix, carries the missing file's identity, or is held for such a clash and carries the ID of its item, a device MUST count the missing file as `carried` in the scan report.

**Reason:** the item is kept because another file carries it, not because the walk did not reach it, so `unreached` and its reason would mislead.

**Tests:** `device/folders-contract-b.test.ts › trashes no item whose file moved to a name the folder does not send`.

### `folder-files/missing-file-carried-quick-pass`

While a file in the directory that the scan holds for a clash with another file's name, or does not send, and whose name is not the missing file's name followed by a suffix, carries the missing file's identity, or is held for such a clash and carries the ID of its item, when a folder watch runs a pass that looks only at the paths its events named, a device MUST NOT queue deletion of the missing file's item.

**Reason:** a quick pass reads only the files its events named, so it cannot see that a file it did not look at carries the item. It keeps what the last full look found, and walks the directory before it journals a missing file that no journal entry covers, before it queues the deletion of a missing file's item, before it binds a file at the path of another item that no file it looked at carries, and before it sends a new file at a carried item's path as a new item.

**Tests:** `device/folders-contract-b.test.ts › trashes no item a watch's quick passes meet while a file the folder does not send carries it`.

### `folder-files/backup-name-carries-nothing`

A device MUST NOT treat a file whose name is a bound file's name followed by a suffix, in the bound file's directory, as carrying the bound file's item.

**Reason:** `sed -i.bak`, `perl -pi.bak` and many editors save a file by renaming it to such a backup name and writing the new content at its name. The new file is the item's edit, as `folder-files/atomic-editor-save` says, and a backup that kept the item would hold every later save.

**Tests:** `device/folders-contract-b.test.ts › sends each save that keeps a backup by renaming the file as the item's edit`.

### `folder-files/carried-path-other-file`

While a file in the directory that the scan holds for a clash with another file's name, or does not send, and whose name is not the missing file's name followed by a suffix, carries the missing file's identity or the ID of its item, when a file bound to another item is moved to the missing file's path, a device MUST bind the moved file to its own item at that path, unless the device has not settled a write to the missing file or its removal, cannot reach another path the missing file's item is bound at, or leaves the moved file unsent under `folder-files/carried-path-unread-waits`.

**Reason:** the missing file's item has its file, under another name, so the path is free for another note. A write or a removal the device stopped in the middle of still needs the path, and the moved file is bound at the first scan after it settles.

**Tests:** `device/folders-contract-b.test.ts › keeps a note bound to the file that carries it when another note is moved onto its old name`, `› keeps a note whose file and another note's file are renamed in one scan, and writes a file again for one whose file is gone`, `› keeps both notes while a watch hears a note renamed to a name the folder does not send and another moved onto its path`.

### `folder-files/carried-path-new-file`

While a file in the directory that the scan holds for a clash with another file's name, or does not send, and whose name is not the missing file's name followed by a suffix, carries the missing file's identity or the ID of its item, when a new file that carries neither appears at the missing file's path, a device MUST read the new file as it reads a new file at any other path, unless the device has not settled a write to the missing file or its removal, cannot reach another path the missing file's item is bound at, or cannot read a file that the scan holds for a clash with another file's name.

**Reason:** the new file is another note. Sent as the missing file's edit, it would replace that item's words.

**Tests:** `device/folders-contract-b.test.ts › sends a new file at the path of a file the folder does not send as a new item, and keeps that file's item`, `› follows a file the folder does not send through a save and a rename while another file has its old path, and trashes nothing`, `› sends a new file a watch finds at the path of a file the folder does not send, and holds that file's item once the file is deleted`.

### `folder-files/carried-item-follows-file`

When a file that carries a missing file's identity takes a name the scan reads, the file names no other item in its ID line, and the missing file's item is neither in the bin nor purged, a device MUST bind the missing file's item to it as the file's new name, whatever file stands at the missing file's path.

**Reason:** the device keeps what it last agreed with the server by item while another file carries it, so a file at the path the item had takes nothing from it, and the returning file is a rename and no new item.

**Tests:** `device/folders-contract-b.test.ts › keeps a note bound to the file that carries it when another note is moved onto its old name`, `› sends a new file at the path of a file the folder does not send as a new item, and keeps that file's item`, `› keeps both notes while a watch hears a note renamed to a name the folder does not send and another moved onto its path`.

### `folder-files/carried-path-unread-waits`

If a file that the scan holds for a clash with another file's name cannot be read, and a file bound to another item is moved to the path of a file that no file the scan read carries, then a device MUST include the moved file's path, the flag `waiting` and a reason that names the file it cannot read in the scan report's `flagged` entries, and bind the moved file only at a later scan.

**Reason:** the file that cannot be read may be the one that stood at the path. Bound at once, the moved file would take the path from an item whose file is still in the folder, and a pull would write that item a second file.

**Tests:** `device/folders-contract-b.test.ts › leaves a note moved onto another's path unsent while a file that may carry the other cannot be read`.

### `folder-files/carried-path-carrier-gone`

When a scan that read the whole directory finds that no file carries a missing file's identity or the ID of its item any longer, and that no file the scan holds for a clash with another file's name, or does not send, stands at the path where the device last found the item carried, a device MUST treat the changed content of a new file at the missing file's path as an edit of the missing file's item, unless the new file names another item in its ID line or cannot be read, another item is bound at that path, or the device found another item that was bound at that path carried later.

**Reason:** with no other file left for the item, a file at its path is the item's file saved anew, as `folder-files/atomic-editor-save` says. A save that replaces the carrying file gives it a new identity, so a file still at the path the device last found carrying the item carries it until it moves or goes. With no file at the path, the item's grace starts again, and `folder-files/missing-file-changed-revives` still writes a changed item back. Of two items carried from one path, the later one had the path last.

**Tests:** `device/folders-contract-b.test.ts › takes a new file at the path of a file the folder does not send as that file's edit once the other file is gone too`.

### `folder-files/carried-path-carrier-gone-taken`

When a scan that read the whole directory finds that no file carries a missing file's identity or the ID of its item any longer, after one did, while another item is bound at the missing file's path and the missing file's item is not in the bin, a device MUST list the missing file in `folders held` and queue no deletion of its item until the person settles it.

**Reason:** the path belongs to another note, so the device can neither start the item's grace there nor write its file back, and it cannot tell a deleted file from one moved out of the folder for a while.

**Tests:** `device/folders-contract-b.test.ts › holds the delete of a carried note whose file is gone while another note has its old path`, `› sends a new file a watch finds at the path of a file the folder does not send, and holds that file's item once the file is deleted`.

### `folder-files/carried-path-carrier-replaced`

When a scan that read the whole directory finds that no file carries a carried item's identity or ID any longer, that no file is at the path the item was bound at, and that the item is not in the bin, a device MUST list the item in `folders held` and queue no deletion of it until the person settles it, if the file at the path where the device last found the item carried is one the scan reads, is one it holds for a clash with another file's name and names another item in its ID line, or carries the identity of another item's file.

**Reason:** the person put another file over the one that carried the item. That is not a deletion, and the directory still shows a file under the name they gave it.

**Tests:** `device/folders-contract-b.test.ts › holds the delete of a carried note whose file another note's file replaced`, `› holds the delete of a note whose file the folder does not send, once another note's file is moved over it`.

### `folder-files/missing-file-changed-revives`

When a sweep past a missing file's rename grace, or the confirm of its paused removal, would queue deletion of its item under `folder-files/missing-file-trashed`, and another device has changed the file's item in content the file showed while the folder's query still holds the item, a device MUST restore the file from the changed item.

**Reason:** The change is newer than the person's deletion, which no other device has heard of yet, so it wins as it does inside the grace (`folder-files/delete-remote-revives`). A change heard without a pull, or while the move could not be told, shows only once the sweep decides. A file the device holds is settled by the person instead (`folder-files/missing-file-held-write-back`), and one the person trashes goes to the bin with the change, which the bin keeps. The device tells the change from its working copy alone, with no server and no held bytes, so a scan that reaches no server decides it too: a file item by whether its item still names the blob the folder last wrote or sent the file as, or, where the server refused that blob, as `folder-files/missing-refused-edit-unchanged` says, and a document by whether its item still shows what the folder last agreed. It decides on everything it read of the item, its version, tags and edges, and queues the deletion only while the working copy still holds exactly that, so a change heard while it decides is decided again rather than trashed with it.

**Tests:** `device/folders-one-mac-held.test.ts › writes back a note deleted past the grace whose item another device changed, where the Mac has no other folder`, `device/folders-one-mac-gone-folders.test.ts › trashes no item of a confirmed removal that another device changed since its file went, and writes the file back`.

### `folder-files/missing-file-said`

When a scan queues deletion of a missing file's item under `folder-files/missing-file-trashed`, the CLI MUST say that no directory on the machine holds the file, unless `folder-files/refused-delete-said` or `folder-files/delete-credential-refused-said` applies in the same run.

**Tests:** `device/folders-one-mac-held.test.ts › trashes a deleted note's item where the Mac has no other folder, and says so`, `device/folders-identity.test.ts › says that the deletion of a deleted file's item was refused, and writes the file back: %s`.

### `folder-files/missing-file-held-said`

When a scan holds a missing file other than as `folder-files/missing-file-directory-said` says, the CLI MUST say that the file's deletion is on hold, why, and that `folders held` settles it.

**Tests:** `device/folders-one-mac-moves.test.ts › holds a missing note found in no folder on the Mac while another folder is on it, and says why`.

### `folder-files/uncertain-move-deferred`

When a missing file could be in unreadable registered directories or several files elsewhere have its bytes, a device MUST defer its deletion.

**Tests:** `device/folders-one-mac-held.test.ts › holds a delete where several files in another folder have its bytes`, `device/folders-one-mac-gone-folders.test.ts › holds a delete while another folder cannot be read whole`, `device/folders-one-mac-moves.test.ts › keeps an unreadable file moved to another folder before its next scan`, `device/folders-one-mac-moves.test.ts › holds a delete while the registry cannot be read, and an add writes it afresh`.

### `folder-files/uncertain-move-deferred-unsure-reported`

When a missing file could be in unreadable registered directories or several files elsewhere have its bytes, a device MUST name the uncertainty in `unsure`.

**Tests:** `device/folders-one-mac-held.test.ts › holds a delete where several files in another folder have its bytes`, `device/folders-one-mac-gone-folders.test.ts › holds a delete while another folder cannot be read whole`, `device/folders-one-mac-moves.test.ts › keeps an unreadable file moved to another folder before its next scan`, `device/folders-one-mac-moves.test.ts › holds a delete while the registry cannot be read, and an add writes it afresh`.

### `folder-files/unlisted-missing-deferred`

While a device remembers a directory that the machine's folder registry no longer lists, which it found in an earlier pass, a device MUST NOT queue deletion of a missing file's item under `folder-files/missing-file-trashed`.

**Reason:** a missing registry entry can hide a move into another folder: an unmounted volume, a directory removed from a volume that is mounted, and another volume mounted at the same path all look like that. A remembered folder that can be read is searched like a listed one, so a file found there is a move (`folder-files/moved-file-unique`), and one found in neither is held for the person (`folder-files/missing-file-held`). The registry listing the same store at another directory does not end the memory, since that directory may hold a copy of the folder's saved state. Only the person ends it: with `folders remove`, or a binding's `remove`, where the directory still stands (`folder-files/removed-folder-dropped`), and with `folders forget` where it's gone (`folder-files/forget-remembered`).

**Tests:** `device/folders-one-mac-gone-folders.test.ts › holds a delete as a held file while a folder no longer listed cannot be read or is gone`, `device/folders-one-mac-gone-folders.test.ts › holds a delete for a folder no longer listed while another folder's state stands at its directory, and once its directory holds no state, until the person trashes it`, `device/folders-one-mac-gone-folders.test.ts › keeps a folder remembered while a copy of its saved state is listed at another directory, and sends no delete for a file moved into it once the copy is removed and forgotten`.

### `folder-files/removed-folder-dropped`

When a folder's first whole pass after the person removes another directory with `folders remove` or a binding's `remove` ends with no large removal waiting for the person and no missing file whose own place can't be read, a device MUST, in one step, hold each missing file the pass found that isn't held for good, and stop remembering the removed directory.

**Reason:** a file that is missing by then can have moved into the removed directory, which has no saved state to look in, so the person decides it. A file that goes missing later is decided as if that directory had never followed a folder. Until the pass ends the directory counts as before (`folder-files/unlisted-missing-deferred`), and a file already held stays held. A file that waits for another directory to take it or to answer is held for good. The person's removal alone starts this, and only where the directory stands, holds something and has no saved state: a missing registry entry or a volume that isn't mounted never does. A pass that ends otherwise leaves this to a later one. A directory that the registry lists again by then stays remembered. Two limits follow. A file deleted between the removal and the end of that pass is held once too. A directory that was renamed before it was removed is also remembered at its old path, where `folders forget` ends it.

**Tests:** `device/folders-one-mac-removed.test.ts › holds the files missing by the first whole pass after a removal, and sends a later delete`, `device/folders-one-mac-removed.test.ts › waits only for the folders left once a removed one stops counting`.

### `folder-files/removed-folder-left-named`

When `folders remove` ends and a folder the registry lists could not be told of the removal, the CLI MUST name that folder with the reason.

**Reason:** a folder that another process holds, or whose directory can't be read, goes on waiting for the removed directory. Running the command again settles it, and settles a directory removed long ago too. Where nothing stands at the removed directory, `folders forget` is the command that ends the wait.

**Tests:** `device/folders-one-mac-removed.test.ts › names a folder it could not tell of a removal, and settles it when the command runs again`.

### `folder-files/remembered-unreached-advice`

When a device holds a missing file because a folder the registry no longer lists cannot be read, a device MUST name in the hold's reason `marfa folders remove` with the folder's directory where that directory holds something but no saved state, and `folders forget` otherwise.

**Reason:** mounting the volume lets the device look for moved files when the person settles the hold with `folders held`. If the folder is gone for good, the person can forget its directory. A directory that a removal left still has its files, so a forget refuses it (`folder-files/forget-refuses-occupied`), and running the removal again is what ends the wait.

**Tests:** `device/folders-one-mac-removed.test.ts › holds the files missing by the first whole pass after a removal, and sends a later delete`, `device/folders-one-mac-gone-folders.test.ts › holds a delete as a held file while a folder no longer listed cannot be read or is gone`, `device/folders-one-mac-gone-folders.test.ts › holds a delete for a folder no longer listed whose directory is gone until the person forgets that exact directory, then sends it with no other folder on the Mac`.

### `folder-files/listed-unreached-advice`

When a device holds a missing file because a listed folder cannot be read, a device MUST name `folders remove` and `folders forget` in the hold's reason.

**Reason:** a listed folder that is gone is taken off the registry first, and the folders that found it remember it after that (`folder-files/unlisted-missing-deferred`).

**Tests:** `device/folders-one-mac-gone-folders.test.ts › changes nothing when forgetting a directory the registry still lists and exits 3, then releases the held delete once the directory is removed and forgotten`.

### `folder-files/forget-remembered`

When the person confirms `folders forget` for a directory, or passes what a binding's `remembering` showed to its `forget_remembered`, a device MUST stop remembering that directory in each folder shown, except a folder `folder-files/forget-left-unchanged` names.

**Reason:** nothing at a remembered path tells a folder gone for good from a volume that is not mounted, so only the person, naming the directory, ends the memory.

**Tests:** `device/folders-one-mac-gone-folders.test.ts › holds a delete for a folder no longer listed whose directory is gone until the person forgets that exact directory, then sends it with no other folder on the Mac`, `device/folders-one-mac-gone-folders.test.ts › forgets a gone folder in the folders it can read, names one it cannot read and exits 3, and holds the delete it released again while another folder is listed`, `device/folders-one-mac-gone-folders.test.ts › forgets through the binding only in a folder whose store is still the one it showed, and the next sync sends the delete it released`.

### `folder-files/forget-exact-path`

When the person forgets a directory, a device MUST forget only a remembered directory whose path is the one named, made absolute, without following a symbolic link in it.

**Reason:** a near spelling may be another folder's directory, and a link that now stands in a parent may lead to another remembered directory. `folders forget` names in `alike` a directory that differs only in case and that a folder remembers or a held file waits on, and leaves it as it is.

**Tests:** `device/folders-one-mac-gone-folders.test.ts › holds a delete for a folder no longer listed whose directory is gone until the person forgets that exact directory, then sends it with no other folder on the Mac`.

### `folder-files/forget-keeps-registry`

When the person forgets a directory, a device MUST NOT take any directory off the folder registry.

**Reason:** forgetting is not removal. A listed directory is found again by every folder at its next pass, so a listed folder that is gone is removed with `folders remove` first.

**Tests:** `device/folders-one-mac-gone-folders.test.ts › changes nothing when forgetting a directory the registry still lists and exits 3, then releases the held delete once the directory is removed and forgotten`.

### `folder-files/forget-shown-first`

When `folders forget` runs without `--yes`, either not at a terminal or with `--json`, the CLI MUST NOT change what any folder remembers or holds.

**Tests:** `device/folders-one-mac-gone-folders.test.ts › holds a delete for a folder no longer listed whose directory is gone until the person forgets that exact directory, then sends it with no other folder on the Mac`.

### `folder-files/forget-shows-held`

When `folders forget` runs, the CLI MUST name each folder that remembers the directory or holds a missing file whose hold records it, each held file that forgetting the directory lets the folder decide again, and each held file that stays held with the other directories its hold still records.

**Tests:** `device/folders-one-mac-gone-folders.test.ts › holds a delete for a folder no longer listed whose directory is gone until the person forgets that exact directory, then sends it with no other folder on the Mac`, `device/folders-one-mac-gone-folders.test.ts › keeps a delete held on another gone folder when the person forgets one of the two it waits on, releases none a preview showed as staying held, and sends it once both are forgotten`.

### `folder-files/forget-nothing-remembers`

If the registry does not list the directory, no folder the registry lists remembers it, and every listed folder can be read, then the CLI MUST say so and exit 0 from `folders forget`.

**Reason:** a forget with nothing to forget changes nothing, which is no failure.

**Tests:** `device/folders-one-mac-gone-folders.test.ts › holds a delete for a folder no longer listed whose directory is gone until the person forgets that exact directory, then sends it with no other folder on the Mac`.

### `folder-files/forget-left-unchanged`

If a folder cannot be read, another process does not let it go, the registry no longer lists it at its directory, its store is not the one shown, the registry listed the directory being forgotten when it was shown or lists it now, or anything but an empty directory stands at that directory, then a device MUST leave what that folder remembers and holds unchanged and name the folder with the reason.

**Reason:** a device changes a folder only under its writer lock, in the store the person was shown, and compares the store before it opens the folder to write, so a folder whose state may differ from what the person agreed to keeps it. A watch can hold the folder while the person waits, and a volume can return or a folder be listed or moved meanwhile, so the device reads the registry as written, the folder's state directory at its listed path and the directory being forgotten again in the step that changes the folder. In that step it also checks that the store file it has open is still the one its state directory holds, since the file can be moved out of the directory while the device waits for the registry; a store moved away is not the one shown. A listed folder whose registry entry records no admitted directory, with no saved state at its path, may be a volume that is not mounted, so it is named too.

**Tests:** `device/folders-one-mac-gone-folders.test.ts › forgets a gone folder in the folders it can read, names one it cannot read and exits 3, and holds the delete it released again while another folder is listed`, `device/folders-one-mac-gone-folders.test.ts › forgets through the binding only in a folder whose store is still the one it showed, and the next sync sends the delete it released`, `device/folders-one-mac-gone-folders.test.ts › names each folder as not changed when a directory removed from the registry after the preview holds a file at the confirm, and forgets it once it holds nothing`.

### `folder-files/forget-left-exit`

If `folders forget` names a folder it could not read or change, then the CLI MUST exit 3.

**Tests:** `device/folders-one-mac-gone-folders.test.ts › forgets a gone folder in the folders it can read, names one it cannot read and exits 3, and holds the delete it released again while another folder is listed`.

### `folder-files/forget-releases-held`

When a device forgets a directory the registry does not list, a device MUST stop holding each missing file it showed as released, whose hold records that directory and no other among the folders that made it unsure, and that has stayed missing since the moment shown, in each folder that forgot it.

**Reason:** a held file is otherwise never decided again. A folder that no longer remembers the directory, but holds a file waiting on it, is shown and changed too. The next pass decides it as it decides any missing file past the rename grace: it sends the delete where the computer has no other folder (`folder-files/missing-file-trashed`), and holds the file again where another folder stands (`folder-files/missing-file-held`).

**Tests:** `device/folders-one-mac-gone-folders.test.ts › holds a delete for a folder no longer listed whose directory is gone until the person forgets that exact directory, then sends it with no other folder on the Mac`, `device/folders-one-mac-gone-folders.test.ts › forgets a gone folder in the folders it can read, names one it cannot read and exits 3, and holds the delete it released again while another folder is listed`, `device/folders-one-mac-gone-folders.test.ts › forgets through the binding only in a folder whose store is still the one it showed, and the next sync sends the delete it released`.

### `folder-files/forget-narrows-held`

When a device forgets a directory the registry does not list, a device MUST keep holding each missing file it showed whose hold records another directory besides that one, with the hold recording only the others.

**Reason:** each other directory the hold records may hold the file, moved there while its volume was away, and once no folder remembers that directory the hold is the only record of it. Releasing the file would let the next pass send its item to the bin without looking there. Forgetting the last directory the hold records releases it (`folder-files/forget-releases-held`).

**Tests:** `device/folders-one-mac-gone-folders.test.ts › keeps a delete held on another gone folder when the person forgets one of the two it waits on, releases none a preview showed as staying held, and sends it once both are forgotten`.

### `folder-files/forget-narrowed-reason`

When a device keeps holding a missing file under `folder-files/forget-narrows-held`, a device MUST give as the hold's reason the path of the directory the hold still records where there is one, and the number of those directories where there are more.

**Reason:** the reason the hold had counts or names the directory just forgotten, so `folders held` and `folders status` would send the person to a folder that no longer matters. The new reason names `folders forget` as the step that settles it, and `folders remove` first where a directory it records is still listed.

**Tests:** `device/folders-one-mac-gone-folders.test.ts › keeps a delete held on another gone folder when the person forgets one of the two it waits on, releases none a preview showed as staying held, and sends it once both are forgotten`.

### `folder-files/forget-keeps-shown-held`

When a device forgets a directory and a missing file it showed as staying held records no other directory by then, a device MUST keep holding that file, with its hold still recording that directory.

**Reason:** the person agreed only to what they were shown. Another forget can take the other directories the hold recorded while the person reads the preview, and releasing the file then would let the next pass send its item to the bin with no warning. Its hold still records the directory, so a new preview shows it as released.

**Tests:** `device/folders-one-mac-gone-folders.test.ts › keeps a delete held on another gone folder when the person forgets one of the two it waits on, releases none a preview showed as staying held, and sends it once both are forgotten`.

### `folder-files/forget-names-not-released`

When a device keeps holding a missing file under `folder-files/forget-keeps-shown-held` and its hold records no other directory, a device MUST name its path in the folder's `not_released`.

**Reason:** the person learns that the file now waits only on the directory just forgotten, and settles it with another `folders forget` or with `folders held`.

**Tests:** `device/folders-one-mac-gone-folders.test.ts › keeps a delete held on another gone folder when the person forgets one of the two it waits on, releases none a preview showed as staying held, and sends it once both are forgotten`.

### `folder-files/forget-releases-only-shown`

When a device forgets a directory, a device MUST NOT stop holding a missing file that `folder-files/forget-releases-held` does not name.

**Reason:** a hold's message can name a subdirectory or a different directory with a similar path. The device uses the recorded directories to identify the holds to release. The person can settle a hold that predates this record with `folders held`. If the file returned and then went missing again, the preview describes an earlier disappearance.

**Tests:** `device/folders-one-mac-gone-folders.test.ts › keeps through the binding a hold made after the record it was given was read, and releases none from it`.

### `folder-files/forget-refuses-occupied`

If the registry does not list the directory the person names, and anything but an empty directory stands there, including a directory that cannot be read, then a device MUST refuse to forget it and change nothing, refusing the whole command, or, for a confirm after a preview that named folders, naming each of them as left unchanged (`folder-files/forget-left-unchanged`).

**Reason:** the directory may still contain a file moved from another folder. Forgetting it could let the next pass send that file's item to the bin. The command accepts a missing path or an empty directory, such as an empty mount point. A name `folder-documents/builtin-machine-names` excludes, such as the `.DS_Store` Finder writes at a mount point, is never a file a folder takes, so a directory that holds only such names counts as empty. The refusal tells the person they can unmount the volume, remove the contents or make the directory readable before trying again. A confirm refuses the whole command only when its preview named no folder, read or not, because otherwise an empty result would read as success.

**Tests:** `device/folders-one-mac-gone-folders.test.ts › refuses to forget a directory where something stands that may still be the folder, and forgets it once it holds nothing but what the Mac writes by itself`.

### `folder-files/forget-listed-changes-nothing`

While the registry lists a directory, when the person forgets it, a device MUST NOT change what any folder remembers or holds.

**Reason:** every folder finds a listed directory again at its next pass, so nothing a hold waits on has changed, and forgetting it from memory alone would leave its holds with nothing that names them. The CLI names `folders remove` in each folder it leaves as it was (`folder-files/forget-left-unchanged`).

**Tests:** `device/folders-one-mac-gone-folders.test.ts › changes nothing when forgetting a directory the registry still lists and exits 3, then releases the held delete once the directory is removed and forgotten`.

### `folder-files/forget-listed-exit`

While the registry lists the directory, the CLI MUST exit 3 from `folders forget`.

**Reason:** a listed directory is never forgotten (`folder-files/forget-listed-changes-nothing`), whether or not a folder remembers it, so the CLI names `folders remove` for the person to take it off the registry first. A listed folder's own files stand at its directory, so the registry is read before the directory is checked (`folder-files/forget-refuses-occupied`). The exit and `listed` follow the registry as read when the folders are changed, not as the preview read it.

**Tests:** `device/folders-one-mac-gone-folders.test.ts › changes nothing when forgetting a directory the registry still lists and exits 3, then releases the held delete once the directory is removed and forgotten`.

### `folder-files/forget-queues-nothing`

When a device forgets a directory, a device MUST NOT queue deletion of any item.

**Reason:** the forget only lets the next pass decide each released file, by the same rules as any missing file.

**Tests:** `device/folders-one-mac-gone-folders.test.ts › holds a delete for a folder no longer listed whose directory is gone until the person forgets that exact directory, then sends it with no other folder on the Mac`.

### `folder-files/uncertain-move-no-replacement`

While a missing file could be in unreadable registered directories or among several files elsewhere with its bytes, a device MUST NOT write the file again.

**Reason:** written again here, the moved file would read as a copy there and become a new item. Within the rename grace, the grace sweep then tells a move from a deletion (`folder-files/uncertain-move-deferred`, `folder-files/missing-file-trashed`). Past it, a file the device still cannot place is held for the person (`folder-files/missing-file-held`), who writes it back with `folders held --keep --write-back` (`folder-files/missing-file-held-write-back`).

**Tests:** `device/folders-one-mac-moves.test.ts › writes no file back for a held delete when another device changes its item`, `device/folders-one-mac-moves.test.ts › writes back no file moved to a folder it cannot read when another device changes its item inside the grace`.

### `folder-files/kept-file-looked-again`

While a folder watch keeps a missing file's binding past the rename grace because another directory has yet to take the file, a device MUST look for the file in the other registered directories again no later than one minute after its last look, whatever the folder's full-pass interval.

**Reason:** a move waited for the next full pass, which is ten minutes by default. Looking walks every other registered directory, so a quick pass looks only once a minute and a watch at rest wakes for it then, where a look at every pass would walk them each time. A file the device holds is not looked for again by a quick pass, since only the person settles it (`folder-files/missing-file-held-stays`).

**Tests:** `device/binding-folders-clock.test.ts › releases a file another folder has yet to take within a minute of that folder taking it, with no full pass`.

### `folder-files/uncertain-move-not-text`

When another registered directory holds a file whose bytes can be read but are not UTF-8, a device MUST treat that directory's inventory as complete.

**Reason:** The file is held on its own (`folder-documents/unreadable-no-write`), so it is no doubt about where another directory's missing file went, and a deletion of a missing file that waited on it would wait for as long as the file stays.

**Tests:** `device/folders-one-mac-gone-folders.test.ts › finds a confirmed removal's moved files while another folder holds files that are not text, and holds the rest`, `device/folders-one-mac-gone-folders.test.ts › holds a file that is not text on its own, and takes it in once it can be read`.

### `folder-files/moved-arrival-bytes`

When a file that carries no ID arrives from another directory whose missing-file binding of a file item uniquely identifies it by identity or bytes, a device MUST bind the arriving file to that file item.

**Reason:** a file item's file carries nothing that names its item, so only the other directory's binding can, whatever the file's name. A pull can place a file item at a document name (`.md`, `.markdown` or `.txt`).

**Tests:** `device/folders-one-mac-held.test.ts › takes a file item at a document name moved to another folder as that item, and holds one found in no folder until the person trashes it`.

### `folder-files/moved-arrival-text-note`

When a file at a name other than `.md` or `.markdown` (in any letter case) arrives from another directory whose missing-file binding of a note uniquely identifies it by identity, or by the bytes of a note's file that was at a name other than `.md` or `.markdown`, a device MUST bind the arriving file to that note.

**Reason:** a note at a `.txt` name carries no ID line, so only its identity or its bytes follow it.

**Tests:** `device/folders-one-mac-held.test.ts › takes a file moved in by copy and delete by the bytes the folder it left bound`, `device/folders-one-mac-held.test.ts › follows identical files moved by identity, and makes identical copies new items`.

### `folder-files/moved-arrival-markdown-new`

When a file at a `.md` or `.markdown` name (in any letter case) that carries no ID arrives from another directory, where the file it left was a note bound by identity or bytes or a new note whose ID line was never written, a device MUST admit the arriving file as a new item.

**Reason:** a note's Markdown file carries its ID line, so a Markdown file without one is not that note's file. A `.txt` note moved to another directory as `.md` is a new item there. A new note moved before its ID line is written has no item bound to it, and the directory it left cannot name an item the arriving file belongs to, so the receiving directory admits it with every edit made before and after the move. The directory it left writes the original item's file again where the item holds more than the file showed (`folder-files/moved-new-note-original-written-back`). Otherwise it holds the original item for the person, since the file never carried its ID line (`folder-files/missing-file-held`): `--trash` sends it to the bin, and `--keep --write-back` writes its file again, so both directories hold both items. Every way tried to bind a file that has no ID line yet opened a worse failure than this second item.

**Tests:** `device/folders-one-mac-moves.test.ts › makes a new item of a text note moved to another folder as Markdown, and keeps its words`, `device/folders-one-mac-moves.test.ts › makes a second item of a new note moved before its id line is written, and keeps its edits`.

### `folder-files/moved-new-note-original-written-back`

When a directory has sent a new note as an item but has not written the file's ID line, the file moves to another registered directory, the directory it left finds the file in no directory within the rename grace, and the item, rendered, holds a property the file did not show, a device MUST write the item's file again in the directory it left.

**Reason:** the receiving directory admits the moved file as a new item (`folder-files/moved-arrival-markdown-new`), so the missing file is read as the file of an item that holds more than it showed, as a change made elsewhere is (`folder-files/delete-remote-revives`), not as a deletion of what the file showed. A file with a heading or plain text shows no `title`, and the item holds one the directory took from the file. Both directories then hold both items, each with the words it was sent with, and nothing is held or goes to the bin.

**Tests:** `cli/folder.test.ts › writes back the original item of a new note moved to another folder before its ID line, where the file showed less than the item holds (%s)`.

### `folder-files/moved-file-item-bytes`

When a file item's missing file has unambiguous bytes in a file that carries no ID in another registered directory, a device MUST identify that file as the missing file's move, whatever either file's name.

**Reason:** the directory that file is in takes it as the file item by those bytes (`folder-files/moved-arrival-bytes`), so a delete would trash the item that directory now holds. A note's missing Markdown file is still found only by its identity or its ID line.

**Tests:** `device/folders-one-mac-held.test.ts › takes a file item at a document name moved to another folder as that item, and holds one found in no folder until the person trashes it`.

### `folder-files/moved-binding-kept`

While a missing file is found in another registered directory in a file that carries no ID and that directory would take as the item, or in one that carries the item's ID while the binding has a change to send from there under `folder-files/moved-refused-change` or `folder-files/moved-unsent-change`, that directory’s lists take it, it has not bound it, and it has no file of the item, a device MUST keep the missing file’s binding.

**Reason:** the other directory knows a file that carries no ID as the item only by this binding (`folder-files/moved-arrival-bytes`, `folder-files/moved-arrival-text-note`). Released before that directory scans, the binding cannot name the item there, and a directory whose folder's query still holds the item writes its file again, so the moved file becomes a new item. A file that carries the ID needs the binding only for a change that the item may not have, since the binding alone names the change and the version it was made from. With none, that directory judges the file against the item, as it does any file that names one (`folder-files/id-checkout`). A Markdown file without an ID line is a new item there (`folder-files/moved-arrival-markdown-new`), so its binding is not kept.

**Tests:** `device/folders-one-mac-held.test.ts › keeps one item when a file item both folders hold moves between them and the %s folder scans first`, `device/folders-one-mac-held.test.ts › follows a move by copy and delete, by id and by bytes`, `device/folders-moved-unsent-live.test.ts › keeps the change of a $kind the server refused, and is flagged there, when $first looks first`, `› takes a later version in a $kind that moved with nothing unsent, when $first looks first`.

### `folder-files/moved-awaiting-peer`

While a scan keeps a missing file’s binding under `folder-files/moved-binding-kept`, a pull leaves a missing file unwritten under `folder-files/moved-not-revived`, or another registered directory holds a file that carries the ID of an item this directory has not bound and that directory has not bound the file, a device MUST count the item as `elsewhere`.

**Reason:** a watch pulls at every pass while an item counts as `elsewhere`, so past the rename grace it reads where the scan found the missing file instead of looking in the other directories itself. A quick pass keeps the last scan’s finding until a minute has passed since the last look, and a full pass looks again, so a watch releases the binding within a minute of the other directory binding the file, whatever the folder's full-pass interval (`folder-files/kept-file-looked-again`).

**Tests:** `device/folders-one-mac-moves.test.ts › does not trash a file moved to another folder`, `device/folders-one-mac-held.test.ts › keeps one item when a file item both folders hold moves between them and the %s folder scans first`, `device/folders-one-mac-held.test.ts › follows a move by copy and delete, by id and by bytes`, `device/folders-one-mac-moves.test.ts › makes no second item when another device changes a moved file's item inside the grace`.

### `folder-files/moved-awaiting-peer-no-replacement`

While a scan keeps a missing file’s binding under `folder-files/moved-binding-kept`, or another registered directory holds a file that carries the ID of an item this directory has not bound and that directory has not bound the file, a device MUST NOT write a replacement file.

**Reason:** written anew, the file would make the moved file read as a copy in the other directory.

**Tests:** `device/folders-one-mac-moves.test.ts › does not trash a file moved to another folder`, `device/folders-one-mac-held.test.ts › keeps one item when a file item both folders hold moves between them and the %s folder scans first`.

### `folder-files/moved-not-revived`

While a missing file is found in another registered directory, by its identity, by the ID it carries or as the one file there with its bytes, a device MUST NOT write the missing file again from another device's change.

**Reason:** written again, the file makes the moved file read as a copy in the directory it went to, which then admits it as a second item (`folder-files/cross-folder-copy`). The change still reaches the item, since the moved file merges it once that directory binds it. A file whose folders both hold its item, each with its own file, is not a move (`folder-files/item-in-folders-delete`), and is written back under `folder-files/delete-remote-revives`.

**Tests:** `device/folders-one-mac-moves.test.ts › makes no second item when another device changes a moved file's item inside the grace`.

### `folder-files/move-keeps-item`

When a file bound to an item moves to another registered directory and that directory binds no other file to the item, a device MUST bind the moved file to that item, whether or not the receiving folder's query holds it, except where `folder-files/moved-arrival-markdown-new` or `folder-files/cross-folder-hidden-item` admits the file as a new item.

**Reason:** moving a file preserves its item. If the file later disappears from the receiving directory before the source can identify the move, the source holds the item for the person (`folder-files/missing-file-held`). If the original directory still has a file with the ID, the arriving file is a copy (`folder-files/cross-folder-copy`). If the server hides the item from the receiving directory, that directory admits the file as a new item (`folder-files/cross-folder-hidden-item`).

**Tests:** `device/folders-one-mac-moves.test.ts › does not trash a file moved to another folder`, `device/folders-one-mac-moves.test.ts › keeps one item, and every edit made before and after the move, of a bound file moved to another folder`, `device/folders-one-mac-moves.test.ts › tells a copy into another folder from a move`.

### `folder-files/move-no-second-item`

When a file bound to an item moves to another registered directory, a device MUST NOT admit the moved file as a new item, unless the receiving directory binds another file to the item, or `folder-files/moved-arrival-markdown-new` or `folder-files/cross-folder-hidden-item` admits it.

**Reason:** a second item would hold the person's words twice and leave the first to be trashed with the edits made since. A receiving directory that binds another file to the item holds a copy (`folder-files/cross-folder-copy`). A Markdown file that carries no ID line is no note's file, and its words are kept in the new item. An item the server will not show to the receiving directory is not there to hold the words, so the file becomes a new item.

**Tests:** `device/folders-one-mac-moves.test.ts › keeps one item, and every edit made before and after the move, of a bound file moved to another folder`, `device/folders-one-mac-moves.test.ts › makes no second item when another device changes a moved file's item inside the grace`.

### `folder-files/move-keeps-edits`

When a file bound to an item moves to another registered directory and the moved file stays bound to that item, a device MUST send for the item every edit made to the file before the move and every edit made to it after.

**Reason:** an edit read before the move is sent whether the move came before or after the scan that read it, and the receiving directory reads the edits made after. An edit the directory it left had queued is sent from both directories as one request (`folder-files/moved-unsent-change`), or from that directory alone (`folder-files/moved-unsent-change-kept`). One that the server refused there is sent again by the receiving directory (`folder-files/moved-refused-change`). The move itself makes no item. Where the moved file becomes a new item instead (`folder-files/moved-arrival-markdown-new`, `folder-files/cross-folder-hidden-item`), the edits go to the new item.

**Tests:** `device/folders-one-mac-moves.test.ts › keeps one item, and every edit made before and after the move, of a bound file moved to another folder`, `device/folders-one-mac-moves.test.ts › keeps an edit already queued in the folder a bound file left, and makes no item for the move`.

### `folder-files/moved-refused-change`

When a directory binds a file that moved there from another registered directory, and that directory's binding of the file has a change that the server refused and no change that stays there under `folder-files/moved-unsent-change-kept`, a device MUST send the refused change, other than a tag or link it takes out, from the directory the file is in, on the version that binding says the file was changed from.

**Reason:** the file can hold the only copy of the change. A directory that took the file as one that shows its item would write the item's text over it. The server's answer is then the file's own there, so a change refused again is flagged there (`folder-documents/refused-edit-report`). Until then the directory keeps which fields of the edit the server refused, so it writes nothing over them (`folder-documents/refused-edit-replaced`) and sends a `type`, `tier` or `occurred_at` line in an edit of its own (`folder-documents/refused-line-alone`). A directory keeps its binding until it looks for the file, so where the file has moved on through several, the latest binding says what it was changed from. The file's new directory has no record of its link lines, and takes one of its tag lines only under `folder-files/moved-unsent-change-lines`. Without a record it takes no tag or link out for a line the file lacks (`folder-documents/behind-tags`, `folder-documents/behind-edges`).

**Tests:** `device/folders-moved-unsent-live.test.ts › keeps the change of a $kind the server refused, and is flagged there, when $first looks first`, `› takes a later version in a $kind that moved with nothing unsent, when $first looks first`, `› keeps a refused edit of a moved note while a tag of it waits`.

### `folder-files/moved-unsent-change`

When a directory binds a file that moved there from another registered directory, a device MUST queue there, with the same body and `Idempotency-Key`, each change of the file, with the upload of its bytes, that the other directory's queue holds with no answer or `blocked` `credential_refused` or `awaiting_dependency`, other than one that stays under `folder-files/moved-unsent-change-kept`, a link that waits for another item's create, or a change made behind a write that the directory the file is in already has the answer to.

**Reason:** the change is the file's, and the file can hold the only copy of it. The other directory still sends its own, and the server answers the later of the two from the first one's answer (`items/idempotency-replay`), so neither directory waits for the other and the change is written once. A change sent as a new write would make a conflicted copy of the same words, or put an older value over a newer one. The answer is then the file's where the file is, so a change that the server refuses is flagged there and no text is written over it. Until each directory has its answer, the change waits in both. The server keeps an answer for the credential that sent the request, and for a limited time (`items/idempotency-credential`, `items/idempotency-kept-for`). So where the two directories use different keys, or one of them sends after the server let the answer go, the server can run the change twice: a note then gets a conflicted copy it did not need, or an older value goes over a newer one, which stays in the item's history.

**Tests:** `device/folders-moved-unsent-live.test.ts › keeps both texts where the server refuses a $kind's waiting change after the move, when $first looks first`, `› sends a moved note's text and tags where the first folder's key may not write it, when $first looks first`, `› sends a moved note's edit under one key from both folders, and once another device wrote since`, `› sends the same requests from both folders where the first of a moved note's two edits conflicts`, `› ends with the newest save of a picture saved, moved and saved again before either folder sends, when $first looks first`.

### `folder-files/moved-unsent-change-lines`

When a directory queues an edit of a moved file under `folder-files/moved-unsent-change`, keeps no record of the own-field lines written for the item, and the directory the file left keeps no refusal of a tag or state change of the file, a device MUST judge the file's own-field lines there by the record that the directory the file left keeps.

**Reason:** the directory the file is in has written no line of it, and can hold a newer version than the file shows. Without a record it would take a tag or a `tier` line that the person typed after the move for an old one, and write the file without it. The record names the lines the file had before the change, so a tag that was there and that another device took out since isn't added again (`folder-documents/old-buffer-tags`). The record counts a refused tag or state as sent, so the directory doesn't take it then, and flags the line. Where only a tag, state or link change waits, the directory takes no record either: it can find the file as it would write it, and a record would keep the file when its item leaves (`folder-files/departed-file-removed`).

**Tests:** `device/folders-moved-unsent-live.test.ts › sends a tag and a tier typed in a note after its move, and adds no tag back, where %s`, `› goes when its item is put in the bin, where only a tag of the moved note waited`.

### `folder-files/moved-unsent-change-kept`

If one of the changes to the item that a moved file's former directory still has to send is a create, is `blocked` for another reason than `credential_refused` or `awaiting_dependency`, waits for a write other than those and the upload of its bytes, or was made behind an answer that directory has not yet applied, then a device MUST queue none of them in the directory the file is in.

**Reason:** a write that is `blocked` for another reason goes only once the person releases it, so another directory must not send it unasked. The later changes are made on the answers to the earlier ones, so one sent ahead of them would be another request under its key. They stay with the directory the file left, which sends them as before; its answer is then not the file's, and the directory the file is in can write the item's text over it while the changes wait in the other one's queue. A change made behind a write that the file's directory already has an answer to stays too, since it was not moved onto that answer. A link that waits for another item's create stays there alone.

**Tests:** `device/folders-moved-unsent-live.test.ts › leaves the edits of a moved note with the first folder while one waits for the person`.

## Another directory's files

### `folder-files/cross-folder-copy`

When a file’s ID already appears in a registered directory that follows another `system.folder` and the receiving directory already binds that item or its query excludes the item, a device MUST admit the arriving file as a new item.

**Reason:** Two directories that follow the same `system.folder` can both keep a file after the shared query stops matching its item (`folder-files/unmatched-same-folder-kept`), so a file returned from one to the other is read under `folder-files/narrowed-arrival-read`.

**Tests:** `device/folders-one-mac-moves.test.ts › tells a copy into another folder from a move`, `› reads a file returned to a narrowed directory while a directory of %s has the item's file`.

### `folder-files/cross-folder-member-adopted`

When a file arrives with an ID held by the receiving folder’s query and that directory has no file for the item, a device MUST bind the arriving file to the existing item.

**Tests:** `device/folders-one-mac-held.test.ts › takes a copy into a folder that holds the item and has no file of it as the item's file`.

### `folder-files/cross-folder-item-read`

When a file arrives with an ID held only by another directory’s copy and no file elsewhere still carries it, a device MUST read and pin the item from the server before binding it as the same item.

**Tests:** `device/folders-one-mac-moves.test.ts › does not trash a file moved to another folder`, `device/folders-one-mac-held.test.ts › gives a fresh id to a moved file whose item the server will not show, and pins one it shows`.

### `folder-files/cross-folder-hidden-item`

When the server will not show the item named by a moved file’s ID, a device MUST admit the file as a new item.

**Tests:** `device/folders-one-mac-held.test.ts › gives a fresh id to a moved file whose item the server will not show, and pins one it shows`.

## A file another directory holds

### `folder-files/copy-holds-bound`

Where a folder's copy has a query, a device MUST hold every item that a file of the folder is bound to, whether or not the query takes the item.

**Reason:** a scan of another directory on the same machine tells a file moved from this directory by whether this directory's copy holds the file's item.

**Tests:** `device/folders-copy-shrink.test.ts › keeps an item a file is bound to when an event takes it out of the query`.

### `folder-files/narrowed-arrival-read`

Where a folder's copy has a query, when a scan finds a file whose `marfa_id` names an item the copy does not hold, the server holds that item for the folder's key, and no registered directory that follows another `system.folder` has a file carrying that `marfa_id` (`folder-files/cross-folder-copy`), a device MUST judge the file against that item as `folder-files/id-checkout` gives, not make it a new item, unless the file is at the path of a file bound to another item or carries that file's identity (`folder-files/id-line-names-other-note-judged-here`).

**Reason:** a narrowed copy leaves out items the folder does not show, so a file restored from a backup, copied from another Mac or moved from a directory that is not registered can name an item the server holds. A new item would duplicate it under another id.

**Tests:** `device/folders-copy-shrink.test.ts › keeps the file as a conflicted copy of the item its id names, not as an edit or an unrelated item`, `› sends the same file as an edit from a copy that is not narrowed`, `device/folders-one-mac-moves.test.ts › reads a file returned to a narrowed directory while a directory of %s has the item's file`.

### `folder-files/narrowed-arrival-read-batched`

Where a folder's copy has a query, when a scan finds several files whose `marfa_id` names an item the copy does not hold, a device MUST read those items together, at most 100 ids to each bulk read by id.

**Reason:** a folder restored from a backup can hold thousands of such files, and a read for each would make a pass as slow as thousands of requests in a row.

**Tests:** `device/folders-copy-shrink.test.ts › reads the ids a pass names together and asks again only once a file changes`.

### `folder-files/narrowed-arrival-read-once`

Where a folder's copy has a query, when the server has answered that it shows no item a file's `marfa_id` names, a device MUST NOT read that item again for the file until the file's bytes or its `marfa_id` change.

**Reason:** a file that waits unbound, held by the addition threshold say, is met by every pass, and reading its item again each time would repeat a request whose answer has not changed.

**Tests:** `device/folders-copy-shrink.test.ts › reads the ids a pass names together and asks again only once a file changes`.

### `folder-files/arrival-looked-again`

While a file waits, unbound, in a directory that a watch follows because a read that says which item it is failed, a device MUST look at the file again no later than one minute after its last look, whatever the folder's full-pass interval.

**Reason:** the server's return raises no file event where the file is. The first look comes after two seconds and each later one after twice as long, so a short wait ends soon and a long one costs little.

**Tests:** `device/folders-moved-unsent-live.test.ts › is taken by a watch within a minute of the server answering for its item`.

### `folder-files/narrowed-arrival-malformed-id`

Where a folder's copy has a query, when a scan finds a file whose `marfa_id` is not an item ID, a device MUST judge the file as one whose `marfa_id` names no item (`folder-files/id-unknown-new`), without reading the server for that ID.

**Reason:** the server refuses a whole bulk read by id when one ID in it is malformed, so asking for it would hold every other file in its page back on every pass.

**Tests:** `device/folders-copy-shrink.test.ts › sends a file whose id line is malformed as a new item and still reads the other files' ids`.

### `folder-files/other-directory-file-kept`

When a folder's query holds an item without a file and another registered directory on the machine holds a file of that item, a device MUST NOT move, copy or remove that directory's file.

**Reason:** that file is the other directory's, and only that directory can tell whether it holds an edit not yet sent, whether its sync is paused, or whether the file is its last local copy of the item. The folder writes a file of its own instead, and the person removes a duplicate with `marfa folders unmatched --remove`.

**Tests:** `device/folders-one-mac-moves.test.ts › writes its own file of an item another folder keeps unmatched, and leaves that folder's file where it is, %s hearing first`, `device/folders-one-mac-held.test.ts › keeps a file in the folder an item left by a tag when the folder that wrote its own file drops the item by %s, and sends no delete`, `› writes the server's bytes, and leaves an edit the folder an item left has not read in its file, when another folder comes to hold the item`, `› sends an edit queued in the folder an item left, and keeps it on disk, when the folder holding the item writes its own file`, `› moves no file out of a paused directory when another folder comes to hold its item`, `device/folders-one-mac-moves.test.ts › writes its own file, and leaves the other directory of the folder its file, when a widened query brings an item back`, `› writes a note and its attachment of its own when the note moves to another notes folder, and the folder it left keeps both, %s hearing first`, `› keeps a file %s a note while another folder on the Mac holds the file, and writes nothing again`.

### `folder-files/moved-out-of-query-kept`

When a person moves a folder's file into another registered directory whose query does not hold the item, a device MUST leave the file in that directory.

**Reason:** Moving the file changes where the person keeps it without changing which queries hold its item.

**Tests:** `device/folders-one-mac-moves.test.ts › keeps a file moved to a folder that does not hold its item there, unmatched, and the folder it left writes its file again and keeps its placement`, `cli/folder.test.ts › keeps a note's file in the folder it was moved into when that folder's query leaves the note out by %s, and the folder it left writes its file again`.

### `folder-files/moved-out-of-query-written-again`

When a person moves a folder's file into another registered directory whose query does not hold the item, that directory has bound the file with the bytes the folder the file left last agreed with the server, and the rename grace has passed, a device MUST write the item's file again in the directory the file left while that folder's query holds the item.

**Reason:** the item still belongs in the folder the file left, and with no file there it would show in no directory whose query holds it. A moved file whose bytes changed in the other directory is one the scan of the folder it left cannot yet tell from a deletion, which #3570 covers.

**Tests:** `device/folders-one-mac-moves.test.ts › keeps a file moved to a folder that does not hold its item there, unmatched, and the folder it left writes its file again and keeps its placement`, `cli/folder.test.ts › keeps a note's file in the folder it was moved into when that folder's query leaves the note out by %s, and the folder it left writes its file again`.

### `folder-files/departure-kept-beside-other`

When an item leaves a folder's query for a reason other than its state and a registered directory that follows another `system.folder` holds a file of the item, a device MUST NOT remove this folder's file of the item on that account.

**Reason:** no device can tell from the copies on one machine that the other directory's file will stay, so a removal here could take the person's last local copy. A file the folder no longer holds is listed as `unmatched`, and the person removes a duplicate with `marfa folders unmatched --remove`. A file the folder still holds as an attachment stays bound.

**Tests:** `device/folders-one-mac-moves.test.ts › keeps both folders' files as unmatched when one change drops the item from both, %s pulling first`, `› keeps a departing file as unmatched beside another folder's file of the item until the person removes it`, `› writes its own file of an item another folder keeps unmatched, and leaves that folder's file where it is, %s hearing first`, `› writes a note and its attachment of its own when the note moves to another notes folder, and the folder it left keeps both, %s hearing first`, `device/folders-one-mac-held.test.ts › keeps a file in the folder an item left by a tag when the folder that wrote its own file drops the item by %s, and sends no delete`.

### `folder-files/unmatched-missing-not-rewritten`

When a bound unmatched file is missing from disk, a device MUST leave the missing file for the scan’s deletion journal rather than recreate it during a pull.

**Tests:** `device/folders-contract-b.test.ts › does not count a missing unmatched file as put back when restoring a removal`.

### `folder-files/item-in-folders-editable`

When two folder queries hold one item, a device MUST keep each directory’s bound file editable through that directory’s own queue.

**Tests:** `device/folders-one-mac-gone-folders.test.ts › keeps two folders' files for one item editable`.

### `folder-files/item-in-folders-delete`

When the person deletes either of two files whose folders both hold the item, a device MUST NOT take the other directory’s file as the deleted file’s move.

**Reason:** each folder holds its own file of the item, so the other file is not this one moved. The other folder’s copy holds the item, so the device cannot tell the delete from a move into a folder that later lets the file go, and holds it for the person (`folder-files/missing-file-held`).

**Tests:** `device/folders-one-mac-gone-folders.test.ts › keeps two folders' files for one item editable`, `device/folders-one-mac-held.test.ts › holds a file item deleted where both folders hold it, and trashes it once the person says so`.
