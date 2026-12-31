import { afterAll, afterEach, beforeAll, describe, expect, it } from "vitest";
import { createHash, randomBytes } from "node:crypto";
import { once } from "node:events";
import {
  createServer,
  type IncomingMessage,
  type ServerResponse,
} from "node:http";
import { createServer as createHttpsServer } from "node:https";
import {
  createServer as createTcpServer,
  type AddressInfo,
  type Server,
  type Socket,
} from "node:net";
import { brotliCompressSync, deflateSync, gzipSync } from "node:zlib";
import { MarfaClient } from "../../client/api.js";
import type { ApiResponse } from "../../client/types.js";
import { controlRequest } from "../../utils/control-request.js";
import {
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  STOP_WITHIN_MS,
  stopFreshServers,
  type ArmedFault,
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
import { selfSigned } from "../../utils/self-signed.js";
import { pollUntil } from "../../utils/wait.js";

// A server of its own, since the run's server has the rate limiter off and allows private addresses.
// Each file host listens on loopback, and the `resolve:<hostname>` fault has the server judge a public address and connect to the loopback one.
const PUBLIC_ADDRESS = "93.184.216.34";
const TO_LOOPBACK = `${PUBLIC_ADDRESS}>127.0.0.1`;
const FETCHES_AT_ONCE = 4;
const FETCHES_FOR_ONE = 2;
const FETCHES_PER_WINDOW = 30;
const MOST_REDIRECTS = 5;
const MAX_BYTES = 4096;
const MOST_ADDRESS = 65_000;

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
    createServer({ maxHeaderSize: 2 * MOST_ADDRESS }, (req, res) => {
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

/** A header value whose bytes are `text` in `encoding`, since Node sends one byte for each character. */
const sentAs = (text: string, encoding: "utf8" | "latin1") =>
  Buffer.from(text, encoding).toString("latin1");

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

  /** Fetches a file under each `Content-Disposition`, and holds the answer to the name beside it. */
  async function expectNames(
    cases: [string | undefined, string | undefined][],
  ): Promise<void> {
    const door = await newDoor();
    const host = await fileHost((req, res) => {
      const named = cases[Number(req.url?.slice(1))]?.[0];
      if (named !== undefined) res.setHeader("Content-Disposition", named);
      // Node 26 sends a header's bytes unchanged only before a body given as bytes with no length known.
      res.write(Buffer.from("named"));
      res.end();
    });
    const url = await host.at("named.test", "/");
    for (const [index, [sent, name]] of cases.entries()) {
      const fetched = await fetchFrom(door, `${url}${String(index)}`);
      expect(fetched.status, sent).toBe(201);
      expect(fetched.data.filename, sent).toBe(name);
      expect("filename" in fetched.data, sent).toBe(name !== undefined);
    }
  }

  it("answers the last part of the name the host gives the file, and no filename where it gives none", async () => {
    await expectNames([
      ['attachment; filename="minutes.pdf"', "minutes.pdf"],
      ['attachment; filename="../../etc/passwd"', "passwd"],
      ["attachment; filename*=UTF-8''..%2F..%2Fetc%2Fpasswd", "passwd"],
      ['attachment; filename="C:\\docs\\plan.pdf"', "plan.pdf"],
      ['attachment; filename="C:\\\\docs\\\\plan.pdf"', "plan.pdf"],
      ['attachment; filename="tab\there.pdf"', "tabhere.pdf"],
      ["attachment; filename*=UTF-8''a%0D%0Ab.pdf", "ab.pdf"],
      ["attachment; filename*=UTF-8''a%E2%80%AEfdp.exe", "afdp.exe"],
      [
        sentAs('attachment; filename="a\u202e\u2066fdp.exe"', "utf8"),
        "afdp.exe",
      ],
      [`attachment; filename="${"n".repeat(300)}"`, "n".repeat(200)],
      ['attachment; filename=".."', undefined],
      ['attachment; filename="docs/."', undefined],
      ['attachment; filename="docs/"', undefined],
      ['attachment; filename=""', undefined],
      ["attachment; filename*=UTF-8''..", undefined],
      ['attachment; name="minutes.pdf"', undefined],
      ["attachment", undefined],
      [undefined, undefined],
    ]);
  });

  it("reads the filename parameter alone, quoted or not, in UTF-8 or Latin-1", async () => {
    await expectNames([
      ["inline; filename=minutes.pdf; size=3", "minutes.pdf"],
      ['attachment; filename="a\\"b.pdf"', 'a"b.pdf'],
      ['attachment; filename="a;b.pdf"; size=3', "a;b.pdf"],
      ['attachment; filename = "spaced.pdf"', "spaced.pdf"],
      ['attachment; FileName="cased.pdf"', "cased.pdf"],
      ['attachment; name="filename=inner"; filename="outer.pdf"', "outer.pdf"],
      ['name="filename=inner"; filename="outer.pdf"', "outer.pdf"],
      ["attachment; xfilename=bad; filename=good.pdf", "good.pdf"],
      ["original-filename=draft.pdf; filename=final.pdf", "final.pdf"],
      [sentAs('attachment; filename="café.pdf"', "utf8"), "café.pdf"],
      [sentAs('attachment; filename="café.pdf"', "latin1"), "café.pdf"],
    ]);
  });

  it("prefers a filename* it can read to filename, wherever each stands", async () => {
    const extended = "filename*=UTF-8''caf%C3%A9.pdf";
    const plainly = 'filename="cafe.pdf"';
    await expectNames([
      [`attachment; ${extended}`, "café.pdf"],
      ["attachment; filename*=utf-8'en'minutes.pdf", "minutes.pdf"],
      [`attachment; ${plainly}; ${extended}`, "café.pdf"],
      [`attachment; ${extended}; ${plainly}`, "café.pdf"],
      [`attachment; filename*=UTF-8''caf%E9.pdf; ${plainly}`, "cafe.pdf"],
      [`attachment; filename*=UTF-8''..; ${plainly}`, "cafe.pdf"],
    ]);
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
    const small = ["gzip", "GZIP", "x-gzip", "X-Gzip"].map(
      (coding) => [coding, unique(`compressed ${coding}`)] as const,
    );
    const large = "x".repeat(MAX_BYTES + 1);
    // The witness: what travels is inside the limit either way.
    expect(gzipSync(large).length).toBeLessThan(MAX_BYTES);
    const host = await fileHost((req, res) => {
      const [coding, body] = small[Number(req.url?.slice(1))] ?? [
        "gzip",
        large,
      ];
      res.writeHead(200, {
        "Content-Type": "text/plain",
        "Content-Encoding": coding,
      });
      res.end(gzipSync(body));
    });
    for (const [index, [coding, body]] of small.entries()) {
      const url = await host.at("gzip.test", `/${String(index)}`);
      const stored = await fetchFrom(door, url);
      expect(stored.data, coding).toMatchObject({
        hash: hashOf(body),
        size_bytes: body.length,
      });
    }
    const refused = await fetchFrom(door, await host.at("gzip.test", "/large"));
    expect(refusal(refused)).toEqual(notFetched("too_large"));
    expect(await held(hashOf(large))).toBe(false);
  });

  it("refuses a file in an encoding it does not undo with reason encoded, and stores one sent as identity", async () => {
    const door = await newDoor();
    const body = unique("encoded");
    const twice = gzipSync(gzipSync(body));
    const sent: [string | string[], string | Uint8Array][] = [
      ["br", brotliCompressSync(body)],
      ["deflate", deflateSync(body)],
      ["gzip, br", brotliCompressSync(gzipSync(body))],
      ["gzip, gzip", twice],
      [["gzip", "gzip"], twice],
      ["identity", body],
    ];
    const host = await fileHost((req, res) => {
      const [encoding, bytes] = sent[Number(req.url?.slice(1))]!;
      res.writeHead(200, { "Content-Encoding": encoding });
      res.end(bytes);
    });
    const last = sent.length - 1;
    for (const [index, [encoding, bytes]] of sent.entries()) {
      const url = await host.at("encoded.test", `/${String(index)}`);
      const fetched = await fetchFrom(door, url);
      if (index === last) {
        // The witness: the same file is stored where nothing is left to undo.
        expect(fetched.data.hash).toBe(hashOf(body));
        continue;
      }
      expect(refusal(fetched), String(encoding)).toEqual(notFetched("encoded"));
      expect(await held(hashOf(bytes)), String(encoding)).toBe(false);
      expect(await held(hashOf(gzipSync(body))), String(encoding)).toBe(false);
    }
  });
});

describe("a fetch the host redirects", () => {
  const REDIRECTS = [301, 302, 303, 307, 308];

  /** Answers `/<status>?<location>` with that redirect, and any other path with `body`. */
  const redirecting = (body: string) =>
    fileHost((req, res) => {
      const [, status, to] = /^\/(3\d\d)(?:\?(.*))?$/.exec(req.url ?? "") ?? [];
      if (status === undefined) {
        res.setHeader("Content-Disposition", 'attachment; filename="last.txt"');
        res.end(body);
        return;
      }
      res.setHeader("Set-Cookie", "seen=1; Path=/");
      res.setHeader("Content-Disposition", 'attachment; filename="first.txt"');
      if (to !== undefined) res.setHeader("Location", decodeURIComponent(to));
      res.writeHead(Number(status));
      res.end("moved");
    });
  const moved = (status: number, to: string) =>
    `/${String(status)}?${encodeURIComponent(to)}`;

  it("follows a redirect of each kind to the file, on the same host or another", async () => {
    const door = await newDoor();
    const body = unique("moved");
    const [first, last] = [await redirecting(body), await redirecting(body)];
    const elsewhere = await last.at("last.test", "/there/file");
    for (const status of REDIRECTS) {
      for (const to of [elsewhere, "/there/file", "file#part"]) {
        const url = await first.at("first.test", moved(status, to));
        const fetched = await fetchFrom(door, url);
        expect(fetched.status, `${String(status)} ${to}`).toBe(201);
        expect(fetched.data).toMatchObject({
          hash: hashOf(body),
          filename: "last.txt",
        });
      }
    }
    expect(last.hits()).toBe(REDIRECTS.length);
  });

  it("asks the host a redirect leads to with no cookie, no credential and no address it came from", async () => {
    const door = await newDoor();
    const [first, last] = [await redirecting("a"), await redirecting("b")];
    const to = await last.at("asked-last.test", "/file");
    const url = await first.at("asked-first.test", moved(302, to));
    expect((await fetchFrom(door, url)).status).toBe(201);
    const [there, here] = [last.seen[0]!, first.seen[0]!];
    expect(there.headers.host).toBe(`asked-last.test:${String(last.port)}`);
    // The witness: what each host was asked is seen here, and is the same.
    expect({ ...there.headers, host: "" }).toEqual({
      ...here.headers,
      host: "",
    });
    for (const name of ["cookie", "authorization", "referer"])
      expect(there.headers[name], name).toBeUndefined();
  });

  it("refuses a redirect to an address that is not public with reason not_public, without connecting", async () => {
    const door = await newDoor();
    const inner = await plain("inner");
    const outer = await redirecting("outer");
    await server.setFault("resolve:inside.test=10.0.0.5>127.0.0.1");
    await server.setFault(
      `resolve:mixed.test=${TO_LOOPBACK},10.0.0.5>127.0.0.1`,
    );
    const port = String(inner.port);
    const open = await inner.at("outside.test");
    for (const [index, name] of [
      "127.0.0.1",
      "2130706433",
      "[::ffff:127.0.0.1]",
      "inside.test",
      "mixed.test",
    ].entries()) {
      const to = `http://${name}:${port}/file`;
      const url = await outer.at("outer.test", moved(REDIRECTS[index]!, to));
      expect(refusal(await fetchFrom(door, url)), name).toEqual(
        notFetched("not_public"),
      );
    }
    const twice = moved(302, `http://127.0.0.1:${port}/file`);
    const url = await outer.at("outer.test", moved(302, twice));
    expect(refusal(await fetchFrom(door, url))).toEqual(
      notFetched("not_public"),
    );
    expect(inner.hits()).toBe(0);
    // The witness: the same host behind a public address is reached.
    const allowed = await outer.at("outer.test", moved(302, open));
    expect((await fetchFrom(door, allowed)).status).toBe(201);
    expect(inner.hits()).toBe(1);
  });

  it("looks a host up and judges it again for each redirect to it", async () => {
    const door = await newDoor();
    const host = await redirecting("judged again");
    const url = await host.at("again.test", moved(302, "/file"));
    await server.setFault(
      `resolve:again.test=${TO_LOOPBACK};10.0.0.5>127.0.0.1`,
    );
    expect(refusal(await fetchFrom(door, url))).toEqual(
      notFetched("not_public"),
    );
    expect(host.hits()).toBe(1);
    // The witness: a name that stays public is followed on the same host.
    await server.setFault(
      `resolve:again.test=${TO_LOOPBACK};${TO_LOOPBACK};10.0.0.5>127.0.0.1`,
    );
    expect((await fetchFrom(door, url)).status).toBe(201);
    expect(host.hits()).toBe(3);
  });

  it("fetches from a name, and follows a redirect to one, only at an address outside the machine's own IPv6 network", async () => {
    const door = await newDoor();
    const outside = await plain(unique("outside"));
    let ownHits = 0;
    await listening(
      createServer((_req, res) => {
        ownHits += 1;
        res.end("own");
      }),
      "::1",
      outside.port,
    );
    const outer = await redirecting("outer");
    const own = "2a00:1450:4009:80b::1>::1";
    const url = `http://near.test:${String(outside.port)}/file`;
    const redirect = await outer.at("outer.test", moved(302, url));
    await server.setFault("interfaces=2a00:1450:4009:80b::5/64");
    await server.setFault(`resolve:near.test=${own}`);
    for (const address of [
      url,
      redirect,
      `http://[2a00:1450:4009:80b::1]:${String(outside.port)}/file`,
    ])
      expect(refusal(await fetchFrom(door, address)), address).toEqual(
        notFetched("not_public"),
      );
    await server.setFault(`resolve:near.test=${own},${TO_LOOPBACK}`);
    for (const address of [url, redirect])
      expect((await fetchFrom(door, address)).status, address).toBe(201);
    expect([ownHits, outside.hits()]).toEqual([0, 2]);
    // The witness: the first address is used while no interface is in its prefix.
    await server.setFault("interfaces=2a00:1450:4009:90b::5/64");
    for (const address of [url, redirect])
      expect((await fetchFrom(door, address)).status, address).toBe(201);
    expect([ownHits, outside.hits()]).toEqual([2, 2]);
  });

  it("follows five redirects, and refuses a sixth with reason redirect", async () => {
    const door = await newDoor();
    const host = await fileHost((req, res) => {
      const left = Number(req.url?.slice(1));
      if (left > 0) res.writeHead(302, { Location: `/${String(left - 1)}` });
      res.end("arrived");
    });
    const after = (redirects: number) =>
      host.at("chain.test", `/${String(redirects)}`);
    expect((await fetchFrom(door, await after(MOST_REDIRECTS))).status).toBe(
      201,
    );
    expect(host.hits()).toBe(MOST_REDIRECTS + 1);
    expect(
      refusal(await fetchFrom(door, await after(MOST_REDIRECTS + 1))),
    ).toEqual(notFetched("redirect"));
    expect(host.hits()).toBe(2 * (MOST_REDIRECTS + 1));
  });

  it("refuses a redirect that names no address, or one a caller could not give, with reason redirect", async () => {
    const door = await newDoor();
    const host = await redirecting("astray");
    const good = await host.at("astray.test");
    for (const to of [
      "ftp://astray.test/file",
      "file:///etc/passwd",
      "data:text/plain,hello",
      "http://",
      good.replace("http://", "http://user:secret@"),
      `http://${`${"a".repeat(63)}.`.repeat(4)}test/file`,
    ]) {
      const url = await host.at("astray.test", moved(302, to));
      expect(refusal(await fetchFrom(door, url)), to).toEqual(
        notFetched("redirect"),
      );
    }
    const none = await host.at("astray.test", "/302");
    expect(refusal(await fetchFrom(door, none))).toEqual(
      notFetched("redirect"),
    );
    // The witness: the same host's redirect to a plain address is followed.
    const url = await host.at("astray.test", moved(302, good));
    expect((await fetchFrom(door, url)).status).toBe(201);
  });

  it("bounds the redirects, their lookups and the file by one time limit and one size limit", async () => {
    const door = await newDoor();
    const large = "x".repeat(MAX_BYTES + 1);
    const host = await fileHost((req, res) => {
      const [, kind, left] = req.url?.split("/") ?? [];
      const next = Number(left) - 1;
      const answer = () => {
        if (next >= 0)
          res.writeHead(302, { Location: `/${kind!}/${String(next)}` });
        res.end(kind === "large" ? large : "arrived");
      };
      if (kind === "slow") setTimeout(answer, 400);
      else answer();
    });
    const slow = await host.at("limits.test", "/slow/3");
    expect(
      refusal(await fetchFrom(door, await host.at("limits.test", "/large/1"))),
    ).toEqual(notFetched("too_large"));
    // The witness: with time for them all, the slow answers lead to the file.
    expect((await fetchFrom(door, slow)).status).toBe(201);
    try {
      await change({ file_fetch_timeout_seconds: 1 });
      expect(refusal(await fetchFrom(door, slow))).toEqual(
        notFetched("timeout"),
      );
      await server.setFault("resolve:sluggish.test=stall:2000");
      expect(
        refusal(await fetchFrom(door, "http://sluggish.test/file")),
      ).toEqual(notFetched("timeout"));
    } finally {
      await change({ file_fetch_timeout_seconds: null });
    }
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

  it("refuses an address longer than 65,000 characters 400, saying that it is too long, without connecting", async () => {
    const door = await newDoor();
    const host = await plain("long");
    const url = await host.at("long.test", "/");
    // An é is written as the six characters %C3%A9.
    const longest = `${url}${"é".repeat(6)}`.padEnd(MOST_ADDRESS - 30, "p");
    expect(new URL(longest).href).toHaveLength(MOST_ADDRESS);
    const refused = await fetchFrom(door, `${longest}p`);
    expect(refusal(refused)).toEqual({
      status: 400,
      code: "validation_error",
      details: { field: "url" },
    });
    expect(refused.error?.error.message).toContain("65,000");
    expect(host.hits()).toBe(0);
    // The witness: an address one character shorter is fetched.
    expect((await fetchFrom(door, longest)).status).toBe(201);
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
});

describe("a fetch the host does not complete", () => {
  it("answers the status of a host that answers neither a success nor a redirect it follows", async () => {
    const door = await newDoor();
    const host = await fileHost((req, res) => {
      res.writeHead(Number(req.url?.slice(1)));
      res.end("no file");
    });
    for (const status of [300, 304, 305, 401, 404, 500]) {
      const url = await host.at("status.test", `/${String(status)}`);
      expect(refusal(await fetchFrom(door, url))).toEqual(
        notFetched("status", { status }),
      );
    }
  });

  it("refuses a part of a file, which it did not ask for, with reason status, and stores nothing", async () => {
    const door = await newDoor();
    const body = unique("part");
    const host = await fileHost((req, res) => {
      if (req.url === "/part")
        res.writeHead(206, {
          "Content-Range": `bytes 0-${String(body.length - 1)}/9000`,
        });
      res.end(body);
    });
    const part = await fetchFrom(door, await host.at("part.test", "/part"));
    expect(host.seen[0]?.headers.range).toBeUndefined();
    expect(refusal(part)).toEqual(notFetched("status", { status: 206 }));
    expect(await held(hashOf(body))).toBe(false);
    // The witness: the same bytes sent as the whole file are stored.
    const whole = await fetchFrom(door, await host.at("part.test"));
    expect(whole.data.hash).toBe(hashOf(body));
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

  it("answers unreachable for a host whose certificate does not verify, without asking it for the file", async () => {
    const door = await newDoor();
    let connections = 0;
    let asked = 0;
    const host = createHttpsServer(selfSigned("signed.test"), (_req, res) => {
      asked += 1;
      res.end("signed");
    });
    host.on("connection", () => {
      connections += 1;
    });
    const port = await listening(host, "127.0.0.1");
    await server.setFault(`resolve:signed.test=${TO_LOOPBACK}`);
    const url = `https://signed.test:${String(port)}/file`;
    expect(refusal(await fetchFrom(door, url))).toEqual(
      notFetched("unreachable"),
    );
    expect(connections).toBeGreaterThan(0);
    expect(asked).toBe(0);
  });

  it("answers unreachable for an answer that is not HTTP, has too many headers or too long ones, or does not decompress", async () => {
    const door = await newDoor();
    const body = unique("unreadable");
    const answers: Record<string, string> = {
      "/not-http": `220 files.test ready\r\n\r\n${body}`,
      "/many": `HTTP/1.1 200 OK\r\n${"A: 1\r\n".repeat(129)}\r\n${body}`,
      "/most": `HTTP/1.1 200 OK\r\n${"A: 1\r\n".repeat(128)}\r\n${body}`,
      "/long": `HTTP/1.1 200 OK\r\nA: ${"a".repeat(16_384)}\r\n\r\n${body}`,
      "/longest": `HTTP/1.1 200 OK\r\nA: ${"a".repeat(16_300)}\r\n\r\n${body}`,
      "/gzip": `HTTP/1.1 200 OK\r\nContent-Encoding: gzip\r\n\r\n${body}`,
    };
    const port = await listening(
      createTcpServer((socket) => {
        socket.on("error", () => undefined);
        socket.once("data", (request) => {
          const path = request.toString("latin1").split(" ")[1]!;
          socket.end(answers[path]);
        });
      }),
      "127.0.0.1",
    );
    await server.setFault(`resolve:unreadable.test=${TO_LOOPBACK}`);
    const from = (path: string) =>
      fetchFrom(door, `http://unreadable.test:${String(port)}${path}`);
    for (const path of ["/not-http", "/many", "/long", "/gzip"])
      expect(refusal(await from(path)), path).toEqual(
        notFetched("unreachable"),
      );
    expect(await held(hashOf(body))).toBe(false);
    // The witness: as many headers and as long ones as it takes, from the same host.
    for (const path of ["/most", "/longest"])
      expect((await from(path)).data?.hash, path).toBe(hashOf(body));
  });

  it("refuses a file whose connection breaks with reason unreachable, where the host declared no length", async (context) => {
    const door = await newDoor();
    const body = unique("cut off");
    const open: Socket[] = [];
    const port = await listening(
      createTcpServer((socket) => {
        socket.on("error", () => undefined);
        socket.once("data", () => {
          socket.write(`HTTP/1.1 200 OK\r\n\r\n${body}`);
          open.push(socket);
        });
      }),
      "127.0.0.1",
    );
    await server.setFault(`resolve:cut.test=${TO_LOOPBACK}`);
    const url = `http://cut.test:${String(port)}/file`;
    const endedBy = async (end: (socket: Socket) => void) => {
      const asked = fetchFrom(door, url);
      await pollUntil(
        "the part that arrived to be spooled",
        async () => ((await server.scratch()).length > 0 ? true : undefined),
        context.signal,
      );
      end(open.pop()!);
      return asked;
    };
    const cut = await endedBy((socket) => socket.resetAndDestroy());
    expect(refusal(cut)).toEqual(notFetched("unreachable"));
    expect(await held(hashOf(body))).toBe(false);
    // The witness: the same bytes are a whole file where the host closes the connection.
    const whole = await endedBy((socket) => socket.end());
    expect(whole.data.hash).toBe(hashOf(body));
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
  /** A host that sends the first part of a file and waits. */
  const holding = async () => {
    const finish: (() => void)[] = [];
    const host = await fileHost((req, res) => {
      if (req.url === "/moved") {
        res.writeHead(302, { Location: "/file" });
        res.end();
        return;
      }
      res.writeHead(200, { "Content-Type": "text/plain" });
      res.write("a");
      finish.push(() => res.end("b"));
    });
    return { host, finish };
  };

  it("refuses a fifth fetch at once at both doors, whichever door the four came through", async (context) => {
    const [one, two, door] = [
      await newDoor(),
      await newDoor(),
      await newDoor(),
    ];
    const { host, finish } = await holding();
    const url = await host.at("busy.test");
    const moved = await host.at("busy.test", "/moved");
    await withTool(one, (first) =>
      withTool(door, async (tool) => {
        const saving = saveWith(first, url);
        const fetching = [
          fetchFrom(one, moved),
          fetchFrom(two, url),
          fetchFrom(two, url),
        ];
        try {
          await pollUntil(
            "four fetches to reach the host",
            () => (finish.length === FETCHES_AT_ONCE ? true : undefined),
            context.signal,
          );
          const hits = host.hits();
          expect(toolError(await saveWith(tool, url))).toMatchObject({
            reason: "busy",
          });
          // Each asks for a fetch, so together they spend the window's 30.
          for (let n = 1; n < FETCHES_PER_WINDOW; n += 1) {
            const asked = n % 2 === 0 ? url : "http://127.0.0.1/";
            expect(refusal(await fetchFrom(door, asked))).toEqual(
              notFetched("busy"),
            );
          }
          expect((await fetchFrom(door, url)).status).toBe(429);
          expect(host.hits()).toBe(hits);
        } finally {
          for (const end of finish.splice(0)) end();
        }
        // The witness: the four were being made, and finish.
        toolResult(await saving);
        for (const done of await Promise.all(fetching))
          expect(done.status).toBe(201);
      }),
    );
  });

  it("refuses a credential's third fetch at once at both doors, and makes another credential's", async (context) => {
    const [full, other] = [await newDoor(), await newDoor()];
    const { host, finish } = await holding();
    const url = await host.at("share.test");
    const reaching = (count: number) =>
      pollUntil(
        `${String(count)} fetches to reach the host`,
        () => (finish.length === count ? true : undefined),
        context.signal,
      );
    await withTool(full, async (tool) => {
      const running = [
        saveWith(tool, url).then(toolResult),
        fetchFrom(full, url),
      ];
      try {
        await reaching(FETCHES_FOR_ONE);
        expect(refusal(await fetchFrom(full, url))).toEqual(notFetched("busy"));
        expect(toolError(await saveWith(tool, url))).toMatchObject({
          reason: "busy",
        });
        expect(host.hits()).toBe(FETCHES_FOR_ONE);
        // The witness: a place is free, and another credential takes it.
        running.push(fetchFrom(other, url));
        await reaching(FETCHES_FOR_ONE + 1);
      } finally {
        for (const end of finish.splice(0)) end();
      }
      await Promise.all(running);
      const again = fetchFrom(full, url);
      await reaching(1);
      finish.pop()!();
      expect((await again).status).toBe(201);
    });
  });

  it("refuses a credential's fetch with reason busy while two of its lookups have not ended, and looks another's up", async () => {
    const [full, other] = [await newDoor(), await newDoor()];
    // Longer than a lookup is waited for, twice, so both are still running at the end.
    await server.setFault("resolve:stalled.test=stall:9000");
    const stalled = "http://stalled.test/file";
    expect(
      (
        await Promise.all([fetchFrom(full, stalled), fetchFrom(full, stalled)])
      ).map(refusal),
    ).toEqual([notFetched("unreachable"), notFetched("unreachable")]);
    const unknown = "http://nowhere.invalid/file";
    const [refused, looked] = await Promise.all([
      fetchFrom(full, unknown),
      fetchFrom(other, unknown),
    ]);
    expect(refusal(refused)).toEqual(notFetched("busy"));
    expect(refusal(looked)).toEqual(notFetched("unreachable"));
  });

  it("refuses a credential's 31st fetch in a window at both doors, and not another credential's", async () => {
    const [spent, other] = [await newDoor(), await newDoor()];
    const inside = "http://127.0.0.1/";
    const chain = await fileHost((req, res) => {
      if (req.url !== "/file") res.writeHead(302, { Location: "/file" });
      res.end("chained");
    });
    await withTool(spent, async (tool) => {
      // A fetch that follows a redirect is one of the 30.
      const moved = await chain.at("chained.test", "/moved");
      expect((await fetchFrom(spent, moved)).status).toBe(201);
      expect(toolError(await saveWith(tool, inside))).toMatchObject({
        reason: "not_public",
      });
      for (let asked = 2; asked < FETCHES_PER_WINDOW; asked += 2) {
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
      const host = await plain("spent");
      const url = await host.at("spent.test");
      expect((await fetchFrom(spent, url)).status).toBe(429);
      expect(host.hits()).toBe(0);
      // The witness: a credential with fetches left reaches the host.
      expect((await fetchFrom(other, url)).status).toBe(201);
      expect(host.hits()).toBe(1);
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
        { file_fetch_max_bytes: 1_099_511_627_777 },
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

  it("records each address a redirect led to as it records the first", async () => {
    const door = await newDoor();
    const body = unique("led");
    const host = await fileHost((req, res) => {
      const [path, query] = (req.url ?? "").split("?");
      if (path === "/secret-file") return res.end(body);
      const location = query === "in" ? "http://10.0.0.5/secret-in?a=1" : "";
      res.writeHead(302, { Location: location || "/secret-file?b=secret" });
      return res.end();
    });
    const written = (name: string, path: string, query: string) => ({
      scheme: "http",
      host: name,
      path_length: path.length,
      path_sha256: createHash("sha256").update(path).digest("hex"),
      query_length: query.length,
    });
    const url = await host.at("led.test", "/secret-first");
    expect((await fetchFrom(door, url)).status).toBe(201);
    expect((await fetchFrom(door, `${url}?in`)).status).toBe(409);
    const name = `led.test:${String(host.port)}`;
    const entries = await recorded(door, "led.test");
    expect(entries).toEqual([
      {
        ...written(name, "/secret-first", ""),
        redirects: [written(name, "/secret-file", "b=secret")],
        outcome: "fetched",
        size_bytes: body.length,
      },
      {
        ...written(name, "/secret-first", "in"),
        redirects: [written("10.0.0.5", "/secret-in", "a=1")],
        outcome: "not_public",
      },
    ]);
    expect(JSON.stringify(entries)).not.toContain("secret");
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

  // Last, since the server it stops is the file's.
  it(
    "answers and records a fetch the server's stop ended with reason stopped, whether or not its caller waits",
    async (context) => {
      const [door, gone] = [await newDoor(), await newDoor()];
      const bodies = new Map<string, string>();
      const looking = "http://looking.test/file";
      const host = await fileHost((req, res) => {
        if (req.url === "/moved") {
          res.writeHead(302, { Location: looking });
          res.end();
          return;
        }
        const body = unique("stopped");
        bodies.set(req.url!, body);
        res.write(body);
      });
      const url = await host.at("stopped.test", "/waits");
      const moved = await host.at("moved.test", "/moved");
      // Longer than the server's whole stop, so both lookups outlast it.
      await server.setFault("resolve:looking.test=stall:9000");
      const waits = fetchFrom(door, url);
      const leaving = new AbortController();
      const left = fetch(`${server.apiUrl}/blobs/fetch`, {
        method: "POST",
        headers: {
          Authorization: `Bearer ${gone.key}`,
          "Content-Type": "application/json",
        },
        body: JSON.stringify({ url: await host.at("stopped.test", "/left") }),
        signal: leaving.signal,
      });
      await pollUntil(
        "both fetches to be spooled",
        async () => ((await server.scratch()).length === 2 ? true : undefined),
        context.signal,
      );
      leaving.abort();
      await expect(left).rejects.toThrow();
      const lookups = [fetchFrom(door, looking), fetchFrom(gone, moved)];
      await pollUntil(
        "both lookups to begin",
        async () => {
          const { body } = await controlRequest(
            server.controlSocket,
            "/_control/test/faults",
          );
          const stall = (body.faults as ArmedFault[]).find(
            ({ name }) => name === "resolve:looking.test",
          );
          return stall?.fired === 2 ? true : undefined;
        },
        context.signal,
      );

      // Stopped from here, since a lookup is waited for only three seconds.
      const ended = await server.restart(() => undefined);
      expect(ended).toMatchObject({ code: 0 });
      expect(ended.ms).toBeLessThan(STOP_WITHIN_MS);
      for (const fetched of await Promise.all([waits, ...lookups]))
        expect(refusal(fetched)).toEqual(notFetched("stopped"));
      const log = await server.output();
      // The witness: the log holds the stop.
      expect(log).toContain("Stopping");
      expect(log).not.toContain("panicked");
      owner = new MarfaClient({
        baseUrl: server.apiUrl,
        apiKey: server.managementKey,
      });
      for (const [asked, name] of [
        [door, "stopped.test"],
        [gone, "stopped.test"],
        [door, "looking.test"],
        [gone, "moved.test"],
      ] as const) {
        const entries = await recorded(asked, name);
        expect(entries, name).toHaveLength(1);
        expect(entries[0], name).toMatchObject({ outcome: "stopped" });
      }
      expect(bodies.size).toBe(2);
      for (const body of bodies.values())
        expect(await held(hashOf(body))).toBe(false);
    },
    2 * FRESH_SERVER_TIMEOUT_MS,
  );
});
