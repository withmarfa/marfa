import { createHash } from "node:crypto";
import { afterAll, beforeAll, describe, expect, it } from "vitest";
import { MarfaClient } from "../../client/api.js";
import type { TransferStatus } from "../../client/types.js";
import { controlRequest } from "../../utils/control-request.js";
import {
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  type FreshServer,
} from "../../utils/fresh-server.js";
import { pollUntil } from "../../utils/wait.js";
import {
  bookType,
  clientOf,
  endedExport,
  exported,
  HOLD,
  settled,
  start,
  startExport,
} from "../../utils/transfers.js";

// A server of its own: a held runner, a revoked key, a restart and a moved clock reach every transfer on the instance.
let server: FreshServer;
let client: MarfaClient;
let book: string;

// An item page of an export holds 500 records, so a third page needs more than a thousand.
const ITEMS = 1100;
const FIRST_PAGE = 500;
const SECOND_PAGE = 2;

const maintainer = (): MarfaClient =>
  new MarfaClient({ baseUrl: server.apiUrl, apiKey: server.managementKey });

async function fill(): Promise<void> {
  for (let written = 0; written < ITEMS; written += 500) {
    const page = await client.bulkItems({
      items: Array.from(
        { length: Math.min(500, ITEMS - written) },
        (_, at) => ({
          type: book,
          properties: { title: `Book ${String(written + at)}` },
        }),
      ),
      mode: "create_only",
    });
    expect(page.status, JSON.stringify(page.error)).toBe(200);
  }
}

const pausedAtSecondPage = (): Promise<void> =>
  server.setFault(`${HOLD.betweenPages}=${String(SECOND_PAGE)}`);

beforeAll(async () => {
  server = await bootFreshServer("transfers-export-lifecycle");
  client = clientOf(server);
  book = await bookType(client, "xfer-export-life");
  await fill();
}, 2 * FRESH_SERVER_TIMEOUT_MS);

afterAll(async () => {
  await server.stop();
}, 2 * FRESH_SERVER_TIMEOUT_MS);

describe("an export while it reads", () => {
  it("shows the records read while it reads and cancels with no file", async ({
    signal,
  }) => {
    await pausedAtSecondPage();
    const made = await startExport(client, { type: book, format: "csv" });
    await server.waitForHold(HOLD.betweenPages, signal);

    const reading = await client.getExport(made.id);
    expect(reading.data.phase).toBe("reading");
    expect(reading.data.progress.records).toBe(FIRST_PAGE);
    expect(reading.data.report).toBeUndefined();
    const early = await client.getTransferFile(made.id);
    expect(early.status).toBe(404);
    expect(early.error?.error.code).toBe("transfer_file_not_found");

    const canceling = client.cancelExport(made.id);
    await server.clearFault(HOLD.betweenPages);
    const answer = await canceling;
    expect(answer.status).toBe(200);
    expect(answer.data.phase).toBe("canceled");
    const file = await client.getTransferFile(made.id);
    expect(file.status).toBe(404);
    expect(file.error?.error.code).toBe("transfer_file_not_found");

    // The witness: the same export, left alone, ends with a file.
    const whole = await exported(client, { type: book, format: "csv" }, signal);
    expect(whole.transfer.report?.records).toBe(ITEMS);
  });

  it("reads no more once its key is revoked, and keeps no file", async ({
    signal,
  }) => {
    const minted = await controlRequest(server.controlSocket, "/keys", {
      method: "POST",
      body: {
        label: "export-revoked",
        source: "export-revoked",
        type_permissions: { [book]: "read" },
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
    await pausedAtSecondPage();
    const made = await startExport(own, { type: book, format: "jsonl" });
    await server.waitForHold(HOLD.betweenPages, signal);
    const reading = await own.getExport(made.id);
    expect(reading.data.phase).toBe("reading");
    expect(reading.data.progress.records).toBe(FIRST_PAGE);
    expect((await maintainer().revokeKey(minted.body.id as string)).ok).toBe(
      true,
    );
    // Another export waits behind this one, so once it ends this one has.
    const behind = await startExport(client, { type: book, format: "csv" });
    await server.clearFault(HOLD.betweenPages);
    expect((await own.getExport(made.id)).status).toBe(401);
    const witness = await endedExport(client, behind.id, signal);
    expect(witness.phase).toBe("completed");

    // Nobody else may read the transfer, and the export has ended, so a maintainer's cancel changes nothing and answers it.
    const ended = (await maintainer().cancelExport<TransferStatus>(made.id))
      .data;
    expect(ended.phase).toBe("failed");
    expect(ended.error?.code).toBe("credential_revoked");
    expect(ended.progress.records).toBe(FIRST_PAGE);
    expect((await maintainer().getTransferFile(made.id)).status).toBe(404);
  });

  it("fails an export whose view is removed while it reads, with no file", async ({
    signal,
  }) => {
    const view = await client.createView({
      title: "Removed while read",
      query: { types: [book] },
    });
    expect(view.status, JSON.stringify(view.error)).toBe(201);
    await pausedAtSecondPage();
    const made = await startExport(client, {
      view: view.data.item.id,
      format: "csv",
    });
    await server.waitForHold(HOLD.betweenPages, signal);
    expect((await client.deleteView(view.data.item.id)).ok).toBe(true);
    await server.clearFault(HOLD.betweenPages);

    const ended = await endedExport(client, made.id, signal);
    expect(ended.phase).toBe("failed");
    expect(ended.error?.code).toEqual(expect.any(String));
    expect((await client.getTransferFile(made.id)).status).toBe(404);
  });

  it("fails an export whose table is removed while its rows are read, with no file", async ({
    signal,
  }) => {
    const id = "user.xfer-export-table";
    const fields = { title: { type: "string" as const } };
    const registered = await client.registerType({
      id,
      fields,
      tables: { steps: { columns: { count: { type: "integer" } } } },
    } as never);
    expect(registered.status, JSON.stringify(registered.error)).toBe(201);
    const made = await client.bulkItems({
      items: [{ type: id, properties: { title: "Host" } }],
      mode: "create_only",
    });
    expect(made.status, JSON.stringify(made.error)).toBe(200);
    const [host] = (await client.listItems({ type: id })).data.data;
    // A page of rows holds 1000, so a second page needs more.
    for (let written = 0; written < 1100; written += 550) {
      const rows = await client.writeRows(host!.id, "steps", {
        operations: Array.from({ length: 550 }, (_, at) => ({
          op: "put",
          values: { count: written + at },
        })),
      });
      expect(rows.status, JSON.stringify(rows.error)).toBe(200);
    }
    await pausedAtSecondPage();
    const started = await startExport(client, {
      item: host!.id,
      table: "steps",
      format: "csv",
    });
    await server.waitForHold(HOLD.betweenPages, signal);
    const removed = await client.replaceType(id, { id, fields }, true);
    expect(removed.status, JSON.stringify(removed.error)).toBe(200);
    await server.clearFault(HOLD.betweenPages);

    const ended = await endedExport(client, started.id, signal);
    expect(ended.phase).toBe("failed");
    expect(ended.error?.code).toEqual(expect.any(String));
    expect((await client.getTransferFile(started.id)).status).toBe(404);
  });
});

describe("an export the server stops on", () => {
  it("is failed with server_stopped when the server stops while it reads", async ({
    signal,
  }) => {
    await pausedAtSecondPage();
    const made = await startExport(client, { type: book, format: "csv" });
    await server.waitForHold(HOLD.betweenPages, signal);
    await server.restart();
    client = clientOf(server);

    const ended = await client.getExport(made.id);
    expect(ended.data.phase).toBe("failed");
    expect(ended.data.error?.code).toBe("server_stopped");
    expect((await client.getTransferFile(made.id)).status).toBe(404);
  });

  it("is failed with no file when the server is killed while it reads", async ({
    signal,
  }) => {
    await pausedAtSecondPage();
    const made = await startExport(client, { type: book, format: "csv" });
    await server.waitForHold(HOLD.betweenPages, signal);
    await server.restart({ signal: "SIGKILL" });
    client = clientOf(server);

    const ended = await client.getExport(made.id);
    expect(ended.data.phase).toBe("failed");
    const file = await client.getTransferFile(made.id);
    expect(file.status).toBe(404);
    expect(file.error?.error.code).toBe("transfer_file_not_found");
  });
});

describe("the file an export holds", () => {
  it("keeps the file while its transfer is kept and releases it when the transfer is removed", async ({
    signal,
  }) => {
    const orphans = async (): Promise<string[]> => {
      const listed = await maintainer().listBlobOrphans();
      expect(listed.status).toBe(200);
      return (listed.data as unknown as { data: { hash: string }[] }).data.map(
        (row) => row.hash,
      );
    };
    // A scheduled run falls due once the clock moves, and a job runs one at a time.
    const sweep = async (job: string): Promise<void> => {
      await pollUntil(
        `a run of ${job} to start`,
        async () => {
          const ran = await maintainer().runHousekeeping(job);
          if (ran.status === 409) return undefined;
          expect(ran.status, JSON.stringify(ran.error)).toBeLessThan(300);
          return true;
        },
        signal,
      );
    };
    const { transfer, text } = await exported(
      client,
      { type: book, format: "csv" },
      signal,
    );
    const hash = `sha256:${createHash("sha256")
      .update(Buffer.from(text ?? ""))
      .digest("hex")}`;

    await server.advanceClock(6 * 24 * 60 * 60_000);
    await sweep("transfer-cleanup");
    await sweep("blob-orphans");
    expect((await client.getExport(transfer.id)).status).toBe(200);
    expect((await client.getTransferFile(transfer.id)).status).toBe(200);
    expect(await orphans()).not.toContain(hash);
    expect((await maintainer().downloadBlob(hash)).status).toBe(200);

    await server.advanceClock(2 * 24 * 60 * 60_000);
    await sweep("transfer-cleanup");
    await sweep("blob-orphans");
    expect((await client.getExport(transfer.id)).status).toBe(404);
    expect((await client.getTransferFile(transfer.id)).status).toBe(404);
    // The grace is 0, so a run purges what an earlier run reported, and the scheduler may run in between: the file is released once it is reported or already purged.
    await pollUntil(
      "the file of the removed transfer to be reported or purged",
      async () => {
        if ((await orphans()).includes(hash)) return true;
        if ((await maintainer().downloadBlob(hash)).status === 404) return true;
        await sweep("blob-orphans");
        return undefined;
      },
      signal,
    );
  });
});

describe("an export among other transfers", () => {
  it("stays queued behind a running transfer and runs once it ends", async ({
    signal,
  }) => {
    await server.setFault(HOLD.claimed);
    const running = await start(client, {
      type: book,
      name: "export-queue",
      match_key: "ID",
      content: "ID,Title\n1,One\n",
      format: "csv",
    });
    await server.waitForHold(HOLD.claimed, signal);
    const behind = await startExport(client, { type: book, format: "jsonl" });
    expect((await client.getExport(behind.id)).data.phase).toBe("queued");

    await server.clearFault(HOLD.claimed);
    await settled(client, running.id, ["previewed"], signal);
    const ended = await endedExport(client, behind.id, signal);
    expect(ended.phase).toBe("completed");
    await client.cancelTransfer(running.id);
  });
});
