import { describe, it, expect, beforeAll } from "vitest";
import { document } from "./document.js";

type Operation = Record<string, unknown>;
interface SpecResponse {
  description?: string;
  headers?: Record<string, unknown>;
}

const UNIVERSAL = ["X-Marfa-Contract", "X-Request-ID"];

const AHEAD_OF_THE_LIMITER = new Set(["GET /", "GET /health", "POST /owner"]);

const ANSWERED_AHEAD = "413";

const BODY_LATE = "408";

const CONTRACT_REFUSED = "412";

const RELEASED = new Set([401, 403]);

const METHODS = new Set(["get", "put", "post", "patch", "delete", "head"]);

describe("the document declares the headers the server sets", () => {
  const spec = document;
  const operations = new Map<string, Record<string, SpecResponse>>();
  const keyed = new Set<string>();

  beforeAll(() => {
    const paths = (spec.paths ?? {}) as Record<
      string,
      Record<string, Operation>
    >;
    for (const [path, methods] of Object.entries(paths)) {
      for (const [method, operation] of Object.entries(methods)) {
        if (!METHODS.has(method)) continue;
        const key = `${method.toUpperCase()} ${path}`;
        operations.set(
          key,
          (operation.responses ?? {}) as Record<string, SpecResponse>,
        );
        const parameters = (operation.parameters ?? []) as { name?: string }[];
        if (parameters.some((p) => p.name === "Idempotency-Key")) {
          keyed.add(key);
        }
      }
    }
    expect(operations.size).toBeGreaterThan(0);
  });

  it("names every header it references, with a meaning", () => {
    const components = (spec.components ?? {}) as Record<string, unknown>;
    const headers = (components.headers ?? {}) as Record<string, unknown>;
    expect(Object.keys(headers).length).toBeGreaterThan(0);

    const undescribed = Object.entries(headers)
      .filter(([, value]) => {
        const description = (value as { description?: unknown }).description;
        return typeof description !== "string" || description.length === 0;
      })
      .map(([name]) => name);
    expect(undescribed).toEqual([]);

    const unresolved: string[] = [];
    for (const [key, responses] of operations) {
      for (const [status, response] of Object.entries(responses)) {
        for (const [name, value] of Object.entries(response.headers ?? {})) {
          const ref = (value as { $ref?: unknown }).$ref;
          if (typeof ref !== "string") continue;
          const target = ref.replace("#/components/headers/", "");
          if (!(target in headers)) {
            unresolved.push(`${key} ${status} -> ${ref}`);
          }
          expect(target, `${key} ${status} header key`).toBe(name);
        }
      }
    }
    expect(unresolved.sort()).toEqual([]);
  });

  it("declares the always-on headers on every response", () => {
    const missing: string[] = [];
    for (const [key, responses] of operations) {
      for (const [status, response] of Object.entries(responses)) {
        for (const name of UNIVERSAL) {
          if (!(name in (response.headers ?? {}))) {
            missing.push(`${key} ${status} ${name}`);
          }
        }
      }
    }
    expect(missing.sort()).toEqual([]);
  });

  it("declares no 413 on a GET or HEAD, which carries no body to count", () => {
    const declaring = [...operations]
      .filter(
        ([key, responses]) =>
          /^(GET|HEAD) /.test(key) && ANSWERED_AHEAD in responses,
      )
      .map(([key]) => key);
    expect(
      [...operations.values()].some((responses) => ANSWERED_AHEAD in responses),
    ).toBe(true);
    expect(declaring).toEqual([]);
  });

  it("declares X-Error-Code on error responses and not on success", () => {
    const KNOWN_UNSTAMPED = new Set<string>([
      "POST /oauth/register 401",
      "POST /oauth/device-authorization 400",
      "POST /oauth/device-authorization 401",
      "POST /oauth/token 400",
      "POST /oauth/token 401",
      "POST /oauth/revoke 400",
      "POST /oauth/revoke 401",
    ]);
    const wrong: string[] = [];
    for (const [key, responses] of operations) {
      for (const [status, response] of Object.entries(responses)) {
        const declared = "X-Error-Code" in (response.headers ?? {});
        const isError =
          Number.parseInt(status, 10) >= 400 &&
          !KNOWN_UNSTAMPED.has(`${key} ${status}`);
        if (declared !== isError) {
          wrong.push(`${key} ${status} declared=${String(declared)}`);
        }
      }
    }
    expect(wrong.sort()).toEqual([]);
  });

  it("declares Retry-After on the rate limiter's refusal and on write contention, and only there", () => {
    const wrong: string[] = [];
    let refusals = 0;
    for (const [key, responses] of operations) {
      for (const [status, response] of Object.entries(responses)) {
        const declared = "Retry-After" in (response.headers ?? {});
        const contended =
          status === "503" &&
          String(response.description).includes("`write_contention`");
        if (status === "429") refusals += 1;
        if (declared !== (status === "429" || contended)) {
          wrong.push(`${key} ${status} declared=${String(declared)}`);
        }
      }
    }
    expect(operations.get("POST /owner")).toHaveProperty("429");
    expect(refusals).toBe(operations.size - AHEAD_OF_THE_LIMITER.size + 1);
    expect(wrong.sort()).toEqual([]);
  });

  it("declares copy proof only on supported read outcomes", () => {
    const reads = new Set([
      "GET /items",
      "GET /items/{id}",
      "GET /items/{id}/edges",
      "GET /items/{id}/tables",
      "GET /items/{id}/tables/{table}/rows",
      "GET /edges",
      "GET /edges/{id}",
      "GET /types",
      "GET /edge-types",
      "GET /keys/current",
      "POST /items/bulk-get",
    ]);
    const declared = new Set<string>();
    for (const [key, responses] of operations) {
      for (const [status, response] of Object.entries(responses)) {
        const code = Number(status);
        const supported =
          reads.has(key) &&
          ((code >= 200 && code < 300) || code === 403 || code === 404);
        expect(
          "X-Marfa-Reach" in (response.headers ?? {}),
          `${key} ${status}`,
        ).toBe(supported);
        if (supported) declared.add(key);
      }
    }
    expect([...declared].sort()).toEqual([...reads].sort());
    const paths = spec.paths as Record<string, Record<string, Operation>>;
    for (const key of [...reads, "GET /events"]) {
      const [method, path] = key.split(" ") as [string, string];
      const operation = paths[path]![method.toLowerCase()]!;
      const parameters = operation.parameters as { name: string; in: string }[];
      expect(
        parameters.filter(
          (p) => p.name === "X-Marfa-Reach" && p.in === "header",
        ),
      ).toHaveLength(1);
      expect(operations.get(key)).toHaveProperty("409");
    }
  });

  it("declares Idempotency-Replayed on exactly the write doors", () => {
    expect(keyed.size).toBeGreaterThan(10);
    const declaring = new Set<string>();
    for (const [key, responses] of operations) {
      for (const response of Object.values(responses)) {
        if ("Idempotency-Replayed" in (response.headers ?? {})) {
          declaring.add(key);
        }
      }
    }
    expect([...declaring].sort()).toEqual([...keyed].sort());

    for (const key of keyed) {
      const responses = operations.get(key);
      expect(responses, `${key} is missing from the spec`).toBeDefined();
      for (const [status, response] of Object.entries(responses ?? {})) {
        const released =
          RELEASED.has(Number.parseInt(status, 10)) ||
          status === ANSWERED_AHEAD ||
          status === CONTRACT_REFUSED ||
          status === BODY_LATE;
        expect(
          "Idempotency-Replayed" in (response.headers ?? {}),
          `${key} ${status}`,
        ).toBe(!released);
      }
    }
  });
});
