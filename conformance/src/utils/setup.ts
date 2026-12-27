import { randomUUID } from "node:crypto";
import { MarfaClient } from "../client/api.js";
import type {
  ApiResponse,
  TestContext,
  TrackedResource,
} from "../client/types.js";

export function requireApiUrl(): string {
  const url = process.env.MARFA_API_URL;
  if (!url) {
    throw new Error(
      "MARFA_API_URL is required. Point it at a locally booted server, e.g. " +
        "http://127.0.0.1:8600. `pnpm marfa:up` boots the server in this " +
        "checkout and writes an env file with both variables.",
    );
  }
  return url;
}

export function requireApiKey(): string {
  const key = process.env.MARFA_API_KEY;
  if (!key) {
    throw new Error(
      "MARFA_API_KEY is required. It is the provisioning key " +
        "`pnpm marfa:up` writes to its env file.",
    );
  }
  return key;
}

/** Retries a dropped connection or gateway failure: every file mints a key first, so one lost response takes down every test in it. A rejected payload is deterministic and not retried. */
async function mintKeyWithRetry<
  T extends {
    ok: boolean;
    status: number;
    error?: { error?: { code?: string } };
  },
>(mint: () => Promise<T>): Promise<T> {
  const isWorthRetrying = (r: T): boolean =>
    r.error?.error?.code === "NETWORK_ERROR" ||
    r.status === 502 ||
    r.status === 503 ||
    r.status === 504;

  const backoffsMs = [2000, 4000, 6000, 10000];
  let response = await mint();
  for (const wait of backoffsMs) {
    if (response.ok || !isWorthRetrying(response)) break;
    await new Promise((r) => setTimeout(r, wait));
    response = await mint();
  }
  return response;
}

export function newRunId(): string {
  return `r${randomUUID().slice(0, 11)}`;
}

export async function createTestContext(
  suite: string,
  file: string,
): Promise<{
  ctx: TestContext;
  client: MarfaClient;
  apiUrl: string;
  apiKey: string;
}> {
  const env = getClientFromEnv();
  const runId = newRunId();
  const source = `conformance-${runId}-${suite}-${file}`;

  const ctx: TestContext = {
    runId,
    source,
    trackedItems: [],
    trackedKeys: [],
    trackedEdges: [],
    trackedEdgeTypes: [],
    trackedFolders: [],
    trackedViews: [],
    trackedWebhooks: [],
    trackedTypes: [],
    client: undefined as unknown as MarfaClient,
  };

  const keyResp = await mintKeyWithRetry(() =>
    env.client.createKey({
      label: `${source}-key`,
      source,
      default_tier: "library",
    }),
  );
  if (!keyResp.ok || !keyResp.data) {
    throw new Error(
      `Failed to create per-test key for ${source}: ${JSON.stringify(keyResp.error)}`,
    );
  }

  const client = new MarfaClient({
    baseUrl: env.apiUrl,
    apiKey: keyResp.data.key,
  });
  ctx.client = client;
  ctx.trackedKeys.push(keyResp.data.id);

  trackRegisteredTypes(ctx, client);

  return { ctx, client, apiUrl: env.apiUrl, apiKey: keyResp.data.key };
}

export async function createSecondClient(
  ctx: TestContext,
  label = "second",
): Promise<MarfaClient> {
  const env = getClientFromEnv();
  const source = `${ctx.source}-${label}`;
  const keyResp = await mintKeyWithRetry(() =>
    env.client.createKey({
      label: `${source}-key`,
      source,
      default_tier: "library",
    }),
  );
  if (!keyResp.ok || !keyResp.data) {
    throw new Error(
      `Failed to create second client for ${source}: ${JSON.stringify(keyResp.error)}`,
    );
  }
  trackKey(ctx, keyResp.data.id);
  return new MarfaClient({ baseUrl: env.apiUrl, apiKey: keyResp.data.key });
}

export function trackItem(ctx: TestContext, id: string): void {
  if (!ctx.trackedItems.includes(id)) {
    ctx.trackedItems.push(id);
  }
}

export function trackKey(ctx: TestContext, id: string): void {
  if (!ctx.trackedKeys.includes(id)) {
    ctx.trackedKeys.push(id);
  }
}

export function trackEdge(ctx: TestContext, id: string): void {
  if (!ctx.trackedEdges.includes(id)) {
    ctx.trackedEdges.push(id);
  }
}

export function trackFolder(ctx: TestContext, id: string): void {
  if (!ctx.trackedFolders.includes(id)) {
    ctx.trackedFolders.push(id);
  }
}

export function trackView(ctx: TestContext, id: string): void {
  if (!ctx.trackedViews.includes(id)) {
    ctx.trackedViews.push(id);
  }
}

export function trackEdgeType(ctx: TestContext, id: string): void {
  if (!ctx.trackedEdgeTypes.includes(id)) {
    ctx.trackedEdgeTypes.push(id);
  }
}

export function trackWebhook(
  ctx: TestContext,
  id: string,
  createdBy?: unknown,
): void {
  if (ctx.trackedWebhooks.some((w) => w.id === id)) return;
  ctx.trackedWebhooks.push({ id, createdBy });
}

export function trackRegisteredTypes(
  ctx: TestContext,
  client: MarfaClient,
): void {
  const original = client.registerType.bind(client);
  client.registerType = async (
    ...args: Parameters<MarfaClient["registerType"]>
  ) => {
    const response = await original(...args);
    if (response.ok) {
      const schema = response.data;
      const tracked = ctx.trackedTypes.find((t) => t.id === schema.id);
      if (tracked) {
        tracked.createdBy = client;
        tracked.parent = schema.parent;
        tracked.constrainedTo = constraintTargets(schema.tables);
      } else {
        trackType(ctx, schema.id, client, schema.parent);
        const added = ctx.trackedTypes.find((t) => t.id === schema.id);
        if (added) added.constrainedTo = constraintTargets(schema.tables);
      }
    }
    return response;
  };

  const originalReplace = client.replaceType.bind(client);
  client.replaceType = async (
    ...args: Parameters<MarfaClient["replaceType"]>
  ) => {
    const response = await originalReplace(...args);
    if (response.ok) {
      const id = args[0];
      const tracked = ctx.trackedTypes.find((t) => t.id === id);
      if (tracked) {
        tracked.parent = response.data.parent;
        tracked.constrainedTo = constraintTargets(response.data.tables);
      }
    }
    return response;
  };
}

export function trackType(
  ctx: TestContext,
  id: string,
  createdBy?: unknown,
  parent?: string,
): void {
  const known = ctx.trackedTypes.find((t) => t.id === id);
  if (known) {
    if (parent !== undefined) known.parent = parent;
    return;
  }
  ctx.trackedTypes.push({ id, createdBy, parent });
}

function constraintTargets(
  tables?: Record<string, { columns?: Record<string, unknown> }>,
): string[] | undefined {
  const named = new Set<string>();
  for (const table of Object.values(tables ?? {})) {
    for (const column of Object.values(table.columns ?? {})) {
      const targets = (column as { type_constraints?: unknown })
        .type_constraints;
      if (!Array.isArray(targets)) continue;
      for (const target of targets) {
        if (typeof target === "string") named.add(target);
      }
    }
  }
  return named.size > 0 ? [...named] : undefined;
}

// Deletes within a phase are independent; the cap keeps a large teardown inside the hook timeout without flooding the server.
const CLEANUP_CONCURRENCY = 8;
// A delete that waits past the server's write wait answers 503 `write_contention`, which other files' writes on the shared CI server can cause: try again before it counts as a leak.
const CONTENTION_TRIES = 4;
const CONTENTION_PAUSE_MS = 250;

function contended(res: unknown): boolean {
  const answer = res as { ok?: boolean; status?: number } | undefined;
  return answer?.ok === false && answer.status === 503;
}
interface CleanupOutcome {
  kind: string;
  failed: number;
  total: number;
  firstStatus?: number;
}

async function deleteAll(
  ids: readonly string[],
  del: (id: string) => Promise<{ ok: boolean; status: number } | unknown>,
  kind: string,
): Promise<CleanupOutcome> {
  let failed = 0;
  let firstStatus: number | undefined;
  let firstError: string | undefined;
  for (let i = 0; i < ids.length; i += CLEANUP_CONCURRENCY) {
    const batch = ids.slice(i, i + CLEANUP_CONCURRENCY);
    await Promise.all(
      batch.map(async (id) => {
        try {
          let answer = await del(id);
          for (
            let tried = 1;
            tried < CONTENTION_TRIES && contended(answer);
            tried += 1
          ) {
            await new Promise((r) =>
              setTimeout(r, CONTENTION_PAUSE_MS * tried),
            );
            answer = await del(id);
          }
          const res = answer as Partial<ApiResponse<unknown>> | undefined;
          // A 404 is the goal state of a deletion: tests remove their own fixtures mid-run.
          if (res && res.ok === false && res.status !== 404) {
            failed += 1;
            firstStatus ??= res.status;
            firstError ??= res.error?.error.message;
          }
        } catch (err) {
          failed += 1;
          console.warn(
            `${kind} cleanup threw for ${id}:`,
            err instanceof Error ? err.message : err,
          );
        }
      }),
    );
  }
  if (failed > 0) {
    console.warn(
      `${kind} cleanup failed for ${String(failed)}/${String(ids.length)} id(s)` +
        (firstStatus === undefined
          ? ""
          : ` (first status ${String(firstStatus)}: ${firstError ?? "no message"})`) +
        ". Fixtures are still on the target.",
    );
  }
  return { kind, failed, total: ids.length, firstStatus };
}

// Through the credential that created each: both doors answer 404 to another, which `deleteAll` reads as already gone, so a delete through the wrong one reports clean and the resource stays.
async function deleteAllByOwner(
  tracked: readonly TrackedResource[],
  fallback: MarfaClient,
  del: (
    client: MarfaClient,
    id: string,
  ) => Promise<{ ok: boolean; status: number } | unknown>,
  kind: string,
): Promise<CleanupOutcome> {
  const owner = new Map<string, MarfaClient>(
    tracked.map((t) => [t.id, (t.createdBy ?? fallback) as MarfaClient]),
  );
  return deleteAll(
    [...owner.keys()],
    (id) => del(owner.get(id) ?? fallback, id),
    kind,
  );
}

/** Dependents first: `DELETE /types/{id}` answers 409 while another type declares this one as parent or in `type_constraints`. A cycle gets one attempt, so teardown reports instead of hanging. */
export function typeDeletionLevels(
  tracked: readonly TrackedResource[],
): TrackedResource[][] {
  const remaining = new Map(tracked.map((t) => [t.id, t]));
  const levels: TrackedResource[][] = [];
  while (remaining.size > 0) {
    const held = new Set<string>();
    for (const type of remaining.values()) {
      if (type.parent) held.add(type.parent);
      for (const target of type.constrainedTo ?? []) {
        if (target !== type.id) held.add(target);
      }
    }
    const level = [...remaining.values()].filter((type) => !held.has(type.id));
    if (level.length === 0) {
      levels.push([...remaining.values()]);
      break;
    }
    levels.push(level);
    for (const type of level) remaining.delete(type.id);
  }
  return levels;
}

function mergeOutcomes(
  kind: string,
  parts: readonly CleanupOutcome[],
): CleanupOutcome {
  let failed = 0;
  let total = 0;
  let firstStatus: number | undefined;
  for (const part of parts) {
    failed += part.failed;
    total += part.total;
    firstStatus ??= part.firstStatus;
  }
  return { kind, failed, total, firstStatus };
}

/**
 * Phase order is load-bearing: edges first, so `parent-of` cascades do not race the deletion of children; items soft-deleted then purged; keys last, as one is the file's own; types non-forced, so a leak fails loudly.
 * Every phase runs before anything throws, and then it throws.
 */
export async function cleanup(ctx: TestContext): Promise<void> {
  if (!ctx) return;
  const scoped = ctx.client as MarfaClient;
  const provisioner = (ctx.provisioningClient ??
    getClientFromEnv().client) as MarfaClient;
  const outcomes: CleanupOutcome[] = [];
  outcomes.push(
    await deleteAll(ctx.trackedEdges, (id) => scoped.deleteEdge(id), "Edge"),
  );
  // The first reportable refusal wins: a refused soft delete leaves a live item and the purge then answers 404, which must not shadow it.
  outcomes.push(
    await deleteAll(
      ctx.trackedItems,
      async (id) => {
        const removed = await scoped.deleteItem(id);
        const purged = await scoped.purgeItem(id);
        const removeReported = !removed.ok && removed.status !== 404;
        return removeReported ? removed : purged;
      },
      "Item",
    ),
  );
  outcomes.push(
    await deleteAll(
      ctx.trackedFolders,
      async (id) => {
        const revoked = await scoped.revokeFolder(id);
        return revoked.status === 400 ? { ok: true, status: 200 } : revoked;
      },
      "Folder",
    ),
  );
  outcomes.push(
    await deleteAll(ctx.trackedViews, (id) => scoped.deleteView(id), "View"),
  );
  outcomes.push(
    await deleteAllByOwner(
      ctx.trackedWebhooks,
      scoped,
      (c, id) => c.deleteWebhook(id),
      "Webhook",
    ),
  );
  outcomes.push(await removeTrackedConnectors(ctx));
  outcomes.push(
    await deleteAll(
      ctx.trackedEdgeTypes,
      (id) => scoped.deleteEdgeType(id),
      "Edge-type",
    ),
  );
  const typeLevels: CleanupOutcome[] = [];
  for (const level of typeDeletionLevels(ctx.trackedTypes)) {
    typeLevels.push(
      await deleteAllByOwner(
        level,
        scoped,
        (c, id) => c.deleteType(id),
        "Type",
      ),
    );
  }
  outcomes.push(mergeOutcomes("Type", typeLevels));
  // Before the keys go: a registration stands after its key is revoked, and removing another key's needs connectors.manage.
  outcomes.push(await removeTrackedRegistrations(ctx));
  outcomes.push(
    await deleteAll(ctx.trackedKeys, (id) => provisioner.revokeKey(id), "Key"),
  );

  const failures = outcomes.filter((o) => o.failed > 0);
  if (failures.length > 0) {
    throw new Error(
      "Cleanup left fixtures on the target: " +
        failures
          .map((f) => `${f.kind} ${String(f.failed)}/${String(f.total)}`)
          .join("; "),
    );
  }
}

async function removeTrackedConnectors(
  ctx: TestContext,
): Promise<CleanupOutcome> {
  const kind = "Plugin connector";
  const held = ctx.trackedConnectors ?? [];
  if (held.length === 0) return { kind, failed: 0, total: 0 };
  const owner = getOwnerClient();
  const plugins = await deleteAll(
    held.map((one) => one.plugin),
    (name) => owner.removePlugin(name),
    kind,
  );
  const hosts = await deleteAll(
    held.map((one) => one.host),
    (id) => owner.removeConnectorHost(id),
    "Connector host",
  );
  return {
    kind,
    failed: plugins.failed + hosts.failed,
    total: plugins.total + hosts.total,
    firstStatus: plugins.firstStatus ?? hosts.firstStatus,
  };
}

export async function removeTrackedRegistrations(
  ctx: TestContext,
): Promise<CleanupOutcome> {
  const kind = "Connector";
  if (ctx.trackedKeys.length === 0 || !process.env.MARFA_MANAGEMENT_KEY) {
    return { kind, failed: 0, total: 0 };
  }
  const management = getManagementClient();
  const listed = await management.listConnectors();
  if (listed.status === 404) return { kind, failed: 0, total: 0 };
  if (!listed.ok) {
    console.warn(
      `${kind} cleanup could not list registrations (status ${String(listed.status)}).`,
    );
    return { kind, failed: 1, total: 1, firstStatus: listed.status };
  }
  const mine = listed.data.data
    .filter((row) => ctx.trackedKeys.includes(row.key_id))
    .map((row) => row.id);
  return deleteAll(mine, (id) => management.deleteConnector(id), kind);
}

export function getManagementClient(): MarfaClient {
  const key = process.env.MARFA_MANAGEMENT_KEY;
  if (!key)
    throw new Error(
      "MARFA_MANAGEMENT_KEY is required; boot the fixture server first",
    );
  return new MarfaClient({ baseUrl: requireApiUrl(), apiKey: key });
}

export function getOwnerClient(): MarfaClient {
  const socket = process.env.MARFA_CONTROL_SOCKET;
  if (!socket) {
    throw new Error(
      "MARFA_CONTROL_SOCKET is required for owner fixtures; boot the fixture server first",
    );
  }
  return new MarfaClient({ baseUrl: requireApiUrl(), controlSocket: socket });
}

export function getClientFromEnv(): {
  client: MarfaClient;
  apiUrl: string;
  apiKey: string;
  perfScale: "small" | "medium" | "large";
} {
  const apiUrl = requireApiUrl();
  const apiKey = requireApiKey();
  const perfScale = (process.env.MARFA_PERF_SCALE ?? "small") as
    "small" | "medium" | "large";

  const client = new MarfaClient({ baseUrl: apiUrl, apiKey });

  return { client, apiUrl, apiKey, perfScale };
}
