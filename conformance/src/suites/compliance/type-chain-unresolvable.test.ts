import { afterAll, beforeAll, describe, expect, it } from "vitest";
import {
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  type FreshServer,
} from "../../utils/fresh-server.js";

// Arranged by a fault, since every door that writes a type judges what it writes: `unreadable:type-definition` makes the server read one stored definition as damaged.
let server: FreshServer | undefined;

const TYPE = "chain.damaged";

beforeAll(async () => {
  server = await bootFreshServer("type-chain-unresolvable");
}, 2 * FRESH_SERVER_TIMEOUT_MS);

afterAll(async () => {
  await server?.stop();
}, 2 * FRESH_SERVER_TIMEOUT_MS);

async function send(
  method: string,
  path: string,
  body?: unknown,
): Promise<Response> {
  return fetch(`${server!.apiUrl}${path}`, {
    method,
    headers: {
      Authorization: `Bearer ${server!.workingKey}`,
      "Content-Type": "application/json",
    },
    body: body === undefined ? undefined : JSON.stringify(body),
  });
}

describe("a type whose stored definition does not read", () => {
  it("answers 409 type_chain_unresolvable naming the type, and is corrected by PUT /types/{id}", async () => {
    const registered = await send("POST", "/types", {
      id: TYPE,
      version: 1,
      fields: {},
    });
    expect(registered.status).toBe(201);
    // The control: the type reads until the fault is set, and a replacement naming no `revision` is refused.
    expect((await send("GET", `/types/${TYPE}`)).status).toBe(200);
    expect(
      (await send("PUT", `/types/${TYPE}`, { version: 1, fields: {} })).status,
    ).toBe(400);

    await server!.setFault(`unreadable:type-definition=${TYPE}`);

    const unresolved = await send("GET", `/types/${TYPE}`);
    expect(unresolved.status).toBe(409);
    expect(unresolved.headers.get("X-Error-Code")).toBe(
      "type_chain_unresolvable",
    );
    const body = (await unresolved.json()) as {
      error: { code: string; details: { type_id: string } };
    };
    expect(body.error.code).toBe("type_chain_unresolvable");
    expect(body.error.details.type_id).toBe(TYPE);

    const corrected = await send("PUT", `/types/${TYPE}`, {
      version: 1,
      description: "Corrected.",
      fields: {},
    });
    expect(corrected.status).toBe(200);

    await server!.clearFault();
    const resolved = await send("GET", `/types/${TYPE}`);
    expect(resolved.status).toBe(200);
    expect(
      ((await resolved.json()) as { description?: string }).description,
    ).toBe("Corrected.");
  });

  it("is removed by a DELETE that names no revision, where the same type refused one while it read", async () => {
    const id = "chain.removed";
    const registered = await send("POST", "/types", {
      id,
      version: 1,
      fields: {},
    });
    expect(registered.status).toBe(201);
    const refused = await send("DELETE", `/types/${id}`);
    expect(refused.status).toBe(400);
    expect(refused.headers.get("X-Error-Code")).toBe("missing_required_field");

    await server!.setFault(`unreadable:type-definition=${id}`);
    expect((await send("DELETE", `/types/${id}`)).status).toBe(200);
    await server!.clearFault();
    expect((await send("GET", `/types/${id}`)).status).toBe(404);
  });
});
