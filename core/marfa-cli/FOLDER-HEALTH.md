# Read remote folder health

Run `marfa folders health FOLDER_ID` to read the server's latest reports from the sign-ins and local copies following a folder. The command needs read access to the folder's `system.folder` item. Add `--json` for the complete response.

Each local directory has its own opaque folder store ID. Two directories can follow the same folder through the same sign-in and still report separately. The server records the canonical sign-in that submitted each report.

A receipt time and its age describe when the server received a report. They do not establish whether a copy is reachable now. Ended sign-ins retain readable historical reports and do not contribute to current totals. The command prints "at least" when the server reports saturated totals.

## What a report means

- `last_success_at` is the last confirmed complete sync that reached the server, finished catching up and pulling, and had no pending files, paused removals, or blocking problems. It remains unchanged after an offline scan or incomplete sync. A watch uses its existing event follow as catch-up evidence.
- `pending_uploads` counts distinct files with local changes waiting to be scanned or sent, including current dead writes, rather than queued operations. Only a later write of the same effects that the server took, whether it accepted it, merged it or kept it in a conflicted copy, supersedes dead work. Partial replacements leave unresolved effects held; item merge-mode null values do not replace a property, while edge null values are stored. Covered effects stay superseded after clearing answered writes or restarting. Explicitly releasing the dead write restores its original effects under a new attempt key.
- `pending_downloads` counts known files whose latest completed pull could not materialize them. A failed pull preserves the previous observation. The count does not describe server changes a disconnected copy has not seen.
- `paused_removals` counts paused removals from disk and from the server separately from conflicts.
- `first_sync_waiting` says that the person has not confirmed the initial content sync.
- `problems` contains current counts under a closed set of safe codes. A conflict counts while a local conflicted copy remains tagged `conflicted-copy` and linked through `derived-from`; keeping its bytes after resolving that marker does not keep the count.
- `problems` can also hold `unwatched` and `paused`. `unwatched` counts the directories a watch of the folder's directory cannot register with the system's file watch, as when the system's limit of watches is used up. A change inside one is not heard as it happens, so while the count stands the watch reads those directories again on a short interval. It is absent once every directory is registered. `paused` has a count of 1 while the person has paused the directory's sync with `marfa folders pause`, and is absent once `marfa folders resume` runs. Either one keeps `last_success_at` from moving.
- `unavailable` in `problems` has a count of 1 while the last read of the folder's changes, or the last drain of its writes, got no usable answer from the server. A failure of the computer's own, such as a full disk, does not count.

An unreadable directory counts once under `unreadable`. Files flagged as unreadable beneath that directory do not count again. Directly unreadable files count separately. A directory that disappears during inventory counts as one `held_file` problem. Each file that `marfa folders status` flags as `unsure`, including one beneath an unreadable directory, also counts as one `held_file`. These are missing files whose delete the device holds because it cannot tell it from a move into another folder, or because the place it was last read at cannot be read: it or a directory on its path became a symbolic link, or its volume is not mounted there. Each counts until its hold ends or the person trashes or keeps it with `marfa folders held`, also while another item's file stands at its path, and a pass that cannot read its directory does not end it. A delete held for folders the registry no longer lists also ends once the person runs `marfa folders forget` on the directory of each folder it waits on and the next pass decides it again, unless a release before the one that added `folders forget` held it. The status gives the reason Marfa held the deletion. Each file flagged as `conflict` counts as one `held_file` until the person settles it, as with `marfa folders conflicts`, and each file flagged as `uncopied` until a push sends its text to a new conflicted copy. Each document flagged as `attachment` counts as one `held_file` until the device has read its attached file from the server, or the server answers that it does not hold the file or will not show it.

Intentional package exclusions are not inventory failures. An incomplete inventory prevents a new full-success time, retains prior known upload counts, and can increase them for newly observed pending files. Those retained counts are observations, not a complete current inventory. A complete readable inventory recomputes the counts and clears resolved directory problems.

Reports contain no local paths, file contents, item IDs, hashes, or raw error messages.

## Delivery

`folders push` makes a bounded reporting attempt after its content work, and so do `folders pause` and `folders resume`. A command that sends no report, such as `folders pull`, records on this computer whether the server gave a usable answer, and the next run that sends a report carries it. `folders watch` sends reports independently of content passes, on meaningful changes and its regular full pass. A reporting failure does not stop content sync or clear a content problem.

The local store keeps the newest pending report and its sequence before sending it. A restart retains that report. New observations replace older pending observations; a retry sends the exact payload captured for that attempt. An obsolete receipt cannot remove a newer pending report. A copy restored from an older backup refreshes its local observation and allocates a sequence above the server's last receipt.

Reporting uses the already confirmed server origin and the credential content sync currently holds. It does not initiate credential renewal; a refused report waits for content sync to renew the credential. The remote `folders health` command uses the CLI's usual renewal behavior.

Attaching a directory requires writing its `in-folder` placements. An already bound copy can report with read access to the folder, including when a content write is refused.

## A removed directory

`folders remove` asks the folder's own server, the one the directory was hydrated from, to drop the directory's report before it deletes the directory's state. It sends the request with the credential the command names for that server, or else the one kept for it, and never with a credential named for another server. If the server refuses an expired token, it renews the sign-in and sends the request again. It removes the directory whatever the server answers. The output says `withdrawn` when the server holds no report of the copy anymore, so the copy no longer counts in the folder's totals or in attention. It says `kept`, with the reason and the command that withdraws the report (`marfa folders withdraw FOLDER_ID COPY_ID`), when the server cannot be reached, when another Marfa instance answers at its address, or when a report of the copy from another sign-in that still stands remains. A sign-in can withdraw its own reports of a copy, and a credential that can write the folder's `system.folder` item can withdraw every sign-in's report of it; the answer's `remaining` counts the reports that stay.

When the directory's state is already gone, `folders remove` only takes the directory off the folder registry. It cannot ask the server, so its output names the folder and the copy the registry listed, and the `marfa folders withdraw` command for them.

Withdraw only a copy that is gone. A withdrawn copy that a watch follows reports again at its next full pass. A paused copy reports again only once it is resumed, a copy whose first sync waits only at its next `folders push`, and a copy stopped because its server was restored never does.
