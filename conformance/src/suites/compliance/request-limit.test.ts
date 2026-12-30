import { afterAll, beforeAll, describe, expect, it } from "vitest";
import { controlRequest } from "../../utils/control-request.js";
import {
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  type FreshServer,
} from "../../utils/fresh-server.js";

/** Below the 1 MiB default, so the root's answer can only be this setting. */
const REQUEST_CAP_BYTES = 200_000;

const DEFAULT_CAP_BYTES = 1_048_576;
const RAISED_CAP_BYTES = 4 * DEFAULT_CAP_BYTES;

let server: FreshServer | undefined;

beforeAll(async () => {
  server = await bootFreshServer("request-limit", {
    MARFA_MAX_REQUEST_BYTES: String(REQUEST_CAP_BYTES),
  });
}, FRESH_SERVER_TIMEOUT_MS);

afterAll(async () => {
  await server?.stop();
}, FRESH_SERVER_TIMEOUT_MS);

async function named(): Promise<number> {
  const root = await fetch(`${server!.apiUrl}/`, {
    headers: { accept: "application/json" },
  });
  expect(root.status).toBe(200);
  return ((await root.json()) as { max_request_bytes: number })
    .max_request_bytes;
}

function sendPast(bytes: number): Promise<Response> {
  return fetch(`${server!.apiUrl}/items`, {
    method: "POST",
    headers: {
      authorization: `Bearer ${server!.workingKey}`,
      "content-type": "application/json",
    },
    body: JSON.stringify({ padding: "x".repeat(bytes) }),
  });
}

function mcpCall(
  tool: string,
  bytes: number,
  idFirst = true,
): Record<string, unknown> {
  const call = {
    jsonrpc: "2.0",
    method: "tools/call",
    params: { name: tool, arguments: { content: "x".repeat(bytes) } },
  };
  return idFirst ? { id: 7, ...call } : { ...call, id: 7 };
}

async function postMcp(body: unknown): Promise<Response> {
  return fetch(`${server!.apiUrl}/mcp/schema`, {
    method: "POST",
    headers: {
      authorization: `Bearer ${server!.workingKey}`,
      "content-type": "application/json",
    },
    body: JSON.stringify(body),
  });
}

interface RpcError {
  id: unknown;
  error: { code: number; message: string; data?: unknown };
}

const NAMED = {
  limit_bytes: REQUEST_CAP_BYTES,
  setting: "max_request_bytes",
};

describe("the request cap at an MCP endpoint", () => {
  it("answers an MCP request past the cap with a JSON-RPC error for its id naming the cap, and reads a request under the cap", async () => {
    const importing = await postMcp(mcpCall("marfa_import", REQUEST_CAP_BYTES));
    expect(importing.status).toBe(200);
    const refused = (await importing.json()) as RpcError;
    expect(refused.id).toBe(7);
    expect(refused.error.code).toBe(-32600);
    expect(refused.error.message).toContain(String(REQUEST_CAP_BYTES));
    expect(refused.error.message).toContain("blob");
    expect(refused.error.message).toContain("POST /blobs");
    expect(refused.error.data).toMatchObject(NAMED);

    const other = await postMcp(mcpCall("marfa_create", REQUEST_CAP_BYTES));
    const otherError = (await other.json()) as RpcError;
    expect(otherError.id).toBe(7);
    expect(otherError.error.message).toContain(String(REQUEST_CAP_BYTES));
    expect(otherError.error.message).not.toContain("blob");

    // The witness: a request that fits is read as a call, not refused for its size.
    const fits = await postMcp(mcpCall("marfa_import", 1000));
    expect(fits.status).toBe(200);
    const read = (await fits.json()) as { error?: { message: string } };
    expect(read.error?.message ?? "").not.toContain(String(REQUEST_CAP_BYTES));
  });

  it("answers an MCP request past the cap that names no id early with 413 and a JSON-RPC error, as it does a batch", async () => {
    for (const body of [
      mcpCall("marfa_import", REQUEST_CAP_BYTES, false),
      [mcpCall("marfa_import", REQUEST_CAP_BYTES)],
    ]) {
      const response = await postMcp(body);
      expect(response.status).toBe(413);
      const refused = (await response.json()) as RpcError;
      expect(refused.id).toBeNull();
      expect(refused.error.message).toContain(String(REQUEST_CAP_BYTES));
      expect(refused.error.data).toMatchObject(NAMED);
    }
  });
});

describe("the request cap at the root", () => {
  it("names at the root a lowered request cap and refuses a body past it", async () => {
    expect(await named()).toBe(REQUEST_CAP_BYTES);
    expect((await sendPast(REQUEST_CAP_BYTES)).status).toBe(413);
  });

  it("names the cap and the setting that sets it where a body is past it, declared or not", async () => {
    const chunk = new TextEncoder().encode("x".repeat(REQUEST_CAP_BYTES));
    const undeclared = await fetch(`${server!.apiUrl}/items`, {
      method: "POST",
      headers: {
        authorization: `Bearer ${server!.workingKey}`,
        "content-type": "application/json",
      },
      body: new ReadableStream({
        start(sending) {
          sending.enqueue(chunk);
          sending.enqueue(chunk);
          sending.close();
        },
      }),
      duplex: "half",
    } as RequestInit);
    for (const refused of [await sendPast(REQUEST_CAP_BYTES), undeclared]) {
      expect(refused.status).toBe(413);
      expect(await refused.json()).toMatchObject({
        error: {
          code: "request_too_large",
          details: NAMED,
        },
      });
    }
  });

  it("takes a configuration up to the default cap over the private socket while the setting is lower, and names no setting past it", async () => {
    const configured = (bytes: number) =>
      controlRequest(server!.controlSocket, "/config", {
        method: "PATCH",
        body: { padding: "x".repeat(bytes) },
      });
    // Refused for its unknown field, so it was read.
    const read = await configured(REQUEST_CAP_BYTES);
    expect(read.status, JSON.stringify(read.body)).toBe(400);
    const refused = await configured(DEFAULT_CAP_BYTES);
    expect(refused.status).toBe(413);
    expect(refused.body).toMatchObject({
      error: { code: "request_too_large" },
    });
    expect((refused.body.error as { details: unknown }).details).toEqual({
      limit_bytes: DEFAULT_CAP_BYTES,
    });
  });

  it(
    "names at the root a raised request cap and reads a body past the default",
    async () => {
      await server!.restart({
        env: { MARFA_MAX_REQUEST_BYTES: String(RAISED_CAP_BYTES) },
      });
      expect(await named()).toBe(RAISED_CAP_BYTES);
      const read = await sendPast(DEFAULT_CAP_BYTES);
      expect(read.status).not.toBe(413);
      expect(read.status).toBeLessThan(500);
    },
    FRESH_SERVER_TIMEOUT_MS,
  );
});
