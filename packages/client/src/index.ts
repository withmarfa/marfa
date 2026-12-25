import createFetchClient, {
  defaultBodySerializer,
  mergeHeaders,
  type Client,
  type HeadersOptions,
  type Middleware,
} from "openapi-fetch";
import { BYTE_BODIES } from "./generated/byte-bodies.js";
import { CONTRACT_VERSION } from "./generated/contract.js";
import type { paths } from "./generated/schema.js";

export type { components, operations, paths } from "./generated/schema.js";
export { CONTRACT_VERSION };
export * from "./sign-in.js";
export * from "./transfers.js";

/** The header that carries the contract version, on every request but `/` and `/health` and on every answer. */
export const CONTRACT_HEADER = "X-Marfa-Contract";

/** An answer came from a server on another contract, or named none. Its body is not handed on. */
export class ContractMismatchError extends Error {
  constructor(
    /** The header as it arrived, or `null` when the answer carried none. */
    readonly served: string | null,
    /** The HTTP status of the answer that was refused. */
    readonly status: number,
    readonly expected: number = CONTRACT_VERSION,
  ) {
    super(
      served === null
        ? `The server answered ${String(status)} with no contract version, so its body cannot be read by a client generated for contract ${String(expected)}.`
        : `The server answered with contract ${JSON.stringify(served)}; this client was generated for contract ${String(expected)}. Use a client generated for the server's contract.`,
    );
    this.name = "ContractMismatchError";
  }
}

export interface ClientOptions {
  /**
   * Where the instance is served: an `http` or `https` URL, with a path
   * prefix where the instance sits under one, and no query or fragment.
   */
  baseUrl: string;
  /** An API key or an access token, sent as a bearer. */
  credential: string;
  /** A `fetch` to use instead of the global one. */
  fetch?: typeof globalThis.fetch;
}

export type MarfaClient = Client<paths>;

// RFC 6750 `b64token`
const BEARER = /^[A-Za-z0-9\-._~+/]+=*$/;

// Checked here because fetch's own refusal quotes the whole header value, secret included.
function checkCredential(credential: string): void {
  if (BEARER.test(credential)) return;
  if (credential === "") {
    throw new TypeError("credential is empty");
  }
  const at = credential.search(/[^A-Za-z0-9\-._~+/=]/);
  throw new TypeError(
    at === -1
      ? "credential is not a bearer token: '=' may only end one, after at least one other character"
      : `credential is not a bearer token: the character at index ${String(at)} is not one a bearer token may hold`,
  );
}

/**
 * A typed client for one instance. Requests name the contract version this
 * client was generated for. An answer that names another version, or a
 * success that names none, throws {@link ContractMismatchError}. An error
 * answer with no header is returned as it came.
 *
 * The credential goes only to URLs under `baseUrl` and is never sent after a
 * redirect. Middleware added with `use` sees requests without the credential
 * and answers already checked.
 */
export function createClient(options: ClientOptions): MarfaClient {
  const fetcher = options.fetch ?? globalThis.fetch;
  // Tested on the text: an empty query or fragment parses to none.
  if (/[?#]/.test(options.baseUrl)) {
    throw new TypeError(
      "baseUrl names where the instance is served, with no query or fragment",
    );
  }
  const base = new URL(options.baseUrl);
  if (base.protocol !== "http:" && base.protocol !== "https:") {
    throw new TypeError(`baseUrl must be http or https, not ${base.protocol}`);
  }
  const baseUrl = base.href.replace(/\/+$/, "");
  // Copied so that a later change to `options` cannot send an unchecked value.
  const credential = options.credential;
  checkCredential(credential);
  // The trailing slash stops a host that only begins with this one matching.
  const root = new URL(`${baseUrl}/`).href;
  const expected = String(CONTRACT_VERSION);

  const hold = async (response: Response): Promise<Response> => {
    const served = response.headers.get(CONTRACT_HEADER);
    if (served === expected) return response;
    if (served === null && !response.ok) return response;
    // Released here: the collector would hold the connection open until it ran.
    await response.body?.cancel();
    throw new ContractMismatchError(served, response.status);
  };

  const describesServer = (request: Request): boolean => {
    if (request.method !== "GET") return false;
    const path = request.url.slice(root.length).split(/[?#]/, 1)[0];
    return path === "" || path === "health";
  };

  const send = async (request: Request): Promise<Response> => {
    // Before the credential is added: a per-request `baseUrl` or a caller's middleware can name another server.
    if (!request.url.startsWith(root)) {
      throw new Error(
        `This client is for ${baseUrl}; it refuses to send ${request.url}.`,
      );
    }
    const headers = new Headers(request.headers);
    headers.set("Authorization", `Bearer ${credential}`);
    if (describesServer(request)) headers.delete(CONTRACT_HEADER);
    else headers.set(CONTRACT_HEADER, expected);
    return hold(
      await fetcher(new Request(request, { headers, redirect: "error" })),
    );
  };

  const gate: Middleware = {
    onRequest({ params }) {
      // `.` and `..` survive encoding and are resolved away by URL parsing.
      for (const value of Object.values(params.path ?? {})) {
        if (value === "." || value === "..") {
          throw new Error(
            `A path parameter of ${JSON.stringify(value)} names no resource.`,
          );
        }
      }
      return undefined;
    },
    // A per-request `fetch` bypasses `send`, so its answer is checked here too.
    onResponse({ response }) {
      return hold(response);
    },
  };
  // openapi-fetch would JSON-encode bytes; the headers are passed on because
  // it reads them to choose a form encoding.
  const serialize = defaultBodySerializer as (
    body: unknown,
    headers?: Headers,
  ) => unknown;
  const client = createFetchClient<paths>({
    baseUrl,
    fetch: send,
    bodySerializer: (body: unknown, headers?: Headers) =>
      isBytes(body) ? body : serialize(body, headers),
  });
  client.use(gate);
  labelBytes(client);
  return client;
}

type Bytes = Blob | ArrayBuffer | ArrayBufferView | ReadableStream;

const isBytes = (body: unknown): body is Bytes =>
  body instanceof Blob ||
  body instanceof ArrayBuffer ||
  ArrayBuffer.isView(body) ||
  body instanceof ReadableStream;

interface Init {
  body?: unknown;
  headers?: HeadersOptions;
}

// Overrides the `application/json` openapi-fetch sets on every body. It wraps
// each call because a serializer cannot change headers and middleware no
// longer sees the body.
function labelBytes(client: MarfaClient): void {
  const label = (method: string, path: string, init?: Init) => {
    const body = init?.body;
    if (!init || !isBytes(body)) return init;
    const own = body instanceof Blob ? body.type : "";
    const type =
      own !== ""
        ? own
        : (BYTE_BODIES[`${method} ${path}`] ?? "application/octet-stream");
    return {
      ...init,
      headers: mergeHeaders({ "Content-Type": type }, init.headers),
      // fetch refuses a streamed body without `duplex`.
      ...(body instanceof ReadableStream ? { duplex: "half" } : {}),
    };
  };
  type Send = (method: string, path: string, init?: Init) => unknown;
  const request = client.request as unknown as Send;
  const labeled: Send = (method, path, init) =>
    request(method, path, label(method.toUpperCase(), path, init));
  const calls = client as unknown as Record<string, unknown>;
  calls.request = labeled;
  for (const method of [
    "GET",
    "PUT",
    "POST",
    "DELETE",
    "OPTIONS",
    "HEAD",
    "PATCH",
    "TRACE",
  ]) {
    calls[method] = (path: string, init?: Init) => labeled(method, path, init);
  }
}

/** One page of a list or a search. */
export interface Page<T> {
  data: T[];
  next_cursor: string | null;
}

/**
 * Every row of a list, following `next_cursor` until it is `null`. A short or
 * empty page does not end the walk. Throws on a cursor already followed.
 */
export async function* pages<T>(
  fetchPage: (cursor: string | undefined) => Promise<Page<T>>,
): AsyncGenerator<T, void, undefined> {
  let cursor: string | undefined;
  const followed = new Set<string>();
  for (;;) {
    const page = await fetchPage(cursor);
    // Before a row is handed on: a page with no readable cursor cannot be trusted to hold the next rows.
    if (page.next_cursor !== null && typeof page.next_cursor !== "string") {
      throw new Error(
        "A page answered no next_cursor, so the walk cannot continue.",
      );
    }
    yield* page.data;
    if (page.next_cursor === null) return;
    if (followed.has(page.next_cursor)) {
      throw new Error(
        "The server answered a cursor this walk already followed, so it would not end.",
      );
    }
    followed.add(page.next_cursor);
    cursor = page.next_cursor;
  }
}
