import { redactSetupProof } from "./target.js";

export interface RequestLine {
  method: string;
  transport: "http" | "local_socket";
  route: string;
  path: string;
  status: number;
  code: string | undefined;
}

export interface UndeclaredStatus {
  operation: string;
  status: number;
  codes: string[];
  declared: number[];
}

export interface StatusReport {
  observed: Map<string, Map<number, Set<string>>>;
  unpublished: Map<string, Set<number>>;
  local: Map<string, Set<number>>;
  exposedControl: string[];
  undeclared: UndeclaredStatus[];
  undeclaredCodes: string[];
  unanswered: string[];
  staleCodes: string[];
  lines: number;
}

const HTTP_METHODS = ["get", "head", "post", "put", "patch", "delete"];

export const SIGN_IN_ROUTE_STATUSES: Readonly<
  Record<string, readonly number[]>
> = {
  "GET /.well-known/oauth-authorization-server": [200],
  "GET /.well-known/oauth-protected-resource": [200],
  "GET /.well-known/oauth-protected-resource/mcp": [200],
  "GET /.well-known/oauth-protected-resource/mcp/schema": [200],
  "GET /.well-known/oauth-protected-resource/mcp/admin": [200],
  "GET /auth/sign-in": [200, 400],
  "POST /auth/sign-in": [302, 400, 403, 413],
  "POST /auth/confirm": [200, 400, 401, 403, 409, 429],
  "POST /auth/sign-out": [200, 401, 403, 500],
  "POST /auth/passkeys/registration/options": [200, 400, 401, 403],
  "POST /auth/passkeys/registration": [201, 400, 401, 403, 409, 500],
  "POST /auth/passkeys/sign-in/options": [200, 403, 413, 429],
  "POST /auth/passkeys/sign-in": [200, 400, 401, 403, 413, 500],
  "GET /auth/consent": [200, 302, 400, 404],
  "POST /auth/consent": [200, 302, 400, 403, 409, 413, 500],
  "GET /auth/error": [200],
  "GET /auth/forgot-password": [200],
  "GET /auth/device": [200, 302],
  "POST /auth/device": [302, 403, 413],
  "GET /auth/device/check": [200, 302],
  "POST /auth/device/check": [302, 403, 413],
  "GET /auth/device/consent": [200, 302, 400],
  "POST /auth/device/consent": [200, 302, 400, 403, 409, 413],
  "GET /auth/owner/passkeys": [200, 302, 401, 403],
  "GET /i/": [404],
  "GET /i/{*id}": [200, 404],
};

export const SIGN_IN_ROUTE_ANY_STATUS: readonly number[] = [408, 429, 503];

export const HARNESS_CODES: Readonly<Record<string, string>> = {
  rate_limited:
    "the limiter, which `marfa:up` boots with rate limiting off so a full suite does not throttle itself",
  request_too_large:
    "the body cap, drawn on the doors whose own chapter says what it means there",
  write_contention:
    "the database's write lock, drawn by holding it from outside the server on the doors `errors/contention` names",
  insufficient_storage:
    "a volume the harness cannot fill, drawn on `POST /blobs` and `POST /restore` by a server booted with a reserve no volume can keep",
  internal_error:
    "a fault the server holds no refusal for, which no request provokes; drawn once, on `GET /audit`, by renaming a table in the fixture server's own file",
};

export const RACE_CODES: Readonly<Record<string, string>> = {
  idempotency_key_in_flight:
    "a second request under a key whose first is still being written, which two concurrent requests draw when they interleave",
  housekeeping_job_running:
    "a run already holding the job, which a request draws when the scheduler has started one, as an upload does",
};

export const UNREACHED: Readonly<Record<string, string>> = {
  "PATCH /profile 404":
    "an owner is missing only on an unclaimed instance, where no public credential exists yet; `compliance/profile.test.ts` draws it over the private socket",
  "GET /oauth/authorize 403":
    "a browser session over a sign-in address that is neither HTTPS nor on this machine, which the run's loopback server never has",
  "PUT /profile/avatar 404":
    "an owner is missing only on an unclaimed instance, where no public credential exists yet; `compliance/profile.test.ts` draws it over the private socket",
};

export interface UnreadableLine {
  line: number;
  reason: string;
  text: string;
}

const LOG_LEVELS = new Set(["info", "warn", "error"]);

function requestProblem(record: Record<string, unknown>): string | undefined {
  if (typeof record.method !== "string") return "method is not a string";
  if (typeof record.path !== "string") return "path is not a string";
  if (!Number.isInteger(record.status)) return "status is not an integer";
  if (record.transport !== "http" && record.transport !== "local_socket")
    return "transport is neither http nor local_socket";
  if (record.route !== undefined && typeof record.route !== "string")
    return "route is not a string";
  if (record.error_code !== undefined && typeof record.error_code !== "string")
    return "error_code is not a string";
  return undefined;
}

/** A line that is neither a log record nor a request is returned in `unreadable`, not dropped: a request the reader cannot see is a status nothing checked. */
export function readRequestLog(log: string): {
  lines: RequestLine[];
  unreadable: UnreadableLine[];
} {
  const lines: RequestLine[] = [];
  const unreadable: UnreadableLine[] = [];
  const refuse = (line: number, raw: string, reason: string) => {
    unreadable.push({
      line,
      reason,
      text: redactSetupProof(raw.trim().slice(0, 200)),
    });
  };
  log.split("\n").forEach((raw, index) => {
    const text = raw.trim();
    if (text === "") return;
    const line = index + 1;
    let parsed: unknown;
    try {
      parsed = JSON.parse(text);
    } catch {
      refuse(line, raw, "not JSON");
      return;
    }
    if (
      parsed === null ||
      typeof parsed !== "object" ||
      Array.isArray(parsed)
    ) {
      refuse(line, raw, "JSON, but not an object");
      return;
    }
    const record = parsed as Record<string, unknown>;
    if (
      typeof record.message === "string" &&
      typeof record.level === "string" &&
      LOG_LEVELS.has(record.level)
    ) {
      return;
    }
    const problem = requestProblem(record);
    if (problem !== undefined) {
      refuse(
        line,
        raw,
        `neither a log record nor a request record: ${problem}`,
      );
      return;
    }
    if (typeof record.route !== "string") return;
    lines.push({
      method: (record.method as string).toUpperCase(),
      transport: record.transport === "local_socket" ? "local_socket" : "http",
      route: record.route,
      path: record.path as string,
      status: record.status as number,
      code:
        typeof record.error_code === "string" ? record.error_code : undefined,
    });
  });
  return { lines, unreadable };
}

export function parseRequestLines(log: string): RequestLine[] {
  return readRequestLog(log).lines;
}

export interface OpenApiLike {
  paths?: Record<string, Record<string, unknown>>;
  components?: Record<string, unknown>;
}

function resolveRefs(node: unknown, document: OpenApiLike): unknown {
  if (Array.isArray(node)) return node.map((n) => resolveRefs(n, document));
  if (node === null || typeof node !== "object") return node;
  const ref = (node as { $ref?: unknown }).$ref;
  if (typeof ref === "string") {
    const target = ref
      .replace(/^#\//, "")
      .split("/")
      .reduce<unknown>(
        (at, segment) =>
          at === null || typeof at !== "object"
            ? undefined
            : (at as Record<string, unknown>)[segment],
        document,
      );
    return resolveRefs(target, document);
  }
  return Object.fromEntries(
    Object.entries(node).map(([k, v]) => [k, resolveRefs(v, document)]),
  );
}

function codesIn(schema: unknown): string[] {
  const record = (schema ?? {}) as Record<string, unknown>;
  const out: string[] = [];
  for (const key of ["anyOf", "oneOf", "allOf"]) {
    const branches = record[key];
    if (Array.isArray(branches)) out.push(...branches.flatMap(codesIn));
  }
  type ErrorPart = { properties?: { code?: unknown }; enum?: unknown };
  const error = (record.properties as Record<string, unknown> | undefined)
    ?.error as (ErrorPart & { allOf?: unknown }) | undefined;
  const parts = [error, ...(Array.isArray(error?.allOf) ? error.allOf : [])];
  for (const part of parts as (ErrorPart | undefined)[]) {
    const code = (part?.properties?.code ?? part) as
      { enum?: unknown } | undefined;
    if (Array.isArray(code?.enum)) {
      out.push(...code.enum.filter((c): c is string => typeof c === "string"));
    }
  }
  return out;
}

export function declaredCodes(
  document: OpenApiLike,
): Map<string, Map<number, Set<string>>> {
  const out = new Map<string, Map<number, Set<string>>>();
  for (const [path, item] of Object.entries(document.paths ?? {})) {
    for (const [method, operation] of Object.entries(item)) {
      if (!HTTP_METHODS.includes(method)) continue;
      const responses = (operation as { responses?: Record<string, unknown> })
        .responses;
      const byStatus = new Map<number, Set<string>>();
      for (const [key, response] of Object.entries(responses ?? {})) {
        const status = Number.parseInt(key, 10);
        if (!Number.isInteger(status)) continue;
        const content = (
          response as { content?: Record<string, { schema?: unknown }> }
        ).content;
        const codes = new Set<string>();
        for (const media of Object.values(content ?? {})) {
          for (const code of codesIn(resolveRefs(media.schema, document))) {
            codes.add(code);
          }
        }
        byStatus.set(status, codes);
      }
      out.set(`${method.toUpperCase()} ${path}`, byStatus);
    }
  }
  return out;
}

function exempt(codes: ReadonlySet<string> | undefined): boolean {
  if (codes === undefined || codes.size === 0) return false;
  return [...codes].every(
    (code) =>
      HARNESS_CODES[code] !== undefined || RACE_CODES[code] !== undefined,
  );
}

export function declaredStatuses(
  document: OpenApiLike,
): Map<string, Set<number>> {
  const out = new Map<string, Set<number>>();
  for (const [path, item] of Object.entries(document.paths ?? {})) {
    for (const [method, operation] of Object.entries(item)) {
      if (!HTTP_METHODS.includes(method)) continue;
      const responses = (operation as { responses?: Record<string, unknown> })
        .responses;
      const statuses = new Set<number>();
      for (const key of Object.keys(responses ?? {})) {
        const status = Number.parseInt(key, 10);
        if (Number.isInteger(status)) statuses.add(status);
      }
      out.set(`${method.toUpperCase()} ${path}`, statuses);
    }
  }
  return out;
}

const CLIENT_CLOSED_REQUEST = 499;

export function reportStatuses(
  lines: readonly RequestLine[],
  document: OpenApiLike,
  signInStatuses: Readonly<
    Record<string, readonly number[]>
  > = SIGN_IN_ROUTE_STATUSES,
): StatusReport {
  const declared = declaredStatuses(document);
  const observed = new Map<string, Map<number, Set<string>>>();
  const unpublished = new Map<string, Set<number>>();
  const local = new Map<string, Set<number>>();
  const exposedControl = new Set<string>();
  const signIn = new Map<string, Map<number, Set<string>>>();

  for (const line of lines) {
    if (line.status === CLIENT_CLOSED_REQUEST) continue;
    // HEAD is answered by the GET handler unless the document gives it an
    // operation of its own, so it is held to what GET declares.
    const method =
      line.method === "HEAD" && !declared.has(`HEAD ${line.route}`)
        ? "GET"
        : line.method;
    const byRoute = `${method} ${line.route}`;
    const byPath = `${method} ${line.path}`;
    const operation =
      !declared.has(byRoute) && line.route.includes("*") ? byPath : byRoute;
    if (
      !declared.has(operation) &&
      line.transport === "local_socket" &&
      line.path.startsWith("/_control/")
    ) {
      const statuses = local.get(operation) ?? new Set<number>();
      statuses.add(line.status);
      local.set(operation, statuses);
      continue;
    }
    if (!declared.has(operation) && line.path.startsWith("/_control/")) {
      exposedControl.add(operation);
    }
    if (
      !declared.has(operation) &&
      line.route.includes("*") &&
      line.status === 404 &&
      line.code === "not_found"
    ) {
      continue;
    }
    if (!declared.has(operation)) {
      const statuses = unpublished.get(operation) ?? new Set<number>();
      statuses.add(line.status);
      unpublished.set(operation, statuses);
      if (signInStatuses[operation] !== undefined) {
        const byStatus =
          signIn.get(operation) ?? new Map<number, Set<string>>();
        const codes = byStatus.get(line.status) ?? new Set<string>();
        if (line.code !== undefined) codes.add(line.code);
        byStatus.set(line.status, codes);
        signIn.set(operation, byStatus);
      }
      continue;
    }
    const byStatus = observed.get(operation) ?? new Map<number, Set<string>>();
    const codes = byStatus.get(line.status) ?? new Set<string>();
    if (line.code !== undefined) codes.add(line.code);
    byStatus.set(line.status, codes);
    observed.set(operation, byStatus);
  }

  const undeclared: UndeclaredStatus[] = [];
  for (const [operation, byStatus] of observed) {
    const allowed = declared.get(operation) ?? new Set<number>();
    for (const [status, codes] of byStatus) {
      if (allowed.has(status)) continue;
      undeclared.push({
        operation,
        status,
        codes: [...codes].sort(),
        declared: [...allowed].sort((a, b) => a - b),
      });
    }
  }
  for (const [operation, byStatus] of signIn) {
    const allowed = signInStatuses[operation] ?? [];
    for (const [status, codes] of byStatus) {
      if (allowed.includes(status)) continue;
      if (SIGN_IN_ROUTE_ANY_STATUS.includes(status)) continue;
      undeclared.push({
        operation,
        status,
        codes: [...codes].sort(),
        declared: [...allowed].sort((a, b) => a - b),
      });
    }
  }
  undeclared.sort(
    (a, b) => a.operation.localeCompare(b.operation) || a.status - b.status,
  );

  const codes = declaredCodes(document);
  const undeclaredCodes: string[] = [];
  for (const [operation, byStatus] of observed) {
    for (const [status, seen] of byStatus) {
      const declaredHere = codes.get(operation)?.get(status);
      if (declaredHere === undefined || declaredHere.size === 0) continue;
      for (const code of seen) {
        if (!declaredHere.has(code)) {
          undeclaredCodes.push(`${operation} ${String(status)} ${code}`);
        }
      }
    }
  }
  undeclaredCodes.sort();

  const unanswered: string[] = [];
  for (const [operation, statuses] of declared) {
    const drawn = observed.get(operation);
    for (const status of statuses) {
      if (exempt(codes.get(operation)?.get(status))) continue;
      if (drawn?.has(status)) continue;
      unanswered.push(`${operation} ${String(status)}`);
    }
  }
  unanswered.sort();

  const everyCode = new Set(
    [...codes.values()].flatMap((byStatus) =>
      [...byStatus.values()].flatMap((set) => [...set]),
    ),
  );
  const staleCodes = [...Object.keys(HARNESS_CODES), ...Object.keys(RACE_CODES)]
    .filter((code) => !everyCode.has(code))
    .sort();

  return {
    observed,
    unpublished,
    local,
    exposedControl: [...exposedControl].sort(),
    undeclared,
    undeclaredCodes,
    unanswered,
    staleCodes,
    lines: lines.length,
  };
}

export function unreachedDebt(
  report: StatusReport,
  listed: Readonly<Record<string, string>> = UNREACHED,
): { unlisted: string[]; stale: string[] } {
  const unanswered = new Set(report.unanswered);
  return {
    unlisted: report.unanswered.filter((key) => listed[key] === undefined),
    stale: [
      ...Object.keys(listed)
        .filter((key) => !unanswered.has(key))
        .sort(),
      ...report.staleCodes.map((code) => `code ${code}`),
    ],
  };
}

export function formatObserved(report: StatusReport): string {
  return [...report.observed]
    .sort(([a], [b]) => a.localeCompare(b))
    .map(([operation, byStatus]) => {
      const statuses = [...byStatus]
        .sort(([a], [b]) => a - b)
        .map(([status, codes]) =>
          codes.size === 0
            ? String(status)
            : `${String(status)} (${[...codes].sort().join(", ")})`,
        )
        .join("  ");
      return `${operation}  ->  ${statuses}`;
    })
    .join("\n");
}

export function formatUndeclared(report: StatusReport): string {
  return report.undeclared
    .map(
      (finding) =>
        `${finding.operation} answered ${String(finding.status)}` +
        (finding.codes.length > 0 ? ` (${finding.codes.join(", ")})` : "") +
        `; its document declares ${finding.declared.join(" ")}`,
    )
    .join("\n");
}
