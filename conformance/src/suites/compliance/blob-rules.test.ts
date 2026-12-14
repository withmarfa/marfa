import { describe, it, expect, beforeAll, afterAll } from "vitest";
import { MarfaClient } from "../../client/api.js";
import type { TestContext } from "../../client/types.js";
import {
  createTestContext,
  cleanup,
  getManagementClient,
  getOwnerClient,
  trackItem,
} from "../../utils/setup.js";
import { expectMatchesSchema } from "../../utils/openapi.js";
import { uploadReferenced } from "../../utils/blobs.js";
import {
  damageBlobs,
  diskHolds,
  diskIntact,
  faultsOn,
  loseBlobs,
  type FaultTarget,
} from "../../utils/store-faults.js";
import { pollUntil } from "../../utils/wait.js";

let client: MarfaClient;
let ctx: TestContext;
let operator: MarfaClient;

// A run without the value was booted without `pnpm marfa:up` or `pnpm garage:up`: a failure, not a skip.
function bootEnv(
  name:
    "MARFA_API_URL" | "MARFA_CONTROL_SOCKET" | "MARFA_OBJECT_STORE_ENDPOINT",
) {
  const value = process.env[name];
  if (!value) {
    throw new Error(
      `${name} is required for the copy-rule fixtures: source the env files \`pnpm marfa:up\` and \`pnpm garage:up\` write.`,
    );
  }
  return value;
}

// The shared server runs the same jobs on its own schedule, so a run asked for while it holds the name answers 409 and is asked for again.
async function run<T>(name: string): Promise<T> {
  return (await runRecorded<T>(name)).result;
}

async function runRecorded<T>(
  name: string,
): Promise<{ result: T; started_at: string; finished_at: string }> {
  for (let i = 0; i < 50; i++) {
    const res = await operator.runHousekeeping(name);
    if (res.status === 409) {
      await new Promise((resolve) => setTimeout(resolve, 100));
      continue;
    }
    expect(res.status, `${name}: ${JSON.stringify(res.error)}`).toBe(200);
    expect(res.data.outcome, res.data.error ?? "").toBe("succeeded");
    return {
      result: res.data.result as T,
      started_at: res.data.started_at,
      finished_at: res.data.finished_at,
    };
  }
  throw new Error(`${name} was held by a run for five seconds`);
}

async function replicateToZero(): Promise<void> {
  for (let i = 0; i < 20; i++) {
    const result = await run<{ remaining: number }>("blob-replicate");
    if (result.remaining === 0) return;
  }
  throw new Error("blob-replicate never reached remaining: 0");
}

// An upload wakes replication, which copies under a lock the sweep takes only when free; a sweep that meets the copy leaves the blob for a later run, so counted runs must not depend on that order.
async function sweepOrphans<T = unknown>(): Promise<T> {
  await replicateToZero();
  return run<T>("blob-orphans");
}

async function checkUntil(
  hash: string,
  done: (copies: CopyRow[]) => boolean,
): Promise<CopyRow[]> {
  let copies: CopyRow[] = [];
  for (let i = 0; i < 20; i++) {
    await run("blob-integrity");
    copies = (await client.listBlobCopies(hash)).data.data;
    if (done(copies)) return copies;
  }
  throw new Error(
    `blob-integrity never reached the expected state for ${hash}: ${JSON.stringify(copies)}`,
  );
}

interface CopyRow {
  store_id: string;
  kind: "disk" | "folder" | "s3";
  verified_at: string | null;
}

function kinds(copies: readonly { kind: string }[]): string[] {
  return copies.map((copy) => copy.kind).sort();
}

function blobFaults(): FaultTarget {
  return faultsOn(bootEnv("MARFA_CONTROL_SOCKET"));
}

function text(words: string): string {
  return `${words} ${ctx.runId}`;
}

async function uploadText(words: string) {
  const upload = await client.uploadBlob(
    new TextEncoder().encode(text(words)),
    "text/plain",
  );
  expect(upload.ok, JSON.stringify(upload.error)).toBe(true);
  return upload.data.hash;
}

async function uploadReferencedText(words: string) {
  const upload = await uploadReferenced(
    client,
    ctx,
    new TextEncoder().encode(text(words)),
    "text/plain",
  );
  expect(upload.ok, JSON.stringify(upload.error)).toBe(true);
  return upload.data.hash;
}

// The server's own orphan sweep runs thirty seconds after boot, and one landing mid-case would purge the case's blobs; once it has run, the next is a day away.
async function sweepScheduleSettled(signal: AbortSignal): Promise<void> {
  await pollUntil(
    "the orphan sweep's first scheduled run",
    async () => {
      const listing = await operator.listHousekeeping();
      expect(listing.status).toBe(200);
      const sweep = listing.data.data.find(
        (job) => job.name === "blob-orphans",
      );
      if (!sweep) return undefined;
      const hourAhead = Date.now() + 3_600_000;
      return sweep.running_since === null &&
        Date.parse(sweep.next_run_at) > hourAhead
        ? true
        : undefined;
    },
    signal,
    250,
  );
}

// The compliance project's hook timeout, named so the wait for the sweep ends with the hook.
const SWEEP_HOOK_MS = 120_000;

beforeAll(async () => {
  const signal = AbortSignal.timeout(SWEEP_HOOK_MS);
  ({ ctx, client } = await createTestContext("compliance", "blob-rules"));
  operator = getManagementClient();
  await sweepScheduleSettled(signal);
}, SWEEP_HOOK_MS);

afterAll(async () => {
  await cleanup(ctx);
});

describe("the rules that keep a blob's bytes", () => {
  it("replicates every blob to the object store and records the copies, and the link becomes the store's own", async () => {
    const hashes = [];
    for (const word of ["one", "two", "three"]) {
      hashes.push(await uploadReferencedText(`replicated ${word}`));
    }
    let result = { copied: -1, bytes: -1, remaining: -1 };
    for (let i = 0; i < 20 && result.remaining !== 0; i++) {
      result = await run<{ copied: number; bytes: number; remaining: number }>(
        "blob-replicate",
      );
      expect(result.copied).toBeGreaterThanOrEqual(0);
      expect(result.bytes).toBeGreaterThanOrEqual(0);
    }
    expect(result.remaining).toBe(0);

    const stores = await operator.listBlobStores();
    const s3 = stores.data.data.find((store) => store.kind === "s3")!;
    for (const hash of hashes) {
      const copies = (await client.listBlobCopies(hash)).data.data;
      expect(kinds(copies)).toEqual(["disk", "s3"]);
      const copy = copies.find((row) => row.kind === "s3");
      expect(copy?.store_id).toBe(s3.id);
      expect(Date.parse(copy?.recorded_at ?? "")).not.toBeNaN();
    }
    const first = hashes[0]!;
    const link = await client.getBlobUrl(first);
    expect(link.status).toBe(200);
    expect(new URL(link.data.url).host).toBe(
      new URL(bootEnv("MARFA_OBJECT_STORE_ENDPOINT")).host,
    );
    const fetched = await fetch(link.data.url);
    expect(fetched.status).toBe(200);
    expect(new Uint8Array(await fetched.arrayBuffer())).toEqual(
      new TextEncoder().encode(text("replicated one")),
    );
    // The witness for the preference: with the object store's copy dropped
    // the link is the instance's own again (its host the instance's, and
    // it still fetches), and replication makes it the store's once more.
    // Through the drop door rather than the instant after an upload,
    // because the server's own scheduler replicates an upload within a
    // second of it.
    expect((await operator.deleteBlobCopy(first, s3.id)).status).toBe(200);
    const served = await client.getBlobUrl(first);
    expect(served.status).toBe(200);
    expect(new URL(served.data.url).host).toBe(
      new URL(bootEnv("MARFA_API_URL")).host,
    );
    const fetchedFromInstance = await fetch(served.data.url);
    expect(fetchedFromInstance.status).toBe(200);
    expect(new Uint8Array(await fetchedFromInstance.arrayBuffer())).toEqual(
      new TextEncoder().encode(text("replicated one")),
    );
    await replicateToZero();
    expect(new URL((await client.getBlobUrl(first)).data.url).host).toBe(
      new URL(bootEnv("MARFA_OBJECT_STORE_ENDPOINT")).host,
    );
  });

  it("answers a dead store link with the store's own status, not the instance's", async () => {
    // The store's half of the dead-link rule (`blobs/link-store-altered`): here the link is provably store-signed; in `correctness/blob-correctness.test.ts` which signer answers is a race.
    const hash = await uploadReferencedText("a link that dies");
    await replicateToZero();
    const link = await client.getBlobUrl(hash);
    expect(link.status).toBe(200);
    const url = new URL(link.data.url);
    expect(url.host).toBe(new URL(bootEnv("MARFA_OBJECT_STORE_ENDPOINT")).host);

    // The witness: the link works before it is altered, so the refusal
    // below is about the alteration and not about a link that was never
    // going to fetch.
    const before = await fetch(url);
    expect(before.status).toBe(200);
    expect(new Uint8Array(await before.arrayBuffer())).toEqual(
      new TextEncoder().encode(text("a link that dies")),
    );

    const altered = new URL(url);
    const signature = altered.searchParams.get("X-Amz-Signature");
    expect(
      signature,
      "the store's link carries no SigV4 signature to alter",
    ).toBeTruthy();
    altered.searchParams.set(
      "X-Amz-Signature",
      `${(signature ?? "").slice(0, -1)}${(signature ?? "").endsWith("0") ? "1" : "0"}`,
    );
    const dead = await fetch(altered);
    expect(dead.status).toBe(403);
    expect(new Uint8Array(await dead.arrayBuffer())).not.toEqual(
      new TextEncoder().encode(text("a link that dies")),
    );
  });

  it("drops a copy while the minimum holds and refuses the drop that would break it", async () => {
    const hash = await uploadReferencedText("two copies, then one");
    await replicateToZero();
    const stores = await operator.listBlobStores();
    await expectMatchesSchema("GET", "/blobs/stores", 200, stores.data);
    expect(stores.data.min_copies).toBe(1);
    const s3 = stores.data.data.find((store) => store.kind === "s3")!;
    const disk = stores.data.data.find((store) => store.kind === "disk")!;
    expect(kinds((await client.listBlobCopies(hash)).data.data)).toEqual([
      "disk",
      "s3",
    ]);

    const workingFirst = await client.deleteBlobCopy(hash, s3.id);
    expect(workingFirst.status).toBe(403);
    expect(workingFirst.error?.error.code).toBe("forbidden");
    expect(kinds((await client.listBlobCopies(hash)).data.data)).toEqual([
      "disk",
      "s3",
    ]);
    const dropped = await operator.deleteBlobCopy(hash, s3.id);
    expect(dropped.status, JSON.stringify(dropped.error)).toBe(200);
    await expectMatchesSchema(
      "DELETE",
      "/blobs/{hash}/copies/{store}",
      200,
      dropped.data,
    );
    expect(kinds((await client.listBlobCopies(hash)).data.data)).toEqual([
      "disk",
    ]);
    await replicateToZero();
    expect(kinds((await client.listBlobCopies(hash)).data.data)).toEqual([
      "disk",
      "s3",
    ]);

    expect((await operator.deleteBlobCopy(hash, s3.id)).status).toBe(200);
    const refused = await operator.deleteBlobCopy(hash, disk.id);
    expect(refused.status).toBe(409);
    expect(refused.error?.error.code).toBe("copies_below_minimum");
    expect(kinds((await client.listBlobCopies(hash)).data.data)).toEqual([
      "disk",
    ]);
    expect((await client.downloadBlob(hash)).status).toBe(200);

    const nowhere = await operator.deleteBlobCopy(hash, s3.id);
    expect(nowhere.status).toBe(404);
    expect(nowhere.error?.error.code).toBe("blob_copy_not_found");
    const unattached = await operator.deleteBlobCopy(hash, "no-such-store");
    expect(unattached.status).toBe(404);
    expect(unattached.error?.error.code).toBe("blob_copy_not_found");
  });

  it("stamps a good copy and strikes a corrupt one, which replication then restores", async () => {
    const content = text("checked, corrupted, restored");
    const hash = await uploadReferencedText("checked, corrupted, restored");
    const missing = await uploadReferencedText("checked, removed, restored");
    await replicateToZero();
    for (const each of [hash, missing]) {
      const stamped = await checkUntil(
        each,
        (copies) =>
          copies.length === 2 &&
          copies.every((copy) => copy.verified_at !== null),
      );
      expect(kinds(stamped)).toEqual(["disk", "s3"]);
    }
    const before = await client.listAudit({
      action: "blob.copy_struck",
      resource_id: hash,
    });
    expect(before.data.data).toHaveLength(0);

    await damageBlobs(blobFaults(), [hash]);
    await loseBlobs(blobFaults(), [missing]);
    // Read off the audit rows: a strike wakes replication, so the struck copy can be back before a listing sees it gone.
    const struckRows = async (each: string) =>
      (
        await client.listAudit({
          action: "blob.copy_struck",
          resource_id: each,
        })
      ).data.data;
    for (let i = 0; i < 20; i++) {
      await run("blob-integrity");
      if (
        (await struckRows(hash)).length === 1 &&
        (await struckRows(missing)).length === 1
      ) {
        break;
      }
    }
    for (const each of [hash, missing]) {
      const audited = await struckRows(each);
      expect(audited).toHaveLength(1);
      expect(audited[0]?.details).toMatchObject({ kind: "disk" });
    }

    await replicateToZero();
    for (const each of [hash, missing]) {
      expect(kinds((await client.listBlobCopies(each)).data.data)).toEqual([
        "disk",
        "s3",
      ]);
      expect(await diskIntact(bootEnv("MARFA_CONTROL_SOCKET"), each)).toBe(
        true,
      );
    }
    const download = await client.downloadBlob(hash);
    expect(download.status).toBe(200);
    expect(new Uint8Array(download.data)).toEqual(
      new TextEncoder().encode(content),
    );
  });

  it("reports an unreferenced blob on one run and purges it on the next, never one an item names", async () => {
    const orphan = await uploadText("nothing names me");
    const kept = await uploadText("an item names me");
    const late = await uploadText("an item names me after the report");
    const item = await client.createItem({
      type: "core.file",
      source: ctx.source,
      properties: { blob_ref: kept, mime_type: "text/plain" },
    });
    expect(item.ok, JSON.stringify(item.error)).toBe(true);
    trackItem(ctx, item.data.item.id);

    await sweepOrphans();
    const report = await operator.listBlobOrphans();
    expect(report.status).toBe(200);
    await expectMatchesSchema("GET", "/blobs/orphans", 200, report.data);
    const reported = report.data.data.map((row) => row.hash);
    expect(reported).toContain(orphan);
    expect(reported).toContain(late);
    expect(reported).not.toContain(kept);
    expect(report.data.data.find((row) => row.hash === orphan)).toMatchObject({
      mime_type: "text/plain",
      size_bytes: text("nothing names me").length,
    });
    expect((await operator.downloadBlob(orphan)).status).toBe(200);

    const lateItem = await client.createItem({
      type: "core.file",
      source: ctx.source,
      properties: { blob_ref: late, mime_type: "text/plain" },
    });
    expect(lateItem.ok, JSON.stringify(lateItem.error)).toBe(true);
    trackItem(ctx, lateItem.data.item.id);
    await sweepOrphans();
    expect((await operator.downloadBlob(orphan)).status).toBe(404);
    expect((await operator.downloadBlob(kept)).status).toBe(200);
    expect((await operator.downloadBlob(late)).status).toBe(200);
    const after = (await operator.listBlobOrphans()).data.data.map(
      (row) => row.hash,
    );
    expect(after).not.toContain(orphan);
    expect(after).not.toContain(late);
    const working = await client.listBlobOrphans();
    expect(working.status).toBe(403);
    expect(working.error?.error.code).toBe("forbidden");
  });

  it("answers the totals of the whole report beside any page of it", async () => {
    for (const words of ["total one", "total two", "total three"]) {
      await uploadText(words);
    }
    await replicateToZero();
    const swept = await runRecorded("blob-orphans");

    const whole = (await operator.listBlobOrphans()).data;
    expect(whole.data.length).toBeGreaterThanOrEqual(3);
    const page = await operator.listBlobOrphans({ limit: 1 });
    expect(page.status).toBe(200);
    await expectMatchesSchema("GET", "/blobs/orphans", 200, page.data);
    expect(page.data.data).toHaveLength(1);
    expect(page.data.next_cursor).not.toBeNull();
    expect(page.data.count).toBe(whole.data.length);
    expect(page.data.size_bytes).toBe(
      whole.data.reduce((sum, row) => sum + row.size_bytes, 0),
    );
    expect(page.data.found_at).not.toBeNull();
    expect(page.data.found_at! >= swept.started_at).toBe(true);
    const later = await operator.listBlobOrphans({
      limit: 1,
      cursor: page.data.next_cursor!,
    });
    expect(later.data.count).toBe(page.data.count);
    expect(later.data.size_bytes).toBe(page.data.size_bytes);
    expect(later.data.found_at).toBe(page.data.found_at);
  });

  it("pages the report oldest first until a page names no cursor", async () => {
    for (const words of ["paged one", "paged two", "paged three"]) {
      await uploadText(words);
    }
    await sweepOrphans();
    const whole = (await operator.listBlobOrphans()).data.data;
    expect(whole.length).toBeGreaterThanOrEqual(3);

    const walked: typeof whole = [];
    let cursor: string | undefined;
    let pages = 0;
    do {
      const page = await operator.listBlobOrphans({ limit: 2, cursor });
      expect(page.status).toBe(200);
      expect(page.data.data.length).toBeLessThanOrEqual(2);
      if (page.data.next_cursor !== null)
        expect(page.data.data).toHaveLength(2);
      walked.push(...page.data.data);
      cursor = page.data.next_cursor ?? undefined;
      pages += 1;
    } while (cursor !== undefined);
    expect(pages).toBeGreaterThan(1);
    expect(walked).toEqual(whole);
    const times = walked.map((row) => row.reported_at);
    expect(times).toEqual([...times].sort());
  });

  it("continues after the last entry a page named when the report changes between pages", async () => {
    const mine = new Map<string, string>();
    for (const words of ["moving one", "moving two", "moving three"]) {
      mine.set(await uploadText(words), words);
    }
    await sweepOrphans();
    const whole = (await operator.listBlobOrphans()).data.data;
    const at = whole.findIndex((row) => mine.has(row.hash));
    expect(at).toBeGreaterThanOrEqual(0);

    // Read up to one entry of this file's own, the last a cursor names.
    let cursor: string | undefined;
    let read = 0;
    do {
      const page = await operator.listBlobOrphans({ limit: 1, cursor });
      cursor = page.data.next_cursor ?? undefined;
      read += 1;
    } while (read <= at && cursor !== undefined);
    expect(cursor).toBeDefined();

    // Putting the cursor's own entry up again lifts it off the report, so the cursor names a position that no longer holds an entry.
    const words = mine.get(whole[at].hash)!;
    expect(await uploadText(words)).toBe(whole[at].hash);
    const now = (await operator.listBlobOrphans()).data.data;
    expect(now.map((row) => row.hash)).not.toContain(whole[at].hash);

    const rest: typeof whole = [];
    while (cursor !== undefined) {
      const page = await operator.listBlobOrphans({ limit: 1, cursor });
      expect(page.status).toBe(200);
      rest.push(...page.data.data);
      cursor = page.data.next_cursor ?? undefined;
    }
    expect(rest).toEqual(whole.slice(at + 1));
  });

  it("refuses a limit outside 1 to 200 and a cursor from another listing", async () => {
    for (const limit of [0, 201, -1]) {
      const refused = await operator.listBlobOrphans({ limit });
      expect(refused.status, `limit ${limit}`).toBe(400);
      expect(refused.error?.error.code).toBe("validation_error");
    }
    const garbled = await operator.listBlobOrphans({ cursor: "not-a-cursor" });
    expect(garbled.status).toBe(400);
    expect(garbled.error?.error.code).toBe("validation_error");

    const audit = await operator.listAudit({ limit: 1 });
    expect(audit.data.next_cursor).not.toBeNull();
    const other = await operator.listBlobOrphans({
      cursor: audit.data.next_cursor!,
    });
    expect(other.status).toBe(400);
    expect(other.error?.error.code).toBe("validation_error");

    // The witness: a limit and a cursor in range are answered.
    const ok = await operator.listBlobOrphans({ limit: 200 });
    expect(ok.status).toBe(200);
  });

  it("lifts the report on an upload of the same bytes, so the next run keeps them", async () => {
    const words = "uploaded, reported, uploaded again";
    const hash = await uploadText(words);
    await sweepOrphans();
    const reported = (await operator.listBlobOrphans()).data.data.map(
      (row) => row.hash,
    );
    expect(reported).toContain(hash);

    expect(await uploadText(words)).toBe(hash);
    const lifted = (await operator.listBlobOrphans()).data.data.map(
      (row) => row.hash,
    );
    expect(lifted).not.toContain(hash);

    await sweepOrphans();
    const kept = await operator.downloadBlob(hash);
    expect(kept.status).toBe(200);
    expect(new TextDecoder().decode(kept.data)).toBe(text(words));
    const again = (await operator.listBlobOrphans()).data.data.map(
      (row) => row.hash,
    );
    expect(again).toContain(hash);

    await sweepOrphans();
    expect((await operator.downloadBlob(hash)).status).toBe(404);
  });

  it("lifts the report on a reference added and removed between runs", async () => {
    const hash = await uploadText("named, then unnamed, between runs");
    await sweepOrphans();
    expect(
      (await operator.listBlobOrphans()).data.data.map((row) => row.hash),
    ).toContain(hash);

    const file = await client.createItem({
      type: "core.file",
      source: ctx.source,
      properties: { blob_ref: hash, mime_type: "text/plain" },
    });
    expect(file.ok, JSON.stringify(file.error)).toBe(true);
    expect(
      (await operator.listBlobOrphans()).data.data.map((row) => row.hash),
    ).not.toContain(hash);
    const id = file.data.item.id;
    expect((await client.deleteItem(id)).status).toBe(200);
    const purged = await client.purgeItem(id);
    expect(purged.status, JSON.stringify(purged.error)).toBe(200);

    await sweepOrphans();
    expect((await operator.downloadBlob(hash)).status).toBe(200);
    await sweepOrphans();
    expect((await operator.downloadBlob(hash)).status).toBe(404);
  });

  it("keeps a blob a note links in its body after the file item naming it is purged", async () => {
    const linked = await uploadText("an image a note links in its body");
    const unlinked = await uploadText("an image nothing links any more");
    for (const hash of [linked, unlinked]) {
      const file = await client.createItem({
        type: "core.file",
        source: ctx.source,
        properties: { blob_ref: hash, mime_type: "text/plain" },
      });
      expect(file.ok, JSON.stringify(file.error)).toBe(true);
      const id = file.data.item.id;
      expect((await client.deleteItem(id)).status).toBe(200);
      const purged = await client.purgeItem(id);
      expect(purged.status, JSON.stringify(purged.error)).toBe(200);
    }
    const note = await client.createItem({
      type: "core.note",
      source: ctx.source,
      properties: { body: `A chart:\n\n![chart](${linked})\n` },
    });
    expect(note.ok, JSON.stringify(note.error)).toBe(true);
    trackItem(ctx, note.data.item.id);

    await sweepOrphans();
    await sweepOrphans();

    expect((await operator.downloadBlob(unlinked)).status).toBe(404);
    const download = await operator.downloadBlob(linked);
    expect(download.status).toBe(200);
    expect(new TextDecoder().decode(download.data)).toBe(
      text("an image a note links in its body"),
    );
  });

  it("keeps a blob named only in an edge's properties", async () => {
    const whole = await uploadText("an edge property is this hash");
    const linked = await uploadText("an edge property links this");
    const unreferenced = await uploadText("no edge or item names this");
    const ids: string[] = [];
    for (const body of ["one end", "the other end"]) {
      const note = await client.createItem({
        type: "core.note",
        source: ctx.source,
        properties: { body },
      });
      expect(note.ok, JSON.stringify(note.error)).toBe(true);
      trackItem(ctx, note.data.item.id);
      ids.push(note.data.item.id);
    }
    const edge = await client.createEdge({
      from_id: ids[0]!,
      to_id: ids[1]!,
      edge_type: "about",
      properties: { cover: whole, caption: `see ![it](${linked})` },
    });
    expect(edge.ok, JSON.stringify(edge.error)).toBe(true);

    await sweepOrphans();
    await sweepOrphans();

    expect((await operator.downloadBlob(unreferenced)).status).toBe(404);
    expect((await operator.downloadBlob(whole)).status).toBe(200);
    expect((await operator.downloadBlob(linked)).status).toBe(200);
  });

  it("keeps a blob only an earlier version of an item names, and purges one nothing names", async () => {
    const inHistory = await uploadText("only an earlier version names this");
    const unnamed = await uploadText("no version names this");
    const note = await client.createItem({
      type: "core.note",
      source: ctx.source,
      properties: { body: `![it](${inHistory})` },
    });
    expect(note.ok, JSON.stringify(note.error)).toBe(true);
    trackItem(ctx, note.data.item.id);
    const moved = await client.updateItem(note.data.item.id, {
      properties: { body: "no longer links anything" },
      version: note.data.item.version,
    });
    expect(moved.ok, JSON.stringify(moved.error)).toBe(true);
    const versions = await client.getVersions(note.data.item.id);
    expect(JSON.stringify(versions.data)).toContain(inHistory);

    await sweepOrphans();
    await sweepOrphans();

    // The witness: two runs purge a blob nothing names, so the one kept
    // was kept by its history.
    expect((await operator.downloadBlob(unnamed)).status).toBe(404);
    const kept = await operator.downloadBlob(inHistory);
    expect(kept.status).toBe(200);
    expect(new TextDecoder().decode(kept.data)).toBe(
      text("only an earlier version names this"),
    );
    const reported = (await operator.listBlobOrphans()).data.data.map(
      (row) => row.hash,
    );
    expect(reported).not.toContain(inHistory);
  });

  it("keeps the bytes of an upload that races the run that would purge them", async () => {
    // The witness: with no upload in the way, a reported blob is purged by
    // the next run, so the races below have something to lose.
    const idle = await uploadText("reported and left alone");
    await sweepOrphans();
    await sweepOrphans();
    expect((await operator.downloadBlob(idle)).status).toBe(404);

    for (let round = 0; round < 8; round++) {
      const words = `reported, then sent while the run purges, round ${String(round)}`;
      const hash = await uploadText(words);
      await sweepOrphans();

      // Either order is allowed: the upload lands first and the run keeps
      // the bytes, or the run purges them and the upload stores them again.
      // A run the scheduler holds answers 409 and purges nothing.
      const [sent, swept] = await Promise.all([
        client.uploadBlob(new TextEncoder().encode(text(words)), "text/plain"),
        operator.runHousekeeping("blob-orphans"),
      ]);
      expect(sent.status, JSON.stringify(sent.error)).toBe(201);
      expect(sent.data.hash).toBe(hash);
      expect([200, 409]).toContain(swept.status);

      const read = await operator.downloadBlob(hash);
      expect(read.status, `round ${String(round)}`).toBe(200);
      expect(new TextDecoder().decode(read.data)).toBe(text(words));
    }
  });

  it("keeps the bytes a restore stores while a purge of them races it", async () => {
    async function archiveThenPurge(words: string) {
      const since = new Date(Date.now() - 1).toISOString();
      const hash = await uploadText(words);
      const file = await client.createItem({
        type: "core.file",
        source: ctx.source,
        properties: { blob_ref: hash, mime_type: "text/plain" },
      });
      expect(file.ok, JSON.stringify(file.error)).toBe(true);
      const id = file.data.item.id;
      trackItem(ctx, id);
      const archive = await client.exportArchive({
        source: ctx.source,
        occurred_after: since,
      });
      expect(archive.status).toBe(200);
      expect((await client.deleteItem(id)).status).toBe(200);
      expect((await client.purgeItem(id)).status).toBe(200);
      return { hash, archive: archive.data };
    }

    // The witness: with no restore in the way, the report and the next run
    // purge the bytes, so the races below have something to lose.
    const idle = await archiveThenPurge("restorable and left alone");
    await sweepOrphans();
    expect(
      (await operator.listBlobOrphans()).data.data.map((row) => row.hash),
    ).toContain(idle.hash);
    await sweepOrphans();
    expect((await operator.downloadBlob(idle.hash)).status).toBe(404);

    for (let round = 0; round < 8; round++) {
      const words = `reported, then restored while the run purges, round ${String(round)}`;
      const { hash, archive } = await archiveThenPurge(words);
      await sweepOrphans();
      expect(
        (await operator.listBlobOrphans()).data.data.map((row) => row.hash),
      ).toContain(hash);

      // Either order is allowed: the restore lands first and the run keeps
      // the bytes, or the run purges them and the restore stores them again.
      // A run the scheduler holds answers 409 and purges nothing.
      const [restored, swept] = await Promise.all([
        getOwnerClient().restoreArchive(archive),
        operator.runHousekeeping("blob-orphans"),
      ]);
      expect(restored.status, JSON.stringify(restored.error)).toBe(200);
      expect(restored.data.blobs_imported).toBe(1);
      expect([200, 409]).toContain(swept.status);

      const read = await operator.downloadBlob(hash);
      expect(read.status, `round ${String(round)}`).toBe(200);
      expect(new TextDecoder().decode(read.data)).toBe(text(words));
    }
  });

  it("answers a link to a blob the sweep has purged as an unknown blob", async () => {
    const hash = await uploadText("linked, then purged");
    const file = await client.createItem({
      type: "core.file",
      source: ctx.source,
      properties: { blob_ref: hash, mime_type: "text/plain" },
    });
    expect(file.ok, JSON.stringify(file.error)).toBe(true);
    // The link the instance serves itself, so it does not depend on the
    // object store's copy. Replication runs first, so the scheduler's own
    // run cannot place a copy after the drop.
    await replicateToZero();
    const copies = (await client.listBlobCopies(hash)).data.data;
    expect(kinds(copies)).toEqual(["disk", "s3"]);
    for (const copy of copies) {
      if (copy.kind !== "s3") continue;
      expect((await operator.deleteBlobCopy(hash, copy.store_id)).status).toBe(
        200,
      );
    }
    const link = await client.getBlobUrl(hash, 3600);
    expect(link.status).toBe(200);
    expect(new URL(link.data.url).host).toBe(
      new URL(bootEnv("MARFA_API_URL")).host,
    );
    const witness = await fetch(link.data.url);
    expect(witness.status).toBe(200);
    await witness.arrayBuffer();

    const id = file.data.item.id;
    expect((await client.deleteItem(id)).status).toBe(200);
    expect((await client.purgeItem(id)).status).toBe(200);
    await sweepOrphans();
    await sweepOrphans();

    const gone = await fetch(link.data.url);
    expect(gone.status).toBe(404);
    const body = (await gone.json()) as { error: { code: string } };
    expect(body.error.code).toBe("blob_not_found");
  });
});

describe("what the orphan sweep keeps", () => {
  async function fileNaming(hash: string): Promise<string> {
    const file = await client.createItem({
      type: "core.file",
      source: ctx.source,
      properties: { blob_ref: hash, mime_type: "text/plain" },
    });
    expect(file.ok, JSON.stringify(file.error)).toBe(true);
    trackItem(ctx, file.data.item.id);
    return file.data.item.id;
  }

  async function noteSaying(
    body: string,
  ): Promise<{ id: string; version: number }> {
    const note = await client.createItem({
      type: "core.note",
      source: ctx.source,
      properties: { body },
    });
    expect(note.ok, JSON.stringify(note.error)).toBe(true);
    trackItem(ctx, note.data.item.id);
    return { id: note.data.item.id, version: note.data.item.version };
  }

  it("keeps a blob that only an item in the bin, an archived item, an extension or an earlier version names", async () => {
    const binned = await uploadText("named by an item in the bin");
    const archived = await uploadText("named by an archived item");
    const extended = await uploadText("named by a metadata extension");
    const versioned = await uploadText("named by an earlier version");
    const unnamed = await uploadText("named by nothing at all");

    const binnedId = await fileNaming(binned);
    expect((await client.deleteItem(binnedId)).status).toBe(200);
    const archivedId = await fileNaming(archived);
    const moved = await client.transitionItem(archivedId, "archived");
    expect(moved.ok, JSON.stringify(moved.error)).toBe(true);
    const extension = await noteSaying("an extension names a blob");
    const written = await client.setItemExtension(
      extension.id,
      `blobrules.${ctx.runId}`,
      { cover: extended },
    );
    expect(written.ok, JSON.stringify(written.error)).toBe(true);
    const earlier = await noteSaying(`was ![it](${versioned})`);
    const rewritten = await client.updateItem(earlier.id, {
      properties: { body: "no longer links anything" },
      version: earlier.version,
    });
    expect(rewritten.ok, JSON.stringify(rewritten.error)).toBe(true);
    expect(
      JSON.stringify((await client.getVersions(earlier.id)).data),
    ).toContain(versioned);

    await sweepOrphans();
    const reported = (await operator.listBlobOrphans()).data.data.map(
      (row) => row.hash,
    );
    await sweepOrphans();

    // The witness: the blob nothing names is reported and then purged by the
    // same two runs, so they could have taken the others.
    expect(reported).toContain(unnamed);
    expect((await operator.downloadBlob(unnamed)).status).toBe(404);
    for (const hash of [binned, archived, extended, versioned]) {
      expect(reported, hash).not.toContain(hash);
      expect((await operator.downloadBlob(hash)).status, hash).toBe(200);
    }
  });

  it("counts a digest as a reference by its run of lowercase hex, whatever form it is written in", async () => {
    const hexOf = (hash: string) => hash.slice("sha256:".length);
    const forms: Array<[string, (hex: string) => string]> = [
      ["bare hex", (hex) => `see ${hex} here`],
      ["a link", (hex) => `![it](sha256:${hex})`],
      ["a url-encoded colon in capitals", (hex) => `?hash=sha256%3A${hex}&x=1`],
      [
        "a url-encoded colon in lowercase",
        (hex) => `?hash=sha256%3a${hex}&x=1`,
      ],
      [
        "a backslash escape beside it",
        (hex) => String.raw`line one\n${hex}\nline two`,
      ],
      ["letters that are not hex beside it", (hex) => `Z${hex}Z`],
      ["underscores beside it", (hex) => `_${hex}_`],
    ];
    const notReferences: Array<[string, (hex: string) => string]> = [
      ["63 characters", (hex) => hex.slice(0, 63)],
      ["63 characters from the end", (hex) => hex.slice(1)],
      ["a hex character before it", (hex) => `0${hex}`],
      ["a hex character after it", (hex) => `${hex}0`],
    ];
    const kept: Array<[string, string]> = [];
    for (const [name, write] of forms) {
      const hash = await uploadText(`named by ${name}`);
      await noteSaying(write(hexOf(hash)));
      kept.push([name, hash]);
    }
    const dropped: Array<[string, string]> = [];
    for (const [name, write] of notReferences) {
      const hash = await uploadText(`named by ${name}`);
      await noteSaying(write(hexOf(hash)));
      dropped.push([name, hash]);
    }

    await sweepOrphans();
    await sweepOrphans();

    for (const [name, hash] of kept) {
      expect((await operator.downloadBlob(hash)).status, name).toBe(200);
    }
    for (const [name, hash] of dropped) {
      expect((await operator.downloadBlob(hash)).status, name).toBe(404);
    }
  });

  it("records when a run first reported a blob", async () => {
    const hash = await uploadText("reported with the time of the run");
    const first = await runRecorded<{ reported: number; purged: number }>(
      "blob-orphans",
    );
    expect(first.result.reported).toBeGreaterThanOrEqual(1);
    const row = (await operator.listBlobOrphans()).data.data.find(
      (each) => each.hash === hash,
    );
    expect(row).toBeDefined();
    expect(Date.parse(row!.reported_at)).not.toBeNaN();
    expect(row!.reported_at >= first.started_at).toBe(true);
    expect(row!.reported_at <= first.finished_at).toBe(true);
  });
});

describe("how the copies are placed and removed", () => {
  it("replicates an upload on its own, each copy with its own recorded time", async ({
    signal,
  }) => {
    const before = Date.now();
    const hash = await uploadReferencedText("copied with no run asked for");
    // No run is asked for: the housekeeping cadence is an hour, so a second
    // copy can only come from the wake the upload sent.
    const copies = await pollUntil(
      "the object store's copy",
      async () => {
        const rows = (await client.listBlobCopies(hash)).data.data;
        return rows.length === 2 ? rows : undefined;
      },
      signal,
    );
    const after = Date.now();
    expect(kinds(copies)).toEqual(["disk", "s3"]);
    const disk = copies.find((row) => row.kind === "disk")!;
    const copy = copies.find((row) => row.kind === "s3")!;
    for (const row of [disk, copy]) {
      expect(Date.parse(row.recorded_at)).toBeGreaterThanOrEqual(before);
      expect(Date.parse(row.recorded_at)).toBeLessThanOrEqual(after);
    }
    expect(copy.recorded_at >= disk.recorded_at).toBe(true);
    expect(copies.map((row) => row.recorded_at)).toEqual(
      copies.map((row) => row.recorded_at).sort(),
    );
  });

  it("removes a dropped copy's bytes from its store", async () => {
    const hash = await uploadReferencedText("dropped from each store in turn");
    await replicateToZero();
    const stores = (await operator.listBlobStores()).data.data;
    const disk = stores.find((store) => store.kind === "disk")!;
    const s3 = stores.find((store) => store.kind === "s3")!;
    const link = (await client.getBlobUrl(hash)).data.url;
    // The witness: both stores hold the bytes before either is dropped.
    expect(await diskHolds(bootEnv("MARFA_CONTROL_SOCKET"), hash)).toBe(true);
    expect((await fetch(link)).status).toBe(200);

    expect((await operator.deleteBlobCopy(hash, disk.id)).status).toBe(200);
    expect(await diskHolds(bootEnv("MARFA_CONTROL_SOCKET"), hash)).toBe(false);
    await replicateToZero();
    expect(await diskHolds(bootEnv("MARFA_CONTROL_SOCKET"), hash)).toBe(true);

    expect((await operator.deleteBlobCopy(hash, s3.id)).status).toBe(200);
    expect((await fetch(link)).status).toBe(404);
    await replicateToZero();
  });

  it("records a drop, a replication and a purge in the audit log", async () => {
    const audited = async (action: string, hash: string) =>
      (await client.listAudit({ action, resource_id: hash })).data.data;
    const hash = await uploadReferencedText("dropped and replicated again");
    await replicateToZero();
    const stores = (await operator.listBlobStores()).data.data;
    const disk = stores.find((store) => store.kind === "disk")!;
    const s3 = stores.find((store) => store.kind === "s3")!;

    const replicated = await audited("blob.copy_replicated", hash);
    expect(replicated).toHaveLength(1);
    expect(replicated[0]).toMatchObject({
      resource_type: "blob",
      resource_id: hash,
      details: { from: disk.id, store_id: s3.id },
    });
    expect(await audited("blob.copy_dropped", hash)).toHaveLength(0);

    expect((await operator.deleteBlobCopy(hash, s3.id)).status).toBe(200);
    const dropped = await audited("blob.copy_dropped", hash);
    expect(dropped).toHaveLength(1);
    expect(dropped[0]).toMatchObject({
      resource_type: "blob",
      resource_id: hash,
      details: { store_id: s3.id },
    });

    await replicateToZero();
    expect(await audited("blob.copy_replicated", hash)).toHaveLength(2);

    const orphan = await uploadText("purged with a row in the copy record");
    expect(await audited("blob.purge", orphan)).toHaveLength(0);
    await sweepOrphans();
    expect(await audited("blob.purge", orphan)).toHaveLength(0);
    await sweepOrphans();
    expect((await operator.downloadBlob(orphan)).status).toBe(404);
    const purged = await audited("blob.purge", orphan);
    expect(purged).toHaveLength(1);
    expect(purged[0]).toMatchObject({
      resource_type: "blob",
      resource_id: orphan,
    });
    expect(purged[0]!.details).toEqual({});
  });

  it("removes a purged blob's bytes from every store", async () => {
    const hash = await uploadText("purged from the disk and the object store");
    await replicateToZero();
    const link = (await operator.getBlobUrl(hash)).data.url;
    expect(await diskHolds(bootEnv("MARFA_CONTROL_SOCKET"), hash)).toBe(true);
    expect((await fetch(link)).status).toBe(200);

    await sweepOrphans();
    await sweepOrphans();

    expect((await operator.downloadBlob(hash)).status).toBe(404);
    expect(await diskHolds(bootEnv("MARFA_CONTROL_SOCKET"), hash)).toBe(false);
    expect((await fetch(link)).status).toBe(404);
  });

  it("refuses a drop the copy record allows when the other copy is gone from its store, and keeps the copy", async () => {
    const hash = await uploadReferencedText(
      "the copy record says two, the disk has none",
    );
    await replicateToZero();
    const stores = (await operator.listBlobStores()).data.data;
    const s3 = stores.find((store) => store.kind === "s3")!;
    expect(kinds((await client.listBlobCopies(hash)).data.data)).toEqual([
      "disk",
      "s3",
    ]);

    // The disk's copy goes behind the copy record's back, as a store's late delete
    // would take it: the copy record still names two copies.
    await loseBlobs(blobFaults(), [hash]);
    const refused = await operator.deleteBlobCopy(hash, s3.id);
    expect(refused.status).toBe(409);
    expect(refused.error?.error.code).toBe("copies_below_minimum");
    expect(refused.error?.error.details).toMatchObject({
      live: 1,
      min_copies: 1,
    });
    expect(kinds((await client.listBlobCopies(hash)).data.data)).toEqual([
      "disk",
      "s3",
    ]);
    expect((await fetch((await client.getBlobUrl(hash)).data.url)).status).toBe(
      200,
    );

    // The witness: with the disk's copy back, the same drop goes.
    await blobFaults().clearFault("lose:blob");
    const dropped = await operator.deleteBlobCopy(hash, s3.id);
    expect(dropped.status, JSON.stringify(dropped.error)).toBe(200);
    expect(kinds((await client.listBlobCopies(hash)).data.data)).toEqual([
      "disk",
    ]);
    await replicateToZero();
  });

  it("never lets two concurrent drops take both copies", async () => {
    const hash = await uploadReferencedText("two copies, two drops at once");
    await replicateToZero();
    const stores = (await operator.listBlobStores()).data.data;

    const answers = await Promise.all(
      stores.map((store) => operator.deleteBlobCopy(hash, store.id)),
    );

    const statuses = answers.map((answer) => answer.status).sort();
    for (const answer of answers) {
      expect([200, 409]).toContain(answer.status);
      if (answer.status === 409) {
        expect(answer.error?.error.code).toBe("copies_below_minimum");
      }
    }
    expect(statuses).toContain(200);
    expect(
      (await client.listBlobCopies(hash)).data.data.length,
    ).toBeGreaterThanOrEqual(1);
    expect((await client.downloadBlob(hash)).status).toBe(200);
    await replicateToZero();
  });

  it("answers the drop door's refusals in their order", async () => {
    const hash = await uploadReferencedText("dropped in the door's order");
    await replicateToZero();
    const stores = (await operator.listBlobStores()).data.data;
    const s3 = stores.find((store) => store.kind === "s3")!;
    const base = bootEnv("MARFA_API_URL");
    const drop = (path: string, key?: string) =>
      fetch(`${base}/blobs/${path}`, {
        method: "DELETE",
        headers: key === undefined ? {} : { Authorization: `Bearer ${key}` },
      });
    const code = async (response: Response) =>
      ((await response.json()) as { error: { code: string } }).error.code;
    const malformed = "not-a-hash";
    const unregistered = `sha256:${"0".repeat(64)}`;
    const managementKey = process.env.MARFA_MANAGEMENT_KEY!;
    const working = await client.deleteBlobCopy(malformed, "no-such-store");

    const anonymous = await drop(`${malformed}/copies/no-such-store`);
    expect(anonymous.status).toBe(401);
    expect(await code(anonymous)).toBe("unauthorized");
    expect(working.status).toBe(403);
    expect(working.error?.error.code).toBe("forbidden");

    const bad = await drop(`${malformed}/copies/${s3.id}`, managementKey);
    expect(bad.status).toBe(400);
    expect(await code(bad)).toBe("validation_error");
    const unknownBlob = await drop(
      `${unregistered}/copies/no-such-store`,
      managementKey,
    );
    expect(unknownBlob.status).toBe(404);
    expect(await code(unknownBlob)).toBe("blob_not_found");
    const unknownStore = await drop(
      `${hash}/copies/no-such-store`,
      managementKey,
    );
    expect(unknownStore.status).toBe(404);
    expect(await code(unknownStore)).toBe("blob_copy_not_found");

    // The witness for all of them: the copy is still there, and the same
    // door drops it under the blob's hash.
    expect(kinds((await client.listBlobCopies(hash)).data.data)).toEqual([
      "disk",
      "s3",
    ]);
    const dropped = await drop(`${hash}/copies/${s3.id}`, managementKey);
    expect(dropped.status).toBe(200);
    expect(kinds((await client.listBlobCopies(hash)).data.data)).toEqual([
      "disk",
    ]);
    const disk = stores.find((store) => store.kind === "disk")!;
    const last = await drop(`${hash}/copies/${disk.id}`, managementKey);
    expect(last.status).toBe(409);
    expect(await code(last)).toBe("copies_below_minimum");
    await replicateToZero();
  });
});
