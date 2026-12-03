import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { Ajv2020, type ValidateFunction } from "ajv/dist/2020.js";
import { requireApiUrl } from "./setup.js";

/** The document is read exactly as written: a nullable position has to say so in the dialect the document declares, or the body that carries `null` there fails. */

export interface OpenApiDocument {
  paths: Record<string, Record<string, Operation>>;
  components?: Record<string, unknown>;
}

type JsonSchema = Record<string, unknown>;

/** An unresolvable reference throws: read as an empty schema it would make any body pass. */
function resolveRef(ref: string, document: OpenApiDocument): unknown {
  const target = ref
    .replace(/^#\//, "")
    .split("/")
    .reduce<unknown>(
      (at, segment) =>
        at === null || typeof at !== "object"
          ? undefined
          : (at as Record<string, unknown>)[
              segment.replace(/~1/g, "/").replace(/~0/g, "~")
            ],
      document,
    );
  if (target === undefined) {
    throw new Error(`the document has no ${ref} to resolve`);
  }
  return target;
}

/** `refs` holds the references being expanded on the way down, not every one seen: the same component named twice side by side is not a cycle. */
function enter(ref: string, refs: ReadonlySet<string>): Set<string> {
  if (refs.has(ref)) {
    throw new Error(`the document's ${ref} refers back to itself`);
  }
  return new Set([...refs, ref]);
}

export function inline(
  node: unknown,
  document: OpenApiDocument,
  refs: ReadonlySet<string> = new Set(),
): unknown {
  if (Array.isArray(node)) {
    return node.map((item) => inline(item, document, refs));
  }
  if (node === null || typeof node !== "object") return node;

  const { $ref: ref, ...rest } = node as JsonSchema;
  if (typeof ref === "string") {
    const target = inline(
      resolveRef(ref, document),
      document,
      enter(ref, refs),
    );
    return Object.keys(rest).length === 0
      ? target
      : { allOf: [target, inline(rest, document, refs)] };
  }

  const out: JsonSchema = {};
  for (const [key, value] of Object.entries(node as JsonSchema)) {
    out[key] = inline(value, document, refs);
  }
  return out;
}

/** The `allOf` itself is closed with `unevaluatedProperties`: closing one branch would refuse the others' fields. */
export function closed(node: unknown, isAllOfBranch = false): unknown {
  if (Array.isArray(node)) return node.map((item) => closed(item));
  if (node === null || typeof node !== "object") return node;

  const record = node as JsonSchema;
  const out: JsonSchema = {};
  for (const [key, value] of Object.entries(record)) {
    out[key] =
      key === "allOf" && Array.isArray(value)
        ? value.map((branch) => closed(branch, true))
        : closed(value);
  }
  if (isAllOfBranch || out.additionalProperties !== undefined) return out;
  if (Array.isArray(out.allOf)) {
    out.unevaluatedProperties ??= false;
  } else if (typeof out.properties === "object") {
    out.additionalProperties = false;
  }
  return out;
}

interface Operation {
  operationId?: string;
  parameters?: { name?: string; in?: string }[];
  requestBody?: { content?: Record<string, { schema?: unknown }> };
  responses?: Record<
    string,
    { content?: Record<string, { schema?: unknown }> }
  >;
}

let cached: Promise<OpenApiDocument> | undefined;
const compiled = new Map<string, ValidateFunction>();
const ajv = new Ajv2020({ strict: false, allErrors: true });

export function validatorFor(
  schema: unknown,
  document: OpenApiDocument,
): ValidateFunction {
  return ajv.compile(
    closed(inline(schema, document)) as Record<string, unknown>,
  );
}

function fetchOpenApi(): Promise<OpenApiDocument> {
  cached ??= (async () => {
    const response = await fetch(`${requireApiUrl()}/openapi.json`);
    if (!response.ok) {
      throw new Error(
        `GET /openapi.json answered ${String(response.status)}; the served document is required`,
      );
    }
    return (await response.json()) as OpenApiDocument;
  })();
  return cached;
}

export function servedDocument(): Promise<OpenApiDocument> {
  return fetchOpenApi();
}

function alternatives(
  node: unknown,
  document: OpenApiDocument,
  refs: ReadonlySet<string> = new Set(),
): Set<string>[] {
  if (node === null || typeof node !== "object") return [new Set()];
  const record = node as JsonSchema;
  const parts: Set<string>[][] = [
    [new Set(Object.keys((record.properties as object | undefined) ?? {}))],
  ];
  if (typeof record.$ref === "string") {
    parts.push(
      alternatives(
        resolveRef(record.$ref, document),
        document,
        enter(record.$ref, refs),
      ),
    );
  }
  if (Array.isArray(record.allOf)) {
    for (const branch of record.allOf) {
      parts.push(alternatives(branch, document, refs));
    }
  }
  for (const union of [record.oneOf, record.anyOf]) {
    if (Array.isArray(union)) {
      parts.push(
        union.flatMap((branch) => alternatives(branch, document, refs)),
      );
    }
  }
  return parts.reduce<Set<string>[]>(
    (sofar, part) =>
      sofar.flatMap((left) =>
        part.map((right) => new Set([...left, ...right])),
      ),
    [new Set()],
  );
}

const isPage = (properties: Set<string>) =>
  properties.has("data") && properties.has("next_cursor");

/** A union counts only when every branch is a page, and one whose branches disagree throws, or the door would silently drop out of the list. */
export function pageDoors(document: OpenApiDocument): string[] {
  const out: string[] = [];
  for (const [path, methods] of Object.entries(document.paths)) {
    for (const [method, operation] of Object.entries(methods)) {
      const door = `${method.toUpperCase()} ${path}`;
      let answersPage = false;
      for (const [status, response] of Object.entries(
        operation.responses ?? {},
      )) {
        if (!/^2(?:\d\d|XX)$/.test(status)) continue;
        for (const [mediaType, media] of Object.entries(
          response.content ?? {},
        )) {
          if (!/\bjson\b/.test(mediaType)) continue;
          const shapes = alternatives(media.schema, document);
          const pages = shapes.filter(isPage).length;
          if (pages > 0 && pages < shapes.length) {
            throw new Error(
              `${door} answers ${status} ${mediaType} with a union of which ${String(pages)} of ${String(shapes.length)} branches are a page`,
            );
          }
          if (pages > 0) answersPage = true;
        }
      }
      if (answersPage) out.push(door);
    }
  }
  return out;
}

export interface PublishedOperation {
  method: string;
  path: string;
  operationId: string | undefined;
  statuses: number[];
}

export async function publishedOperations(): Promise<PublishedOperation[]> {
  return operationsOf(await fetchOpenApi());
}

export function committedOperations(): PublishedOperation[] {
  return operationsOf(
    JSON.parse(
      readFileSync(resolve(process.cwd(), "../openapi.json"), "utf8"),
    ) as OpenApiDocument,
  );
}

function operationsOf(doc: OpenApiDocument): PublishedOperation[] {
  const out: PublishedOperation[] = [];
  for (const [path, methods] of Object.entries(doc.paths)) {
    for (const [method, op] of Object.entries(methods)) {
      if (!["get", "post", "put", "patch", "delete", "head"].includes(method))
        continue;
      out.push({
        method: method.toUpperCase(),
        path,
        operationId: op.operationId,
        statuses: Object.keys(op.responses ?? {}).map(Number),
      });
    }
  }
  return out;
}

export async function expectMatchesSchema(
  method: string,
  path: string,
  status: number,
  body: unknown,
): Promise<void> {
  const doc = await fetchOpenApi();
  const op = doc.paths[path]?.[method.toLowerCase()];
  if (!op) {
    throw new Error(`the served document publishes no ${method} ${path}`);
  }
  const response = op.responses?.[String(status)];
  if (!response) {
    throw new Error(
      `the served document declares no ${String(status)} for ${method} ${path}`,
    );
  }
  const contentType = Object.keys(response.content ?? {})[0];
  if (contentType === undefined) {
    throw new Error(
      `the served document declares ${String(status)} for ${method} ${path} with no content schema`,
    );
  }
  const schema = response.content?.[contentType]?.schema;
  if (schema === undefined || Object.keys(schema as object).length === 0) {
    throw new Error(
      `the served document declares ${String(status)} for ${method} ${path} with a schema that constrains nothing, so no body could fail it`,
    );
  }
  const key = `${method} ${path} ${String(status)}`;
  let validate = compiled.get(key);
  if (!validate) {
    validate = validatorFor(schema, doc);
    compiled.set(key, validate);
  }
  if (!validate(body)) {
    throw new Error(
      `${method} ${path} answered ${String(status)} with a body its document does not describe:\n` +
        ajv.errorsText(validate.errors, { separator: "\n" }) +
        `\nbody: ${JSON.stringify(body).slice(0, 2000)}`,
    );
  }
}
