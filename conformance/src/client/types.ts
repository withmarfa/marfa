export interface MarfaItem {
  id: string;
  type: string;
  properties: Record<string, unknown>;
  source: string | null;
  source_id: string | null;
  read_only: boolean;
  read_only_reason: string | null;
  web_url: string;
  app_url: string;
  state: string;
  created_at: string;
  updated_at: string | null;
  last_activity_at?: string;
  occurred_at: string | null;
  tier?: "library" | "feed";
  version: number;
  fingerprint: string | null;
  schema_version: number;
  capture_latitude: number | null;
  capture_longitude: number | null;
  trashed_at: string | null;
  restored_at: string | null;
  trashed_by_cascade?: boolean;
  trashed_with?: string;
  trashed_by_server?: boolean;
  edges?: Record<string, PaginatedResult<MarfaEdge>>;
}

export interface MarfaMetadata {
  item_id: string;
  tags: string[];
  extensions?: Record<string, Record<string, unknown>>;
  updated_at: string | null;
}

export interface MarfaVersion {
  id: string;
  item_id: string;
  version: number;
  fingerprint: string | null;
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

export interface MarfaEdge {
  id: string;
  from_id: string;
  to_id: string;
  edge_type: string;
  properties: Record<string, unknown>;
  created_at: string;
  updated_at: string;
  version: number;
  fingerprint: string | null;
}

export interface EdgeTypeRegistration {
  id: string;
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
  evolve_constraints?: boolean;
}

export interface EdgeTypeDefinition extends EdgeTypeRegistration {
  label: string;
  reverse_label: string;
  shipped: boolean;
  acyclic: boolean;
  flat: boolean;
  count?: number;
  created_at?: string;
  updated_at?: string;
}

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

export type StatusGroup =
  "not_started" | "in_progress" | "completed" | "canceled";

export interface FieldDefinition {
  type: FieldType;
  label?: string;
  description?: string;
  required?: boolean;
  searchable?: boolean;
  enum_values?: string[];
  status_values?: {
    value: string;
    group: StatusGroup;
    description?: string;
  }[];
  items_type?: FieldType;
  max_length?: number;
  max_items?: number;
  minimum?: number;
  maximum?: number;
  items_fields?: Record<string, Omit<FieldDefinition, "items_fields">>;
  format?: string;
}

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
  searchable?: boolean;
  enum_values?: string[];
  format?: string;
  max_length?: number;
  minimum?: number;
  maximum?: number;
  type_constraints?: string[];
  adds_up?: "sum" | "average" | "min" | "max" | "count";
}

export interface TableDefinition {
  label?: string;
  description?: string;
  columns: Record<string, ColumnDefinition>;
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
  id: string;
  revision?: string;
  creatable?: boolean;
  version?: number;
  label?: string;
  plural?: string;
  description?: string;
  guidance?: string;
  ancestor_guidance?: { type: string; guidance: string }[];
  parent?: string;
  fields: Record<string, FieldDefinition>;
  tables?: Record<string, TableDefinition>;
  roles?: string[];
  own_roles?: string[];
  display_hints?: {
    title_field?: string;
    body_field?: string;
    name_from_body?: boolean;
    icon?: string;
  };
  link_field?: string;
  merge_policy?: MergePolicy;
  retention_policy?: { feed_days?: number | null };
}

export interface Tombstone {
  key: string;
  purged_at: string;
  settled_at: string;
}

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
  row?: { table: string; id: string; column: string };
}

export interface PaginatedResult<T> {
  data: T[];
  next_cursor: string | null;
}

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
  permissions?: readonly string[];
  default_tier?: "library" | "feed";
  sources?: readonly string[];
  enforcement_override?: EnforcementOverride | null;
  expires_at?: string | null;
  narrow_only?: boolean;
}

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

export interface BlobOrphanPage extends PaginatedResult<BlobOrphanRow> {
  count: number;
  size_bytes: number;
  found_at: string | null;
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

export interface UpdateStatus {
  release: string;
  check_enabled: boolean;
  checked_at: string | null;
  check_error: { at: string | null; message: string } | null;
  next_check_at: string | null;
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

export interface BackupRow {
  name: string;
  instance_id: string;
  created_at: string;
  size_bytes: number;
}

export interface BackupRun {
  outcome: "put";
  backup: BackupRow;
  sent_bytes: number;
  removed: number;
  unremoved: number;
  blobs_lost: string[];
  blobs_waiting: number;
}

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
  run_requested_at?: string | null;
}

export type MappingField =
  { from: string } | { fixed: unknown } | { template: string };

export interface MappingKind {
  enabled: boolean;
  target_type: string;
  tier: "feed" | "library";
  status_overrides: Record<string, string>;
  fields: Record<string, MappingField>;
  tags?: "marfa" | "none" | { field: string };
  favorite?: boolean;
  owner_items?: boolean;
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
  from: Record<string, string[]>;
  requested_at: string;
}

export interface ConnectorRewrite {
  dry_run: boolean;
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
  restored_at: string | null;
  restored_event_id: string | null;
}

export interface ConnectorStateWritten {
  problems: Record<string, string>;
  state: Record<string, unknown>;
  updated_at: string;
  restored_at: string | null;
  restored_event_id: string | null;
}

export interface ConnectorAgreementRow {
  item_id: string;
  waiting: boolean;
  record: Record<string, unknown>;
  link: string | null;
  updated_at: string;
}

export interface KeptConnectorSourceRow {
  source: string;
  plugin: string | null;
  state: boolean;
  agreements: number;
  purged_links: number;
}

export interface PurgedLinkRow {
  item_id: string;
  link: string;
  purged_at: string;
}

export interface ConnectorAgreementsInput {
  process: string;
  set?: {
    item_id: string;
    waiting: boolean;
    record: Record<string, unknown>;
    link?: string | null;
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
  headers_unreadable?: true;
  size: number;
  sha256: string;
  duplicate_of: { id: string; outcome: InboundOutcome | null } | null;
  handled_at: string | null;
  outcome: InboundOutcome | null;
  signature: "held" | "failed" | null;
}

export interface ErrorResponse {
  error: {
    code: string;
    message: string;
    details?: Record<string, unknown>;
  };
}

export type MergeStrategy = "last_writer_wins" | "keep_both_copies";

export interface MergePolicy {
  fields?: Record<string, MergeStrategy>;
  default?: MergeStrategy;
}

export interface ConflictSnapshot {
  id: string;
  version: number;
  fingerprint: string | null;
  properties: Record<string, unknown>;
  tier: "library" | "feed";
  occurred_at: string;
  source_id: string | null;
  type: string;
}

export interface ConflictResponse {
  error: { code: "version_conflict"; message: string };
  current: ConflictSnapshot;
  ancestor: ConflictSnapshot;
  conflicting_fields: string[];
  merge_policy: MergePolicy;
}

export interface StaleVersionResponse {
  error: { code: "version_conflict"; message: string };
  current: ConflictSnapshot;
}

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
  version?: number;
  read_tags?: string[];
  edges?: Record<string, string[]>;
  read_edges?: Record<string, { id: string; version: number }[]>;
  read_only_reason?: string | null;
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
  retype?: boolean;
}

export interface BulkEdgeInputItem {
  id?: string;
  from_id: string;
  to_id: string;
  edge_type: string;
  properties?: Record<string, unknown>;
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
  occurred_after?: string;
  occurred_before?: string;
  filter?: string;
  time_zone?: string;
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
  settings_left?: TypeSetting[];
  settings_rewritten?: boolean;
  settings_error?: {
    code: string;
    message: string;
    details?: Record<string, unknown>;
  };
}

export interface TypeSetting {
  kind: "folder" | "view" | "webhook";
  id?: string;
  field: string;
  reason?: "not_permitted" | "filter_term" | "placement_conflict" | "subtypes";
  message?: string;
  error?: {
    code: string;
    message: string;
    details?: Record<string, unknown>;
  };
}

export interface TypeMoveDryRun {
  dry_run: true;
  from: string;
  to: string;
  matched: number;
  ids: string[];
  settings: TypeSetting[];
  grants: { kind: "key" | "app"; id: string; label?: string }[];
  confirm: string;
}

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

export type TransferPhase =
  | "queued"
  | "reading"
  | "previewed"
  | "writing"
  | "completed"
  | "failed"
  | "canceled"
  | "expired";

export interface TransferImport {
  blob?: string;
  content?: string;
  format?: string;
  sheet?: string;
  encoding?: string;
  type?: string;
  name?: string;
  item?: string;
  table?: string;
  new_table?: string;
  map?: Record<string, string>;
  skip?: string[];
  match_key?: string;
  match_id?: string;
  kinds?: Record<string, string>;
  blanks?: "keep" | "clear";
  date_formats?: Record<string, string>;
  time_zone?: string;
  links?: string[];
  confirm?: boolean;
}

export interface TransferSummary {
  id: string;
  kind: "import" | "export";
  phase: Transfer["phase"];
  holder: "key" | "app";
  yours: boolean;
  created_at: string;
  updated_at: string;
}

export interface TransferStatus extends TransferSummary {
  progress: Transfer["progress"];
  error?: { code: string };
}

export interface TransferExport {
  format: "csv" | "tsv" | "json" | "jsonl" | string;
  type?: string;
  filter?: string;
  time_zone?: string;
  view?: string;
  item?: string;
  table?: string;
  guard_formulas?: boolean;
}

export interface TransferExportReport {
  complete: boolean;
  stopped: string | null;
  format?: string;
  records: number;
  size_bytes: number | null;
  file_name?: string;
  type?: string | null;
  left_out?: Record<string, number>;
  in_bin?: number;
  formula_cells?: number;
  guarded_cells?: number;
  undeclared_records?: number;
  undeclared_names?: string[];
  withheld_records?: number;
}

export interface TransferMark {
  position: string;
  key: string | null;
  note: string;
}

export interface TransferReport {
  saved: boolean;
  complete: boolean;
  created?: number;
  updated?: number;
  unchanged?: number;
  refused?: { position: string; reasons: string[] }[];
  changed_since_preview?: TransferMark[];
  failed?: TransferMark[];
  unsettled?: TransferMark[];
  links_not_written?: TransferMark[];
  not_attempted?: number;
  stopped: string | null;
  table?: string | null;
  table_maybe?: string | null;
  undo?: {
    row_batches: string[];
    created_items: string[];
    changed_items: {
      id: string;
      version_before: number;
      version_after: number;
    }[];
    added_links: string[];
    moved_links: unknown[];
    removed_links: unknown[];
  };
  totals?: Record<string, number>;
}

export interface TransferPreview {
  counts: { new: number; changed: number; unchanged: number; refused: number };
  columns: { header: string; to: string | null }[];
  new_table: { title: string; columns: string[] } | null;
  column_hints: { header: string; column: string; date_layouts: string[] }[];
  samples: { position: string; key: string | null; values: unknown }[];
  records: {
    position: string;
    key: string | null;
    outcome: "new" | "changed" | "unchanged" | "refused";
    changes?: { field: string; in_marfa?: unknown; from_file?: unknown }[];
    reasons?: string[];
    links?: unknown[];
  }[];
  records_total: number;
  records_listed: boolean;
  link_counts?: { add: number; move: number; remove: number };
}

export interface ExportedTransfer {
  id: string;
  kind: "export";
  phase: TransferPhase;
  export: TransferExport;
  created_at: string;
  updated_at: string;
  finished_at?: string;
  progress: Transfer["progress"];
  report?: TransferExportReport;
  withheld?: true;
  error?: { code: string; message: string };
}

export interface Transfer {
  id: string;
  kind: "import";
  phase: TransferPhase;
  target: {
    kind: "items" | "rows" | "new_table";
    type?: string;
    name?: string;
    item?: string;
    table?: string;
    title?: string;
  };
  confirm: boolean;
  created_at: string;
  updated_at: string;
  finished_at?: string;
  expires_at?: string;
  progress: {
    records: number | null;
    sent: number;
    created: number;
    updated: number;
    unchanged: number;
    refused: number;
    failed: number;
  };
  preview?: TransferPreview;
  report?: TransferReport;
  withheld?: true;
  error?: { code: string; message: string };
}

export interface RestoreArchiveResponse {
  imported: number;
  duplicates: number;
  links_taken: { item_id: string; held_by: string }[];
  types_registered: number;
  types_kept: string[];
  edge_types_registered: number;
  edge_types_kept: string[];
  edge_types_skipped_reasons: Record<string, number>;
  edges_imported: number;
  edges_skipped: number;
  edges_skipped_reasons: Record<string, number>;
  blobs_imported: number;
  blobs_missing: string[];
  blobs_not_lent: number;
  type_icons_added: number;
  type_icons_skipped: number;
  type_icons_skipped_reasons: Record<string, number>;
  sources_added: number;
  sources_skipped: number;
  sources_skipped_reasons: Record<string, number>;
  settings_added: number;
  settings_stored: string[];
  settings_skipped: number;
  settings_kept: string[];
  settings_dropped: string[];
  connector_states_added: number;
  connector_states_skipped: number;
  connector_agreements_added: number;
  connector_agreements_skipped: number;
  connector_purged_links_added: number;
  connector_purged_links_skipped: number;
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
  types_without_writer?: string[];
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

export interface TrackedResource {
  id: string;
  createdBy?: unknown;
  parent?: string;
  constrainedTo?: string[];
}

export interface TestContext {
  runId: string;
  source: string;
  trackedItems: string[];
  trackedKeys: string[];
  trackedEdges: string[];
  trackedEdgeTypes: string[];
  trackedFolders: string[];
  trackedViews: string[];
  trackedWebhooks: TrackedResource[];
  trackedTypes: TrackedResource[];
  trackedConnectors?: { plugin: string; host: string }[];
  client: unknown;
  provisioningClient?: unknown;
}

export interface Webhook {
  id: string;
  url: string;
  events: string[];
  type_filter?: string | null;
  secret: string;
  active: boolean;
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

export interface TableRow {
  id: string;
  values: Record<string, unknown>;
  updated_at: string;
  version: number;
  fingerprint: string | null;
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
  | {
      op: "delete";
      id: string;
      expect?: Record<string, unknown>;
      version?: number;
    };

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
    version?: number;
    fingerprint?: string | null;
    previous_version?: number;
    previous_fingerprint?: string | null;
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
