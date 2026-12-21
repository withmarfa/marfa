import { afterAll, beforeAll, describe, expect, it } from "vitest";
import { randomUUID } from "node:crypto";
import { readFileSync, rmSync } from "node:fs";
import {
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  type FreshServer,
} from "../../utils/fresh-server.js";
import { HOUR_MS, MINUTE_MS, movedClock } from "../../utils/moved-clock.js";
import {
  connect,
  issuerOrigin,
  registerApp,
  signIn,
  token as refresh,
} from "../../utils/signed-in.js";
import { validatorFor, type OpenApiDocument } from "../../utils/openapi.js";
import { controlRequest } from "../../utils/control-request.js";
import { parseEnvFile } from "../../utils/target.js";
import { bootServer, stopServer } from "../../../scripts/marfa-server.js";
let document: OpenApiDocument;
async function expectMatchesSchema(
  method: string,
  path: string,
  status: number,
  data: unknown,
) {
  const schema =
    document.paths[path]?.[method.toLowerCase()]?.responses?.[String(status)]
      ?.content?.["application/json"]?.schema;
  expect(schema).toBeDefined();
  const validate = validatorFor(schema, document);
  expect(validate(data), JSON.stringify(validate.errors)).toBe(true);
}

let server: FreshServer;
let clock: ReturnType<typeof movedClock>;
let origin: string;
let number = 0;
const report = {
  folder_store_id: "copy-a",
  sequence: 1,
  last_success_at: null,
  pending_uploads: 2,
  pending_downloads: 3,
  paused_removals: 1,
  first_sync_waiting: true,
  problems: [{ code: "held_file", count: 2 }],
};
interface Status {
  folder_id: string;
  sign_ins: {
    sign_in: { kind: string; id: string; name: string };
    current: boolean;
    copies: (typeof report & { received_at: string; age_seconds: number })[];
  }[];
  totals: {
    pending_uploads: number;
    pending_downloads: number;
    paused_removals: number;
    first_sync_waiting: number;
    saturated: boolean;
    problems: { code: string; count: number }[];
  };
}
interface Ack {
  accepted: boolean;
  sequence: number;
  received_at: string;
}
beforeAll(async () => {
  server = await bootFreshServer("folder-status");
  clock = movedClock(server);
  origin = await issuerOrigin(server);
  document = (await (
    await fetch(`${server.apiUrl}/openapi.json`)
  ).json()) as OpenApiDocument;
}, FRESH_SERVER_TIMEOUT_MS);
afterAll(async () => {
  await server.stop();
}, FRESH_SERVER_TIMEOUT_MS);
function call(
  method: string,
  path: string,
  body?: unknown,
  key = server.workingKey,
  cookie?: string,
): Promise<Response> {
  return fetch(`${server.apiUrl}${path}`, {
    method,
    headers: {
      ...(cookie ? { cookie } : { authorization: `Bearer ${key}` }),
      "content-type": "application/json",
      origin,
    },
    ...(body === undefined ? {} : { body: JSON.stringify(body) }),
  });
}
async function folder(): Promise<string> {
  const r = await call("POST", "/folders", { title: "Sync reports" });
  expect(r.status).toBe(201);
  return ((await r.json()) as { item: { id: string } }).item.id;
}
const NO_SUCH_ID = "01920000-0000-7000-8000-000000000000";
async function aNote(): Promise<string> {
  const r = await call("POST", "/items", {
    type: "core.note",
    properties: { body: "Not a folder" },
  });
  expect(r.status).toBe(201);
  return ((await r.json()) as { item: { id: string } }).item.id;
}
async function key(
  type_permissions: Record<string, string> = { "system.folder": "read" },
  expires_at?: string,
): Promise<{ id: string; key: string }> {
  number++;
  const r = await call("POST", "/keys", {
    label: "Sync reports",
    source: `folder-status-${number}`,
    type_permissions,
    ...(expires_at === undefined ? {} : { expires_at }),
  });
  expect(r.status).toBe(201);
  return (await r.json()) as { id: string; key: string };
}
async function put(
  id: string,
  value: unknown = report,
  bearer = server.workingKey,
): Promise<Ack> {
  const r = await call("PUT", `/folders/${id}/status`, value, bearer);
  expect(r.status).toBe(200);
  const data = (await r.json()) as Ack;
  await expectMatchesSchema("PUT", "/folders/{id}/status", 200, data);
  return data;
}
function withdraw(
  id: string,
  copy: string,
  bearer = server.workingKey,
): Promise<Response> {
  return call("DELETE", `/folders/${id}/status/${copy}`, undefined, bearer);
}
async function get(id: string): Promise<Status> {
  const r = await call("GET", `/folders/${id}/status`);
  expect(r.status).toBe(200);
  const data = (await r.json()) as Status;
  await expectMatchesSchema("GET", "/folders/{id}/status", 200, data);
  return data;
}

describe("folder sync reports", () => {
  it("lists active folder summaries with bounded pages, to the local command and a key that reads system.folder, and refuses a key that does not", async () => {
    const firstId = await folder();
    const secondId = await folder();
    const ids = new Set<string>();
    let cursor: string | null = null;
    do {
      const response = await controlRequest(
        server.controlSocket,
        `/folders?limit=1${cursor ? `&cursor=${encodeURIComponent(cursor)}` : ""}`,
      );
      expect(response.status).toBe(200);
      const page = response.body as {
        data: { id: string; title: string; created_at: string }[];
        next_cursor: string | null;
      };
      await expectMatchesSchema("GET", "/folders", 200, page);
      expect(page.data.length).toBeLessThanOrEqual(1);
      for (const row of page.data) {
        expect(Object.keys(row).sort()).toEqual(["created_at", "id", "title"]);
        expect(ids.has(row.id)).toBe(false);
        ids.add(row.id);
      }
      cursor = page.next_cursor;
    } while (cursor);
    expect(ids.has(firstId)).toBe(true);
    expect(ids.has(secondId)).toBe(true);
    const reader = await key();
    const fromKey = await call(
      "GET",
      "/folders?limit=200",
      undefined,
      reader.key,
    );
    expect(fromKey.status).toBe(200);
    const read = ((await fromKey.json()) as { data: { id: string }[] }).data;
    expect(read.map((row) => row.id)).toEqual(
      expect.arrayContaining([firstId, secondId]),
    );
    const notes = await key({ "core.note": "read" });
    const refusedKey = await call("GET", "/folders", undefined, notes.key);
    expect(refusedKey.status).toBe(403);
    expect(await refusedKey.json()).toMatchObject({
      error: { code: "type_not_permitted" },
    });
    const noCredential = await fetch(`${server.apiUrl}/folders`);
    expect(noCredential.status).toBe(401);
    expect(await noCredential.json()).toMatchObject({
      error: { code: "unauthorized" },
    });
    for (const bad of ["limit=0", "extra=1", "cursor=broken"]) {
      const refused = await controlRequest(
        server.controlSocket,
        `/folders?${bad}`,
      );
      expect(refused.status, bad).toBe(400);
    }
    expect((await call("POST", `/folders/${secondId}/revoke`)).status).toBe(
      200,
    );
    const local = await controlRequest(
      server.controlSocket,
      "/folders?limit=200",
    );
    expect(local.status).toBe(200);
    const active = (local.body.data as { id: string }[]).map((row) => row.id);
    expect(active).toContain(firstId);
    expect(active).not.toContain(secondId);
  });
  it("lists folders newest first under a trimmed, collapsed or placeholder title, to an app that reads system.folder too", async () => {
    const wait = () => clock.advance(1_000);
    const made: { id: string; title: string }[] = [];
    for (const [sent, shown] of [
      ["  padded \t  and   spaced  ", "padded and spaced"],
      [" \n\t ", "Untitled folder"],
      ["plain", "plain"],
    ] as const) {
      const r = await call("POST", "/folders", { title: sent });
      expect(r.status, JSON.stringify(sent)).toBe(201);
      made.push({
        id: ((await r.json()) as { item: { id: string } }).item.id,
        title: shown,
      });
      await wait();
    }
    const newestFirst = [...made].reverse();
    const cookie = await signIn(server, origin);

    const owner = await controlRequest(
      server.controlSocket,
      "/folders?limit=200",
    );
    expect(owner.status).toBe(200);
    const rows = (
      owner.body as {
        data: { id: string; title: string; created_at: string }[];
      }
    ).data;
    expect(
      rows.filter((row) => made.some((m) => m.id === row.id)),
      "local command",
    ).toMatchObject(newestFirst);
    const created = rows.map((row) => row.created_at);
    expect(created, "newest first").toEqual([...created].sort().reverse());

    const paged: string[] = [];
    let cursor: string | null = null;
    do {
      const response = await controlRequest(
        server.controlSocket,
        `/folders?limit=1${cursor ? `&cursor=${encodeURIComponent(cursor)}` : ""}`,
      );
      const page = response.body as {
        data: { id: string }[];
        next_cursor: string | null;
      };
      paged.push(...page.data.map((row) => row.id));
      cursor = page.next_cursor;
    } while (cursor);
    expect(paged.filter((id) => made.some((m) => m.id === id))).toEqual(
      newestFirst.map((m) => m.id),
    );

    const app = await registerApp(server, "system.folder:read");
    const delegated = (
      await connect(server, origin, cookie, app, "system.folder:read")
    ).access_token!;
    const listed = await call(
      "GET",
      "/folders?limit=200",
      undefined,
      delegated,
    );
    expect(listed.status).toBe(200);
    const shown = ((await listed.json()) as { data: { id: string }[] }).data;
    expect(
      shown.map((row) => row.id).filter((id) => made.some((m) => m.id === id)),
    ).toEqual(newestFirst.map((m) => m.id));
  });
  it("allows a local command to read but refuses a report without a sign-in", async () => {
    const id = await folder();
    await put(id);
    expect(
      (await controlRequest(server.controlSocket, `/folders/${id}/status`))
        .status,
    ).toBe(200);
    const refused = await controlRequest(
      server.controlSocket,
      `/folders/${id}/status`,
      { method: "PUT", body: report },
    );
    expect(refused.status).toBe(403);
    expect(refused.body).toMatchObject({ error: { code: "forbidden" } });
    expect((await get(id)).sign_ins).toHaveLength(1);
  });
  it("refuses a local command's invalid report and missing folder before its lack of a sign-in", async () => {
    const id = await folder();
    const note = await aNote();
    for (const [path, body, status, code] of [
      [id, report, 403, "forbidden"],
      [id, {}, 400, "missing_required_field"],
      [id, { ...report, folder_store_id: "/x" }, 400, "validation_error"],
      ["not-an-id", report, 400, "invalid_id"],
      [NO_SUCH_ID, report, 404, "item_not_found"],
      [note, report, 404, "item_not_found"],
    ] as const) {
      const answer = await controlRequest(
        server.controlSocket,
        `/folders/${path}/status`,
        { method: "PUT", body },
      );
      expect(answer.status, `${path} ${code}`).toBe(status);
      expect(answer.body).toMatchObject({ error: { code } });
    }
    expect((await get(id)).sign_ins).toEqual([]);
  });
  it("answers item_not_found to a local command for an ID that holds no folder", async () => {
    const id = await folder();
    const note = await aNote();
    const asLocal = (target: string) =>
      controlRequest(server.controlSocket, `/folders/${target}/status`);
    expect((await asLocal(id)).status).toBe(200);
    for (const target of [NO_SUCH_ID, note]) {
      const local = await asLocal(target);
      expect(local.status).toBe(404);
      expect(local.body).toMatchObject({ error: { code: "item_not_found" } });
    }
  });
  it("keeps taking and answering reports for a revoked folder", async () => {
    const id = await folder();
    await put(id);
    const revoked = await call("POST", `/folders/${id}/revoke`);
    expect(revoked.status).toBe(200);
    expect(
      ((await revoked.json()) as { item: { state: string } }).item.state,
    ).toBe("revoked");
    const reader = await key();
    const ack = await put(id, { ...report, sequence: 2 });
    expect(ack).toMatchObject({ accepted: true, sequence: 2 });
    expect(
      await put(id, { ...report, folder_store_id: "copy-b" }, reader.key),
    ).toMatchObject({ accepted: true, sequence: 1 });
    const status = await get(id);
    expect(status.sign_ins.map((group) => group.copies[0]!.sequence)).toEqual(
      expect.arrayContaining([2, 1]),
    );
    expect(status.sign_ins).toHaveLength(2);
  });
  it("takes a copy ID of 1 to 128 letters, digits, hyphens and underscores and refuses any other", async () => {
    const id = await folder();
    const longest = "a".repeat(128);
    for (const accepted of [
      "a",
      longest,
      "AZaz09_-",
      "01920000-0000-7000-8000-000000000000",
    ]) {
      expect(
        await put(id, { ...report, folder_store_id: accepted }),
        accepted,
      ).toMatchObject({ accepted: true });
    }
    const before = await get(id);
    expect(before.sign_ins[0]!.copies.map((c) => c.folder_store_id)).toContain(
      longest,
    );
    for (const refused of [
      "",
      "a".repeat(129),
      "a b",
      "a.b",
      "a/b",
      "café",
      "a\n",
    ]) {
      const r = await call("PUT", `/folders/${id}/status`, {
        ...report,
        folder_store_id: refused,
      });
      expect(r.status, JSON.stringify(refused)).toBe(400);
      expect(await r.json()).toMatchObject({
        error: { code: "validation_error" },
      });
    }
    expect((await get(id)).sign_ins[0]!.copies).toHaveLength(
      before.sign_ins[0]!.copies.length,
    );
  });
  it("orders sign-ins by kind and ID and total problems as they first appear", async () => {
    const id = await folder();
    const [low, second, high] = [await key(), await key(), await key()].sort(
      (a, b) => (a.id < b.id ? -1 : 1),
    );
    const cookie = await signIn(server, origin);
    const app = await registerApp(server, "system.folder:read");
    const token = await connect(
      server,
      origin,
      cookie,
      app,
      "system.folder:read",
    );
    const reporting = (problems: { code: string; count: number }[]) => ({
      ...report,
      problems,
    });
    // Reported in the reverse of the order they are listed in, so neither
    // order below can be the order the reports arrived in.
    await put(
      id,
      reporting([
        { code: "refused", count: 1 },
        { code: "held_file", count: 1 },
      ]),
      high!.key,
    );
    await put(
      id,
      reporting([
        { code: "settings_invalid", count: 1 },
        { code: "refused", count: 1 },
      ]),
      low!.key,
    );
    await put(
      id,
      reporting([
        { code: "held_file", count: 2 },
        { code: "conflict", count: 1 },
      ]),
      second.key,
    );
    await put(
      id,
      reporting([{ code: "unavailable", count: 1 }]),
      token.access_token!,
    );

    const status = await get(id);
    expect(status.sign_ins.map((group) => group.sign_in.kind)).toEqual([
      "app",
      "key",
      "key",
      "key",
    ]);
    expect(status.sign_ins.slice(1).map((group) => group.sign_in.id)).toEqual([
      low!.id,
      second!.id,
      high!.id,
    ]);
    expect(status.totals.problems).toEqual([
      { code: "unavailable", count: 1 },
      { code: "settings_invalid", count: 1 },
      { code: "refused", count: 2 },
      { code: "held_file", count: 3 },
      { code: "conflict", count: 1 },
    ]);
  });
  it("orders copies by latest receipt, and copies received together by copy ID", async () => {
    const id = await folder();
    const copies = async () =>
      (await get(id)).sign_ins[0]!.copies.map((c) => c.folder_store_id);
    const wait = () => clock.advance(1_000);
    await put(id, { ...report, folder_store_id: "copy-a" });
    await wait();
    await put(id, { ...report, folder_store_id: "copy-b" });
    expect(await copies()).toEqual(["copy-b", "copy-a"]);
    await wait();
    await put(id, { ...report, folder_store_id: "copy-a", sequence: 2 });
    expect(await copies()).toEqual(["copy-a", "copy-b"]);

    await clock.pause();
    try {
      await put(id, { ...report, folder_store_id: "copy-z" });
      await put(id, { ...report, folder_store_id: "copy-y" });
      const listed = (await get(id)).sign_ins[0]!.copies;
      expect(listed[0]!.received_at).toBe(listed[1]!.received_at);
      expect(listed.map((c) => c.folder_store_id)).toEqual([
        "copy-y",
        "copy-z",
        "copy-a",
        "copy-b",
      ]);
    } finally {
      await clock.resume();
    }
  });
  it("pages the folder inventory 50 at a time unless a limit from 1 to 200 is named", async () => {
    const asLocal = (query: string) =>
      controlRequest(server.controlSocket, `/folders${query}`);
    interface Page {
      data: { id: string }[];
      next_cursor: string | null;
    }
    const made = new Set<string>();
    for (let index = 0; index < 51; index++) made.add(await folder());

    const standard = await asLocal("");
    expect(standard.status).toBe(200);
    const first = standard.body as unknown as Page;
    expect(first.data).toHaveLength(50);
    expect(first.next_cursor).not.toBeNull();

    const two = (await asLocal("?limit=2")).body as unknown as Page;
    expect(two.data).toHaveLength(2);

    const whole = await asLocal("?limit=200");
    expect(whole.status).toBe(200);
    const wholePage = whole.body as unknown as Page;
    expect(wholePage.data.length).toBeGreaterThan(50);
    expect(wholePage.data.length).toBeLessThanOrEqual(200);

    const walked: string[] = [];
    let cursor: string | null = null;
    do {
      const query: string = cursor
        ? `?limit=20&cursor=${encodeURIComponent(cursor)}`
        : "?limit=20";
      const answer = await asLocal(query);
      expect(answer.status).toBe(200);
      const page = answer.body as unknown as Page;
      walked.push(...page.data.map((row) => row.id));
      cursor = page.next_cursor;
    } while (cursor);
    expect(new Set(walked).size).toBe(walked.length);
    for (const id of made) expect(walked).toContain(id);

    for (const limit of ["0", "201", "abc", "1.5"]) {
      const refused = await asLocal(`?limit=${limit}`);
      expect(refused.status, String(limit)).toBe(400);
      expect(refused.body).toMatchObject({
        error: {
          code: "validation_error",
          details: { errors: [{ path: "limit" }] },
        },
      });
    }

    await aNote();
    await aNote();
    const otherOrdering = (await (
      await call("GET", "/items?limit=1&sort=updated_at")
    ).json()) as Page;
    expect(otherOrdering.next_cursor).not.toBeNull();
    for (const refused of ["broken", otherOrdering.next_cursor!]) {
      const answer = await asLocal(`?cursor=${encodeURIComponent(refused)}`);
      expect(answer.status, refused).toBe(400);
      expect(answer.body).toMatchObject({
        error: { code: "validation_error" },
      });
    }
  });
  it("groups multiple copies under their canonical sign-ins and counts current observations", async () => {
    const id = await folder();
    const a = await key();
    const b = await key();
    await put(id, report, a.key);
    await put(
      id,
      {
        ...report,
        folder_store_id: "copy-b",
        last_success_at: "2026-10-03T09:30:00.000Z",
      },
      a.key,
    );
    await put(id, report, b.key);
    const status = await get(id);
    expect(status.sign_ins).toHaveLength(2);
    expect(
      status.sign_ins.find((g) => g.sign_in.id === a.id)?.copies,
    ).toHaveLength(2);
    expect(status.sign_ins.map((g) => g.sign_in.id).sort()).toEqual(
      [a.id, b.id].sort(),
    );
    expect(status.totals).toMatchObject({
      pending_uploads: 6,
      pending_downloads: 9,
      paused_removals: 3,
      first_sync_waiting: 3,
      saturated: false,
      problems: [{ code: "held_file", count: 6 }],
    });
    expect(
      status.sign_ins.every((g) => g.current && g.sign_in.kind === "key"),
    ).toBe(true);
    expect(status.sign_ins[0]!.copies[0]!.age_seconds).toBeGreaterThanOrEqual(
      0,
    );
  });
  it("allows a read-only follower to report and hides a folder from a credential that cannot read it", async () => {
    const id = await folder();
    const reader = await key();
    const denied = await key({ "core.note": "read" });
    await put(id, report, reader.key);
    expect(
      (await call("GET", `/folders/${id}/status`, undefined, reader.key))
        .status,
    ).toBe(200);
    for (const method of ["GET", "PUT"]) {
      const r = await call(
        method,
        `/folders/${id}/status`,
        method === "PUT" ? report : undefined,
        denied.key,
      );
      expect(r.status).toBe(404);
      expect(((await r.json()) as { error: { code: string } }).error.code).toBe(
        "item_not_found",
      );
    }
    expect((await get(id)).sign_ins).toHaveLength(1);
  });
  it("answers distinct authentication, malformed-ID, missing-folder, and malformed-report refusals", async () => {
    const id = await folder();
    const note = await aNote();
    const write = (method: string) =>
      method === "PUT"
        ? {
            method,
            headers: { "content-type": "application/json" },
            body: JSON.stringify(report),
          }
        : { method };
    for (const method of ["GET", "PUT"]) {
      const unauthorized = await fetch(
        `${server.apiUrl}/folders/${id}/status`,
        write(method),
      );
      expect(unauthorized.status, method).toBe(401);
      expect(await unauthorized.json()).toMatchObject({
        error: { code: "unauthorized" },
      });
      const body = method === "PUT" ? report : undefined;
      const invalid = await call(method, "/folders/not-an-id/status", body);
      expect(invalid.status, method).toBe(400);
      expect(await invalid.json()).toMatchObject({
        error: { code: "invalid_id" },
      });
      for (const target of [NO_SUCH_ID, note]) {
        const missing = await call(method, `/folders/${target}/status`, body);
        expect(missing.status, method).toBe(404);
        expect(await missing.json()).toMatchObject({
          error: { code: "item_not_found" },
        });
      }
    }
    const empty = await key({});
    for (const method of ["GET", "PUT"]) {
      const forbidden = await call(
        method,
        `/folders/${id}/status`,
        method === "PUT" ? report : undefined,
        empty.key,
      );
      expect(forbidden.status).toBe(403);
      expect(await forbidden.json()).toMatchObject({
        error: { code: "type_not_permitted" },
      });
    }
    const r = await call("PUT", `/folders/${id}/status`, {});
    expect(r.status).toBe(400);
    expect(((await r.json()) as { error: { code: string } }).error.code).toBe(
      "missing_required_field",
    );
  });
  it("rejects caller identities, file details, unknown codes, and unsafe counts without changing the report", async () => {
    const id = await folder();
    await put(id);
    for (const patch of [
      { sign_in: { id: "other", kind: "key" } },
      { sign_in_id: "other" },
      { received_at: "2026-10-03T09:30:00.000Z" },
      { online: true },
      { source: "other" },
      { path: "private/file.md" },
      { content: "private" },
      { item_id: "other" },
      { hash: "private" },
      { problems: [{ code: "raw error text", count: 1 }] },
      { problems: [{ code: "held_file", count: 1, message: "private" }] },
      {
        problems: [
          { code: "held_file", count: 1 },
          { code: "held_file", count: 2 },
        ],
      },
      { sequence: 9007199254740992 },
      { pending_uploads: 9007199254740992 },
      { folder_store_id: "a".repeat(129) },
      { sequence: 0 },
      { pending_uploads: -1 },
      { pending_downloads: 0.5 },
      { last_success_at: "2026-02-30T09:30:00.000Z" },
      { last_success_at: "2026-10-03T09:30:00Z" },
      { last_success_at: "2026-10-03T09:30:00.00Z" },
      { last_success_at: "2026-10-03T09:30:00.000+00:00" },
      { last_success_at: "2026-10-03T10:30:00.000+01:00" },
      { last_success_at: "2026-10-03T09:30:00.000" },
      { last_success_at: "2026-10-03" },
      { last_success_at: "2026-10-03T09:30:00.000z" },
      { last_success_at: "" },
      { folder_store_id: "/private/path" },
    ]) {
      const r = await call("PUT", `/folders/${id}/status`, {
        ...report,
        sequence: 2,
        ...patch,
      });
      expect(r.status, JSON.stringify(patch)).toBe(400);
      expect(((await r.json()) as { error: { code: string } }).error.code).toBe(
        "validation_error",
      );
    }
    expect((await get(id)).sign_ins[0]!.copies[0]!.sequence).toBe(1);
  });
  it("takes each of the ten problem codes once, and a sequence and counts at the largest whole number", async () => {
    const id = await folder();
    const codes = [
      "conflict",
      "refused",
      "credential_refused",
      "unreadable",
      "held_file",
      "unavailable",
      "root_gone",
      "settings_invalid",
      "unwatched",
      "paused",
    ];
    const largest = Number.MAX_SAFE_INTEGER;
    const whole = {
      ...report,
      sequence: largest,
      pending_uploads: largest,
      pending_downloads: largest,
      paused_removals: largest,
      problems: codes.map((code) => ({ code, count: largest })),
    };
    expect(await put(id, whole)).toMatchObject({
      accepted: true,
      sequence: largest,
    });
    expect((await get(id)).sign_ins[0]!.copies[0]!.problems).toEqual(
      codes.map((code) => ({ code, count: largest })),
    );
    // The witness: each code is refused when it is spelled another way.
    for (const code of ["Conflict", "held-file", ""]) {
      const r = await call("PUT", `/folders/${id}/status`, {
        ...report,
        sequence: 1,
        folder_store_id: "other-copy",
        problems: [{ code, count: 1 }],
      });
      expect(r.status, code).toBe(400);
    }
  });
  it("leaves newer reports and their receipt unchanged on equal and delayed retries", async () => {
    const id = await folder();
    const first = await put(id, { ...report, sequence: 9 });
    await clock.advance(1_100);
    for (const sequence of [9, 2])
      expect(
        await put(id, { ...report, sequence, pending_uploads: 999 }),
      ).toEqual({ ...first, accepted: false });
    const status = await get(id);
    expect(status.sign_ins[0]!.copies[0]!.age_seconds).toBeGreaterThanOrEqual(
      1,
    );
    expect(status.sign_ins[0]!.copies[0]).toMatchObject({
      sequence: 9,
      pending_uploads: 2,
      received_at: first.received_at,
    });
    expect(
      await put(id, { ...report, sequence: 10, pending_uploads: 0 }),
    ).toMatchObject({ accepted: true, sequence: 10 });
  });
  it("retains revoked and expired key reports immediately as history and excludes them from totals", async () => {
    const id = await folder();
    const revoked = await key();
    // Expires in a minute of the server's clock. The move below is two
    // minutes, short enough that the sign-in tokens other cases make stay
    // within their lifetime.
    const expired = await key(
      undefined,
      new Date(clock.now() + MINUTE_MS).toISOString(),
    );
    await put(id, report, revoked.key);
    await put(id, report, expired.key);
    expect((await get(id)).totals.pending_uploads).toBe(4);
    expect((await call("DELETE", `/keys/${revoked.id}`)).status).toBe(200);
    await clock.advance(2 * MINUTE_MS);
    const status = await get(id);
    expect(status.sign_ins).toHaveLength(2);
    expect(status.sign_ins.every((g) => !g.current)).toBe(true);
    expect(status.totals.pending_uploads).toBe(0);
    expect(
      (
        await call(
          "PUT",
          `/folders/${id}/status`,
          { ...report, sequence: 2 },
          expired.key,
        )
      ).status,
    ).toBe(401);
  });
  describe("the copies a sign-in reports", () => {
    const copy = (n: number) => `copy-${String(n).padStart(2, "0")}`;
    async function reported(
      id: string,
      signIn: string,
    ): Promise<string[] | undefined> {
      const group = (await get(id)).sign_ins.find(
        (g) => g.sign_in.id === signIn,
      );
      return group?.copies.map((c) => c.folder_store_id).sort();
    }
    const range = (from: number, to: number) =>
      Array.from({ length: to - from + 1 }, (_, at) => copy(from + at));

    it("keeps 16 copies for each sign-in and folder, replacing the least recently reported copy with a 17th", async () => {
      const id = await folder();
      const elsewhere = await folder();
      const reporter = await key();
      const neighbor = await key();
      for (let n = 0; n < 16; n++) {
        await put(id, { ...report, folder_store_id: copy(n) }, reporter.key);
        await clock.advance(1_000);
      }
      expect(await reported(id, reporter.id)).toEqual(range(0, 15));

      const seventeenth = await put(
        id,
        { ...report, folder_store_id: copy(16) },
        reporter.key,
      );
      expect(seventeenth.accepted).toBe(true);
      expect(await reported(id, reporter.id)).toEqual(range(1, 16));

      await clock.advance(1_000);
      const again = await put(
        id,
        { ...report, folder_store_id: copy(1), sequence: 2 },
        reporter.key,
      );
      expect(again.accepted).toBe(true);
      expect(await reported(id, reporter.id)).toEqual(range(1, 16));

      await clock.advance(1_000);
      await put(id, { ...report, folder_store_id: copy(17) }, reporter.key);
      expect(await reported(id, reporter.id)).toEqual([
        copy(1),
        ...range(3, 17),
      ]);

      // Another sign-in on this folder, and this sign-in on another folder, count separately.
      for (let n = 0; n < 16; n++) {
        await put(id, { ...report, folder_store_id: copy(n) }, neighbor.key);
        await put(
          elsewhere,
          { ...report, folder_store_id: copy(n) },
          reporter.key,
        );
      }
      expect(await reported(id, neighbor.id)).toEqual(range(0, 15));
      expect(await reported(elsewhere, reporter.id)).toEqual(range(0, 15));
      expect(await reported(id, reporter.id)).toEqual([
        copy(1),
        ...range(3, 17),
      ]);
    });

    it("replaces, among copies reported at one instant, the one with the greatest copy ID", async () => {
      const id = await folder();
      const reporter = await key();
      await server.pauseClock(true);
      try {
        for (let n = 0; n < 16; n++) {
          await put(id, { ...report, folder_store_id: copy(n) }, reporter.key);
        }
        await put(id, { ...report, folder_store_id: copy(99) }, reporter.key);
      } finally {
        await server.pauseClock(false);
      }
      expect(await reported(id, reporter.id)).toEqual([
        ...range(0, 14),
        copy(99),
      ]);
    });
  });
  it("ignores an owner's browser session on every folder door", async () => {
    const id = await folder();
    await put(id);
    const cookie = await signIn(server, origin);
    // The witness: the same cookie is the owner on the passkey page's own door.
    const own = await fetch(`${server.apiUrl}/owner/passkeys`, {
      headers: { cookie },
    });
    expect(own.status).toBe(200);
    await own.body?.cancel();
    for (const [method, path, body] of [
      ["GET", "/folders", undefined],
      ["POST", "/folders", { title: "From a browser" }],
      ["PATCH", `/folders/${id}`, { version: 1, title: "From a browser" }],
      ["POST", `/folders/${id}/revoke`, undefined],
      ["GET", `/folders/${id}/status`, undefined],
      ["PUT", `/folders/${id}/status`, report],
      ["DELETE", `/folders/${id}/status/${report.folder_store_id}`, undefined],
    ] as const) {
      const r = await call(method, path, body, "", cookie);
      expect(r.status, `${method} ${path}`).toBe(401);
      expect(await r.json()).toMatchObject({ error: { code: "unauthorized" } });
    }
    expect((await get(id)).sign_ins).toHaveLength(1);
    expect(
      (await call("PATCH", `/folders/${id}`, { version: 1, title: "Renamed" }))
        .status,
    ).toBe(200);
  });
  it("uses the app grant identity across token refresh and retains history after grant revocation", async () => {
    const id = await folder();
    const cookie = await signIn(server, origin);
    const app = await registerApp(server, "system.folder:read offline_access");
    const token = await connect(
      server,
      origin,
      cookie,
      app,
      "system.folder:read offline_access",
    );
    await put(id, report, token.access_token!);
    const before = (await get(id)).sign_ins[0]!;
    expect(before.sign_in.kind).toBe("app");
    await clock.advance(2 * HOUR_MS);
    expect((await get(id)).sign_ins[0]!.current).toBe(true);
    expect(
      (await call("PUT", `/folders/${id}/status`, report, token.access_token!))
        .status,
    ).toBe(401);
    expect(token.refresh_token).toBeTruthy();
    const refreshed = await refresh(server, {
      grant_type: "refresh_token",
      refresh_token: token.refresh_token!,
      client_id: app.clientId,
    });
    expect(refreshed.status).toBe(200);
    await put(id, { ...report, sequence: 2 }, refreshed.body.access_token!);
    const afterRefresh = await get(id);
    expect(afterRefresh.sign_ins).toHaveLength(1);
    expect(afterRefresh.sign_ins[0]!.sign_in.id).toBe(before.sign_in.id);
    expect(afterRefresh.sign_ins[0]!.copies[0]!.sequence).toBe(2);
    const ended = await call("DELETE", `/grants/${before.sign_in.id}`);
    expect(ended.status).toBe(200);
    const after = await get(id);
    expect(after.sign_ins[0]!.current).toBe(false);
    expect(after.sign_ins[0]!.copies).toHaveLength(1);
    expect(after.totals.pending_uploads).toBe(0);
  });
  it("checks current folder read authority after writer admission", async ({
    signal,
  }) => {
    const id = await folder();
    for (const [method, fault, hold] of [
      ["GET", "hold:folder-status-read", "hold:folder-status-read"],
      ["PUT", "hold:write=folder.status@1", "hold:write"],
    ] as const) {
      const reader = await key();
      await put(id, report, reader.key);
      await server.setFault(fault);
      const pending = call(
        method,
        `/folders/${id}/status`,
        method === "PUT" ? { ...report, sequence: 2 } : undefined,
        reader.key,
      );
      await server.waitForHold(hold, signal);
      const narrowed = await call("PATCH", `/keys/${reader.id}`, {
        type_permissions: { "core.note": "read" },
      });
      expect(narrowed.status).toBe(200);
      await server.clearFault(hold);
      expect((await pending).status).toBe(404);
    }
    expect(
      (await get(id)).sign_ins.every((g) => g.copies[0]!.sequence === 1),
    ).toBe(true);
  });
  it("rolls back a failed report replacement and preserves its previous receipt", async () => {
    const id = await folder();
    const first = await put(id);
    await server.setFault("fail:folder-status-report");
    try {
      expect(
        (
          await call("PUT", `/folders/${id}/status`, {
            ...report,
            sequence: 2,
            pending_uploads: 0,
          })
        ).status,
      ).toBe(500);
      expect(
        (await server.faults()).find(
          (fault) => fault.name === "fail:folder-status-report",
        )?.fired,
      ).toBe(1);
    } finally {
      await server.clearFault("fail:folder-status-report");
    }
    expect((await get(id)).sign_ins[0]!.copies[0]).toMatchObject({
      sequence: 1,
      pending_uploads: 2,
      received_at: first.received_at,
    });
  });
  it("bounds aggregate totals without rounding a per-copy count", async () => {
    const id = await folder();
    const large = {
      ...report,
      pending_uploads: Number.MAX_SAFE_INTEGER,
      problems: [{ code: "held_file", count: Number.MAX_SAFE_INTEGER }],
    };
    await put(id, large);
    await put(id, { ...large, folder_store_id: "copy-b" });
    const status = await get(id);
    expect(status.totals).toMatchObject({
      saturated: true,
      pending_uploads: Number.MAX_SAFE_INTEGER,
      problems: [{ code: "held_file", count: Number.MAX_SAFE_INTEGER }],
    });
    expect(
      status.sign_ins[0]!.copies.every(
        (c) => c.pending_uploads === Number.MAX_SAFE_INTEGER,
      ),
    ).toBe(true);
  });
  it("withdraws a sign-in's own report of a copy, every sign-in's for a credential that writes system.folder, and no other copy's", async () => {
    const id = await folder();
    const other = await folder();
    const reader = await key();
    const bystander = await key();
    const shared = `shared-${randomUUID()}`;
    for (const [bearer, copy] of [
      [reader.key, shared],
      [reader.key, "reader-own"],
      [bystander.key, shared],
      [server.workingKey, shared],
      [server.workingKey, "writer-own"],
    ] as const) {
      await put(id, { ...report, folder_store_id: copy }, bearer);
    }
    await put(other, { ...report, folder_store_id: shared }, reader.key);
    const copiesOf = async (folderId: string) =>
      Object.fromEntries(
        (await get(folderId)).sign_ins.map((group) => [
          group.sign_in.id,
          group.copies.map((copy) => copy.folder_store_id).sort(),
        ]),
      );
    const before = await copiesOf(id);
    // The witness: the totals count all five reports before any is withdrawn.
    expect(((await get(id)).totals.problems[0] ?? { count: 0 }).count).toBe(10);

    const refused = await withdraw(id, "writer-own", reader.key);
    expect(refused.status).toBe(403);
    expect(await refused.json()).toMatchObject({
      error: { code: "forbidden" },
    });
    expect(await copiesOf(id)).toEqual(before);

    const own = await withdraw(id, shared, reader.key);
    expect(own.status).toBe(200);
    const ok = await own.json();
    expect(ok).toEqual({ ok: true, remaining: 2 });
    await expectMatchesSchema("DELETE", "/folders/{id}/status/{copy}", 200, ok);
    const afterOwn = await copiesOf(id);
    expect(afterOwn[reader.id]).toEqual(["reader-own"]);
    expect(afterOwn[bystander.id]).toEqual([shared]);
    expect((await get(id)).totals.problems).toEqual([
      { code: "held_file", count: 8 },
    ]);
    expect((await copiesOf(other))[reader.id]).toEqual([shared]);

    const every = await withdraw(id, shared);
    expect(every.status).toBe(200);
    expect(await every.json()).toEqual({ ok: true, remaining: 0 });
    const afterEvery = await copiesOf(id);
    expect(afterEvery[bystander.id]).toBeUndefined();
    expect(afterEvery[reader.id]).toEqual(["reader-own"]);
    expect(Object.values(afterEvery).flat().sort()).toEqual(
      ["reader-own", "writer-own"].sort(),
    );
    expect((await get(id)).totals).toMatchObject({
      pending_uploads: 4,
      problems: [{ code: "held_file", count: 4 }],
    });

    const local = await controlRequest(
      server.controlSocket,
      `/folders/${id}/status/reader-own`,
      { method: "DELETE" },
    );
    expect(local.status).toBe(200);
    expect(Object.values(await copiesOf(id)).flat()).toEqual(["writer-own"]);
  });
  it("withdraws a revoked key's and a revoked app grant's kept report of a copy for a credential that writes system.folder", async () => {
    const id = await folder();
    const copy = `gone-${randomUUID()}`;
    const revoked = await key();
    await put(id, { ...report, folder_store_id: copy }, revoked.key);
    await put(id, { ...report, folder_store_id: "kept" }, revoked.key);
    const cookie = await signIn(server, origin);
    const app = await registerApp(server, "system.folder:read");
    const token = await connect(
      server,
      origin,
      cookie,
      app,
      "system.folder:read",
    );
    await put(id, { ...report, folder_store_id: copy }, token.access_token!);
    const grant = (await get(id)).sign_ins.find(
      (group) => group.sign_in.kind === "app",
    )!.sign_in.id;
    expect((await call("DELETE", `/keys/${revoked.id}`)).status).toBe(200);
    expect((await call("DELETE", `/grants/${grant}`)).status).toBe(200);
    // The witness: both sign-ins' reports of the copy are kept as history.
    const before = await get(id);
    expect(before.sign_ins).toHaveLength(2);
    expect(before.sign_ins.every((group) => !group.current)).toBe(true);

    const withdrawn = await withdraw(id, copy);
    expect(await withdrawn.json()).toEqual({ ok: true, remaining: 0 });
    const after = await get(id);
    expect(
      after.sign_ins.map((group) => [
        group.sign_in.id,
        group.copies.map((c) => c.folder_store_id),
      ]),
    ).toEqual([[revoked.id, ["kept"]]]);
  });
  it("answers a copy's withdrawal with the refusal its credential, folder ID, folder or copy ID earns", async () => {
    const id = await folder();
    const note = await aNote();
    const copy = `copy-${randomUUID()}`;
    await put(id, { ...report, folder_store_id: copy });
    const unauthorized = await fetch(
      `${server.apiUrl}/folders/${id}/status/${copy}`,
      { method: "DELETE" },
    );
    expect(unauthorized.status).toBe(401);
    expect(await unauthorized.json()).toMatchObject({
      error: { code: "unauthorized" },
    });
    const denied = await key({ "core.note": "read" });
    const empty = await key({});
    for (const [target, name, bearer, status, code] of [
      ["not-an-id", copy, server.workingKey, 400, "invalid_id"],
      [NO_SUCH_ID, copy, server.workingKey, 404, "item_not_found"],
      [note, copy, server.workingKey, 404, "item_not_found"],
      [id, copy, denied.key, 404, "item_not_found"],
      [id, copy, empty.key, 403, "type_not_permitted"],
      [id, "a".repeat(129), server.workingKey, 400, "validation_error"],
      [id, "a.b", server.workingKey, 400, "validation_error"],
      [id, "a%20b", server.workingKey, 400, "validation_error"],
      [id, "caf%C3%A9", server.workingKey, 400, "validation_error"],
      [id, "never-reported", server.workingKey, 404, "folder_copy_not_found"],
    ] as const) {
      const r = await withdraw(target, name, bearer);
      expect(r.status, `${target} ${name} ${code}`).toBe(status);
      expect(await r.json()).toMatchObject({ error: { code } });
    }
    expect(
      (await get(id)).sign_ins[0]!.copies.map((c) => c.folder_store_id),
    ).toEqual([copy]);
    expect((await withdraw(id, copy)).status).toBe(200);
    const again = await withdraw(id, copy);
    expect(again.status).toBe(404);
    expect(await again.json()).toMatchObject({
      error: { code: "folder_copy_not_found" },
    });
  });
  it("leaves a withdrawn copy out of the folder's totals and out of attention, where another copy's report keeps nothing", async () => {
    const id = await folder();
    const copy = `paused-${randomUUID()}`;
    const quiet = {
      ...report,
      folder_store_id: `quiet-${randomUUID()}`,
      pending_uploads: 0,
      pending_downloads: 0,
      paused_removals: 0,
      first_sync_waiting: false,
      problems: [],
    };
    await put(id, quiet);
    await put(id, {
      ...quiet,
      folder_store_id: copy,
      problems: [{ code: "paused", count: 1 }],
    });
    const concernsOf = async () => {
      const answer = await controlRequest(server.controlSocket, "/attention");
      expect(answer.status).toBe(200);
      return (
        answer.body as { data: { kind: string; reference: string }[] }
      ).data.filter(
        (concern) => concern.kind === "folder" && concern.reference === id,
      );
    };
    // The witness: the paused copy puts the folder in attention and in its totals.
    expect(await concernsOf()).toHaveLength(1);
    expect((await get(id)).totals.problems).toEqual([
      { code: "paused", count: 1 },
    ]);
    expect((await withdraw(id, copy)).status).toBe(200);
    expect((await get(id)).totals.problems).toEqual([]);
    expect(await concernsOf()).toEqual([]);
  });
  it(
    "retains reports through restart and restoring a physical database backup",
    async () => {
      const id = await folder();
      const ack = await put(id);
      const image = await server.image();
      try {
        await server.restart();
        expect((await get(id)).sign_ins[0]!.copies[0]!.received_at).toBe(
          ack.received_at,
        );
        await put(id, { ...report, sequence: 2 });
        await bootServer({ state: image });
        const env = parseEnvFile(readFileSync(`${image}/env`, "utf8"));
        const restored = await fetch(
          `${env.MARFA_API_URL}/folders/${id}/status`,
          { headers: { authorization: `Bearer ${server.workingKey}` } },
        );
        expect(restored.status).toBe(200);
        expect(
          ((await restored.json()) as Status).sign_ins[0]!.copies[0],
        ).toMatchObject({ sequence: 1, received_at: ack.received_at });
      } finally {
        await stopServer({ state: image });
        rmSync(image, { recursive: true, force: true });
      }
    },
    3 * FRESH_SERVER_TIMEOUT_MS,
  );
});
