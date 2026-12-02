/**
 * What a fixture asks a device to do, and what it answers.
 *
 * The device under test is a separate program, so everything here is an
 * operation a program can be asked to perform and an answer it can report.
 * A refusal arrives as data on `ok`, the way `MarfaClient` reports one, so a
 * fixture asserts a refusal the same way it asserts a success — the device
 * chapters are mostly refusals, and a thrown refusal would have to be caught
 * before it could be read.
 */

export type Tier = "library" | "feed";

/** The tiers a slice holds: one, or `all` for both (`device/slice-held`). */
export type SliceTier = Tier | "all";

/** The status, code and details of a server's answer. */
export interface ServerAnswer {
  status: number;
  code: string | null;
  details: unknown;
}

export interface Refusal {
  /** The adapter's reading of the device's refusal. `unclassified` when it could not read one. */
  code: string;
  /** The code the device named a refusal by itself, such as `not_held`, from the envelope's `local` member or the binding error's `local` property; null when it named none of its own. */
  local: string | null;
  /** What a server sent, from the envelope's `server` member or the binding error's `server` property; null when no server answered. */
  server: ServerAnswer | null;
  /** Everything the device said, kept so a failing assertion can print it. */
  raw: string;
}

export type Outcome<T> =
  { ok: true; value: T } | { ok: false; refusal: Refusal };

/** A `system.folder` item as a device reads it, with the settings it carries. */
export interface FolderItem {
  id: string;
  version: number;
  state: string;
  settings: Record<string, unknown> & { title?: string };
}

export interface Item {
  id: string;
  type: string;
  properties: Record<string, unknown>;
  state: string;
  tier?: Tier | null;
  version: number;
  source: string;
  source_id?: string | null;
  occurred_at: string;
  created_at: string;
  updated_at: string;
  /** Where the item was captured; null where its writer set none. */
  capture_latitude?: number | null;
  capture_longitude?: number | null;
  /** When the item went to the bin; null outside it or where none was kept. */
  trashed_at: string | null;
  /** Whether a connector holds it read only, as the server last answered. */
  read_only: boolean;
  tags: string[];
}

/** What narrows a slice past its types and tier: a folder's member states
 *  and filter. */
export interface SliceQuery {
  states?: string[];
  filter?: string;
  beneath?: string;
}

/** Why a hydration began again from the first page. */
export type HydrateRestart =
  | "instance_changed"
  | "reach_changed"
  | "slice_changed"
  | "catalog_changed"
  | "head_aged_out"
  | "head_past_log"
  | "cursor_refused";

export interface HydrateReport {
  types: string[];
  tier: SliceTier;
  /** The edge types held whole, every edge of each the key can read. */
  edge_types: string[];
  /** The slice's narrowing past its types and tier, absent where it has none. */
  query?: SliceQuery;
  items: number;
  edges: number;
  /** The listing pages this call read, those of a walk it then started
   *  again from the first page included. */
  pages: number;
  /** The listing pages the hydration read in all, those of the interrupted
   *  calls it resumed included. */
  pages_total: number;
  /** Whether this call carried on from the page an interrupted hydration of
   *  the same slice had reached (`device/hydrate-resumes`). */
  resumed: boolean;
  /** Why an interrupted hydration was filled again from the first page
   *  rather than resumed; absent where it was resumed or nothing waited. */
  restarted?: HydrateRestart;
  /** Whether the copy was filled again over the items it held rather than
   *  cleared first (`device/refill-in-place`). */
  in_place: boolean;
  cursor: string;
  /** Types the app declared that the instance did not hold and now does. */
  registered_types: string[];
  /** Declared types the instance did not hold and would not take. */
  unregistered_types: Array<{ id: string; code: string; message: string }>;
  /** Declared `app.*` types the instance held in another definition and now
   *  holds as declared (`device/declared-type-replaced`). */
  replaced_types: string[];
  /** Declared `app.*` types the instance holds in another definition and
   *  would not replace (`device/hydrate-replace-refused`). */
  unreplaced_types: Array<{ id: string; code: string; message: string }>;
}

export interface CatchUpReport {
  applied: number;
  skipped: number;
  /** Items a read of `read_only` changed, which no event brought
   *  (`device/read-only-report`). */
  read_only_held: number;
  cursor: string;
  /** Whether the catch-up changed the catalog the copy holds
   *  (`device/catch-up-catalog-told`). */
  catalog_changed: boolean;
  /** The fill of the tables not yet whole (`device/table-fill-when`). */
  tables: TableFill;
  /** Each table whose state or rows the catch-up changed, its fill included
   *  (`device/changed-tables-catch-up`). */
  changed_tables: Array<{ item: string; table: string }>;
}

/** One pass over the tables a copy holds that are not whole. */
export interface TableFill {
  whole: number;
  online: number;
  unfilled: number;
  pages: number;
  rows: number;
  /** Tables whose read failed, each left to the next pass. */
  failed: number;
  failure: string | null;
}

/** `marfa device tables hold`: the choice, and the fill it ran, if any. */
export interface TableHold {
  type: string;
  table: string;
  was_held: boolean;
  fill: TableFill | null;
}

/** `marfa device tables held`. */
export interface HeldTables {
  choices: { type: string; table: string }[];
  tables: {
    item: string;
    table: string;
    state: "owed" | "filling" | "whole" | "online";
    rows: number;
  }[];
}

/** A change reported by a follow or watch. */
export interface Change {
  event: string;
  item_id: string | null;
  edge_id: string | null;
  cursor: string;
  /** Why the server cannot be reached, on `server.unreachable`
   *  (`device/follow-applies`), or why the queue was not drained, on
   *  `queue.not_drained` (`device/follow-drain-told`). */
  reason: string | null;
  /** What the drain did, on `queue.drained` alone
   *  (`device/follow-drain-told`). */
  drain: DrainReport | null;
  /** The store's data version, on `store.saved` alone
   *  (`device/watch-saves`). */
  data_version?: number;
  /** Table name for `table.filled` (`device/follow-table-filled`). */
  table?: string;
}

/** What a held stream did before it was stopped. */
export interface FollowReport {
  applied: number;
  skipped: number;
  /** Items a read of `read_only` changed, which no event brought
   *  (`device/read-only-report`). */
  read_only_held: number;
  cursor: string;
  /** Streams asked for after the first. */
  reconnects: number;
  /** Asks for a stream that failed and were asked again. */
  failed_opens: number;
  /** Why the last of those failed, or null where none did. */
  last_failure: string | null;
}

/** How the cache of fetched files chooses its budget (`device/file-budget-set`). */
export type FileBudgetSetting = "default" | "keep_all" | { bytes: number };

/** The cache of fetched files as the state report gives it. */
export interface FileCache {
  setting: FileBudgetSetting;
  /** The budget in force, in bytes; null while every file fetched is kept. */
  budget: number | null;
  /** The bytes of the files kept now; null where the cache could not be read. */
  held: number | null;
  /** Why `held` is unknown; null when it is known. */
  held_unreadable: string | null;
  /** The default budget is 2 GiB because the volume could not be read. */
  volume_unreadable: boolean;
  /**
   * Why the file of the bytes fetched last could not be kept out of backups;
   * null once a file of fetched bytes is marked
   * (`device/file-backup-failure-said`).
   */
  backup_mark_failure: string | null;
  /**
   * The files attached to items the copy holds, which stay on the device
   * outside the budget; null from the start of a hydration until one
   * completes (`device/attachment-hydrating`), for a folder's copy, and
   * where the cache cannot be read.
   */
  attachments: Attachments | null;
}

/** Why an attachment's bytes are not held (`device/attachment-reported`). */
export type NotHeldReason =
  | "not_fetched"
  | "no_room"
  | "unreachable"
  | "rate_limited"
  | "absent"
  | "failed"
  | "not_in_copy";

/** The files attached to items the copy holds, as the state report gives them. */
export interface Attachments {
  /** The file items whose bytes the cache holds whole. */
  held: number;
  /** Their bytes, counted once for files that share them. */
  held_bytes: number;
  /** The bytes of partial files of attachments. */
  partial_bytes: number;
  not_held: number;
  /** The bytes the attachments not held state. */
  not_held_bytes: number;
  not_held_by_reason: Array<{
    reason: NotHeldReason;
    attachments: number;
    bytes: number;
    /** How many of them state no size. */
    unstated: number;
  }>;
}

/** What a fetch of the attachments not held did (`device/attachment-fetch`). */
export interface KeptFetch {
  fetched: number;
  fetched_bytes: number;
  attachments: Attachments | null;
}

/** A write `device unsent` lists (`device/wrong-schema-lists`). */
export interface UnsentWrite {
  id: string;
  kind: string;
  item_id: string | null;
  body: string;
  verdict: string | null;
}

/** What `device set-aside` answers (`device/set-aside-answer`). */
export interface SetAsideReport {
  set_aside: string;
  carried: number;
  unread: number;
  unread_ids: string[];
  whole: boolean;
  record_unread: number;
}

export interface Status {
  server_origin?: string | null;
  slice_types: string[];
  slice_tier?: SliceTier | null;
  /** The edge types the slice holds whole. */
  slice_edge_types: string[];
  /** The slice's narrowing past its types and tier, absent where the copy
   *  holds every item of them (`device/report-fields`). */
  slice_query?: SliceQuery;
  /** The items held by id whatever the slice says of them. */
  pinned: string[];
  event_cursor?: string | null;
  /** The instance the copy was hydrated from, as the server's root named it. */
  instance_id?: string | null;
  hydration: "never" | "in_progress" | "complete" | "stale" | "expired";
  items: number;
  /** While a hydration fills the copy, the items its slice held on the
   *  server when it started, where the server counted them. */
  items_expected?: number;
  /** While a hydration fills the copy, the items its listings have brought,
   *  the figure a caller sets against `items_expected`. */
  items_listed?: number;
  edges: number;
  /** Moves each time a refresh changes the catalog the copy holds, and is
   *  null where the copy has never held one. */
  catalog_version: number | null;
  /** When the copy last finished a pull from the server without error, as
   *  an RFC 3339 UTC timestamp, and null where it has not since the store
   *  was made or last cleared. */
  synced_at: string | null;
  file_cache: FileCache;
}

/** A field of an item type, or a property of an edge type. */
export interface TypeField {
  name: string;
  type: string;
  required: boolean;
  /** The name an app shows: the nearest one the chain names, else one made
   *  from the field's name. */
  label: string;
  description: string | null;
  /** The type that declares it: the type itself, or the nearest it inherits it from. */
  declared_by: string;
  /** The definition whole, as the server answers it. */
  definition: Record<string, unknown>;
}

/** An item type as the copy holds it, its inheritance resolved. */
export interface ItemType {
  id: string;
  label: string | null;
  /** The type's own plural, else the one its label makes. */
  plural: string;
  description: string | null;
  parent: string | null;
  version: number;
  fields: TypeField[];
  /** Declared and inherited tables, with resolved labels. */
  tables: Record<string, unknown>;
  title_field: string | null;
  body_field: string | null;
  /** False where an item's body does not name it, from the nearest type
   *  that says; true where none does. */
  name_from_body: boolean;
  /** The icon ID, from the nearest type that sets one. */
  icon: string | null;
  link_field: string | null;
  roles: string[];
  /** The resolved feed expiry window in days, or null when the type has no window. */
  feed_days: number | null;
  /** Where the type came from, as the listing says. */
  origin: "platform" | "registered" | "plugin" | "unknown";
  /** The plugin that installed the type; null for any other origin. */
  plugin: { name: string; version: string } | null;
  /** Whether a person can create items of the type. */
  creatable: boolean;
  /** The `revision` the server last answered for the type; null where it
   *  answered none. */
  revision: string | null;
}

/** An edge type as the copy holds it. */
export interface EdgeType {
  id: string;
  label: string;
  reverse_label: string;
  description: string | null;
  cardinality: string;
  reverse_name: string | null;
  written_from: "from" | "to" | "none";
  from_type_constraints: string[];
  to_type_constraints: string[];
  cascade_on_delete: string;
  properties: TypeField[];
  shipped: boolean;
  /** Whether the server refuses an edge of this type that closes a cycle. */
  acyclic: boolean;
  /** Whether the server refuses an edge of this type from an item its targets could be. */
  flat: boolean;
}

/** What a pin or an unpin answers. */
export interface PinReport {
  id: string;
  /** Whether the item is pinned now. */
  pinned: boolean;
  /** Whether it was pinned before this call. */
  was_pinned: boolean;
}

export interface SearchHit {
  item: Item;
  score: number;
  snippet: string;
}

/** Whether a local list or search was read from a whole copy, from one a
 *  hydration has started and not completed, or from one whose cursor the
 *  event log let go and that a hydration has not yet filled again. */
export type Completeness = "complete" | "partial" | "stale";

/** A local listing, and whether the copy it was read from is whole. */
export interface Listing {
  items: Item[];
  completeness: Completeness;
}

/** A local search, and whether the copy it was read from is whole. */
export interface Found {
  hits: SearchHit[];
  completeness: Completeness;
}

/** The three writes a file attached to an item is, and the text that embeds
 *  the file in that item's body, `null` where no embed names it alone. */
export interface Attached {
  upload: QueuedWrite;
  item: QueuedWrite;
  edge: QueuedWrite;
  embed: string | null;
}

/** One queued write, as the queue reports it.
 *
 *  A `verdict` of `null` is a write the server has not answered. It is not a
 *  seventh verdict (`queue-and-verdicts/verdicts-closed`); it is the absence of one. */
export interface QueuedWrite {
  id: string;
  kind: string;
  item_id: string | null;
  to_id: string | null;
  edge_id: string | null;
  namespace: string | null;
  tag: string | null;
  /** The blob an upload carries, by its hash. */
  blob: string | null;
  base_version: number | null;
  idempotency_key: string;
  /** The writes this one cannot go without, by queue id: the create of a
   *  item it names while the server has not taken it, the creates of both of
   *  an edge's endpoints, the edge's own create, the upload a file item
   *  names. A refusal of one refuses this one (`queue-and-verdicts/depends-on-create` and `queue-and-verdicts/dependency-refused`). */
  depends_on: string[];
  /** The write ahead of this one to the same item or edge, where one was
   *  still to be written when this one was queued. This one is held while
   *  that one has gone out without an answer or is held behind one that
   *  has, and goes on any answer to it (`queue-and-verdicts/held-behind-ahead` and `queue-and-verdicts/answer-frees-follower`); a write
   *  held with nothing it depends on still waiting is held by this. */
  follows: string | null;
  verdict: string | null;
  reason: string | null;
  /** The server's answer, kept whole, because a device reports a verdict and
   *  never acts on one (`queue-and-verdicts/refused-envelope-kept`). */
  answer: string | null;
  /** The terminal or credential refusal, read into its parts
   *  (`queue-and-verdicts/refusal-parts`). */
  refusal: WriteRefusal | null;
  /** The body the write carries, as it goes or went to the server, so a
   *  refused write's content can be read back (`queue-and-verdicts/queue-shows-body`). */
  body: unknown;
  conflicted_copy_id: string | null;
  refusals: number;
  /** The drains in a row in which the write met an environmental failure
   *  (`queue-and-verdicts/streak-counted`). */
  environmental_streak: number;
  /** What the write last met when the failure was environmental
   *  (`queue-and-verdicts/queue-shows-last-failure`). */
  last_failure: LastFailure | null;
  /** The table a row write or an undo names. */
  table: string | null;
  /** The write whose batch a row write was sent in, where it was not the first
   *  (`queue-and-verdicts/rows-joined`), until its writes go apart
   *  (`queue-and-verdicts/rows-refused-others`, `queue-and-verdicts/rows-instance-changed-apart`)
   *  or the queue no longer holds that write. */
  batched_with: string | null;
  conflicts: RowConflict[];
  /** The write's queue number, given when it was queued, never given twice
   *  and never changed (`queue-and-verdicts/queue-number-rises`,
   *  `queue-and-verdicts/queue-number-kept`). Not the order writes are sent
   *  in. */
  seq: number;
  queued_at: string;
  answered_at: string | null;
  /** The highest `seq` the store had given when the answer was stored; null
   *  while unanswered and for an answer stored before the store kept it
   *  (`queue-and-verdicts/answer-queue-number`). */
  answered_after_seq: number | null;
}

/** What a write met that was no answer to it: the HTTP status, null where
 *  nothing answered, and the start of the body where it was text. */
export interface LastFailure {
  status: number | null;
  text: string | null;
}

/** A refused write's refusal, read from the server's envelope once
 *  (`queue-and-verdicts/refusal-parts`). */
export interface WriteRefusal {
  /** The server's code verbatim, or the drain's sentence for a write it
   *  refused unsent. */
  reason: string;
  /** The envelope's `error.code`, where the server refused it. */
  code: string | null;
  message: string | null;
  /** The envelope's `details.errors`. */
  fields: Array<{ field: string; message: string }>;
  /** The item the write named is in the bin. */
  trashed: boolean;
  /** The grant the credential lacks, where the refusal names one. */
  grant: { kind: string; name: string; level: string } | null;
}

/** An edge as the working copy holds it. */
export interface Edge {
  id: string;
  from_id: string;
  to_id: string;
  edge_type: string;
  properties: Record<string, unknown>;
  version: number;
}

/** What a drain did (`queue-and-verdicts/report-sent-write`). */
export interface DrainReport {
  /** Writes the server answered this pass, whatever it answered
   *  (`queue-and-verdicts/count-answered`). */
  answered: number;
  /** Writes it did not send because a write they depend on, or the write
   *  ahead of them to the same item or edge, has no answer yet
   *  (`queue-and-verdicts/count-held`). */
  held: number;
  /** Writes it could not deliver, each waiting for the next drain or, for an
   *  upload whose bytes cannot be opened, for a person
   *  (`queue-and-verdicts/count-undelivered`). */
  undelivered: number;
  /** Writes it gave a verdict without sending: refused for a write they
   *  waited on or for bytes no longer held, or settled by another write's
   *  answer (`queue-and-verdicts/count-unsent`). */
  unsent: number;
  /** Writes whose request could not be made, each counted and waiting. */
  unmade: number;
  /** Why the pass ended before the queue was through, where it did. */
  unavailable: string | null;
  verdicts: DrainVerdict[];
  /** Why the drain stopped before the queue was empty. A refused credential
   *  ends a pass early here (`queue-and-verdicts/credential-stops-drain`); an answer on
   *  another contract ends one as a refusal instead (`device/contract-drain-ends`). */
  stopped: string | null;
  /** The sources the server said the credential's key does not claim, where
   *  a create naming one was refused for it (`queue-and-verdicts/unclaimed-reported`). */
  unclaimed_sources: string[];
  /** The longest `Retry-After` the server asked for this pass. */
  retry_after_seconds: number | null;
}

export interface DrainVerdict {
  id: string;
  kind: string;
  item_id: string | null;
  edge_id: string | null;
  /** One of the six, or `null` where the write was sent and not answered. */
  verdict: string | null;
  reason: string | null;
  conflicted_copy_id: string | null;
  refusals: number;
  /** The server answered from its idempotency record rather than writing
   *  (`queue-and-verdicts/replayed-reported`). */
  replayed: boolean;
  /** The fields the server resolved, on `merged` or `conflicted`. */
  merged_fields: string[];
  /** The terminal or credential refusal, read into its parts. */
  refusal: WriteRefusal | null;
  /** On a `conflicted` row write, each row and column whose value it replaced unseen
   *  (`queue-and-verdicts/rows-conflicts-named`). */
  conflicts: RowConflict[];
}

export interface RowConflict {
  row: string;
  column: string;
}

/** What a link or an embed in a body names (`device/body-links-read`). */
export type BodyTarget =
  | { state: "item"; id: string }
  | { state: "pending" }
  | { state: "missing" }
  | { state: "ambiguous" }
  | { state: "refused"; reason: string };

export interface BodyName {
  /** As the body carries it: `[[Note|shown]]`, `![[photo.png]]`. */
  text: string;
  /** What it is read as. */
  name: string;
  target: BodyTarget;
}

export interface BodyLinks {
  links: BodyName[];
  /** Embeds of files; an embed of a note is text. */
  embeds: BodyName[];
}

/** One part of a link, trimmed, placed in UTF-16 code units. */
export interface LinkPart {
  text: string;
  start: number;
  end: number;
}

/** A link in a text, as `device/link-parts` reads it. */
export interface LinkParts {
  /** As it appears, brackets included. */
  text: string;
  start: number;
  end: number;
  /** The text between the brackets, trimmed. */
  target: string;
  name: LinkPart;
  heading: LinkPart | null;
  /** The row a `#^` names, in place of a heading. */
  row: LinkPart | null;
  alias: LinkPart | null;
}

/** What a link could name, from the copy alone (`device/link-candidates`). */
export interface LinkCandidates {
  target: string;
  state: "bound" | "ambiguous" | "unresolved";
  item: string | null;
  candidates: string[];
}

/** A create, before it is queued. */
export interface Draft {
  type: string;
  properties?: Record<string, unknown>;
  /** The properties as JSON text, sent as written where `properties` could
   *  not carry them: digits a number would round. Wins over `properties`. */
  propertiesText?: string;
  tags?: string[];
  tier?: Tier;
  /** The state to create it in; the default is active. */
  state?: "active" | "archived" | "trashed";
  /** Both or neither. */
  captureLatitude?: number;
  captureLongitude?: number;
  /** Edge type to the ids of the items it points at, queued and sent with
   *  the create as one write (`device/create-fields-one-write`). */
  edges?: Record<string, string[]>;
  source?: string;
  sourceId?: string;
  occurredAt?: string;
  id?: string;
  /** Optional on a create, and carried when given
   *  (`queue-and-verdicts/create-version-sent`). */
  version?: number;
}

/** An edit, before it is queued. */
export interface Edit {
  properties: Record<string, unknown>;
  /** Required. An update queued without one is refused before it is sent. */
  version?: number;
  /** The version is one read before the version the copy holds, and the
   *  server merges the edit against it (`queue-and-verdicts/as-read-sent-on-read`). */
  asRead?: boolean;
  /** The server refuses the edit, merging nothing, where the item has moved
   *  past `version` (`queue-and-verdicts/exact-update-sent`). */
  exact?: boolean;
  /** The type to move the item to; sent as a retype. */
  type?: string;
  /** The tier to move the item to. */
  tier?: "library" | "feed";
  /** The item's own time. */
  occurredAt?: string;
  /** Gives the item no time of its own again, so it is its creation time
   *  (`device/edit-occurred-at`). */
  clearOccurredAt?: boolean;
  /** The properties are the item's whole properties, so one left out is
   *  cleared (`queue-and-verdicts/whole-sent-replace`). */
  replace?: boolean;
  /** Properties to remove from the item, leaving every other
   *  (`queue-and-verdicts/clear-property-sent`). */
  clear?: string[];
}

/** An edge, before it is queued. */
export interface EdgeDraft {
  source: string;
  target: string;
  type: string;
  properties?: Record<string, unknown>;
  /** The properties as JSON text, where a number's digits are the point and a
   *  JavaScript value would have rounded them. */
  propertiesText?: string;
  id?: string;
}

/** Narrowing for a local search: the state axis, a type with its subtree,
 *  tags, a listing-grammar expression and `beneath`, each read as the list
 *  reads it. */
export interface SearchFilters {
  /** One state, or several: an item in any of them matches. */
  state?: string | string[];
  allStates?: boolean;
  /** One type, or several: an item any of them selects matches. */
  type?: string | string[];
  tier?: Tier;
  tags?: string[];
  /** Exclusive lower bound on the item's own time. */
  occurredAfter?: string;
  /** Exclusive upper bound on the same. */
  occurredBefore?: string;
  /** An expression in the server's listing grammar, the `filter` of `GET /items`; a `backref` condition is refused. */
  filter?: string;
  /** An item and everything it reaches along `parent-of` edges. */
  beneath?: string;
}

export interface ListFilters {
  /** One type, or several: an item any of them selects matches. */
  type?: string | string[];
  /** One state, or several: an item in any of them matches. */
  state?: string | string[];
  allStates?: boolean;
  /** Exclusive lower bound on the item's own time. */
  occurredAfter?: string;
  /** Exclusive upper bound on the same. */
  occurredBefore?: string;
  tier?: Tier;
  tags?: string[];
  limit?: number;
  /** Only the items stamped with this source. */
  source?: string;
  /** Inclusive lower bound on the time the item was last changed. */
  updatedAfter?: string;
  /** Exclusive upper bound on the same. */
  updatedBefore?: string;
  /** The server's own names: a time, or `properties.<name>`. Unset, the
   *  server's own order. */
  sort?: "created_at" | "updated_at" | "occurred_at" | `properties.${string}`;
  direction?: "asc" | "desc";
  /** An expression in the server's listing grammar, the `filter` of `GET /items`; a `backref` condition is refused. */
  filter?: string;
  /** An item and everything it reaches along `parent-of` edges. */
  beneath?: string;
}

/**
 * A device, as the fixtures drive it.
 *
 * One operation per thing a device can be asked to do.
 */
export interface DeviceUnderTest {
  /** The store this device reads and writes. One device, one store. */
  readonly store: string;

  /** With `inPlaceOnly`, a fill that is refused `copy_expired`, leaving the
   *  copy as it was, wherever it could not fill a stale copy in place
   *  (`device/refill-in-place-only`). A refusal of the credential or the
   *  reach by the server still ends a stale copy
   *  (`device/refill-in-place-only-server-ends`). */
  hydrate(
    types: string[],
    tier: SliceTier,
    options?: { edgeTypes?: string[]; inPlaceOnly?: boolean },
  ): Promise<Outcome<HydrateReport>>;
  /** Hold one item by id, whatever the slice says of it, read now. */
  pin(id: string): Promise<Outcome<PinReport>>;
  /** Stop holding an item by id; one outside the slice goes once no write to
   *  it waits. */
  unpin(id: string): Promise<Outcome<PinReport>>;
  catchUp(): Promise<Outcome<CatchUpReport>>;
  list(filters?: ListFilters): Promise<Outcome<Item[]>>;
  get(id: string): Promise<Outcome<Item>>;
  search(
    query: string,
    filters?: SearchFilters,
    limit?: number,
  ): Promise<Outcome<SearchHit[]>>;
  /** Every queued write and what became of it. */
  queue(): Promise<Outcome<QueuedWrite[]>>;
  status(): Promise<Outcome<Status>>;
  /** The item types the copy holds, read from it alone. */
  itemTypes(): Promise<Outcome<ItemType[]>>;
  itemType(id: string): Promise<Outcome<ItemType>>;
  /** The edge types the copy holds, read from it alone. */
  edgeTypes(): Promise<Outcome<EdgeType[]>>;
  edgeType(id: string): Promise<Outcome<EdgeType>>;
  /** The item types the server holds, read from it now; the copy is left as it is. */
  servedItemTypes(): Promise<Outcome<ItemType[]>>;
  /** The edge types the server holds, read from it now; the copy is left as it is. */
  servedEdgeTypes(): Promise<Outcome<EdgeType[]>>;

  /** Write a new item into the working copy and queue it. */
  create(draft: Draft): Promise<Outcome<QueuedWrite>>;
  /** Change an item in the working copy and queue the change. */
  update(id: string, edit: Edit): Promise<Outcome<QueuedWrite>>;
  /** Send what the queue holds. One pass. */
  drain(): Promise<Outcome<DrainReport>>;
  /** Release the named write, optionally checking its reason, or every write blocked for a reason. */
  release(
    target: { id: string; reason?: string } | { reason: string },
  ): Promise<Outcome<number>>;
  /**
   * Take a write that can never be sent out of the queue, and put the copy
   * back to what the server holds. Answers the id of every write taken out
   * of the queue, those of a row write's batch included, or an empty list
   * where the write was not one a withdraw takes.
   */
  withdraw(id: string): Promise<Outcome<string[]>>;
  /**
   * Clear the writes the server has answered, and say how many went. With
   * `ids`, only those named, and none for an empty list.
   */
  forget(ids?: string[]): Promise<Outcome<number>>;

  /** Move an item to the bin locally and queue the delete. */
  deleteItem(id: string): Promise<Outcome<QueuedWrite>>;
  /**
   * Destroy an item in the bin on the server now, never queued, and take it
   * out of the copy once the server answers.
   */
  purgeItem(
    id: string,
    version?: number,
  ): Promise<Outcome<{ id: string; purged: boolean }>>;
  /** A page of the server's bin, read online and held nowhere in the copy. */
  bin(options?: {
    type?: string;
    cursor?: string;
    limit?: number;
  }): Promise<Outcome<{ data: Item[]; next_cursor: string | null }>>;
  /**
   * Take an item out of the bin and queue the restore: locally where the
   * copy holds it, and by id, showing nothing until the server answers,
   * where it does not.
   */
  restoreItem(id: string): Promise<Outcome<QueuedWrite>>;
  /**
   * Move an item to another lifecycle state. With `from`, refuse unless the
   * copy shows the item in that state (`queue-and-verdicts/transition-from-held`).
   */
  transitionItem(
    id: string,
    state: string,
    from?: string,
  ): Promise<Outcome<QueuedWrite>>;
  /** Link two items. An edge is its own write. */
  createEdge(edge: EdgeDraft): Promise<Outcome<QueuedWrite>>;
  /**
   * Judge an edge as a create of it would be judged, queueing nothing. It
   * answers `ok` where the copy finds nothing to refuse.
   */
  checkEdge(edge: EdgeDraft): Promise<Outcome<{ refused: false }>>;
  /**
   * Judge a move of one of an edge's ends as `updateEdge` would judge it,
   * whatever version the edit would carry, queueing nothing. It answers `ok`
   * where the copy finds nothing to refuse.
   */
  checkEdgeMove(
    id: string,
    to: { from_id: string } | { to_id: string },
  ): Promise<Outcome<{ refused: false }>>;
  /**
   * Change an edge's properties, or move one of its ends, in one write. An
   * edit that names no property and no new end queues no write and answers
   * `null`.
   */
  updateEdge(
    id: string,
    edit: {
      properties: Record<string, unknown>;
      version?: number;
      from_id?: string;
      to_id?: string;
    },
  ): Promise<Outcome<QueuedWrite | null>>;
  deleteEdge(id: string): Promise<Outcome<QueuedWrite>>;
  /** The edges the copy holds from one item. */
  edgesFrom(item: string): Promise<Outcome<Edge[]>>;
  /** The edges the copy holds to one item. */
  edgesTo(item: string): Promise<Outcome<Edge[]>>;
  /** One tag, as its own write. */
  addTag(item: string, tag: string): Promise<Outcome<QueuedWrite>>;
  removeTag(item: string, tag: string): Promise<Outcome<QueuedWrite>>;
  /** The item's tags, written whole. */
  replaceTags(item: string, tags: string[]): Promise<Outcome<QueuedWrite>>;
  /** One extension namespace, as its own write, guarded by the namespace's
   *  `revision` the caller read where it names one. */
  writeExtension(
    item: string,
    namespace: string,
    body: Record<string, unknown>,
    readRevision?: string,
  ): Promise<Outcome<QueuedWrite>>;
  deleteExtension(
    item: string,
    namespace: string,
    readRevision?: string,
  ): Promise<Outcome<QueuedWrite>>;

  /** Hold a file's bytes beside the store and queue their upload. */
  putBlob(path: string, mimeType?: string): Promise<Outcome<QueuedWrite>>;
  /** Where a blob's bytes are held, fetched first where they are not. */
  blob(hash: string): Promise<Outcome<{ hash: string; path: string }>>;
  /**
   * Shows the file budget, or sets it to `value`: a byte count, `keep-all`
   * or `default`, and trims to it. With `trim`, also trims to the budget in
   * force. `trimmed_bytes` is the bytes taken, null where nothing was set or
   * trimmed.
   */
  fileBudget(
    value?: string,
    options?: { trim?: boolean },
  ): Promise<Outcome<{ file_cache: FileCache; trimmed_bytes: number | null }>>;
  /**
   * Fetches the bytes of every attachment the cache does not hold whole,
   * smallest first, stopping where the volume has no room or the server
   * cannot be reached.
   */
  fetchKept(): Promise<Outcome<KeptFetch>>;
  /** The thumbnail an item carries, read from the copy; its bytes to `out`. */
  thumbnail(
    id: string,
    out: string,
  ): Promise<
    Outcome<{
      id: string;
      thumbnail: {
        mime_type: string;
        size_bytes: number;
        path: string | null;
      } | null;
    }>
  >;
  /** A file attached to an item: the upload, the file item, the edge, and
   *  the text that embeds the file in the item's body. */
  attach(
    item: string,
    path: string,
    options?: { mimeType?: string; title?: string; type?: string; tier?: Tier },
  ): Promise<Outcome<Attached>>;

  /** A file added as an item of its own: the upload, the file item. */
  addFile(
    path: string,
    options?: {
      mimeType?: string;
      title?: string;
      type?: string;
      tier?: Tier;
      tags?: string[];
    },
  ): Promise<Outcome<QueuedWrite[]>>;

  /** A second device over the same store, for the one-writer rule. */
  reopen(options?: { url?: string; key?: string }): DeviceUnderTest;
}
