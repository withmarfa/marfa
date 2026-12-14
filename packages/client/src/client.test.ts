import { readFile } from "node:fs/promises";
import { fileURLToPath } from "node:url";
import ts from "typescript";
import { describe, expect, it } from "vitest";
import {
  CONTRACT_HEADER,
  CONTRACT_VERSION,
  ContractMismatchError,
  createClient,
  pages,
  type Page,
} from "./index.js";

interface Answer {
  status?: number;
  body?: string | null;
  contract?: string | null;
}

function stubServer(answer: (path: string) => Answer = () => ({})) {
  const seen: {
    url: string;
    authorization: string | null;
    contract: string | null;
  }[] = [];
  const redirects: Request["redirect"][] = [];
  const fetch = (input: string | URL | Request, init?: RequestInit) => {
    const request = new Request(input, init);
    const path = new URL(request.url).pathname;
    redirects.push(request.redirect);
    seen.push({
      url: path,
      authorization: request.headers.get("Authorization"),
      contract: request.headers.get(CONTRACT_HEADER),
    });
    const {
      status = 200,
      body = JSON.stringify({ data: [], next_cursor: null }),
      contract = String(CONTRACT_VERSION),
    } = answer(path);
    const headers = new Headers({ "Content-Type": "application/json" });
    if (contract !== null) headers.set(CONTRACT_HEADER, contract);
    return Promise.resolve(new Response(body, { status, headers }));
  };
  return { seen, redirects, fetch };
}

function recordingServer() {
  const sent: { contentType: string | null; bytes: Uint8Array }[] = [];
  const fetch = async (input: string | URL | Request, init?: RequestInit) => {
    const request = new Request(input, init);
    sent.push({
      contentType: request.headers.get("Content-Type"),
      bytes: new Uint8Array(await request.arrayBuffer()),
    });
    return new Response(JSON.stringify({ hash: "sha256:0" }), {
      status: 201,
      headers: {
        "Content-Type": "application/json",
        [CONTRACT_HEADER]: String(CONTRACT_VERSION),
      },
    });
  };
  return { sent, fetch };
}

const make = (
  server: { fetch: typeof globalThis.fetch },
  baseUrl = "https://marfa.example",
) => createClient({ baseUrl, credential: "k", fetch: server.fetch });

describe("the contract check", () => {
  it("refuses an answer on another contract rather than reading it", async () => {
    const server = stubServer(() => ({
      contract: String(CONTRACT_VERSION + 1),
    }));
    const refused = make(server).GET("/edge-types");
    await expect(refused).rejects.toBeInstanceOf(ContractMismatchError);
    await expect(refused).rejects.toMatchObject({
      served: String(CONTRACT_VERSION + 1),
      status: 200,
    });
  });

  it("refuses a success that names no contract", async () => {
    const server = stubServer(() => ({
      contract: null,
      body: "<html>sign in to the network</html>",
    }));
    await expect(make(server).GET("/edge-types")).rejects.toMatchObject({
      name: "ContractMismatchError",
      served: null,
      status: 200,
    });
  });

  it("refuses an error answer on another contract", async () => {
    const server = stubServer(() => ({
      status: 404,
      contract: String(CONTRACT_VERSION + 1),
      body: JSON.stringify({ error: { code: "not_found" } }),
    }));
    await expect(make(server).GET("/edge-types")).rejects.toBeInstanceOf(
      ContractMismatchError,
    );
  });

  it("hands on an error answer that names no contract, status intact", async () => {
    const server = stubServer(() => ({
      status: 502,
      contract: null,
      body: "<html>bad gateway</html>",
    }));
    const answered = await make(server).GET("/edge-types");
    expect(answered.response.status).toBe(502);
    expect(answered.error).toBe("<html>bad gateway</html>");
  });

  it("hands on a refusal on its own contract as the server's envelope", async () => {
    const envelope = { error: { code: "item_not_found", message: "gone" } };
    const server = stubServer(() => ({
      status: 404,
      body: JSON.stringify(envelope),
    }));
    const answered = await make(server).GET("/items/{id}", {
      params: { path: { id: "i" } },
    });
    expect(answered.response.status).toBe(404);
    expect(answered.error).toEqual(envelope);
  });

  it("reads a bodiless answer on its own contract, and refuses one on another", async () => {
    const empty = stubServer(() => ({ status: 204, body: null }));
    const deleted = await make(empty).DELETE("/items/{id}", {
      params: { path: { id: "i" } },
    });
    expect(deleted.response.status).toBe(204);
    const other = stubServer(() => ({
      status: 204,
      body: null,
      contract: String(CONTRACT_VERSION + 1),
    }));
    await expect(
      make(other).DELETE("/items/{id}", { params: { path: { id: "i" } } }),
    ).rejects.toBeInstanceOf(ContractMismatchError);
  });

  it("names the header the document declares", async () => {
    const document = JSON.parse(
      await readFile(new URL("../../../openapi.json", import.meta.url), "utf8"),
    ) as { components: { headers: Record<string, unknown> } };
    expect(Object.keys(document.components.headers)).toContain(CONTRACT_HEADER);
  });

  it("reads a contract spelled any other way as another contract", async () => {
    const server = stubServer(() => ({
      contract: `0${String(CONTRACT_VERSION)}`,
    }));
    await expect(make(server).GET("/edge-types")).rejects.toThrow(
      `contract "0${String(CONTRACT_VERSION)}"`,
    );
  });

  it("reads an answer on its own contract, sending only the call, with the bearer", async () => {
    const server = stubServer();
    const client = make(server, "https://marfa.example/");
    const first = await client.GET("/edge-types");
    const second = await client.GET("/edge-types");
    expect(first.data).toEqual({ data: [], next_cursor: null });
    expect(second.response.ok).toBe(true);
    const contract = String(CONTRACT_VERSION);
    expect(server.seen).toEqual([
      { url: "/edge-types", authorization: "Bearer k", contract },
      { url: "/edge-types", authorization: "Bearer k", contract },
    ]);
  });

  it("names its contract on every request, a write and a request that names its own header included", async () => {
    const server = stubServer();
    const client = make(server);
    await client.GET("/edge-types");
    await client.POST("/items", {
      body: { type: "core.note", properties: {} },
    });
    await client.GET("/edge-types", {
      headers: { [CONTRACT_HEADER]: "9999" },
    });
    expect(server.seen.map((request) => request.contract)).toEqual([
      String(CONTRACT_VERSION),
      String(CONTRACT_VERSION),
      String(CONTRACT_VERSION),
    ]);
  });

  it("names no contract on a read of the root or of health, which say what the server speaks", async () => {
    const server = stubServer();
    const client = make(server, "https://marfa.example/api");
    await client.GET("/");
    await client.GET("/health");
    expect(server.seen.map((request) => request.contract)).toEqual([
      null,
      null,
    ]);
    await client.GET("/edge-types");
    expect(server.seen.map((request) => request.contract)).toEqual([
      null,
      null,
      String(CONTRACT_VERSION),
    ]);
  });
});

describe("what a caller's own code sees", () => {
  it("hands middleware a request without the credential and an answer already checked", async () => {
    const server = stubServer(() => ({
      contract: String(CONTRACT_VERSION + 1),
    }));
    const client = make(server);
    const seen: { authorization: string | null; read: boolean }[] = [];
    client.use({
      onRequest({ request }) {
        seen.push({
          authorization: request.headers.get("Authorization"),
          read: false,
        });
        return undefined;
      },
      onResponse() {
        seen.push({ authorization: null, read: true });
        return undefined;
      },
    });
    await expect(client.GET("/edge-types")).rejects.toBeInstanceOf(
      ContractMismatchError,
    );
    expect(seen).toEqual([{ authorization: null, read: false }]);
    expect(server.seen[0]?.authorization).toBe("Bearer k");
  });

  it("releases the body of an answer it refuses", async () => {
    let canceled = false;
    const body = new ReadableStream({
      cancel() {
        canceled = true;
      },
    });
    const client = createClient({
      baseUrl: "https://marfa.example",
      credential: "k",
      fetch: () =>
        Promise.resolve(
          new Response(body, {
            headers: { [CONTRACT_HEADER]: String(CONTRACT_VERSION + 1) },
          }),
        ),
    });
    await expect(client.GET("/edge-types")).rejects.toBeInstanceOf(
      ContractMismatchError,
    );
    expect(canceled).toBe(true);
  });

  it("holds an answer from a request's own fetch too", async () => {
    const own = stubServer(() => ({ contract: String(CONTRACT_VERSION + 1) }));
    const client = make(stubServer());
    await expect(
      client.GET("/edge-types", { fetch: own.fetch }),
    ).rejects.toBeInstanceOf(ContractMismatchError);
  });
});

describe("where the credential goes", () => {
  it("sends nothing to a base URL other than its own", async () => {
    const server = stubServer();
    const client = make(server);
    for (const elsewhere of [
      "https://elsewhere.example",
      "https://marfa.example.elsewhere.example",
    ]) {
      await expect(
        client.GET("/edge-types", { baseUrl: elsewhere }),
      ).rejects.toThrow(/refuses to send/);
    }
    expect(server.seen).toEqual([]);
    await client.GET("/edge-types");
    expect(server.seen.map((r) => r.url)).toEqual(["/edge-types"]);
  });

  it("follows no redirect", async () => {
    const server = stubServer();
    await make(server).GET("/edge-types");
    expect(server.redirects).toEqual(["error"]);
  });

  it("serves an instance under a path prefix, and nothing outside it", async () => {
    const server = stubServer();
    const client = make(server, "https://marfa.example/api/");
    await client.GET("/edge-types");
    expect(server.seen.map((r) => r.url)).toEqual(["/api/edge-types"]);
    await expect(
      client.GET("/edge-types", { baseUrl: "https://marfa.example" }),
    ).rejects.toThrow(/refuses to send/);
  });

  it("refuses a base URL with a query, a fragment or another scheme", () => {
    const server = stubServer();
    expect(() => make(server, "https://marfa.example/?x=1")).toThrow(TypeError);
    expect(() => make(server, "https://marfa.example/#top")).toThrow(TypeError);
    expect(() => make(server, "https://marfa.example/?")).toThrow(TypeError);
    expect(() => make(server, "https://marfa.example/#")).toThrow(TypeError);
    expect(() => make(server, "ftp://marfa.example")).toThrow(TypeError);
  });

  it("refuses a credential no bearer can carry, without repeating it", () => {
    const secret = "marfa_k1_0f3a";
    const injected = `${secret}\nX-Injected: 1`;
    const refused = [
      injected,
      `${secret}€`,
      `${secret}\u200b`,
      `${secret} extra`,
      `${secret}é`,
      `=${secret}`,
      "",
    ];
    expect(() => new Headers({ Authorization: `Bearer ${injected}` })).toThrow(
      secret,
    );
    for (const credential of refused) {
      let caught: unknown;
      try {
        createClient({ baseUrl: "https://marfa.example", credential });
      } catch (error) {
        caught = error;
      }
      expect(caught).toBeInstanceOf(TypeError);
      const error = caught as TypeError;
      expect(error.cause).toBeUndefined();
      if (credential !== "") {
        expect(error.message).not.toContain(credential);
        expect(error.message).not.toContain(secret);
        expect(String(error.stack)).not.toContain(secret);
      }
    }
  });

  it("sends the credential it checked, whatever the options become", async () => {
    const server = stubServer();
    const options = {
      baseUrl: "https://marfa.example",
      credential: "marfa_k1_0f3a",
      fetch: server.fetch,
    };
    const client = createClient(options);
    options.credential = "marfa_k1_0f3a\nX-Injected: 1";
    await client.GET("/edge-types");
    expect(server.seen[0]?.authorization).toBe("Bearer marfa_k1_0f3a");
  });

  it("sends a credential of the characters a bearer holds, as it was given", async () => {
    for (const credential of [
      "marfa_k1_0123456789abcdef",
      "marfa_at_AbCdEfGh0123",
      "eyJhbGciOi.eyJzdWIi-_~+/.c2ln==",
    ]) {
      const server = stubServer();
      await createClient({
        baseUrl: "https://marfa.example",
        credential,
        fetch: server.fetch,
      }).GET("/edge-types");
      expect(server.seen[0]?.authorization).toBe(`Bearer ${credential}`);
    }
  });

  it("refuses a path parameter that would resolve to another route", async () => {
    const server = stubServer();
    const client = make(server);
    for (const id of [".", ".."]) {
      await expect(
        client.GET("/items/{id}", { params: { path: { id } } }),
      ).rejects.toThrow(/names no resource/);
    }
    expect(server.seen).toEqual([]);
    await client.GET("/items/{id}", { params: { path: { id: "i" } } });
    expect(server.seen.map((r) => r.url)).toEqual(["/items/i"]);
  });

  it("types its calls from the document", () => {
    const client = make(stubServer());
    const typed = () => {
      // @ts-expect-error: no such path in the document
      void client.GET("/nowhere");
      // @ts-expect-error: the path parameter is required
      void client.GET("/items/{id}", {});
      void client.GET("/items/{id}", { params: { path: { id: "i" } } });
    };
    expect(typeof typed).toBe("function");
  });
});

describe("an item's tables", () => {
  const item = { params: { path: { id: "i" } } };
  const lines = { params: { path: { id: "i", table: "lines" } } };

  it("types the five table operations from the document", () => {
    const client = make(stubServer());
    const typed = () => {
      void client.GET("/items/{id}/tables", item);
      void client.GET("/items/{id}/tables/{table}/rows", {
        params: {
          path: { id: "i", table: "lines" },
          query: { filter: "values.amount gt 1", sort: "id", limit: 10 },
        },
      });
      void client.GET("/items/{id}/tables/{table}/rows/{row}", {
        params: { path: { id: "i", table: "lines", row: "r" } },
      });
      void client.GET("/items/{id}/tables/{table}/totals", lines);
      void client.POST("/items/{id}/tables/{table}/rows", {
        ...lines,
        body: {
          operations: [
            { op: "put", values: { amount: 1 } },
            { op: "patch", id: "r", values: { amount: 2 } },
            { op: "delete", id: "r" },
          ],
        },
      });
      void client.POST("/items/{id}/tables/{table}/rows", {
        ...lines,
        // @ts-expect-error: a batch names its operations
        body: {},
      });
      // @ts-expect-error: the table is a path parameter
      void client.GET("/items/{id}/tables/{table}/totals", item);
    };
    expect(typeof typed).toBe("function");
  });

  it("walks a table's rows page by page, and writes a batch", async () => {
    const server = stubServer((path) => {
      if (path.endsWith("/rows") && path.startsWith("/items/i/tables/lines")) {
        return {
          body: JSON.stringify({
            data: [{ id: "r", values: { amount: 1 }, updated_at: "t" }],
            next_cursor: null,
          }),
        };
      }
      return {};
    });
    const client = make(server);
    const rows = pages(async (cursor) => {
      const { data } = await client.GET("/items/{id}/tables/{table}/rows", {
        params: { path: { id: "i", table: "lines" }, query: { cursor } },
      });
      if (!data) throw new Error("the rows were refused");
      return data;
    });
    const seen: string[] = [];
    for await (const row of rows) seen.push(row.id);
    expect(seen).toEqual(["r"]);

    await client.POST("/items/{id}/tables/{table}/rows", {
      ...lines,
      body: { operations: [{ op: "delete", id: "r" }] },
    });
    expect(server.seen.map((request) => request.url)).toEqual([
      "/items/i/tables/lines/rows",
      "/items/i/tables/lines/rows",
    ]);
  });
});

describe("a body of bytes", () => {
  const png = [
    0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0xff, 0x7f,
  ];

  const bodies = (): [string, () => Blob | ArrayBuffer | ArrayBufferView][] => [
    ["a Uint8Array", () => new Uint8Array(png)],
    ["an ArrayBuffer", () => new Uint8Array(png).buffer],
    ["a DataView", () => new DataView(new Uint8Array(png).buffer)],
    ["a Blob", () => new Blob([new Uint8Array(png)])],
  ];

  for (const [name, body] of bodies()) {
    it(`sends ${name} as the same bytes, labeled as the door declares`, async () => {
      const server = recordingServer();
      const { response } = await make(server).POST("/blobs", {
        body: body(),
      });
      expect(response.status).toBe(201);
      expect(server.sent).toEqual([
        {
          contentType: "application/octet-stream",
          bytes: new Uint8Array(png),
        },
      ]);
    });
  }

  it("sends a stream of bytes as it comes", async () => {
    const server = recordingServer();
    const stream = new ReadableStream<Uint8Array>({
      start(controller) {
        controller.enqueue(new Uint8Array(png.slice(0, 4)));
        controller.enqueue(new Uint8Array(png.slice(4)));
        controller.close();
      },
    });
    await make(server).POST("/blobs", { body: stream });
    expect(server.sent).toEqual([
      { contentType: "application/octet-stream", bytes: new Uint8Array(png) },
    ]);
  });

  it("sends the caller's Content-Type, or a Blob's own, over the declared one", async () => {
    const server = recordingServer();
    const client = make(server);
    await client.POST("/blobs", {
      body: new Uint8Array(png),
      headers: { "Content-Type": "image/png" },
    });
    await client.POST("/blobs", {
      body: new Blob([new Uint8Array(png)], { type: "image/png" }),
    });
    await client.POST("/blobs", {
      body: new Blob([new Uint8Array(png)], { type: "image/png" }),
      headers: { "content-type": "text/plain" },
    });
    expect(server.sent.map((s) => s.contentType)).toEqual([
      "image/png",
      "image/png",
      "text/plain",
    ]);
    expect(server.sent.every((s) => s.bytes.length === png.length)).toBe(true);
  });

  it("labels an archive with the media type its door declares", async () => {
    const server = recordingServer();
    const archive = new TextEncoder().encode("manifest.json");
    await make(server).POST("/restore", { body: archive });
    await make(server).request("post", "/restore", {
      body: archive,
    });
    expect(server.sent).toEqual([
      { contentType: "application/x-tar", bytes: archive },
      { contentType: "application/x-tar", bytes: archive },
    ]);
  });

  it("still sends a JSON body as JSON", async () => {
    const server = recordingServer();
    const item = { type: "task", properties: { title: "a" } };
    await make(server).POST("/items", { body: item });
    const [sent] = server.sent;
    expect(sent?.contentType).toBe("application/json");
    expect(JSON.parse(new TextDecoder().decode(sent?.bytes))).toEqual(item);
  });

  it("still form-encodes a body the caller labels as a form", async () => {
    const server = recordingServer();
    await make(server).POST("/items", {
      body: { type: "task" },
      headers: { "Content-Type": "application/x-www-form-urlencoded" },
    });
    expect(new TextDecoder().decode(server.sent[0]?.bytes)).toBe("type=task");
  });
});

describe("pages", () => {
  const stub = (answers: Page<string>[]) => {
    const asked: (string | undefined)[] = [];
    return {
      asked,
      fetch: (cursor: string | undefined) => {
        asked.push(cursor);
        const page = answers[asked.length - 1];
        if (!page) throw new Error("asked past the end");
        return Promise.resolve(page);
      },
    };
  };

  it("walks past an empty page that carries a cursor, and stops on null", async () => {
    const source = stub([
      { data: ["a"], next_cursor: "c1" },
      { data: [], next_cursor: "c2" },
      { data: ["b"], next_cursor: null },
    ]);
    const rows: string[] = [];
    for await (const row of pages(source.fetch)) rows.push(row);
    expect(rows).toEqual(["a", "b"]);
    expect(source.asked).toEqual([undefined, "c1", "c2"]);
  });

  it("refuses a cursor it already followed, however far back", async () => {
    const source = stub([
      { data: ["a"], next_cursor: "c1" },
      { data: ["b"], next_cursor: "c2" },
      { data: ["c"], next_cursor: "c1" },
    ]);
    const rows: string[] = [];
    const walk = async () => {
      for await (const row of pages(source.fetch)) rows.push(row);
    };
    await expect(walk()).rejects.toThrow(/would not end/);
    expect(rows).toEqual(["a", "b", "c"]);
  });

  it("refuses a page with no cursor to read, before handing on its rows", async () => {
    const source = stub([{ data: ["a"] } as unknown as Page<string>]);
    const rows: string[] = [];
    const walk = async () => {
      for await (const row of pages(source.fetch)) rows.push(row);
    };
    await expect(walk()).rejects.toThrow(/no next_cursor/);
    expect(rows).toEqual([]);
  });

  it("refuses a cursor answered back unchanged", async () => {
    const source = stub([
      { data: ["a"], next_cursor: "c1" },
      { data: ["a"], next_cursor: "c1" },
    ]);
    const rows: string[] = [];
    const walk = async () => {
      for await (const row of pages(source.fetch)) rows.push(row);
    };
    await expect(walk()).rejects.toThrow(/would not end/);
    expect(rows).toEqual(["a", "a"]);
  });
});

it.each(["items", "edges"] as const)(
  "preserves an uncertain %s bulk result without replaying the partial page",
  async (family) => {
    const body = {
      counts: { created: 2, updated: 0, skipped: 0, errored: 1 },
      results: [
        { index: 0, outcome: "created", id: "first" },
        {
          index: 1,
          outcome: "errored",
          error: {
            code: "internal_error",
            message: "The entry may have been written",
            details: { write_outcome: "unknown" },
          },
        },
        { index: 2, outcome: "created", id: "last" },
      ],
    };
    const server = stubServer(() => ({ body: JSON.stringify(body) }));
    const client = make(server);
    const answer =
      family === "items"
        ? await client.POST("/items/bulk", {
            body: { atomic: false, items: [] },
          })
        : await client.POST("/edges/bulk", {
            body: { atomic: false, edges: [] },
          });
    expect(answer.response.status).toBe(200);
    expect(answer.data).toEqual(body);
    expect(answer.error).toBeUndefined();
    expect(server.seen).toHaveLength(1);
  },
);

it("sends the published app grant operations and reads the disconnect answer", async () => {
  const seen: Request[] = [];
  const client = createClient({
    baseUrl: "https://marfa.example",
    credential: "k",
    fetch: (input, init) => {
      const request = new Request(input, init);
      seen.push(request);
      return Promise.resolve(
        new Response(
          JSON.stringify(
            request.method === "GET"
              ? { data: [], next_cursor: null }
              : request.method === "DELETE"
                ? { ok: true }
                : { scopes: ["core.note:read"] },
          ),
          {
            status: 200,
            headers: {
              "content-type": "application/json",
              [CONTRACT_HEADER]: String(CONTRACT_VERSION),
            },
          },
        ),
      );
    },
  });
  expect((await client.GET("/grants")).data?.next_cursor).toBeNull();
  const choice = {
    scopes: ["core.note:read"],
    expected_scopes: ["core.note:write"],
  };
  expect(
    (
      await client.PATCH("/grants/{id}", {
        params: { path: { id: "app-1" } },
        body: choice,
      })
    ).data?.scopes,
  ).toEqual(choice.scopes);
  expect(
    (
      await client.DELETE("/grants/{id}", {
        params: { path: { id: "app-1" }, query: { revoke_keys: true } },
      })
    ).data,
  ).toEqual({ ok: true });
  expect(
    seen.map((r) => [r.method, new URL(r.url).pathname, new URL(r.url).search]),
  ).toEqual([
    ["GET", "/grants", ""],
    ["PATCH", "/grants/app-1", ""],
    ["DELETE", "/grants/app-1", "?revoke_keys=true"],
  ]);
  expect(await seen[1]!.json()).toEqual(choice);
});

describe("the types it gives", () => {
  // The rule, for a request and a response alike: a property is optional in the
  // generated types exactly when its schema does not list it in `required`, so
  // a `default` makes nothing required. A field the server always sends belongs
  // in `required` in openapi.json, which is how a response keeps it present.
  it("types every schema's property as optional exactly when openapi.json does not require it", async () => {
    const document = JSON.parse(
      await readFile(new URL("../../../openapi.json", import.meta.url), "utf8"),
    ) as {
      components: {
        schemas: Record<
          string,
          { required?: string[]; properties?: Record<string, unknown> }
        >;
      };
    };
    const path = fileURLToPath(
      new URL("./generated/schema.ts", import.meta.url),
    );
    const file = ts.createSourceFile(
      path,
      await readFile(path, "utf8"),
      ts.ScriptTarget.Latest,
    );
    const generated = new Map<string, Map<string, boolean>>();
    const components = file.statements.find(
      (node): node is ts.InterfaceDeclaration =>
        ts.isInterfaceDeclaration(node) && node.name.text === "components",
    )!;
    const schemas = components.members.find(
      (member) => member.name?.getText(file) === "schemas",
    ) as ts.PropertySignature;
    for (const member of (schemas.type as ts.TypeLiteralNode).members) {
      if (!ts.isPropertySignature(member) || !member.type) continue;
      if (!ts.isTypeLiteralNode(member.type)) continue;
      generated.set(
        member.name.getText(file).replace(/^"|"$/g, ""),
        new Map(
          member.type.members
            .filter(ts.isPropertySignature)
            .map((property) => [
              property.name.getText(file).replace(/^"|"$/g, ""),
              property.questionToken !== undefined,
            ]),
        ),
      );
    }

    const wrong: string[] = [];
    let held = 0;
    for (const [name, schema] of Object.entries(document.components.schemas)) {
      const members = generated.get(name);
      if (!members || !schema.properties) continue;
      for (const property of Object.keys(schema.properties)) {
        const optional = members.get(property);
        if (optional === undefined) continue;
        held += 1;
        if (optional !== !(schema.required ?? []).includes(property)) {
          wrong.push(`${name}.${property}`);
        }
      }
    }
    expect(wrong).toEqual([]);
    expect(held).toBeGreaterThan(1000);
  });

  it("takes the smallest import a caller can send, with no cast", async () => {
    const server = stubServer();
    await make(server).POST("/transfers", {
      body: { import: { format: "csv", content: "a\n1\n" } },
    });
    expect(server.seen.map((r) => r.url)).toEqual(["/transfers"]);
  });
});
