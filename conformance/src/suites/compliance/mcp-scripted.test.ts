import { afterAll, afterEach, beforeAll, describe, expect, it } from "vitest";
import {
  createServer,
  type IncomingMessage,
  type Server,
  type ServerResponse,
} from "node:http";
import { createHash } from "node:crypto";
import { v7 as uuidv7 } from "uuid";
import { MarfaClient } from "../../client/api.js";
import {
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  stopFreshServers,
  type FreshServer,
} from "../../utils/fresh-server.js";
import {
  connect,
  issuerOrigin,
  registerApp,
  signIn,
} from "../../utils/signed-in.js";
import {
  callTool,
  connectMcp,
  toolError,
  toolResult,
  type McpConnection,
} from "../../utils/mcp.js";

const sha256 = (text: string): string =>
  createHash("sha256").update(text).digest("hex");

// A file host resolved by the `resolve:<hostname>=<public>><loopback>` fault, so the server's check sees a public address and its socket reaches loopback.
const PUBLIC_ADDRESS = "93.184.216.34";
const FETCH_MAX_BYTES = 4096;
const CONFIRMATION_LIFE_MS = 5 * 60 * 1000;
const FETCHES_AT_ONCE = 4;
const FETCHES_PER_WINDOW = 30;

let server: FreshServer;
let mcp: McpConnection;
const hosts: Server[] = [];

beforeAll(async () => {
  server = await bootFreshServer("mcp-scripted", {
    MARFA_RATE_LIMIT_ENABLED: "true",
  });
  const stored = await new MarfaClient({
    baseUrl: server.apiUrl,
    apiKey: server.workingKey,
  }).patchConfig({ file_fetch_max_bytes: FETCH_MAX_BYTES });
  if (stored.status !== 200) {
    throw new Error(
      `the fetch limit was not stored: ${JSON.stringify(stored.error)}`,
    );
  }
  mcp = await connectMcp(server.apiUrl, server.workingKey);
}, FRESH_SERVER_TIMEOUT_MS);

afterEach(async () => {
  await server.clearFault();
  await Promise.all(
    hosts.splice(0).map(
      (host) =>
        new Promise<void>((resolve) => {
          host.closeAllConnections();
          host.close(() => {
            resolve();
          });
        }),
    ),
  );
});

afterAll(async () => {
  await mcp?.close();
  await stopFreshServers();
}, 2 * FRESH_SERVER_TIMEOUT_MS);

async function newKey(label: string): Promise<string> {
  const minted = await new MarfaClient({
    baseUrl: server.apiUrl,
    apiKey: server.workingKey,
  }).createKey({
    label: `mcp-scripted-${label}`,
    source: `mcp-scripted-${label}`,
  });
  expect(minted.status, JSON.stringify(minted.error)).toBe(201);
  return minted.data.key;
}

async function connectWithNewKey(label: string): Promise<McpConnection> {
  return connectMcp(server.apiUrl, await newKey(label));
}

function owner(): MarfaClient {
  return new MarfaClient({
    baseUrl: server.apiUrl,
    apiKey: server.workingKey,
  });
}

interface FileHost {
  port: number;
  hits(): number;
  at(name: string, path: string): Promise<string>;
}

async function fileHost(
  respond: (req: IncomingMessage, res: ServerResponse) => void,
): Promise<FileHost> {
  let hits = 0;
  const host = createServer((req, res) => {
    hits += 1;
    respond(req, res);
  });
  hosts.push(host);
  await new Promise<void>((resolve) =>
    host.listen(0, "127.0.0.1", () => {
      resolve();
    }),
  );
  const address = host.address();
  if (typeof address !== "object" || address === null) {
    throw new Error("the file host did not bind");
  }
  return {
    port: address.port,
    hits: () => hits,
    at: async (name, path) => {
      await server.setFault(`resolve:${name}=${PUBLIC_ADDRESS}>127.0.0.1`);
      return `http://${name}:${String(address.port)}${path}`;
    },
  };
}

describe("marfa_create with a file", () => {
  it("saves a file from a public address as a file item with its bytes and address", async () => {
    const host = await fileHost((_req, res) => {
      res.writeHead(200, { "Content-Type": "application/pdf" });
      res.end("%PDF-1.7 minutes");
    });
    const url = await host.at("files.test", "/minutes.pdf");
    const created = toolResult(await callTool(mcp, "marfa_create", { url }));
    expect(created).toMatchObject({
      type: "core.file",
      title: "minutes.pdf",
      file: { mime_type: "application/pdf", size_bytes: 16 },
    });
    const item = await owner().getItem(created.id as string);
    expect(item.data.item.properties).toMatchObject({
      blob_ref: (created.file as { hash: string }).hash,
      source_url: url,
    });
  });

  it("refuses a file at a loopback address with file_not_fetched and reason not_public, without connecting", async () => {
    const host = await fileHost((_req, res) => {
      res.end("private");
    });
    const error = toolError(
      await callTool(mcp, "marfa_create", {
        url: `http://127.0.0.1:${String(host.port)}/private`,
      }),
    );
    expect(error).toMatchObject({
      code: "file_not_fetched",
      reason: "not_public",
    });
    expect(host.hits()).toBe(0);
  });

  it("refuses an address that is not a plain http or https one with reason bad_url, without connecting", async () => {
    const host = await fileHost((_req, res) => {
      res.end("plain");
    });
    const url = await host.at("plain.test", "/file");
    for (const bad of [
      "not an address",
      "ftp://plain.test/file",
      url.replace("http://", "http://user:secret@"),
      url.padEnd(65_001, "e"),
    ]) {
      const error = toolError(
        await callTool(mcp, "marfa_create", { url: bad }),
      );
      expect(error, bad.slice(0, 80)).toMatchObject({
        code: "file_not_fetched",
        reason: "bad_url",
      });
    }
    expect(host.hits()).toBe(0);
    // The witness: the same address with nothing added is fetched.
    toolResult(await callTool(mcp, "marfa_create", { url }));
    expect(host.hits()).toBe(1);
  });

  it("follows a redirect to the file, and saves the address it was given as source_url", async () => {
    const inner = await fileHost((_req, res) => {
      res.writeHead(200, { "Content-Type": "application/pdf" });
      res.end("%PDF-1.7 moved");
    });
    const to = await inner.at("arrived.test", "/signed?token=short-lived");
    const outer = await fileHost((_req, res) => {
      res.writeHead(302, { Location: to });
      res.end();
    });
    const url = await outer.at("moved.test", "/file.pdf");
    const created = toolResult(await callTool(mcp, "marfa_create", { url }));
    expect(created).toMatchObject({
      title: "file.pdf",
      file: { mime_type: "application/pdf", size_bytes: 14 },
    });
    expect([outer.hits(), inner.hits()]).toEqual([1, 1]);
    const item = await owner().getItem(created.id as string);
    expect(item.data.item.properties.source_url).toBe(url);
  });

  it("answers each reason a host's answer is refused for with file_not_fetched and that reason", async () => {
    const host = await fileHost((req, res) => {
      if (req.url === "/inside")
        res.writeHead(302, { Location: "http://10.0.0.5/file" });
      else if (req.url === "/round") res.writeHead(302, { Location: "/round" });
      else if (req.url === "/encoded")
        res.writeHead(200, { "Content-Encoding": "br" });
      else if (req.url === "/short")
        res.writeHead(200, { "Content-Length": "10" });
      if (req.url === "/short") res.write("part", () => res.destroy());
      else res.end(req.url === "/empty" ? "" : "bytes");
    });
    for (const [path, reason] of [
      ["/inside", "not_public"],
      ["/round", "redirect"],
      ["/encoded", "encoded"],
      ["/short", "unreachable"],
      ["/empty", "empty"],
    ] as const) {
      const url = await host.at("refused.test", path);
      const error = toolError(await callTool(mcp, "marfa_create", { url }));
      expect(error, path).toMatchObject({ code: "file_not_fetched", reason });
    }
  });

  it("refuses a file larger than file_fetch_max_bytes with reason too_large and saves nothing", async () => {
    const host = await fileHost((_req, res) => {
      res.writeHead(200, {
        "Content-Type": "video/mp4",
        "Content-Length": String(2 * 1024 * 1024 * 1024),
      });
      res.write("x".repeat(FETCH_MAX_BYTES));
    });
    const url = await host.at("large.test", "/movie.mp4");
    const error = toolError(await callTool(mcp, "marfa_create", { url }));
    expect(error).toMatchObject({
      code: "file_not_fetched",
      reason: "too_large",
    });
    const videos = await owner().listItems({ type: "core.file.video" });
    expect(videos.data.data).toHaveLength(0);
  });

  it("answers a chat file whose link has gone with file_not_fetched and the status", async () => {
    const host = await fileHost((_req, res) => {
      res.writeHead(404);
      res.end();
    });
    const url = await host.at("chat.test", "/files/gone");
    const error = toolError(
      await callTool(mcp, "marfa_create", {
        file: { download_url: url, file_id: "file_gone" },
      }),
    );
    expect(error).toMatchObject({
      code: "file_not_fetched",
      reason: "status",
      status: 404,
    });
  });

  it("answers a repeated save naming attach_to as attached, with one edge", async () => {
    const agent = await connectWithNewKey("attach-repeat");
    try {
      const note = await owner().createItem({
        type: "core.note",
        properties: { title: "Receipts" },
      });
      expect(note.status).toBe(201);
      const host = await fileHost((_req, res) => {
        res.writeHead(200, { "Content-Type": "application/pdf" });
        res.end("%PDF-1.7 receipt");
      });
      const args = {
        id: uuidv7(),
        url: await host.at("receipts.test", "/receipt.pdf"),
        attach_to: note.data.item.id,
      };
      const first = toolResult(await callTool(agent, "marfa_create", args));
      expect(first).toMatchObject({
        created: true,
        attached_to: note.data.item.id,
      });

      const again = toolResult(await callTool(agent, "marfa_create", args));
      expect(again).toMatchObject({
        id: args.id,
        created: false,
        attached_to: note.data.item.id,
      });
      const edges = await owner().listItemEdges(args.id, {
        edge_type: "attached-to",
      });
      expect(edges.data.data.map((edge) => edge.to_id)).toEqual([
        note.data.item.id,
      ]);
    } finally {
      await agent.close();
    }
  });

  it("refuses to attach a file to the item in the trash a repeat lands on, by source_id or id, and writes no edge", async () => {
    const key = await newKey("attach-in-trash");
    const agent = await connectMcp(server.apiUrl, key);
    const api = new MarfaClient({ baseUrl: server.apiUrl, apiKey: key });
    try {
      const host = await fileHost((_req, res) => {
        res.writeHead(200, { "Content-Type": "application/pdf" });
        res.end("%PDF-1.7 receipt");
      });
      const url = await host.at("trash.test", "/receipt.pdf");
      for (const lands of [
        { source_id: `receipt-${uuidv7()}` },
        { id: uuidv7() },
      ]) {
        const note = await owner().createItem({
          type: "core.note",
          properties: { title: "Receipts" },
        });
        expect(note.status).toBe(201);
        const target = note.data.item.id;
        const attachedTo = async (): Promise<string[]> => {
          const listed = await owner().listItemBackrefs(target, {
            edge_type: "attached-to",
          });
          expect(listed.status, JSON.stringify(listed.error)).toBe(200);
          return listed.data.data.map((edge) => edge.from_id);
        };
        const first = toolResult(
          await callTool(agent, "marfa_create", { ...lands, url }),
        );
        expect(first.created, JSON.stringify(lands)).toBe(true);
        const id = first.id as string;
        expect((await owner().deleteItem(id)).status).toBe(200);

        const refused = toolError(
          await callTool(agent, "marfa_create", {
            ...lands,
            url,
            attach_to: target,
          }),
        );
        const patched = await api.updateItem(id, {
          version: first.version as number,
          properties: { title: "renamed" },
        });
        expect(patched.status).toBe(404);
        const direct = patched.error?.error;
        expect(direct?.details).toEqual({ trashed: true });
        expect(refused, JSON.stringify(lands)).toMatchObject({
          code: direct?.code,
          message: direct?.message,
          details: direct?.details,
          item: { id },
        });
        expect((await owner().getItem(id, "any")).data.item.state).toBe(
          "trashed",
        );

        // An edge from an item in the trash is not listed, so the item is restored before the edges are read.
        expect((await owner().restoreItem(id)).status).toBe(200);
        expect(await attachedTo()).toEqual([]);
        // The witness: the same call attaches the file once the item is out of the trash.
        const attached = toolResult(
          await callTool(agent, "marfa_create", {
            ...lands,
            url,
            attach_to: target,
          }),
        );
        expect(attached, JSON.stringify(lands)).toMatchObject({
          id,
          created: false,
          updated: true,
          attached_to: target,
        });
        expect(await attachedTo()).toEqual([id]);
      }
    } finally {
      await agent.close();
    }
  });

  it("names the saved item when an attach fails after the save wrote, and the item as it stands when the save wrote nothing", async () => {
    const agent = await connectWithNewKey("attach-failed");
    try {
      const host = await fileHost((_req, res) => {
        res.writeHead(200, { "Content-Type": "application/pdf" });
        res.end("%PDF-1.7 invoice");
      });
      const url = await host.at("invoices.test", "/invoice.pdf");
      const nowhere = uuidv7();
      for (const lands of [
        { source_id: `invoice-${uuidv7()}` },
        { id: uuidv7() },
      ]) {
        const made = toolError(
          await callTool(agent, "marfa_create", {
            ...lands,
            url,
            attach_to: nowhere,
          }),
        );
        expect(made.code, JSON.stringify(lands)).toBe("item_not_found");
        const saved = made.saved as { id: string; version: number };
        expect(typeof saved.id).toBe("string");
        expect(made).not.toHaveProperty("item");
        const stored = await owner().getItem(saved.id);
        expect(stored.data.item.version).toBe(saved.version);

        const repeat = toolError(
          await callTool(agent, "marfa_create", {
            ...lands,
            url,
            attach_to: nowhere,
          }),
        );
        expect(repeat, JSON.stringify(lands)).toMatchObject({
          code: "item_not_found",
          item: { id: saved.id, version: saved.version },
        });
        expect(repeat).not.toHaveProperty("saved");
        const kept = await owner().getItem(saved.id);
        expect(kept.data.item.version).toBe(saved.version);
      }

      // A repeat by source_id that changes the item wrote, so it names the item saved.
      const sourceId = `invoice-${uuidv7()}`;
      const first = toolError(
        await callTool(agent, "marfa_create", {
          source_id: sourceId,
          url,
          attach_to: nowhere,
        }),
      );
      const id = (first.saved as { id: string }).id;
      const changed = toolError(
        await callTool(agent, "marfa_create", {
          source_id: sourceId,
          url,
          properties: { title: "Invoice, renamed" },
          attach_to: nowhere,
        }),
      );
      expect(changed).toMatchObject({ code: "item_not_found", saved: { id } });
      expect(changed).not.toHaveProperty("item");
      const renamed = await owner().getItem(id);
      expect(renamed.data.item.properties.title).toBe("Invoice, renamed");
    } finally {
      await agent.close();
    }
  });

  it("challenges an app's repeated save that wrote nothing when its attach lacks a scope, and answers the tool's error when the save wrote", async () => {
    const origin = await issuerOrigin(server);
    const cookie = await signIn(server, origin);
    const scope = "core.file:read core.file:write core.note:read";
    const app = await registerApp(server, scope);
    const accessToken = (await connect(server, origin, cookie, app, scope))
      .access_token!;
    const note = await owner().createItem({
      type: "core.note",
      properties: { title: "Contracts" },
    });
    expect(note.status).toBe(201);
    const host = await fileHost((_req, res) => {
      res.writeHead(200, { "Content-Type": "application/pdf" });
      res.end("%PDF-1.7 contract");
    });
    const args = {
      id: uuidv7(),
      url: await host.at("contracts.test", "/contract.pdf"),
      attach_to: note.data.item.id,
    };
    const call = () =>
      fetch(`${server.apiUrl}/mcp`, {
        method: "POST",
        headers: {
          authorization: `Bearer ${accessToken}`,
          "content-type": "application/json",
          accept: "application/json, text/event-stream",
        },
        body: JSON.stringify({
          jsonrpc: "2.0",
          id: 1,
          method: "tools/call",
          params: { name: "marfa_create", arguments: args },
        }),
      });

    const wrote = await call();
    expect(wrote.status).toBe(200);
    const text = await wrote.text();
    expect(text).toContain("type_not_permitted");
    expect(text).toContain("saved");
    expect((await owner().getItem(args.id)).status).toBe(200);

    const challenged = await call();
    expect(challenged.status).toBe(403);
    const header = challenged.headers.get("www-authenticate") ?? "";
    expect(header).toContain('error="insufficient_scope"');
    expect(header).toContain('scope="edge.attached-to:write"');
    await challenged.body?.cancel();
  });

  it("leaves file out of a repeated save whose stored item holds other bytes", async () => {
    const agent = await connectWithNewKey("other-bytes");
    try {
      let body = "first bytes";
      const host = await fileHost((_req, res) => {
        res.writeHead(200, { "Content-Type": "text/plain" });
        res.end(body);
      });
      const args = {
        id: uuidv7(),
        url: await host.at("notes.test", "/a.txt"),
      };
      const first = toolResult(await callTool(agent, "marfa_create", args));
      // The witness: a save that wrote the item describes its file.
      expect(first).toHaveProperty("file.size_bytes", 11);

      body = "other bytes, longer";
      const again = toolResult(await callTool(agent, "marfa_create", args));
      expect(again).toMatchObject({ id: args.id, created: false });
      expect(again).not.toHaveProperty("file");
    } finally {
      await agent.close();
    }
  });
});

describe("marfa_create's fetches", () => {
  it("records each fetch with its scheme, host and outcome, and its path and query only as lengths and a hash", async () => {
    const host = await fileHost((req, res) => {
      if (req.url?.startsWith("/gone") === true) {
        res.writeHead(404);
        res.end();
        return;
      }
      res.writeHead(200, { "Content-Type": "text/plain" });
      res.end("agenda");
    });
    const query = "signature=kept-out-of-the-log";
    const saved = await host.at("audit.test", `/agenda.txt?${query}`);
    const gone = await host.at("audit.test", "/gone");
    const connection = await connectWithNewKey("audit");
    try {
      toolResult(await callTool(connection, "marfa_create", { url: saved }));
      toolError(await callTool(connection, "marfa_create", { url: gone }));
    } finally {
      await connection.close();
    }
    const audit = await new MarfaClient({
      baseUrl: server.apiUrl,
      apiKey: server.managementKey,
    }).listAudit({ action: "blob.fetch", q: "audit.test", limit: 10 });
    expect(audit.status, JSON.stringify(audit.error)).toBe(200);
    const entries = audit.data.data.reverse();
    expect(entries.map((entry) => entry.details)).toMatchObject([
      {
        scheme: "http",
        host: `audit.test:${String(host.port)}`,
        path_length: "/agenda.txt".length,
        path_sha256: sha256("/agenda.txt"),
        query_length: query.length,
        outcome: "fetched",
      },
      {
        scheme: "http",
        host: `audit.test:${String(host.port)}`,
        path_length: "/gone".length,
        path_sha256: sha256("/gone"),
        query_length: 0,
        outcome: "status",
      },
    ]);
    const [first, second] = entries;
    expect(first?.key_id).not.toBeNull();
    expect(second?.key_id).toBe(first?.key_id);
    expect(JSON.stringify(entries)).not.toContain("kept-out-of-the-log");
    expect(JSON.stringify(entries)).not.toContain("agenda.txt");
  });

  it("refuses a fifth fetch at once with reason busy, without connecting", async () => {
    const finish: (() => void)[] = [];
    const host = await fileHost((_req, res) => {
      res.writeHead(200, { "Content-Type": "text/plain" });
      res.write("a");
      finish.push(() => res.end("b"));
    });
    // Each of two credentials holds the two fetches that one may.
    const holders = [
      await connectWithNewKey("busy-first"),
      await connectWithNewKey("busy-second"),
    ];
    const connection = await connectWithNewKey("busy");
    try {
      const held = [];
      for (let i = 0; i < FETCHES_AT_ONCE; i++) {
        const url = await host.at("busy.test", `/held-${String(i)}`);
        const holder = holders[i % holders.length]!;
        held.push(callTool(holder, "marfa_create", { url }));
      }
      await expect.poll(() => finish.length).toBe(FETCHES_AT_ONCE);
      const url = await host.at("busy.test", "/one-more");
      const error = toolError(
        await callTool(connection, "marfa_create", { url }),
      );
      expect(error).toMatchObject({ code: "file_not_fetched", reason: "busy" });
      expect(host.hits()).toBe(FETCHES_AT_ONCE);
      for (const end of finish.splice(0)) end();
      // The witness: the fetches it was making were made and saved.
      for (const answer of await Promise.all(held)) {
        expect(toolResult(answer)).toMatchObject({ type: "core.file" });
      }
    } finally {
      for (const end of finish.splice(0)) end();
      for (const opened of [connection, ...holders]) await opened.close();
    }
  });

  it("refuses a credential's 31st fetch in a window with reason rate_limited, and not another credential's", async () => {
    const first = await connectWithNewKey("rate-first");
    const second = await connectWithNewKey("rate-second");
    try {
      const url = "http://127.0.0.1:9/private";
      for (let i = 0; i < FETCHES_PER_WINDOW; i++) {
        expect(
          toolError(await callTool(first, "marfa_create", { url })),
        ).toMatchObject({ reason: "not_public" });
      }
      const refused = toolError(await callTool(first, "marfa_create", { url }));
      expect(refused).toMatchObject({
        code: "file_not_fetched",
        reason: "rate_limited",
      });
      expect(refused.retry_after_seconds).toBeGreaterThan(0);
      expect(
        toolError(await callTool(second, "marfa_create", { url })),
      ).toMatchObject({ reason: "not_public" });
    } finally {
      await first.close();
      await second.close();
    }
  });

  it(
    "refuses url and file with reason disabled while file_fetch_enabled is false, without connecting",
    async () => {
      const host = await fileHost((_req, res) => {
        res.writeHead(200, { "Content-Type": "text/plain" });
        res.end("agenda");
      });
      const url = await host.at("off.test", "/agenda.txt");
      // The witness: a server with fetching on fetches the file.
      toolResult(await callTool(mcp, "marfa_create", { url }));
      expect(host.hits()).toBe(1);

      const off = await bootFreshServer("mcp-scripted-off");
      const switched = await new MarfaClient({
        baseUrl: off.apiUrl,
        apiKey: off.workingKey,
      }).patchConfig({ file_fetch_enabled: false });
      expect(switched.status, JSON.stringify(switched.error)).toBe(200);
      await off.setFault(`resolve:off.test=${PUBLIC_ADDRESS}>127.0.0.1`);
      const connection = await connectMcp(off.apiUrl, off.workingKey);
      try {
        for (const args of [
          { url },
          { file: { download_url: url, file_id: "file_off" } },
        ]) {
          expect(
            toolError(await callTool(connection, "marfa_create", args)),
          ).toMatchObject({ code: "file_not_fetched", reason: "disabled" });
        }
        expect(host.hits()).toBe(1);
      } finally {
        await connection.close();
        await off.stop();
      }
    },
    FRESH_SERVER_TIMEOUT_MS,
  );

  it("applies a stored file_fetch_max_bytes and file_fetch_enabled to the next fetch without a restart", async () => {
    const host = await fileHost((_req, res) => {
      res.writeHead(200, { "Content-Type": "text/plain" });
      res.end("0123456789");
    });
    const url = await host.at("stored.test", "/ten.txt");
    const change = async (changes: Record<string, unknown>) => {
      const patched = await owner().patchConfig(changes);
      expect(patched.status, JSON.stringify(patched.error)).toBe(200);
    };
    try {
      await change({ file_fetch_max_bytes: 5 });
      expect(
        toolError(await callTool(mcp, "marfa_create", { url })),
      ).toMatchObject({ code: "file_not_fetched", reason: "too_large" });
      await change({ file_fetch_max_bytes: FETCH_MAX_BYTES });
      toolResult(await callTool(mcp, "marfa_create", { url }));
      await change({ file_fetch_enabled: false });
      expect(
        toolError(await callTool(mcp, "marfa_create", { url })),
      ).toMatchObject({ code: "file_not_fetched", reason: "disabled" });
      await change({
        file_fetch_enabled: true,
        file_fetch_timeout_seconds: 30,
      });
      toolResult(await callTool(mcp, "marfa_create", { url }));
      for (const refused of [
        { file_fetch_max_bytes: 0 },
        { file_fetch_timeout_seconds: 0 },
        { file_fetch_timeout_seconds: 3_601 },
        { file_fetch_enabled: "sometimes" },
      ]) {
        const patched = await owner().patchConfig(refused);
        expect(patched.status, JSON.stringify(refused)).toBe(400);
      }
    } finally {
      await owner().patchConfig({
        file_fetch_max_bytes: FETCH_MAX_BYTES,
        file_fetch_enabled: true,
      });
    }
  });
});

describe("a tool call's writes", () => {
  it("records a tool call's write with the caller's address and marks it as made through MCP", async () => {
    const direct = await owner().createItem({
      type: "core.note",
      properties: { body: "written directly" },
    });
    expect(direct.status, JSON.stringify(direct.error)).toBe(201);
    const created = toolResult(
      await callTool(mcp, "marfa_create", {
        type: "core.note",
        properties: { body: "written through MCP" },
      }),
    );
    const audit = new MarfaClient({
      baseUrl: server.apiUrl,
      apiKey: server.managementKey,
    });
    const entryFor = async (id: string) => {
      const page = await audit.listAudit({
        action: "item.create",
        resource_id: id,
      });
      expect(page.status, JSON.stringify(page.error)).toBe(200);
      expect(page.data.data).toHaveLength(1);
      return page.data.data[0];
    };
    const plain = await entryFor(direct.data.item.id);
    const through = await entryFor(created.id as string);
    expect(plain?.client_ip).not.toBeNull();
    expect(plain?.details).not.toHaveProperty("via");
    expect(through).toMatchObject({
      key_id: plain?.key_id,
      client_ip: plain?.client_ip,
      details: { via: "mcp" },
    });
  });
});

describe("marfa_update", () => {
  it("tags nothing when the item changes between the call's read and its tag write", async ({
    signal,
  }) => {
    const made = await owner().createItem({
      type: "core.note",
      properties: { body: "one" },
    });
    expect(made.status, JSON.stringify(made.error)).toBe(201);
    const { id, version } = made.data.item;
    await server.setFault("hold:write=item.tag@1");
    const pending = callTool(mcp, "marfa_update", {
      id,
      version,
      add_tags: ["late"],
    });
    await server.waitForHold("hold:write", signal);
    const moved = await owner().updateItem(id, {
      version,
      properties: { body: "two" },
    });
    expect(moved.status, JSON.stringify(moved.error)).toBe(200);
    await server.clearFault("hold:write");
    expect(toolError(await pending)).toMatchObject({
      code: "version_conflict",
      failed_step: "add_tags",
      applied: [],
      current: { id, version: version + 1 },
    });
    expect((await owner().getItem(id)).data.metadata.tags).toEqual([]);
  });
  it("writes no edge of a reverse name when the item changes between the call's read and its edge write", async ({
    signal,
  }) => {
    const save = async (type: string, properties: Record<string, unknown>) => {
      const made = await owner().createItem({ type, properties });
      expect(made.status, JSON.stringify(made.error)).toBe(201);
      return made.data.item;
    };
    const parent = await save("core.task", { title: "a parent" });
    const child = await save("core.note", { body: "one" });
    const control = await save("core.note", { body: "a control" });
    toolResult(
      await callTool(mcp, "marfa_update", {
        id: control.id,
        version: control.version,
        add_edges: [{ edge_type: "child-of", to_id: parent.id }],
      }),
    );
    expect((await owner().listItemBackrefs(control.id)).data.data).toHaveLength(
      1,
    );
    await server.setFault("hold:write=edge.create@1");
    const pending = callTool(mcp, "marfa_update", {
      id: child.id,
      version: child.version,
      add_edges: [{ edge_type: "child-of", to_id: parent.id }],
    });
    await server.waitForHold("hold:write", signal);
    const moved = await owner().updateItem(child.id, {
      version: child.version,
      properties: { body: "two" },
    });
    expect(moved.status, JSON.stringify(moved.error)).toBe(200);
    await server.clearFault("hold:write");
    expect(toolError(await pending)).toMatchObject({
      code: "version_conflict",
      failed_step: "add_edge child-of",
      applied: [],
      current: { id: child.id, version: child.version + 1 },
    });
    expect((await owner().listItemBackrefs(child.id)).data.data).toEqual([]);
  });
  it("adds no edge, by edge type or by reverse name, when the item is trashed between the call's read and its edge write", async ({
    signal,
  }) => {
    const save = async () => {
      const made = await owner().createItem({
        type: "core.note",
        properties: { body: "one" },
      });
      expect(made.status, JSON.stringify(made.error)).toBe(201);
      return made.data.item;
    };
    for (const edgeType of ["attached-to", "has-attachment"]) {
      const run = async (trash: boolean) => {
        const [item, other] = [await save(), await save()];
        await server.setFault("hold:write=edge.create@1");
        const pending = callTool(mcp, "marfa_update", {
          id: item.id,
          version: item.version,
          add_edges: [{ edge_type: edgeType, to_id: other.id }],
        });
        await server.waitForHold("hold:write", signal);
        if (trash) {
          expect((await owner().deleteItem(item.id)).status).toBe(200);
        }
        await server.clearFault("hold:write");
        const answer = await pending;
        const edges = await Promise.all([
          owner().listItemEdges(other.id),
          owner().listItemBackrefs(other.id),
        ]);
        return {
          answer,
          state: (await owner().getItem(other.id)).data.item?.state,
          edges: edges.flatMap((listed) => listed.data.data),
        };
      };
      // The witness: the same held call adds the edge where the item stays.
      const kept = await run(false);
      expect(toolResult(kept.answer).state, edgeType).toBe("active");
      expect(kept.edges, edgeType).toHaveLength(1);

      const refused = await run(true);
      expect(toolError(refused.answer), edgeType).toMatchObject({
        code: "item_not_found",
        failed_step: `add_edge ${edgeType}`,
        applied: [],
      });
      expect(refused.edges, edgeType).toEqual([]);
      expect(refused.state, edgeType).toBe("active");
    }
  });
  it("answers version_conflict when the item changes and the edge goes between the call's read and its removal", async ({
    signal,
  }) => {
    const save = async (type: string, properties: Record<string, unknown>) => {
      const made = await owner().createItem({ type, properties });
      expect(made.status, JSON.stringify(made.error)).toBe(201);
      return made.data.item;
    };
    for (const edgeType of ["parent-of", "child-of"]) {
      const run = async (change: boolean) => {
        const item = await save("core.note", { body: "one" });
        const other = await save("core.task", { title: "the other end" });
        const [from, to] =
          edgeType === "parent-of" ? [item, other] : [other, item];
        const linked = await owner().createEdge({
          from_id: from.id,
          to_id: to.id,
          edge_type: "parent-of",
        });
        expect(linked.status, JSON.stringify(linked.error)).toBe(201);
        await server.setFault("hold:write=edge.delete@1");
        const pending = callTool(mcp, "marfa_update", {
          id: item.id,
          version: item.version,
          remove_edges: [{ edge_type: edgeType, to_id: other.id }],
        });
        await server.waitForHold("hold:write", signal);
        if (change) {
          const moved = await owner().updateItem(item.id, {
            version: item.version,
            properties: { body: "two" },
          });
          expect(moved.status, JSON.stringify(moved.error)).toBe(200);
        }
        expect((await owner().deleteEdge(linked.data.edge.id)).status).toBe(
          200,
        );
        await server.clearFault("hold:write");
        return { item, error: toolError(await pending) };
      };
      // The witness: where only the edge went, the edge is what is missing.
      const gone = await run(false);
      expect(gone.error, edgeType).toMatchObject({
        code: "edge_not_found",
        failed_step: `remove_edge ${edgeType}`,
        applied: [],
      });
      expect(gone.error, edgeType).not.toHaveProperty("current");

      const { item, error } = await run(true);
      expect(error, edgeType).toMatchObject({
        code: "version_conflict",
        failed_step: `remove_edge ${edgeType}`,
        applied: [],
        current: { id: item.id, version: item.version + 1 },
      });
    }
  });
  it("removes no edge, by edge type or by reverse name, when the item is trashed between the call's read and its removal, and a restore of the host brings the part back", async ({
    signal,
  }) => {
    const save = async () => {
      const made = await owner().createItem({
        type: "core.note",
        properties: { body: "one" },
      });
      expect(made.status, JSON.stringify(made.error)).toBe(201);
      return made.data.item;
    };
    for (const edgeType of ["attached-to", "has-attachment"]) {
      const run = async (trash: boolean, edit = false) => {
        const [host, part] = [await save(), await save()];
        const linked = await owner().createEdge({
          from_id: part.id,
          to_id: host.id,
          edge_type: "attached-to",
        });
        expect(linked.status, JSON.stringify(linked.error)).toBe(201);
        const [item, other] =
          edgeType === "attached-to" ? [part, host] : [host, part];
        await server.setFault("hold:write=edge.delete@1");
        const pending = callTool(mcp, "marfa_update", {
          id: item.id,
          version: item.version,
          remove_edges: [{ edge_type: edgeType, to_id: other.id }],
        });
        await server.waitForHold("hold:write", signal);
        if (edit) {
          const edited = await owner().updateItem(item.id, {
            version: item.version,
            properties: { body: "two" },
          });
          expect(edited.status, JSON.stringify(edited.error)).toBe(200);
        }
        if (trash) {
          expect((await owner().deleteItem(host.id)).status).toBe(200);
        }
        await server.clearFault("hold:write");
        const answer = await pending;
        if (trash) {
          expect((await owner().restoreItem(host.id)).status).toBe(200);
        }
        return {
          answer,
          host: host.id,
          hosts: (await owner().listItemEdges(part.id)).data.data?.map(
            (edge) => edge.to_id,
          ),
          state: (await owner().getItem(part.id)).data.item?.state,
        };
      };
      // The witness: the same held call removes the edge where the host stays.
      const kept = await run(false);
      expect(toolResult(kept.answer).state, edgeType).toBe("active");
      expect(kept.hosts, edgeType).toEqual([]);

      for (const edit of [false, true]) {
        const told = `${edgeType}, edited: ${String(edit)}`;
        const refused = await run(true, edit);
        expect(refused.state, told).toBe("active");
        expect(refused.hosts, told).toEqual([refused.host]);
        expect(toolError(refused.answer), told).toMatchObject({
          code: "item_not_found",
          failed_step: `remove_edge ${edgeType}`,
          applied: [],
        });
      }
    }
  });
  it("changes no field and no tag when the item is edited and trashed between the call's read and that write", async ({
    signal,
  }) => {
    const steps = [
      {
        action: "item.update",
        step: "properties",
        sent: { properties: { body: "late" } },
      },
      { action: "item.tag", step: "add_tags", sent: { add_tags: ["late"] } },
      {
        action: "item.untag",
        step: "remove_tag kept",
        sent: { remove_tags: ["kept"] },
      },
    ];
    for (const { action, step, sent } of steps) {
      const run = async (trash: boolean) => {
        const made = await owner().createItem({
          type: "core.note",
          properties: { body: "one" },
          tags: ["kept"],
        });
        expect(made.status, JSON.stringify(made.error)).toBe(201);
        const { id, version } = made.data.item;
        await server.setFault(`hold:write=${action}@1`);
        const pending = callTool(mcp, "marfa_update", { id, version, ...sent });
        await server.waitForHold("hold:write", signal);
        const edited = await owner().updateItem(id, {
          version,
          properties: { body: "two" },
        });
        expect(edited.status, JSON.stringify(edited.error)).toBe(200);
        if (trash) expect((await owner().deleteItem(id)).status).toBe(200);
        await server.clearFault("hold:write");
        const error = toolError(await pending);
        if (trash) expect((await owner().restoreItem(id)).status).toBe(200);
        const { item, metadata } = (await owner().getItem(id)).data;
        expect(item?.properties.body, step).toBe("two");
        expect(metadata.tags, step).toEqual(["kept"]);
        return error;
      };
      const refused = { failed_step: step, applied: [] };
      // The witness: where the item is only edited, the version is what is refused.
      expect(await run(false), step).toMatchObject({
        code: "version_conflict",
        ...refused,
      });
      expect(await run(true), step).toMatchObject({
        code: "item_not_found",
        ...refused,
      });
    }
  });
  it("refuses the state step when the item is trashed between the call's read and its state write", async ({
    signal,
  }) => {
    const made = await owner().createItem({
      type: "core.note",
      properties: { body: "one" },
    });
    expect(made.status, JSON.stringify(made.error)).toBe(201);
    const { id, version } = made.data.item;
    await server.setFault("hold:write=item.transition@1");
    const pending = callTool(mcp, "marfa_update", {
      id,
      version,
      state: "archived",
      from: "active",
    });
    await server.waitForHold("hold:write", signal);
    const trashed = await owner().deleteItem(id);
    expect(trashed.status, JSON.stringify(trashed.error)).toBe(200);
    await server.clearFault("hold:write");
    expect(toolError(await pending)).toMatchObject({
      code: "state_conflict",
      details: { expected: "active", actual: "trashed" },
      failed_step: "state archived",
      applied: [],
    });
    const listed = await owner().listItems({
      state: "any",
      filter: `id eq "${id}"`,
      limit: 10,
    });
    expect(listed.data.data[0]?.state).toBe("trashed");
  });
});

describe("marfa_delete", () => {
  it("refuses a confirmation once five minutes have passed since the preview", async () => {
    const made = await owner().createItem({
      type: "core.note",
      properties: { body: "kept" },
    });
    expect(made.status, JSON.stringify(made.error)).toBe(201);
    const id = made.data.item.id;
    const preview = toolResult(
      await callTool(mcp, "marfa_delete", { ids: [id] }),
    );
    await server.advanceClock(CONFIRMATION_LIFE_MS + 1_000);
    const error = toolError(
      await callTool(mcp, "marfa_delete", {
        ids: [id],
        confirm: preview.confirm,
      }),
    );
    expect(error.code).toBe("confirmation_stale");
    expect((await owner().getItem(id)).data.item.state).toBe("active");
  });
  it("leaves every item as it was when the confirmed trash fails, and trashes them all without the fault", async () => {
    const save = async (body: string): Promise<string> => {
      const made = await owner().createItem({
        type: "core.note",
        properties: { body },
      });
      expect(made.status, JSON.stringify(made.error)).toBe(201);
      return made.data.item.id;
    };
    const first = await save("first parent of a failed trash");
    const second = await save("second parent of a failed trash");
    const child = await save("child of a failed trash");
    const linked = await owner().createEdge({
      from_id: second,
      to_id: child,
      edge_type: "parent-of",
    });
    expect(linked.status, JSON.stringify(linked.error)).toBe(201);
    const everyone = [first, second, child];
    const states = async () =>
      Promise.all(
        everyone.map(async (id) => (await owner().getItem(id)).data.item.state),
      );
    const ids = [first, second];
    const preview = toolResult(await callTool(mcp, "marfa_delete", { ids }));

    await server.setFault("fail:audit=items.trash");
    const failed = await callTool(mcp, "marfa_delete", {
      ids,
      confirm: preview.confirm,
    });
    // The witness that the fault acted on the trash, once.
    expect(
      (await server.faults()).find((fault) => fault.name === "fail:audit")
        ?.fired,
    ).toBe(1);
    expect(failed.isError).toBe(true);
    expect(await states()).toEqual(["active", "active", "active"]);

    // The witness: the same confirmation, with the fault gone, trashes all.
    await server.clearFault();
    const done = toolResult(
      await callTool(mcp, "marfa_delete", { ids, confirm: preview.confirm }),
    );
    expect(done.trashed).toEqual(ids);
    for (const id of everyone) {
      expect((await owner().getItem(id)).status).toBe(404);
    }
  });
  it("trashes none of the items when a child joins one of them between the confirmation's check and the trash", async ({
    signal,
  }) => {
    const save = async (body: string): Promise<string> => {
      const made = await owner().createItem({
        type: "core.note",
        properties: { body },
      });
      expect(made.status, JSON.stringify(made.error)).toBe(201);
      return made.data.item.id;
    };
    const first = await save("first parent");
    const second = await save("second parent");
    const late = await save("joins after the check");
    const ids = [first, second];
    const preview = toolResult(await callTool(mcp, "marfa_delete", { ids }));
    await server.setFault("hold:write=items.trash@1");
    const pending = callTool(mcp, "marfa_delete", {
      ids,
      confirm: preview.confirm,
    });
    await server.waitForHold("hold:write", signal);
    const linked = await owner().createEdge({
      from_id: second,
      to_id: late,
      edge_type: "parent-of",
    });
    expect(linked.status, JSON.stringify(linked.error)).toBe(201);
    await server.clearFault("hold:write");
    expect(toolError(await pending).code).toBe("trash_plan_changed");
    for (const id of [first, second, late]) {
      expect((await owner().getItem(id)).data.item.state).toBe("active");
    }
  });
});
