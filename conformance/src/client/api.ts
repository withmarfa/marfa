import { createFetch, ofetch, type FetchOptions } from "ofetch";
import { localFetch } from "../utils/control-request.js";
import type {
  ApiResponse,
  RowBatch,
  RowBatchAnswer,
  RowBatchEntry,
  RowUndoAnswer,
  RowGroups,
  RowTotals,
  TableRow,
  TableSummary,
  MarfaItem,
  MarfaMetadata,
  MarfaVersion,
  MarfaEdge,
  EdgeTypeRegistration,
  EdgeTypeDefinition,
  TypeSchema,
  SearchResult,
  PaginatedResult,
  ApiKeyRequest,
  ApiKeyResponse,
  Owner,
  BlobUploadResponse,
  BlobOrphanRow,
  BlobStoreRow,
  BlobCopyRow,
  HousekeepingJobRow,
  HousekeepingRun,
  UpdateStatus,
  ConnectorAgreementRow,
  ConnectorMapping,
  ConnectorRewrite,
  ConnectorRewriteRequest,
  ConnectorAgreementsInput,
  ConnectorAgreementsWritten,
  ConnectorHoldTaken,
  ConnectorRow,
  ConnectorRun,
  ConnectorRunInput,
  ConnectorStateRow,
  ConnectorStateWritten,
  InboundDeliveryRow,
  InboundEndpointRow,
  InboundOutcome,
  BulkInput,
  BulkItemInput,
  BulkResponse,
  BulkEdgeInput,
  BulkEdgeResponse,
  BulkActionInput,
  BulkActionJob,
  TypeMoveDryRun,
  BulkActionResponse,
  RestoreArchiveResponse,
  BackupRow,
  BackupFolderAdopted,
  BackupRun,
  ErrorResponse,
  LookupInput,
  LookupResponse,
  Tombstone,
  Webhook,
  WebhookDelivery,
  AuditEntry,
  OccurrencesResponse,
} from "./types.js";

export interface MarfaClientOptions {
  baseUrl: string;
  apiKey?: string;
  /** The private local listener's socket: the client then sends no credential. */
  controlSocket?: string;
}

export interface CreateItemInput {
  type: string;
  /**
   * The item's id, minted by the caller.
   *
   * Optional, and omitting it lets the server mint one. A client that renders
   * an item before its write leaves the device has to name the id itself, or the
   * item it drew and the item the server stores are two different things.
   */
  id?: string;
  properties?: Record<string, unknown>;
  source?: string;
  source_id?: string;
  state?: string;
  /** `create_only` writes nothing where an item already holds the `source_id`
   *  or the `id`, answering `409 item_exists`; the default `upsert` updates
   *  the item `source_id` matches. */
  mode?: "upsert" | "create_only";
  /**
   * Only meaningful when `source_id` resolves a live item: that upsert is
   * conditional and answers what the update door answers. Ignored on a
   * genuine create, which has no version to have read, and on a repeated
   * `id` or a trashed natural key, which are acknowledged rather than
   * written and so have no precondition to fail.
   */
  version?: number;
  tier?: "library" | "feed"; // Items are curated library content or transient feed content
  occurred_at?: string;
  capture_latitude?: number;
  capture_longitude?: number;
  tags?: string[];
  /**
   * Atomic edges on creation — keyed by edge_type → array of target item IDs.
   * Server creates the item + edges in one transaction.
   */
  edges?: Record<string, string[]>;
}

export interface UpdateItemInput {
  properties?: Record<string, unknown>;
  /** Whether `properties` lays over the item's or is the whole of them, so a
   *  field left out is cleared (`versions/merge-replace-clear` for a stale write). */
  properties_mode?: "merge" | "replace";
  /** Properties to remove, leaving every other as it stands
   *  (`items/update-clear`). */
  clear_properties?: string[];
  /** Move the item to this type, with `retype`. */
  type?: string;
  retype?: boolean;
  source_id?: string; // Mutable — updated value round-trips on subsequent GET
  tier?: "library" | "feed";
  /** The item's own time. One of the three fields of the item that are not
   *  properties and that the version check covers (`versions/collision-item-field`). */
  occurred_at?: string;
  /**
   * The version the caller read. Required on this door: an update names the
   * version it is based on, or it is a blind overwrite of whatever arrived
   * since. A request without one is refused `400 missing_required_field`, so
   * a fixture that omits it here is asserting that refusal by accident.
   */
  version: number;
  version_match?: "exact";
  /**
   * Edges of each type listed here are set to the targets listed: an edge
   * to a listed target stays as it is, the others are deleted, and new
   * targets get new edges. Edges of types not listed remain untouched.
   */
  edges?: Record<string, string[]>;
}

export interface ReplaceTagsInput {
  tags?: string[];
  read_tags?: string[];
}

/**
 * Every failure, including a dropped connection, arrives as data on
 * `ok`/`status`/`error` rather than as a throw, so a fixture can assert on a
 * refusal the same way it asserts on a success.
 */
/** `?limit=&cursor=` for the arguments given, or nothing. */
function pageQuery(page: { limit?: number; cursor?: string }): string {
  const query = new URLSearchParams();
  if (page.limit !== undefined) query.set("limit", String(page.limit));
  if (page.cursor !== undefined) query.set("cursor", page.cursor);
  const text = query.toString();
  return text === "" ? "" : `?${text}`;
}

/** One extension namespace on an item, with its document. */
export interface ItemExtension {
  namespace: string;
  document: Record<string, unknown> | null;
  revision: string;
}

function readRevisionQuery(readRevision: string | undefined): string {
  return readRevision === undefined
    ? ""
    : `?read_revision=${encodeURIComponent(readRevision)}`;
}

/** The documents of an extension list, by namespace. */
export function extensionsOf(page: {
  data: Pick<ItemExtension, "namespace" | "document">[];
}): Record<string, Record<string, unknown> | null> {
  return Object.fromEntries(
    page.data.map(({ namespace, document }) => [namespace, document]),
  );
}

export class MarfaClient {
  private baseUrl: string;
  private apiKey: string;
  private local: boolean;
  /** Sends to the local listener's socket, or over the network. */
  private send: typeof fetch;
  private http: typeof ofetch;
  /** The connector this client last registered, which its heartbeats and run reports name. */
  private registered: string | undefined;

  constructor(options: MarfaClientOptions) {
    this.baseUrl = options.baseUrl.replace(/\/$/, "");
    this.apiKey = options.apiKey ?? "";
    const socket = options.controlSocket;
    this.local = socket !== undefined;
    this.send =
      socket === undefined
        ? fetch
        : (input, init) => localFetch(socket, String(input), init);
    this.http =
      socket === undefined ? ofetch : createFetch({ fetch: this.send });
  }

  private authHeaders(): Record<string, string> {
    return this.local ? {} : { Authorization: `Bearer ${this.apiKey}` };
  }

  /**
   * `acknowledged` is present only on a repeat: send an `id` the caller has
   * already created and the server answers 200 with the stored item rather
   * than writing a second one. It is optional here because it is absent from
   * every other answer this door gives, and a caller reading it as a boolean
   * would take a first create for a repeat.
   */
  async createItem(input: CreateItemInput): Promise<
    ApiResponse<{
      item: MarfaItem;
      metadata: MarfaMetadata;
      acknowledged?: boolean;
    }>
  > {
    return this.request<{
      item: MarfaItem;
      metadata: MarfaMetadata;
      acknowledged?: boolean;
    }>("/items", {
      method: "POST",
      body: input,
    });
  }

  async getItem(
    id: string,
    state?: string,
  ): Promise<ApiResponse<{ item: MarfaItem; metadata: MarfaMetadata }>> {
    const query =
      state === undefined ? "" : `?state=${encodeURIComponent(state)}`;
    return this.request<{ item: MarfaItem; metadata: MarfaMetadata }>(
      `/items/${id}${query}`,
    );
  }

  async listTables(
    itemId: string,
  ): Promise<ApiResponse<{ data: TableSummary[] }>> {
    return this.request<{ data: TableSummary[] }>(`/items/${itemId}/tables`);
  }

  async writeRows(
    itemId: string,
    table: string,
    body: RowBatch | Record<string, unknown>,
  ): Promise<ApiResponse<RowBatchAnswer>> {
    return this.request<RowBatchAnswer>(
      `/items/${itemId}/tables/${table}/rows`,
      { method: "POST", body },
    );
  }

  async listRows(
    itemId: string,
    table: string,
    query: {
      limit?: number;
      cursor?: string;
      filter?: string;
      sort?: string;
      direction?: "asc" | "desc";
      columns?: string;
    } = {},
  ): Promise<ApiResponse<{ data: TableRow[]; next_cursor: string | null }>> {
    const search = new URLSearchParams();
    for (const [key, value] of Object.entries(query)) {
      if (value !== undefined) search.set(key, String(value));
    }
    const tail = search.size ? `?${search.toString()}` : "";
    return this.request<{ data: TableRow[]; next_cursor: string | null }>(
      `/items/${itemId}/tables/${table}/rows${tail}`,
    );
  }

  async getRow(
    itemId: string,
    table: string,
    rowId: string,
    columns?: string,
  ): Promise<ApiResponse<TableRow>> {
    const tail =
      columns === undefined
        ? ""
        : `?${new URLSearchParams({ columns }).toString()}`;
    return this.request<TableRow>(
      `/items/${itemId}/tables/${table}/rows/${rowId}${tail}`,
    );
  }

  async rowTotals(
    itemId: string,
    table: string,
    filter?: string,
  ): Promise<ApiResponse<RowTotals>> {
    const tail =
      filter === undefined
        ? ""
        : `?${new URLSearchParams({ filter }).toString()}`;
    return this.request<RowTotals>(
      `/items/${itemId}/tables/${table}/totals${tail}`,
    );
  }

  async rowGroups(
    itemId: string,
    table: string,
    body: Record<string, unknown>,
  ): Promise<ApiResponse<RowGroups>> {
    return this.request<RowGroups>(`/items/${itemId}/tables/${table}/groups`, {
      method: "POST",
      body,
    });
  }

  async undoBatch(
    itemId: string,
    table: string,
    batch: string,
  ): Promise<ApiResponse<RowUndoAnswer>> {
    return this.request<RowUndoAnswer>(
      `/items/${itemId}/tables/${table}/batches/${batch}/undo`,
      { method: "POST" },
    );
  }

  async listBatches(
    itemId: string,
    table: string,
    query: { limit?: number; cursor?: string } = {},
  ): Promise<
    ApiResponse<{ data: RowBatchEntry[]; next_cursor: string | null }>
  > {
    const search = new URLSearchParams();
    for (const [key, value] of Object.entries(query)) {
      if (value !== undefined) search.set(key, String(value));
    }
    const tail = search.size ? `?${search.toString()}` : "";
    return this.request<{ data: RowBatchEntry[]; next_cursor: string | null }>(
      `/items/${itemId}/tables/${table}/batches${tail}`,
    );
  }

  async listItems(
    filters: {
      type?: string;
      state?: string;
      source?: string;
      tags?: string[];
      tier?: "library" | "feed" | "all";
      occurred_after?: string;
      occurred_before?: string;
      updated_after?: string;
      updated_before?: string;
      sort?:
        | "created_at"
        | "updated_at"
        | "occurred_at"
        | "last_activity_at"
        | `properties.${string}`;
      direction?: "asc" | "desc";
      limit?: number;
      cursor?: string;
      /**
       * Edge-filter shorthand map. `{ about: itemId }` becomes `edge[about]=itemId`.
       * Multiple entries combine as AND.
       */
      edge?: Record<string, string>;
      /** Optional `filter=` expression using the canonical query language. */
      filter?: string;
      /** Comma-separated `include` tokens: `edges`, `metadata`,
       *  `extensions`, `system`. */
      include?: string;
      /** Inbound edge shorthand. `{ about: itemId }` becomes
       *  `backref[about]=itemId`. */
      backref?: Record<string, string>;
    } = {},
  ): Promise<ApiResponse<PaginatedResult<MarfaItem>>> {
    const params = new URLSearchParams();
    for (const [key, value] of Object.entries(filters)) {
      if (value === undefined) continue;
      if (key === "tags" && Array.isArray(value)) {
        for (const tag of value) {
          params.append("tags", tag);
        }
      } else if (key === "edge" && value && typeof value === "object") {
        for (const [edgeType, toId] of Object.entries(
          value as Record<string, string>,
        )) {
          params.append(`edge[${edgeType}]`, toId);
        }
      } else if (key === "backref" && value && typeof value === "object") {
        for (const [edgeType, sourceId] of Object.entries(
          value as Record<string, string>,
        )) {
          params.append(`backref[${edgeType}]`, sourceId);
        }
      } else {
        params.set(key, String(value));
      }
    }
    const query = params.toString();
    return this.request<PaginatedResult<MarfaItem>>(
      `/items${query ? `?${query}` : ""}`,
    );
  }

  async updateItem(
    id: string,
    changes: UpdateItemInput,
  ): Promise<ApiResponse<{ item: MarfaItem; acknowledged?: boolean }>> {
    return this.request<{ item: MarfaItem; acknowledged?: boolean }>(
      `/items/${id}`,
      {
        method: "PATCH",
        body: changes,
      },
    );
  }

  async deleteItem(
    id: string,
    options?: { version?: number },
  ): Promise<ApiResponse<{ ok: boolean }>> {
    const query =
      options?.version !== undefined
        ? `?version=${String(options.version)}`
        : "";
    return this.request<{ ok: boolean }>(`/items/${id}${query}`, {
      method: "DELETE",
    });
  }

  async previewItemTrash(ids: string[]): Promise<
    ApiResponse<{
      items: {
        id: string;
        type: string;
        version: number;
        takes: { id: string; type: string; version: number }[];
        count: number;
        truncated?: true;
      }[];
      count: number;
      digest: string;
    }>
  > {
    return this.request("/items/trash-preview", {
      method: "POST",
      body: { ids },
    });
  }

  async trashItems(
    ids: string[],
    digest?: string,
    options?: { idempotencyKey?: string },
  ): Promise<ApiResponse<{ ok: boolean }>> {
    return this.request<{ ok: boolean }>("/items/trash", {
      method: "POST",
      body: { ids, ...(digest !== undefined && { digest }) },
      ...(options?.idempotencyKey && {
        headers: { "Idempotency-Key": options.idempotencyKey },
      }),
    });
  }

  /**
   * Hard delete. `deleteItem` is a soft delete, so a suite that only calls it
   * leaves its fixtures in the database.
   */
  async purgeItem(
    id: string,
    options?: { version?: number },
  ): Promise<ApiResponse<{ ok: boolean }>> {
    const query =
      options?.version !== undefined
        ? `?version=${String(options.version)}`
        : "";
    return this.request<{ ok: boolean }>(`/items/${id}/purge${query}`, {
      method: "POST",
    });
  }

  async createFolder(
    settings: Record<string, unknown>,
  ): Promise<ApiResponse<{ item: MarfaItem }>> {
    return this.request<{ item: MarfaItem }>("/folders", {
      method: "POST",
      body: settings,
    });
  }

  async updateFolder(
    id: string,
    changes: Record<string, unknown> & { version: number },
  ): Promise<ApiResponse<{ item: MarfaItem }>> {
    return this.request<{ item: MarfaItem }>(`/folders/${id}`, {
      method: "PATCH",
      body: changes,
    });
  }

  async revokeFolder(id: string): Promise<ApiResponse<{ item: MarfaItem }>> {
    return this.request<{ item: MarfaItem }>(`/folders/${id}/revoke`, {
      method: "POST",
    });
  }

  async createView(
    settings: Record<string, unknown>,
  ): Promise<ApiResponse<{ item: MarfaItem }>> {
    return this.request<{ item: MarfaItem }>("/views", {
      method: "POST",
      body: settings,
    });
  }

  async listViewItems(
    id: string,
    page: { limit?: number; cursor?: string } = {},
  ): Promise<ApiResponse<PaginatedResult<MarfaItem>>> {
    const params = new URLSearchParams();
    if (page.limit !== undefined) params.set("limit", String(page.limit));
    if (page.cursor !== undefined) params.set("cursor", page.cursor);
    const query = params.size > 0 ? `?${params}` : "";
    return this.request<PaginatedResult<MarfaItem>>(
      `/views/${id}/items${query}`,
    );
  }

  async listViewGroups(
    id: string,
    timeZone?: string,
  ): Promise<ApiResponse<{ groups: { key: unknown; count: number }[] }>> {
    const query =
      timeZone === undefined
        ? ""
        : `?${new URLSearchParams({ time_zone: timeZone })}`;
    return this.request<{ groups: { key: unknown; count: number }[] }>(
      `/views/${id}/groups${query}`,
    );
  }

  async updateView(
    id: string,
    changes: Record<string, unknown> & { version: number },
  ): Promise<ApiResponse<{ item: MarfaItem }>> {
    return this.request<{ item: MarfaItem }>(`/views/${id}`, {
      method: "PATCH",
      body: changes,
    });
  }

  async deleteView(id: string): Promise<ApiResponse<{ ok: true }>> {
    return this.request<{ ok: true }>(`/views/${id}`, { method: "DELETE" });
  }

  async restoreItem(id: string): Promise<ApiResponse<{ item: MarfaItem }>> {
    return this.request<{ item: MarfaItem }>(`/items/${id}/restore`, {
      method: "POST",
    });
  }

  async transitionItem(
    id: string,
    state: string,
    options?: { from?: string; headers?: Record<string, string> },
  ): Promise<ApiResponse<{ item: MarfaItem }>> {
    return this.request<{ item: MarfaItem }>(`/items/${id}/transition`, {
      method: "POST",
      headers: options?.headers,
      body:
        options?.from === undefined ? { state } : { state, from: options.from },
    });
  }

  async removeTag(
    id: string,
    tag: string,
    options?: { version?: number },
  ): Promise<ApiResponse<{ tags: string[] }>> {
    const query =
      options?.version === undefined
        ? ""
        : `?version=${String(options.version)}`;
    return this.request<{ tags: string[] }>(
      `/items/${id}/tags/${encodeURIComponent(tag)}${query}`,
      { method: "DELETE" },
    );
  }

  async getVersions(
    id: string,
    page: { limit?: number; cursor?: string } = {},
  ): Promise<ApiResponse<PaginatedResult<MarfaVersion>>> {
    const query = new URLSearchParams();
    if (page.limit !== undefined) query.set("limit", String(page.limit));
    if (page.cursor !== undefined) query.set("cursor", page.cursor);
    const suffix = query.size > 0 ? `?${query.toString()}` : "";
    return this.request<PaginatedResult<MarfaVersion>>(
      `/items/${id}/versions${suffix}`,
    );
  }

  async search(
    query: string,
    filters: {
      type?: string;
      state?: string;
      tier?: "library" | "feed" | "all";
      occurred_after?: string;
      occurred_before?: string;
      source?: string;
      updated_after?: string;
      updated_before?: string;
      sort?: string;
      direction?: "asc" | "desc";
      limit?: number;
      /** Structured filter expression, the same grammar `GET /items`
       *  takes — edge terms included. */
      filter?: string;
      cursor?: string;
    } = {},
  ): Promise<ApiResponse<PaginatedResult<SearchResult>>> {
    const params = new URLSearchParams({ q: query });
    for (const [key, value] of Object.entries(filters)) {
      if (value !== undefined) params.set(key, String(value));
    }
    return this.request<PaginatedResult<SearchResult>>(`/search?${params}`);
  }

  async installPlugin(
    bundle: object,
  ): Promise<ApiResponse<Record<string, unknown>>> {
    return this.request<Record<string, unknown>>("/plugins", {
      method: "POST",
      body: bundle,
    });
  }

  async listPlugins(): Promise<
    ApiResponse<PaginatedResult<Record<string, unknown>>>
  > {
    return this.request<PaginatedResult<Record<string, unknown>>>("/plugins");
  }

  async getPlugin(name: string): Promise<ApiResponse<Record<string, unknown>>> {
    return this.request<Record<string, unknown>>(`/plugins/${name}`);
  }

  async removePlugin(
    name: string,
  ): Promise<ApiResponse<Record<string, unknown>>> {
    return this.request<Record<string, unknown>>(`/plugins/${name}`, {
      method: "DELETE",
    });
  }

  async assignConnector(
    plugin: string,
    host: string | null,
  ): Promise<ApiResponse<Record<string, unknown>>> {
    return this.request<Record<string, unknown>>(
      `/plugins/${plugin}/connector`,
      { method: "PUT", body: { host } },
    );
  }

  async createConnectorHost(
    name: unknown,
  ): Promise<ApiResponse<Record<string, any>>> {
    return this.request<Record<string, any>>("/connector-hosts", {
      method: "POST",
      body: name === undefined ? {} : { name },
    });
  }

  async listConnectorHosts(): Promise<
    ApiResponse<PaginatedResult<Record<string, any>>>
  > {
    return this.request<PaginatedResult<Record<string, any>>>(
      "/connector-hosts",
    );
  }

  async getConnectorHost(
    id: string,
  ): Promise<ApiResponse<Record<string, any>>> {
    return this.request<Record<string, any>>(`/connector-hosts/${id}`);
  }

  async linkConnectorHost(
    id: string,
  ): Promise<ApiResponse<Record<string, any>>> {
    return this.request<Record<string, any>>(`/connector-hosts/${id}/link`, {
      method: "POST",
    });
  }

  async removeConnectorHost(
    id: string,
  ): Promise<ApiResponse<Record<string, any>>> {
    return this.request<Record<string, any>>(`/connector-hosts/${id}`, {
      method: "DELETE",
    });
  }

  /** Sent with no credential, whatever this client holds. */
  async redeemConnectorLink(
    body: unknown,
  ): Promise<ApiResponse<Record<string, any>>> {
    return new MarfaClient({ baseUrl: this.baseUrl }).request<
      Record<string, any>
    >("/connector-hosts/redeem", { method: "POST", body: body as object });
  }

  async connectorHostSelf(): Promise<ApiResponse<Record<string, any>>> {
    return this.request<Record<string, any>>("/connector-hosts/self");
  }

  async mintConnectorKey(
    plugin: string,
  ): Promise<ApiResponse<Record<string, any>>> {
    return this.request<Record<string, any>>(
      `/connector-hosts/self/connectors/${plugin}/key`,
      { method: "POST" },
    );
  }

  async reportConnectorSandbox(
    plugin: string,
    body: unknown,
  ): Promise<ApiResponse<{ mode: "on" | "off"; warning: string | null }>> {
    return this.request(`/connector-hosts/self/connectors/${plugin}/sandbox`, {
      method: "PUT",
      body: body as object,
    });
  }

  async getConnectorSettings(
    plugin: string,
  ): Promise<ApiResponse<Record<string, any>>> {
    return this.request<Record<string, any>>(
      `/plugins/${plugin}/connector/settings`,
    );
  }

  async setConnectorSettings(
    plugin: string,
    body: unknown,
  ): Promise<ApiResponse<Record<string, any>>> {
    return this.request<Record<string, any>>(
      `/plugins/${plugin}/connector/settings`,
      { method: "PATCH", body: body as object },
    );
  }

  async startConnectorSignIn(
    plugin: string,
    body: unknown = {},
  ): Promise<ApiResponse<Record<string, any>>> {
    return this.request<Record<string, any>>(
      `/plugins/${plugin}/connector/sign-in`,
      { method: "POST", body: body as object },
    );
  }

  async getConnectorSignIn(
    plugin: string,
  ): Promise<ApiResponse<Record<string, any>>> {
    return this.request<Record<string, any>>(
      `/plugins/${plugin}/connector/sign-in`,
    );
  }

  /** The settings a plugin's connector reads, its secrets opened, by its registration. */
  async readOwnConnectorSettings(
    registration: string,
  ): Promise<ApiResponse<Record<string, any>>> {
    return this.request<Record<string, any>>(
      `/connectors/${registration}/settings`,
    );
  }

  /** The access token a plugin's connector asks its own registration for. */
  async getConnectorAccessToken(
    registration: string,
  ): Promise<ApiResponse<Record<string, any>>> {
    return this.request<Record<string, any>>(
      `/connectors/${registration}/access-token`,
      { method: "POST" },
    );
  }

  async getConnectorMapping(
    name: string,
  ): Promise<ApiResponse<ConnectorMapping>> {
    return this.request<ConnectorMapping>(`/plugins/${name}/connector/mapping`);
  }

  async saveConnectorMapping(
    name: string,
    body: Record<string, unknown>,
  ): Promise<ApiResponse<ConnectorMapping>> {
    return this.request<ConnectorMapping>(
      `/plugins/${name}/connector/mapping`,
      { method: "PUT", body },
    );
  }

  async rewriteConnectorItems(
    name: string,
    body: Record<string, unknown> = {},
  ): Promise<ApiResponse<ConnectorRewrite>> {
    return this.request<ConnectorRewrite>(
      `/plugins/${name}/connector/mapping/rewrite`,
      { method: "POST", body },
    );
  }

  async finishConnectorRewrite(
    name: string,
    body: Record<string, unknown>,
  ): Promise<ApiResponse<{ rewrites: ConnectorRewriteRequest[] }>> {
    return this.request<{ rewrites: ConnectorRewriteRequest[] }>(
      `/plugins/${name}/connector/mapping/rewrite/done`,
      { method: "POST", body },
    );
  }

  /** `GET /plugins/{name}/connector`: what the owner wants of the connector. */
  async getConnectorControl(
    name: string,
  ): Promise<ApiResponse<Record<string, any>>> {
    return this.request<Record<string, any>>(`/plugins/${name}/connector`);
  }

  /** `POST /plugins/{name}/connector/{act}`: pause, resume or run now. */
  async controlConnector(
    name: string,
    act: "pause" | "resume" | "run",
  ): Promise<ApiResponse<Record<string, any>>> {
    return this.request<Record<string, any>>(
      `/plugins/${name}/connector/${act}`,
      { method: "POST" },
    );
  }

  async requestMappingPreview(
    name: string,
    body: unknown,
  ): Promise<ApiResponse<Record<string, any>>> {
    return this.request<Record<string, any>>(
      `/plugins/${name}/connector/previews`,
      { method: "POST", body: body as object },
    );
  }

  async listMappingPreviews(
    name: string,
    status?: string,
  ): Promise<ApiResponse<PaginatedResult<Record<string, any>>>> {
    const query = status === undefined ? "" : `?status=${status}`;
    return this.request<PaginatedResult<Record<string, any>>>(
      `/plugins/${name}/connector/previews${query}`,
    );
  }

  async getMappingPreview(
    name: string,
    id: string,
  ): Promise<ApiResponse<Record<string, any>>> {
    return this.request<Record<string, any>>(
      `/plugins/${name}/connector/previews/${id}`,
    );
  }

  async answerMappingPreview(
    name: string,
    id: string,
    body: unknown,
  ): Promise<ApiResponse<Record<string, any>>> {
    return this.request<Record<string, any>>(
      `/plugins/${name}/connector/previews/${id}`,
      { method: "POST", body: body as object },
    );
  }

  async registerType(schema: TypeSchema): Promise<ApiResponse<TypeSchema>> {
    return this.request<TypeSchema>("/types", {
      method: "POST",
      body: schema,
    });
  }

  async listTypes(): Promise<ApiResponse<PaginatedResult<TypeSchema>>> {
    return this.request<PaginatedResult<TypeSchema>>("/types");
  }

  async getType(typeId: string): Promise<ApiResponse<TypeSchema>> {
    return this.request<TypeSchema>(`/types/${typeId}`);
  }

  async replaceType(
    typeId: string,
    schema: object,
    force?: boolean,
  ): Promise<ApiResponse<TypeSchema>> {
    const query = force ? "?force=true" : "";
    return this.request<TypeSchema>(`/types/${typeId}${query}`, {
      method: "PUT",
      body: schema,
    });
  }

  async deleteType(
    typeId: string,
    force?: boolean,
    revision?: string,
  ): Promise<ApiResponse<{ ok: boolean }>> {
    const params = new URLSearchParams();
    if (force) params.set("force", "true");
    if (revision !== undefined) params.set("revision", revision);
    const query = params.size > 0 ? `?${params.toString()}` : "";
    return this.request<{ ok: boolean }>(`/types/${typeId}${query}`, {
      method: "DELETE",
    });
  }

  /**
   * `POST /types/{id}/move`: 200 with what it would do for a dry run, 202
   * with the queued job otherwise.
   */
  async moveType(
    from: string,
    body: {
      to: string;
      properties?: Record<string, unknown>;
      dry_run?: boolean;
    },
  ): Promise<ApiResponse<TypeMoveDryRun | BulkActionJob>> {
    return this.request<TypeMoveDryRun | BulkActionJob>(
      `/types/${encodeURIComponent(from)}/move`,
      { method: "POST", body },
    );
  }

  async exportItems(
    filters: {
      type?: string;
      state?: string;
      source?: string;
      occurred_after?: string;
      occurred_before?: string;
    } = {},
  ): Promise<ApiResponse<string>> {
    const params = new URLSearchParams();
    for (const [key, value] of Object.entries(filters)) {
      if (value !== undefined) params.set(key, String(value));
    }
    const query = params.toString();
    return this.requestText(`/export${query ? `?${query}` : ""}`);
  }

  /**
   * `GET /export?format=archive` — the tar a restore reads, returned as
   * raw bytes that `restoreArchive` posts back.
   */
  async exportArchive(
    filters: {
      type?: string;
      state?: string;
      source?: string;
      occurred_after?: string;
      occurred_before?: string;
      files?: string;
    } = {},
  ): Promise<ApiResponse<Uint8Array>> {
    const params = new URLSearchParams({ format: "archive" });
    for (const [key, value] of Object.entries(filters)) {
      if (value !== undefined) params.set(key, String(value));
    }
    const url = `${this.baseUrl}/export?${params.toString()}`;
    try {
      const response = await this.http.raw(url, {
        headers: { ...this.authHeaders() },
        responseType: "arrayBuffer",
        ignoreResponseError: true,
      });
      const ok = response.status >= 200 && response.status < 300;
      let error: ErrorResponse | undefined;
      if (!ok) {
        error = {
          error: {
            code: "UNKNOWN_ERROR",
            message: `Request failed with status ${response.status}`,
          },
        };
      }
      return {
        status: response.status,
        data: new Uint8Array(
          (response._data as ArrayBuffer) ?? new ArrayBuffer(0),
        ),
        headers: response.headers,
        ok,
        error,
      };
    } catch (err) {
      return {
        status: 0,
        data: new Uint8Array(0),
        headers: new Headers(),
        ok: false,
        error: {
          error: {
            code: "NETWORK_ERROR",
            message: err instanceof Error ? err.message : String(err),
          },
        },
      };
    }
  }

  /** `PUT /items/:id/extensions/:namespace` — replace one extension namespace. */
  async setItemExtension(
    id: string,
    namespace: string,
    data: Record<string, unknown>,
    readRevision?: string,
  ): Promise<ApiResponse<{ data: ItemExtension[] }>> {
    return this.request<{ data: ItemExtension[] }>(
      `/items/${id}/extensions/${namespace}${readRevisionQuery(readRevision)}`,
      {
        method: "PUT",
        body: data,
      },
    );
  }

  /**
   * `GET /items/stats` with no parameters — counts keyed by lifecycle state.
   *
   * With no filter the narrowing is entirely the caller's own scope. That is
   * what makes it worth asserting on: it returns numbers rather than items, so
   * a filter applied while shaping a response instead of inside the query
   * leaves this answer unchanged while every other read narrows.
   */
  async itemStats(): Promise<ApiResponse<Record<string, number>>> {
    return this.request<Record<string, number>>("/items/stats");
  }

  async bulkItems(
    input: BulkInput | BulkItemInput[],
  ): Promise<ApiResponse<BulkResponse>> {
    const body: BulkInput = Array.isArray(input) ? { items: input } : input;
    return this.request<BulkResponse>("/items/bulk", {
      method: "POST",
      body: body as unknown as Record<string, unknown>,
    });
  }

  /**
   * POST /items/bulk-get — read many items by id in one round-trip. Ids the
   * caller cannot read (type not permitted, trashed, or non-existent) are
   * omitted from `data` rather than erroring. `metadata` is present only when
   * `include` carries `metadata`.
   */
  async bulkGet(
    ids: string[],
    include?: Array<"edges" | "metadata" | "extensions" | "hidden">,
  ): Promise<ApiResponse<{ data: MarfaItem[]; metadata?: MarfaMetadata[] }>> {
    return this.request<{ data: MarfaItem[]; metadata?: MarfaMetadata[] }>(
      "/items/bulk-get",
      {
        method: "POST",
        body: { ids, ...(include ? { include } : {}) },
      },
    );
  }

  /** POST /items/lookup — items by link, natural key or id, in every state,
   *  and the tombstones purges left for the keys named. */
  async lookupItems(input: LookupInput): Promise<ApiResponse<LookupResponse>> {
    return this.request<LookupResponse>("/items/lookup", {
      method: "POST",
      body: input as unknown as Record<string, unknown>,
    });
  }

  /** POST /items/titles: the active and archived items titled by each name,
   *  once both are folded, one result for each name in the order named. */
  async findItemsByTitle(names: string[]): Promise<
    ApiResponse<{
      data: Array<{
        name: string;
        items: Array<{
          id: string;
          type: string;
          title: string;
          has_blob: boolean;
        }>;
        more: boolean;
      }>;
    }>
  > {
    return this.request("/items/titles", {
      method: "POST",
      body: { names },
    });
  }

  async findItemsByBlob(hashes: string[]): Promise<
    ApiResponse<{
      data: Array<{
        hash: string;
        items: Array<{ id: string; type: string; title: string | null }>;
        more: boolean;
      }>;
    }>
  > {
    return this.request("/items/blobs", {
      method: "POST",
      body: { hashes },
    });
  }

  /** POST /items/tombstones — moves the named tombstones' `settled_at`
   *  later, never earlier. */
  async settleTombstones(
    input: Omit<LookupInput, "ids" | "include"> & { settled_at: string },
  ): Promise<ApiResponse<{ data: Tombstone[] }>> {
    return this.request<{ data: Tombstone[] }>("/items/tombstones", {
      method: "POST",
      body: input as unknown as Record<string, unknown>,
    });
  }

  /**
   * POST /items/bulk-actions. dry_run stays synchronous (200 with
   * BulkActionResponse inline); non-dry-run returns 202 with a
   * BulkActionJob envelope. Callers narrow on `res.status` to decide
   * which shape they got; use `pollBulkActionJob` to drive a queued
   * job to a terminal state.
   *
   * Returned as `BulkActionResponse | BulkActionJob` because the
   * envelope changes by status. Tests destructure the union via the
   * status field.
   */
  async bulkAction(
    input: BulkActionInput,
    options?: { idempotencyKey?: string },
  ): Promise<ApiResponse<BulkActionResponse | BulkActionJob>> {
    return this.request<BulkActionResponse | BulkActionJob>(
      "/items/bulk-actions",
      {
        method: "POST",
        body: input as unknown as Record<string, unknown>,
        ...(options?.idempotencyKey && {
          headers: { "Idempotency-Key": options.idempotencyKey },
        }),
      },
    );
  }

  async bulkActionStatus(jobId: string): Promise<ApiResponse<BulkActionJob>> {
    return this.request<BulkActionJob>(
      `/items/bulk-actions/jobs/${encodeURIComponent(jobId)}`,
    );
  }

  /** Request cancellation of a bulk-action job. Idempotent on a job already in a terminal state. */
  async bulkActionCancel(jobId: string): Promise<ApiResponse<BulkActionJob>> {
    return this.request<BulkActionJob>(
      `/items/bulk-actions/jobs/${encodeURIComponent(jobId)}/cancel`,
      { method: "POST" },
    );
  }

  /**
   * Tight defaults suit fast in-test convergence; raise them through
   * `options` where a bulk-action job is expected to outlast them.
   */
  async pollBulkActionToTerminal(
    jobId: string,
    options: { intervalMs?: number; timeoutMs?: number } = {},
  ): Promise<BulkActionJob> {
    const intervalMs = options.intervalMs ?? 100;
    const timeoutMs = options.timeoutMs ?? 30_000;
    const start = Date.now();
    for (;;) {
      const res = await this.bulkActionStatus(jobId);
      if (!res.ok || !res.data) {
        throw new Error(
          `pollBulkActionToTerminal: GET failed with status ${String(res.status)}`,
        );
      }
      const job = res.data;
      if (
        job.status === "completed" ||
        job.status === "failed" ||
        job.status === "canceled"
      ) {
        return job;
      }
      if (Date.now() - start >= timeoutMs) {
        throw new Error(
          `pollBulkActionToTerminal: job ${jobId} did not terminate within ${String(timeoutMs)}ms (last status: ${job.status})`,
        );
      }
      await new Promise<void>((resolve) => setTimeout(resolve, intervalMs));
    }
  }

  /** Restore an archive with recent owner authentication. */
  async restoreArchive(
    archive: ArrayBuffer | Uint8Array,
  ): Promise<ApiResponse<RestoreArchiveResponse>> {
    return this.requestBinary<RestoreArchiveResponse>(
      "/restore",
      archive,
      "application/x-tar",
    );
  }

  async bulkEdges(
    input: BulkEdgeInput,
  ): Promise<ApiResponse<BulkEdgeResponse>> {
    return this.request<BulkEdgeResponse>("/edges/bulk", {
      method: "POST",
      body: input as unknown as Record<string, unknown>,
    });
  }

  /**
   * `id` and `acknowledged` mirror `createItem`: a client that mints its own
   * edge ids keeps them, and a repeat under an id already naming this exact
   * edge is answered with the stored edge rather than a second one. An id
   * naming a *different* edge is a collision rather than a repeat and is
   * refused 409.
   */
  async createEdge(input: {
    id?: string;
    from_id: string;
    to_id: string;
    edge_type: string;
    properties?: Record<string, unknown>;
  }): Promise<ApiResponse<{ edge: MarfaEdge; acknowledged?: boolean }>> {
    return this.request<{ edge: MarfaEdge; acknowledged?: boolean }>("/edges", {
      method: "POST",
      body: input,
    });
  }

  /**
   * `version` is required for the same reason it is on the item door: an edge
   * update names the version it read or it silently loses the other writer's
   * edit, and a request naming none is refused `400 missing_required_field`.
   */
  async updateEdge(
    id: string,
    changes: {
      properties?: Record<string, unknown>;
      from_id?: string;
      to_id?: string;
      version: number;
    },
    headers?: Record<string, string>,
  ): Promise<ApiResponse<{ edge: MarfaEdge }>> {
    return this.request<{ edge: MarfaEdge }>(`/edges/${id}`, {
      method: "PATCH",
      body: changes,
      ...(headers === undefined ? {} : { headers }),
    });
  }

  async deleteEdge(id: string): Promise<ApiResponse<{ ok: boolean }>> {
    return this.request<{ ok: boolean }>(`/edges/${id}`, {
      method: "DELETE",
    });
  }

  async listItemEdges(
    id: string,
    opts: { edge_type?: string; cursor?: string; limit?: number } = {},
  ): Promise<ApiResponse<PaginatedResult<MarfaEdge>>> {
    const params = new URLSearchParams();
    for (const [key, value] of Object.entries(opts)) {
      if (value !== undefined) params.set(key, String(value));
    }
    const query = params.toString();
    return this.request<PaginatedResult<MarfaEdge>>(
      `/items/${id}/edges${query ? `?${query}` : ""}`,
    );
  }

  async listItemBackrefs(
    id: string,
    opts: { edge_type?: string; cursor?: string; limit?: number } = {},
  ): Promise<ApiResponse<PaginatedResult<MarfaEdge>>> {
    const params = new URLSearchParams();
    for (const [key, value] of Object.entries(opts)) {
      if (value !== undefined) params.set(key, String(value));
    }
    const query = params.toString();
    return this.request<PaginatedResult<MarfaEdge>>(
      `/items/${id}/backrefs${query ? `?${query}` : ""}`,
    );
  }

  async registerEdgeType(
    input: EdgeTypeRegistration,
  ): Promise<ApiResponse<EdgeTypeDefinition>> {
    return this.request<EdgeTypeDefinition>("/edge-types", {
      method: "POST",
      body: input,
    });
  }

  async listEdgeTypes(): Promise<
    ApiResponse<PaginatedResult<EdgeTypeDefinition>>
  > {
    return this.request<PaginatedResult<EdgeTypeDefinition>>("/edge-types");
  }

  async deleteEdgeType(
    id: string,
    force?: boolean,
  ): Promise<ApiResponse<{ ok: boolean }>> {
    const query = force === true ? "?force=true" : "";
    return this.request<{ ok: boolean }>(`/edge-types/${id}${query}`, {
      method: "DELETE",
    });
  }

  /**
   * Remove an outbound webhook subscription. Needs `webhooks.manage`. The route
   * answers 404 to a credential that cannot see the item, so it takes the
   * credential that registered it.
   */
  async deleteWebhook(id: string): Promise<ApiResponse<{ ok: boolean }>> {
    return this.request<{ ok: boolean }>(`/webhooks/${id}`, {
      method: "DELETE",
    });
  }

  async uploadBlob(
    data: Uint8Array | Blob,
    mimeType: string,
  ): Promise<ApiResponse<BlobUploadResponse>> {
    return this.request<BlobUploadResponse>("/blobs", {
      method: "POST",
      body: data,
      headers: { "Content-Type": mimeType },
    });
  }

  async downloadBlob(
    hash: string,
    headers: Record<string, string> = {},
  ): Promise<ApiResponse<ArrayBuffer>> {
    return this.requestRaw(`/blobs/${hash}`, headers);
  }

  /** `HEAD /blobs/{hash}`: the headers a download would carry, no body. */
  async headBlob(
    hash: string,
    headers: Record<string, string> = {},
  ): Promise<ApiResponse<ArrayBuffer>> {
    return this.requestRaw(`/blobs/${hash}`, headers, "HEAD");
  }

  /** `GET /blobs/stores`: the stores the instance keeps bytes in, and the
   *  live copies a blob keeps at the least. */
  async listBlobStores(): Promise<
    ApiResponse<PaginatedResult<BlobStoreRow> & { min_copies: number }>
  > {
    return this.request<PaginatedResult<BlobStoreRow> & { min_copies: number }>(
      "/blobs/stores",
    );
  }

  /** `DELETE /blobs/{hash}/copies/{store}`: delete one store's copy. */
  async deleteBlobCopy(
    hash: string,
    store: string,
  ): Promise<ApiResponse<{ ok: true }>> {
    return this.request<{ ok: true }>(`/blobs/${hash}/copies/${store}`, {
      method: "DELETE",
    });
  }

  /** `GET /blobs/orphans`: the blobs nothing references. */
  async listBlobOrphans(): Promise<
    ApiResponse<PaginatedResult<BlobOrphanRow>>
  > {
    return this.request<PaginatedResult<BlobOrphanRow>>("/blobs/orphans");
  }

  /** `GET /blobs/{hash}/copies`: the copy record for one blob. */
  async listBlobCopies(
    hash: string,
  ): Promise<ApiResponse<PaginatedResult<BlobCopyRow>>> {
    return this.request<PaginatedResult<BlobCopyRow>>(`/blobs/${hash}/copies`);
  }

  /** `GET /housekeeping`: the jobs the server runs on itself. */
  async listHousekeeping(): Promise<
    ApiResponse<PaginatedResult<HousekeepingJobRow>>
  > {
    return this.request<PaginatedResult<HousekeepingJobRow>>("/housekeeping");
  }

  /** `POST /housekeeping/{name}/run`: one housekeeping job, now. */
  async runHousekeeping(name: string): Promise<ApiResponse<HousekeepingRun>> {
    return this.request<HousekeepingRun>(`/housekeeping/${name}/run`, {
      method: "POST",
    });
  }

  /** `GET /update`: the running release, the newest one found and how to move to it. */
  async getUpdate(): Promise<ApiResponse<UpdateStatus>> {
    return this.request<UpdateStatus>("/update");
  }

  /** `POST /update`: starts an update where the server can make one. */
  async startUpdate(): Promise<ApiResponse<UpdateStatus>> {
    return this.request<UpdateStatus>("/update", { method: "POST" });
  }

  /** `GET /backups`: the backups in the object store, newest first. */
  async listBackups(): Promise<ApiResponse<PaginatedResult<BackupRow>>> {
    return this.request<PaginatedResult<BackupRow>>("/backups");
  }

  /** `POST /backups`: a backup, now. */
  async runBackup(): Promise<ApiResponse<BackupRun>> {
    return this.request<BackupRun>("/backups", { method: "POST" });
  }

  /** `POST /backups/folder/adopt`: a new store in a backup folder whose marker is gone. */
  async adoptBackupFolder(): Promise<ApiResponse<BackupFolderAdopted>> {
    return this.request<BackupFolderAdopted>("/backups/folder/adopt", {
      method: "POST",
    });
  }

  /** `POST /backups/{instance_id}/{name}/restore`: the named backup, read by the server. */
  async restoreBackup(
    instanceId: string,
    name: string,
    options: { allow_missing_files?: boolean } = {},
  ): Promise<
    ApiResponse<
      RestoreArchiveResponse & { backup: { name: string; instance_id: string } }
    >
  > {
    return this.request<
      RestoreArchiveResponse & { backup: { name: string; instance_id: string } }
    >(
      `/backups/${encodeURIComponent(instanceId)}/${encodeURIComponent(name)}/restore${
        options.allow_missing_files === undefined
          ? ""
          : `?allow_missing_files=${options.allow_missing_files}`
      }`,
      { method: "POST" },
    );
  }

  /** `POST /connectors`: register this client's key, or update the
   *  registration it already has. */
  async registerConnector(input: {
    name: string;
    description?: string;
    read_only_types?: string[];
  }): Promise<ApiResponse<ConnectorRow>> {
    const answer = await this.request<ConnectorRow>("/connectors", {
      method: "POST",
      body: input,
    });
    if (answer.ok) this.registered = answer.data.id;
    return answer;
  }

  async listConnectors(): Promise<ApiResponse<PaginatedResult<ConnectorRow>>> {
    return this.request<PaginatedResult<ConnectorRow>>("/connectors");
  }

  async getConnector(id: string): Promise<ApiResponse<ConnectorRow>> {
    return this.request<ConnectorRow>(`/connectors/${id}`);
  }

  async deleteConnector(id: string): Promise<ApiResponse<{ ok: true }>> {
    return this.request<{ ok: true }>(`/connectors/${id}`, {
      method: "DELETE",
    });
  }

  /**
   * `POST /connectors/{id}/heartbeat`: for the connector this client
   * registered, or for `id`. With neither, it names a connector nothing holds.
   */
  async sendConnectorHeartbeat(
    id?: string,
  ): Promise<ApiResponse<{ last_heartbeat_at: string }>> {
    return this.request<{ last_heartbeat_at: string }>(
      `/connectors/${this.connectorId(id)}/heartbeat`,
      { method: "POST" },
    );
  }

  /** `POST /connectors/{id}/runs`: for the connector this client registered, or for `id`. */
  async reportConnectorRun(
    input: ConnectorRunInput,
    id?: string,
  ): Promise<ApiResponse<ConnectorRun>> {
    return this.request<ConnectorRun>(
      `/connectors/${this.connectorId(id)}/runs`,
      {
        method: "POST",
        body: input as unknown as Record<string, unknown>,
      },
    );
  }

  private connectorId(id: string | undefined): string {
    return id ?? this.registered ?? "01a0c000-0000-7000-8000-000000000000";
  }

  async listConnectorRuns(
    id: string,
    page: { limit?: number; cursor?: string } = {},
  ): Promise<ApiResponse<PaginatedResult<ConnectorRun>>> {
    return this.request<PaginatedResult<ConnectorRun>>(
      `/connectors/${id}/runs${pageQuery(page)}`,
    );
  }

  /** `POST /connectors/{id}/hold`: take or renew the hold for `process`. */
  async takeConnectorHold(
    id: string,
    process: string,
  ): Promise<ApiResponse<ConnectorHoldTaken>> {
    return this.request<ConnectorHoldTaken>(`/connectors/${id}/hold`, {
      method: "POST",
      body: { process },
    });
  }

  async releaseConnectorHold(
    id: string,
    process: string,
  ): Promise<ApiResponse<{ ok: true }>> {
    return this.request<{ ok: true }>(
      `/connectors/${id}/hold?${new URLSearchParams({ process }).toString()}`,
      { method: "DELETE" },
    );
  }

  async getConnectorState(id: string): Promise<ApiResponse<ConnectorStateRow>> {
    return this.request<ConnectorStateRow>(`/connectors/${id}/state`);
  }

  async replaceConnectorState(
    id: string,
    input: {
      process: string;
      state: Record<string, unknown>;
      problems?: Record<string, string>;
    },
  ): Promise<ApiResponse<ConnectorStateWritten>> {
    return this.request<ConnectorStateWritten>(`/connectors/${id}/state`, {
      method: "PUT",
      body: input,
    });
  }

  async deleteConnectorState(id: string): Promise<ApiResponse<{ ok: true }>> {
    return this.request<{ ok: true }>(`/connectors/${id}/state`, {
      method: "DELETE",
    });
  }

  async writeConnectorAgreements(
    id: string,
    input: ConnectorAgreementsInput,
  ): Promise<ApiResponse<ConnectorAgreementsWritten>> {
    return this.request<ConnectorAgreementsWritten>(
      `/connectors/${id}/agreements`,
      { method: "POST", body: input as unknown as Record<string, unknown> },
    );
  }

  async lookupConnectorAgreements(
    id: string,
    itemIds: string[],
  ): Promise<ApiResponse<{ data: ConnectorAgreementRow[] }>> {
    return this.request<{ data: ConnectorAgreementRow[] }>(
      `/connectors/${id}/agreements/lookup`,
      { method: "POST", body: { item_ids: itemIds } },
    );
  }

  async listConnectorAgreements(
    id: string,
    query: { waiting?: boolean; limit?: number; cursor?: string } = {},
  ): Promise<ApiResponse<PaginatedResult<ConnectorAgreementRow>>> {
    const params = new URLSearchParams();
    for (const [name, value] of Object.entries(query)) {
      if (value !== undefined) params.set(name, String(value));
    }
    const search = params.toString();
    return this.request<PaginatedResult<ConnectorAgreementRow>>(
      `/connectors/${id}/agreements${search === "" ? "" : `?${search}`}`,
    );
  }

  /** `POST /connectors/{id}/endpoints`: an address a sender posts to. */
  async createInboundEndpoint(
    id: string,
    input: { label?: string; duplicate_header?: string } = {},
  ): Promise<ApiResponse<InboundEndpointRow>> {
    return this.request<InboundEndpointRow>(`/connectors/${id}/endpoints`, {
      method: "POST",
      body: input,
    });
  }

  async listInboundEndpoints(
    id: string,
  ): Promise<ApiResponse<PaginatedResult<InboundEndpointRow>>> {
    return this.request<PaginatedResult<InboundEndpointRow>>(
      `/connectors/${id}/endpoints`,
    );
  }

  async retireInboundEndpoint(
    id: string,
    endpointId: string,
  ): Promise<ApiResponse<InboundEndpointRow>> {
    return this.request<InboundEndpointRow>(
      `/connectors/${id}/endpoints/${endpointId}`,
      { method: "DELETE" },
    );
  }

  async listInboundDeliveries(
    id: string,
    query: {
      state?: "pending" | "handled" | "any";
      endpoint_id?: string;
      limit?: number;
      cursor?: string;
    } = {},
  ): Promise<ApiResponse<PaginatedResult<InboundDeliveryRow>>> {
    const params = new URLSearchParams();
    for (const [name, value] of Object.entries(query)) {
      if (value !== undefined) params.set(name, String(value));
    }
    const search = params.toString();
    return this.request<PaginatedResult<InboundDeliveryRow>>(
      `/connectors/${id}/deliveries${search === "" ? "" : `?${search}`}`,
    );
  }

  /** The body door answers bytes, which the JSON transport would decode, so
   *  this answers the response itself. */
  async getInboundDeliveryBody(
    id: string,
    deliveryId: string,
  ): Promise<Response> {
    return this.send(
      `${this.baseUrl}/connectors/${id}/deliveries/${deliveryId}/body`,
      { headers: { ...this.authHeaders() } },
    );
  }

  async markInboundDeliveriesHandled(
    id: string,
    input: { ids: string[]; outcome: InboundOutcome },
  ): Promise<ApiResponse<{ data: InboundDeliveryRow[] }>> {
    return this.request<{ data: InboundDeliveryRow[] }>(
      `/connectors/${id}/deliveries/handled`,
      { method: "POST", body: input },
    );
  }

  async createKey(
    request: ApiKeyRequest,
  ): Promise<ApiResponse<ApiKeyResponse>> {
    return this.request<ApiKeyResponse>("/keys", {
      method: "POST",
      body: request,
    });
  }

  async listKeys(): Promise<ApiResponse<PaginatedResult<ApiKeyResponse>>> {
    return this.request<PaginatedResult<ApiKeyResponse>>("/keys");
  }

  async getCurrentKey(): Promise<ApiResponse<ApiKeyResponse>> {
    return this.request<ApiKeyResponse>("/keys/current");
  }

  async revokeKey(id: string): Promise<ApiResponse<{ ok: boolean }>> {
    return this.request<{ ok: boolean }>(`/keys/${id}`, {
      method: "DELETE",
    });
  }

  async getConfig(): Promise<ApiResponse<unknown>> {
    return this.request<unknown>("/config");
  }

  async updateConfig(
    config: Record<string, unknown>,
  ): Promise<ApiResponse<unknown>> {
    return this.request<unknown>("/config", {
      method: "PUT",
      body: config,
    });
  }

  async patchConfig(
    changes: Record<string, unknown>,
  ): Promise<ApiResponse<unknown>> {
    return this.request<unknown>("/config", {
      method: "PATCH",
      body: changes,
    });
  }

  async addTags(
    id: string,
    tags: string[],
    options?: { version?: number },
  ): Promise<ApiResponse<{ tags: string[] }>> {
    const query =
      options?.version === undefined
        ? ""
        : `?version=${String(options.version)}`;
    return this.request<{ tags: string[] }>(`/items/${id}/tags${query}`, {
      method: "POST",
      body: { tags },
    });
  }

  async replaceTags(
    id: string,
    input: ReplaceTagsInput,
  ): Promise<ApiResponse<{ tags: string[] }>> {
    return this.request<{ tags: string[] }>(`/items/${id}/tags`, {
      method: "PUT",
      body: input,
    });
  }

  async listTags(): Promise<
    ApiResponse<PaginatedResult<{ tag: string; count: number }>>
  > {
    return this.request<PaginatedResult<{ tag: string; count: number }>>(
      "/tags",
    );
  }

  async listOccurrences(query: {
    from?: string;
    to?: string;
    type?: string;
  }): Promise<ApiResponse<OccurrencesResponse>> {
    const params = new URLSearchParams();
    for (const [key, value] of Object.entries(query)) {
      if (value !== undefined) params.set(key, value);
    }
    const encoded = params.toString();
    return this.request<OccurrencesResponse>(
      `/occurrences${encoded ? `?${encoded}` : ""}`,
    );
  }

  async listItemExtensions(
    id: string,
  ): Promise<ApiResponse<{ data: ItemExtension[] }>> {
    return this.request<{ data: ItemExtension[] }>(`/items/${id}/extensions`);
  }

  /**
   * The item read with its inbound edges hydrated beside it.
   *
   * `backrefs` is a sibling of `item` rather than a block on it, because
   * the outbound edges the read always carries are the item's own and the
   * inbound ones are other items' statements about it.
   */
  async getItemWithBackrefs(id: string): Promise<
    ApiResponse<{
      item: MarfaItem;
      metadata: MarfaMetadata;
      backrefs?: Record<string, PaginatedResult<MarfaEdge>>;
    }>
  > {
    return this.request<{
      item: MarfaItem;
      metadata: MarfaMetadata;
      backrefs?: Record<string, PaginatedResult<MarfaEdge>>;
    }>(`/items/${id}?include=backrefs`);
  }

  /**
   * The item read with the extras named in `include` (`backrefs`,
   * `neighbors`), the outbound `item.edges` always beside it.
   */
  async getItemIncluding(
    id: string,
    include: Array<"backrefs" | "neighbors">,
  ): Promise<
    ApiResponse<{
      item: MarfaItem;
      backrefs?: Record<string, PaginatedResult<MarfaEdge>>;
      neighbors?: { item: MarfaItem }[];
    }>
  > {
    return this.request<{
      item: MarfaItem;
      backrefs?: Record<string, PaginatedResult<MarfaEdge>>;
      neighbors?: { item: MarfaItem }[];
    }>(`/items/${id}?include=${include.join(",")}`);
  }

  /** The item read with the first page of its version history beside it. */
  async getItemWithVersions(id: string): Promise<
    ApiResponse<{
      item: MarfaItem;
      metadata: MarfaMetadata;
      versions: PaginatedResult<MarfaVersion>;
    }>
  > {
    return this.request<{
      item: MarfaItem;
      metadata: MarfaMetadata;
      versions: PaginatedResult<MarfaVersion>;
    }>(`/items/${id}?include=versions`);
  }

  async getItemExtension(
    id: string,
    namespace: string,
  ): Promise<ApiResponse<ItemExtension>> {
    return this.request<ItemExtension>(`/items/${id}/extensions/${namespace}`);
  }

  async deleteItemExtension(
    id: string,
    namespace: string,
    readRevision?: string,
  ): Promise<ApiResponse<{ data: ItemExtension[] }>> {
    return this.request<{ data: ItemExtension[] }>(
      `/items/${id}/extensions/${namespace}${readRevisionQuery(readRevision)}`,
      { method: "DELETE" },
    );
  }

  async listEdges(
    opts: {
      edge_type?: string;
      updated_after?: string;
      updated_before?: string;
      cursor?: string;
      limit?: number;
    } = {},
  ): Promise<ApiResponse<PaginatedResult<MarfaEdge>>> {
    const params = new URLSearchParams();
    for (const [key, value] of Object.entries(opts)) {
      if (value !== undefined) params.set(key, String(value));
    }
    const query = params.toString();
    return this.request<PaginatedResult<MarfaEdge>>(
      `/edges${query ? `?${query}` : ""}`,
    );
  }

  async getEdge(id: string): Promise<ApiResponse<{ edge: MarfaEdge }>> {
    return this.request<{ edge: MarfaEdge }>(`/edges/${id}`);
  }

  /** `GET /blobs/{hash}/url`: a time-limited link the bytes can be fetched from. */
  async getBlobUrl(
    hash: string,
    ttlSeconds?: number,
  ): Promise<ApiResponse<{ url: string; ttl_seconds: number }>> {
    const query =
      ttlSeconds === undefined ? "" : `?ttl_seconds=${String(ttlSeconds)}`;
    return this.request<{ url: string; ttl_seconds: number }>(
      `/blobs/${hash}/url${query}`,
    );
  }

  async updateKey(
    id: string,
    changes: Partial<ApiKeyRequest>,
  ): Promise<ApiResponse<ApiKeyResponse>> {
    return this.request<ApiKeyResponse>(`/keys/${id}`, {
      method: "PATCH",
      body: changes,
    });
  }

  async createWebhook(input: {
    url: string;
    events: string[];
    type_filter?: string | null;
    secret?: string;
  }): Promise<ApiResponse<Webhook>> {
    return this.request<Webhook>("/webhooks", { method: "POST", body: input });
  }

  async listWebhooks(): Promise<ApiResponse<PaginatedResult<Webhook>>> {
    return this.request<PaginatedResult<Webhook>>("/webhooks");
  }

  async getWebhook(id: string): Promise<ApiResponse<Webhook>> {
    return this.request<Webhook>(`/webhooks/${id}`);
  }

  async updateWebhook(
    id: string,
    changes: {
      url?: string;
      events?: string[];
      type_filter?: string | null;
      active?: boolean;
      version?: number;
    },
  ): Promise<ApiResponse<Webhook>> {
    return this.request<Webhook>(`/webhooks/${id}`, {
      method: "PATCH",
      body: changes,
    });
  }

  async replaceWebhookSecret(
    id: string,
    body: { secret?: string; version?: number } = {},
  ): Promise<ApiResponse<Webhook>> {
    return this.request<Webhook>(`/webhooks/${id}/secret`, {
      method: "POST",
      body,
    });
  }

  async listWebhookDeliveries(
    id: string,
    page: { limit?: number; cursor?: string } = {},
  ): Promise<ApiResponse<PaginatedResult<WebhookDelivery>>> {
    return this.request<PaginatedResult<WebhookDelivery>>(
      `/webhooks/${id}/deliveries${pageQuery(page)}`,
    );
  }

  async listAudit(
    query: {
      action?: string;
      resource_type?: string;
      resource_id?: string;
      kind?: "access" | "data" | "settings" | "housekeeping";
      q?: string;
      created_after?: string;
      created_before?: string;
      limit?: number;
      cursor?: string;
    } = {},
  ): Promise<ApiResponse<PaginatedResult<AuditEntry>>> {
    const params = new URLSearchParams();
    for (const [key, value] of Object.entries(query)) {
      if (value !== undefined) params.set(key, String(value));
    }
    const encoded = params.toString();
    return this.request<PaginatedResult<AuditEntry>>(
      `/audit${encoded ? `?${encoded}` : ""}`,
    );
  }

  /** `POST /owner`: one-time machine-issued claim proof. */
  async createOwner(body: {
    code?: string;
    username: string;
    email?: string;
    password: string;
    name?: string;
  }): Promise<ApiResponse<Owner>> {
    return this.request<Owner>("/owner", { method: "POST", body });
  }

  /** `POST /oauth/register`: dynamic client registration; no credential. */
  async registerOAuthClient(
    body: Record<string, unknown>,
  ): Promise<ApiResponse<Record<string, unknown>>> {
    const url = `${this.baseUrl}/oauth/register`;
    try {
      const response = await this.http.raw(url, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body,
        responseType: "json",
        ignoreResponseError: true,
      });
      const ok = response.status >= 200 && response.status < 300;
      return {
        status: response.status,
        data: response._data as Record<string, unknown>,
        headers: response.headers,
        ok,
        error: ok ? undefined : (response._data as ErrorResponse),
      };
    } catch (err) {
      return {
        status: 0,
        data: {},
        headers: new Headers(),
        ok: false,
        error: {
          error: {
            code: "NETWORK_ERROR",
            message: err instanceof Error ? err.message : String(err),
          },
        },
      };
    }
  }

  async openApiDocument(): Promise<
    ApiResponse<{ openapi: string; paths: Record<string, unknown> }>
  > {
    return this.request<{ openapi: string; paths: Record<string, unknown> }>(
      "/openapi.json",
    );
  }

  async root(): Promise<
    ApiResponse<{
      name: string;
      version: string;
      release?: string;
      instance_id: string;
      contract: number;
      features: string[];
      max_request_bytes: number;
      unread_types: string[];
    }>
  > {
    return this.request<{
      name: string;
      version: string;
      release?: string;
      instance_id: string;
      contract: number;
      features: string[];
      max_request_bytes: number;
      unread_types: string[];
    }>("/");
  }

  /**
   * Issue a request the typed methods above cannot express.
   *
   * Every other method on this client names a parameter the server is known
   * to serve. That is the right default and it is exactly wrong for a suite
   * whose job is to establish whether a parameter exists at all: a query key
   * or request header that has not shipped has no typed method to call, and
   * adding one would assert the surface the test is supposed to be asking
   * about. This is the escape hatch for that case, and only that case — reach
   * for a typed method whenever one fits.
   *
   * It goes through the same path as everything else, so a failure still
   * arrives as data on `ok`/`status`/`error` rather than as a throw.
   */
  async rawRequest<T>(
    path: string,
    options: FetchOptions = {},
  ): Promise<ApiResponse<T>> {
    return this.request<T>(path, options);
  }

  private async request<T>(
    path: string,
    options: FetchOptions = {},
  ): Promise<ApiResponse<T>> {
    const url = `${this.baseUrl}${path}`;
    const headers: Record<string, string> = {
      ...this.authHeaders(),
      ...((options.headers as Record<string, string>) ?? {}),
    };

    if (
      options.body &&
      typeof options.body === "object" &&
      !(options.body instanceof Uint8Array) &&
      !(options.body instanceof Blob) &&
      !headers["Content-Type"]
    ) {
      headers["Content-Type"] = "application/json";
    }

    try {
      const response = await this.http.raw(url, {
        ...options,
        headers,
        responseType: "json",
        ignoreResponseError: true,
      });

      const ok = response.status >= 200 && response.status < 300;

      return {
        status: response.status,
        data: response._data as T,
        headers: response.headers,
        ok,
        error: ok ? undefined : (response._data as ErrorResponse),
      };
    } catch (err) {
      return {
        status: 0,
        data: undefined as T,
        headers: new Headers(),
        ok: false,
        error: {
          error: {
            code: "NETWORK_ERROR",
            message: err instanceof Error ? err.message : String(err),
          },
        },
      };
    }
  }

  private async requestRaw(
    path: string,
    extraHeaders: Record<string, string> = {},
    method: "GET" | "HEAD" = "GET",
  ): Promise<ApiResponse<ArrayBuffer>> {
    const url = `${this.baseUrl}${path}`;
    try {
      const response = await this.http.raw(url, {
        method,
        headers: { ...this.authHeaders(), ...extraHeaders },
        responseType: "arrayBuffer",
        ignoreResponseError: true,
      });

      const ok = response.status >= 200 && response.status < 300;

      let error: ErrorResponse | undefined;
      if (!ok) {
        try {
          const text = new TextDecoder().decode(response._data as ArrayBuffer);
          error = JSON.parse(text) as ErrorResponse;
        } catch {
          error = {
            error: {
              code: "UNKNOWN_ERROR",
              message: `Request failed with status ${response.status}`,
            },
          };
        }
      }

      return {
        status: response.status,
        data: response._data as ArrayBuffer,
        headers: response.headers,
        ok,
        error,
      };
    } catch (err) {
      return {
        status: 0,
        data: new ArrayBuffer(0),
        headers: new Headers(),
        ok: false,
        error: {
          error: {
            code: "NETWORK_ERROR",
            message: err instanceof Error ? err.message : String(err),
          },
        },
      };
    }
  }

  private async requestText(path: string): Promise<ApiResponse<string>> {
    const url = `${this.baseUrl}${path}`;
    try {
      const response = await this.http.raw(url, {
        headers: { ...this.authHeaders() },
        responseType: "text",
        ignoreResponseError: true,
      });

      const ok = response.status >= 200 && response.status < 300;

      let error: ErrorResponse | undefined;
      if (!ok) {
        try {
          error = JSON.parse((response._data as string) ?? "") as ErrorResponse;
        } catch {
          error = {
            error: {
              code: "UNKNOWN_ERROR",
              message: `Request failed with status ${response.status}`,
            },
          };
        }
      }

      return {
        status: response.status,
        data: (response._data as string) ?? "",
        headers: response.headers,
        ok,
        error,
      };
    } catch (err) {
      return {
        status: 0,
        data: "",
        headers: new Headers(),
        ok: false,
        error: {
          error: {
            code: "NETWORK_ERROR",
            message: err instanceof Error ? err.message : String(err),
          },
        },
      };
    }
  }

  private async requestBinary<T>(
    path: string,
    body: ArrayBuffer | Uint8Array,
    contentType: string,
  ): Promise<ApiResponse<T>> {
    const url = `${this.baseUrl}${path}`;
    try {
      const response = await this.http.raw(url, {
        method: "POST",
        headers: {
          ...this.authHeaders(),
          "Content-Type": contentType,
        },
        body,
        responseType: "json",
        ignoreResponseError: true,
      });

      const ok = response.status >= 200 && response.status < 300;

      return {
        status: response.status,
        data: response._data as T,
        headers: response.headers,
        ok,
        error: ok ? undefined : (response._data as ErrorResponse),
      };
    } catch (err) {
      return {
        status: 0,
        data: undefined as T,
        headers: new Headers(),
        ok: false,
        error: {
          error: {
            code: "NETWORK_ERROR",
            message: err instanceof Error ? err.message : String(err),
          },
        },
      };
    }
  }
}
