import { afterAll, afterEach, beforeAll, describe, expect, it } from "vitest";
import { createHash, randomBytes } from "node:crypto";
import { once } from "node:events";
import {
  createServer,
  type IncomingMessage,
  type ServerResponse,
} from "node:http";
import {
  createServer as createTcpServer,
  type AddressInfo,
  type Server,
} from "node:net";
import { gzipSync } from "node:zlib";
import { MarfaClient } from "../../client/api.js";
import type { ApiResponse } from "../../client/types.js";
import {
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  stopFreshServers,
  type FreshServer,
} from "../../utils/fresh-server.js";
import {
  callTool,
  connectMcp,
  toolError,
  toolResult,
  type McpConnection,
} from "../../utils/mcp.js";
import { expectMatchesSchema } from "../../utils/openapi.js";
import { pollUntil } from "../../utils/wait.js";

// A server of its own, since the run's server has the rate limiter off and allows private addresses.
// Each file host listens on loopback, and the `resolve:<hostname>` fault has the server judge a public address and connect to the loopback one.
const PUBLIC_ADDRESS = "93.184.216.34";
const TO_LOOPBACK = `${PUBLIC_ADDRESS}>127.0.0.1`;
const FETCHES_AT_ONCE = 4;
const FETCHES_PER_WINDOW = 30;
const MAX_BYTES = 4096;

let server: FreshServer;
let owner: MarfaClient;
const hosts: Server[] = [];

beforeAll(async () => {
  server = await bootFreshServer("blob-fetch", {
    MARFA_RATE_LIMIT_ENABLED: "true",
    MARFA_ALLOW_PRIVATE_ADDRESSES: "true",
  });
  owner = new MarfaClient({
    baseUrl: server.apiUrl,
    apiKey: server.managementKey,
  });
  await change({ file_fetch_max_bytes: MAX_BYTES });
}, FRESH_SERVER_TIMEOUT_MS);

afterEach(async () => {
  await server.clearFault();
  await Promise.all(
    hosts.splice(0).map(async (host) => {
      const closed = once(host, "close");
      host.close();
      if ("closeAllConnections" in host)
        (host.closeAllConnections as () => void)();
      await closed;
    }),
  );
});

afterAll(stopFreshServers, 2 * FRESH_SERVER_TIMEOUT_MS);

async function change(settings: Record<string, unknown>): Promise<void> {
  const patched = await owner.patchConfig(settings);
  expect(patched.status, JSON.stringify(patched.error)).toBe(200);
}

interface Door {
  id: string;
  key: string;
  client: MarfaClient;
}

let minted = 0;

/** A key of the test's own, since a credential has 30 fetches a window. */
async function newDoor(
  type_permissions: Record<string, string> = { "*": "write" },
): Promise<Door> {
  minted += 1;
  const label = `blob-fetch-${String(minted)}-${randomBytes(4).toString("hex")}`;
  const made = await new MarfaClient({
    baseUrl: server.apiUrl,
    apiKey: server.workingKey,
  }).createKey({ label, source: label, type_permissions });
  expect(made.status, JSON.stringify(made.error)).toBe(201);
  return {
    id: made.data.id,
    key: made.data.key,
    client: new MarfaClient({
      baseUrl: server.apiUrl,
      apiKey: made.data.key,
    }),
  };
}

interface Stored {
  hash: string;
  mime_type: string;
  size_bytes: number;
  filename?: string;
}

function fetchFrom(door: Door, url: unknown): Promise<ApiResponse<Stored>> {
  return door.client.rawRequest<Stored>("/blobs/fetch", {
    method: "POST",
    body: { url } as never,
  });
}

async function withTool<T>(
  door: Door,
  run: (tool: McpConnection) => Promise<T>,
): Promise<T> {
  const tool = await connectMcp(server.apiUrl, door.key);
  try {
    return await run(tool);
  } finally {
    await tool.close();
  }
}

const saveWith = (tool: McpConnection, url: string) =>
  callTool(tool, "marfa_create", { url });

interface FileHost {
  port: number;
  hits(): number;
  seen: IncomingMessage[];
  at(name: string, path?: string): Promise<string>;
}

async function listening(host: Server, address: string, port = 0) {
  hosts.push(host);
  host.listen(port, address);
  await once(host, "listening");
  return (host.address() as AddressInfo).port;
}

async function fileHost(
  respond: (req: IncomingMessage, res: ServerResponse) => void,
): Promise<FileHost> {
  const seen: IncomingMessage[] = [];
  const port = await listening(
    createServer((req, res) => {
      seen.push(req);
      respond(req, res);
    }),
    "127.0.0.1",
  );
  return {
    port,
    seen,
    hits: () => seen.length,
    at: async (name, path = "/file") => {
      await server.setFault(`resolve:${name}=${TO_LOOPBACK}`);
      return `http://${name}:${String(port)}${path}`;
    },
  };
}

const plain = (body: string | Uint8Array) =>
  fileHost((_req, res) => {
    res.writeHead(200, { "Content-Type": "text/plain" });
    res.end(body);
  });

/** Bytes no other test sends, so a hash that is not held was never stored. */
const unique = (label: string) => `${label} ${randomBytes(12).toString("hex")}`;

const hashOf = (bytes: string | Uint8Array) =>
  `sha256:${createHash("sha256").update(bytes).digest("hex")}`;

function refusal(answer: ApiResponse<Stored>) {
  const error = answer.error?.error;
  return { status: answer.status, code: error?.code, details: error?.details };
}

const notFetched = (reason: string, more: Record<string, unknown> = {}) => ({
  status: 409,
  code: "file_not_fetched",
  details: { reason, ...more },
});

async function held(hash: string): Promise<boolean> {
  const read = await owner.headBlob(hash);
  expect([200, 404]).toContain(read.status);
  return read.status === 200;
}

describe("a file fetched from an address", () => {
  it("stores the file at a public address, and answers the hash, type and size an upload of the same bytes gets", async () => {
    const door = await newDoor();
    const body = unique("minutes");
    const host = await plain(body);
    const fetched = await fetchFrom(door, await host.at("files.test"));
    expect(fetched.status, JSON.stringify(fetched.error)).toBe(201);
    await expectMatchesSchema("POST", "/blobs/fetch", 201, fetched.data);
    expect(fetched.data).toEqual({
      hash: hashOf(body),
      mime_type: "text/plain",
      size_bytes: body.length,
    });
    const uploaded = await door.client.uploadBlob(
      new TextEncoder().encode(body),
      "text/plain",
    );
    expect(uploaded.status).toBe(201);
    expect(uploaded.data).toEqual(fetched.data);
    const read = await owner.downloadBlob(fetched.data.hash);
    expect(new TextDecoder().decode(read.data)).toBe(body);
  });

  it("lets the credential that asked name the bytes in an item, and no other credential", async () => {
    const [asked, other] = [await newDoor(), await newDoor()];
    const host = await plain(unique("proof"));
    const fetched = await fetchFrom(asked, await host.at("proof.test"));
    expect(fetched.status).toBe(201);
    const file = {
      type: "core.file",
      properties: {
        title: "Proof",
        blob_ref: fetched.data.hash,
        mime_type: fetched.data.mime_type,
      },
    };
    const refused = await other.client.createItem(file);
    expect(refused.error?.error.code).toBe("blob_not_found");
    const saved = await asked.client.createItem(file);
    expect(saved.status, JSON.stringify(saved.error)).toBe(201);
    expect((await asked.client.headBlob(fetched.data.hash)).status).toBe(200);
  });

  it("records the host's media type without its parameters and in lower case, and octet-stream where the host names none", async () => {
    const door = await newDoor();
    const host = await fileHost((req, res) => {
      if (req.url === "/typed")
        res.setHeader("Content-Type", "Text/HTML; Charset=UTF-8");
      res.end(unique("typed"));
    });
    const typed = await fetchFrom(door, await host.at("typed.test", "/typed"));
    expect(typed.data.mime_type).toBe("text/html");
    const none = await fetchFrom(door, await host.at("typed.test", "/none"));
    expect(none.data.mime_type).toBe("application/octet-stream");
  });

  it("answers the last part of the name the host gives the file, and no filename where it gives none", async () => {
    const door = await newDoor();
    const cases: [string | undefined, string | undefined][] = [
      ['attachment; filename="minutes.pdf"', "minutes.pdf"],
      ["inline; filename=minutes.pdf; size=3", "minutes.pdf"],
      ['attachment; filename="../../etc/passwd"', "passwd"],
      ['attachment; filename="C:\\docs\\plan.pdf"', "plan.pdf"],
      ['attachment; filename="tab\there.pdf"', "tabhere.pdf"],
      [`attachment; filename="${"n".repeat(300)}"`, "n".repeat(200)],
      ['attachment; filename=".."', undefined],
      ['attachment; filename="docs/."', undefined],
      ['attachment; filename="docs/"', undefined],
      ['attachment; filename=""', undefined],
      ["attachment", undefined],
      [undefined, undefined],
    ];
    const host = await fileHost((req, res) => {
      const named = cases[Number(req.url?.slice(1))]?.[0];
      if (named !== undefined) res.setHeader("Content-Disposition", named);
      res.end("named");
    });
    for (const [index, [sent, name]] of cases.entries()) {
      const url = await host.at("named.test", `/${String(index)}`);
      const fetched = await fetchFrom(door, url);
      expect(fetched.status, sent).toBe(201);
      expect(fetched.data.filename, sent).toBe(name);
      expect("filename" in fetched.data, sent).toBe(name !== undefined);
    }
  });

  it("fetches from a port, an internationalized name and a path of eight kilobytes, and sends the host no fragment", async () => {
    const door = await newDoor();
    const host = await plain("addressed");
    await server.setFault(`resolve:xn--bcher-kva.test=${TO_LOOPBACK}`);
    const path = `/${"p".repeat(8191)}`;
    const fetched = await fetchFrom(
      door,
      `http://bücher.test:${String(host.port)}${path}?q=1&r=%20#fragment`,
    );
    expect(fetched.status, JSON.stringify(fetched.error)).toBe(201);
    expect(host.seen[0]?.url).toBe(`${path}?q=1&r=%20`);
    expect(host.seen[0]?.headers.host).toBe(
      `xn--bcher-kva.test:${String(host.port)}`,
    );
  });

  it("stores what the host compressed as the file it is, and counts the size after it is decompressed", async () => {
    const door = await newDoor();
    const small = unique("compressed");
    const large = "x".repeat(MAX_BYTES + 1);
    // The witness: what travels is inside the limit either way.
    expect(gzipSync(large).length).toBeLessThan(MAX_BYTES);
    const host = await fileHost((req, res) => {
      res.writeHead(200, {
        "Content-Type": "text/plain",
        "Content-Encoding": "gzip",
      });
      res.end(gzipSync(req.url === "/small" ? small : large));
    });
    const stored = await fetchFrom(door, await host.at("gzip.test", "/small"));
    expect(stored.data).toMatchObject({
      hash: hashOf(small),
      size_bytes: small.length,
    });
    const refused = await fetchFrom(door, await host.at("gzip.test", "/large"));
    expect(refusal(refused)).toEqual(notFetched("too_large"));
    expect(await held(hashOf(large))).toBe(false);
  });
});

describe("what a fetch asks of its caller", () => {
  it("refuses an address that is not a plain http or https one 400, naming url, without connecting", async () => {
    const door = await newDoor();
    const host = await plain("plain");
    const url = await host.at("plain.test");
    const long = `${"a".repeat(63)}.`.repeat(4);
    for (const bad of [
      "",
      "not an address",
      "/file",
      "http://",
      "ftp://plain.test/file",
      "file:///etc/passwd",
      "data:text/plain,hello",
      url.replace("http://", "http://user@"),
      url.replace("http://", "http://user:secret@"),
      url.replace("http://", "http://:secret@"),
      `http://${long}test/file`,
    ]) {
      expect(refusal(await fetchFrom(door, bad)), bad).toEqual({
        status: 400,
        code: "validation_error",
        details: { field: "url" },
      });
    }
    expect(host.hits()).toBe(0);
    // The witness: the same address with no user information is fetched.
    expect((await fetchFrom(door, url)).status).toBe(201);
    expect(host.hits()).toBe(1);
  });

  it("refuses a body that is not an object holding url alone", async () => {
    const door = await newDoor();
    const host = await plain("body");
    const url = await host.at("body.test");
    const send = (body: string, type = "application/json") =>
      door.client.rawRequest<Stored>("/blobs/fetch", {
        method: "POST",
        body,
        headers: { "Content-Type": type },
      });
    const whole = JSON.stringify({ url });
    for (const [body, type] of [
      [""],
      ["{"],
      [JSON.stringify([url])],
      [JSON.stringify(url)],
      ["{}"],
      [JSON.stringify({ url: null })],
      [JSON.stringify({ url: [url] })],
      [JSON.stringify({ url, mime_type: "text/plain" })],
      [whole, "text/plain"],
    ] as const) {
      expect((await send(body, type)).status, body).toBe(400);
    }
    expect(host.hits()).toBe(0);
    // The witness: the object alone is taken.
    expect((await send(whole)).status).toBe(201);
  });

  it("refuses a credential that may not upload 403, whatever it sends, without connecting", async () => {
    const reader = await newDoor({ "*": "read" });
    const host = await plain("denied");
    const url = await host.at("denied.test");
    for (const sent of [url, "not an address", "http://127.0.0.1/", 5]) {
      expect(refusal(await fetchFrom(reader, sent))).toMatchObject({
        status: 403,
        code: "type_not_permitted",
      });
    }
    expect(host.hits()).toBe(0);
    // The witness: a credential that may upload reaches the host.
    expect((await fetchFrom(await newDoor(), url)).status).toBe(201);
    expect(host.hits()).toBe(1);
  });

  it("takes no session cookie for a credential, from the instance's own origin or another", async () => {
    const host = await plain("cookie");
    const url = await host.at("cookie.test");
    const own = new URL(server.apiUrl).origin;
    const { ownerCookie } = server;
    for (const origin of [own, "https://elsewhere.example"]) {
      const answer = await fetch(`${server.apiUrl}/blobs/fetch`, {
        method: "POST",
        headers: {
          Cookie: ownerCookie,
          Origin: origin,
          "Content-Type": "application/json",
        },
        body: JSON.stringify({ url }),
      });
      expect(answer.status, origin).toBe(401);
    }
    expect(host.hits()).toBe(0);
    // The witness: the session is live, and a door that takes one answers it.
    const vendors = await fetch(`${server.apiUrl}/app-vendors`, {
      headers: { Cookie: ownerCookie },
    });
    expect(vendors.status).toBe(200);
  });

  it("answers the first of two refusals", async () => {
    const [door, reader] = [await newDoor(), await newDoor({ "*": "read" })];
    const ask = (from: MarfaClient, path: string, body: unknown) =>
      from.rawRequest<Stored>(path, {
        method: "POST",
        body: body as never,
      });
    const inside = "http://127.0.0.1/";
    const nobody = new MarfaClient({ baseUrl: server.apiUrl, apiKey: "none" });
    expect((await ask(nobody, "/blobs/fetch?bogus=1", {})).status).toBe(401);
    expect((await ask(reader.client, "/blobs/fetch?bogus=1", {})).status).toBe(
      403,
    );
    const stray = await ask(door.client, "/blobs/fetch?bogus=1", {});
    expect(refusal(stray)).toMatchObject({
      status: 400,
      details: { unknown_parameters: ["bogus"] },
    });
    const extra = await ask(door.client, "/blobs/fetch", { url: "", more: 1 });
    expect(refusal(extra).details).toMatchObject({
      unknown_body_fields: ["more"],
    });
    try {
      await change({ file_fetch_enabled: false });
      expect((await fetchFrom(door, "")).status).toBe(400);
      expect(refusal(await fetchFrom(door, inside))).toEqual(
        notFetched("disabled"),
      );
    } finally {
      await change({ file_fetch_enabled: true });
    }
    // The witness: with fetching on, the same address meets the last of them.
    expect(refusal(await fetchFrom(door, inside))).toEqual(
      notFetched("not_public"),
    );
  });
});

describe("a fetch that would reach a private address", () => {
  it("refuses an address that is not public, however it is written, without connecting", async () => {
    const door = await newDoor();
    const host = await plain("private");
    for (const name of [
      "127.0.0.1",
      "127.1",
      "2130706433",
      "0x7f000001",
      "0177.0.0.1",
      "0.0.0.0",
      "10.0.0.5",
      "172.16.0.1",
      "192.168.1.1",
      "100.64.0.1",
      "169.254.169.254",
      "[::1]",
      "[::]",
      "[::ffff:127.0.0.1]",
      "[::ffff:a00:5]",
      "[64:ff9b::7f00:1]",
      "[fd00::1]",
      "[fe80::1]",
    ]) {
      const refused = await fetchFrom(
        door,
        `http://${name}:${String(host.port)}/file`,
      );
      expect(refusal(refused), name).toEqual(notFetched("not_public"));
    }
    expect(host.hits()).toBe(0);
    // The witness: the same host behind a public address is reached.
    expect((await fetchFrom(door, await host.at("open.test"))).status).toBe(
      201,
    );
    expect(host.hits()).toBe(1);
  });

  it("refuses a name when any address it resolves to is not public, without connecting", async () => {
    const door = await newDoor();
    const host = await plain("named");
    const url = await host.at("mixed.test");
    for (const answers of [
      "127.0.0.1",
      "10.0.0.5>127.0.0.1",
      "169.254.169.254>127.0.0.1",
      "::1>127.0.0.1",
      "fd00::1>127.0.0.1",
      `${TO_LOOPBACK},10.0.0.5>127.0.0.1`,
      `10.0.0.5>127.0.0.1,${TO_LOOPBACK}`,
    ]) {
      await server.setFault(`resolve:mixed.test=${answers}`);
      expect(refusal(await fetchFrom(door, url)), answers).toEqual(
        notFetched("not_public"),
      );
    }
    expect(host.hits()).toBe(0);
    // The witness: the name with public addresses alone is reached.
    await server.setFault(`resolve:mixed.test=${TO_LOOPBACK},${TO_LOOPBACK}`);
    expect((await fetchFrom(door, url)).status).toBe(201);
    expect(host.hits()).toBe(1);
  });

  it("connects to the address it judged when a second lookup of the name would answer another", async () => {
    const door = await newDoor();
    const judged = await plain(unique("judged"));
    let decoyHits = 0;
    await listening(
      createServer((_req, res) => {
        decoyHits += 1;
        res.end("decoy");
      }),
      "::1",
      judged.port,
    );
    const url = `http://rebound.test:${String(judged.port)}/file`;
    // The witness: the decoy answers a server that is sent to it.
    await server.setFault(`resolve:rebound.test=${PUBLIC_ADDRESS}>::1`);
    expect((await fetchFrom(door, url)).data.size_bytes).toBe("decoy".length);
    expect(decoyHits).toBe(1);
    await server.setFault(`resolve:rebound.test=${TO_LOOPBACK};10.0.0.5>::1`);
    const fetched = await fetchFrom(door, url);
    expect(fetched.status, JSON.stringify(fetched.error)).toBe(201);
    expect(judged.hits()).toBe(1);
    expect(decoyHits).toBe(1);
  });

  it("does not follow a redirect to a private address", async () => {
    const door = await newDoor();
    const inner = await plain("inner");
    const outer = await fileHost((req, res) => {
      res.writeHead(Number(req.url?.slice(1)), {
        Location: `http://127.0.0.1:${String(inner.port)}/file`,
      });
      res.end("moved");
    });
    const codes = [301, 302, 303, 307, 308];
    for (const code of codes) {
      const url = await outer.at("moved.test", `/${String(code)}`);
      expect(refusal(await fetchFrom(door, url)), String(code)).toEqual(
        notFetched("redirect"),
      );
    }
    expect(outer.hits()).toBe(codes.length);
    expect(inner.hits()).toBe(0);
  });
});

describe("a fetch the host does not complete", () => {
  it("answers the status of a host that answers no success", async () => {
    const door = await newDoor();
    const host = await fileHost((req, res) => {
      res.writeHead(Number(req.url?.slice(1)));
      res.end("no file");
    });
    for (const status of [401, 404, 500]) {
      const url = await host.at("status.test", `/${String(status)}`);
      expect(refusal(await fetchFrom(door, url))).toEqual(
        notFetched("status", { status }),
      );
    }
  });

  it("gives up on a host that sends headers and then nothing, once the time is spent", async () => {
    const door = await newDoor();
    const host = await fileHost((_req, res) => {
      res.writeHead(200, { "Content-Length": "5" });
      res.write("a");
    });
    try {
      await change({ file_fetch_timeout_seconds: 1 });
      const url = await host.at("stalled.test");
      expect(refusal(await fetchFrom(door, url))).toEqual(
        notFetched("timeout"),
      );
      expect(host.hits()).toBe(1);
    } finally {
      await change({ file_fetch_timeout_seconds: null });
    }
  });

  it("answers unreachable for a name with no address, a closed port and a file that ends early", async () => {
    const door = await newDoor();
    const unknown = await fetchFrom(door, "http://nowhere.invalid/file");
    expect(refusal(unknown)).toEqual(notFetched("unreachable"));

    const closed = createTcpServer();
    const port = await listening(closed, "127.0.0.1");
    hosts.splice(hosts.indexOf(closed), 1);
    closed.close();
    await once(closed, "close");
    await server.setFault(`resolve:closed.test=${TO_LOOPBACK}`);
    const shut = await fetchFrom(
      door,
      `http://closed.test:${String(port)}/file`,
    );
    expect(refusal(shut)).toEqual(notFetched("unreachable"));

    const part = unique("part");
    const host = await fileHost((_req, res) => {
      res.writeHead(200, { "Content-Length": String(part.length + 10) });
      res.write(part, () => res.destroy());
    });
    const short = await fetchFrom(door, await host.at("short.test"));
    expect(refusal(short)).toEqual(notFetched("unreachable"));
    expect(await held(hashOf(part))).toBe(false);
  });

  it("refuses a file over the limit, whether or not the host declares its length, and stores nothing", async () => {
    const door = await newDoor();
    const body = unique("large").padEnd(MAX_BYTES + 1, "x");
    const host = await fileHost((req, res) => {
      if (req.url === "/declared")
        res.setHeader("Content-Length", String(body.length));
      else res.setHeader("Transfer-Encoding", "chunked");
      res.end(body);
    });
    const refused = async (path: string) =>
      refusal(await fetchFrom(door, await host.at("large.test", path)));
    expect(await refused("/declared")).toEqual(notFetched("too_large"));
    expect(await refused("/chunked")).toEqual(notFetched("too_large"));
    expect(await held(hashOf(body))).toBe(false);
    expect(await server.scratch()).toEqual([]);
    try {
      // The witness: a limit one byte higher stores the same file.
      await change({ file_fetch_max_bytes: MAX_BYTES + 1 });
      const url = await host.at("large.test", "/chunked");
      expect((await fetchFrom(door, url)).data.hash).toBe(hashOf(body));
      expect(await held(hashOf(body))).toBe(true);
    } finally {
      await change({ file_fetch_max_bytes: MAX_BYTES });
    }
  });

  it("refuses a file of no bytes with reason empty at both doors", async () => {
    const door = await newDoor();
    const host = await fileHost((req, res) => {
      res.writeHead(req.url === "/none" ? 204 : 200);
      res.end();
    });
    const url = await host.at("empty.test");
    expect(refusal(await fetchFrom(door, url))).toEqual(notFetched("empty"));
    expect(
      refusal(await fetchFrom(door, await host.at("empty.test", "/none"))),
    ).toEqual(notFetched("empty"));
    await withTool(door, async (tool) => {
      expect(toolError(await saveWith(tool, url))).toMatchObject({
        code: "file_not_fetched",
        reason: "empty",
      });
    });
  });

  it("answers the refusals an upload of the bytes would meet", async () => {
    const door = await newDoor();
    const body = unique("no room");
    const host = await plain(body);
    const url = await host.at("room.test");
    await server.setFault("fail:blob-write");
    const uploaded = await door.client.uploadBlob(
      new TextEncoder().encode(body),
      "text/plain",
    );
    await server.setFault("fail:blob-write");
    const fetched = await fetchFrom(door, url);
    expect(fetched.status).toBe(507);
    expect(fetched.error).toEqual(uploaded.error);
    expect(await held(hashOf(body))).toBe(false);
    // The witness: with the store writing again, the same file is stored.
    expect((await fetchFrom(door, url)).status).toBe(201);
  });
});

describe("the limits both doors share", () => {
  it("refuses a fifth fetch at once at both doors, whichever door the four came through", async (context) => {
    const door = await newDoor();
    const finish: (() => void)[] = [];
    const host = await fileHost((_req, res) => {
      res.writeHead(200, { "Content-Type": "text/plain" });
      res.write("a");
      finish.push(() => res.end("b"));
    });
    const url = await host.at("busy.test");
    await withTool(door, async (tool) => {
      const saving = [saveWith(tool, url), saveWith(tool, url)];
      const fetching = [fetchFrom(door, url), fetchFrom(door, url)];
      try {
        await pollUntil(
          "four fetches to reach the host",
          () => (finish.length === FETCHES_AT_ONCE ? true : undefined),
          context.signal,
        );
        expect(toolError(await saveWith(tool, url))).toMatchObject({
          reason: "busy",
        });
        // Each asks for a fetch, so together they spend the window's 30.
        for (let n = FETCHES_AT_ONCE + 1; n < FETCHES_PER_WINDOW; n += 1) {
          const asked = n % 2 === 0 ? url : "http://127.0.0.1/";
          expect(refusal(await fetchFrom(door, asked))).toEqual(
            notFetched("busy"),
          );
        }
        expect((await fetchFrom(door, url)).status).toBe(429);
        expect(host.hits()).toBe(FETCHES_AT_ONCE);
      } finally {
        for (const end of finish.splice(0)) end();
      }
      // The witness: the four were being made, and finish.
      for (const saved of await Promise.all(saving)) toolResult(saved);
      for (const done of await Promise.all(fetching))
        expect(done.status).toBe(201);
    });
  });

  it("refuses a credential's 31st fetch in a window at both doors, and not another credential's", async () => {
    const [spent, other] = [await newDoor(), await newDoor()];
    const inside = "http://127.0.0.1/";
    await withTool(spent, async (tool) => {
      for (let asked = 0; asked < FETCHES_PER_WINDOW; asked += 2) {
        expect(refusal(await fetchFrom(spent, inside))).toEqual(
          notFetched("not_public"),
        );
        expect(toolError(await saveWith(tool, inside))).toMatchObject({
          reason: "not_public",
        });
      }
      const refused = await fetchFrom(spent, inside);
      expect(refusal(refused)).toMatchObject({
        status: 429,
        code: "rate_limited",
      });
      expect(Number(refused.headers.get("Retry-After"))).toBeGreaterThan(0);
      expect(toolError(await saveWith(tool, inside))).toMatchObject({
        reason: "rate_limited",
      });
    });
    try {
      await change({ file_fetch_enabled: false });
      expect(refusal(await fetchFrom(spent, inside))).toEqual(
        notFetched("disabled"),
      );
    } finally {
      await change({ file_fetch_enabled: true });
    }
    expect(refusal(await fetchFrom(other, inside))).toEqual(
      notFetched("not_public"),
    );
  });

  it("refuses at both doors while fetching is off, without connecting", async () => {
    const door = await newDoor();
    const host = await plain("switched off");
    const url = await host.at("off.test");
    try {
      await change({ file_fetch_enabled: false });
      expect(refusal(await fetchFrom(door, url))).toEqual(
        notFetched("disabled"),
      );
      await withTool(door, async (tool) => {
        expect(toolError(await saveWith(tool, url))).toMatchObject({
          reason: "disabled",
        });
      });
      expect(host.hits()).toBe(0);
    } finally {
      await change({ file_fetch_enabled: true });
    }
    // The witness: with fetching on again the host is reached.
    expect((await fetchFrom(door, url)).status).toBe(201);
    expect(host.hits()).toBe(1);
  });

  it("applies a changed setting to the next fetch without a restart, and refuses a value outside its rule", async () => {
    const door = await newDoor();
    const host = await plain("0123456789");
    const url = await host.at("live.test");
    try {
      await change({ file_fetch_max_bytes: 9 });
      expect(refusal(await fetchFrom(door, url))).toEqual(
        notFetched("too_large"),
      );
      await change({
        file_fetch_max_bytes: 10,
        file_fetch_enabled: true,
        file_fetch_timeout_seconds: 3600,
      });
      expect((await fetchFrom(door, url)).status).toBe(201);
      for (const wrong of [
        { file_fetch_max_bytes: 0 },
        { file_fetch_max_bytes: 1.5 },
        { file_fetch_timeout_seconds: 0 },
        { file_fetch_timeout_seconds: 3601 },
        { file_fetch_enabled: "sometimes" },
      ]) {
        const patched = await owner.patchConfig(wrong);
        expect(patched.status, JSON.stringify(wrong)).toBe(400);
      }
    } finally {
      await change({
        file_fetch_max_bytes: MAX_BYTES,
        file_fetch_timeout_seconds: null,
      });
    }
  });
});

describe("what a fetch leaves behind", () => {
  async function recorded(door: Door, host: string) {
    const page = await owner.listAudit({
      action: "blob.fetch",
      q: host,
      limit: 50,
    });
    expect(page.status, JSON.stringify(page.error)).toBe(200);
    return page.data.data
      .filter((entry) => entry.key_id === door.id)
      .reverse()
      .map((entry) => entry.details as Record<string, unknown>);
  }

  it("records a fetch the same way at both doors, with nothing of its path, query or user information", async () => {
    const door = await newDoor();
    const body = unique("audited");
    const host = await plain(body);
    const url = await host.at(
      "audited.test",
      "/secret-path?token=secret-query",
    );
    const named = "secret-user:secret-word@";
    expect((await fetchFrom(door, url)).status).toBe(201);
    await withTool(door, async (tool) => {
      toolResult(await saveWith(tool, url));
    });
    const address = {
      scheme: "http",
      host: `audited.test:${String(host.port)}`,
      path_length: "/secret-path".length,
      path_sha256: createHash("sha256").update("/secret-path").digest("hex"),
      query_length: "token=secret-query".length,
    };
    const fetched = {
      ...address,
      outcome: "fetched",
      size_bytes: body.length,
    };
    expect(await recorded(door, "audited.test")).toEqual([
      fetched,
      { ...fetched, via: "mcp" },
    ]);

    const inside = "http://10.0.0.5/secret-path?token=secret-query";
    const withUser = url.replace("http://", `http://${named}`);
    expect((await fetchFrom(door, inside)).status).toBe(409);
    expect((await fetchFrom(door, withUser)).status).toBe(400);
    const [refused] = await recorded(door, "10.0.0.5");
    expect(refused).toMatchObject({ host: "10.0.0.5", outcome: "not_public" });
    const [malformed] = await recorded(door, "bad_url");
    expect(malformed).toEqual({
      address_length: withUser.length,
      outcome: "bad_url",
    });
    const everything = JSON.stringify(
      (await owner.listAudit({ action: "blob.fetch", limit: 200 })).data.data,
    );
    expect(everything).toContain("audited.test");
    expect(everything).not.toContain("secret-");
  });

  it("finishes and records a fetch whose caller went away, and keeps no part of a file that ends early", async (context) => {
    const door = await newDoor();
    const bodies = { whole: unique("whole"), broken: unique("broken") };
    const waiting = new Map<string, ServerResponse>();
    const host = await fileHost((req, res) => {
      const name = req.url?.slice(1) as keyof typeof bodies;
      res.writeHead(200, {
        "Content-Length": String(
          bodies[name].length + (name === "whole" ? 0 : 5),
        ),
      });
      res.write(bodies[name].slice(0, 4));
      waiting.set(name, res);
    });
    const leaveDuring = async (name: keyof typeof bodies) => {
      const url = await host.at(`${name}.test`, `/${name}`);
      const leaving = new AbortController();
      const asked = fetch(`${server.apiUrl}/blobs/fetch`, {
        method: "POST",
        headers: {
          Authorization: `Bearer ${door.key}`,
          "Content-Type": "application/json",
        },
        body: JSON.stringify({ url }),
        signal: leaving.signal,
      });
      const res = await pollUntil(
        `the fetch of ${name} to reach the host`,
        () => waiting.get(name),
        context.signal,
      );
      leaving.abort();
      await expect(asked).rejects.toThrow();
      return res;
    };
    const outcomeOf = (name: string) =>
      pollUntil(
        `the record of ${name}`,
        async () => (await recorded(door, `${name}.test`))[0],
        context.signal,
      );

    const whole = await leaveDuring("whole");
    whole.end(bodies.whole.slice(4));
    expect(await outcomeOf("whole")).toMatchObject({ outcome: "fetched" });
    expect(await held(hashOf(bodies.whole))).toBe(true);

    const broken = await leaveDuring("broken");
    // The witness: what has arrived is spooled while the fetch runs.
    await pollUntil(
      "the spooled part",
      async () => ((await server.scratch()).length > 0 ? true : undefined),
      context.signal,
    );
    broken.write(bodies.broken.slice(4), () => broken.destroy());
    expect(await outcomeOf("broken")).toMatchObject({ outcome: "unreachable" });
    expect(await held(hashOf(bodies.broken))).toBe(false);
    expect(await server.scratch()).toEqual([]);
  });
});
