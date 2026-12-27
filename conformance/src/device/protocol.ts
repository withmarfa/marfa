export type Tier = "library" | "feed";

export type SliceTier = Tier | "all";

export interface ServerAnswer {
  status: number;
  code: string | null;
  details: unknown;
}

export interface Refusal {
  code: string;
  local: string | null;
  server: ServerAnswer | null;
  raw: string;
}

export type Outcome<T> =
  { ok: true; value: T } | { ok: false; refusal: Refusal };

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
  last_activity_at: string;
  capture_latitude?: number | null;
  capture_longitude?: number | null;
  trashed_at: string | null;
  restored_at: string | null;
  read_only: boolean;
  read_only_reason?: string | null;
  tags: string[];
}

export interface SliceQuery {
  states?: string[];
  filter?: string;
  beneath?: string;
}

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
  edge_types: string[];
  query?: SliceQuery;
  items: number;
  edges: number;
  pages: number;
  pages_total: number;
  resumed: boolean;
  restarted?: HydrateRestart;
  in_place: boolean;
  cursor: string;
  registered_types: string[];
  unregistered_types: Array<{ id: string; code: string; message: string }>;
  replaced_types: string[];
  unreplaced_types: Array<{ id: string; code: string; message: string }>;
}

export interface CatchUpReport {
  applied: number;
  skipped: number;
  read_only_held: number;
  cursor: string;
  catalog_changed: boolean;
  tables: TableFill;
  changed_tables: Array<{ item: string; table: string }>;
}

export interface TableFill {
  whole: number;
  online: number;
  unfilled: number;
  pages: number;
  rows: number;
  failed: number;
  failure: string | null;
}

export interface TableHold {
  type: string;
  table: string;
  was_held: boolean;
  fill: TableFill | null;
}

export interface HeldTables {
  choices: { type: string; table: string }[];
  tables: {
    item: string;
    table: string;
    state: "owed" | "filling" | "whole" | "online";
    rows: number;
  }[];
}

export interface Change {
  event: string;
  item_id: string | null;
  edge_id: string | null;
  cursor: string;
  reason: string | null;
  drain: DrainReport | null;
  data_version?: number;
  table?: string;
}

export interface FollowReport {
  applied: number;
  skipped: number;
  read_only_held: number;
  cursor: string;
  reconnects: number;
  failed_opens: number;
  last_failure: string | null;
}

export type FileBudgetSetting = "default" | "keep_all" | { bytes: number };

export interface FileCache {
  setting: FileBudgetSetting;
  budget: number | null;
  held: number | null;
  held_unreadable: string | null;
  removable: number | null;
  volume_unreadable: boolean;
  backup_mark_failure: string | null;
  attachments: Attachments | null;
}

export type NotHeldReason =
  | "not_fetched"
  | "no_room"
  | "unreachable"
  | "rate_limited"
  | "absent"
  | "failed"
  | "not_in_copy";

export interface Attachments {
  held: number;
  held_bytes: number;
  partial_bytes: number;
  not_held: number;
  not_held_bytes: number;
  not_held_by_reason: Array<{
    reason: NotHeldReason;
    attachments: number;
    bytes: number;
    unstated: number;
  }>;
}

export interface KeptFetch {
  fetched: number;
  fetched_bytes: number;
  attachments: Attachments | null;
}

export interface UnsentWrite {
  id: string;
  kind: string;
  item_id: string | null;
  body: string;
  verdict: string | null;
}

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
  slice_edge_types: string[];
  slice_query?: SliceQuery;
  pinned: string[];
  event_cursor?: string | null;
  instance_id?: string | null;
  hydration: "never" | "in_progress" | "complete" | "stale" | "expired";
  items: number;
  items_expected?: number;
  items_listed?: number;
  edges: number;
  catalog_version: number | null;
  synced_at: string | null;
  file_cache: FileCache;
}

export interface TypeField {
  name: string;
  type: string;
  required: boolean;
  label: string;
  description: string | null;
  declared_by: string;
  definition: Record<string, unknown>;
}

export interface ItemType {
  id: string;
  label: string | null;
  plural: string;
  description: string | null;
  parent: string | null;
  version: number;
  fields: TypeField[];
  tables: Record<string, unknown>;
  title_field: string | null;
  body_field: string | null;
  name_from_body: boolean;
  icon: string | null;
  link_field: string | null;
  roles: string[];
  feed_days: number | null;
  origin: "platform" | "registered" | "plugin" | "unknown";
  plugin: { name: string; version: string } | null;
  creatable: boolean;
  revision: string | null;
}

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
  acyclic: boolean;
  flat: boolean;
}

export interface PinReport {
  id: string;
  pinned: boolean;
  was_pinned: boolean;
}

export interface SearchHit {
  item: Item;
  score: number;
  snippet: string;
}

export type Completeness = "complete" | "partial" | "stale";

export interface Listing {
  items: Item[];
  completeness: Completeness;
}

export interface Found {
  hits: SearchHit[];
  completeness: Completeness;
}

export interface Attached {
  upload: QueuedWrite;
  item: QueuedWrite;
  edge: QueuedWrite;
  embed: string | null;
}

export interface QueuedWrite {
  id: string;
  kind: string;
  item_id: string | null;
  to_id: string | null;
  edge_id: string | null;
  namespace: string | null;
  tag: string | null;
  blob: string | null;
  base_version: number | null;
  idempotency_key: string;
  depends_on: string[];
  follows: string | null;
  verdict: string | null;
  reason: string | null;
  answer: string | null;
  refusal: WriteRefusal | null;
  body: unknown;
  conflicted_copy_id: string | null;
  refusals: number;
  environmental_streak: number;
  last_failure: LastFailure | null;
  table: string | null;
  batched_with: string | null;
  conflicts: RowConflict[];
  seq: number;
  queued_at: string;
  answered_at: string | null;
  answered_after_seq: number | null;
}

export interface LastFailure {
  status: number | null;
  text: string | null;
}

export interface WriteRefusal {
  reason: string;
  code: string | null;
  message: string | null;
  fields: Array<{ field: string; message: string }>;
  trashed: boolean;
  grant: { kind: string; name: string; level: string } | null;
}

export interface Edge {
  id: string;
  from_id: string;
  to_id: string;
  edge_type: string;
  properties: Record<string, unknown>;
  version: number;
}

export interface DrainReport {
  answered: number;
  held: number;
  undelivered: number;
  unsent: number;
  unmade: number;
  unavailable: string | null;
  verdicts: DrainVerdict[];
  stopped: string | null;
  unclaimed_sources: string[];
  retry_after_seconds: number | null;
}

export interface DrainVerdict {
  id: string;
  kind: string;
  item_id: string | null;
  edge_id: string | null;
  verdict: string | null;
  reason: string | null;
  conflicted_copy_id: string | null;
  refusals: number;
  replayed: boolean;
  merged_fields: string[];
  refusal: WriteRefusal | null;
  conflicts: RowConflict[];
}

export interface RowConflict {
  row: string;
  column: string;
}

export type BodyTarget =
  | { state: "item"; id: string }
  | { state: "pending" }
  | { state: "missing" }
  | { state: "ambiguous" }
  | { state: "refused"; reason: string };

export interface BodyName {
  text: string;
  name: string;
  target: BodyTarget;
}

export interface BodyLinks {
  links: BodyName[];
  embeds: BodyName[];
}

export interface LinkPart {
  text: string;
  start: number;
  end: number;
}

export interface LinkParts {
  text: string;
  start: number;
  end: number;
  target: string;
  name: LinkPart;
  heading: LinkPart | null;
  row: LinkPart | null;
  alias: LinkPart | null;
}

export interface LinkCandidates {
  target: string;
  state: "bound" | "ambiguous" | "unresolved";
  item: string | null;
  candidates: string[];
}

export interface Draft {
  type: string;
  properties?: Record<string, unknown>;
  /** As written, where a number's digits would round as a JavaScript value. */
  propertiesText?: string;
  tags?: string[];
  tier?: Tier;
  state?: "active" | "archived" | "trashed";
  captureLatitude?: number;
  captureLongitude?: number;
  edges?: Record<string, string[]>;
  source?: string;
  sourceId?: string;
  occurredAt?: string;
  id?: string;
  version?: number;
}

export interface Edit {
  properties: Record<string, unknown>;
  version?: number;
  asRead?: boolean;
  exact?: boolean;
  type?: string;
  tier?: "library" | "feed";
  occurredAt?: string;
  clearOccurredAt?: boolean;
  replace?: boolean;
  clear?: string[];
}

export interface EdgeDraft {
  source: string;
  target: string;
  type: string;
  properties?: Record<string, unknown>;
  /** As written, where a number's digits would round as a JavaScript value. */
  propertiesText?: string;
  id?: string;
}

export interface SearchFilters {
  state?: string | string[];
  allStates?: boolean;
  type?: string | string[];
  tier?: Tier;
  tags?: string[];
  source?: string;
  occurredAfter?: string;
  occurredBefore?: string;
  updatedAfter?: string;
  updatedBefore?: string;
  filter?: string;
  beneath?: string;
}

export interface ListFilters {
  type?: string | string[];
  state?: string | string[];
  allStates?: boolean;
  occurredAfter?: string;
  occurredBefore?: string;
  tier?: Tier;
  tags?: string[];
  limit?: number;
  source?: string;
  updatedAfter?: string;
  updatedBefore?: string;
  sort?:
    | "created_at"
    | "updated_at"
    | "occurred_at"
    | "last_activity_at"
    | `properties.${string}`;
  direction?: "asc" | "desc";
  filter?: string;
  beneath?: string;
}

export interface DeviceUnderTest {
  readonly store: string;

  hydrate(
    types: string[],
    tier: SliceTier,
    options?: { edgeTypes?: string[]; inPlaceOnly?: boolean },
  ): Promise<Outcome<HydrateReport>>;
  refill(): Promise<Outcome<HydrateReport>>;
  pin(id: string): Promise<Outcome<PinReport>>;
  unpin(id: string): Promise<Outcome<PinReport>>;
  catchUp(): Promise<Outcome<CatchUpReport>>;
  list(filters?: ListFilters): Promise<Outcome<Item[]>>;
  get(id: string): Promise<Outcome<Item>>;
  search(
    query: string,
    filters?: SearchFilters,
    limit?: number,
  ): Promise<Outcome<SearchHit[]>>;
  queue(): Promise<Outcome<QueuedWrite[]>>;
  status(): Promise<Outcome<Status>>;
  itemTypes(): Promise<Outcome<ItemType[]>>;
  itemType(id: string): Promise<Outcome<ItemType>>;
  edgeTypes(): Promise<Outcome<EdgeType[]>>;
  edgeType(id: string): Promise<Outcome<EdgeType>>;
  servedItemTypes(): Promise<Outcome<ItemType[]>>;
  servedEdgeTypes(): Promise<Outcome<EdgeType[]>>;

  create(draft: Draft): Promise<Outcome<QueuedWrite>>;
  update(id: string, edit: Edit): Promise<Outcome<QueuedWrite>>;
  drain(): Promise<Outcome<DrainReport>>;
  release(
    target: { id: string; reason?: string } | { reason: string },
  ): Promise<Outcome<number>>;
  withdraw(id: string): Promise<Outcome<string[]>>;
  forget(ids?: string[]): Promise<Outcome<number>>;

  deleteItem(id: string): Promise<Outcome<QueuedWrite>>;
  trashNamedItem(id: string): Promise<Outcome<QueuedWrite>>;
  purgeItem(
    id: string,
    version?: number,
  ): Promise<Outcome<{ id: string; purged: boolean }>>;
  bin(options?: {
    type?: string;
    cursor?: string;
    limit?: number;
  }): Promise<Outcome<{ data: Item[]; next_cursor: string | null }>>;
  restoreItem(id: string): Promise<Outcome<QueuedWrite>>;
  transitionItem(
    id: string,
    state: string,
    from?: string,
  ): Promise<Outcome<QueuedWrite>>;
  createEdge(edge: EdgeDraft): Promise<Outcome<QueuedWrite>>;
  checkEdge(edge: EdgeDraft): Promise<Outcome<{ refused: false }>>;
  checkEdgeMove(
    id: string,
    to: { from_id: string } | { to_id: string },
  ): Promise<Outcome<{ refused: false }>>;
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
  edgesFrom(item: string): Promise<Outcome<Edge[]>>;
  edgesTo(item: string): Promise<Outcome<Edge[]>>;
  addTag(item: string, tag: string): Promise<Outcome<QueuedWrite>>;
  removeTag(item: string, tag: string): Promise<Outcome<QueuedWrite>>;
  replaceTags(item: string, tags: string[]): Promise<Outcome<QueuedWrite>>;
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

  putBlob(path: string, mimeType?: string): Promise<Outcome<QueuedWrite>>;
  blob(hash: string): Promise<Outcome<{ hash: string; path: string }>>;
  fileBudget(
    value?: string,
    options?: { trim?: boolean },
  ): Promise<Outcome<{ file_cache: FileCache; trimmed_bytes: number | null }>>;
  fetchKept(): Promise<Outcome<KeptFetch>>;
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
  attach(
    item: string,
    path: string,
    options?: { mimeType?: string; title?: string; type?: string; tier?: Tier },
  ): Promise<Outcome<Attached>>;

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

  reopen(options?: { url?: string; key?: string }): DeviceUnderTest;
}
