import { randomUUID } from "node:crypto";
import { existsSync, mkdirSync, rmSync } from "node:fs";
import { join } from "node:path";
import { afterAll, beforeAll, expect, it } from "vitest";
import {
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  type FreshServer,
} from "../../utils/fresh-server.js";
import { tempFolder } from "../../utils/temp-folder.js";
import { Cli, requireBinary } from "./harness.js";

interface Health {
  sign_ins: {
    sign_in: { id: string };
    copies: {
      folder_store_id: string;
      first_sync_waiting: boolean;
      problems: { code: string; count: number }[];
    }[];
  }[];
  totals: { problems: { code: string; count: number }[] };
}
interface Removed {
  removed: boolean;
  folder: string;
  copy: string | null;
  report: "withdrawn" | "none" | "kept";
  report_kept: string | null;
}

// The server is restarted by a test, so each run of a test reads its address and socket afresh.
let server: FreshServer;
let writerKey: { id: string; key: string };
const dirs = tempFolder("marfa-cli-copy-report-");
const local = () =>
  new Cli(requireBinary(), server.apiUrl, undefined, server.controlSocket);
const writer = () => new Cli(requireBinary(), server.apiUrl, writerKey.key);

beforeAll(async () => {
  server = await bootFreshServer("cli-folder-copy-report");
  writerKey = await mint("system.folder=write");
}, FRESH_SERVER_TIMEOUT_MS);
afterAll(async () => {
  await server?.stop();
}, FRESH_SERVER_TIMEOUT_MS);

function mint(folders: string) {
  return local().json<{ id: string; key: string }>([
    "keys",
    "create",
    "--label",
    "Copy reports",
    "--source",
    `copy-report-${randomUUID()}`,
    "--type-permission",
    folders,
    "--type-permission",
    "core.note=write",
    "--edge-permission",
    "in-folder=write",
  ]);
}

async function folder(): Promise<string> {
  const created = await writer().json<{ item: { id: string } }>([
    "folders",
    "create",
    "--title",
    `Copy reports ${randomUUID()}`,
    "--query",
    JSON.stringify({ types: ["core.note"] }),
  ]);
  return created.item.id;
}

async function follow(id: string, name = randomUUID()): Promise<string> {
  const dir = join(dirs, name);
  mkdirSync(dir, { recursive: true });
  await writer().json(["folders", "add", dir, "--folder", id, "--yes"]);
  await writer().json(["folders", "push", dir]);
  return dir;
}

async function health(id: string): Promise<Health> {
  return writer().json<Health>(["folders", "health", id]);
}

async function copiesOf(id: string, signIn = writerKey.id): Promise<string[]> {
  return (
    (await health(id)).sign_ins
      .find((group) => group.sign_in.id === signIn)
      ?.copies.map((copy) => copy.folder_store_id)
      .sort() ?? []
  );
}

async function concernsOf(id: string) {
  const attention = await local().json<{
    data: { kind: string; reference: string }[];
  }>(["attention"]);
  return attention.data.filter(
    (concern) => concern.kind === "folder" && concern.reference === id,
  );
}

it("takes a paused copy's report out of the folder's health and attention when its directory is removed, and leaves every other copy's report", async () => {
  const id = await folder();
  const paused = await follow(id);
  await follow(id);
  const reader = await mint("system.folder=read");
  const elsewhere = `elsewhere-${randomUUID()}`;
  const put = await fetch(`${server.apiUrl}/folders/${id}/status`, {
    method: "PUT",
    headers: {
      authorization: `Bearer ${reader.key}`,
      "content-type": "application/json",
    },
    body: JSON.stringify({
      folder_store_id: elsewhere,
      sequence: 1,
      last_success_at: null,
      pending_uploads: 0,
      pending_downloads: 0,
      paused_removals: 0,
      first_sync_waiting: false,
      problems: [],
    }),
  });
  expect(put.status).toBe(200);
  await writer().json(["folders", "pause", paused]);

  // The witness: the paused copy puts the folder in attention, and no other copy reports a concern.
  const before = await health(id);
  const own = before.sign_ins.find((g) => g.sign_in.id === writerKey.id)!;
  expect(own.copies).toHaveLength(2);
  const pausedCopy = own.copies.find((copy) =>
    copy.problems.some((problem) => problem.code === "paused"),
  )!;
  const otherCopy = own.copies.find((copy) => copy !== pausedCopy)!;
  expect(otherCopy).toMatchObject({ first_sync_waiting: false, problems: [] });
  expect(before.totals.problems).toEqual([{ code: "paused", count: 1 }]);
  expect(await concernsOf(id)).toHaveLength(1);

  const removed = await writer().json<Removed>(["folders", "remove", paused]);
  expect(removed).toMatchObject({
    removed: true,
    folder: id,
    copy: pausedCopy.folder_store_id,
    report: "withdrawn",
    report_kept: null,
  });
  expect(await copiesOf(id)).toEqual([otherCopy.folder_store_id]);
  expect(await copiesOf(id, reader.id)).toEqual([elsewhere]);
  expect((await health(id)).totals.problems).toEqual([]);
  expect(await concernsOf(id)).toEqual([]);
});

it("leaves only the new copy's report when a directory is removed and added again", async () => {
  const id = await folder();
  const name = randomUUID();
  const dir = await follow(id, name);
  const [first] = await copiesOf(id);
  expect(first).toBeDefined();
  const removed = await writer().json<Removed>(["folders", "remove", dir]);
  expect(removed).toMatchObject({ copy: first, report: "withdrawn" });
  await follow(id, name);
  const again = await copiesOf(id);
  expect(again).toHaveLength(1);
  expect(again[0]).not.toBe(first);
});

// A failed try can leave the server stopped mid-restart, which a retry would start from.
it(
  "removes a directory while its server is down, says its report stays and how to withdraw it, and that command withdraws it",
  { retry: 0 },
  async () => {
    const id = await folder();
    const json = await follow(id);
    const text = await follow(id);
    const copies = await copiesOf(id);
    expect(copies).toHaveLength(2);
    let removed: Removed | undefined;
    let said = "";
    await server.restart(async () => {
      removed = await writer().json<Removed>(["folders", "remove", json]);
      const plain = await writer().run(["folders", "remove", text]);
      expect(plain.code, plain.stderr).toBe(0);
      said = plain.stdout;
    });
    expect(removed).toMatchObject({ removed: true, report: "kept" });
    expect(removed!.report_kept).toBeTruthy();
    expect(existsSync(join(json, ".marfa", "core.sqlite"))).toBe(false);
    expect(existsSync(join(text, ".marfa", "core.sqlite"))).toBe(false);
    const textCopy = copies.find((copy) => copy !== removed!.copy)!;
    expect(said).toContain(`marfa folders withdraw ${id} ${textCopy}`);

    expect(await copiesOf(id)).toEqual(copies);
    expect(
      await writer().json(["folders", "withdraw", id, removed!.copy!]),
    ).toEqual({ ok: true, remaining: 0 });
    expect(await copiesOf(id)).toEqual([textCopy]);
    expect(await local().json(["folders", "withdraw", id, textCopy])).toEqual({
      ok: true,
      remaining: 0,
    });
    expect(await copiesOf(id)).toEqual([]);
  },
);

it("says a removed copy's report stays while another sign-in's report of it remains", async () => {
  const id = await folder();
  const reader = await mint("system.folder=read");
  const remover = writer().as(reader.key);
  const json = join(dirs, randomUUID());
  const text = join(dirs, randomUUID());
  for (const dir of [json, text]) {
    mkdirSync(dir, { recursive: true });
    await remover.json(["folders", "add", dir, "--folder", id, "--yes"]);
    await remover.json(["folders", "push", dir]);
  }
  const copies = await copiesOf(id, reader.id);
  expect(copies).toHaveLength(2);
  for (const copy of copies) {
    const put = await fetch(`${server.apiUrl}/folders/${id}/status`, {
      method: "PUT",
      headers: {
        authorization: `Bearer ${writerKey.key}`,
        "content-type": "application/json",
      },
      body: JSON.stringify({
        folder_store_id: copy,
        sequence: 1,
        last_success_at: null,
        pending_uploads: 0,
        pending_downloads: 0,
        paused_removals: 0,
        first_sync_waiting: false,
        problems: [],
      }),
    });
    expect(put.status).toBe(200);
  }

  const removed = await remover.json<Removed>(["folders", "remove", json]);
  expect(removed).toMatchObject({ removed: true, folder: id, report: "kept" });
  expect(removed.report_kept).toContain(
    "another sign-in's report of it remains",
  );
  const plain = await remover.run(["folders", "remove", text]);
  expect(plain.code, plain.stderr).toBe(0);
  const textCopy = copies.find((copy) => copy !== removed.copy)!;
  expect(plain.stdout).toContain(`marfa folders withdraw ${id} ${textCopy}`);
  expect(await copiesOf(id, reader.id)).toEqual([]);
  expect(await copiesOf(id)).toEqual(copies);
  expect(await writer().json(["folders", "withdraw", id, textCopy])).toEqual({
    ok: true,
    remaining: 0,
  });
});

it("names the withdraw command for the copy of a deleted directory taken off the registry", async () => {
  const id = await folder();
  const json = await follow(id);
  const text = await follow(id);
  const copies = await copiesOf(id);
  expect(copies).toHaveLength(2);
  rmSync(join(json, ".marfa"), { recursive: true, force: true });

  const removed = await writer().json<
    Removed & { reason: string; copy: string }
  >(["folders", "remove", json]);
  expect(removed).toMatchObject({ removed: false, folder: id });
  expect(copies).toContain(removed.copy);
  // Any change to the registry drops an entry whose state is gone, so the second goes only now.
  rmSync(join(text, ".marfa"), { recursive: true, force: true });
  const plain = await writer().run(["folders", "remove", text]);
  expect(plain.code, plain.stderr).toBe(0);
  const textCopy = copies.find((copy) => copy !== removed.copy)!;
  expect(plain.stdout).toContain(`marfa folders withdraw ${id} ${textCopy}`);
  expect(await copiesOf(id)).toEqual(copies);
});

it("refuses a key that neither reported a copy nor writes system.folder", async () => {
  const id = await folder();
  await follow(id);
  const [copy] = await copiesOf(id);
  const reader = await mint("system.folder=read");
  const refused = await writer()
    .as(reader.key)
    .refused(["folders", "withdraw", id, copy!]);
  expect(refused.envelope.error.server?.code).toBe("forbidden");
  expect(await copiesOf(id)).toEqual([copy]);
  const missing = await writer().refused([
    "folders",
    "withdraw",
    id,
    randomUUID(),
  ]);
  expect(missing.envelope.error.server?.code).toBe("folder_copy_not_found");
});
