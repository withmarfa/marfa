import { afterAll, afterEach, beforeAll, describe, expect, it } from "vitest";
import { MarfaClient } from "../../client/api.js";
import type { BulkActionInput, BulkActionJob } from "../../client/types.js";
import { HOLD, queue } from "../../utils/bulk-jobs.js";
import {
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  type FreshServer,
} from "../../utils/fresh-server.js";
import { createHash } from "node:crypto";
import {
  bytesOf,
  clientsFor,
  DISK_ONLY,
  runJob,
} from "../../utils/own-blob-server.js";
import { pollUntil } from "../../utils/wait.js";

// Boots a server of its own: the grace is zero, so a sweep another file asked for between this file's report and its next step would purge or report the blob again. `beforeAll` waits for the sweep's first run, which sets the next one a day away.
let server: FreshServer | undefined;
let operator: MarfaClient;
let working: MarfaClient;

const BOOT_HOOK_MS = FRESH_SERVER_TIMEOUT_MS + 60_000;

beforeAll(async () => {
  const signal = AbortSignal.timeout(BOOT_HOOK_MS);
  server = await bootFreshServer("blob-store-jobs", {
    ...DISK_ONLY,
    MARFA_BLOB_CLEANUP_GRACE_SECONDS: "0",
  });
  ({ operator, working } = clientsFor(server));
  await pollUntil(
    "the sweep's first run on its own clock",
    async () => {
      const jobs = await operator.listHousekeeping();
      const sweep = jobs.data.data.find((job) => job.name === "blob-orphans");
      return sweep !== undefined &&
        sweep.running_since === null &&
        Date.parse(sweep.next_run_at) - Date.now() >
          sweep.interval_seconds * 500
        ? sweep
        : undefined;
    },
    signal,
  );
}, BOOT_HOOK_MS);

afterAll(async () => {
  await server?.stop();
}, FRESH_SERVER_TIMEOUT_MS);

async function upload(words: string): Promise<string> {
  const res = await working.uploadBlob(bytesOf(words, 100), "text/plain");
  expect(res.status, JSON.stringify(res.error)).toBe(201);
  return res.data.hash;
}

async function reported(): Promise<string[]> {
  const res = await operator.listBlobOrphans();
  expect(res.status, JSON.stringify(res.error)).toBe(200);
  return res.data.data.map((row) => row.hash);
}

function matchesNothing(): { tags: string[] } {
  return { tags: [`no-item-carries-this-${crypto.randomUUID()}`] };
}

async function reportedAfterEnd(
  hash: string,
  ended: string,
  signal: AbortSignal,
) {
  expect(await reported(), ended).not.toContain(hash);
  await runJob(operator, "blob-orphans", signal);
  expect(await reported(), ended).toContain(hash);
  expect((await operator.downloadBlob(hash)).status, ended).toBe(200);
  await runJob(operator, "blob-orphans", signal);
  expect((await operator.downloadBlob(hash)).status, ended).toBe(404);
}

describe("a property-update job and the orphan report", () => {
  it("lifts the report when an update_properties job naming the digest is enqueued", async ({
    signal,
  }) => {
    const hash = await upload("named by a job's patch");
    await runJob(operator, "blob-orphans", signal);
    expect(await reported()).toContain(hash);

    // The witness: a digest in the job's filter is no reference, so the
    // report stands through an enqueued job that holds it there.
    const inFilter = await working.bulkAction({
      action: "update_properties",
      patch: { note: "no digest here" },
      filter: { tags: [hash] },
    });
    expect(inFilter.status, JSON.stringify(inFilter.error)).toBe(202);
    expect(await reported()).toContain(hash);

    const queued = await working.bulkAction({
      action: "update_properties",
      patch: { outer: { inner: [{ cover: hash }] } },
      filter: matchesNothing(),
    });
    expect(queued.status, JSON.stringify(queued.error)).toBe(202);
    expect(await reported()).not.toContain(hash);
  });
});

describe("a property-update job that has ended", () => {
  it("reports a blob afresh once the job whose patch named it ends", async ({
    signal,
  }) => {
    const hash = await upload("named by a job that completes");
    await runJob(operator, "blob-orphans", signal);
    expect(await reported()).toContain(hash);

    const queued = await working.bulkAction({
      action: "update_properties",
      patch: { cover: hash },
      filter: matchesNothing(),
    });
    expect(queued.status, JSON.stringify(queued.error)).toBe(202);
    const job = await working.pollBulkActionToTerminal(
      (queued.data as { id: string }).id,
      signal,
    );
    expect(job.status).toBe("completed");

    await reportedAfterEnd(hash, "completed", signal);
  });

  describe("queued behind a job the worker has taken and not begun", () => {
    afterEach(async () => {
      await server!.clearFault();
    });

    async function holdTheWorker(signal: AbortSignal): Promise<string> {
      await server!.setFault(HOLD.claimed);
      const id = await queue(working, {
        action: "update_properties",
        patch: { note: "held by the first job" },
        filter: matchesNothing(),
      });
      await server!.waitForHold(HOLD.claimed, signal);
      expect((await working.bulkActionStatus(id)).data.status).toBe(
        "in_progress",
      );
      return id;
    }

    async function statusOf(id: string) {
      const res = await operator.bulkActionStatus(id);
      expect(res.status, JSON.stringify(res.error)).toBe(200);
      return res.data;
    }

    async function release(id: string, signal: AbortSignal): Promise<void> {
      await server!.clearFault();
      expect((await operator.pollBulkActionToTerminal(id, signal)).status).toBe(
        "completed",
      );
    }

    it("reports a blob afresh once a queued job naming it is canceled", async ({
      signal,
    }) => {
      const hash = await upload("named by a job that is canceled");
      await runJob(operator, "blob-orphans", signal);
      expect(await reported()).toContain(hash);

      const first = await holdTheWorker(signal);
      const queued = await working.bulkAction({
        action: "update_properties",
        patch: { cover: hash },
        filter: matchesNothing(),
      });
      expect(queued.status, JSON.stringify(queued.error)).toBe(202);
      const id = (queued.data as { id: string }).id;
      expect((await statusOf(id)).status).toBe("queued");
      expect((await statusOf(first)).status).toBe("in_progress");

      const canceled = await working.bulkActionCancel(id);
      expect(canceled.status, JSON.stringify(canceled.error)).toBe(200);
      expect((await statusOf(id)).status).toBe("canceled");
      expect((await statusOf(first)).status).toBe("in_progress");

      await release(first, signal);
      await reportedAfterEnd(hash, "canceled", signal);
    }, 60_000);

    it("reports a blob afresh once a queued job naming it fails", async ({
      signal,
    }) => {
      const hash = await upload("named by a job that fails");
      await runJob(operator, "blob-orphans", signal);
      expect(await reported()).toContain(hash);

      const minted = await working.createKey({
        label: "blob-store-jobs-queued",
        source: "blob-store-jobs-queued",
      });
      expect(minted.status, JSON.stringify(minted.error)).toBe(201);
      const queuer = new MarfaClient({
        baseUrl: server!.apiUrl,
        apiKey: minted.data.key,
      });

      const own = `awaits-its-first-chunk-${crypto.randomUUID()}`;
      const note = await working.createItem({
        type: "core.note",
        source: "blob-store-jobs",
        properties: { body: "left as it was" },
        tags: [own],
      });
      expect(note.status, JSON.stringify(note.error)).toBe(201);

      const first = await holdTheWorker(signal);
      const queued = await queuer.bulkAction({
        action: "update_properties",
        patch: { cover: hash },
        filter: { tags: [own] },
      });
      expect(queued.status, JSON.stringify(queued.error)).toBe(202);
      const id = (queued.data as { id: string }).id;
      expect((await statusOf(id)).status).toBe("queued");
      expect((await statusOf(first)).status).toBe("in_progress");

      // The witness: a job whose key is gone but which has not yet run
      // still holds the blob, so it is the job's end that lifts the hold.
      const revoked = await operator.revokeKey(minted.data.id);
      expect(revoked.status, JSON.stringify(revoked.error)).toBe(200);
      expect((await statusOf(id)).status).toBe("queued");
      expect(await reported()).not.toContain(hash);

      await release(first, signal);
      const job = await operator.pollBulkActionToTerminal(id, signal);
      expect(job.status).toBe("failed");
      expect(job.error).toMatch(/no longer authenticates/);
      expect(
        (await working.getItem(note.data.item.id)).data.item.properties,
      ).toEqual({ body: "left as it was" });

      await reportedAfterEnd(hash, "failed", signal);
    }, 60_000);
  });
});

async function registerPair(): Promise<{ from: string; to: string }> {
  const ns = `jobhold${crypto.randomUUID().replaceAll("-", "").slice(0, 12)}`;
  const from = `${ns}.deal`;
  const to = `${ns}.contract`;
  for (const id of [from, to]) {
    const res = await working.registerType({
      id,
      fields: { covers: { type: "array", items_type: "string" } },
    } as never);
    expect(res.ok, JSON.stringify(res.error)).toBe(true);
  }
  return { from, to };
}

type Stage = "queued" | "in progress";
const STAGES: readonly Stage[] = ["queued", "in progress"];

type PropertyUpdate = Extract<BulkActionInput, { action: "update_properties" }>;

describe("a property-update job that has not ended", () => {
  const queuedHere: string[] = [];

  afterEach(async ({ signal }) => {
    await server!.clearFault();
    for (const id of queuedHere.splice(0)) {
      await operator.pollBulkActionToTerminal(id, signal);
    }
  });

  async function holdJob(
    stage: Stage,
    input: PropertyUpdate,
    signal: AbortSignal,
  ): Promise<string> {
    return holdBehind(stage, () => queue(working, input), signal);
  }

  async function holdBehind(
    stage: Stage,
    enqueue: () => Promise<string>,
    signal: AbortSignal,
  ): Promise<string> {
    await server!.setFault(HOLD.claimed);
    if (stage === "queued") {
      queuedHere.push(
        await queue(working, {
          action: "update_properties",
          patch: { note: "ahead of the job asked about" },
          filter: matchesNothing(),
        }),
      );
      await server!.waitForHold(HOLD.claimed, signal);
    }
    const id = await enqueue();
    queuedHere.push(id);
    if (stage === "in progress")
      await server!.waitForHold(HOLD.claimed, signal);
    const read = (await working.bulkActionStatus(id)).data.status;
    expect(read).toBe(stage === "queued" ? "queued" : "in_progress");
    return id;
  }

  async function end(signal: AbortSignal): Promise<void> {
    await server!.clearFault();
    for (const id of queuedHere) {
      expect((await operator.pollBulkActionToTerminal(id, signal)).status).toBe(
        "completed",
      );
    }
  }

  async function sweepsTwice(signal: AbortSignal): Promise<void> {
    await runJob(operator, "blob-orphans", signal);
    await runJob(operator, "blob-orphans", signal);
  }

  const SHAPES: [string, (hash: string) => Record<string, unknown>][] = [
    ["a string at the top of the patch", (hash) => ({ cover: hash })],
    [
      "a string in objects and arrays",
      (hash) => ({ outer: { inner: [{ cover: hash }] } }),
    ],
    ["a string in an array", (hash) => ({ covers: [hash] })],
    [
      "a link inside a longer text",
      (hash) => ({ body: `a note with ![a cover](${hash}) in it` }),
    ],
  ];

  const FILTERS: [
    string,
    (hash: string) => Record<string, string | string[]>,
  ][] = [
    ["its filter's tags", (hash: string) => ({ tags: [hash] })],
    ["its filter's source", (hash: string) => ({ source: hash })],
  ];

  describe.each(STAGES)("%s", (stage) => {
    it.for(SHAPES)(
      "keeps a blob the patch names as %s",
      { timeout: 60_000 },
      async ([_shape, patch], { signal }) => {
        const hash = await upload(`named by a patch, ${stage}`);
        await runJob(operator, "blob-orphans", signal);
        expect(await reported()).toContain(hash);

        await holdJob(
          stage,
          {
            action: "update_properties",
            patch: patch(hash),
            filter: matchesNothing(),
          },
          signal,
        );
        expect(await reported()).not.toContain(hash);
        await sweepsTwice(signal);
        expect(await reported()).not.toContain(hash);
        expect((await operator.downloadBlob(hash)).status).toBe(200);

        // The witness: once the job ends its patch holds nothing, and the
        // same two runs report the blob and purge it.
        await end(signal);
        await reportedAfterEnd(hash, stage, signal);
      },
    );

    it("keeps a blob a type move's properties name", async ({ signal }) => {
      const hash = await upload(`named by a type move, ${stage}`);
      await runJob(operator, "blob-orphans", signal);
      expect(await reported()).toContain(hash);

      const { from, to } = await registerPair();
      await holdBehind(
        stage,
        async () => {
          const queued = await working.moveType(from, {
            to,
            properties: { covers: [hash] },
          });
          expect(queued.status, JSON.stringify(queued.error)).toBe(202);
          return (queued.data as BulkActionJob).id;
        },
        signal,
      );
      expect(await reported()).not.toContain(hash);
      await sweepsTwice(signal);
      expect(await reported()).not.toContain(hash);
      expect((await operator.downloadBlob(hash)).status).toBe(200);
      expect(await readingDoors(working, hash)).toEqual(UNKNOWN);

      // The witness: once the move ends its properties hold nothing.
      await end(signal);
      await reportedAfterEnd(hash, stage, signal);
    }, 60_000);

    it.for(FILTERS)(
      "does not count a digest in %s as a reference",
      { timeout: 60_000 },
      async ([_input, filter], { signal }) => {
        const hash = await upload(`named by a filter, ${stage}`);
        await runJob(operator, "blob-orphans", signal);
        expect(await reported()).toContain(hash);

        await holdJob(
          stage,
          {
            action: "update_properties",
            patch: { note: "no digest here" },
            filter: filter(hash),
          },
          signal,
        );
        expect(await reported()).toContain(hash);
        await runJob(operator, "blob-orphans", signal);
        expect((await operator.downloadBlob(hash)).status).toBe(404);
        await end(signal);
      },
    );

    it("serves the blob its patch names to no key that did not already hold the bytes", async ({
      signal,
    }) => {
      const hash = await upload(`retained and not lent, ${stage}`);
      const reader = await working.createKey({
        label: `blob-store-jobs-reader-${stage.replace(" ", "-")}`,
        source: `blob-store-jobs-reader-${stage.replace(" ", "-")}`,
        type_permissions: { "core.file": "read" },
      });
      expect(reader.status, JSON.stringify(reader.error)).toBe(201);
      const other = new MarfaClient({
        baseUrl: server!.apiUrl,
        apiKey: reader.data.key,
      });

      await holdJob(
        stage,
        {
          action: "update_properties",
          patch: { cover: hash },
          filter: matchesNothing(),
        },
        signal,
      );
      expect(await readingDoors(working, hash)).toEqual(UNKNOWN);
      expect(await readingDoors(other, hash)).toEqual(UNKNOWN);

      // The witness: an item naming the blob lends it through the same doors
      // to the same two keys.
      const file = await working.createItem({
        type: "core.file",
        source: "blob-store-jobs",
        properties: { blob_ref: hash, mime_type: "text/plain", title: "lent" },
      });
      expect(file.status, JSON.stringify(file.error)).toBe(201);
      expect(await readingDoors(working, hash)).toEqual(SERVED);
      expect(await readingDoors(other, hash)).toEqual(SERVED);
      await end(signal);
    }, 60_000);
  });
});

async function readingDoors(
  reader: MarfaClient,
  hash: string,
): Promise<Record<string, [number, string | undefined]>> {
  const bytes = await reader.downloadBlob(hash);
  const head = await reader.headBlob(hash);
  const link = await reader.getBlobUrl(hash);
  const copies = await reader.listBlobCopies(hash);
  return {
    bytes: [bytes.status, bytes.error?.error.code],
    head: [head.status, undefined],
    link: [link.status, link.error?.error.code],
    copies: [copies.status, copies.error?.error.code],
  };
}

const UNKNOWN = {
  bytes: [404, "blob_not_found"],
  head: [404, undefined],
  link: [404, "blob_not_found"],
  copies: [404, "blob_not_found"],
};

const SERVED = {
  bytes: [200, undefined],
  head: [200, undefined],
  link: [200, undefined],
  copies: [200, undefined],
};

describe("a property-update job whose patch names a digest no blob holds", () => {
  it("completes a job whose patch names a digest no blob holds", async ({
    signal,
  }) => {
    const unknown = `sha256:${createHash("sha256")
      .update(`held by no blob ${crypto.randomUUID()}`)
      .digest("hex")}`;
    // The witness: the registry holds no blob under the name.
    expect((await operator.downloadBlob(unknown)).status).toBe(404);

    const tag = `holds-an-unknown-digest-${crypto.randomUUID()}`;
    const note = await working.createItem({
      type: "core.note",
      source: "blob-store-jobs",
      properties: { body: "waiting for a digest" },
      tags: [tag],
    });
    expect(note.status, JSON.stringify(note.error)).toBe(201);

    const queued = await working.bulkAction({
      action: "update_properties",
      patch: { body: unknown },
      filter: { tags: [tag] },
    });
    expect(queued.status, JSON.stringify(queued.error)).toBe(202);
    const job = await working.pollBulkActionToTerminal(
      (queued.data as { id: string }).id,
      signal,
    );
    expect(job.status, job.error ?? "").toBe("completed");
    expect(job.result).toMatchObject({ matched: 1, succeeded: 1, errored: 0 });
    expect(
      (await working.getItem(note.data.item.id)).data.item.properties.body,
    ).toBe(unknown);
  });
});

describe("a type move whose properties name a digest no blob holds", () => {
  it("completes a type move whose properties name a digest no blob holds", async ({
    signal,
  }) => {
    const unknown = `sha256:${createHash("sha256")
      .update(`held by no blob ${crypto.randomUUID()}`)
      .digest("hex")}`;
    expect((await operator.downloadBlob(unknown)).status).toBe(404);

    const { from, to } = await registerPair();
    const item = await working.createItem({
      type: from,
      source: "blob-store-jobs",
      properties: { covers: [] },
    });
    expect(item.status, JSON.stringify(item.error)).toBe(201);

    const queued = await working.moveType(from, {
      to,
      properties: { covers: [unknown] },
    });
    expect(queued.status, JSON.stringify(queued.error)).toBe(202);
    const job = await working.pollBulkActionToTerminal(
      (queued.data as BulkActionJob).id,
      signal,
    );
    expect(job.status, job.error ?? "").toBe("completed");
    expect(job.result).toMatchObject({ matched: 1, succeeded: 1, errored: 0 });
    const moved = (await working.getItem(item.data.item.id)).data.item;
    expect(moved.type).toBe(to);
    expect(moved.properties.covers).toEqual([unknown]);
  });
});
