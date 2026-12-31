import { randomUUID } from "node:crypto";
import { readFileSync } from "node:fs";
import { afterAll, beforeAll, expect, it, vi } from "vitest";
import { mint } from "../../utils/connector-plugin.js";
import {
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  type FreshServer,
} from "../../utils/fresh-server.js";
import {
  instanceIdOf,
  itemLinks,
  unsetSignInOrigin,
} from "../../utils/item-links.js";
import { expectMatchesSchema } from "../../utils/openapi.js";
import { controlRequest, localFetch } from "../../utils/control-request.js";

let server: FreshServer;
beforeAll(async () => {
  server = await bootFreshServer("item-summaries");
  vi.stubEnv("MARFA_API_URL", server.apiUrl);
}, 2 * FRESH_SERVER_TIMEOUT_MS);
afterAll(async () => {
  await server?.stop();
  vi.unstubAllEnvs();
}, 2 * FRESH_SERVER_TIMEOUT_MS);
function owner(path: string, init: RequestInit = {}) {
  return localFetch(server.controlSocket, `${server.apiUrl}${path}`, init);
}
function key(path: string, body?: unknown) {
  return fetch(`${server.apiUrl}${path}`, {
    method: body === undefined ? "GET" : "POST",
    headers: {
      authorization: `Bearer ${server.workingKey}`,
      "content-type": "application/json",
    },
    ...(body === undefined ? {} : { body: JSON.stringify(body) }),
  });
}
interface Summary {
  id: string;
  name: string;
  source: string;
  created_at: string;
  web_url: string;
  app_url: string;
}
interface Page {
  data: Summary[];
  next_cursor: string | null;
}

it("names every built-in and custom type with bounded plain text and fallback fields", async () => {
  const upload = await fetch(`${server.apiUrl}/blobs`, {
    method: "POST",
    headers: {
      authorization: `Bearer ${server.workingKey}`,
      "content-type": "text/plain",
    },
    body: "file witness",
  });
  expect(upload.status).toBe(201);
  const { hash } = (await upload.json()) as { hash: string };
  const fields: Record<string, string> = {
    "core.bookmark": "title",
    "core.collection": "title",
    "core.conversation": "title",
    "core.entity": "name",
    "core.entity.person": "name",
    "core.entity.place": "name",
    "core.event": "title",
    "core.file": "title",
    "core.file.audio": "title",
    "core.file.image": "title",
    "core.file.video": "title",
    "core.file.webpage": "title",
    "core.highlight": "text",
    "core.media": "title",
    "core.media.album": "title",
    "core.media.article": "title",
    "core.media.book": "title",
    "core.media.episode": "title",
    "core.media.film": "title",
    "core.media.game": "title",
    "core.media.series": "title",
    "core.media.song": "title",
    "core.message": "body",
    "core.note": "title",
    "core.table": "title",
    "core.task": "title",
  };
  for (const [type, field] of Object.entries(fields)) {
    const properties: Record<string, unknown> = {
      [field]: "  Visible\tname\nprivate second line",
    };
    if (type === "core.note" || type === "core.media.article")
      properties.body = "private body";
    if (type === "core.message") properties.from = "sender";
    if (type === "core.table") properties.columns = { a: { type: "string" } };
    if (type.startsWith("core.file"))
      Object.assign(properties, { blob_ref: hash, mime_type: "text/plain" });
    const made = await key("/items", { type, properties });
    expect(made.status, `${type}: ${await made.text()}`).toBe(201);
    const result = await owner(`/items/summaries?type=${type}`);
    expect(result.status).toBe(200);
    expect(((await result.json()) as Page).data[0]?.name, type).toBe(
      type === "core.highlight" ? "Untitled" : "Visible name",
    );
  }
  const registered = await key("/types", {
    id: "user.named",
    fields: {
      heading: { type: "string" },
      body: { type: "string" },
      filename: { type: "string" },
      url: { type: "string" },
    },
    display_hints: { title_field: "heading", body_field: "body" },
  });
  expect(registered.status).toBe(201);
  for (const [properties, expected] of [
    [{ heading: " Custom name ", body: "Private" }, "Custom name"],
    [{ heading: "\r\n\t", body: "\n First line \r\nPrivate" }, "First line"],
    [{ filename: " document.pdf " }, "document.pdf"],
    [{ url: "https://example.test/" }, "https://example.test/"],
    [{}, "Untitled"],
    [{ heading: "😀".repeat(121) }, "😀".repeat(119) + "…"],
  ] as const) {
    const made = await key("/items", { type: "user.named", properties });
    expect(made.status).toBe(201);
    const { item } = (await made.json()) as { item: { id: string } };
    const result = await owner("/items/summaries?type=user.named");
    expect(
      ((await result.json()) as Page).data.find((row) => row.id === item.id)
        ?.name,
    ).toBe(expected);
  }
});

interface SharedHost {
  type: string;
  properties: Record<string, unknown>;
  state?: "trashed";
}
const SHARED = JSON.parse(
  readFileSync(
    new URL("../../../fixtures/item-display.json", import.meta.url),
    "utf8",
  ),
) as {
  types: Record<string, unknown>[];
  cases: {
    description: string;
    type: string;
    properties: Record<string, unknown>;
    name: string | null;
  }[];
  parts: {
    description: string;
    host: SharedHost;
    later_host?: SharedHost;
    edge_type: string;
    part: { type: string; properties: Record<string, unknown> };
    name: string;
  }[];
};

it("names every shared part case as a device does", async () => {
  // Registered here too, so the case does not lean on the one above.
  for (const type of SHARED.types) {
    const registered = await key("/types", type);
    expect([201, 409], await registered.text()).toContain(registered.status);
  }
  const made = async (shaped: {
    type: string;
    properties: Record<string, unknown>;
  }) => {
    const response = await key("/items", shaped);
    expect(response.status, await response.clone().text()).toBe(201);
    return ((await response.json()) as { item: { id: string } }).item.id;
  };
  const nameOf = async (type: string, id: string) => {
    let cursor: string | null = null;
    do {
      const result = await owner(
        `/items/summaries?type=${type}&limit=100${cursor === null ? "" : `&cursor=${encodeURIComponent(cursor)}`}`,
      );
      expect(result.status).toBe(200);
      const page = (await result.json()) as Page;
      const found = page.data.find((row) => row.id === id);
      if (found) return found.name;
      cursor = page.next_cursor;
    } while (cursor !== null);
    return undefined;
  };
  expect(SHARED.parts.length).toBeGreaterThan(0);
  for (const shared of SHARED.parts) {
    const { description, host, later_host, edge_type, part, name } = shared;
    const partId = await made(part);
    const hosts = later_host ? [host, later_host] : [host];
    const binned: string[] = [];
    for (const { type, properties, state } of hosts) {
      const hostId = await made({ type, properties });
      const edge = await key("/edges", {
        from_id: partId,
        to_id: hostId,
        edge_type,
      });
      expect(edge.status, `${description}: ${await edge.text()}`).toBe(201);
      if (state === "trashed") binned.push(hostId);
    }
    for (const id of binned) {
      const gone = await owner(`/items/${id}?version=1`, { method: "DELETE" });
      expect(gone.status, description).toBe(200);
    }
    // The bin takes the part once every host is there.
    if (binned.length === hosts.length) {
      const bin = await owner(`/trash?ids=${partId}`);
      expect(((await bin.json()) as Page).data, description).toEqual([
        expect.objectContaining({ id: partId, name: name ?? "Untitled" }),
      ]);
    } else {
      expect(await nameOf(part.type, partId), description).toBe(name);
    }
  }
});

it("pages name matches without leaking content or widening other owner reads", async () => {
  const before = await (await owner("/keys")).json();
  const created: string[] = [];
  for (let i = 0; i < 7; i++) {
    const made = await key("/items", {
      type: "core.note",
      properties: {
        title: i % 2 ? `Needle ${i}` : `Unmatched ${i}`,
        body: "Needle private-body-witness",
        notes: "private-notes-witness",
      },
      tags: ["private-tag-witness"],
    });
    expect(made.status).toBe(201);
    created.push(((await made.json()) as { item: { id: string } }).item.id);
  }
  const trash = await key("/items", {
    type: "core.note",
    state: "trashed",
    properties: { title: "Needle trash", body: "private trash" },
  });
  expect(trash.status).toBe(201);
  const witness = await key(`/items/${created[0]}`);
  expect(witness.status).toBe(200);
  expect(await witness.text()).toContain("private-body-witness");
  let cursor: string | null = null;
  const rows: Summary[] = [];
  do {
    const query = new URLSearchParams({
      type: "core.note",
      q: " needle ",
      limit: "2",
    });
    if (cursor) query.set("cursor", cursor);
    const response = await owner(`/items/summaries?${query}`);
    expect(response.status).toBe(200);
    const page = (await response.json()) as Page;
    await expectMatchesSchema("GET", "/items/summaries", 200, page);
    rows.push(...page.data);
    cursor = page.next_cursor;
  } while (cursor);
  expect(rows.map((row) => row.name)).toEqual([
    "Needle 5",
    "Needle 3",
    "Needle 1",
  ]);
  const instance = await instanceIdOf(server.apiUrl, server.workingKey);
  for (const row of rows) {
    expect(Object.keys(row).sort()).toEqual([
      "app_url",
      "created_at",
      "id",
      "name",
      "source",
      "type",
      "version",
      "web_url",
    ]);
    expect({ web_url: row.web_url, app_url: row.app_url }).toEqual(
      itemLinks(unsetSignInOrigin(server.apiUrl), instance, row.id),
    );
  }
  const noHit = await owner(
    "/items/summaries?type=core.note&q=private-body-witness",
  );
  expect(await noHit.json()).toEqual({ data: [], next_cursor: null });
  for (const suffix of ["include=properties", "cursor=invalid", "limit=0"]) {
    const error = await owner(`/items/summaries?type=core.note&${suffix}`);
    expect(error.status).toBe(400);
    expect(await error.text()).not.toContain("private-body-witness");
  }
  const local = await controlRequest(
    server.controlSocket,
    "/items/summaries?type=core.note&q=Needle",
  );
  expect(local.status).toBe(200);
  expect(local.body.data).toEqual(rows);
  const fromKey = await key("/items/summaries?type=core.note&q=Needle");
  expect(fromKey.status).toBe(200);
  expect(((await fromKey.json()) as { data: unknown[] }).data).toEqual(rows);
  expect((await fetch(`${server.apiUrl}/items/summaries`)).status).toBe(401);
  expect((await owner(`/items/${created[0]}`)).status).toBe(401);
  expect(await (await owner("/keys")).json()).toEqual(before);
});

// Before the case that narrows `core.note` by a source filter.
it("names a part with no title after its oldest host out of the bin, at read time", async () => {
  const send = async (method: string, path: string, body?: unknown) => {
    const response = await fetch(`${server.apiUrl}${path}`, {
      method,
      headers: {
        authorization: `Bearer ${server.workingKey}`,
        "content-type": "application/json",
      },
      ...(body === undefined ? {} : { body: JSON.stringify(body) }),
    });
    const text = await response.text();
    expect(response.status, `${method} ${path}: ${text}`).toBeLessThan(300);
    return JSON.parse(text) as { item: { id: string; version: number } };
  };
  const made = async (properties: Record<string, unknown>) =>
    (await send("POST", "/items", { type: "core.note", properties })).item;
  const edge = (from_id: string, to_id: string, edge_type: string) =>
    send("POST", "/edges", { from_id, to_id, edge_type });
  // Earlier cases write notes too, so every page is read.
  const nameOf = async (id: string) => {
    let cursor: string | null = null;
    do {
      const result = await owner(
        `/items/summaries?type=core.note&limit=100${cursor === null ? "" : `&cursor=${encodeURIComponent(cursor)}`}`,
      );
      expect(result.status).toBe(200);
      const page = (await result.json()) as Page;
      const found = page.data.find((row) => row.id === id);
      if (found) return found.name;
      cursor = page.next_cursor;
    } while (cursor !== null);
    return undefined;
  };

  const host = await made({ title: "Plan", body: "The plan" });
  const comment = await made({ body: "Looks good\nsecond line" });
  const reply = await made({ body: "Agreed" });
  const titled = await made({ title: "Kept", body: "Its own name" });
  await edge(comment.id, host.id, "comments-on");
  await edge(reply.id, comment.id, "comments-on");
  await edge(titled.id, host.id, "attached-to");

  expect(await nameOf(comment.id)).toBe("Comment On Plan");
  expect(await nameOf(reply.id)).toBe("Comment On Looks good");
  expect(await nameOf(titled.id)).toBe("Kept");
  const searched = await owner(
    `/items/summaries?type=core.note&q=${encodeURIComponent("comment on plan")}`,
  );
  expect(((await searched.json()) as Page).data.map((row) => row.id)).toEqual([
    comment.id,
  ]);

  await send("PATCH", `/items/${host.id}`, {
    properties: { title: "Plan v2" },
    version: host.version,
  });
  expect(await nameOf(comment.id)).toBe("Comment On Plan v2");

  const later = await made({ title: "Later" });
  await edge(comment.id, later.id, "attached-to");
  expect(await nameOf(comment.id)).toBe("Comment On Plan v2");
  await send("DELETE", `/items/${host.id}`);
  expect(await nameOf(comment.id)).toBe("Attached To Later");

  const long = await made({ title: "😀".repeat(121) });
  const bounded = await made({ body: "bounded" });
  await edge(bounded.id, long.id, "attached-to");
  expect(await nameOf(bounded.id)).toBe(
    `Attached To ${"😀".repeat(119 - "Attached To ".length)}…`,
  );
});
it("names a highlight after the item it is an excerpt of, and never by its passage", async () => {
  const send = async (method: string, path: string, body?: unknown) => {
    const response = await fetch(`${server.apiUrl}${path}`, {
      method,
      headers: {
        authorization: `Bearer ${server.workingKey}`,
        "content-type": "application/json",
      },
      ...(body === undefined ? {} : { body: JSON.stringify(body) }),
    });
    const text = await response.text();
    expect(response.status, `${method} ${path}: ${text}`).toBeLessThan(300);
    return JSON.parse(text) as { item: { id: string; version: number } };
  };
  const nameOf = async (type: string, id: string) => {
    let cursor: string | null = null;
    do {
      const result = await owner(
        `/items/summaries?type=${type}&limit=100${cursor === null ? "" : `&cursor=${encodeURIComponent(cursor)}`}`,
      );
      expect(result.status).toBe(200);
      const page = (await result.json()) as Page;
      const found = page.data.find((row) => row.id === id);
      if (found) return found.name;
      cursor = page.next_cursor;
    } while (cursor !== null);
    return undefined;
  };
  const book = (
    await send("POST", "/items", {
      type: "core.media.book",
      properties: { title: "Thinking, Fast and Slow" },
    })
  ).item;
  const passage = "Short";
  const made = async () =>
    (
      await send("POST", "/items", {
        type: "core.highlight",
        properties: { text: passage, note: "Mine" },
      })
    ).item;
  const first = await made();
  const second = await made();
  // The witness: the same passage names an item whose type lets its body
  // name it.
  const note = (
    await send("POST", "/items", {
      type: "core.note",
      properties: { body: passage },
    })
  ).item;
  expect(await nameOf("core.note", note.id)).toBe(passage);
  expect(await nameOf("core.highlight", first.id)).toBe("Untitled");

  for (const highlight of [first, second]) {
    await send("POST", "/edges", {
      from_id: highlight.id,
      to_id: book.id,
      edge_type: "excerpt-of",
    });
  }
  expect(await nameOf("core.highlight", first.id)).toBe(
    "Excerpt From Thinking, Fast and Slow",
  );
  expect(await nameOf("core.highlight", second.id)).toBe(
    "Excerpt From Thinking, Fast and Slow",
  );

  await send("DELETE", `/items/${book.id}`);
  await send("POST", `/items/${first.id}/restore`);
  expect(await nameOf("core.highlight", first.id)).toBe(
    "Excerpt From Thinking, Fast and Slow",
  );
  await send("POST", `/items/${book.id}/restore`);
  expect(await nameOf("core.highlight", first.id)).toBe(
    "Excerpt From Thinking, Fast and Slow",
  );
});

it("carries no fingerprint on a summary of an item a key is answered one for", async () => {
  const registered = await key("/types", {
    id: "user.fingerprint-summary",
    fields: { title: { type: "string" } },
  });
  expect(registered.status).toBe(201);
  const made = await key("/items", {
    type: "user.fingerprint-summary",
    properties: { title: "Summary without fingerprint" },
  });
  expect(made.status).toBe(201);
  const { item } = (await made.json()) as {
    item: { id: string; fingerprint: string | null };
  };
  // The witness: the same item, read through a key, is answered its fingerprint.
  expect(item.fingerprint).toMatch(/^1:[0-9a-f]{64}$/);
  const read = await key(`/items/${item.id}`);
  expect(await read.text()).toContain(item.fingerprint);
  const listed = await owner("/items/summaries?type=user.fingerprint-summary");
  expect(listed.status).toBe(200);
  const text = await listed.text();
  expect((JSON.parse(text) as Page).data.map((row) => row.id)).toEqual([
    item.id,
  ]);
  expect(text).not.toContain('"fingerprint"');
  expect(text).not.toContain(item.fingerprint!);
});

it("keeps archived items, exact types and source filtering while excluding system items", async () => {
  const archived = await key("/items", {
    type: "core.note",
    state: "archived",
    properties: { body: "Archived name" },
  });
  expect(archived.status).toBe(201);
  const minted = await owner("/keys", {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify({
      label: "System witness",
      source: "summary-system",
      type_permissions: { "system.folder": "write" },
    }),
  });
  expect(minted.status).toBe(201);
  const { key: systemKey } = (await minted.json()) as { key: string };
  const system = await fetch(`${server.apiUrl}/folders`, {
    method: "POST",
    headers: {
      authorization: `Bearer ${systemKey}`,
      "content-type": "application/json",
    },
    body: JSON.stringify({ title: "System name witness" }),
  });
  expect(system.status).toBe(201);
  const { item } = (await system.json()) as { item: { id: string } };
  const witness = await fetch(`${server.apiUrl}/items/${item.id}`, {
    headers: { authorization: `Bearer ${systemKey}` },
  });
  expect(witness.status).toBe(200);
  expect(await witness.text()).toContain("System name witness");
  const archiveList = await owner("/items/summaries?type=core.note&q=Archived");
  expect(
    ((await archiveList.json()) as Page).data.map((row) => row.name),
  ).toEqual(["Archived name"]);
  const exact = await owner("/items/summaries?type=core.file");
  expect(((await exact.json()) as Page).data).toHaveLength(1);
  const hiddenSystem = await owner("/items/summaries?type=system.folder");
  expect(await hiddenSystem.json()).toEqual({ data: [], next_cursor: null });
  const narrowed = await owner("/config", {
    method: "PATCH",
    headers: { "content-type": "application/json" },
    body: JSON.stringify({
      enforcement: {
        source_filter: {
          types: ["core.note"],
          sources: ["unwritten-summary-source"],
        },
      },
    }),
  });
  expect(narrowed.status).toBe(200);
  const hidden = await owner("/items/summaries?type=core.note");
  expect(await hidden.json()).toEqual({ data: [], next_cursor: null });
  const unaffected = await owner("/items/summaries?type=core.bookmark");
  expect(((await unaffected.json()) as Page).data).toHaveLength(1);
});
it("names a part after a host only for a credential that reads the host's type, in the summaries, the bin and a q match", async () => {
  const unique = randomUUID().slice(0, 8);
  const title = `Offer ${unique}`;
  const made = async (type: string, properties: unknown) => {
    const answer = await key("/items", { type, properties });
    expect(answer.status).toBe(201);
    return ((await answer.json()) as { item: Summary }).item.id;
  };
  const goneTitle = `Gone ${unique}`;
  const host = await made("core.note", { title });
  const goneHost = await made("core.note", { title: goneTitle });
  const [listed, binned, goneWithHost] = [
    await made("core.highlight", { text: "a passage" }),
    await made("core.highlight", { text: "another" }),
    await made("core.highlight", { text: "a third" }),
  ];
  for (const [from_id, to_id] of [
    [listed, host],
    [binned, host],
    [goneWithHost, goneHost],
  ]) {
    const edge = { from_id, to_id, edge_type: "excerpt-of" };
    expect((await key("/edges", edge)).status).toBe(201);
  }
  for (const id of [binned, goneHost]) {
    const trashed = await fetch(`${server.apiUrl}/items/${id}`, {
      method: "DELETE",
      headers: { authorization: `Bearer ${server.workingKey}` },
    });
    expect(trashed.status).toBe(200);
  }

  const doors = [
    ["/items/summaries", listed, title],
    ["/trash", binned, title],
    ["/trash", goneWithHost, goneTitle],
  ] as const;
  for (const [reads, readable] of [
    [{ "core.note": "read" }, true],
    [{}, false],
  ] as const) {
    const minted = await mint(
      server,
      `part-reach-${randomUUID()}`,
      ["items.purge"],
      { "core.highlight": "write", ...reads },
    );
    for (const [door, id, hostTitle] of doors) {
      const page = async (query: string) => {
        const answer = await fetch(
          `${server.apiUrl}${door}?type=core.highlight&${query}`,
          { headers: { authorization: `Bearer ${minted.key}` } },
        );
        expect(answer.status).toBe(200);
        return ((await answer.json()) as Page).data;
      };
      const row = (await page("limit=100")).find((held) => held.id === id);
      expect(row?.name, door).toBe(
        readable ? `Excerpt From ${hostTitle}` : "Untitled",
      );
      const found = await page(`q=${encodeURIComponent(hostTitle)}`);
      expect(
        found.map((held) => held.id),
        door,
      ).toEqual(readable ? [id] : []);
    }
  }
});
