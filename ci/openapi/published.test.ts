import { describe, expect, it } from "vitest";
import { document, inlineRefs } from "./document.js";

type Operation = Record<string, unknown>;
type Paths = Record<string, Record<string, Operation>>;

function operationKeys(spec: Record<string, unknown>): Map<string, Operation> {
  const paths = (spec.paths ?? {}) as Paths;
  const out = new Map<string, Operation>();
  for (const [path, methods] of Object.entries(paths)) {
    for (const [method, operation] of Object.entries(methods)) {
      out.set(`${method.toUpperCase()} ${path}`, operation);
    }
  }
  return out;
}

function shapeOf(node: unknown, isPropertyMap = false): unknown {
  if (Array.isArray(node)) return node.map((child) => shapeOf(child));
  if (node === null || typeof node !== "object") return node;
  const out: Record<string, unknown> = {};
  for (const [key, value] of Object.entries(node)) {
    if (!isPropertyMap && (key === "example" || key === "examples")) continue;
    out[key] = shapeOf(value, !isPropertyMap && key === "properties");
  }
  return out;
}

function shapeKey(node: unknown): string {
  return JSON.stringify(shapeOf(node));
}

function openRefusals(document: Record<string, unknown>): string[] {
  const out: string[] = [];
  const closedCode = (schema: unknown): boolean => {
    const record = (schema ?? {}) as { enum?: unknown[]; const?: unknown };
    return Array.isArray(record.enum) || record.const !== undefined;
  };
  const problem = (schema: unknown): string | undefined => {
    const record = (schema ?? {}) as Record<string, unknown>;
    for (const key of ["anyOf", "oneOf"]) {
      const branches = record[key];
      if (Array.isArray(branches)) {
        return branches.map(problem).find((p) => p !== undefined);
      }
    }
    if (Array.isArray(record.allOf)) {
      const found = (record.allOf as unknown[]).map(problem);
      return found.some((p) => p === undefined) ? undefined : found[0];
    }
    const properties = (record.properties ?? {}) as Record<
      string,
      { properties?: Record<string, unknown> }
    >;
    const error =
      properties.error === undefined
        ? undefined
        : ((
            (properties.error as { allOf?: (typeof properties)[string][] })
              .allOf ?? [properties.error]
          ).find((branch) => branch.properties !== undefined) ??
          properties.error);
    if (error === undefined) return "no code";
    return closedCode(error.properties?.code ?? error) ? undefined : "open";
  };
  for (const [key, operation] of operationKeys(document)) {
    const responses = (operation.responses ?? {}) as Record<
      string,
      { content?: Record<string, { schema?: unknown }> }
    >;
    for (const [status, response] of Object.entries(responses)) {
      if (Number(status) < 400) continue;
      if (key === "GET /health" && status === "503") continue;
      const media = Object.values(response.content ?? {});
      if (key.startsWith("HEAD ")) continue;
      if (media.length === 0) out.push(`${key} ${status} (no content)`);
      for (const { schema } of media) {
        const found = problem(inlineRefs(schema, document));
        if (found === "open") out.push(`${key} ${status}`);
        else if (found !== undefined) out.push(`${key} ${status} (${found})`);
      }
    }
  }
  return [...new Set(out)].sort();
}

describe("the committed OpenAPI document", () => {
  const published = operationKeys(document);

  it("gives every published operation an operationId", () => {
    const anonymous = [...published.entries()]
      .filter(([, operation]) => typeof operation.operationId !== "string")
      .map(([key]) => key)
      .sort();
    expect(anonymous).toEqual([]);
  });

  it("declares 500 internal_error on every operation the error handler answers for", () => {
    const ref = "#/components/schemas/InternalErrorRefusal";
    const declares = (operation: Operation, key = ""): boolean => {
      const responses = (operation.responses ?? {}) as Record<
        string,
        { content?: Record<string, { schema?: { $ref?: string } }> }
      >;
      if (key.startsWith("HEAD ")) {
        return responses["500"] !== undefined;
      }
      return (
        responses["500"]?.content?.["application/json"]?.schema?.$ref === ref
      );
    };
    const without = [...published.entries()]
      .filter(([key, operation]) => !declares(operation, key))
      .map(([key]) => key);
    expect(without).toEqual([]);
    expect(declares(published.get("GET /items/{id}")!)).toBe(true);
    expect(declares({ responses: {} })).toBe(false);
  });

  it("does not send a reader to a documentation site to learn what a door does", () => {
    const offenders: string[] = [];
    for (const [key, operation] of published.entries()) {
      const text = JSON.stringify(operation);
      for (const match of text.matchAll(
        /\]\((\/\/?[^)]*|[A-Za-z][A-Za-z0-9+.-]*:[^)]*)\)/g,
      )) {
        offenders.push(`${key} -> ${match[1] ?? ""}`);
      }
    }
    expect(published.size).toBeGreaterThan(50);
    expect(offenders.sort()).toEqual([]);
  });

  function inlineShapes(paths: unknown): Map<string, string[]> {
    const found = new Map<string, string[]>();
    const walk = (node: unknown, where: string): void => {
      if (Array.isArray(node)) {
        node.forEach((child, index) => {
          walk(child, `${where}/${String(index)}`);
        });
        return;
      }
      if (node === null || typeof node !== "object") return;
      const record = node as Record<string, unknown>;
      if (
        record.properties !== null &&
        typeof record.properties === "object" &&
        Object.keys(record.properties).length > 0
      ) {
        const key = shapeKey(record);
        found.set(key, [...(found.get(key) ?? []), where]);
      }
      for (const [field, value] of Object.entries(record)) {
        if (
          (field === "example" || field === "examples") &&
          !where.endsWith("/properties")
        ) {
          continue;
        }
        walk(value, `${where}/${field}`);
      }
    };
    walk(paths, "");
    return found;
  }

  it("registers no component that admits a null it cannot answer", () => {
    const components = (
      document.components as { schemas: Record<string, unknown> }
    ).schemas;
    const admitsNull = (schema: unknown): boolean => {
      const declared = (schema as { type?: unknown }).type;
      const values = (schema as { enum?: unknown[] }).enum;
      return (
        (Array.isArray(declared) && declared.includes("null")) ||
        declared === "null" ||
        (Array.isArray(values) && values.includes(null))
      );
    };
    const admitting = Object.entries(components)
      .filter(([, schema]) => admitsNull(schema))
      .map(([name]) => name);
    expect(Object.keys(components).length).toBeGreaterThan(20);
    expect(
      admitting.sort(),
      "Carry the null at the position that has one, beside the reference.",
    ).toEqual([]);

    expect(admitsNull({ type: ["string", "null"] })).toBe(true);
    expect(admitsNull({ type: "null" })).toBe(true);
    expect(admitsNull({ enum: ["ok", null] })).toBe(true);
    expect(admitsNull(components.ItemState)).toBe(false);
  });

  it("finds a shape written out twice", () => {
    const copy = structuredClone(document.paths) as Record<string, unknown>;
    const item = (document.components as { schemas: Record<string, unknown> })
      .schemas.Item;
    (copy["/items"] as Record<string, unknown>).__probe = { schema: item };
    (copy["/items"] as Record<string, unknown>).__probe_again = {
      schema: structuredClone(item),
    };
    const repeats = [...inlineShapes(copy).values()].filter(
      (places) => places.length > 1,
    );
    expect(repeats.flat()).toContain("//items/__probe/schema");
    expect(repeats.flat()).toContain("//items/__probe_again/schema");

    const sample = { properties: { name: "Renewal" }, version: 1 };
    const examples = inlineShapes({
      "/a": { example: sample },
      "/b": { example: structuredClone(sample) },
    });
    expect([...examples.values()].flat()).toEqual([]);
  });

  it("sees two shapes that differ only in their examples as one shape", () => {
    const shape = (example: string, note: string) => ({
      type: "object",
      properties: {
        name: { type: "string", example },
        tags: { type: "array", items: { type: "string" }, examples: [note] },
      },
      example: { name: example },
    });
    const a = shape("Renewal", "x");
    const b = shape("Contact", "y");
    expect(JSON.stringify(a)).not.toEqual(JSON.stringify(b));
    expect(shapeKey(a)).toEqual(shapeKey(b));

    const repeats = [
      ...inlineShapes({
        "/a": { schema: a },
        "/b": { schema: b },
      }).values(),
    ].filter((places) => places.length > 1);
    expect(repeats.flat()).toEqual(["//a/schema", "//b/schema"]);

    expect(shapeKey({ properties: { name: { type: "string" } } })).not.toEqual(
      shapeKey({ properties: { title: { type: "string" } } }),
    );
    const withField = {
      properties: { example: { type: "string", example: "x" } },
    };
    expect(shapeKey(withField)).not.toEqual(
      shapeKey({ properties: { other: { type: "string" } } }),
    );
    expect(shapeKey(withField)).toContain('"example":{"type":"string"}');
    expect(shapeKey(withField)).not.toEqual(shapeKey({ properties: {} }));
  });

  function shapeSources(): Record<string, unknown> {
    const components = (
      document.components as { schemas?: Record<string, unknown> }
    ).schemas;
    const inner: Record<string, unknown> = {};
    for (const [name, schema] of Object.entries(components ?? {})) {
      const { properties, items, anyOf, allOf, oneOf, additionalProperties } =
        schema as Record<string, unknown>;
      inner[name] = {
        properties,
        items,
        anyOf,
        allOf,
        oneOf,
        additionalProperties,
      };
    }
    return { paths: document.paths, components: inner };
  }

  it("writes a shape once, as a component, wherever it appears twice", () => {
    const repeated = [...inlineShapes(shapeSources()).entries()]
      .filter(([, places]) => places.length > 1)
      .map(([shape, places]) => {
        const properties = Object.keys(
          (JSON.parse(shape) as { properties: object }).properties,
        ).join(",");
        return `${properties} at ${places.join(" and ")}`;
      });
    expect(
      repeated.sort(),
      "Declare the shape once under components and reference it.",
    ).toEqual([]);
  });

  it("registers each shape under one name, and writes none of them out", () => {
    const components = (
      (document.components ?? {}) as { schemas?: Record<string, unknown> }
    ).schemas;
    expect(components, "the document registers no components").toBeDefined();

    const namesByShape = new Map<string, string[]>();
    for (const [name, schema] of Object.entries(components ?? {})) {
      const key = shapeKey(schema);
      namesByShape.set(key, [...(namesByShape.get(key) ?? []), name]);
    }
    expect(namesByShape.size).toBeGreaterThan(20);
    expect(
      [...namesByShape.values()]
        .filter((names) => names.length > 1)
        .map((names) => names.join(" = "))
        .sort(),
    ).toEqual([]);

    const byShape = new Map(
      Object.entries(components ?? {}).map(([name, schema]) => [
        shapeKey(schema),
        name,
      ]),
    );
    const inlined: string[] = [];
    for (const [shape, places] of inlineShapes(shapeSources())) {
      const named = byShape.get(shape);
      if (named !== undefined) {
        inlined.push(...places.map((place) => `${place} is ${named}`));
      }
    }
    expect(
      inlined.sort(),
      "Reference the component instead of writing the shape out again.",
    ).toEqual([]);
  });

  it("declares every refusal code as a closed set", () => {
    expect(
      openRefusals(document),
      "Declare the codes this status answers as an enum.",
    ).toEqual([]);

    const opened = structuredClone(document) as {
      components: { schemas: Record<string, Record<string, unknown>> };
      paths: Record<string, Record<string, Operation>>;
    };
    const unauthorized = opened.components.schemas.UnauthorizedRefusal as {
      properties: { error: { properties: { code: unknown } } };
    };
    unauthorized.properties.error.properties.code = { type: "string" };
    const flagged = openRefusals(opened);
    expect(flagged).toContain("GET /items 401");
    expect(flagged.length).toBeGreaterThan(50);

    const bare = structuredClone(document) as typeof opened;
    (bare.paths["/items"]?.get?.responses as Record<string, unknown>)["401"] = {
      description: "no code",
      content: { "application/json": { schema: { type: "object" } } },
    };
    expect(openRefusals(bare as unknown as Record<string, unknown>)).toEqual([
      "GET /items 401 (no code)",
    ]);

    const union = structuredClone(document) as typeof opened;
    const itemsGet = union.paths["/items"]?.get?.responses as Record<
      string,
      unknown
    >;
    itemsGet["401"] = {
      description: "one branch open",
      content: {
        "application/json": {
          schema: {
            anyOf: [
              { $ref: "#/components/schemas/UnauthorizedRefusal" },
              { type: "object", properties: { message: { type: "string" } } },
            ],
          },
        },
      },
    };
    itemsGet["400"] = { description: "no content" };
    expect(openRefusals(union as unknown as Record<string, unknown>)).toEqual([
      "GET /items 400 (no content)",
      "GET /items 401 (no code)",
    ]);
  });

  it("declares a credential on every operation but the public ones", () => {
    const PUBLIC = new Set([
      "GET /",
      "GET /health",
      "POST /owner",
      "POST /oauth/register",
      "GET /oauth/authorize",
      "POST /oauth/device-authorization",
      "POST /oauth/token",
      "POST /oauth/revoke",
    ]);
    const open = [...published]
      .filter(
        ([, operation]) =>
          operation.security === undefined &&
          operation["x-marfa-local-command"] !== true,
      )
      .map(([key]) => key)
      .sort();
    expect(open).toEqual([...PUBLIC].sort());

    expect(published.get("GET /items")?.security).toEqual([{ bearerAuth: [] }]);
    expect(published.get("POST /restore")?.security).toEqual([
      { bearerAuth: [] },
    ]);
    expect(published.get("POST /restore")?.["x-marfa-local-command"]).toBe(
      true,
    );
  });

  it("names no security scheme the server does not accept", () => {
    const schemes = Object.keys(
      (document.components as { securitySchemes: Record<string, unknown> })
        .securitySchemes,
    ).sort();
    expect(schemes).toEqual(["bearerAuth", "ownerSession"]);
    const named = new Set(
      [...published.values()].flatMap((operation) =>
        (
          (operation.security as Record<string, unknown>[] | undefined) ?? []
        ).flatMap((requirement) => Object.keys(requirement)),
      ),
    );
    expect([...named].sort()).toEqual(schemes);
  });
});
