import { randomUUID } from "node:crypto";
import { readFileSync } from "node:fs";
import { afterAll, beforeAll, describe, expect, it, vi } from "vitest";
import { mint } from "../../utils/connector-plugin.js";
import {
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  type FreshServer,
} from "../../utils/fresh-server.js";
import { expectMatchesSchema } from "../../utils/openapi.js";

const PAGE_BYTES = 4 * 1024 * 1024;

interface Display {
  name: string | null;
  preview: string | null;
}
interface Item {
  id: string;
  type: string;
  display?: Display;
}
interface Shaped {
  type: string;
  properties: Record<string, unknown>;
}

const SHARED = JSON.parse(
  readFileSync(
    new URL("../../../fixtures/item-display.json", import.meta.url),
    "utf8",
  ),
) as {
  types: Record<string, unknown>[];
  cases: (Shaped & Display & { description: string })[];
  parts: (Display & {
    description: string;
    host: Shaped & { state?: "trashed" };
    later_host?: Shaped & { state?: "trashed" };
    edge_type: string;
    part: Shaped;
  })[];
};

let server: FreshServer;
beforeAll(async () => {
  server = await bootFreshServer("item-display");
  vi.stubEnv("MARFA_API_URL", server.apiUrl);
}, 2 * FRESH_SERVER_TIMEOUT_MS);
afterAll(async () => {
  await server?.stop();
  vi.unstubAllEnvs();
}, 2 * FRESH_SERVER_TIMEOUT_MS);

async function send(
  method: string,
  path: string,
  body?: unknown,
  key = server.workingKey,
): Promise<{ status: number; body: any }> {
  const answer = await fetch(`${server.apiUrl}${path}`, {
    method,
    headers: {
      authorization: `Bearer ${key}`,
      ...(body === undefined ? {} : { "content-type": "application/json" }),
    },
    ...(body === undefined ? {} : { body: JSON.stringify(body) }),
  });
  return { status: answer.status, body: await answer.json() };
}

async function done(method: string, path: string, body?: unknown) {
  const answer = await send(method, path, body);
  expect(
    answer.status,
    `${method} ${path}: ${JSON.stringify(answer.body).slice(0, 500)}`,
  ).toBeLessThan(300);
  return answer.body;
}

const made = async (type: string, properties: unknown): Promise<string> =>
  (await done("POST", "/items", { type, properties })).item.id;

const joined = (from_id: string, to_id: string, edge_type: string) =>
  done("POST", "/edges", { from_id, to_id, edge_type });

async function displays(ids: string[]): Promise<Map<string, Display>> {
  const found = new Map<string, Display>();
  for (let at = 0; at < ids.length; at += 100) {
    const { data } = (await done("POST", "/items/bulk-get", {
      ids: ids.slice(at, at + 100),
      include: ["display"],
    })) as { data: Item[] };
    for (const item of data) found.set(item.id, item.display!);
  }
  return found;
}

const displayOf = async (id: string): Promise<Display> =>
  (await done("GET", `/items/${id}?state=any&include=display`)).item.display;

// A type of its own for each run of a test, so a second run registers it again.
const freshType = (name: string) => `user.${name}-${randomUUID().slice(0, 8)}`;

describe("the shared cases", () => {
  beforeAll(async () => {
    for (const type of SHARED.types) await done("POST", "/types", type);
  });

  it("names and previews every shared case and part as a device does, null included", async () => {
    expect(SHARED.cases.length).toBeGreaterThan(0);
    expect(SHARED.parts.length).toBeGreaterThan(0);
    const expected = new Map<string, [string, Display]>();
    for (const { description, type, properties, name, preview } of SHARED.cases)
      expected.set(await made(type, properties), [
        description,
        { name, preview },
      ]);
    for (const {
      description,
      host,
      later_host,
      edge_type,
      part,
      name,
      preview,
    } of SHARED.parts) {
      const partId = await made(part.type, part.properties);
      const binned: string[] = [];
      for (const each of later_host ? [host, later_host] : [host]) {
        const hostId = await made(each.type, each.properties);
        await joined(partId, hostId, edge_type);
        if (each.state === "trashed") binned.push(hostId);
      }
      for (const id of binned) await done("DELETE", `/items/${id}`);
      expect(await displayOf(partId), description).toEqual({ name, preview });
    }
    const found = await displays([...expected.keys()]);
    for (const [id, [description, display]] of expected)
      expect(found.get(id), description).toEqual(display);
  });
});

describe("the operations that carry it", () => {
  const word = `boiler${randomUUID().slice(0, 8)}`;
  let event: string;
  let task: string;
  let view: string;

  interface Door {
    name: string;
    ask: (include: string[]) => [string, string, unknown?];
    declared: string;
    items: (body: any) => Item[];
  }
  const query = (include: string[]) =>
    include.length === 0
      ? ""
      : `include=${encodeURIComponent(include.join(","))}`;
  const extras = (include: string[]) =>
    include.length === 0 ? {} : { include };
  const DOORS: Door[] = [
    {
      name: "GET /items/{id}",
      ask: (include) => ["GET", `/items/${event}?${query(include)}`],
      declared: "/items/{id}",
      items: (body) => [body.item],
    },
    {
      name: "GET /items",
      ask: (include) => ["GET", `/items?type=core.event&${query(include)}`],
      declared: "/items",
      items: (body) => body.data,
    },
    {
      name: "POST /items/bulk-get",
      ask: (include) => [
        "POST",
        "/items/bulk-get",
        { ids: [event], ...extras(include) },
      ],
      declared: "/items/bulk-get",
      items: (body) => body.data,
    },
    {
      name: "POST /items/lookup",
      ask: (include) => [
        "POST",
        "/items/lookup",
        { type: "core.event", ids: [event], ...extras(include) },
      ],
      declared: "/items/lookup",
      items: (body) => body.data,
    },
    {
      name: "GET /search",
      ask: (include) => [
        "GET",
        `/search?q=${word}&type=core.event&${query(include)}`,
      ],
      declared: "/search",
      items: (body) => body.data.map((hit: { item: Item }) => hit.item),
    },
    {
      name: "GET /views/{id}/items",
      ask: (include) => ["GET", `/views/${view}/items?${query(include)}`],
      declared: "/views/{id}/items",
      items: (body) => body.data,
    },
    {
      name: "GET /occurrences",
      ask: (include) => [
        "GET",
        `/occurrences?from=2031-05-01&to=2031-05-08&${query(include)}`,
      ],
      declared: "/occurrences",
      items: (body) => body.data.map((entry: { item: Item }) => entry.item),
    },
  ];

  beforeAll(async () => {
    task = await made("core.task", { title: "Fix the boiler" });
    event = await made("core.event", {
      title: " ",
      description: `## ${word} visit\nBring the **manual**`,
      starts_at: "2031-05-02T09:00:00Z",
      duration: 3600,
      recurrence: ["RRULE:FREQ=DAILY;COUNT=3"],
    });
    await joined(event, task, "attached-to");
    view = (
      await done("POST", "/views", {
        title: "Visits",
        query: { types: ["core.event"] },
      })
    ).item.id;
  });

  it("answers display on each item where include names it, and never where it does not", async () => {
    const display = {
      name: "Attached To Fix the boiler",
      preview: "Bring the manual",
    };
    for (const { name, ask, declared, items } of DOORS) {
      const [method, path, body] = ask(["display"]);
      const asked = await done(method, path, body);
      await expectMatchesSchema(method, declared, 200, asked);
      expect(items(asked).length, name).toBeGreaterThan(0);
      for (const item of items(asked)) {
        expect(item.id, name).toBe(event);
        expect(item.display, name).toEqual(display);
      }
      const [plainMethod, plainPath, plainBody] = ask([]);
      const plain = await done(plainMethod, plainPath, plainBody);
      expect(items(plain).length, name).toBe(items(asked).length);
      for (const item of items(plain))
        expect(item, name).not.toHaveProperty("display");
    }
  });

  it("answers display on each neighbor only where include names display beside neighbors", async () => {
    const read = async (include: string) =>
      (await done("GET", `/items/${event}?include=${include}`)).neighbors as {
        item: Item;
      }[];
    expect((await read("neighbors,display")).map(({ item }) => item)).toEqual([
      expect.objectContaining({
        id: task,
        display: { name: "Fix the boiler", preview: null },
      }),
    ]);
    const [plain] = await read("neighbors");
    expect(plain!.item.id).toBe(task);
    expect(plain!.item).not.toHaveProperty("display");
  });

  it("refuses an include value an operation does not take beside display, naming include", async () => {
    for (const { name, ask } of DOORS) {
      const [method, path, body] = ask(["display", "displays"]);
      const refused = await send(method, path, body);
      expect(refused.status, name).toBe(400);
      expect(refused.body.error, name).toMatchObject({
        code: "validation_error",
        details: { field: "include" },
      });
    }
    for (const name of ["GET /views/{id}/items", "GET /occurrences"]) {
      const door = DOORS.find((held) => held.name === name)!;
      const [method, path] = door.ask(["edges"]);
      expect((await send(method, path)).status, name).toBe(400);
    }
  });

  it("reads display named twice, with spaces around it or beside an empty name once", async () => {
    for (const { name, ask, items } of DOORS) {
      const [method, path, body] = ask(
        // A body's list is held to its declared values, with no space to trim.
        name.startsWith("POST")
          ? ["display", "display"]
          : ["display", " display ", ""],
      );
      const read = items(await done(method, path, body));
      expect(read.length, name).toBeGreaterThan(0);
      for (const item of read)
        expect(item.display?.name, name).toBe("Attached To Fix the boiler");
    }
  });

  it("names a part after a host only for a credential that reads the host's type, at each operation", async () => {
    for (const [reads, name, preview] of [
      [
        { "core.task": "read" },
        "Attached To Fix the boiler",
        "Bring the manual",
      ],
      [{}, `${word} visit`, "Bring the manual"],
    ] as const) {
      const minted = await mint(server, `display-${randomUUID()}`, [], {
        "core.event": "read",
        "system.view": "read",
        ...reads,
      });
      for (const door of DOORS) {
        const [method, path, body] = door.ask(["display"]);
        const read = await send(method, path, body, minted.key);
        expect(read.status, door.name).toBe(200);
        const items = door.items(read.body);
        expect(items.length, door.name).toBeGreaterThan(0);
        for (const item of items)
          expect(item.display, door.name).toEqual({ name, preview });
      }
    }
  });
});

describe("untidy items", () => {
  it("names a part of a host with no name by the host's placeholder, and an empty item by null", async () => {
    const empty = await made("core.note", {});
    const comment = await made("core.note", { body: "First\nSecond" });
    await joined(comment, empty, "comments-on");
    expect(await displayOf(empty)).toEqual({ name: null, preview: null });
    expect(await displayOf(comment)).toEqual({
      name: "Comment On Untitled",
      preview: "First Second",
    });
  });

  it("names a part in the bin after its host, and by its own fields once the host is in the bin", async () => {
    const host = await made("core.note", { title: "Plan" });
    const part = await made("core.note", { body: "Looks good" });
    await joined(part, host, "comments-on");
    await done("DELETE", `/items/${part}`);
    expect(await displayOf(part)).toEqual({
      name: "Comment On Plan",
      preview: "Looks good",
    });
    await done("DELETE", `/items/${host}`);
    expect(await displayOf(part)).toEqual({
      name: "Looks good",
      preview: null,
    });
  });

  it("names a part after a host in the bin only for a credential that reads the host's type", async () => {
    const book = await made("core.media.book", { title: "Secret book" });
    const highlight = await made("core.highlight", { text: "A passage" });
    await joined(highlight, book, "excerpt-of");
    await done("DELETE", `/items/${book}`);
    for (const [reads, name] of [
      [{ "core.media.book": "read" }, "Excerpt From Secret book"],
      [{}, null],
    ] as const) {
      const minted = await mint(server, `display-${randomUUID()}`, [], {
        "core.highlight": "read",
        ...reads,
      });
      const read = await send(
        "GET",
        `/items/${highlight}?state=any&include=display`,
        undefined,
        minted.key,
      );
      expect(read.status).toBe(200);
      expect(read.body.item.display).toEqual({ name, preview: "A passage" });
    }
  });

  it("bounds the name and the preview of a body of hundreds of kilobytes with no line end", async () => {
    const note = await made("core.note", { body: "word ".repeat(100_000) });
    const { name, preview } = await displayOf(note);
    expect([...name!]).toHaveLength(120);
    expect(preview).toBeNull();
    const titled = await made("core.note", {
      title: "Long",
      body: "😀".repeat(100_000),
    });
    expect(await displayOf(titled)).toEqual({
      name: "Long",
      preview: `${"😀".repeat(239)}…`,
    });
  });

  it("answers null for a body that is not a string", async () => {
    const type = freshType("odd");
    await done("POST", "/types", {
      id: type,
      fields: { body: { type: "number" }, title: { type: "string" } },
    });
    const odd = await made(type, { body: 7 });
    const titled = await made(type, { body: 7, title: "Seven" });
    expect(await displayOf(odd)).toEqual({ name: null, preview: null });
    expect(await displayOf(titled)).toEqual({ name: "Seven", preview: null });
  });

  it("names an item whose type is gone by the fields any type falls back on", async () => {
    const type = freshType("gone");
    await done("POST", "/types", {
      id: type,
      fields: { heading: { type: "string" }, body: { type: "string" } },
      display_hints: { title_field: "heading" },
    });
    const left = await made(type, {
      heading: "Its heading",
      body: "# Its body\nThe rest",
    });
    expect((await displayOf(left)).name).toBe("Its heading");
    const { revision } = await done("GET", `/types/${type}`);
    await done("DELETE", `/types/${type}?force=true&revision=${revision}`);
    expect(await displayOf(left)).toEqual({
      name: "Its body",
      preview: "The rest",
    });
  });
});

it("ends a page of 200 items where the display it adds fills the page's bytes, and leaves out none", async () => {
  const smile = "😀";
  const type = freshType("long");
  const path = `/items?type=${type}&limit=200&include=edges,metadata`;
  await done("POST", "/types", {
    id: type,
    fields: { title: { type: "string" }, body: { type: "string" } },
  });
  const properties = (letters: number) => ({
    title: smile.repeat(120),
    body: smile.repeat(240) + "a".repeat(letters),
  });
  const probe = await made(type, properties(0));
  const { data } = await done("GET", path);
  const bare = Buffer.byteLength(JSON.stringify(data[0]));
  await done("DELETE", `/items/${probe}`);
  await done("POST", `/items/${probe}/purge`);
  // Without the display 200 of these come to just under a page's bytes.
  const letters = Math.floor((PAGE_BYTES - 100_000) / 200) - bare;
  for (let at = 0; at < 4; at++)
    await done("POST", "/items/bulk", {
      items: Array.from({ length: 50 }, () => ({
        type,
        properties: properties(letters),
      })),
    });

  const plain = await done("GET", path);
  expect(plain.data).toHaveLength(200);
  expect(plain.next_cursor).toBeNull();

  const seen: Item[] = [];
  const first = await done("GET", `${path},display`);
  expect(first.data.length).toBeLessThan(200);
  seen.push(...first.data.map((row: { item: Item }) => row.item));
  const rest = await done(
    "GET",
    `${path},display&cursor=${encodeURIComponent(first.next_cursor)}`,
  );
  expect(rest.next_cursor).toBeNull();
  seen.push(...rest.data.map((row: { item: Item }) => row.item));
  expect(new Set(seen.map(({ id }) => id)).size).toBe(200);
  for (const item of seen)
    expect(item.display).toEqual({
      name: smile.repeat(120),
      preview: `${smile.repeat(239)}…`,
    });
});
