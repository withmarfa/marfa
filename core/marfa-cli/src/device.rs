use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use clap::{Args, Subcommand};
use marfa_core::{
    Attachment, Core, Draft, EdgeDraft, EdgeEdit, Edit, ListFilters, SearchFilters, Sort, TagsWrite,
};

use crate::commands::StateFilter;
use crate::commands::items::TransitionState;
use crate::error::{CliError, Exit};
use crate::interrupt::{stop_after, stop_on_interrupt};
use crate::output::{self, printable};
use crate::remote::{Named, Session, renewing};
use crate::values::{
    ItemState, SliceTier, SortDirection, Tier, edges, item_properties, parse_sort_field, properties,
};

#[derive(Debug, Args)]
pub struct DeviceArgs {
    /// The working copy's database file.
    #[arg(
        long,
        global = true,
        env = "MARFA_DB",
        value_name = "PATH",
        hide_env_values = true
    )]
    pub db: Option<PathBuf>,

    /// Open the store to read only: never claim the writer role, never
    /// write, and refuse a path where no store has been made.
    #[arg(long, global = true)]
    pub reader: bool,

    #[command(subcommand)]
    pub command: DeviceCommand,
}

#[derive(Debug, Subcommand)]
pub enum DeviceCommand {
    /// Replace the local copy with the declared types at one tier, or both.
    ///
    /// A hydration that stopped before it finished carries on from the page
    /// it had reached when run again for the same slice. It starts again
    /// from the first page, and says why, when another instance answers, the
    /// key's reach, the slice or the catalog has changed since, the server's
    /// event log no longer holds the point it started from or ends before
    /// it, or the server refuses the page cursor it kept. It also starts
    /// again after an upgrade that left items to read again.
    ///
    /// A copy whose cursor the server's event log no longer holds, or that
    /// an upgrade left with items to read again, is filled again in place
    /// for the same slice, server and key: it keeps answering, marked stale, and takes writes to the items it holds,
    /// new ones and restores, which wait to be sent, until the hydration finishes and
    /// removes the items the server no longer lists. Any other hydration
    /// empties the copy first. Until the copy is whole, a write to an edge is
    /// refused `hydration_incomplete`, since a page still to arrive could
    /// bring the server's edge in place of the one the write was made
    /// against.
    Hydrate {
        /// A type identifier, repeatable, such as core.note, or `*` alone for
        /// every type but the hidden ones (`system.*` and `app.*`), hydrated in one pass without reading the
        /// catalog first.
        #[arg(long = "type", required = true, value_name = "TYPE")]
        types: Vec<String>,
        /// The tier to hold the slice at, or `all` for both.
        #[arg(long)]
        tier: SliceTier,
        /// An edge type to hold whole: every edge of it the key reads,
        /// whichever ends the copy holds. Repeatable.
        #[arg(long = "edge-type", value_name = "TYPE")]
        edge_types: Vec<String>,
        /// Fill only a stale copy, and only in place. Where
        /// the instance, the key's reach or the slice has changed, the
        /// server was restored to an earlier point, or the copy is not
        /// waiting to be filled again, the hydration is refused
        /// copy_expired with the reason before it changes anything, and the
        /// copy, its queue and its files stay as they were. Where the
        /// server refuses the key or its reach, the stale copy still ends,
        /// keeping the queue: `device status` then shows its hydration as
        /// expired, where a refused fill leaves a stale copy stale.
        #[arg(long)]
        in_place_only: bool,
    },
    /// Fill the copy again in place over the slice it holds, keeping its
    /// queue, its files and its pins.
    ///
    /// Use it to read every item again on a copy that is current, where a
    /// `hydrate` would empty the copy first. It asks the server first, so a
    /// server that cannot be reached or refuses the key leaves a current
    /// copy as it was. From then on the copy keeps answering, marked stale,
    /// until a fill completes, or until the server refuses the key or its
    /// reach, which expires the copy. One that stopped before it finished is
    /// carried on by the next `refill`, or by a `hydrate` of the same slice.
    ///
    /// It never empties the copy. Where it finds, before it begins, that the
    /// instance or the key's reach has changed, or the server was restored to
    /// an earlier point, it is refused copy_expired with the reason, and the
    /// copy stays as it was.
    /// A copy never hydrated, part way through its first hydration or
    /// expired is refused: hydrate it. It registers no declared type.
    Refill,
    /// Hold one item by id whatever the slice says of it, read now and kept
    /// current, even after it leaves the slice.
    Pin {
        /// The item id.
        id: String,
    },
    /// Stop holding an item by id; one the slice does not take goes.
    Unpin {
        /// The item id.
        id: String,
    },
    /// Apply every event since the last hydrate or catch-up.
    #[command(name = "catch-up")]
    CatchUp,
    /// Hold the event stream open and apply each event as it arrives,
    /// printing a line for each that changed the copy.
    ///
    /// On a copy never hydrated, or whose hydration was interrupted, it
    /// waits for a hydration and asks the server nothing, as an app's follow
    /// does. This process holds the store until it ends, so no other can
    /// hydrate it meanwhile: hydrate first. An expired copy is refused.
    ///
    /// When the server is reachable again after it was lost, it drains the
    /// queue once if writes wait, and prints `queue.drained` with what the
    /// drain did, or `queue.not_drained` with why it did not. When its fill
    /// leaves a held table whole or finds it past the cap, it prints
    /// `table.filled` with the item and the table.
    Follow {
        /// Stop after this many seconds; without it, follow until
        /// interrupted. Either way it ends with its report.
        #[arg(long = "for-seconds", value_name = "SECONDS")]
        r#for: Option<u64>,
    },
    /// Hold the store's watch open and print a line for each change, as a
    /// held stream of an app does: what `follow` prints, and, with
    /// `--reader`, a line for each save another process makes.
    ///
    /// The watch is the one an app's listeners share, so a hydration or
    /// catch-up an app calls would take its stream and give it back. This
    /// process holds the store on a writer handle, so none can run meanwhile.
    /// A reader watches local saves without hydration or server
    /// contact. A writer on a never-hydrated or interrupted copy waits for
    /// hydration and prints a hint to hydrate first. When the watch
    /// fails, it prints `watch.failed` and ends with that error, since nothing
    /// in this process would start it again. Each time the server is reachable
    /// again after it was lost, or after a drain left a write undelivered,
    /// it drains the queue once where writes wait.
    Watch {
        /// Stop after this many seconds; without it, watch until
        /// interrupted.
        #[arg(long = "for-seconds", value_name = "SECONDS")]
        r#for: Option<u64>,
    },
    /// Print a line each time another process saves to the store. Opens it
    /// to read, with or without `--reader`, so watching never takes the
    /// writer's place.
    Changes {
        /// Stop after this many seconds; without it, watch until
        /// interrupted.
        #[arg(long = "for-seconds", value_name = "SECONDS")]
        r#for: Option<u64>,
    },
    /// The items, edges and tables that changed in the copy since a cursor
    /// this command printed, and the cursor to pass next.
    ///
    /// Without `--since`, with a cursor from another store, from beyond what
    /// the copy recorded, from before a change to the types or from before
    /// a removed edge the copy no longer records, or where more than
    /// `--most` items, edges or tables changed, it names none and answers
    /// `everything: true`: read the whole copy again. An item is named where
    /// its own content, tags, edges, pin or a queued write to it changed; one whose
    /// body links read differently only because another item changed is
    /// not. A table is named where its state or rows changed. Refused `hydration_incomplete` while a hydration is part way or
    /// the copy is stale. Take the cursor before reading what it covers, and
    /// keep the earlier cursor until that read succeeds.
    Changed {
        /// A cursor an earlier run printed.
        #[arg(long, value_name = "CURSOR")]
        since: Option<String>,
        /// The most items, and the most edges, to name before answering
        /// `everything` instead.
        #[arg(long, default_value_t = 1000)]
        most: u32,
    },
    /// Read items from the local copy.
    Items {
        #[command(subcommand)]
        command: ItemsCommand,
    },
    /// Folders' settings: read from the copy, written through the folder
    /// operations.
    Folders {
        #[command(subcommand)]
        command: DeviceFoldersCommand,
    },
    /// Views and their groups, read from the local copy.
    Views {
        #[command(subcommand)]
        command: DeviceViewsCommand,
    },
    /// The tables the copy holds: which an app holds, and how each fills.
    Tables {
        #[command(subcommand)]
        command: DeviceTablesCommand,
    },
    /// A table's rows, read from the copy where it holds the table whole and
    /// from the server otherwise; `held` says which.
    Rows {
        #[command(subcommand)]
        command: DeviceRowsCommand,
    },
    /// Full-text search over the local copy, best match first.
    ///
    /// Without `--view`, while a hydration fills the copy or after one was
    /// interrupted, the search covers the items that have arrived and says
    /// it is partial. Once the copy is stale, and until a hydration has
    /// filled it again, the search covers the items the copy holds and says
    /// it is stale. Each is said on
    /// standard error, and under --json as `completeness`, `partial`,
    /// `stale` or `complete`, beside `data`, which holds the hits, and
    /// `next_cursor`. With `--view`, a copy that is not whole is refused.
    Search {
        /// Words to look for, matched as the server matches them: all must
        /// match, the last as a prefix, and a query in double quotes is a
        /// phrase.
        #[arg(allow_hyphen_values = true)]
        query: String,
        /// A state to answer; repeat it for more. `any` is every state, and is
        /// given alone. Unset answers the active state.
        #[arg(long)]
        state: Vec<StateFilter>,
        /// A type identifier, with its subtypes; repeat it for more, up to ten.
        /// To find a hidden item (`system.*` or `app.*`), name its type or a hidden ancestor exactly.
        #[arg(long = "type", value_name = "TYPE")]
        type_: Vec<String>,
        /// Only hits at this tier.
        #[arg(long)]
        tier: Option<Tier>,
        /// Hits must carry every tag given.
        #[arg(long = "tag", value_name = "TAG")]
        tags: Vec<String>,
        /// Only hits stamped with this source.
        #[arg(long)]
        source: Option<String>,
        /// Exclusive lower bound on the item's own time, RFC 3339.
        #[arg(long = "occurred-after", value_name = "TIME")]
        occurred_after: Option<String>,
        /// Exclusive upper bound on the item's own time, RFC 3339.
        #[arg(long = "occurred-before", value_name = "TIME")]
        occurred_before: Option<String>,
        /// Inclusive lower bound on the time the item was last changed, RFC 3339.
        /// Hits stay in the order of their rank.
        #[arg(long = "updated-after", value_name = "TIME")]
        updated_after: Option<String>,
        /// Exclusive upper bound on the time the item was last changed, RFC 3339.
        #[arg(long = "updated-before", value_name = "TIME")]
        updated_before: Option<String>,
        /// An expression in the server's listing grammar, answered as the
        /// server answers `filter`; a `backref` condition is refused unless the copy holds its edge type whole.
        #[arg(long, value_name = "EXPR")]
        filter: Option<String>,
        /// An IANA time zone for dates relative to today in the filter or the
        /// view's filter, such as `today-7`; otherwise use the device's zone.
        #[arg(long, value_name = "ZONE")]
        time_zone: Option<String>,
        /// Only this item and what it reaches along `parent-of` edges.
        #[arg(long, value_name = "ID")]
        beneath: Option<String>,
        /// How many hits at most.
        #[arg(long, default_value_t = 20)]
        limit: usize,
        /// Only what this view's query selects; refused with a reason where
        /// the copy cannot answer the query whole.
        #[arg(long, value_name = "ID", conflicts_with_all = ["state", "type_", "tier", "tags", "source", "occurred_after", "occurred_before", "updated_after", "updated_before", "filter", "beneath"])]
        view: Option<String>,
    },
    /// Every queued write, the body it carries and what became of it.
    Queue,
    /// Send what the queue holds and record what came back.
    ///
    /// One pass. Before its first row write for a table the copy holds
    /// whole, it applies every event the server's stream holds, so a clash
    /// with another writer's change is told; writes queued ahead go first.
    /// Where the stream cannot be read, or 5 seconds pass first, it sends the
    /// write and judges it by what the copy has applied, as it judges every
    /// later row write in the pass.
    /// A write that met a network rather than an answer is left
    /// where it was, uncounted, for the next drain. A write that has met one
    /// in three drains in a row, no two more than 15 minutes apart and the
    /// first at least five minutes ago, is tested: the drain sends the write
    /// that does not depend on it and was sent least recently, one never sent
    /// first. If the server answers that write, the drain sends the tested
    /// write once more, and if that meets one again it is set aside as
    /// failing_alone and the drain carries on. If the write sent to test it
    /// meets one too, cannot be sent, or the tested write is answered,
    /// nothing is set aside. A device that drains less often than every 15
    /// minutes never sets a write aside.
    Drain,
    /// Clear the writes the server has answered.
    ///
    /// A queue nobody empties makes every later write slower. Blocked and
    /// dead writes stay, because a caller may still release them, and so does
    /// a refused write that carried content, until it is discarded.
    ///
    /// With `--id`, only the writes named are cleared, under the same rules,
    /// and every other answered write stays. An id that names no write, or
    /// one not answered, is ignored.
    Forget {
        /// A write to clear, by its queue id. Repeatable.
        #[arg(long = "id", value_name = "ID")]
        ids: Vec<String>,
    },
    /// Take a refused write out of the queue, with the content it carried.
    ///
    /// The one way a refused create, edit, metadata, extension or edge
    /// write leaves the queue. A write still waiting on it keeps it, but for
    /// a create refused onto an item its natural key names that no read has
    /// found: discarded, that create takes its item out of the copy, and the
    /// writes waiting on it are refused unsent, each kept with its content.
    /// A row write goes with every write sent in its batch.
    ///
    /// In a synced directory, a discard also lets go of what the file holds and
    /// the server refused: the next pull writes the item over the file, or
    /// removes the file where its item has left the folder.
    Discard {
        /// The refused write to discard.
        #[arg(value_name = "ID")]
        id: String,
    },
    /// Send a blocked, dead or unsent refused write again.
    ///
    /// A write blocked `awaiting_dependency` is settled once the write it waits
    /// behind is answered or withdrawn, never by this command. A released write
    /// goes under the idempotency key it holds: a row write goes again with
    /// every write sent in its batch, as they went, under the batch's key, and
    /// an undo under its own. One blocked `key_spent`, `conflict_unresolved`
    /// or `ancestor_unavailable` goes under a fresh key instead. A write
    /// blocked `server_restored` was never sent: the copy queued it to put
    /// back what the server lost when it was restored to an earlier point. A
    /// write blocked `record_unread` whose copy is now built from another
    /// instance than the one it was made for, or that was made for one the
    /// device cannot tell, is held `instance_changed` instead, and goes only
    /// when released again.
    Release {
        /// The queued write to release.
        #[arg(value_name = "ID", required_unless_present = "reason")]
        id: Option<String>,
        /// Release the named write only if it is blocked for this reason. Omit the ID to release every write blocked for this reason.
        #[arg(long, value_name = "REASON", value_parser = blocked_reason())]
        reason: Option<marfa_core::BlockedReason>,
    },
    /// Take a write that is `dead`, or blocked `key_spent`,
    /// `ancestor_unavailable`, `conflict_unresolved`, `failing_alone`,
    /// `instance_changed`, `record_unread` or `server_restored`, out of the
    /// queue without sending it, and put the copy back to what the server
    /// holds.
    ///
    /// A write released from `server_restored` that waits behind another,
    /// blocked `awaiting_dependency`, can still be withdrawn until it is sent.
    ///
    /// A release sends a write again on the version it already names, but a
    /// delete or an edit of an edge, released by its ID, on the version its
    /// refusal showed. Any other write blocked `conflict_unresolved` is
    /// refused the same way each time, and one blocked `ancestor_unavailable`
    /// too, unless the credential it is sent with has come to read the
    /// snapshot it names. A write blocked `key_spent` goes again only under a
    /// fresh key. A `dead` write has failed five times in a way that counts.
    /// The writes held for the withdrawn write are refused unsent; the writes
    /// queued behind it that do not wait for it go as they stand. A row write
    /// goes with every write sent in its batch.
    ///
    /// Prints the id of every write withdrawn. With `--json` it answers the
    /// list of those ids, which is empty where nothing was withdrawn.
    Withdraw {
        /// The queued write to withdraw.
        #[arg(value_name = "ID")]
        id: String,
    },
    /// What the local copy holds and where it came from.
    ///
    /// While a hydration fills the copy, the report also gives the items its
    /// listings have brought, `items_listed` under --json, and the items the
    /// server counted for the slice when the hydration started, where it
    /// counted them, `items_expected`. Set the first against the second to
    /// show how far it has come; the item count also holds pinned items and
    /// writes still waiting.
    ///
    /// The hydration is `never`, `in_progress`, `complete`, `stale` or
    /// `expired`. A stale copy is one the server's event log no longer
    /// reaches, or one an upgrade left with items to read again: it answers
    /// reads marked stale and takes writes, but not to
    /// edges, until a hydration has filled it again in place, and stays
    /// stale while that hydration runs. An expired copy refuses reads and writes until a
    /// hydration, which empties it first.
    ///
    /// `synced_at` is when the copy last finished a pull from the server
    /// without error, from this device's clock: a hydration or catch-up that
    /// completed, or a follow at the head of the event log, which records it
    /// at most every 30 seconds. A pull that fails or ends part way leaves it
    /// as it was, and a hydration that empties the copy removes it, while one
    /// that fills a stale copy in place keeps it until that hydration
    /// completes.
    Status,
    /// Read every page of the store, check each index against its rows, and
    /// refuse one SQLite cannot read store_damaged, naming it and how many
    /// writes its queue holds that the server has not taken, or that its
    /// queue cannot be read whole.
    ///
    /// It reads the whole file, so it takes longer the larger the store. It
    /// changes nothing, and is refused reading_handle while another process
    /// holds the store's writer role.
    Check,
    /// Set aside a store SQLite cannot read, and make a new one in its place
    /// that carries every write its queue lets be read.
    ///
    /// The damaged store and its logs move to `PATH.damaged-N` beside it (beside
    /// the file a symbolic link at `PATH` leads to), for the first N no file holds, and are never deleted. Each write carried
    /// keeps its id and idempotency key, its body, its base version, its
    /// verdict and the instance it was made for, and the new store keeps the server and instance the old one
    /// was built from and the bytes kept beside the store. The answer counts
    /// the writes carried that the server has not taken and the writes it
    /// could not read, names each of those by id where it can, and says
    /// whether the whole queue was found. Where it could not read every
    /// write, every record of how one is sent, or every record of the bytes
    /// an earlier set-aside keeps, every byte kept beside the store as it was
    /// set aside stays until the store set aside is removed or moved from
    /// where the set-aside put it.
    ///
    /// The new store holds no copy: hydrate it, and then drain, to send what
    /// it carries; a drain before then sends nothing. A hydration from
    /// another instance than the one a carried write was made for holds it
    /// blocked instance_changed until released, and a carried write whose
    /// record of how it is sent does not read is held blocked record_unread
    /// until released. A store that opens as it
    /// is, or a folder's store, is refused invalid. A set-aside that stopped
    /// part way is finished by running it again, and until then the store is
    /// refused store_damaged.
    #[command(name = "set-aside")]
    SetAside,
    /// List each write the store holds that the server has not taken, with
    /// its kind, item and body, whatever build made the store.
    ///
    /// For a store refused wrong_schema, whose writes only the build that
    /// made it can send. It changes nothing, and is refused reading_handle
    /// while another process holds the store's writer role.
    Unsent,
    /// The item types the copy holds, read from it alone, the ones an app
    /// declares for it, and the server's.
    Types {
        #[command(subcommand)]
        command: TypesCommand,
    },
    /// The edge types the copy holds, read from it alone, and the server's.
    #[command(name = "edge-types")]
    EdgeTypes {
        #[command(subcommand)]
        command: CatalogCommand,
    },
    /// Edges between items, each its own write.
    Edges {
        #[command(subcommand)]
        command: EdgesCommand,
    },
    /// Tags on an item, each its own write.
    Tags {
        #[command(subcommand)]
        command: TagsCommand,
    },
    /// An item's extension namespaces, each its own write.
    Extensions {
        #[command(subcommand)]
        command: ExtensionsCommand,
    },
    /// Blobs' bytes: uploaded as queued writes, fetched when asked for and
    /// kept within a budget.
    Blobs {
        #[command(subcommand)]
        command: BlobsCommand,
    },
}

#[derive(Debug, Subcommand)]
pub enum BlobsCommand {
    /// Hold a file's bytes beside the store and queue their upload.
    Put {
        /// The file to upload.
        file: PathBuf,
        /// The MIME type to send them under; the default comes from the
        /// file's extension.
        #[arg(long)]
        mime_type: Option<String>,
    },
    /// Print where a blob's bytes are held, fetching them first where the
    /// store does not hold them yet.
    Get {
        /// The blob's hash, `sha256:<hex>`.
        hash: String,
    },
    /// Show or change how many bytes of fetched files the store keeps.
    Budget {
        /// A byte count, `keep-all` to keep every file fetched, or `default`
        /// for the larger of 2 GiB and a tenth of the volume, held to what
        /// leaves a twentieth of the volume free and never below 256 MiB.
        /// Omit it to show the budget in force. Setting one also removes
        /// files to fit it, and reports the bytes removed.
        value: Option<String>,
        /// Remove files larger than the budget, then the files read longest
        /// ago, until the budget holds, and report the bytes removed.
        #[arg(long)]
        trim: bool,
    },
    /// Fetch the files attached to items the store holds that it does not
    /// hold yet, smallest first, resuming any fetch that stopped part way.
    ///
    /// Attached files stay on the device outside the budget while the item
    /// they are attached to is held, and so does the part of one a fetch
    /// left, which this resumes. Run it after `device hydrate` and after
    /// each `device catch-up`. It waits out a server that asks for a wait of
    /// a minute or less, and stops at the first file the disk has no room
    /// for, once the server cannot be reached, or once it asks for a longer
    /// wait. A file that fails otherwise is passed over. It reports the
    /// attached files not held and why. Ctrl-C stops it between two files
    /// or during a wait.
    FetchKept,
}

#[derive(Debug, Subcommand)]
pub enum ItemsCommand {
    /// List items, newest first unless sorted otherwise.
    ///
    /// Without `--view`, while a hydration fills the copy or after one was
    /// interrupted, the list holds the items that have arrived and says it
    /// is partial. Once the copy is stale, and until a hydration has filled
    /// it again, the list holds the items the copy holds and says it is
    /// stale. Each is said on standard error,
    /// and under --json as `completeness`, `partial`, `stale` or `complete`,
    /// beside `data`, which holds the items, and `next_cursor`. With `--view`,
    /// a copy that is not whole is refused.
    List(ListArgs),
    /// One item by id, with its properties and tags.
    ///
    /// While a hydration fills the copy, an item that has not arrived is
    /// refused `hydration_incomplete` rather than reported as not held.
    Get {
        /// The item id.
        id: String,
    },
    /// Many items by id, read from one snapshot of the copy, each once and
    /// in the order named.
    ///
    /// An id the copy does not hold is left out, and so is an item in the
    /// bin unless `--include-bin`. Under --json the answer is `data`,
    /// `next_cursor` and `completeness`, as `items list` answers; while a
    /// hydration fills the copy `completeness` is `partial`, since an item
    /// left out may be still to arrive.
    #[command(name = "bulk-get")]
    BulkGet {
        /// The item ids.
        #[arg(required = true)]
        ids: Vec<String>,
        /// Answer items in the bin too.
        #[arg(long)]
        include_bin: bool,
    },
    /// Count, for each item, the active items an edge type links to it or the
    /// rows it holds in a table, as `marfa items counts` does.
    ///
    /// Links are counted from the copy, and refused `not_answerable` where it
    /// does not hold the edge type whole or may lack an item the server
    /// counts that an edge reaches. Rows are counted from the copy for a table it
    /// holds whole and by the server for any other; `held` says which. A
    /// count the copy answers needs no server and no credential.
    #[command(group(clap::ArgGroup::new("counted").required(true).args(["backref", "edge", "table"])))]
    Counts {
        /// The item ids, at most 100.
        #[arg(required = true, value_name = "ID")]
        ids: Vec<String>,
        /// Count the items an edge of this type leaves each item for, such as
        /// `parent-of` for children.
        #[arg(long, value_name = "EDGE_TYPE")]
        backref: Option<String>,
        /// Count the items with an edge of this type to each item, such as
        /// `in-collection` for a collection's members.
        #[arg(long, value_name = "EDGE_TYPE")]
        edge: Option<String>,
        /// Count the rows each item holds in this table.
        #[arg(long, value_name = "TABLE")]
        table: Option<String>,
        /// Ask the copy's own server for every count, after the instance check
        /// a moved copy makes, and answer `held` false. An answer that is not
        /// the asked ids once each in order, a link count without its four
        /// status groups and a count of rows with any are refused `decoding`.
        #[arg(long)]
        from_server: bool,
    },
    /// Write a new item into the local copy and queue it for the server.
    Create(CreateArgs),
    /// Change an item in the local copy and queue the change.
    Update(UpdateArgs),
    /// Move an item to the bin locally and queue the trash.
    Trash {
        /// The item id.
        id: String,
    },
    /// Move one item to the bin locally and queue a trash of it alone: its
    /// children and parts stay where they are.
    TrashNamed {
        /// The item id.
        id: String,
    },
    /// Destroy an item in the bin on the server now, and take it out of the
    /// local copy. Never queued: it needs the server, a key holding
    /// `items.purge` (or a plugin's connector key, for an item only its
    /// connector wrote) and write on the item's type, and an item the copy holds in the
    /// bin with no write to it waiting.
    Purge {
        /// The item id.
        id: String,
        /// The version the item was read at in the bin; without it the copy's
        /// own, and an item the copy does not hold is refused.
        #[arg(long)]
        version: Option<i64>,
    },
    /// Read a page of the server's bin, newest binned first. Online only,
    /// and held nowhere in the copy.
    Bin {
        /// A type identifier; its subtypes are included.
        #[arg(long = "type")]
        type_: Option<String>,
        /// Where the page starts, as the last page's `next_cursor` named it.
        #[arg(long)]
        cursor: Option<String>,
        /// How many items at most, up to 100.
        #[arg(long, default_value_t = 50)]
        limit: u32,
    },
    /// Take an item out of the bin and queue the restore: locally where the
    /// copy holds it and has not expired, and by id otherwise.
    Restore {
        /// The item id.
        id: String,
    },
    /// Move an item to another lifecycle state.
    Transition {
        /// The item id.
        id: String,
        /// The state to move it to. `revoked` is the server's alone.
        #[arg(long)]
        state: ItemState,
        /// The state you read the item in. If the copy shows it in another
        /// state, nothing is queued and the answer is `state_conflict`.
        #[arg(long)]
        from: Option<TransitionState>,
    },
    /// Add a file as an item of its own: its upload and a file item naming
    /// the bytes, two queued writes, and one for each tag.
    Add(AddArgs),
    /// Attach a file to an item: its upload, a file item naming the bytes,
    /// and an `attached-to` edge, three queued writes.
    ///
    /// Answers the text that embeds the file in the item's body,
    /// `![[title]]`, where the file's title names it alone among the item's
    /// attachments. Under --json the answer is one object: `upload`, `item`
    /// and `edge`, each a queued write, and `embed`, the text or null.
    Attach(AttachArgs),
    /// The links and embeds of files in an item's body, read from the local
    /// copy: each with the item it names, or why it names none yet.
    Links {
        /// The item id.
        id: String,
    },
    /// The links and embeds of files in the bodies of many items, read
    /// against one catalog, by item id: what `items links` answers for
    /// each. An item the copy does not hold, one in the bin and one whose
    /// properties cannot be read are left out.
    #[command(name = "bulk-links")]
    BulkLinks {
        /// The item ids.
        #[arg(required = true)]
        ids: Vec<String>,
    },
    /// The `[[links]]` in a text, in order and repeats included, each with
    /// its name, heading or row (`#^row`) and alias and where each sits in the text, counted
    /// in UTF-16 code units. A link in code or a comment, an embed, and a
    /// `[[` followed by a line break or another `[[` before its `]]` are not
    /// links. Reads no copy.
    #[command(name = "link-parts")]
    LinkParts {
        /// The text.
        #[arg(conflicts_with = "file", required_unless_present = "file")]
        text: Option<String>,
        /// Read the text from a file, or `-` for stdin.
        #[arg(long, value_name = "PATH")]
        file: Option<PathBuf>,
    },
    /// What each link could name, read from the local copy: every item
    /// outside the bin whose id, title or file path its name answers to,
    /// without regard to case or Unicode form, and whether it is `bound`,
    /// `ambiguous` or `unresolved`. An item the copy does not hold is not
    /// listed.
    #[command(name = "link-candidates")]
    LinkCandidates {
        /// The text between each link's brackets, such as `Plan#Goals|the
        /// plan`.
        #[arg(required = true)]
        targets: Vec<String>,
        /// Answer each as a link in this item's body would bind, by the
        /// edges the item already has.
        #[arg(long, value_name = "ID")]
        item: Option<String>,
    },
    /// The text that embeds a file item in an item's body, which reads back
    /// as the item's `references` edge to the file.
    Embed {
        /// The item whose body the embed goes in.
        id: String,
        /// The file item to embed.
        file: String,
    },
    /// The thumbnail an item carries, read from the local copy with no
    /// request: its MIME type and size, and its bytes written to `--out`.
    Thumbnail {
        /// The item id.
        id: String,
        /// Where to write the image's bytes.
        #[arg(long, value_name = "FILE")]
        out: Option<PathBuf>,
    },
}

#[derive(Debug, Args)]
pub struct AddArgs {
    /// The file to add.
    pub file: PathBuf,
    /// The MIME type; the default comes from the file's extension.
    #[arg(long)]
    pub mime_type: Option<String>,
    /// The file item's title; the default is the file's name.
    #[arg(long)]
    pub title: Option<String>,
    /// The file item's type; the default comes from the MIME type.
    #[arg(long = "type", value_name = "TYPE")]
    pub type_: Option<String>,
    /// A tag, repeatable. Each is queued as a write of its own.
    #[arg(long = "tag", value_name = "TAG")]
    pub tags: Vec<String>,
    /// The tier to write the file item at.
    #[arg(long)]
    pub tier: Option<Tier>,
}

#[derive(Debug, Args)]
pub struct AttachArgs {
    /// The item to attach the file to.
    pub id: String,
    /// The file to attach.
    pub file: PathBuf,
    /// The MIME type; the default comes from the file's extension.
    #[arg(long)]
    pub mime_type: Option<String>,
    /// The file item's title; the default is the file's name.
    #[arg(long)]
    pub title: Option<String>,
    /// The file item's type; the default comes from the MIME type.
    #[arg(long = "type", value_name = "TYPE")]
    pub type_: Option<String>,
    /// The tier to write the file item at.
    #[arg(long)]
    pub tier: Option<Tier>,
}

#[derive(Debug, Subcommand)]
pub enum EdgesCommand {
    /// One edge by id.
    Get {
        /// The edge id.
        id: String,
    },
    /// Many edges by id, each once and in the order named; an id the copy
    /// does not hold is left out.
    #[command(name = "bulk-get")]
    BulkGet {
        /// The edge ids.
        #[arg(required = true)]
        ids: Vec<String>,
    },
    /// The edges the copy holds from one item.
    List {
        /// The item the edges start from.
        #[arg(value_name = "ID")]
        item: String,
    },
    /// The edges the copy holds to one item.
    To {
        /// The item the edges point at.
        #[arg(value_name = "ID")]
        item: String,
    },
    /// Link two items, and queue the edge.
    Create {
        /// The item the edge points from.
        #[arg(long = "from-id", value_name = "ID")]
        from: String,
        /// The item the edge points to.
        #[arg(long = "to-id", value_name = "ID")]
        to: String,
        /// The edge type.
        #[arg(long = "type", value_name = "TYPE")]
        type_: String,
        /// The edge's properties, as a JSON object.
        #[arg(long, value_name = "JSON", default_value = "{}")]
        properties: String,
        /// The id to mint it under. Omitted, the device mints one.
        #[arg(long)]
        id: Option<String>,
    },
    /// Say whether `edges create` would refuse an edge now, from what the copy holds, and queue nothing. The server still judges an edge the copy finds nothing against.
    Check {
        /// The item the edge points from.
        #[arg(long = "from-id", value_name = "ID")]
        from: String,
        /// The item the edge points to.
        #[arg(long = "to-id", value_name = "ID")]
        to: String,
        /// The edge type.
        #[arg(long = "type", value_name = "TYPE")]
        type_: String,
        /// The edge's properties, as a JSON object.
        #[arg(long, value_name = "JSON", default_value = "{}")]
        properties: String,
        /// The id it would be minted under.
        #[arg(long)]
        id: Option<String>,
    },
    /// Say whether `edges update` would refuse moving one end of an edge now, from what the copy holds, and queue nothing. A move onto the end the edge holds already changes nothing. The server still judges a move the copy finds nothing against.
    #[command(name = "check-move")]
    #[command(group(clap::ArgGroup::new("end").required(true).args(["from", "to"])))]
    CheckMove {
        /// The edge id.
        id: String,
        /// Move the edge's from end to this item.
        #[arg(long = "from-id", value_name = "ID")]
        from: Option<String>,
        /// Move the edge's to end to this item.
        #[arg(long = "to-id", value_name = "ID")]
        to: Option<String>,
    },
    /// Change an edge's properties, or move one of its ends. An edit that names no property and no new end queues no write.
    Update {
        /// The edge id.
        id: String,
        /// The properties to write, as a JSON object. Whole values.
        #[arg(long, value_name = "JSON", default_value = "{}")]
        properties: String,
        /// The version the edit was based on. Required, as on an item.
        #[arg(long)]
        version: Option<i64>,
        /// Move the edge's from end to this item, where each to end holds one edge of its type.
        #[arg(long = "from-id", value_name = "ID")]
        from: Option<String>,
        /// Move the edge's to end to this item, where each from end holds one edge of its type.
        #[arg(long = "to-id", value_name = "ID")]
        to: Option<String>,
    },
    /// Drop an edge locally and queue the delete.
    Delete {
        /// The edge id.
        id: String,
    },
}

#[derive(Debug, Subcommand)]
pub enum TypesCommand {
    /// Every one the copy holds, by id.
    List,
    /// Every one the server holds, read from it now, so a slice can be chosen
    /// before a first hydration. The copy is left as it is.
    Served,
    /// One by id; a type inherits the fields of the types above it.
    Get {
        /// The id, such as `core.note`.
        id: String,
    },
    /// Declare the types this app saves, so a copy with no server checks what
    /// it queues against them and a hydration registers the ones the
    /// instance lacks, where the key may.
    ///
    /// An app declares only the types under `app.`, its own hidden machinery;
    /// Marfa's own types need no declaring, and a visible type comes from a
    /// plugin. The call is the app's whole set, so it replaces every earlier
    /// declaration, and a set that names a type outside `app.`, or one id
    /// twice, is refused `invalid`.
    Declare {
        /// A type definition, or an array of them, as JSON.
        #[arg(
            long,
            value_name = "JSON",
            conflicts_with = "file",
            required_unless_present = "file"
        )]
        definitions: Option<String>,
        /// A file holding the same.
        #[arg(long, value_name = "PATH")]
        file: Option<PathBuf>,
    },
    /// The declarations this copy holds, with the empty `fields` and the
    /// `version` a registration needs filled in.
    Declared,
}

#[derive(Debug, Subcommand)]
pub enum CatalogCommand {
    /// Every one the copy holds, by id.
    List,
    /// Every one the server holds, read from it now, so a slice can be chosen
    /// before a first hydration. The copy is left as it is.
    Served,
    /// One by id; a type inherits the fields of the types above it.
    Get {
        /// The id, such as `core.note` or `parent-of`.
        id: String,
    },
}

#[derive(Debug, Subcommand)]
pub enum TagsCommand {
    /// Put one tag on an item.
    Add {
        /// The item id.
        #[arg(value_name = "ID")]
        item: String,
        /// The tag.
        tag: String,
    },
    /// Take one tag off an item.
    Remove {
        /// The item id.
        #[arg(value_name = "ID")]
        item: String,
        /// The tag.
        tag: String,
    },
    /// Write the item's tags whole, dropping any not named; none at all
    /// clears them.
    Replace {
        /// The item id.
        #[arg(value_name = "ID")]
        item: String,
        /// The tags the item is to carry.
        tags: Vec<String>,
    },
}

#[derive(Debug, Subcommand)]
pub enum ExtensionsCommand {
    /// Write one extension namespace.
    Write {
        /// The item id.
        #[arg(value_name = "ID")]
        item: String,
        /// The extension namespace.
        namespace: String,
        /// The namespace's contents, as a JSON object.
        #[arg(long, value_name = "JSON", default_value = "{}")]
        body: String,
        /// The namespace's `revision` as a read answered it, so the write is
        /// refused if the namespace changed since.
        #[arg(long, value_name = "REVISION")]
        read_revision: Option<String>,
    },
    /// Remove one extension namespace.
    Delete {
        /// The item id.
        #[arg(value_name = "ID")]
        item: String,
        /// The extension namespace.
        namespace: String,
        /// The namespace's `revision` as a read answered it, so the delete is
        /// refused if the namespace changed since.
        #[arg(long, value_name = "REVISION")]
        read_revision: Option<String>,
    },
}

#[derive(Debug, Args)]
pub struct CreateArgs {
    /// The type the item is.
    #[arg(long = "type", value_name = "TYPE")]
    pub type_: String,
    /// The properties, as a JSON object.
    #[arg(long, value_name = "JSON")]
    pub properties: String,
    /// A tag, repeatable. Each is queued as a write of its own.
    #[arg(long = "tag", value_name = "TAG")]
    pub tags: Vec<String>,
    /// The tier to write it at; the default is the tier of the held item its
    /// natural key names, else the slice's tier, or the library from a slice
    /// of both or before a first hydration. A create carrying `--source-id`
    /// goes with that tier only where a lookup answers that no item on the
    /// server holds its natural key, and otherwise with none, which keeps an
    /// item's tier as it stands.
    #[arg(long)]
    pub tier: Option<Tier>,
    /// The state to create it in; the default is active.
    #[arg(long)]
    pub state: Option<ItemState>,
    /// Where it was captured: the latitude, in degrees. Needs `--capture-longitude`.
    #[arg(
        long,
        value_name = "DEGREES",
        requires = "capture_longitude",
        allow_hyphen_values = true
    )]
    pub capture_latitude: Option<f64>,
    /// Where it was captured: the longitude, in degrees. Needs `--capture-latitude`.
    #[arg(
        long,
        value_name = "DEGREES",
        requires = "capture_latitude",
        allow_hyphen_values = true
    )]
    pub capture_longitude: Option<f64>,
    /// Edges to make with it, as a JSON object of edge type to a list of the
    /// ids of the items they point to. Queued and sent as one write with the item: if the server
    /// refuses any, it makes none of them and the item stays in the queue as
    /// refused. Where `--source-id` names an item the server holds, each list
    /// replaces the item's edges of its type, but an edge that the working
    /// copy did not show when the item was queued stays. Of a type that lets
    /// an item hold one edge, such an edge makes the server refuse the item
    /// with `version_conflict`.
    #[arg(long, value_name = "JSON")]
    pub edges: Option<String>,
    /// The source to stamp it with.
    #[arg(long)]
    pub source: Option<String>,
    /// The id this item has in the system it came from.
    #[arg(long)]
    pub source_id: Option<String>,
    /// The item's own time, RFC 3339. Defaults to now.
    #[arg(long)]
    pub occurred_at: Option<String>,
    /// The id to mint it under. Omitted, the device mints one.
    #[arg(long)]
    pub id: Option<String>,
    /// The version this create is conditional on, where its natural key
    /// resolves an item the server already holds.
    #[arg(long)]
    pub version: Option<i64>,
}

#[derive(Debug, Args)]
pub struct UpdateArgs {
    /// The item id.
    pub id: String,
    /// The properties to write, as a JSON object. Whole values. Required
    /// unless `--clear-property` is given.
    #[arg(
        long,
        value_name = "JSON",
        required_unless_present = "clear_properties"
    )]
    pub properties: Option<String>,
    /// A property to remove from the item, leaving every other as it is.
    /// Repeat it to remove more than one.
    #[arg(long = "clear-property", value_name = "NAME")]
    pub clear_properties: Vec<String>,
    /// The version the edit was based on, as the item was read. Required: the
    /// device refuses an update that names no version, as the server does. An
    /// item reads at a negative version while text over it waits to become a
    /// conflicted copy.
    #[arg(long, allow_negative_numbers = true)]
    pub version: Option<i64>,
    /// The natural key to move the item to. The server refuses one another
    /// item already holds, so a rename does not take a name off a note.
    #[arg(long, value_name = "KEY")]
    pub source_id: Option<String>,
    /// The version is one read before the version the copy holds now, and
    /// the server merges the edit against it rather than taking it as newer
    /// than what came in since. An edit made over text of this copy's that
    /// hid another writer's then goes to a conflicted copy.
    #[arg(long)]
    pub as_read: bool,
    /// The server refuses the edit with `version_conflict`, merging nothing,
    /// if the item has moved past the version since. An earlier version than
    /// the copy holds is refused before anything is queued, unless it is 0
    /// with `--as-read` on an item this copy created and the server has yet to
    /// answer: it is queued on the version that create made, and the server
    /// refuses it if the item has moved since.
    #[arg(long)]
    pub exact: bool,
    /// The type to move the item to. The server holds its properties to the
    /// type it enters.
    #[arg(long = "type", value_name = "TYPE")]
    pub type_: Option<String>,
    /// The tier to move the item to.
    #[arg(long)]
    pub tier: Option<Tier>,
    /// The properties are the item's whole properties: one they leave out is
    /// cleared rather than kept. Requires `--properties`.
    #[arg(long, requires = "properties")]
    pub replace: bool,
    /// The item's own time, RFC 3339.
    #[arg(long, value_name = "TIME", conflicts_with = "clear_occurred_at")]
    pub occurred_at: Option<String>,
    /// Give the item no time of its own again, so its own time is its
    /// creation time.
    #[arg(long)]
    pub clear_occurred_at: bool,
}

#[derive(Debug, Args)]
pub struct ListArgs {
    /// A type identifier, with its subtypes; repeat it for more, up to ten.
    /// To list a hidden item (`system.*` or `app.*`), name its type or a hidden ancestor exactly.
    /// Listing the bin alone also includes hidden items.
    #[arg(long = "type", value_name = "TYPE")]
    pub type_: Vec<String>,
    /// A state to answer; repeat it for more. `any` is every state, and is
    /// given alone. Unset answers the active state.
    #[arg(long)]
    pub state: Vec<StateFilter>,
    /// Only items at this tier.
    #[arg(long)]
    pub tier: Option<Tier>,
    /// Items must carry every tag given.
    #[arg(long = "tag", value_name = "TAG")]
    pub tags: Vec<String>,
    /// Exclusive lower bound on the item's own time, RFC 3339.
    #[arg(long = "occurred-after", value_name = "TIME")]
    pub occurred_after: Option<String>,
    /// Exclusive upper bound on the item's own time, RFC 3339.
    #[arg(long = "occurred-before", value_name = "TIME")]
    pub occurred_before: Option<String>,
    /// An expression in the server's listing grammar, answered as the
    /// server answers `filter`; a `backref` condition is refused unless the copy holds its edge type whole.
    #[arg(long, value_name = "EXPR")]
    pub filter: Option<String>,
    /// An IANA time zone for dates relative to today in the filter or the
    /// view's filter, such as `today-7`; otherwise use the device's zone.
    #[arg(long, value_name = "ZONE")]
    pub time_zone: Option<String>,
    /// Only this item and what it reaches along `parent-of` edges.
    #[arg(long, value_name = "ID")]
    pub beneath: Option<String>,
    /// Only the items stamped with this source.
    #[arg(long)]
    pub source: Option<String>,
    /// Inclusive lower bound on the time the item was last changed, RFC 3339.
    /// Orders the list by that time, then id, oldest first; another `--sort`
    /// or `--direction` is refused with it.
    #[arg(long = "updated-after", value_name = "TIME")]
    pub updated_after: Option<String>,
    /// Exclusive upper bound on the time the item was last changed, RFC 3339.
    #[arg(long = "updated-before", value_name = "TIME")]
    pub updated_before: Option<String>,
    /// The field to order by: `created-at` (the default), `updated-at`,
    /// `occurred-at`, `last-activity-at` or `properties.<name>`. A property orders numbers and
    /// booleans first, then text, and items without it last; ties go by id.
    #[arg(long, value_parser = parse_sort_field)]
    pub sort: Option<marfa_core::SortField>,
    /// Descending (the default) or ascending.
    #[arg(long)]
    pub direction: Option<SortDirection>,
    /// How many items at most.
    #[arg(long)]
    pub limit: Option<u32>,
    /// How many items to skip first.
    #[arg(long)]
    pub offset: Option<u32>,
    /// Only what this view selects, in the view's own sort; refused with a
    /// reason where the copy cannot answer the query whole.
    #[arg(long, value_name = "ID", conflicts_with_all = VIEW_SCOPED)]
    pub view: Option<String>,
}

const VIEW_SCOPED: [&str; 13] = [
    "type_",
    "state",
    "tier",
    "tags",
    "occurred_after",
    "occurred_before",
    "source",
    "updated_after",
    "updated_before",
    "filter",
    "beneath",
    "sort",
    "direction",
];

#[derive(Debug, Subcommand)]
pub enum DeviceTablesCommand {
    /// Hold a table of each item the copy holds whose type TYPE names, as a
    /// slice names a type, and fill it now: whole up to 100,000 rows and
    /// 64 MiB, and read from the server past that.
    Hold {
        /// The type, as a slice names one: an id, `<root>.*`, or `*`.
        #[arg(value_name = "TYPE")]
        type_id: String,
        /// The table's name.
        table: String,
    },
    /// Stop holding a table, removing the rows the copy holds of it.
    Forget {
        /// The type, as it was held.
        #[arg(value_name = "TYPE")]
        type_id: String,
        /// The table's name.
        table: String,
    },
    /// The tables held, and how far each item's table has filled.
    Held,
    /// Fill each table held that is not whole.
    Fill,
}

#[derive(Debug, Subcommand)]
pub enum DeviceRowsCommand {
    /// One page of a table's rows, as `marfa rows list` answers it.
    List(crate::commands::rows::ListArgs),
    /// Queue a batch of `put`, `patch` and `delete` operations for a table,
    /// all of them or none, as `marfa rows write` takes it. Where the copy
    /// holds the table whole, its rows show the batch at once.
    Write {
        /// The item id.
        #[arg(value_name = "ID")]
        item: String,
        /// The table name.
        table: String,
        #[command(flatten)]
        body: crate::commands::BodySource,
    },
    /// Queue an undo of a batch, as `marfa rows undo` sends it. The rows it
    /// puts back reach the copy with its `rows.changed`.
    Undo {
        /// The item id.
        #[arg(value_name = "ID")]
        item: String,
        /// The table name.
        table: String,
        /// The batch id, as a write's answer names it.
        batch: String,
    },
    /// One row of a table.
    Get {
        /// The item id.
        #[arg(value_name = "ID")]
        item: String,
        /// The table name.
        table: String,
        /// The row id.
        row: String,
        /// Only these columns, as `marfa rows get` takes them.
        #[arg(long)]
        columns: Option<String>,
    },
    /// How many rows a filter selects, and the total of each column that
    /// names `adds_up`.
    Totals {
        /// The item id.
        #[arg(value_name = "ID")]
        item: String,
        /// The table name.
        table: String,
        /// Only the rows this expression matches, in the server's filter
        /// grammar, where `values.<column>` names a column.
        #[arg(long)]
        filter: Option<String>,
    },
    /// Totals by group, as `marfa rows groups` answers them. Where the read
    /// names no time zone, a datetime falls on a date in the device's zone.
    Groups(crate::commands::rows::GroupsArgs),
}

#[derive(Debug, Subcommand)]
pub enum DeviceViewsCommand {
    /// List the views held in the copy.
    List,
    /// Read a view's settings from the copy.
    Get {
        /// The view's `system.view` id.
        id: String,
    },
    /// List a view's groups and the item count of each.
    Groups {
        /// The view's `system.view` id.
        id: String,
        /// An IANA time zone for date buckets and for dates relative to today
        /// in the view's filter; otherwise use the device's zone. A whole day,
        /// such as an all-day event, is on its date in the item's own time zone.
        #[arg(long, value_name = "ZONE")]
        time_zone: Option<String>,
    },
}

#[derive(Debug, Subcommand)]
pub enum DeviceFoldersCommand {
    /// Create a folder's settings through the folder operations, at once and never
    /// queued; settings no folder follows are refused before they are sent.
    Create(crate::commands::folders::CreateArgs),
    /// Change a folder's settings through the folder operations, at once, each
    /// named one replaced whole.
    /// Omitted settings stay. Every accepted change removes stored properties
    /// the current folder type does not declare.
    Update(crate::commands::folders::UpdateArgs),
    /// Retire a folder's settings through the folder operations, at once. A
    /// revoked folder does not change.
    Revoke {
        /// The folder's `system.folder` id.
        id: String,
        #[command(flatten)]
        idempotency: crate::commands::items::IdempotencyArgs,
    },
    /// A folder's settings as the copy holds them.
    Get {
        /// The folder's `system.folder` id.
        id: String,
    },
}

fn states_of(states: Vec<StateFilter>) -> (Option<Vec<marfa_core::ItemState>>, bool) {
    let all = states.contains(&StateFilter::Any);
    let named = states
        .into_iter()
        .filter_map(|state| match state {
            StateFilter::Active => Some(marfa_core::ItemState::Active),
            StateFilter::Archived => Some(marfa_core::ItemState::Archived),
            StateFilter::Trashed => Some(marfa_core::ItemState::Trashed),
            StateFilter::Revoked => Some(marfa_core::ItemState::Revoked),
            StateFilter::Any => None,
        })
        .collect();
    (given(named), all)
}

pub fn run(args: DeviceArgs, named: &Named, json: bool) -> Result<Exit, CliError> {
    let db = args.db.clone();
    run_on(args, named, json).map_err(|error| match (error, db) {
        (
            CliError::Core(marfa_core::CoreError::StoreDamaged {
                path,
                reason,
                unsent,
                set_aside_stopped,
            }),
            Some(db),
        ) if path.is_empty() => match Core::check_store(&db) {
            Err(named @ marfa_core::CoreError::StoreDamaged { .. }) => CliError::Core(named),
            _ => CliError::Core(marfa_core::CoreError::StoreDamaged {
                path: db.display().to_string(),
                reason,
                unsent,
                set_aside_stopped,
            }),
        },
        (error, _) => error,
    })
}

fn run_on(args: DeviceArgs, named: &Named, json: bool) -> Result<Exit, CliError> {
    let store = Store {
        db: args.db,
        reader: args.reader,
        makes: matches!(
            args.command,
            DeviceCommand::Hydrate { .. } | DeviceCommand::Status
        ),
    };
    match args.command {
        DeviceCommand::Hydrate {
            types,
            tier,
            edge_types,
            in_place_only,
        } => {
            stop_on_interrupt();
            let core = store.open_with_server(named)?;
            let report = if in_place_only {
                core.hydrate_in_place_only(&types, tier.into(), &edge_types, stop_after(None))?
            } else {
                core.hydrate_until(&types, tier.into(), &edge_types, stop_after(None))?
            };
            output::report(&report, json, || hydrated_text(&report))
        }
        DeviceCommand::Refill => {
            stop_on_interrupt();
            let report = store.open_with_server(named)?.refill(stop_after(None))?;
            output::report(&report, json, || hydrated_text(&report))
        }
        DeviceCommand::Pin { id } => {
            let was_pinned = store.open_with_server(named)?.pin(&id)?;
            output::report(
                &serde_json::json!({ "id": id, "pinned": true, "was_pinned": was_pinned }),
                json,
                || {
                    if was_pinned {
                        format!("{id} was pinned already, and is read again")
                    } else {
                        format!("pinned {id}")
                    }
                },
            )
        }
        DeviceCommand::Unpin { id } => {
            let was_pinned = store.open(None)?.unpin(&id)?;
            output::report(
                &serde_json::json!({ "id": id, "pinned": false, "was_pinned": was_pinned }),
                json,
                || {
                    if was_pinned {
                        format!("unpinned {id}")
                    } else {
                        format!("{id} was not pinned")
                    }
                },
            )
        }
        DeviceCommand::Follow { r#for } => {
            stop_on_interrupt();
            let core = store.open_with_server(named)?;
            let stop = stop_after(r#for);
            if !json
                && matches!(
                    core.status()?.hydration,
                    marfa_core::Hydration::Never | marfa_core::Hydration::InProgress
                )
            {
                crate::errln!(
                    "this copy is not hydrated, so the follow waits for a hydration; this process holds the store until it ends, so run `device hydrate` first"
                );
            }
            let mut unwritten: Option<CliError> = None;
            let report = core.follow(stop, false, |change| {
                if unwritten.is_some() {
                    return;
                }
                let written = output::line_of(change, json, || change_line(change));
                if let Err(error) = written {
                    unwritten = Some(error);
                    stop.store(true, std::sync::atomic::Ordering::Relaxed);
                }
            })?;
            if let Some(error) = unwritten {
                return Err(error);
            }
            output::line_of(&report, json, || {
                let failed = match (&report.last_failure, report.failed_opens) {
                    (Some(reason), count) => format!(
                        "; {count} stream(s) could not be opened and {} table read(s) failed, last: {}",
                        report.tables_failed,
                        printable(reason)
                    ),
                    (None, _) => String::new(),
                };
                let cursor = if report.cursor.is_empty() {
                    "no cursor, as it stopped before reading one".to_string()
                } else {
                    format!("cursor {}", printable(&report.cursor))
                };
                format!(
                    "applied {} event(s), skipped {}{}; {cursor}; {} reconnect(s){failed}",
                    report.applied,
                    report.skipped,
                    read_only_said(report.read_only_held),
                    report.reconnects
                )
            })
        }
        DeviceCommand::Changes { r#for } => {
            let core = Arc::new(
                Store {
                    reader: true,
                    ..store
                }
                .open(None)?,
            );
            // Once the store is open, so an interrupt before then ends the command as it always did.
            stop_on_interrupt();
            let stop = stop_after(r#for);
            // The line is printed once the watch is joined, which read the
            // version it tells saves after: a save made on reading the line is
            // told.
            watching(&core, stop, json, true, || {
                let seen = core.data_version()?;
                if json {
                    output::line_of(
                        &serde_json::json!({ "watching": true, "data_version": seen }),
                        json,
                        String::new,
                    )
                } else {
                    match r#for {
                        Some(seconds) => crate::errln!("watching for saves for {seconds}s"),
                        None => crate::errln!("watching for saves (interrupt to stop)"),
                    }
                    Ok(())
                }
            })?;
            crate::interrupt::ended_by_interrupt();
            Ok(())
        }
        DeviceCommand::Watch { r#for } => {
            stop_on_interrupt();
            let core = Arc::new(store.open_with_server(named)?);
            let stop = stop_after(r#for);
            if !json
                && core.handle() == marfa_core::Handle::Writer
                && matches!(
                    core.status()?.hydration,
                    marfa_core::Hydration::Never | marfa_core::Hydration::InProgress
                )
            {
                crate::errln!(
                    "this copy is not hydrated, so the watch waits for a hydration; this process holds the store until it ends, so run `device hydrate` first"
                );
            }
            watching(&core, stop, json, false, || Ok(()))?;
            crate::interrupt::ended_by_interrupt();
            Ok(())
        }
        DeviceCommand::CatchUp => {
            stop_on_interrupt();
            let core = store.open_with_server(named)?;
            let report = core.catch_up_until(stop_after(None))?;
            output::report(&report, json, || {
                format!(
                    "applied {} event(s), skipped {}{}; cursor {}{}{}",
                    report.applied,
                    report.skipped,
                    read_only_said(report.read_only_held),
                    printable(&report.cursor),
                    if report.catalog_changed {
                        "; the catalog changed"
                    } else {
                        ""
                    },
                    match &report.tables.failure {
                        Some(_) => format!("; tables: {}", fill_line(&report.tables)),
                        None => String::new(),
                    },
                )
            })
        }
        DeviceCommand::Items {
            command:
                ItemsCommand::Bin {
                    type_,
                    cursor,
                    limit,
                },
        } => {
            let page = store
                .open_with_server(named)?
                .bin(type_.as_deref(), cursor.as_deref(), limit)?;
            let (items, shown): (Vec<_>, Vec<_>) = page.items.into_iter().unzip();
            if json {
                output::report(
                    &serde_json::json!({ "data": items, "next_cursor": page.next_cursor }),
                    true,
                    String::new,
                )
            } else {
                output::item_lines(&items, &shown)
            }
        }
        DeviceCommand::Items {
            command: ItemsCommand::LinkParts { text, file },
        } => {
            let text = match (text, file) {
                (Some(text), _) => text,
                (None, Some(file)) => crate::commands::read_text(&file)?,
                (None, None) => {
                    return Err(CliError::Invalid(
                        "a text is needed: TEXT, or --file PATH".into(),
                    ));
                }
            };
            let parts = marfa_core::link_parts(&text);
            output::list_report(&parts, None, json, || output::link_parts(&parts))
        }
        DeviceCommand::Items {
            command: ItemsCommand::Purge { id, version },
        } => {
            store.open_with_server(named)?.purge_item(&id, version)?;
            output::report(
                &serde_json::json!({ "id": id, "purged": true }),
                json,
                || format!("purged {id}"),
            )
        }
        DeviceCommand::Items {
            command:
                ItemsCommand::Counts {
                    ids,
                    backref,
                    edge,
                    table,
                    from_server,
                },
        } => {
            let counted = match (backref, edge, table) {
                (Some(edge_type), None, None) => marfa_core::Counted::Backref(edge_type),
                (None, Some(edge_type), None) => marfa_core::Counted::Edge(edge_type),
                (None, None, Some(table)) => marfa_core::Counted::Table(table),
                _ => {
                    return Err(CliError::Invalid(
                        "name exactly one of --backref, --edge and --table".into(),
                    ));
                }
            };
            let counts = if from_server {
                store.open_with_server(named)?.served_counts(&ids, &counted)?
            } else {
                let local = {
                    let core = store.open(None)?;
                    core.counts(&ids, &counted)
                };
                match local {
                    Err(marfa_core::CoreError::NoServer) if !store.reader => {
                        store.open_with_server(named)?.counts(&ids, &counted)?
                    }
                    answered => answered?,
                }
            };
            output::report(&serde_json::json!({ "counts": counts }), json, || {
                counts
                    .iter()
                    .map(|count| match count.status_groups {
                        Some(groups) => format!(
                            "{}: {} ({} not started, {} in progress, {} completed, {} canceled)",
                            printable(&count.id),
                            count.total,
                            groups.not_started,
                            groups.in_progress,
                            groups.completed,
                            groups.canceled
                        ),
                        None => format!("{}: {}", printable(&count.id), count.total),
                    })
                    .collect::<Vec<_>>()
                    .join("\n")
            })
        }
        DeviceCommand::Changed { since, most } => {
            let changes = store.open(None)?.changes_since(since.as_deref(), most)?;
            output::report(&changes, json, || changed_lines(&changes))
        }
        DeviceCommand::Items { command } => {
            let core = store.open(None)?;
            match command {
                ItemsCommand::List(args) => {
                    if let Some(view) = &args.view {
                        return output::listing(
                            core.list_in_view(
                                view,
                                args.limit,
                                args.offset,
                                args.time_zone.as_deref(),
                            )?,
                            json,
                        )
                        .map(|()| Exit::Done);
                    }
                    let (states, all_states) = states_of(args.state);
                    let filters = ListFilters {
                        types: given(args.type_),
                        states,
                        all_states,
                        tier: args.tier.map(Into::into),
                        tags: args.tags,
                        occurred_after: args.occurred_after,
                        occurred_before: args.occurred_before,
                        source: args.source,
                        updated_after: args.updated_after,
                        updated_before: args.updated_before,
                        filter: args.filter,
                        time_zone: args.time_zone,
                        beneath: args.beneath,
                        limit: args.limit,
                        offset: args.offset,
                    };
                    let sort = Sort::named(args.sort, args.direction.map(Into::into), &filters);
                    output::listing(core.list_shown(&filters, sort)?, json)
                }
                ItemsCommand::Get { id } => match core.get_shown(&id)? {
                    Some((item, shown)) => output::item(&item, &shown, json),
                    None => Err(CliError::not_held(&id)),
                },
                ItemsCommand::BulkGet { ids, include_bin } => {
                    output::listing(core.get_items_shown(&ids, include_bin)?, json)
                }
                ItemsCommand::Create(args) => {
                    let draft = Draft {
                        r#type: args.type_,
                        id: args.id,
                        properties: item_properties(&args.properties)?,
                        tags: args.tags,
                        tier: args.tier.map(Into::into),
                        state: args.state.map(Into::into),
                        source: args.source,
                        source_id: args.source_id,
                        occurred_at: args.occurred_at,
                        capture_latitude: args.capture_latitude,
                        capture_longitude: args.capture_longitude,
                        edges: match &args.edges {
                            Some(text) => edges(text)?,
                            None => Default::default(),
                        },
                        base_version: args.version,
                    };
                    output::queued_one(&core.create_item(&draft)?, json)
                }
                ItemsCommand::Update(args) => {
                    let edit = Edit {
                        properties: args
                            .properties
                            .as_deref()
                            .map(item_properties)
                            .transpose()?
                            .unwrap_or_default(),
                        base_version: args.version,
                        source_id: args.source_id,
                        r#type: args.type_,
                        tier: args.tier.map(Into::into),
                        occurred_at: args.occurred_at,
                        clear_occurred_at: args.clear_occurred_at,
                        replace_properties: args.replace,
                        clear_properties: args.clear_properties,
                        exact: args.exact,
                    };
                    let queued = if args.as_read {
                        core.update_item_as_read(&args.id, &edit)?
                    } else {
                        core.update_item(&args.id, &edit)?
                    };
                    output::queued_one(&queued, json)
                }
                ItemsCommand::Trash { id } => output::queued_one(&core.delete_item(&id)?, json),
                ItemsCommand::TrashNamed { id } => {
                    output::queued_one(&core.trash_named_item(&id)?, json)
                }
                ItemsCommand::Purge { .. } | ItemsCommand::Bin { .. } | ItemsCommand::Counts { .. } => {
                    unreachable!("answered above, with the server")
                }
                ItemsCommand::LinkParts { .. } => unreachable!("answered above, with no copy"),
                ItemsCommand::Restore { id } => output::queued_one(&core.restore_item(&id)?, json),
                ItemsCommand::Transition { id, state, from } => output::queued_one(
                    &core.transition_item_from(&id, state.into(), from.map(Into::into))?,
                    json,
                ),
                ItemsCommand::Add(args) => {
                    let attachment = Attachment {
                        mime_type: args.mime_type,
                        title: args.title,
                        r#type: args.type_,
                        tier: args.tier.map(Into::into),
                    };
                    let added = core.add_file(&args.file, &attachment, &args.tags)?;
                    output::queued(
                        &[added.upload, added.item],
                        &core.queue()?,
                        &core.pending_landings()?,
                        json,
                    )
                }
                ItemsCommand::Attach(args) => {
                    let attachment = Attachment {
                        mime_type: args.mime_type,
                        title: args.title,
                        r#type: args.type_,
                        tier: args.tier.map(Into::into),
                    };
                    let attached = core.attach(&args.id, &args.file, &attachment)?;
                    if json {
                        return output::report(&attached, json, String::new).map(|()| Exit::Done);
                    }
                    output::queued(
                        &[attached.upload, attached.item, attached.edge],
                        &core.queue()?,
                        &core.pending_landings()?,
                        json,
                    )?;
                    if let Some(embed) = &attached.embed {
                        crate::output::say(format_args!("embed it in the item's body with {embed}"));
                    }
                    Ok(())
                }
                ItemsCommand::Links { id } => {
                    let links = core.body_links(&id)?;
                    output::report(&links, json, || output::body_links(&links))
                }
                ItemsCommand::BulkLinks { ids } => {
                    let links = core.body_links_of(&ids)?;
                    output::report(&links, json, || {
                        ids.iter()
                            .filter_map(|id| {
                                links
                                    .get(id)
                                    .map(|links| format!("{id}\n{}", output::body_links(links)))
                            })
                            .collect::<Vec<_>>()
                            .join("\n\n")
                    })
                }
                ItemsCommand::LinkCandidates { targets, item } => {
                    let answers = core.link_candidates(item.as_deref(), &targets)?;
                    output::list_report(&answers, None, json, || {
                        output::link_candidates(&answers)
                    })
                }
                ItemsCommand::Embed { id, file } => {
                    let text = core.embed_text(&id, &file)?;
                    output::report(&serde_json::json!({ "embed": text }), json, || text)
                }
                ItemsCommand::Thumbnail { id, out } => {
                    if core.get(&id)?.is_none() {
                        return Err(CliError::not_held(&id));
                    }
                    let Some(thumbnail) = core.thumbnail(&id)? else {
                        return output::report(
                            &serde_json::json!({ "id": id, "thumbnail": null }),
                            json,
                            || format!("{id} carries no thumbnail"),
                        ).map(|()| Exit::Done);
                    };
                    if let Some(path) = &out {
                        std::fs::write(path, &thumbnail.bytes)?;
                    }
                    output::report(
                        &serde_json::json!({
                            "id": id,
                            "thumbnail": {
                                "mime_type": thumbnail.mime_type,
                                "size_bytes": thumbnail.bytes.len(),
                                "path": out,
                            }
                        }),
                        json,
                        || {
                            format!(
                                "{} of {} bytes{}",
                                printable(&thumbnail.mime_type),
                                thumbnail.bytes.len(),
                                out.as_ref()
                                    .map(|path| format!(", written to {}", path.display()))
                                    .unwrap_or_default()
                            )
                        },
                    )
                }
            }
        }
        DeviceCommand::Blobs { command } => match command {
            BlobsCommand::Put { file, mime_type } => output::queued_one(
                &store.open(None)?.put_blob(&file, mime_type.as_deref())?,
                json,
            ),
            BlobsCommand::Get { hash } => {
                // No server is required: held bytes need none, and without one a missing blob is absent rather than a usage error.
                let held = store.open(named.session_if_named()?)?.blob(&hash)?;
                let path = held.path();
                output::report(
                    &serde_json::json!({ "hash": hash, "path": path }),
                    json,
                    || path.display().to_string(),
                )
            }
            BlobsCommand::Budget { value, trim } => {
                let core = store.open(None)?;
                let mut taken = match value {
                    Some(value) => Some(core.set_file_budget(parse_file_budget(&value)?)?),
                    None => None,
                };
                if trim {
                    taken = Some(taken.unwrap_or(0) + core.trim_files()?);
                }
                let cache = core.file_cache()?;
                output::report(
                    &serde_json::json!({ "file_cache": cache, "trimmed_bytes": taken }),
                    json,
                    || {
                        let mut text = file_cache_text(&cache);
                        if let Some(taken) = taken {
                            text.push_str(&format!("\ntrimmed {taken} byte(s)"));
                        }
                        text
                    },
                )
            }
            BlobsCommand::FetchKept => {
                stop_on_interrupt();
                let core = store.open_with_server(named)?;
                let fetched = core.fetch_kept_until(stop_after(None))?;
                output::report(&fetched, json, || {
                    let mut text = format!(
                        "fetched {} attached file(s), {} byte(s)",
                        fetched.fetched, fetched.fetched_bytes
                    );
                    if let Some(attachments) = &fetched.attachments {
                        text.push('\n');
                        text.push_str(&attachments_text(attachments));
                    }
                    text
                })
            }
        },
        DeviceCommand::Search {
            query,
            state,
            type_,
            tier,
            tags,
            source,
            occurred_after,
            occurred_before,
            updated_after,
            updated_before,
            filter,
            time_zone,
            beneath,
            limit,
            view,
        } => {
            if let Some(view) = view {
                return output::found(
                    store.open(None)?.search_in_view(
                        &query,
                        &view,
                        limit,
                        time_zone.as_deref(),
                    )?,
                    json,
                )
                .map(|()| Exit::Done);
            }
            let (states, all_states) = states_of(state);
            let filters = SearchFilters {
                states,
                all_states,
                types: given(type_),
                tier: tier.map(Into::into),
                tags,
                source,
                occurred_after,
                occurred_before,
                updated_after,
                updated_before,
                filter,
                time_zone,
                beneath,
            };
            let core = store.open(None)?;
            output::found(core.search_shown(&query, &filters, limit)?, json)
        }
        DeviceCommand::Tables { command } => match command {
            DeviceTablesCommand::Hold { type_id, table } => {
                let core = store.open_with_server(named)?;
                let stop = crate::interrupt::stop();
                let held = core.hold_table_until(&type_id, &table, stop)?;
                output::report(&held, json, || {
                    let what = printable(&format!("{type_id} {table}"));
                    match &held.fill {
                        Some(fill) => format!("holding {what}; {}", fill_line(fill)),
                        None => format!("holding {what}; it fills with the stream"),
                    }
                })
            }
            DeviceTablesCommand::Forget { type_id, table } => {
                let was_held = store.open(None)?.let_go_table(&type_id, &table)?;
                output::report(
                    &serde_json::json!({ "type": type_id, "table": table, "was_held": was_held }),
                    json,
                    || match was_held {
                        true => format!("forgot {type_id} {table}"),
                        false => format!("{type_id} {table} was not held"),
                    },
                )
            }
            DeviceTablesCommand::Held => {
                let held = store.open(None)?.held_tables()?;
                let answer = serde_json::json!({
                    "data": held.tables,
                    "next_cursor": null,
                    "choices": held.choices,
                });
                output::report(&answer, json, || {
                    held.tables
                        .iter()
                        .map(|table| {
                            format!(
                                "{} {}: {}, {} row(s)",
                                printable(&table.item),
                                printable(&table.table),
                                printable(&table.state.to_string()),
                                table.rows
                            )
                        })
                        .collect::<Vec<_>>()
                        .join("\n")
                })
            }
            DeviceTablesCommand::Fill => {
                let core = store.open_with_server(named)?;
                let stop = crate::interrupt::stop();
                let fill = core.fill_tables(stop)?;
                output::report(&fill, json, || {
                    fill.as_ref().map_or_else(
                        || {
                            "another call holds this copy's stream, so no table was filled; each \
                             stays owed"
                                .to_string()
                        },
                        fill_line,
                    )
                })
            }
        },
        DeviceCommand::Rows {
            command: DeviceRowsCommand::Write { item, table, body },
        } => {
            let core = store.open(None)?;
            let batch = body.read()?;
            let operations = batch
                .get("operations")
                .and_then(serde_json::Value::as_array)
                .filter(|_| batch.is_object())
                .ok_or_else(|| {
                    CliError::Invalid(
                        "a batch is a JSON object holding `operations`, a list of put, patch and delete operations"
                            .into(),
                    )
                })?;
            output::queued_one(&core.write_rows(&item, &table, operations)?, json)
        }
        DeviceCommand::Rows {
            command: DeviceRowsCommand::Undo { item, table, batch },
        } => {
            let core = store.open(None)?;
            output::queued_one(&core.undo_rows(&item, &table, &batch)?, json)
        }
        DeviceCommand::Rows { command } => {
            let core = store.open_with_server(named)?;
            let answer = match command {
                DeviceRowsCommand::List(args) => {
                    let page = |cursor: Option<String>| {
                        core.table_rows(
                            &args.item,
                            &args.table,
                            &marfa_core::RowsAsked {
                                limit: args.page.limit.map(i64::from),
                                cursor,
                                filter: args.filter.clone(),
                                sort: args.sort.clone(),
                                direction: args
                                    .direction
                                    .map(|direction| direction.as_str().to_string()),
                                columns: crate::commands::rows::named_columns(
                                    args.columns.as_deref(),
                                ),
                            },
                        )
                        .map_err(CliError::from)
                    };
                    let first = page(args.page.cursor.clone())?;
                    if args.page.all {
                        crate::remote::join_pages(first, |cursor| page(Some(cursor.to_string())))?
                    } else {
                        first
                    }
                }
                DeviceRowsCommand::Get {
                    item,
                    table,
                    row,
                    columns,
                } => core.table_row(
                    &item,
                    &table,
                    &row,
                    crate::commands::rows::named_columns(columns.as_deref()).as_deref(),
                )?,
                DeviceRowsCommand::Totals {
                    item,
                    table,
                    filter,
                } => core.table_totals(&item, &table, filter.as_deref())?,
                DeviceRowsCommand::Groups(args) => {
                    core.table_groups(&args.item, &args.table, &args.body(args.time_zone.clone()))?
                }
                DeviceRowsCommand::Write { .. } | DeviceRowsCommand::Undo { .. } => {
                    return Err(CliError::Invalid("a row write is not a read".into()));
                }
            };
            output::report(&answer, json, || {
                serde_json::to_string_pretty(&answer).unwrap_or_default()
            })
        }
        DeviceCommand::Views { command } => {
            let core = store.open(None)?;
            match command {
                DeviceViewsCommand::List => {
                    let rows = core.list_views()?;
                    if !json {
                        output::note_partial(rows.completeness);
                    }
                    output::list_report(
                        &rows.rows,
                        Some(rows.completeness),
                        json,
                        || rows.rows.iter().map(view_line).collect::<Vec<_>>().join("\n"),
                    )
                }
                DeviceViewsCommand::Get { id } => {
                    let row = core.view(&id)?.ok_or(CliError::not_held(&id))?;
                    output::report(&row, json, || view_line(&row))
                }
                DeviceViewsCommand::Groups { id, time_zone } => {
                    let rows = core.view_groups(&id, time_zone.as_deref())?;
                    output::list_report(
                        &rows.rows,
                        Some(rows.completeness),
                        json,
                        || rows.rows.iter().map(|group| {
                            format!("{}: {} item(s)", printable(&group.key.to_string()), group.count)
                        }).collect::<Vec<_>>().join("\n"),
                    )
                }
            }
        }
        DeviceCommand::Folders { command } => {
            let row = match command {
                DeviceFoldersCommand::Get { id } => match store.open(None)?.folder(&id)? {
                    Some(row) => row,
                    None => return Err(CliError::not_held(&id)),
                },
                DeviceFoldersCommand::Create(args) => store.open_with_server(named)?.create_folder(
                    &args.settings.read()?,
                    args.idempotency.idempotency_key.as_deref(),
                )?,
                DeviceFoldersCommand::Update(args) => store.open_with_server(named)?.change_folder(
                    &args.id,
                    &args.settings.read()?,
                    args.version,
                    args.idempotency.idempotency_key.as_deref(),
                )?,
                DeviceFoldersCommand::Revoke { id, idempotency } => store
                    .open_with_server(named)?
                    .revoke_folder(&id, idempotency.idempotency_key.as_deref())?,
            };
            folder_row(&row, json)
        }
        DeviceCommand::Edges { command } => {
            let core = store.open(None)?;
            match command {
                EdgesCommand::Get { id } => match core.get_edge(&id)? {
                    Some(edge) => edge_one(&edge, json),
                    None => Err(CliError::not_held(&id)),
                },
                EdgesCommand::BulkGet { ids } => edge_list(&core.get_edges(&ids)?, json),
                EdgesCommand::List { item } => edge_list(&core.edges_from(&item)?, json),
                EdgesCommand::To { item } => edge_list(&core.edges_to(&item)?, json),
                EdgesCommand::Create {
                    from: source,
                    to: target,
                    type_,
                    properties: props,
                    id,
                } => {
                    let draft = EdgeDraft {
                        from_id: source,
                        to_id: target,
                        edge_type: type_,
                        properties: item_properties(&props)?,
                        id,
                    };
                    output::queued_one(&core.create_edge(&draft)?, json)
                }
                EdgesCommand::Check {
                    from: source,
                    to: target,
                    type_,
                    properties: props,
                    id,
                } => {
                    let draft = EdgeDraft {
                        from_id: source,
                        to_id: target,
                        edge_type: type_,
                        properties: item_properties(&props)?,
                        id,
                    };
                    core.check_edge(&draft)?;
                    output::report(&serde_json::json!({ "refused": false }), json, || {
                        "the copy finds nothing to refuse; the server judges the edge once it is sent"
                            .to_string()
                    })
                }
                EdgesCommand::CheckMove { id, from: source, to: target } => {
                    let (end, to) = match (source, target) {
                        (Some(source), None) => (marfa_core::End::From, source),
                        (None, Some(target)) => (marfa_core::End::To, target),
                        _ => unreachable!("clap requires exactly one end"),
                    };
                    core.check_edge_move(&id, end, &to)?;
                    output::report(&serde_json::json!({ "refused": false }), json, || {
                        "the copy finds nothing to refuse; the server judges the move once it is sent"
                            .to_string()
                    })
                }
                EdgesCommand::Update {
                    id,
                    properties: props,
                    version,
                    from: source,
                    to: target,
                } => {
                    let edit = EdgeEdit {
                        properties: item_properties(&props)?,
                        base_version: version,
                        from_id: source,
                        to_id: target,
                    };
                    match core.update_edge(&id, &edit)? {
                        Some(queued) => output::queued_one(&queued, json),
                        None => output::nothing_queued(json),
                    }
                }
                EdgesCommand::Delete { id } => output::queued_one(&core.delete_edge(&id)?, json),
            }
        }
        DeviceCommand::Tags { command } => {
            let core = store.open(None)?;
            let queued = match command {
                TagsCommand::Add { item, tag } => core.add_tag(&item, &tag)?,
                TagsCommand::Remove { item, tag } => core.remove_tag(&item, &tag)?,
                TagsCommand::Replace { item, tags } => {
                    core.replace_tags(&item, &TagsWrite { tags })?
                }
            };
            output::queued_one(&queued, json)
        }
        DeviceCommand::Extensions { command } => {
            let core = store.open(None)?;
            let queued = match command {
                ExtensionsCommand::Write {
                    item,
                    namespace,
                    body,
                    read_revision,
                } => {
                    properties(&body)?;
                    core.write_extension(&item, &namespace, &body, read_revision.as_deref())?
                }
                ExtensionsCommand::Delete {
                    item,
                    namespace,
                    read_revision,
                } => core.delete_extension(&item, &namespace, read_revision.as_deref())?,
            };
            output::queued_one(&queued, json)
        }
        DeviceCommand::Queue => {
            let core = store.open(None)?;
            let queue = core.queue()?;
            output::queue_listing(&queue, &core.pending_landings()?, json)
        }
        DeviceCommand::Forget { ids } => {
            let core = store.open(None)?;
            let cleared = if ids.is_empty() {
                core.forget_answered()?
            } else {
                core.forget_answered_ids(&ids)?
            };
            output::report(&cleared, json, || {
                format!("cleared {cleared} answered write(s)")
            })
        }
        DeviceCommand::Discard { id } => {
            let core = store.open(None)?;
            let discarded = core.discard(&id)?;
            let synced = core.of_synced_directory()?;
            output::report(&discarded, json, || {
                if discarded && synced {
                    format!(
                        "discarded {id} and what it carried; the next pull writes the item over the file, or removes the file where its item has left the folder"
                    )
                } else if discarded {
                    format!("discarded {id} and what it carried")
                } else {
                    format!(
                        "nothing to discard: {id} is not a refused write, or a write still waits on it"
                    )
                }
            })
        }
        DeviceCommand::Drain => {
            stop_on_interrupt();
            let core = store.open_with_server(named)?;
            let report = core.drain_until(stop_after(None))?;
            output::drained(&report, json)?;
            return Ok(output::drain_exit(&report));
        }
        DeviceCommand::Release { id, reason } => {
            let core = store.open(None)?;
            let marfa_core::ReleaseReport {
                released,
                instance_changed: moved,
            } = match (&id, reason) {
                (Some(id), reason) => core.release_one(id, reason)?,
                (None, Some(reason)) => core.release_reason_report(reason)?,
                (None, None) => {
                    return Err(CliError::Invalid(
                        "name a queued write to release, or a reason to release every write blocked for it".into(),
                    ));
                }
            };
            output::report(&released, json, || {
                let mut said = if let (0, 0, Some(id), Some(reason)) = (released, moved, &id, &reason) {
                    format!("nothing released for {id} with reason {}", reason.as_str())
                } else if released == 0 && moved == 0 {
                    "nothing to release: a write is released only where it is blocked, dead or refused unsent, and never while it waits behind another write"
                        .to_string()
                } else if released == 0 {
                    "nothing released".to_string()
                } else if let Some(id) = &id {
                    format!("released {id}")
                } else {
                    format!("released {released} write(s)")
                };
                if moved > 0 {
                    said.push_str(&format!(
                        "\n{moved} write(s) held blocked instance_changed instead, since the copy is now built from another instance than the one each was made against: release them again to send them there"
                    ));
                }
                said
            })
        }
        DeviceCommand::Withdraw { id } => {
            let withdrawn = store.open_with_server(named)?.withdraw(&id)?;
            output::report(&withdrawn, json, || {
                if withdrawn.is_empty() {
                    format!(
                        "nothing to withdraw: {id} is not dead or blocked key_spent, ancestor_unavailable, conflict_unresolved, failing_alone, instance_changed, record_unread or server_restored"
                    )
                } else {
                    format!(
                        "withdrew {}; the copy holds what the server holds",
                        withdrawn.join(", ")
                    )
                }
            })
        }
        DeviceCommand::Check => {
            let path = store.path()?;
            Core::check_store(path)?;
            output::report(
                &serde_json::json!({ "path": path, "whole": true }),
                json,
                || format!("{} reads whole", path.display()),
            )
        }
        DeviceCommand::SetAside => {
            let done = Core::set_aside_damaged(store.path()?)?;
            output::report(&done, json, || {
                let mut line = format!(
                    "set aside as {}; carried {} write(s) the server has not taken",
                    done.set_aside, done.carried
                );
                if done.unread > 0 {
                    line.push_str(&format!(
                        "\n{} write(s) could not be read{}",
                        done.unread,
                        if done.unread_ids.is_empty() {
                            String::new()
                        } else {
                            format!(": {}", done.unread_ids.join(", "))
                        }
                    ));
                }
                if !done.whole {
                    line.push_str("\nthe queue, or a record that decides how a carried write is sent, could not be read whole, so the store set aside may hold more");
                }
                if done.record_unread > 0 {
                    line.push_str(&format!(
                        "\n{} write(s) held blocked record_unread, since a record that decides how each is sent could not be read: release them to send them without it",
                        done.record_unread
                    ));
                }
                line.push_str("\nhydrate the new store, then drain, to send what it carries");
                line
            })
        }
        DeviceCommand::Unsent => {
            let unsent = Core::read_unsent(store.path()?)?.writes;
            output::list_report(&unsent, None, json, || {
                if unsent.is_empty() {
                    return "the store holds no write the server has not taken".into();
                }
                unsent
                    .iter()
                    .map(|write| {
                        format!(
                            "{} {} {} {}: {}",
                            write.id,
                            write.kind,
                            write.item_id.as_deref().unwrap_or("(no item)"),
                            write.verdict.as_deref().unwrap_or("waiting"),
                            write.body
                        )
                    })
                    .collect::<Vec<_>>()
                    .join("\n")
            })
        }
        DeviceCommand::Status => {
            let status = store.open(None)?.status()?;
            output::report(&status, json, || {
                let listed = |names: &[String]| {
                    if names.is_empty() {
                        "(none)".to_string()
                    } else {
                        printable(&names.join(","))
                    }
                };
                format!(
                    "server {}\ninstance {}\nslice {} at {}\nedge types held whole {}\npinned {}\ncursor {}\nhydration {}\nsynced at {}\ncatalog version {}\n{} item(s), {} edge(s){}",
                    printable(status.server_origin.as_deref().unwrap_or("(none)")),
                    printable(status.instance_id.as_deref().unwrap_or("(none)")),
                    listed(&status.slice_types),
                    status
                        .slice_tier
                        .map(|tier| tier.to_string())
                        .unwrap_or_else(|| "(none)".into()),
                    listed(&status.slice_edge_types),
                    listed(&status.pinned),
                    printable(status.event_cursor.as_deref().unwrap_or("(none)")),
                    status.hydration.as_str(),
                    status.synced_at.as_deref().unwrap_or("(never)"),
                    status
                        .catalog_version
                        .map_or_else(|| "(none)".into(), |version| version.to_string()),
                    status.items,
                    status.edges,
                    match (status.items_listed, status.items_expected) {
                        (Some(listed), Some(expected)) => {
                            format!("\nlisted {listed} of {expected}")
                        }
                        (Some(listed), None) => format!("\nlisted {listed}"),
                        _ => String::new(),
                    }
                ) + &format!("\n{}", file_cache_text(&status.file_cache))
            })
        }
        DeviceCommand::Types { command } => {
            let core = match command {
                TypesCommand::Served => {
                    stop_on_interrupt();
                    store.open_with_server(named)?
                }
                _ => store.open(None)?,
            };
            match command {
                TypesCommand::Served => {
                    let types = core.server_catalog_until(stop_after(None))?.item_types;
                    output::list_report(&types, None, json, || {
                        types.iter().map(type_line).collect::<Vec<_>>().join("\n")
                    })
                }
                TypesCommand::Declare { definitions, file } => {
                    let text = match (definitions, file) {
                        (Some(text), _) => text,
                        (None, Some(path)) => std::fs::read_to_string(&path).map_err(|error| {
                            CliError::Invalid(format!("cannot read {}: {error}", path.display()))
                        })?,
                        (None, None) => unreachable!("one of the two is required"),
                    };
                    marfa_core::refuse_inexact_integers(&text)?;
                    let parsed: serde_json::Value = serde_json::from_str(&text)
                        .map_err(|error| CliError::Invalid(format!("not JSON: {error}")))?;
                    let definitions = match parsed {
                        serde_json::Value::Array(all) => all,
                        one @ serde_json::Value::Object(_) => vec![one],
                        _ => {
                            return Err(CliError::Invalid(
                                "a type definition is a JSON object, or an array of them".into(),
                            ));
                        }
                    };
                    core.declare_types(&definitions)?;
                    output::report(
                        &serde_json::json!({ "declared": definitions.len() }),
                        json,
                        || format!("declared {} type(s)", definitions.len()),
                    )
                }
                TypesCommand::Declared => {
                    let declared = core.declared_types()?;
                    output::list_report(&declared, None, json, || {
                        declared
                            .iter()
                            .filter_map(|held| held["id"].as_str().map(printable))
                            .collect::<Vec<_>>()
                            .join("\n")
                    })
                }
                TypesCommand::List => {
                    let types = core.item_types()?;
                    output::list_report(&types, None, json, || {
                        types.iter().map(type_line).collect::<Vec<_>>().join("\n")
                    })
                }
                TypesCommand::Get { id } => {
                    let held = core.item_type(&id)?;
                    output::report(&held, json, || {
                        let mut lines = vec![type_line(&held)];
                        for (name, value) in [
                            ("title", &held.title_field),
                            ("body", &held.body_field),
                            ("icon", &held.icon),
                            ("link", &held.link_field),
                        ] {
                            if let Some(value) = value {
                                lines.push(format!("  {name} field {}", printable(value)));
                            }
                        }
                        if !held.name_from_body {
                            lines.push("  not named by its body".into());
                        }
                        lines.extend(held.fields.iter().map(field_line));
                        lines.extend(table_lines(&held.tables));
                        lines.join("\n")
                    })
                }
            }
        }
        DeviceCommand::EdgeTypes { command } => {
            let core = match command {
                CatalogCommand::Served => {
                    stop_on_interrupt();
                    store.open_with_server(named)?
                }
                _ => store.open(None)?,
            };
            match command {
                CatalogCommand::Served => {
                    let types = core.server_catalog_until(stop_after(None))?.edge_types;
                    output::list_report(&types, None, json, || {
                        types
                            .iter()
                            .map(edge_type_line)
                            .collect::<Vec<_>>()
                            .join("\n")
                    })
                }
                CatalogCommand::List => {
                    let types = core.edge_types()?;
                    output::list_report(&types, None, json, || {
                        types
                            .iter()
                            .map(edge_type_line)
                            .collect::<Vec<_>>()
                            .join("\n")
                    })
                }
                CatalogCommand::Get { id } => {
                    let held = core.edge_type(&id)?;
                    output::report(&held, json, || {
                        let mut lines = vec![
                            edge_type_line(&held),
                            format!(
                                "  from {} to {}, {} on delete",
                                printable(&held.from_type_constraints.join(",")),
                                printable(&held.to_type_constraints.join(",")),
                                held.cascade_on_delete
                            ),
                        ];
                        lines.extend(held.properties.iter().map(field_line));
                        lines.join("\n")
                    })
                }
            }
        }
    }
    .map(|()| Exit::Done)
}

fn read_only_said(held: u64) -> String {
    if held == 0 {
        String::new()
    } else {
        format!("; {held} item(s) took a new read_only")
    }
}

fn view_line(row: &marfa_core::ViewRow) -> String {
    format!(
        "{} {} at version {}: {}",
        printable(&row.id),
        row.state.as_str(),
        row.version,
        printable(
            row.settings
                .get("title")
                .and_then(serde_json::Value::as_str)
                .unwrap_or("untitled")
        )
    )
}

fn folder_row(row: &marfa_core::FolderRow, json: bool) -> Result<(), CliError> {
    output::report(row, json, || {
        format!(
            "{} {} at version {}: {}",
            printable(&row.id),
            row.state.as_str(),
            row.version,
            printable(row.settings.title.as_deref().unwrap_or("untitled"))
        )
    })
}

fn hydrated_text(report: &marfa_core::HydrateReport) -> String {
    let whole = if report.edge_types.is_empty() {
        String::new()
    } else {
        format!(", {} held whole", printable(&report.edge_types.join(",")))
    };
    let pages = if report.resumed {
        format!("{} page(s), {} in all", report.pages, report.pages_total)
    } else {
        format!("{} page(s)", report.pages)
    };
    let mut line = format!(
        "hydrated {} item(s) and {} edge(s) of {} at {}{whole} in {pages}; cursor {}",
        report.items,
        report.edges,
        printable(&report.types.join(",")),
        report.tier,
        printable(&report.cursor)
    );
    if report.resumed {
        line.push_str("\nresumed the interrupted hydration from the page it had reached");
    }
    if report.in_place {
        line.push_str(
            "\nfilled the copy again over the items it held, taking out the ones the server no longer has",
        );
    }
    if let Some(restart) = report.restarted {
        line.push_str(&format!(
            "\nstarted again from the first page: {} ({})",
            restart.says(),
            restart.as_str()
        ));
    }
    if !report.registered_types.is_empty() {
        line.push_str(&format!(
            "\nregistered {} on the server",
            printable(&report.registered_types.join(","))
        ));
    }
    for held in &report.unregistered_types {
        line.push_str(&format!(
            "\nnot registered: {} ({}): {}",
            printable(&held.id),
            printable(&held.code),
            printable(&held.message)
        ));
    }
    if !report.replaced_types.is_empty() {
        line.push_str(&format!(
            "\nreplaced {} on the server",
            printable(&report.replaced_types.join(","))
        ));
    }
    for held in &report.unreplaced_types {
        line.push_str(&format!(
            "\nnot replaced: {} ({}): {}",
            printable(&held.id),
            printable(&held.code),
            printable(&held.message)
        ));
    }
    line
}

fn parse_file_budget(value: &str) -> Result<marfa_core::FileBudget, CliError> {
    match value {
        "keep-all" => Ok(marfa_core::FileBudget::KeepAll),
        "default" => Ok(marfa_core::FileBudget::Default),
        digits => digits
            .parse()
            .map(marfa_core::FileBudget::Bytes)
            .map_err(|_| {
                CliError::Invalid(format!(
                    "{digits:?} is not a byte count, `keep-all` or `default`"
                ))
            }),
    }
}

fn file_cache_text(cache: &marfa_core::FileCache) -> String {
    let setting = match cache.setting {
        marfa_core::FileBudget::Default => "default".to_string(),
        marfa_core::FileBudget::Bytes(bytes) => format!("{bytes} byte(s)"),
        marfa_core::FileBudget::KeepAll => "keep every file".to_string(),
    };
    let budget = cache
        .budget
        .map_or_else(|| "none".to_string(), |bytes| format!("{bytes} byte(s)"));
    let unreadable = if cache.volume_unreadable {
        " (the disk could not be read, so the default is 2 GiB)"
    } else {
        ""
    };
    let held = match (cache.held, &cache.held_unreadable) {
        (Some(held), _) => format!(
            "{held} byte(s){}",
            cache.removable.map_or_else(String::new, |bytes| format!(
                ", {bytes} of which can be fetched again"
            ))
        ),
        (None, reason) => format!(
            "unknown, the cache could not be read: {}",
            printable(reason.as_deref().unwrap_or("no reason given"))
        ),
    };
    let mut text =
        format!("file budget {setting}, in force {budget}{unreadable}\nfiles held {held}");
    if let Some(failure) = &cache.backup_mark_failure {
        text.push_str(&format!(
            "\nfetched files could not be kept out of backups: {}",
            printable(failure)
        ));
    }
    text.push('\n');
    match &cache.attachments {
        Some(attachments) => text.push_str(&attachments_text(attachments)),
        None => text.push_str("attached files unknown"),
    }
    text
}

fn attachments_text(attachments: &marfa_core::Attachments) -> String {
    let mut text = format!(
        "attached files held {}, {} byte(s) outside the budget",
        attachments.held,
        attachments.held_bytes + attachments.partial_bytes
    );
    if attachments.not_held > 0 {
        text.push_str(&format!(
            "\nattached files not held {}, {} byte(s)",
            attachments.not_held, attachments.not_held_bytes
        ));
        for why in &attachments.not_held_by_reason {
            let reason = match why.reason {
                marfa_core::NotHeldReason::NotFetched => "not fetched yet",
                marfa_core::NotHeldReason::NoRoom => "no room on the disk",
                marfa_core::NotHeldReason::Unreachable => "the server could not be reached",
                marfa_core::NotHeldReason::RateLimited => "the server asked for a longer wait",
                marfa_core::NotHeldReason::Absent => "the server holds none",
                marfa_core::NotHeldReason::Failed => "the fetch failed",
                marfa_core::NotHeldReason::NotInCopy => "the file is outside the slice",
            };
            text.push_str(&format!(
                "\n  {}: {}, {} byte(s){}",
                reason,
                why.attachments,
                why.bytes,
                if why.unstated > 0 {
                    format!(", {} stating no size", why.unstated)
                } else {
                    String::new()
                }
            ));
        }
    }
    text
}

fn given<T>(values: Vec<T>) -> Option<Vec<T>> {
    (!values.is_empty()).then_some(values)
}

fn type_line(held: &marfa_core::ItemType) -> String {
    format!(
        "{}  {}{}  {} field(s)",
        printable(&held.id),
        printable(held.label.as_deref().unwrap_or("(no label)")),
        held.parent
            .as_deref()
            .map_or(String::new(), |parent| format!(
                "  inherits {}",
                printable(parent)
            )),
        held.fields.len()
    ) + &match held.tables.len() {
        0 => String::new(),
        count => format!("  {count} table(s)"),
    }
}

fn table_lines(tables: &serde_json::Map<String, serde_json::Value>) -> Vec<String> {
    let mut lines = Vec::new();
    for (name, table) in tables {
        lines.push(format!("  table {}", printable(name)));
        for (column, definition) in table
            .get("columns")
            .and_then(serde_json::Value::as_object)
            .into_iter()
            .flatten()
        {
            let held = |key: &str| definition.get(key).and_then(serde_json::Value::as_str);
            lines.push(format!(
                "    {}  {}{}{}",
                printable(column),
                printable(held("type").unwrap_or("unknown")),
                if definition.get("required") == Some(&serde_json::Value::Bool(true)) {
                    "  required"
                } else {
                    ""
                },
                held("adds_up").map_or(String::new(), |way| format!(
                    "  adds up as {}",
                    printable(way)
                )),
            ));
        }
    }
    lines
}

fn field_line(field: &marfa_core::TypeField) -> String {
    let words: Vec<String> = field
        .definition
        .get("status_values")
        .and_then(serde_json::Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|entry| {
            Some(format!(
                "{}={}",
                printable(entry.get("value")?.as_str()?),
                printable(entry.get("group")?.as_str()?)
            ))
        })
        .collect();
    format!(
        "  {}  {}{}  from {}{}",
        printable(&field.name),
        printable(&field.r#type),
        if field.required { "  required" } else { "" },
        printable(&field.declared_by),
        if words.is_empty() {
            String::new()
        } else {
            format!("  words {}", words.join(", "))
        }
    )
}

fn edge_type_line(held: &marfa_core::EdgeType) -> String {
    format!(
        "{}  {} / {}  {}{}  written from {}{}",
        printable(&held.id),
        printable(&held.label),
        printable(&held.reverse_label),
        held.cardinality,
        held.reverse_name
            .as_deref()
            .map_or(String::new(), |name| format!(
                "  reverse {}",
                printable(name)
            )),
        match held.written_from {
            marfa_core::WrittenFrom::From => "its from end",
            marfa_core::WrittenFrom::To => "its to end",
            marfa_core::WrittenFrom::None => "no end",
        },
        if held.shipped { "  shipped" } else { "" }
    )
}

fn edge_list(edges: &[marfa_core::Edge], json: bool) -> Result<(), CliError> {
    output::list_report(edges, None, json, || {
        edges.iter().map(edge_line).collect::<Vec<_>>().join("\n")
    })
}

fn changed_lines(changes: &marfa_core::CopyChanges) -> String {
    let mut lines = vec![format!("cursor {}", printable(&changes.cursor))];
    if changes.everything {
        lines.push("everything: read the whole copy again".into());
    }
    for (label, ids) in [
        ("item", &changes.items),
        ("removed item", &changes.removed_items),
        ("edge", &changes.edges),
        ("removed edge", &changes.removed_edges),
    ] {
        lines.extend(ids.iter().map(|id| format!("{label}  {}", printable(id))));
    }
    lines.extend(changes.tables.iter().map(|changed| {
        format!(
            "table  {}  {}",
            printable(&changed.item),
            printable(&changed.table)
        )
    }));
    lines.join("\n")
}

fn edge_one(edge: &marfa_core::Edge, json: bool) -> Result<(), CliError> {
    output::report(edge, json, || edge_line(edge))
}

fn edge_line(edge: &marfa_core::Edge) -> String {
    format!(
        "{}  {} -> {}  {}  v{}",
        printable(&edge.id),
        printable(&edge.from_id),
        printable(&edge.to_id),
        printable(&edge.edge_type),
        edge.version
    )
}

fn blocked_reason() -> impl clap::builder::TypedValueParser<Value = marfa_core::BlockedReason> {
    use clap::builder::TypedValueParser;
    clap::builder::PossibleValuesParser::new(
        marfa_core::BlockedReason::ALL.map(marfa_core::BlockedReason::as_str),
    )
    .try_map(|reason| reason.parse::<marfa_core::BlockedReason>())
}

fn change_line(change: &marfa_core::Change) -> String {
    format!(
        "{} {} (cursor {}){}",
        change.event,
        change
            .item_id
            .as_deref()
            .or(change.edge_id.as_deref())
            .map(printable)
            .unwrap_or_else(|| "-".to_string()),
        printable(&change.cursor),
        match &change.event {
            marfa_core::ChangeEvent::ServerUnreachable(reason) => {
                format!(": {}", printable(&reason.to_string()))
            }
            marfa_core::ChangeEvent::QueueNotDrained(error)
            | marfa_core::ChangeEvent::WatchFailed(error) => {
                format!(": {}", printable(&error.to_string()))
            }
            marfa_core::ChangeEvent::QueueDrained(report) => format!(
                ": {}{}{}",
                crate::output::answered_and_held(report),
                if report.undelivered > 0 {
                    format!("; {} not delivered", report.undelivered)
                } else {
                    String::new()
                },
                report
                    .stopped
                    .as_deref()
                    .or(report.unavailable.as_deref())
                    .map(|why| format!("; {}", printable(why)))
                    .unwrap_or_default()
            ),
            marfa_core::ChangeEvent::Saved(version) => format!(": data version {version}"),
            marfa_core::ChangeEvent::TableFilled(table) => format!(": table {}", printable(table)),
            _ => String::new(),
        }
    )
}

struct Printing {
    json: bool,
    saves: bool,
    stop: &'static AtomicBool,
    problem: Mutex<Option<CliError>>,
    ended: std::sync::mpsc::Sender<()>,
}

impl Printing {
    fn fail(&self, error: CliError) {
        self.problem
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .get_or_insert(error);
        self.stop.store(true, Ordering::Relaxed);
    }
}

impl marfa_core::WatchListener for Printing {
    fn changed(&self, change: &marfa_core::Change) {
        let written = match &change.event {
            marfa_core::ChangeEvent::WatchFailed(error) => {
                let written = output::line_of(change, self.json, || change_line(change));
                self.fail(error.clone().into());
                written
            }
            marfa_core::ChangeEvent::Saved(version) if self.saves => output::line_of(
                &serde_json::json!({ "data_version": version }),
                self.json,
                || format!("saved (data version {version})"),
            ),
            _ => output::line_of(change, self.json, || change_line(change)),
        };
        if let Err(error) = written {
            self.fail(error);
        }
    }

    fn ended(&self, error: Option<marfa_core::CoreError>) {
        if let Some(error) = error {
            self.fail(error.into());
        }
        let _ = self.ended.send(());
    }
}

fn watching(
    core: &Arc<Core>,
    stop: &'static AtomicBool,
    json: bool,
    saves: bool,
    joined: impl FnOnce() -> Result<(), CliError>,
) -> Result<(), CliError> {
    let (ended, done) = std::sync::mpsc::channel();
    let printing = Arc::new(Printing {
        json,
        saves,
        stop,
        problem: Mutex::new(None),
        ended,
    });
    let listening = core.watch(false, printing.clone())?;
    joined()?;
    while !stop.load(Ordering::Relaxed) {
        std::thread::sleep(STOP_POLL);
    }
    // So that nothing is told after the command's last word.
    drop(listening);
    let _ = done.recv_timeout(std::time::Duration::from_secs(5));
    match printing
        .problem
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
        .take()
    {
        Some(error) => Err(error),
        None => Ok(()),
    }
}

const STOP_POLL: std::time::Duration = std::time::Duration::from_millis(100);

struct Store {
    db: Option<PathBuf>,
    reader: bool,
    makes: bool,
}

impl Store {
    fn path(&self) -> Result<&std::path::Path, CliError> {
        self.db.as_deref().ok_or(CliError::NoStoreNamed)
    }

    fn open(&self, session: Option<Session>) -> Result<Core, CliError> {
        let Some(path) = &self.db else {
            return Err(CliError::NoStoreNamed);
        };
        if (self.reader || !self.makes) && !path.exists() {
            return Err(CliError::NoStoreAt(path.clone()));
        }
        if self.reader {
            return Ok(Core::open_reader(path)?);
        }
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
            && !parent.exists()
        {
            std::fs::create_dir_all(parent)?;
        }
        let (server, renew) = Session::split(session);
        let core = Core::open(path, server)?;
        renewing(&core, renew);
        Ok(core)
    }

    /// A reader resolves no server: the core refuses server commands on a reading handle.
    fn open_with_server(&self, named: &Named) -> Result<Core, CliError> {
        if self.reader {
            return self.open(None);
        }
        self.open(Some(named.session()?))
    }
}

fn fill_line(fill: &marfa_core::FillReport) -> String {
    let failed = match &fill.failure {
        Some(reason) => format!(
            "; {} table fill(s) failed, last: {}",
            fill.failed,
            printable(reason)
        ),
        None => String::new(),
    };
    format!(
        "{} table(s) whole, {} read from the server, {} still to fill; {} page(s), {} row(s){failed}",
        fill.whole, fill.online, fill.unfilled, fill.pages, fill.rows
    )
}

#[cfg(test)]
mod view_line_tests {
    use super::view_line;

    #[test]
    fn a_stored_title_stays_on_its_own_line_and_uncoloured() {
        let row = marfa_core::ViewRow {
            id: "v1".into(),
            version: 3,
            state: marfa_core::ItemState::Active,
            settings: serde_json::from_value(serde_json::json!({
                "title": "one\n  forged  view\tcolumn\u{1b}[1;31m"
            }))
            .unwrap(),
        };
        let line = view_line(&row);
        assert_eq!(
            line,
            r"v1 active at version 3: one\u{a}  forged  view\u{9}column\u{1b}[1;31m"
        );
        assert_eq!(line.lines().count(), 1);
    }
}
