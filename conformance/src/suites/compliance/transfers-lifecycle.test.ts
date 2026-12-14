import { afterAll, beforeAll, describe, expect, it } from "vitest";
import { MarfaClient } from "../../client/api.js";
import {
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  type FreshServer,
} from "../../utils/fresh-server.js";
import { expectMatchesSchema } from "../../utils/openapi.js";
import { controlRequest } from "../../utils/control-request.js";
import {
  bookType,
  clientOf,
  countItems,
  HOLD,
  itemsOf,
  settled,
  sourceOf,
  start,
  upload,
  writerOf,
} from "../../utils/transfers.js";

// A server of its own: a restart, a held runner and a moved clock reach every transfer on the instance.
let server: FreshServer;
let client: MarfaClient;
let book: string;
let counter = 0;

const name = (label: string): string => `${label}-${String((counter += 1))}`;
const ROWS = 40;
// An item page holds up to 5000 records, so a second write needs more than that.
const MORE_THAN_A_PAGE = 5200;
const MORE_THAN_TWO_PAGES = 10200;

function many(rows: number): string {
  const lines = ["ID,Title"];
  for (let at = 1; at <= rows; at++)
    lines.push(`${String(at)},Book ${String(at)}`);
  return `${lines.join("\n")}\n`;
}

const items = (as: string) => ({ type: book, name: as, match_key: "ID" });

beforeAll(async () => {
  server = await bootFreshServer("transfers-lifecycle");
  client = clientOf(server);
  book = await bookType(client, "xfer-life");
}, 2 * FRESH_SERVER_TIMEOUT_MS);

afterAll(async () => {
  await server.stop();
}, 2 * FRESH_SERVER_TIMEOUT_MS);

describe("a transfer the server stops on", () => {
  it("is failed with its in-flight records unsettled when the server is killed while it writes, and a previewed one is expired", async ({
    signal,
  }) => {
    const as = name("killed");
    const previewed = await start(client, {
      ...items(name("waiting")),
      content: many(3),
      format: "csv",
    });
    await settled(client, previewed.id, ["previewed"], signal);

    // A write's progress is saved once, before it is sent and carrying the write before it, so a result is on record only once a later write has been marked.
    await server.setFault(`${HOLD.betweenWrites}=3`);
    const writing = await start(client, {
      ...items(as),
      content: many(MORE_THAN_TWO_PAGES),
      format: "csv",
      confirm: true,
    });
    await server.waitForHold(HOLD.betweenWrites, signal);
    expect((await client.getTransfer(writing.id)).data.phase).toBe("writing");

    await server.restart({ signal: "SIGKILL" });
    client = clientOf(server);

    const failed = await client.getTransfer(writing.id);
    expect(failed.data.phase).toBe("failed");
    expect(failed.data.error?.code).toBeDefined();
    expect(failed.data.report?.saved).toBe(true);
    expect(failed.data.report?.complete).toBe(false);
    const saved = await countItems(client, book, sourceOf(book, as));
    const report = failed.data.report!;
    expect(report.created! + report.totals!.unsettled).toBeGreaterThanOrEqual(
      saved,
    );
    expect(report.not_attempted).toBeLessThanOrEqual(
      MORE_THAN_TWO_PAGES - saved,
    );
    expect(report.created).toBeGreaterThan(0);
    expect(report.unsettled!.length).toBeGreaterThan(0);

    const expired = await client.getTransfer(previewed.id);
    expect(expired.data.phase).toBe("expired");
    expect((await client.confirmTransfer(previewed.id)).status).toBe(409);
  });

  it("is failed with server_stopped and nothing saved when the server is killed while it is confirmed and queued", async ({
    signal,
  }) => {
    const as = name("queued-killed");
    const previewed = await start(client, {
      ...items(as),
      content: many(ROWS),
      format: "csv",
    });
    const listed = await settled(client, previewed.id, ["previewed"], signal);
    expect(listed.preview?.records_total).toBe(ROWS);

    await server.setFault(HOLD.claimed);
    const ahead = await start(client, {
      ...items(name("ahead")),
      content: many(ROWS),
      format: "csv",
    });
    await server.waitForHold(HOLD.claimed, signal);
    expect((await client.confirmTransfer(previewed.id)).status).toBe(202);
    expect((await client.getTransfer(previewed.id)).data.phase).toBe("queued");
    expect((await client.getTransfer(ahead.id)).data.phase).toBe("reading");

    await server.restart({ signal: "SIGKILL" });
    client = clientOf(server);

    const failed = (await client.getTransfer(previewed.id)).data;
    expect(failed.phase).toBe("failed");
    expect(failed.error?.code).toBe("server_stopped");
    expect(failed.report?.saved).toBe(false);
    expect(failed.report?.complete).toBe(false);
    expect(failed.report?.not_attempted).toBe(ROWS);
    expect(failed.report?.stopped).toEqual(expect.any(String));
    expect(await itemsOf(client, book, sourceOf(book, as))).toEqual([]);
  });

  it("is failed with server_stopped and not read again when the server is killed while it reads, and an import not yet read goes on", async ({
    signal,
  }) => {
    await server.setFault(HOLD.claimed);
    const reading = await start(client, {
      ...items(name("reading-killed")),
      content: many(ROWS),
      format: "csv",
    });
    await server.waitForHold(HOLD.claimed, signal);
    const behind = await start(client, {
      ...items(name("behind")),
      content: many(ROWS),
      format: "csv",
    });
    expect((await client.getTransfer(reading.id)).data.phase).toBe("reading");
    expect((await client.getTransfer(behind.id)).data.phase).toBe("queued");

    await server.restart({ signal: "SIGKILL" });
    client = clientOf(server);

    const read = (await client.getTransfer(reading.id)).data;
    expect(read.phase).toBe("failed");
    expect(read.error?.code).toBe("server_stopped");
    expect(read.report?.saved).toBe(false);
    expect(read.report?.stopped).toEqual(expect.any(String));
    expect(
      (await settled(client, behind.id, ["previewed"], signal)).phase,
    ).toBe("previewed");
    expect((await client.getTransfer(reading.id)).data.phase).toBe("failed");
    await client.cancelTransfer(behind.id);
  });

  it("ends a transfer failed with its last write unsettled when the server fails while it writes", async ({
    signal,
  }) => {
    const as = name("panicked");
    await server.setFault("fail:transfer:feed=2");
    const writing = await start(client, {
      ...items(as),
      content: many(MORE_THAN_A_PAGE),
      format: "csv",
      confirm: true,
    });
    const failed = await settled(client, writing.id, ["failed"], signal);
    await server.clearFault("fail:transfer:feed");

    expect(failed.error?.code).toBe("transfer_stopped");
    const report = failed.report!;
    expect(report.saved).toBe(true);
    expect(report.complete).toBe(false);
    expect(report.stopped).toEqual(expect.any(String));
    expect(report.created).toBeGreaterThan(0);
    expect(report.unsettled!.length).toBeGreaterThan(0);
    const saved = await countItems(client, book, sourceOf(book, as));
    expect(report.created! + report.totals!.unsettled).toBeGreaterThanOrEqual(
      saved,
    );
    expect(report.not_attempted).toBeLessThanOrEqual(MORE_THAN_A_PAGE - saved);
  });

  it("ends a transfer canceled while it reads, and one canceled while it writes, as canceled when the server is killed before they end", async ({
    signal,
  }) => {
    const askedWhile = async (
      hold: string,
      label: string,
      confirm: boolean,
    ): Promise<string> => {
      await server.setFault(hold);
      const made = await start(client, {
        ...items(name(label)),
        content: many(ROWS),
        format: "csv",
        confirm,
      });
      await server.waitForHold(hold, signal);
      client.cancelTransfer(made.id).catch(() => undefined);
      await new Promise((again) => setTimeout(again, 500));
      await server.restart({ signal: "SIGKILL" });
      client = clientOf(server);
      return made.id;
    };
    const reading = await askedWhile(HOLD.claimed, "cancel-kill-read", false);
    const writing = await askedWhile(
      HOLD.betweenWrites,
      "cancel-kill-write",
      true,
    );
    const read = (await client.getTransfer(reading)).data;
    expect(read.phase).toBe("canceled");
    expect(read.report?.saved).toBe(false);
    const wrote = (await client.getTransfer(writing)).data;
    expect(wrote.phase).toBe("canceled");
    expect(wrote.error).toBeUndefined();
    expect(wrote.report?.stopped).toEqual(expect.any(String));
  });

  it("is failed with server_stopped when the server stops while it writes, and what was saved stands", async ({
    signal,
  }) => {
    const as = name("stopped");
    await server.setFault(HOLD.betweenWrites);
    const writing = await start(client, {
      ...items(as),
      content: many(ROWS),
      format: "csv",
      confirm: true,
    });
    await server.waitForHold(HOLD.betweenWrites, signal);
    await server.restart();
    client = clientOf(server);
    const ended = await client.getTransfer(writing.id);
    expect(ended.data.phase).toBe("failed");
    expect(ended.data.error?.code).toBe("server_stopped");
    expect(ended.data.report?.not_attempted).toBeGreaterThan(0);
    expect(ended.data.report?.stopped).toEqual(expect.any(String));
  });
});

describe("a transfer whose credential changes", () => {
  it("sends nothing more once its key is revoked while it writes, and no other credential reads it", async ({
    signal,
  }) => {
    const as = name("revoked");
    const minted = await controlRequest(server.controlSocket, "/keys", {
      method: "POST",
      body: {
        label: "transfer-revoked",
        source: "transfer-revoked",
        type_permissions: { [book]: "write" },
        edge_permissions: {},
        metadata_permissions: {},
        permissions: [],
      },
    });
    expect(minted.status, JSON.stringify(minted.body)).toBe(201);
    const own = new MarfaClient({
      baseUrl: server.apiUrl,
      apiKey: minted.body.key as string,
    });

    await server.setFault(HOLD.betweenWrites);
    const made = await start(own, {
      ...items(as),
      content: many(ROWS),
      format: "csv",
      confirm: true,
    });
    await server.waitForHold(HOLD.betweenWrites, signal);
    const revoked = await new MarfaClient({
      baseUrl: server.apiUrl,
      apiKey: server.managementKey,
    }).revokeKey(minted.body.id as string);
    expect(revoked.ok).toBe(true);
    await server.clearFault(HOLD.betweenWrites);

    // Only the key that started a transfer reads it, and that key is gone, so the transfer is seen only through what it saved.
    expect((await own.getTransfer(made.id)).status).toBe(401);
    expect((await client.getTransfer(made.id)).status).toBe(404);
    expect((await maintainer().cancelTransfer(made.id)).status).toBe(200);
    expect(await itemsOf(client, book, sourceOf(book, as))).toEqual([]);
  });
});

const maintainer = (): MarfaClient =>
  new MarfaClient({ baseUrl: server.apiUrl, apiKey: server.managementKey });

describe("canceling a transfer", () => {
  it("sends no more of a writing transfer and leaves what was saved, then answers a cancel of an ended transfer with it unchanged", async ({
    signal,
  }) => {
    const as = name("canceled");
    await server.setFault(HOLD.betweenWrites);
    const made = await start(client, {
      ...items(as),
      content: many(ROWS),
      format: "csv",
      confirm: true,
    });
    await server.waitForHold(HOLD.betweenWrites, signal);
    const canceling = client.cancelTransfer(made.id);
    await server.clearFault(HOLD.betweenWrites);
    const answer = await canceling;
    expect(answer.status).toBe(200);
    expect(answer.data.phase).toBe("canceled");
    expect(answer.data.report?.not_attempted).toBeGreaterThan(0);
    const saved = await itemsOf(client, book, sourceOf(book, as));
    expect(saved.length).toBeLessThan(ROWS);

    const again = await client.cancelTransfer(made.id);
    expect(again.status).toBe(200);
    expect(again.data.phase).toBe("canceled");
  });

  it("cancels a previewed transfer without saving anything", async ({
    signal,
  }) => {
    const as = name("cancel-preview");
    const made = await start(client, {
      ...items(as),
      content: many(3),
      format: "csv",
    });
    await settled(client, made.id, ["previewed"], signal);
    const answer = await client.cancelTransfer(made.id);
    expect(answer.data.phase).toBe("canceled");
    await expectMatchesSchema(
      "POST",
      "/transfers/{id}/cancel",
      200,
      answer.data,
    );
    expect(answer.data.report?.saved).toBe(false);
    expect(await itemsOf(client, book, sourceOf(book, as))).toEqual([]);
  });

  it("ends a transfer canceled while it reads its file, and never answers previewed", async ({
    signal,
  }) => {
    await server.setFault(HOLD.claimed);
    const made = await start(client, {
      ...items(name("cancel-read")),
      content: many(2),
      format: "csv",
    });
    await server.waitForHold(HOLD.claimed, signal);
    expect((await client.getTransfer(made.id)).data.phase).toBe("reading");
    const canceling = client.cancelTransfer(made.id);
    await server.clearFault(HOLD.claimed);
    const answer = await canceling;
    expect(answer.status).toBe(200);
    expect(answer.data.phase).toBe("canceled");
    await new Promise((again) => setTimeout(again, 500));
    const after = await client.getTransfer(made.id);
    expect(after.data.phase).toBe("canceled");
  });

  it("stops a writing transfer without sending a write whose progress could not be saved, and says why", async ({
    signal,
  }) => {
    const as = name("progress");
    await server.setFault(HOLD.betweenWrites);
    const made = await start(client, {
      ...items(as),
      content: many(ROWS),
      format: "csv",
      confirm: true,
    });
    await server.waitForHold(HOLD.betweenWrites, signal);
    await server.setFault("fail:transfer:progress");
    await server.clearFault(HOLD.betweenWrites);
    const ended = await settled(client, made.id, ["failed"], signal);
    await server.clearFault("fail:transfer:progress");
    expect(ended.error?.code).toBe("progress_not_saved");
    expect(ended.report?.stopped).toEqual(expect.any(String));
    expect(await itemsOf(client, book, sourceOf(book, as))).toEqual([]);
  });
});

describe("a transfer whose end cannot be saved", () => {
  it("stays open, and no other transfer is taken until its end is saved", async ({
    signal,
  }) => {
    await server.setFault("fail:transfer:end");
    const first = await start(client, {
      ...items(name("end")),
      content: many(2),
      format: "csv",
      confirm: true,
    });
    await new Promise((again) => setTimeout(again, 1000));
    expect((await client.getTransfer(first.id)).data.phase).toBe("writing");
    const behind = await start(client, {
      ...items(name("end")),
      content: many(2),
      format: "csv",
    });
    const ended = await settled(client, first.id, ["completed"], signal);
    expect(ended.finished_at).toEqual(expect.any(String));
    await settled(client, behind.id, ["previewed"], signal);
    await client.cancelTransfer(behind.id);
    await server.clearFault("fail:transfer:end");
  });
});

describe("the transfers a server holds", () => {
  it("runs one transfer at a time and leaves the rest queued, and refuses a fifth open transfer with 409 transfer_limit_reached", async ({
    signal,
  }) => {
    // One key holds at most two open transfers, so the four are split between two keys.
    const other = (await writerOf(server, client, name("queued-other"))).client;
    await server.setFault(HOLD.claimed);
    const first = await start(client, {
      ...items(name("q")),
      content: many(2),
      format: "csv",
    });
    await server.waitForHold(HOLD.claimed, signal);
    const second = await start(client, {
      ...items(name("q")),
      content: many(2),
      format: "csv",
    });
    const third = await start(other, {
      ...items(name("q")),
      content: many(2),
      format: "csv",
    });
    const fourth = await start(other, {
      ...items(name("q")),
      content: many(2),
      format: "csv",
    });
    expect((await client.getTransfer(first.id)).data.phase).toBe("reading");
    for (const [holder, waiting] of [
      [client, second],
      [other, third],
      [other, fourth],
    ] as const) {
      expect((await holder.getTransfer(waiting.id)).data.phase).toBe("queued");
    }

    const fifth = (await writerOf(server, client, name("queued-fifth"))).client;
    const refused = await fifth.createTransfer({
      ...items(name("q")),
      content: many(2),
      format: "csv",
    });
    expect(refused.status).toBe(409);
    expect(refused.error?.error.code).toBe("transfer_limit_reached");

    await server.clearFault(HOLD.claimed);
    for (const [holder, open] of [
      [client, first],
      [client, second],
      [other, third],
      [other, fourth],
    ] as const) {
      await settled(holder, open.id, ["previewed"], signal);
      expect((await holder.cancelTransfer(open.id)).data.phase).toBe(
        "canceled",
      );
    }
    const after = await fifth.createTransfer({
      ...items(name("q")),
      content: many(2),
      format: "csv",
    });
    expect(after.status).toBe(202);
    await fifth.cancelTransfer(after.data.id);
  });

  it("refuses a start that would take the files of open transfers past 128 MiB with 409 transfer_limit_reached", async () => {
    const MIB = 1024 * 1024;
    const filled = (tag: string, bytes: number): Buffer => {
      const line = `${tag},${"x".repeat(60)}\n`;
      return Buffer.from(
        `ID,Title\n${line.repeat(Math.ceil(bytes / line.length))}`,
      );
    };
    // One key holds at most two open transfers, so each start has a key of its own.
    const holders: MarfaClient[] = [];
    for (const tag of ["a", "b", "c", "d"])
      holders.push((await writerOf(server, client, name(`cap-${tag}`))).client);
    await server.setFault(HOLD.claimed);
    const open: [MarfaClient, string][] = [];
    for (const [at, tag] of ["a", "b", "c"].entries()) {
      const holder = holders[at]!;
      const blob = await upload(holder, filled(tag, 40 * MIB));
      const made = await start(holder, {
        ...items(name("cap")),
        blob,
        format: "csv",
      });
      open.push([holder, made.id]);
    }
    const last = holders[3]!;
    const refused = await last.createTransfer({
      ...items(name("cap")),
      blob: await upload(last, filled("d", 16 * MIB)),
      format: "csv",
    });
    expect(refused.status).toBe(409);
    expect(refused.error?.error.code).toBe("transfer_limit_reached");

    // The witness: a smaller file still fits under the cap.
    const small = await start(last, {
      ...items(name("cap")),
      content: many(2),
      format: "csv",
    });
    open.push([last, small.id]);
    await server.clearFault(HOLD.claimed);
    for (const [holder, id] of open) {
      await holder.cancelTransfer(id);
    }
  });

  it("expires a preview nobody confirms or reads for 30 minutes, and refuses its confirm", async ({
    signal,
  }) => {
    const made = await start(client, {
      ...items(name("idle")),
      content: many(2),
      format: "csv",
    });
    await settled(client, made.id, ["previewed"], signal);
    await server.advanceClock(31 * 60_000);
    const gone = await client.getTransfer(made.id);
    expect(gone.data.phase).toBe("expired");
    const refused = await client.confirmTransfer(made.id);
    expect(refused.status).toBe(409);
    expect(refused.error?.error.code).toBe("transfer_not_previewed");
  });

  it("keeps a preview open while it is read", async ({ signal }) => {
    const made = await start(client, {
      ...items(name("read")),
      content: many(2),
      format: "csv",
    });
    await settled(client, made.id, ["previewed"], signal);
    await server.advanceClock(20 * 60_000);
    expect((await client.getTransfer(made.id)).data.phase).toBe("previewed");
    await server.advanceClock(20 * 60_000);
    expect((await client.getTransfer(made.id)).data.phase).toBe("previewed");
    await client.cancelTransfer(made.id);
  });
});

describe("the file a transfer holds", () => {
  it("keeps a blob a transfer reads from being purged while the transfer is open", async ({
    signal,
  }) => {
    const orphans = async (): Promise<string[]> => {
      const listed = await new MarfaClient({
        baseUrl: server.apiUrl,
        apiKey: server.managementKey,
      }).listBlobOrphans();
      expect(listed.status).toBe(200);
      return (listed.data as unknown as { data: { hash: string }[] }).data.map(
        (row) => row.hash,
      );
    };
    const named = await upload(client, many(3));
    const unnamed = await upload(client, many(4));
    const made = await start(client, {
      ...items(name("held")),
      blob: named,
      format: "csv",
    });
    await settled(client, made.id, ["previewed"], signal);
    // The witness: a file no transfer names is listed as an orphan once the sweep has run.
    const swept = await new MarfaClient({
      baseUrl: server.apiUrl,
      apiKey: server.managementKey,
    }).runHousekeeping("blob-orphans");
    expect(swept.status, JSON.stringify(swept.error)).toBeLessThan(300);
    const listed = await orphans();
    expect(listed).toContain(unnamed);
    expect(listed).not.toContain(named);
    await client.cancelTransfer(made.id);
  });
});
