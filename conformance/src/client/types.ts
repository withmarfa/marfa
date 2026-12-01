/** The core item — materialized current state */
export interface MarfaItem {
  id: string; // UUIDv7, server-generated
  type: string; // Type identifier: "core.note", "core.media.book", "acme.deal"
  properties: Record<string, unknown>; // Typed data validated against the type schema
  source: string | null;
  source_id: string | null;
  /** Whether connectors hold the item read only, worked out on each read. */
  read_only: boolean;
  /** The item's page at the sign-in address, worked out on each read. */
  web_url: string;
  /** `marfa://`, the instance's id, then the item's id. */
  app_url: string;
  state: string; // Lifecycle state, such as "active", "archived", "trashed" or "revoked"
  created_at: string; // ISO 8601
  updated_at: string | null;
  /** The later of the item's last write and its rows' last change. */
  last_activity_at?: string;
  occurred_at: string | null; // When the item's content happened (nullable, defaults to created_at)
  tier?: "library" | "feed"; // Items are either curated library content or transient feed content.
  version: number; // Revision number, starts at 1, increments on update
  schema_version: number; // Type schema version this item was validated against
  capture_latitude: number | null;
  capture_longitude: number | null;
  /** When the item went to the bin; null outside it. */
  trashed_at: string | null;
  /** Present on an item a cascading edge took into the bin, while it stays there. */
  trashed_by_cascade?: boolean;
  /** The item whose trash took this one, to a key that may read its type. */
  trashed_with?: string;
  /**
   * Hydrated relationships. Keyed by edge_type → the first page of that type.
   * Empty object `{}` when the item has no edges.
   */
  edges?: Record<string, PaginatedResult<MarfaEdge>>;
}

/** Mutable metadata sidecar — tags and extensions */
export interface MarfaMetadata {
  item_id: string;
  tags: string[];
  extensions?: Record<string, Record<string, unknown>>;
  updated_at: string | null;
}

/** An item's properties and fields as they stood at an earlier version,
 *  under the type the item had then. */
export interface MarfaVersion {
  id: string;
  item_id: string;
  version: number;
  properties: Record<string, unknown>;
  type: string;
  tier: "library" | "feed";
  occurred_at: string;
  source_id: string | null;
  writer: { kind: string; id: string; name: string } | null;
  created_at: string;
}

export type EdgeCardinality =
  "one-to-one" | "one-to-many" | "many-to-one" | "many-to-many";

export type EdgeCascadeBehavior = "cascade" | "orphan" | "block" | "with-hosts";

/** A typed, first-class relationship between two items. */
export interface MarfaEdge {
  id: string;
  from_id: string;
  to_id: string;
  edge_type: string;
  properties: Record<string, unknown>;
  created_at: string;
  updated_at: string;
  version: number;
}

export interface EdgeTypeRegistration {
  id: string;
  /** Left out, the last segment of the `id` makes it. */
  label?: string;
  reverse_label?: string;
  description?: string;
  cardinality: EdgeCardinality;
  from_type_constraints?: string[];
  to_type_constraints?: string[];
  cascade_on_delete?: EdgeCascadeBehavior;
  property_schema?: Record<string, unknown>;
  reverse_name?: string;
  written_from?: "from" | "to" | "none";
}

/** Full edge-type definition as returned by the server (core or custom). */
export interface EdgeTypeDefinition extends EdgeTypeRegistration {
  label: string;
  /** Always listed: the label again where none was registered. */
  reverse_label: string;
  shipped: boolean;
  acyclic: boolean;
  flat: boolean;
  /** Answered by `GET /edge-types?include=counts` for a type the key reads. */
  count?: number;
  created_at?: string;
  updated_at?: string;
}

// Every field type the server validates against. The list is complete on
// purpose: a type missing from it is a surface the server validates and no
// fixture here can express.
export type FieldType =
  | "string"
  | "integer"
  | "number"
  | "boolean"
  | "url"
  | "email"
  | "date"
  | "datetime"
  | "enum"
  | "status"
  | "array"
  | "object"
  | "thumbnail";

/** The four fixed groups every status word belongs to. */
export type StatusGroup =
  "not_started" | "in_progress" | "completed" | "canceled";

export interface FieldDefinition {
  type: FieldType;
  /** The name an app shows. A type read answers one for every field and
   *  member: the nearest the chain names, else one made from the name. */
  label?: string;
  /** One line of prose, carried through to the registry. */
  description?: string;
  required?: boolean;
  searchable?: boolean;
  /** Required on an `enum` field: the closed set of accepted values. */
  enum_values?: string[];
  /** Required on a `status` field: its words, each in one group. */
  status_values?: {
    value: string;
    group: StatusGroup;
    description?: string;
  }[];
  /** Required on an `array` field: names the element type. */
  items_type?: FieldType;
  max_length?: number;
  max_items?: number;
  /** On a `number` or `integer` field: the lowest value it takes. */
  minimum?: number;
  /** On a `number` or `integer` field: the highest value it takes. */
  maximum?: number;
  /** On an `array` of `object`: the members each entry holds. */
  items_fields?: Record<string, Omit<FieldDefinition, "items_fields">>;
  /**
   * A refinement of a string: `url`, `email`, `datetime`, `date` and
   * `thumbnail` are stored as the field type of the same name, or as the
   * `items_type` of an array of strings, while `bcp47`, `iso3166`,
   * `currency` and `phone` annotate the string and are stored as `format`.
   */
  format?: string;
}

/** A column kind: a field's plain kinds, or `item`, the id of an item. */
export type ColumnType =
  | "string"
  | "email"
  | "url"
  | "enum"
  | "boolean"
  | "integer"
  | "number"
  | "date"
  | "datetime"
  | "item";

export interface ColumnDefinition {
  type: ColumnType;
  label?: string;
  description?: string;
  required?: boolean;
  /** `false` unless set, unlike a field. */
  searchable?: boolean;
  enum_values?: string[];
  format?: string;
  max_length?: number;
  minimum?: number;
  maximum?: number;
  /** On an `item` column: the types it accepts. */
  type_constraints?: string[];
  /** How the column totals. */
  adds_up?: "sum" | "average" | "min" | "max" | "count";
}

export interface TableDefinition {
  label?: string;
  description?: string;
  columns: Record<string, ColumnDefinition>;
  /** The column whose order the server keeps for the rows. */
  order?: string;
}

export interface RecordedActor {
  kind: "key" | "app" | "browser" | "local" | "server";
  id: string;
  name: string;
}

export interface TypeSchema {
  provenance?: {
    origin: "platform" | "registered" | "plugin" | "unknown";
    plugin: { name: string; version: string } | null;
    created_by: RecordedActor | null;
  };
  id: string; // Type identifier: "core.note", "acme.deal"
  /** Opaque; what the type reads as now. Named on a write, it makes the write refuse a type that has changed since. */
  revision?: string;
  /** Answered by every read of a type; a write that names it stores none of it. */
  creatable?: boolean;
  version?: number; // Server defaults to 0 on registration
  label?: string; // Optional human-readable display name (server auto-generates from id if omitted)
  /** The label's plural; the server makes one from the label if omitted. */
  plural?: string;
  description?: string;
  /** Markdown on how to use the type; `GET /types/{id}` also answers the guidance of its ancestors. */
  guidance?: string;
  ancestor_guidance?: { type: string; guidance: string }[];
  // Explicit parent in the inheritance chain. Dotted ids alone do not imply
  // inheritance — the server walks the `parent` reference to resolve
  // ancestors for field inheritance and for edge-constraint matching.
  parent?: string;
  fields: Record<string, FieldDefinition>;
  /** `GET /types/{id}` includes inherited tables; the listing includes only declared tables. */
  tables?: Record<string, TableDefinition>;
  /** Structural roles the type plays, its ancestors' included; absent when
   *  it plays none. */
  roles?: string[];
  /** On `GET /types` only: the roles the type declares itself, empty when
   *  it declares none. */
  own_roles?: string[];
  display_hints?: {
    title_field?: string;
    body_field?: string;
    name_from_body?: boolean;
    /** An Iconify icon ID, `<set>:<name>`, from a set the instance pins. */
    icon?: string;
  };
  /** The string field holding each item's own id at the vendor, which the
   *  server keeps to one item of the type. A subtype names its own. */
  link_field?: string;
  /**
   * Per-field merge policy a client reads to drive conflict resolution.
   * Resolved-with-inheritance form is emitted by `GET /types/:id` and embedded
   * in 409 conflict responses.
   */
  merge_policy?: MergePolicy;
  /** How long the type's items stay in the feed tier. `null` keeps them. */
  retention_policy?: { feed_days?: number | null };
}

/** What a purge left of an item's link or natural key under its type. */
export interface Tombstone {
  key: string;
  purged_at: string;
  settled_at: string;
}

/** One selector and the type it is read under: links, natural keys under
 *  one source, or ids. */
export interface LookupInput {
  type: string;
  links?: string[];
  source?: string;
  source_ids?: string[];
  ids?: string[];
  include?: "edges"[];
}

export interface LookupResponse {
  data: MarfaItem[];
  tombstones: Tombstone[];
}

export interface SearchResult {
  item: MarfaItem;
  metadata: MarfaMetadata;
  relevance_score: number;
  snippet_html?: string;
  /** The row a hit for a row names (`tables/search-row-named`). */
  row?: { table: string; id: string; column: string };
}

export interface PaginatedResult<T> {
  data: T[];
  next_cursor: string | null;
}

/** A key's own enforcement levers, each replacing the instance's for it. */
export interface EnforcementOverride {
  strict_mode?: { types: string[] };
  source_allowlist?: { types: string[]; sources: string[] };
  source_filter?: { types: string[]; sources: string[] };
}

export interface ApiKeyRequest {
  label: string;
  source: string;
  type_permissions?: Record<string, string>;
  edge_permissions?: Record<string, string>;
  extension_permissions?: Record<string, string>;
  metadata_permissions?: Record<string, string>;
  profile_permissions?: Record<string, string>;
  /** The permissions the key holds. A mint naming this, a map or `sources`
   *  holds exactly what it names; one naming none of them takes the
   *  creator's whole set. */
  permissions?: readonly string[];
  default_tier?: "library" | "feed";
  /** The sources the key may name on a write besides its own; omitted
   *  claims none when a permission or a map is named, and takes the
   *  creator's when none is. */
  sources?: readonly string[];
  /** `null` clears a key's levers on an update. */
  enforcement_override?: EnforcementOverride | null;
  /** When the key stops working. Absent mints a key that never expires;
   *  `null` clears the expiry on an update. */
  expires_at?: string | null;
  /** On an update, refuses it if it would give the key more than it holds. */
  narrow_only?: boolean;
}

/** The one account behind the instance's sign-in surface. */
export interface Owner {
  id: string;
  username: string;
  email: string | null;
  name: string;
  created_at: string;
}

export interface ApiKeyResponse {
  id: string;
  key: string;
  label: string;
  source?: string;
  type_permissions: Record<string, string>;
  edge_permissions?: Record<string, string>;
  extension_permissions?: Record<string, string>;
  metadata_permissions?: Record<string, string>;
  profile_permissions?: Record<string, string>;
  permissions?: string[];
  default_tier?: "library" | "feed";
  sources?: string[];
  oauth_client_id?: string;
  enforcement_override?: EnforcementOverride;
  created_at: string;
  expires_at?: string | null;
  last_used_at?: string | null;
}

export interface BlobUploadResponse {
  hash: string;
  mime_type: string;
  size_bytes: number;
}

export interface BlobStoreRow {
  id: string;
  kind: "disk" | "folder" | "s3";
  locator: string;
  attached_at: string;
  detached_at: string | null;
  error: string | null;
}

export interface BlobCopyRow {
  store_id: string;
  kind: "disk" | "folder" | "s3";
  detached: boolean;
  recorded_at: string;
  verified_at: string | null;
}

export interface BlobOrphanRow {
  hash: string;
  mime_type: string;
  size_bytes: number;
  reported_at: string;
}

export interface HousekeepingJobRow {
  name: string;
  interval_seconds: number;
  next_run_at: string;
  running_since: string | null;
  last_started_at: string | null;
  last_finished_at: string | null;
  last_outcome: "succeeded" | "failed" | "held" | null;
  last_error: string | null;
  last_result: unknown;
}

export interface HousekeepingRun {
  name: string;
  started_at: string;
  finished_at: string;
  outcome: "succeeded" | "failed" | "held";
  result: unknown;
  error: string | null;
}

/** What `GET /update` answers. */
export interface UpdateStatus {
  release: string;
  check_enabled: boolean;
  checked_at: string | null;
  check_error: { at: string | null; message: string } | null;
  latest: { release: string; published_at: string } | null;
  available: boolean;
  method: "server" | "manual";
  step: string | null;
  progress: { state: string; release: string | null };
  last: {
    outcome: "succeeded" | "failed" | "rolled_back";
    release: string;
    finished_at: string;
    reason: string | null;
  } | null;
}

/** One backup in the instance's object store, as `GET /backups` lists it. */
export interface BackupRow {
  name: string;
  instance_id: string;
  created_at: string;
  size_bytes: number;
}

/** What `POST /backups` answers. */
export interface BackupRun {
  outcome: "put";
  backup: BackupRow;
  sent_bytes: number;
  removed: number;
  unremoved: number;
  blobs_lost: string[];
  blobs_waiting: number;
}

/** What `POST /backups/folder/adopt` answers. */
export interface BackupFolderAdopted {
  store_id: string;
  replaced_store_id: string;
  backups_forgotten: number;
  copies_forgotten: number;
}

export interface ConnectorRun {
  id: string;
  connector_id: string;
  outcome: "succeeded" | "failed";
  started_at: string;
  finished_at: string;
  summary: string | null;
  error: string | null;
  reported_at: string;
}

export interface ConnectorRunInput {
  outcome: "succeeded" | "failed";
  started_at: string;
  finished_at: string;
  summary?: string;
  error?: string;
}

export type MappingField =
  { from: string } | { fixed: unknown } | { template: string };

export interface MappingKind {
  enabled: boolean;
  target_type: string;
  tier: "feed" | "library";
  status_overrides: Record<string, string>;
  fields: Record<string, MappingField>;
}

export interface ConnectorMapping {
  version: number;
  kinds: Record<string, MappingKind>;
  rewrites: ConnectorRewriteRequest[];
}

export interface ConnectorRewriteRequest {
  number: number;
  version: number;
  kinds: string[];
  /** Each kind's types the rewrite moves its items from. */
  from: Record<string, string[]>;
  requested_at: string;
}

export interface ConnectorRewrite {
  dry_run: boolean;
  /** The request's number; a dry run stores none. */
  number?: number;
  version: number;
  kinds: Record<string, { target_type: string; count: number }>;
}

export interface ConnectorRow {
  id: string;
  key_id: string;
  source: string;
  name: string;
  description: string | null;
  registered_at: string;
  updated_at: string;
  last_heartbeat_at: string | null;
  read_only_types: string[];
  last_run: ConnectorRun | null;
  host_sandbox: { mode: "on" | "off"; warning: string | null } | null;
  problems: Record<string, string>;
  hold_expires_at: string | null;
}

export interface ConnectorHoldTaken {
  expires_at: string;
  ttl_seconds: number;
  renewed: boolean;
}

export interface ConnectorStateRow {
  problems: Record<string, string>;
  state: Record<string, unknown>;
  updated_at: string | null;
}

export interface ConnectorStateWritten {
  problems: Record<string, string>;
  state: Record<string, unknown>;
  updated_at: string;
}

export interface ConnectorAgreementRow {
  item_id: string;
  waiting: boolean;
  record: Record<string, unknown>;
  updated_at: string;
}

export interface ConnectorAgreementsInput {
  process: string;
  set?: {
    item_id: string;
    waiting: boolean;
    record: Record<string, unknown>;
  }[];
  clear?: string[];
}

export interface ConnectorAgreementsWritten {
  written: number;
  cleared: number;
  skipped: string[];
}

export interface InboundEndpointRow {
  id: string;
  connector_id: string;
  label: string | null;
  duplicate_header: string | null;
  path: string;
  created_at: string;
  retired_at: string | null;
}

export type InboundOutcome = "processed" | "duplicate" | "rejected";

export interface InboundDeliveryRow {
  id: string;
  endpoint_id: string;
  received_at: string;
  method: string;
  query: string;
  headers: [string, string][];
  size: number;
  sha256: string;
  duplicate_of: { id: string; outcome: InboundOutcome | null } | null;
  handled_at: string | null;
  outcome: InboundOutcome | null;
}

export interface ErrorResponse {
  error: {
    code: string;
    message: string;
    details?: Record<string, unknown>;
  };
}

/** Per-field strategy declared on a type's `merge_policy`. */
export type MergeStrategy = "last_writer_wins" | "keep_both_copies";

/**
 * Resolved merge policy for a type. Inheritance has already been walked by the
 * server before this is emitted, so consumers can read it directly.
 */
export interface MergePolicy {
  fields?: Record<string, MergeStrategy>;
  default?: MergeStrategy;
}

/**
 * A snapshot of an item at one version, as a conflict envelope carries it.
 *
 * The three item fields ride beside the properties because the version
 * check covers them and `conflicting_fields` can name one
 * (`versions/collision-item-field`): a client told that `tier` collided and
 * shown neither side's value has been named a reason it cannot act on.
 */
export interface ConflictSnapshot {
  /** The item the snapshot is of: the only way a create that named a natural
   *  key learns which item refused it. */
  id: string;
  version: number;
  properties: Record<string, unknown>;
  tier: "library" | "feed";
  occurred_at: string;
  source_id: string | null;
  /** The type the item had at this version, so a collision naming `type`
   *  shows both sides of the move. */
  type: string;
}

/** The 409 a stale write gets when its base version's snapshot is retained. */
export interface ConflictResponse {
  error: { code: "version_conflict"; message: string };
  current: ConflictSnapshot;
  ancestor: ConflictSnapshot;
  conflicting_fields: string[];
  merge_policy: MergePolicy;
}

/**
 * The 409 a stale write gets when it carried nothing to merge.
 *
 * The same envelope minus the three fields that describe a merge. A client
 * reads `current.version` off this exactly as it does off the three-way
 * one, which is the whole of why it exists as a shape rather than as a bare
 * refusal.
 */
export interface StaleVersionResponse {
  error: { code: "version_conflict"; message: string };
  current: ConflictSnapshot;
}

/** The 409 a write gets when no snapshot exists for the version it names. */
export interface AncestorUnavailableResponse {
  error: { code: "ancestor_unavailable"; message: string };
  current: ConflictSnapshot;
  requested_version: number;
}

export interface ApiResponse<T> {
  status: number;
  data: T;
  headers: Headers;
  ok: boolean;
  error?: ErrorResponse;
}

export interface BulkItemInput {
  id?: string;
  type: string;
  properties?: Record<string, unknown>;
  properties_mode?: "merge" | "replace";
  state?: string;
  tags?: string[];
  tier?: "library" | "feed";
  source?: string;
  source_id?: string;
  occurred_at?: string;
  /** The version this entry was based on, where it resolves an item that
   *  already exists. Optional, as on the create door. */
  version?: number;
  /** The tags the writer read, which the item must still hold for the entry
   *  to be written (`items/bulk-read-tags-stale`). */
  read_tags?: string[];
  edges?: Record<string, string[]>;
}

export type BulkOutcome = "created" | "updated" | "skipped" | "errored";

export interface BulkResultEntry {
  index: number;
  outcome: BulkOutcome;
  id?: string;
  reason?: string;
  error?: {
    code: string;
    message: string;
    details?: Record<string, unknown>;
  };
}

export interface BulkResponse {
  counts: {
    created: number;
    updated: number;
    skipped: number;
    errored: number;
  };
  results: BulkResultEntry[];
  blobs_imported?: number;
}

export interface BulkInput {
  items: BulkItemInput[];
  mode?: "upsert" | "create_only";
  atomic?: boolean;
  enable_fanout?: boolean;
  /** Move an item an entry resolves into the entry's type. */
  retype?: boolean;
}

export interface BulkEdgeInputItem {
  id?: string;
  from_id: string;
  to_id: string;
  edge_type: string;
  properties?: Record<string, unknown>;
  /** The version of the held edge the entry is based on. */
  version?: number;
}

export interface BulkEdgeResultEntry {
  index: number;
  outcome: BulkOutcome;
  id?: string;
  reason?: string;
  error?: {
    code: string;
    message: string;
    details?: Record<string, unknown>;
  };
}

export interface BulkEdgeResponse {
  counts: {
    created: number;
    updated: number;
    skipped: number;
    errored: number;
  };
  results: BulkEdgeResultEntry[];
}

export interface BulkEdgeInput {
  edges: BulkEdgeInputItem[];
  mode?: "upsert" | "create_only";
  atomic?: boolean;
  enable_fanout?: boolean;
}

export interface BulkActionFilter {
  type?: string;
  state?: string;
  source?: string;
  tier?: "library" | "feed";
  tags?: string[];
  /**
   * Lower bound on the item's own time — `occurred_at`, falling back to
   * `created_at` — exclusive.
   *
   * The bulk-action door is where a dropped bound costs items rather than a
   * wrong answer, which makes it the typed surface most worth keeping honest.
   */
  occurred_after?: string;
  /** Upper bound on the same expression, exclusive. */
  occurred_before?: string;
  filter?: string;
}

interface BulkActionBase {
  filter?: BulkActionFilter;
  dry_run?: boolean;
  max_items?: number;
  enable_fanout?: boolean;
}

export type BulkActionInput =
  | (BulkActionBase & {
      action: "transition";
      state: "active" | "archived" | "trashed";
    })
  | (BulkActionBase & {
      action: "purge";
      confirm?: "PURGE";
      expected_ids?: string[];
    })
  | (BulkActionBase & {
      action: "update_tags";
      add?: string[];
      remove?: string[];
    })
  | (BulkActionBase & { action: "update_tier"; tier: "library" | "feed" })
  | (BulkActionBase & {
      action: "update_properties";
      patch: Record<string, unknown>;
    })
  | (BulkActionBase & { action: "update_occurred_at"; occurred_at: string });

export interface BulkActionResponse {
  action: string;
  matched: number;
  succeeded: number;
  errored: number;
  dry_run: boolean;
  ids?: string[];
  errors?: {
    id: string;
    code: string;
    message: string;
    details?: Record<string, unknown>;
  }[];
  blob_hashes_referenced?: number;
  remaining?: number;
  remaining_hidden?: boolean;
  settings?: TypeSetting[];
  settings_rewritten?: boolean;
  settings_error?: {
    code: string;
    message: string;
    details?: Record<string, unknown>;
  };
}

/** A folder, view or webhook setting that names a type. */
export interface TypeSetting {
  kind: "folder" | "view" | "webhook";
  id?: string;
  field: string;
  reason?: "not_permitted" | "filter_term" | "placement_conflict" | "subtypes";
  message?: string;
}

/** What `POST /types/{id}/move` would do, from a dry run. */
export interface TypeMoveDryRun {
  dry_run: true;
  from: string;
  to: string;
  matched: number;
  ids: string[];
  settings: TypeSetting[];
  grants: { kind: "key" | "app"; id: string; label?: string }[];
}

// Async-job envelope. Returned by POST /items/bulk-actions (non-dry-run,
// status 202) and by GET /items/bulk-actions/jobs/:id. Once `status` is
// terminal, `result` carries the BulkActionResponse shape that callers
// ultimately want.
export type BulkActionJobStatus =
  "queued" | "in_progress" | "completed" | "failed" | "canceled";

export interface BulkActionJob {
  id: string;
  action: string;
  status: BulkActionJobStatus;
  matched: number;
  processed: number;
  succeeded: number;
  errored: number;
  started_at?: string;
  finished_at?: string;
  error?: string;
  result?: BulkActionResponse;
}

export interface RestoreArchiveResponse {
  imported: number;
  duplicates: number;
  types_registered: number;
  edge_types_registered: number;
  edges_imported: number;
  edges_skipped: number;
  edges_skipped_reasons: Record<string, number>;
  blobs_imported: number;
  blobs_missing: string[];
  type_icons_added: number;
  type_icons_skipped: number;
  type_icons_skipped_reasons: Record<string, number>;
  sources_added: number;
  sources_skipped: number;
  sources_skipped_reasons: Record<string, number>;
  settings_added: number;
  settings_skipped: number;
  settings_dropped: string[];
  connector_states_added: number;
  connector_states_skipped: number;
  connector_agreements_added: number;
  connector_agreements_skipped: number;
  app_vendors_added: number;
  app_vendors_skipped: number;
  rows_imported: number;
  rows_skipped: number;
  entries_skipped: string[];
  line_kinds_skipped: string[];
  settings_without_receiver: string[];
  secrets_to_set: string[];
  enforcement_added: string[];
  enforcement_skipped: string[];
  not_restored: { kind: string; message: string }[];
  previous_instance?: {
    instance_id: string;
    destination: "folder" | "bucket" | null;
    kept_by_previous_instance: string[];
    message: string;
  };
}

export interface PerfResult {
  name: string;
  runs: number;
  min: number;
  max: number;
  mean: number;
  p50: number;
  p95: number;
  p99: number;
  ops_per_sec?: number;
}

/**
 * A resource awaiting teardown, paired with the credential that created it.
 *
 * Both `DELETE /types/{id}` and `DELETE /webhooks/{id}` answer 404 to a
 * credential that cannot see the resource, and 404 is the status teardown reads
 * as already gone, so a resource deleted through the wrong credential reports a
 * clean cleanup and stays.
 */
export interface TrackedResource {
  id: string;
  /**
   * The client that created it. Cleanup deletes with this credential, falling
   * back to the phase's default when it is absent.
   */
  createdBy?: unknown;
  /**
   * The parent this type declared, for the type phase: a parent is refused
   * while a child still declares it, so teardown reaches the child first. The
   * declared parent is what the server answers on, not the dotted name.
   */
  parent?: string;
  /** The types a column's `type_constraints` names, which outlive this type. */
  constrainedTo?: string[];
}

export interface TestContext {
  runId: string;
  /** `conformance-<runId>-<suite>-<file>`, the credential-stamped source. */
  source: string;
  trackedItems: string[];
  trackedKeys: string[];
  trackedEdges: string[];
  trackedEdgeTypes: string[];
  /** `system.folder` items, which the item doors cannot remove: revoked, then purged. */
  trackedFolders: string[];
  /** `system.view` items, which the item doors cannot remove: deleted through `/views`. */
  trackedViews: string[];
  /**
   * Outbound webhook subscriptions for cleanup, each with the credential that
   * registered it. A subscription left behind keeps attempting delivery.
   */
  trackedWebhooks: TrackedResource[];
  /** Custom item types for cleanup, each with the credential that made it. */
  trackedTypes: TrackedResource[];
  /** Plugins installed for a connector and the connector hosts that run them, for cleanup. */
  trackedConnectors?: { plugin: string; host: string }[];
  client: unknown;
  /**
   * The client `cleanup` revokes keys with. Resolved from the environment
   * unless set; settable so teardown can be tested without a server.
   */
  provisioningClient?: unknown;
}

export interface Webhook {
  id: string;
  url: string;
  events: string[];
  type_filter?: string | null;
  /** Plaintext on creation only; redacted to its last characters afterwards. */
  secret: string;
  active: boolean;
  /** Starts at 1; goes up by 1 with each change to url, events, type_filter or active. */
  version: number;
  created_at: string;
  updated_at: string;
}

export interface WebhookDelivery {
  id: string;
  status: "pending" | "succeeded" | "failed" | "canceled";
  webhook_id: string;
  event_type: string;
  status_code: number | null;
  attempt: number;
  succeeded: boolean;
  error: string | null;
  created_at: string;
}

export interface AuditEntry {
  actor: RecordedActor | null;
  id: string;
  created_at: string;
  key_id: string;
  action: string;
  resource_type: string;
  resource_id: string;
  client_ip: string | null;
  details: Record<string, unknown>;
}

export interface OccurrencesResponse {
  next_cursor: null;
  data: Array<{
    starts_at: string;
    ends_at?: string;
    item: MarfaItem;
    series_id?: string;
    replaces?: string;
  }>;
  window: { from: string; to: string };
  scan: Record<string, number>;
}

/** One row of an item's table. */
export interface TableRow {
  id: string;
  values: Record<string, unknown>;
  updated_at: string;
  /** The item columns whose id the reading key may not see. */
  withheld?: string[];
}

export type RowOperation =
  | { op: "put"; id?: string; values: Record<string, unknown> }
  | {
      op: "patch";
      id: string;
      values: Record<string, unknown>;
      expect?: Record<string, unknown>;
    }
  | { op: "delete"; id: string; expect?: Record<string, unknown> };

export interface RowBatch {
  operations: RowOperation[];
}

export interface RowBatchAnswer {
  batch: string | null;
  last_activity_at: string;
  results: {
    id: string;
    outcome:
      "created" | "replaced" | "patched" | "unchanged" | "deleted" | "absent";
  }[];
}

export interface RowUndoAnswer {
  batch: string | null;
  undoes: string;
  last_activity_at: string;
  results: {
    id: string;
    outcome: "created" | "replaced" | "deleted" | "unchanged";
  }[];
}

/** One batch a table's change log holds. */
export interface RowBatchEntry {
  id: string;
  at: string;
  rows: number;
  undoes: string | null;
}

export interface TableSummary {
  name: string;
  label: string;
  row_count: number;
  bytes: number;
  last_batch: string | null;
  changed_at: string | null;
}

export interface RowTotals {
  row_count: number;
  totals: Record<string, Record<string, number | string | null>>;
}

export interface RowGroup extends RowTotals {
  key: string | number | boolean | null;
  groups?: RowGroup[];
}

export interface RowGroups extends RowTotals {
  groups: RowGroup[];
}

export interface RowGrouping {
  by: string;
  bucket?: "day" | "week" | "month" | "year";
}
