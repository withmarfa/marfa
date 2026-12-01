import { randomUUID } from "node:crypto";
import { MarfaClient } from "../client/api.js";
import type { TestContext, TrackedResource } from "../client/types.js";

/**
 * The target is required and has no default. An unset value stops the run
 * rather than reaching for a server nobody chose.
 */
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

/**
 * The ordinary provisioning key issued through the private local connection
 * after the real owner claim. It mints per-file keys within its own reach.
 */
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

/**
 * Mint a key, retrying a dropped connection or a gateway failure. Every file
 * mints a key before it can do anything, so one lost response here takes
 * down every test in the file and reports as a hook error. A rejected payload
 * is deterministic and is not retried.
 */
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

/**
 * A per-file token, unique across runs, safe to embed in an identifier the
 * server parses.
 *
 * The leading letter matters: suites put this in a dotted segment of its own,
 * and the type-identifier grammar requires every segment to begin with a
 * letter. A raw UUID slice begins with a digit most of the time.
 */
export function newRunId(): string {
  return `r${randomUUID().slice(0, 11)}`;
}

/**
 * Set up an isolated test context: a per-file key whose server-stamped
 * `source` is unique to this file, and a client bound to it. Every write the
 * client makes carries `ctx.source`, which is what isolates one file's items
 * from every other file's inside the one dataset. The key is tracked so
 * `cleanup` revokes it.
 *
 * The per-file key names no permission maps, so it inherits the provisioning
 * key's dataset reach. Its source identifies this file's writes.
 */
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

/**
 * Mint a second key with its own `source` and return a client bound to it, for
 * racing two writers against one item. The key is tracked for revocation.
 */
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

/**
 * Track an outbound webhook subscription for cleanup, with the credential that
 * registered it. Call it the moment the id is in hand: a subscription left
 * behind keeps attempting delivery. `DELETE /webhooks/{id}` answers 404 to a
 * credential that cannot see the subscription, which teardown reads as already gone, so
 * the registering credential is the one that has to delete it.
 */
export function trackWebhook(
  ctx: TestContext,
  id: string,
  createdBy?: unknown,
): void {
  if (ctx.trackedWebhooks.some((w) => w.id === id)) return;
  ctx.trackedWebhooks.push({ id, createdBy });
}

/**
 * Record every successful type registration made through this client, and
 * every replacement, so `cleanup` removes the types in an order the server
 * accepts. Wrapping the client rather than asking each call site to remember
 * is what makes the rule hold for the next file too.
 */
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

/**
 * Track a registered item type for cleanup, with the credential that
 * registered it and the dependencies it declared. A registered type is permanent
 * and global, so a suite that leaves them behind slowly stops modeling the
 * thing it exists to model.
 */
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

/** Every type a column of `tables` names in its `type_constraints`. */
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

/**
 * Deletes within a phase are independent, so they go out in bounded batches;
 * the cap keeps a large teardown inside the hook timeout without flooding the
 * server. Phase order is the caller's.
 */
const CLEANUP_CONCURRENCY = 8;
/**
 * A delete that waits past the server's write wait answers `503
 * write_contention` (`errors/contention`). On the shared CI server, other
 * files' writes can hold the lock that long, so a 503 is tried again before
 * it counts as a leak.
 */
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
          const res = answer as { ok?: boolean; status?: number } | undefined;
          // A 404 is the goal state of a deletion: tests legitimately remove
          // their own fixtures mid-run. Any other refusal is a leak.
          if (res && res.ok === false && res.status !== 404) {
            failed += 1;
            firstStatus ??= res.status;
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
          : ` (first status ${String(firstStatus)})`) +
        ". Fixtures are still on the target.",
    );
  }
  return { kind, failed, total: ids.length, firstStatus };
}

/**
 * Delete a phase's resources through the credential that created each one,
 * falling back to `fallback` where none was recorded. Both routes this serves
 * answer 404 to a credential that cannot see the resource, and 404 is what
 * `deleteAll` treats as already gone.
 */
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

/**
 * Split tracked types into deletion levels, dependents first.
 *
 * `DELETE /types/{id}` answers 409 while another registered type declares
 * this one as its parent or names it in a column's `type_constraints`.
 * Deletes within a level are concurrent, so each dependent's level must
 * finish before its targets'. A cycle has no deletion order; attempt the
 * remaining items once so teardown reports refusals instead of hanging.
 */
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
 * Teardown has one owner: this function. Files must not keep their own
 * delete loops beside it. Deleting a fixture mid-test as part of the test's
 * own logic is fine; cleanup treats the already-gone fixture as done.
 *
 * Phase order is load-bearing. Edges go first so `parent-of` cascades do not
 * race the deletion of tracked children. Items are soft-deleted then purged,
 * because a soft delete alone leaves the item. Webhooks, edge types and types
 * go through the credential that made them, types dependents first.
 * Keys go last, through the provisioning client, because one of the tracked
 * keys is the file's own. Types are deleted non-forced: a type that still
 * owns items at that point is a genuine leak and fails loudly.
 *
 * Every phase runs before anything throws, and then it throws: a suite that
 * cannot clean up after itself must not report green.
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
  // The first reportable refusal wins: a refused soft delete leaves a live item
  // and the purge behind it answers 404, so reporting only the purge would
  // hide the failure that left something behind. A 404 on the delete is
  // already-gone and must not shadow the purge's answer.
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
        // Already-revoked folders cannot be purged through an item door.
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
  // Before the keys go: a registration stands after its key is revoked
  // (`connectors/revoked-registration-stays`); removing another key's needs connectors.manage.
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

/**
 * Remove the plugins a file installed for its connectors, each of which revokes
 * the key its host minted and removes its registration, and then their hosts.
 * The plugins' types stay until the file's types are deleted.
 */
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

/**
 * Remove every connector registration a tracked key made, through the
 * management client. Called by `cleanup`, and by a file whose fixtures register, so
 * one failed fixture does not hand the next a registration it did not make.
 * Cleanup needs connectors.manage and is skipped without its credential.
 */
export async function removeTrackedRegistrations(
  ctx: TestContext,
): Promise<CleanupOutcome> {
  const kind = "Connector";
  if (ctx.trackedKeys.length === 0 || !process.env.MARFA_MANAGEMENT_KEY) {
    return { kind, failed: 0, total: 0 };
  }
  const management = getManagementClient();
  const listed = await management.listConnectors();
  // A server without the door holds no registration to remove.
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

/**
 * An ordinary key with the explicit management permissions.
 * Required by the fixtures that call it; a missing variable is a failure,
 * not a skip.
 */
export function getManagementClient(): MarfaClient {
  const key = process.env.MARFA_MANAGEMENT_KEY;
  if (!key)
    throw new Error(
      "MARFA_MANAGEMENT_KEY is required; boot the fixture server first",
    );
  return new MarfaClient({ baseUrl: requireApiUrl(), apiKey: key });
}

/** The owner, through the private local listener. */
export function getOwnerClient(): MarfaClient {
  const socket = process.env.MARFA_CONTROL_SOCKET;
  if (!socket) {
    throw new Error(
      "MARFA_CONTROL_SOCKET is required for owner fixtures; boot the fixture server first",
    );
  }
  return new MarfaClient({ baseUrl: requireApiUrl(), controlSocket: socket });
}

/**
 * Get the provisioning client and configuration from the environment.
 */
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
