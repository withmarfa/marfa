import { randomUUID } from "node:crypto";
import type { MarfaClient } from "../../client/api.js";
import type { TestContext } from "../../client/types.js";
import { trackItem, trackEdge } from "../../utils/setup.js";
import {
  awaitStreamCursor,
  collectUntil,
  MUTATION_EVENT_NAMES,
  withStream,
} from "../../utils/stream.js";
import type {
  EventStream,
  OpenEventStreamOptions,
  SseEvent,
} from "../../utils/sse.js";

// Why these probes read behavior rather than a status code or a spec: the server drops query keys it does not declare and answers 200, so a status probe reports `present` for a parameter that does nothing, and the red that follows describes a feature gap as a regression. Do not simplify these into status checks.
// `/openapi.json` fails differently: it is generated from route shapes, so it says nothing of behavior (`state` carries no enum, and `updated_after` is declared whether or not the handler narrows by it).
// Every probe carries a control that proves it discriminates; a probe whose control fails throws, so an `absent` only ever means the probe ran and answered absent.

export type RuleKey =
  | "idempotencyKeys"
  | "updatedAfter"
  | "edgeUpdatedAfter"
  | "itemPurgedEvent"
  | "edgeVersion"
  | "edgeEventsUnderFilter"
  | "announcedCursor"
  | "stateAny"
  | "serverSideMerge";

export const RULE_KEYS: RuleKey[] = [
  "idempotencyKeys",
  "updatedAfter",
  "edgeUpdatedAfter",
  "itemPurgedEvent",
  "edgeVersion",
  "edgeEventsUnderFilter",
  "announcedCursor",
  "stateAny",
  "serverSideMerge",
];

export interface RuleFinding {
  present: boolean;
  evidence: string;
}

export type SyncCapabilities = Record<RuleKey, RuleFinding>;

// Thrown, never returned: a probe that degraded to `absent` would report a rule missing that it never managed to look for.
export class IndeterminateProbe extends Error {
  constructor(rule: RuleKey, detail: string) {
    super(
      `capability probe for "${rule}" could not tell present from absent: ${detail}. ` +
        `This is a broken probe, not an absent feature; the run goes red until the probe is fixed.`,
    );
    this.name = "IndeterminateProbe";
  }
}

const STREAM_PROBE_BUDGET_MS = 30_000;

// These probes run before `probeAnnouncedCursor` says whether the server sends the cursor frame, so a stream that opens without one is reported as an indeterminate probe rather than left waiting.
async function probeStreamAtCursor<T>(
  rule: RuleKey,
  apiUrl: string,
  apiKey: string,
  options: OpenEventStreamOptions,
  body: (stream: EventStream, signal: AbortSignal) => Promise<T>,
): Promise<T> {
  const signal = AbortSignal.timeout(STREAM_PROBE_BUDGET_MS);
  return withStream(apiUrl, apiKey, options, async (stream) => {
    if (stream.response.status !== 200) {
      throw new IndeterminateProbe(
        rule,
        `the subscription answered ${stream.response.status} rather than opening`,
      );
    }
    try {
      await awaitStreamCursor(stream, signal);
    } catch (err) {
      throw new IndeterminateProbe(
        rule,
        `the subscription sent no usable stream_cursor to write after (${err instanceof Error ? err.message : String(err)})`,
      );
    }
    return body(stream, signal);
  });
}

const IMPOSSIBLE_FUTURE = "2099-01-01T00:00:00.000Z";
const NONSENSE_KEY = "zzz_not_a_parameter";

let cached: Promise<SyncCapabilities> | undefined;

// Cached because the probes write: three create items, and repeating that per file would multiply a dozen requests by the number of files. The items belong to the file that probed first.
export function detectSyncCapabilities(args: {
  client: MarfaClient;
  ctx: TestContext;
  apiUrl: string;
  apiKey: string;
}): Promise<SyncCapabilities> {
  cached ??= runProbes(args);
  return cached;
}

async function runProbes(args: {
  client: MarfaClient;
  ctx: TestContext;
  apiUrl: string;
  apiKey: string;
}): Promise<SyncCapabilities> {
  const findings = {
    idempotencyKeys: await probeIdempotencyKeys(args),
    updatedAfter: await probeUpdatedAfter(args),
    edgeUpdatedAfter: await probeEdgeUpdatedAfter(args),
    edgeVersion: await probeEdgeVersion(args),
    itemPurgedEvent: await probeItemPurgedEvent(args),
    edgeEventsUnderFilter: await probeEdgeEventsUnderFilter(args),
    announcedCursor: await probeAnnouncedCursor(args),
    stateAny: await probeStateAny(args),
    serverSideMerge: await probeServerSideMerge(args),
  } satisfies SyncCapabilities;

  console.log(formatCapabilities(findings));
  return findings;
}

async function keyedCreate(
  client: MarfaClient,
  ctx: TestContext,
  key: string,
  body: string,
): Promise<{
  ok: boolean;
  status: number;
  id?: string;
  errorCode?: string;
  error: unknown;
  replayed: boolean;
}> {
  const res = await client.rawRequest<{
    item: { id: string; properties: Record<string, unknown> };
  }>("/items", {
    method: "POST",
    headers: { "Idempotency-Key": key },
    body: { type: "core.note", source: ctx.source, properties: { body } },
  });
  if (res.ok) trackItem(ctx, res.data.item.id);
  return {
    ok: res.ok,
    status: res.status,
    id: res.ok ? res.data.item.id : undefined,
    errorCode: res.error?.error?.code,
    error: res.error,
    replayed: res.headers.get("Idempotency-Replayed") === "true",
  };
}

// Three answers, not two; do not reduce this to a two-valued reading: a key naming two different requests earns a refusal, and only a server that read the key and stored a digest of the request can produce it, so it is the discriminator.
// 1. Reuse: two different bodies under one key. A refusal or a replay of the first means the key was read; two ids mean absent.
// 2. Replay: two identical creates under a second key, as an offline queue resends. One id means no second write.
// 3. Control, which leg 2 needs: the same content under a third key must give a new item, or the door collapses on content and leg 2 says nothing about the key, and the probe throws.
// `Idempotency-Replayed` is recorded in the evidence, not used to discriminate.
async function probeIdempotencyKeys(args: {
  client: MarfaClient;
  ctx: TestContext;
}): Promise<RuleFinding> {
  const { client, ctx } = args;

  // Leg 1 — the reuse leg. Two different requests, one key.
  const reuseKey = `probe-reuse-${randomUUID()}`;
  const reuseFirst = await keyedCreate(client, ctx, reuseKey, "probe-reuse-a");
  if (!reuseFirst.ok) {
    throw new IndeterminateProbe(
      "idempotencyKeys",
      `the first create failed outright (${reuseFirst.status} ${JSON.stringify(reuseFirst.error)})`,
    );
  }
  const reuseSecond = await keyedCreate(client, ctx, reuseKey, "probe-reuse-b");

  let readsTheKey: string;
  if (reuseSecond.ok) {
    if (reuseSecond.id !== reuseFirst.id) {
      return {
        present: false,
        evidence: `two different creates under one Idempotency-Key returned two ids (${reuseFirst.id}, ${reuseSecond.id}), so the header is being dropped`,
      };
    }
    // The key was read — a keyless door cannot collapse two different
    // bodies — but this answer serves the reuse rather than refusing it. The
    // rule is still present; the deviation belongs in a test's assertion
    // rather than in the probe's verdict.
    readsTheKey = `a second, different request under one key was answered with the first item (${reuseFirst.id}) rather than refused`;
  } else if (reuseSecond.errorCode === "idempotency_key_reused") {
    readsTheKey = `a second, different request under one key was refused ${reuseSecond.status} idempotency_key_reused`;
  } else {
    throw new IndeterminateProbe(
      "idempotencyKeys",
      `a second, different request under one key was refused ${reuseSecond.status} ${JSON.stringify(reuseSecond.error)}, which is neither the documented \`idempotency_key_reused\` nor an outcome a server ignoring the header can produce`,
    );
  }

  // Leg 2 — the replay leg. The same request twice, as a queue resends it.
  const replayKey = `probe-replay-${randomUUID()}`;
  const replayBody = `probe-replay-${randomUUID()}`;
  const replayFirst = await keyedCreate(client, ctx, replayKey, replayBody);
  if (!replayFirst.ok) {
    throw new IndeterminateProbe(
      "idempotencyKeys",
      `the first of two identical creates failed outright (${replayFirst.status} ${JSON.stringify(replayFirst.error)})`,
    );
  }
  const replaySecond = await keyedCreate(client, ctx, replayKey, replayBody);
  if (!replaySecond.ok) {
    throw new IndeterminateProbe(
      "idempotencyKeys",
      `a byte-identical repeat under the key it was minted for was refused (${replaySecond.status} ${JSON.stringify(replaySecond.error)}); ${readsTheKey}, so the key is read, but a repeat this server cannot answer is a rule this probe cannot characterize`,
    );
  }
  if (replaySecond.id !== replayFirst.id) {
    throw new IndeterminateProbe(
      "idempotencyKeys",
      `${readsTheKey}, yet two identical creates under one key returned two ids (${replayFirst.id}, ${replaySecond.id}) — the header is read on one path and dropped on another`,
    );
  }

  // Leg 3 — the control for leg 2. Same content, fresh key, must be a new item.
  const controlKey = `probe-control-${randomUUID()}`;
  const control = await keyedCreate(client, ctx, controlKey, replayBody);
  if (!control.ok) {
    throw new IndeterminateProbe(
      "idempotencyKeys",
      `the control create under a fresh key failed outright (${control.status} ${JSON.stringify(control.error)})`,
    );
  }
  if (control.id === replayFirst.id) {
    throw new IndeterminateProbe(
      "idempotencyKeys",
      `the same content under a different key returned the same item (${control.id}), so this door collapses writes on their content and the repeated id in the replay leg says nothing about the key`,
    );
  }

  return {
    present: true,
    evidence:
      `${readsTheKey}; an identical repeat returned the first id (${replayFirst.id}) ` +
      `${replaySecond.replayed ? "and carried Idempotency-Replayed" : "without an Idempotency-Replayed header"}, ` +
      `while the same content under a fresh key wrote a new item (${control.id})`,
  };
}

async function probeUpdatedAfter(args: {
  client: MarfaClient;
  ctx: TestContext;
}): Promise<RuleFinding> {
  const { client, ctx } = args;
  const seed = await client.createItem({
    type: "core.note",
    source: ctx.source,
    properties: { body: "probe-updated-after" },
  });
  if (!seed.ok) {
    throw new IndeterminateProbe(
      "updatedAfter",
      `could not seed an item to filter (${seed.status})`,
    );
  }
  trackItem(ctx, seed.data.item.id);

  const scope = `source=${encodeURIComponent(ctx.source)}&limit=50`;
  const bare = await countRows(client, `/items?${scope}`);
  const control = await countRows(
    client,
    `/items?${scope}&${NONSENSE_KEY}=${IMPOSSIBLE_FUTURE}`,
  );
  const probe = await countRows(
    client,
    `/items?${scope}&updated_after=${IMPOSSIBLE_FUTURE}`,
  );

  // `<= 0` rather than `=== 0`: a count of -1 means the page could not be read at all, which read as an item count would report "the filter changed nothing" against every server, a false negative.
  if (bare.rows <= 0) {
    throw new IndeterminateProbe(
      "updatedAfter",
      `the unfiltered read returned ${bare.rows} items (status ${bare.status}) even after seeding one, so a filter that removes them cannot be told from one that does nothing`,
    );
  }

  // This server refuses unknown keys, so a status separates the two cases on
  // its own, which is a better probe than an item count.
  if (control.status === 400) {
    if (probe.status === 400) {
      return {
        present: false,
        evidence: `the server refuses unknown query keys (control key -> 400) and refuses updated_after too (-> 400)`,
      };
    }
    if (probe.status === 200) {
      return {
        present: true,
        evidence: `the server refuses unknown query keys (control key -> 400) and accepts updated_after (-> 200)`,
      };
    }
    throw new IndeterminateProbe(
      "updatedAfter",
      `the control key was refused with 400 but updated_after answered ${probe.status}, which is neither acceptance nor refusal`,
    );
  }

  if (control.rows !== bare.rows) {
    throw new IndeterminateProbe(
      "updatedAfter",
      `a key the server does not declare changed the item count (${bare.rows} -> ${control.rows}), so an item-count difference proves nothing about updated_after`,
    );
  }
  if (probe.rows < bare.rows) {
    return {
      present: true,
      evidence: `updated_after=${IMPOSSIBLE_FUTURE} narrowed the listing from ${bare.rows} items to ${probe.rows}, while a nonsense key left it at ${control.rows}`,
    };
  }
  return {
    present: false,
    evidence: `updated_after=${IMPOSSIBLE_FUTURE} returned the same ${probe.rows} items as no filter, and so did the nonsense control key — the parameter is being dropped`,
  };
}

async function countRows(
  client: MarfaClient,
  path: string,
): Promise<{ rows: number; status: number }> {
  const response = await client.rawRequest<{ data?: unknown[] }>(path);
  if (!response.ok) return { rows: -1, status: response.status };
  return { rows: response.data.data?.length ?? -1, status: response.status };
}

// Asked separately because the answer can differ: a catch-up that reads items incrementally and edges not at all leaves a reconnecting client with a stale set of edges.
// The bound is impossible, so `present` means an empty listing: `/edges` takes no `source` filter, so a "fewer than before" comparison would read other files' churn.
async function probeEdgeUpdatedAfter(args: {
  client: MarfaClient;
  ctx: TestContext;
}): Promise<RuleFinding> {
  const { client, ctx } = args;
  const [source, target] = await Promise.all([
    client.createItem({
      type: "core.note",
      source: ctx.source,
      properties: { body: "probe-edge-updated-after-src" },
    }),
    client.createItem({
      type: "core.note",
      source: ctx.source,
      properties: { body: "probe-edge-updated-after-tgt" },
    }),
  ]);
  if (!source.ok || !target.ok) {
    throw new IndeterminateProbe(
      "edgeUpdatedAfter",
      `could not create the two items an edge needs (${source.status}, ${target.status})`,
    );
  }
  trackItem(ctx, source.data.item.id);
  trackItem(ctx, target.data.item.id);
  const seed = await client.createEdge({
    from_id: source.data.item.id,
    to_id: target.data.item.id,
    edge_type: "about",
  });
  if (!seed.ok) {
    throw new IndeterminateProbe(
      "edgeUpdatedAfter",
      `could not seed an edge to filter (${seed.status} ${JSON.stringify(seed.error)})`,
    );
  }
  trackEdge(ctx, seed.data.edge.id);

  const bare = await countEdges(client, "/edges?limit=50");
  const control = await countEdges(
    client,
    `/edges?limit=50&${NONSENSE_KEY}=${IMPOSSIBLE_FUTURE}`,
  );
  const probe = await countEdges(
    client,
    `/edges?limit=50&updated_after=${IMPOSSIBLE_FUTURE}`,
  );

  if (bare.rows <= 0) {
    throw new IndeterminateProbe(
      "edgeUpdatedAfter",
      `the unfiltered edge listing returned ${bare.rows} items (status ${bare.status}) even after seeding one, so a filter that removes them cannot be told from one that does nothing`,
    );
  }
  if (control.status === 400) {
    if (probe.status === 400) {
      return {
        present: false,
        evidence: `the server refuses unknown query keys on /edges (control key -> 400) and refuses updated_after too (-> 400)`,
      };
    }
    if (probe.status === 200) {
      return {
        present: true,
        evidence: `the server refuses unknown query keys on /edges (control key -> 400) and accepts updated_after (-> 200)`,
      };
    }
    throw new IndeterminateProbe(
      "edgeUpdatedAfter",
      `the control key was refused with 400 but updated_after answered ${probe.status}, which is neither acceptance nor refusal`,
    );
  }
  if (control.rows <= 0) {
    throw new IndeterminateProbe(
      "edgeUpdatedAfter",
      `a key the server does not declare emptied the edge listing (${bare.rows} -> ${control.rows}), so an empty result proves nothing about updated_after`,
    );
  }
  if (probe.rows === 0) {
    return {
      present: true,
      evidence: `updated_after=${IMPOSSIBLE_FUTURE} emptied the edge listing (${bare.rows} items without it, ${control.rows} with a nonsense key)`,
    };
  }
  return {
    present: false,
    evidence: `updated_after=${IMPOSSIBLE_FUTURE} still returned ${probe.rows} edges, and so did the nonsense control key (${control.rows}) — the parameter is being dropped, so a reconnecting client's graph is never caught up`,
  };
}

// `GET /edges` pages under `data`, like `GET /items`; the wrong key returns `undefined`, which looks like an empty page and reports `absent` against a server that implements the parameter.
async function countEdges(
  client: MarfaClient,
  path: string,
): Promise<{ rows: number; status: number }> {
  const response = await client.rawRequest<{ data?: unknown[] }>(path);
  if (!response.ok) return { rows: -1, status: response.status };
  return { rows: response.data.data?.length ?? -1, status: response.status };
}

// The half that discriminates is `keep_both_copies`, not the merge: different fields already merge on every server. `conflict=auto` is dropped by a server without the rule, so it answers 409, which is the `absent` reading.
// The control is the same request without the parameter; it must be refused, or the collision was not one.
async function probeServerSideMerge(args: {
  client: MarfaClient;
  ctx: TestContext;
}): Promise<RuleFinding> {
  const { client, ctx } = args;
  const seed = await client.createItem({
    type: "core.note",
    source: ctx.source,
    properties: { title: "probe-merge", body: "probe-merge-base" },
  });
  if (!seed.ok) {
    throw new IndeterminateProbe(
      "serverSideMerge",
      `could not seed the item to conflict on (${seed.status})`,
    );
  }
  const id = seed.data.item.id;
  trackItem(ctx, id);
  const base = seed.data.item.version;

  const winner = await client.updateItem(id, {
    properties: { body: "probe-merge-winner" },
    version: base,
  });
  if (!winner.ok) {
    throw new IndeterminateProbe(
      "serverSideMerge",
      `the first writer's update failed (${winner.status}), so there is no collision to resolve`,
    );
  }

  // The control, sent first: the same stale write with no parameter has to be
  // refused, or `body` is not a colliding field on this server and the probe
  // below would report `present` for the wrong reason.
  const bare = await client.updateItem(id, {
    properties: { body: "probe-merge-loser" },
    version: base,
  });
  if (bare.status !== 409) {
    throw new IndeterminateProbe(
      "serverSideMerge",
      `a stale update against a keep-both field answered ${bare.status} rather than 409, so this server has no collision for the rule to resolve`,
    );
  }

  const auto = await client.rawRequest<{ item?: { id?: string } }>(
    `/items/${id}?conflict=auto`,
    {
      method: "PATCH",
      body: { properties: { body: "probe-merge-loser" }, version: base },
    },
  );
  if (auto.status === 409) {
    return {
      present: false,
      evidence: `a stale update sent with conflict=auto was refused 409 exactly as the same request without it, so the parameter is being dropped and the client still owns the resolution`,
    };
  }
  if (auto.ok) {
    // The sibling the rule creates outlives the run, and only on servers that implement the rule, so it is tracked by source whether or not the envelope names it.
    await trackSourceScopedItems(args);
    return {
      present: true,
      evidence: `a stale update sent with conflict=auto was applied (200) where the same request without it was refused 409`,
    };
  }
  throw new IndeterminateProbe(
    "serverSideMerge",
    `conflict=auto answered ${auto.status} (${JSON.stringify(auto.error)}), which is neither the 409 of a server without the rule nor the success of one with it`,
  );
}

// The one rule here a status settles: `state` is a declared parameter with a closed set of values, so `state=bogus` is refused with 400 and that refusal is the discriminator. Do not read the exception as permission to status-probe the rest.
async function probeStateAny(args: {
  client: MarfaClient;
}): Promise<RuleFinding> {
  const { client } = args;
  const control = await client.rawRequest<unknown>(
    "/items?limit=1&state=zzz_not_a_state",
  );
  if (control.status !== 400) {
    throw new IndeterminateProbe(
      "stateAny",
      `a meaningless lifecycle state answered ${control.status} rather than 400, so a refusal cannot be read as "this value is unsupported"`,
    );
  }
  const probe = await client.rawRequest<unknown>("/items?limit=1&state=any");
  if (probe.ok) {
    return {
      present: true,
      evidence: `state=any is accepted while a meaningless state is refused with 400`,
    };
  }
  if (probe.status === 400) {
    return {
      present: false,
      evidence: `state=any is refused with 400, exactly as a meaningless state is: ${JSON.stringify(probe.error)}`,
    };
  }
  throw new IndeterminateProbe(
    "stateAny",
    `state=any answered ${probe.status}, which is neither acceptance nor the refusal a meaningless value gets`,
  );
}

// The control is that the response parsed as an edge at all: a create answered with something carrying no `id` would report "no version" for the wrong reason.
async function probeEdgeVersion(args: {
  client: MarfaClient;
  ctx: TestContext;
}): Promise<RuleFinding> {
  const { client, ctx } = args;
  const [source, target] = await Promise.all([
    client.createItem({
      type: "core.note",
      source: ctx.source,
      properties: { body: "probe-edge-src" },
    }),
    client.createItem({
      type: "core.note",
      source: ctx.source,
      properties: { body: "probe-edge-tgt" },
    }),
  ]);
  if (!source.ok || !target.ok) {
    throw new IndeterminateProbe(
      "edgeVersion",
      `could not create the two items an edge needs (${source.status}, ${target.status})`,
    );
  }
  trackItem(ctx, source.data.item.id);
  trackItem(ctx, target.data.item.id);

  const edge = await client.createEdge({
    from_id: source.data.item.id,
    to_id: target.data.item.id,
    edge_type: "about",
  });
  if (!edge.ok) {
    throw new IndeterminateProbe(
      "edgeVersion",
      `the edge create failed (${edge.status} ${JSON.stringify(edge.error)})`,
    );
  }
  trackEdge(ctx, edge.data.edge.id);

  const payload = edge.data.edge as unknown as Record<string, unknown>;
  if (typeof payload.id !== "string") {
    throw new IndeterminateProbe(
      "edgeVersion",
      `the create answered 200 with no edge id, so the payload was not an edge`,
    );
  }
  if (typeof payload.version === "number") {
    return {
      present: true,
      evidence: `a created edge carries version ${payload.version}`,
    };
  }
  return {
    present: false,
    evidence: `a created edge carries no version field (keys: ${Object.keys(payload).join(", ")})`,
  };
}

// The control is the soft delete on the same stream: `item.trashed` arriving and `item.purged` not is a finding; neither arriving means the subscription was not working, not an absent rule.
async function probeItemPurgedEvent(args: {
  client: MarfaClient;
  ctx: TestContext;
  apiUrl: string;
  apiKey: string;
}): Promise<RuleFinding> {
  const { client, ctx, apiUrl, apiKey } = args;
  return probeStreamAtCursor(
    "itemPurgedEvent",
    apiUrl,
    apiKey,
    {},
    async (stream, signal) => {
      const created = await client.createItem({
        type: "core.note",
        source: ctx.source,
        properties: { body: "probe-purge" },
      });
      if (!created.ok) {
        throw new IndeterminateProbe(
          "itemPurgedEvent",
          `could not create the item to purge (${created.status})`,
        );
      }
      const id = created.data.item.id;
      // Tracked in case anything below throws; the purge removes it, and
      // teardown tolerates an item that is already gone.
      trackItem(ctx, id);

      const deleted = await client.deleteItem(id);
      const purged = await client.purgeItem(id);
      if (!deleted.ok || !purged.ok) {
        throw new IndeterminateProbe(
          "itemPurgedEvent",
          `delete/purge did not succeed (${deleted.status}/${purged.status}), so the stream had nothing to announce`,
        );
      }

      const saw = (events: SseEvent[], name: string) =>
        events.some(
          (e) =>
            e.event === name &&
            (e.data as { item?: { id?: string } })?.item?.id === id,
        );

      // Waits for a sentinel item written after the purge rather than a quiet window: items reach a subscriber in publish order, so once it arrives an `item.purged` that was coming has come, and it doubles as the control the window could not provide.
      const sentinel = await client.createItem({
        type: "core.note",
        source: ctx.source,
        properties: { body: "probe-purge-sentinel" },
      });
      if (!sentinel.ok) {
        throw new IndeterminateProbe(
          "itemPurgedEvent",
          `could not write the sentinel this probe waits for (${sentinel.status})`,
        );
      }
      trackItem(ctx, sentinel.data.item.id);
      const { events: settled } = await collectUntil(
        stream,
        (evts) =>
          evts.some(
            (e) =>
              (e.data as { item?: { id?: string } })?.item?.id ===
              sentinel.data.item.id,
          ),
        `the sentinel written after purging ${id} to reach the stream`,
        signal,
      );

      if (!saw(settled, "item.trashed")) {
        throw new IndeterminateProbe(
          "itemPurgedEvent",
          `the stream never delivered item.trashed for ${id} either, so it was not carrying this dataset's events`,
        );
      }
      if (saw(settled, "item.purged")) {
        return {
          present: true,
          evidence: `purging ${id} delivered item.purged on a live subscription`,
        };
      }
      return {
        present: false,
        evidence: `purging ${id} delivered item.trashed but no item.purged, so a client offline across the purge is never told the item is gone`,
      };
    },
  );
}

// The control is an item event for the same write on the same filtered stream: a filter that admits the notes but drops the edge is the finding; a stream carrying neither is a broken subscription.
async function probeEdgeEventsUnderFilter(args: {
  client: MarfaClient;
  ctx: TestContext;
  apiUrl: string;
  apiKey: string;
}): Promise<RuleFinding> {
  const { client, ctx, apiUrl, apiKey } = args;
  return probeStreamAtCursor(
    "edgeEventsUnderFilter",
    apiUrl,
    apiKey,
    { query: [["type", "core.note"]] },
    async (stream, signal) => {
      const source = await client.createItem({
        type: "core.note",
        source: ctx.source,
        properties: { body: "probe-filter-src" },
      });
      const target = await client.createItem({
        type: "core.note",
        source: ctx.source,
        properties: { body: "probe-filter-tgt" },
      });
      if (!source.ok || !target.ok) {
        throw new IndeterminateProbe(
          "edgeEventsUnderFilter",
          `could not create the two notes (${source.status}, ${target.status})`,
        );
      }
      trackItem(ctx, source.data.item.id);
      trackItem(ctx, target.data.item.id);
      const edge = await client.createEdge({
        from_id: source.data.item.id,
        to_id: target.data.item.id,
        edge_type: "about",
      });
      if (!edge.ok) {
        throw new IndeterminateProbe(
          "edgeEventsUnderFilter",
          `the edge create failed (${edge.status})`,
        );
      }
      trackEdge(ctx, edge.data.edge.id);
      const edgeId = edge.data.edge.id;

      // A sentinel note written after the edge: both kinds arrive in id order, and a note passes the filter on a server that withholds edges, so the probe reports `absent` rather than hanging on a sentinel edge.
      const sentinel = await client.createItem({
        type: "core.note",
        source: ctx.source,
        properties: { body: "probe-filter-sentinel" },
      });
      if (!sentinel.ok) {
        throw new IndeterminateProbe(
          "edgeEventsUnderFilter",
          `the sentinel note create failed (${sentinel.status})`,
        );
      }
      trackItem(ctx, sentinel.data.item.id);
      const { events: settled } = await collectUntil(
        stream,
        (evts) =>
          evts.some(
            (e) =>
              (e.data as { item?: { id?: string } })?.item?.id ===
              sentinel.data.item.id,
          ),
        `item.created for the sentinel note ${sentinel.data.item.id} on a type-filtered stream`,
        signal,
      );

      const sawEdge = settled.some(
        (e) => (e.data as { edge?: { id?: string } })?.edge?.id === edgeId,
      );
      if (sawEdge) {
        return {
          present: true,
          evidence: `a stream filtered to type=core.note delivered edge.created for ${edgeId}`,
        };
      }
      // Absent, or delivered out of order: a server that sends the edge's
      // frame after the sentinel written behind it reads the same way
      // here, and `sync/resume.test.ts` is what tells the two apart.
      return {
        present: false,
        evidence: `a stream filtered to type=core.note delivered the notes' item events but not edge.created for ${edgeId} ahead of the sentinel written after it, so either edges are withheld under a filter and a filtered client's graph goes stale, or edge frames are delivered out of id order, which sync/resume.test.ts holds separately`,
      };
    },
  );
}

// Mutation events are excluded by name: other files write to the same server, and one of their writes on an unfiltered stream would otherwise read as an announcement.
// `absent` fails every test that requires the rule, so it may not rest on a quiet window: headers cannot tell "no announcement" from "not yet". The probe writes a marker and waits for its own event, since an announcement can only precede the first event the stream delivers; the marker doubles as a control.
async function probeAnnouncedCursor(args: {
  client: MarfaClient;
  ctx: TestContext;
  apiUrl: string;
  apiKey: string;
}): Promise<RuleFinding> {
  const { client, ctx, apiUrl, apiKey } = args;
  return withStream(apiUrl, apiKey, {}, async (stream) => {
    if (stream.response.status !== 200) {
      throw new IndeterminateProbe(
        "announcedCursor",
        `the subscription answered ${stream.response.status} rather than opening`,
      );
    }
    // Let the subscription settle, or the marker is published to nobody and
    // the wait below burns the hook budget instead of answering.
    await new Promise((r) => setTimeout(r, 250));
    const marker = await client.createItem({
      type: "core.note",
      source: ctx.source,
      properties: { body: "probe-announced-cursor" },
    });
    if (!marker.ok) {
      throw new IndeterminateProbe(
        "announcedCursor",
        `could not write the marker this probe waits for (${marker.status})`,
      );
    }
    const markerId = marker.data.item.id;
    trackItem(ctx, markerId);

    const { events } = await collectUntil(
      stream,
      (evts) =>
        evts.some(
          (e) => (e.data as { item?: { id?: string } })?.item?.id === markerId,
        ),
      `the marker ${markerId} to reach the stream, after which an announcement either arrived or was never sent`,
    );
    const announcement = events.find(
      (e) =>
        !MUTATION_EVENT_NAMES.has(e.event) && e.event !== "catchup_too_old",
    );
    if (announcement) {
      return {
        present: true,
        evidence: `a fresh connection sent "${announcement.event}" ahead of the first mutation it delivered: ${JSON.stringify(announcement.data).slice(0, 160)}`,
      };
    }
    return {
      present: false,
      evidence: `a fresh connection delivered a write made after it opened with no typed frame ahead of it, so a client cannot learn the cursor its subsequent read is relative to`,
    };
  });
}

// A write whose side effect is another item leaves no id to record, so the credential's `source` is the handle. A refused listing is a failure, not an empty answer, and the cursor is followed to the end for the same reason.
export async function trackSourceScopedItems(args: {
  client: MarfaClient;
  ctx: TestContext;
}): Promise<void> {
  const { client, ctx } = args;
  let cursor: string | undefined;
  for (let page = 0; page < 100; page++) {
    const query = new URLSearchParams({ source: ctx.source, limit: "200" });
    if (cursor !== undefined) query.set("cursor", cursor);
    const listing = await client.rawRequest<{
      data?: Array<{ id: string }>;
      next_cursor?: string | null;
    }>(`/items?${query.toString()}`);
    if (!listing.ok) {
      throw new Error(
        `listing the items written under ${ctx.source} answered ${String(listing.status)}: ${JSON.stringify(listing.error)}`,
      );
    }
    for (const item of listing.data.data ?? []) trackItem(ctx, item.id);
    if (!listing.data.next_cursor) return;
    cursor = listing.data.next_cursor;
  }
  throw new Error(`listing the items written under ${ctx.source} did not end`);
}

export function formatCapabilities(caps: SyncCapabilities): string {
  const lines = RULE_KEYS.map((key) => {
    const { present, evidence } = caps[key];
    return `  ${present ? "present" : "absent "}  ${key.padEnd(22)}  ${evidence}`;
  });
  return `sync contract capabilities:\n${lines.join("\n")}`;
}

// The referee has one target, so an absent rule is a regression rather than an optional capability.
export function requireRule(caps: SyncCapabilities, key: RuleKey): void {
  const finding = caps[key];
  if (finding.present) return;
  throw new Error(
    `the server does not implement "${key}": ${finding.evidence}`,
  );
}
