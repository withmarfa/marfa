import {
  createServer,
  type IncomingMessage,
  type Server,
  type ServerResponse,
} from "node:http";
import type { AddressInfo } from "node:net";
import { gzipSync } from "node:zlib";
import document from "../../../openapi.json" with { type: "json" };
import {
  answers,
  bulkGetOf,
  certifiedRead,
  refusal,
  resumeMarked,
  SCRIPTED_REACH,
} from "./marfa-answers.js";

const SERVER_ID =
  /^[0-9a-f]{8}-[0-9a-f]{4}-7[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/;

export const CONTRACT_HEADER = "X-Marfa-Contract";

export const BUILT_FOR = document.info.version;

export interface SseFrame {
  comment?: string;
  id?: string;
  event?: string;
  data?: unknown;
  raw?: string;
}

export type Answer =
  | {
      kind: "json";
      status: number;
      body: unknown;
      raw?: string;
      headers?: Record<string, string>;
      gzip?: boolean;
      contract?: string | string[] | null;
    }
  | {
      kind: "sse";
      frames: SseFrame[];
      hold?: boolean;
      delayedFrames?: Array<{ afterMs: number; frames: SseFrame[] }>;
      quiet?: boolean;
      feed?: StreamFeed;
    }
  | {
      kind: "bytes";
      status: number;
      body: Buffer;
      contentType?: string;
      headers?: Record<string, string>;
      cut?: number;
      unsized?: boolean;
    }
  | { kind: "drop" }
  | { kind: "stall" }
  | { kind: "gated"; until: Promise<void>; then: Answer };

export type FrameMark = (frame: SseFrame) => SseFrame;

export class StreamFeed {
  private readonly streams = new Map<ServerResponse, FrameMark>();
  private count = 0;

  attach(response: ServerResponse, mark: FrameMark): void {
    this.count += 1;
    this.streams.set(response, mark);
    const gone = (): void => {
      this.streams.delete(response);
    };
    response.on("close", gone);
    response.on("error", gone);
  }

  get open(): number {
    return this.streams.size;
  }

  get opened(): number {
    return this.count;
  }

  push(...frames: SseFrame[]): void {
    for (const [response, mark] of this.streams) {
      if (response.destroyed) continue;
      for (const frame of frames) response.write(renderFrame(mark(frame)));
    }
  }

  end(): void {
    for (const response of [...this.streams.keys()]) response.end();
  }
}

export interface RecordedRequest {
  method: string;
  pathname: string;
  query: URLSearchParams;
  headers: Record<string, string>;
  target: string;
  body: string;
  raw: Buffer;
  seq: number;
}

export type Responder = Answer | ((request: RecordedRequest) => Answer);

interface Route {
  method: string;
  pathname: string | RegExp;
  responders: Responder[];
}

function matches(route: Route, method: string, pathname: string): boolean {
  if (route.method !== method) return false;
  return typeof route.pathname === "string"
    ? route.pathname === pathname
    : route.pathname.test(pathname);
}

const NOT_SCRIPTED: Answer = {
  kind: "json",
  status: 501,
  body: {
    error: {
      code: "not_scripted",
      message: "no answer was scripted for this door",
    },
  },
  contract: null,
};

const KEEPALIVE_MS = 250;

function renderFrame(frame: SseFrame): string {
  if (frame.raw !== undefined) return frame.raw;
  if (frame.comment !== undefined) return `: ${frame.comment}\n\n`;
  const lines: string[] = [];
  if (frame.id !== undefined) lines.push(`id: ${frame.id}`);
  if (frame.event !== undefined) lines.push(`event: ${frame.event}`);
  lines.push(`data: ${JSON.stringify(frame.data ?? {})}`);
  return `${lines.join("\n")}\n\n`;
}

export class ScriptedServer {
  private constructor(
    private server: Server,
    readonly port: number,
  ) {}

  private routes: Route[] = [];
  contract: string | null = BUILT_FOR;
  /** Answers every fingerprint as `null`, as `versions/fingerprint-disclosure` does for a key that may not read every field. */
  fingerprintsWithheld = false;
  /** Refuses a bulk read that names an id that is not a lowercase UUIDv7 with `400 invalid_id`, as the server does; off, the fixtures' short ids are read. */
  idsChecked = false;
  /** Rewrites the text of every answer, as a server that stores the same values spells them: a number written another way, keys in another order. */
  respelled?: (text: string) => string;
  private recorded: RecordedRequest[] = [];
  /** The reach a `copyAnswer` read is certified under; a read sent under any other goes uncertified. */
  reach = SCRIPTED_REACH;
  private unread = new Set<string>();
  private seq = 0;
  private unmatched: string[] = [];
  private held = new Set<NodeJS.Timeout>();
  private delayed = new Set<NodeJS.Timeout>();
  private stalled = new Set<ServerResponse>();
  private holding = new Set<ServerResponse>();

  static async start(): Promise<ScriptedServer> {
    const server = createServer();
    await new Promise<void>((resolve, reject) => {
      server.once("error", reject);
      server.listen(0, "127.0.0.1", () => {
        server.removeListener("error", reject);
        resolve();
      });
    });
    const port = (server.address() as AddressInfo).port;
    const scripted = new ScriptedServer(server, port);
    server.on("request", (request, response) => {
      scripted.handle(request, response);
    });
    return scripted;
  }

  get url(): string {
    return `http://127.0.0.1:${String(this.port)}`;
  }

  get requests(): readonly RecordedRequest[] {
    return this.recorded;
  }

  get unmatchedRequests(): readonly string[] {
    return this.unmatched;
  }

  /** A second call for a door appends: a route already claimed would shadow it, and the fixture would read the first script's answers. */
  answer(
    method: string,
    pathname: string | RegExp,
    ...responders: Responder[]
  ): this {
    const existing = this.routes.find(
      (route) =>
        route.method === method && String(route.pathname) === String(pathname),
    );
    if (existing) existing.responders.push(...responders);
    else this.routes.push({ method, pathname, responders });
    return this;
  }

  /** A POST to `pathname` is recorded by its headers alone and its body is never read, as a server that has stopped taking bytes: the sender blocks once the socket buffers fill. */
  stopReading(pathname: string): this {
    this.unread.add(pathname);
    return this;
  }

  readAgain(pathname: string): this {
    this.unread.delete(pathname);
    return this;
  }

  copyAnswer(
    method: string,
    pathname: string | RegExp,
    ...responders: Responder[]
  ): this {
    return this.answer(
      method,
      pathname,
      ...responders.map((responder) => (request: RecordedRequest) => {
        const answer =
          typeof responder === "function" ? responder(request) : responder;
        if (
          method !== "GET" ||
          request.headers["x-marfa-reach"] !== this.reach ||
          !/^\/(items(?:\/[^/]+(?:\/edges)?)?|edges(?:\/[^/]+)?|types|edge-types|keys\/current)$/.test(
            request.pathname,
          )
        )
          return answer;
        return certifiedRead(answer, BUILT_FOR, this.reach);
      }),
    );
  }

  /** Stops listening and drops every held stream, as a server that goes down does; an answer under way is still sent. */
  async offline(): Promise<void> {
    for (const keepalive of this.held) clearInterval(keepalive);
    this.held.clear();
    for (const response of [...this.holding, ...this.stalled])
      response.destroy();
    this.holding.clear();
    this.stalled.clear();
    await new Promise<void>((resolve) => {
      this.server.close(() => {
        resolve();
      });
    });
  }

  async online(): Promise<void> {
    await new Promise<void>((resolve, reject) => {
      this.server.once("error", reject);
      this.server.listen(this.port, "127.0.0.1", () => {
        this.server.removeListener("error", reject);
        resolve();
      });
    });
  }

  async stop(): Promise<void> {
    for (const keepalive of this.held) clearInterval(keepalive);
    this.held.clear();
    for (const timer of this.delayed) clearTimeout(timer);
    this.delayed.clear();
    // Ended rather than left, or `server.close` waits on them and teardown hangs.
    for (const response of this.stalled) response.destroy();
    this.stalled.clear();
    this.server.closeAllConnections();
    await new Promise<void>((resolve) => {
      this.server.close(() => {
        resolve();
      });
    });
  }

  private handle(request: IncomingMessage, response: ServerResponse): void {
    // The device is given `url`, so its requests carry exactly this Host; another process probing local ports arrives as `localhost:<port>` and must not be counted.
    if (request.headers.host !== `127.0.0.1:${String(this.port)}`) {
      request.resume();
      response.writeHead(421, { "content-type": "text/plain" });
      response.end("misdirected request");
      return;
    }
    const target = new URL(request.url ?? "/", this.url);
    if (request.method === "POST" && this.unread.has(target.pathname)) {
      const headers: Record<string, string> = {};
      for (const [name, value] of Object.entries(request.headers)) {
        if (typeof value === "string") headers[name] = value;
      }
      this.recorded.push({
        method: "POST",
        pathname: target.pathname,
        query: target.searchParams,
        headers,
        target: request.url ?? "/",
        body: "",
        raw: Buffer.alloc(0),
        seq: this.seq++,
      });
      this.send({ kind: "stall" }, response);
      return;
    }
    const chunks: Buffer[] = [];
    request.on("data", (chunk: Buffer) => chunks.push(chunk));
    request.on("end", () => {
      const url = new URL(request.url ?? "/", this.url);
      const headers: Record<string, string> = {};
      for (const [name, value] of Object.entries(request.headers)) {
        if (typeof value === "string") headers[name] = value;
      }
      const recorded: RecordedRequest = {
        method: request.method ?? "GET",
        pathname: url.pathname,
        query: url.searchParams,
        headers,
        target: request.url ?? "/",
        body: Buffer.concat(chunks).toString("utf8"),
        raw: Buffer.concat(chunks),
        seq: this.seq++,
      };
      this.recorded.push(recorded);

      if (
        recorded.method === "GET" &&
        recorded.pathname === "/" &&
        !this.routes.some((candidate) => matches(candidate, "GET", "/"))
      ) {
        this.send(
          answers.root(
            this.contract === null ? undefined : Number(this.contract),
          ),
          response,
        );
        return;
      }
      this.send(
        this.respond(recorded) ?? NOT_SCRIPTED,
        response,
        resumeMarked(recorded),
      );
    });
  }

  private respond(recorded: RecordedRequest): Answer | undefined {
    const route = this.routes.find((candidate) =>
      matches(candidate, recorded.method, recorded.pathname),
    );
    if (route) {
      const responder =
        route.responders.length > 1
          ? (route.responders.shift() as Responder)
          : route.responders[0];
      return typeof responder === "function" ? responder(recorded) : responder;
    }
    if (recorded.method === "POST" && recorded.pathname === "/items/bulk-get") {
      let ids: string[];
      let include: string[] | undefined;
      try {
        ({ ids, include } = JSON.parse(recorded.body) as {
          ids: string[];
          include?: string[];
        });
      } catch {
        return answers.validation("validation_error", "the body is not JSON");
      }
      const malformed = this.idsChecked
        ? ids.find((id) => !SERVER_ID.test(id))
        : undefined;
      if (malformed !== undefined) {
        return refusal(400, "invalid_id", `Invalid item id: ${malformed}`, {
          id: malformed,
        });
      }
      const reads: Answer[] = [];
      for (const id of ids) {
        const read = this.respond({
          ...recorded,
          method: "GET",
          pathname: `/items/${id}`,
          query: new URLSearchParams({ include: "edges,metadata" }),
          target: `/items/${id}?include=edges,metadata`,
          body: "",
          raw: Buffer.alloc(0),
        });
        if (read === undefined) return NOT_SCRIPTED;
        reads.push(read);
      }
      return bulkGetOf(reads, {
        withReach: recorded.headers["x-marfa-reach"] === this.reach,
        reach: this.reach,
        hidden: include?.includes("hidden") ?? false,
      });
    }
    this.unmatched.push(`${recorded.method} ${recorded.pathname}`);
    return undefined;
  }

  private named(): Record<string, string> {
    return this.contract === null ? {} : { [CONTRACT_HEADER]: this.contract };
  }

  private shown(text: string): string {
    const spelled = this.respelled?.(text) ?? text;
    return this.fingerprintsWithheld
      ? spelled.replace(/"fingerprint":"[^"]*"/g, '"fingerprint":null')
      : spelled;
  }

  private send(
    answer: Answer,
    response: ServerResponse,
    mark: FrameMark = (frame) => frame,
  ): void {
    if (answer.kind === "drop") {
      response.socket?.destroy();
      return;
    }
    if (answer.kind === "gated") {
      void answer.until.then(() => {
        this.send(answer.then, response, mark);
      });
      return;
    }
    if (answer.kind === "stall") {
      this.stalled.add(response);
      response.on("close", () => this.stalled.delete(response));
      return;
    }
    if (answer.kind === "bytes") {
      response.writeHead(answer.status, {
        "content-type": answer.contentType ?? "application/octet-stream",
        ...(answer.unsized === true
          ? {}
          : { "content-length": String(answer.body.length) }),
        ...answer.headers,
      });
      if (answer.cut === undefined) {
        response.end(
          this.fingerprintsWithheld
            ? Buffer.from(this.shown(answer.body.toString("utf8")))
            : answer.body,
        );
        return;
      }
      const socket = response.socket;
      response.write(answer.body.subarray(0, answer.cut), () => {
        socket?.destroy();
      });
      return;
    }
    if (answer.kind === "json") {
      const body = this.shown(answer.raw ?? JSON.stringify(answer.body));
      const named =
        answer.contract === undefined
          ? this.named()
          : answer.contract === null
            ? {}
            : { [CONTRACT_HEADER]: answer.contract };
      response.writeHead(answer.status, {
        "content-type": "application/json",
        ...named,
        ...(answer.gzip === true ? { "content-encoding": "gzip" } : {}),
        ...answer.headers,
      });
      response.end(answer.gzip === true ? gzipSync(body) : body);
      return;
    }
    response.writeHead(200, {
      "content-type": "text/event-stream",
      "cache-control": "no-cache",
      connection: "keep-alive",
      ...this.named(),
    });
    for (const frame of answer.frames)
      response.write(this.shown(renderFrame(mark(frame))));
    if (!answer.hold) {
      response.end();
      return;
    }
    answer.feed?.attach(response, mark);
    this.holding.add(response);
    response.on("close", () => this.holding.delete(response));
    const pending = new Set<NodeJS.Timeout>();
    for (const batch of answer.delayedFrames ?? []) {
      const timer = setTimeout(() => {
        pending.delete(timer);
        this.delayed.delete(timer);
        if (!response.destroyed) {
          for (const frame of batch.frames)
            response.write(this.shown(renderFrame(mark(frame))));
        }
      }, batch.afterMs);
      timer.unref();
      pending.add(timer);
      this.delayed.add(timer);
    }
    const cancelDelayed = (): void => {
      for (const timer of pending) {
        clearTimeout(timer);
        this.delayed.delete(timer);
      }
      pending.clear();
    };
    response.on("close", cancelDelayed);
    response.on("error", cancelDelayed);
    if (answer.quiet === true) {
      this.stalled.add(response);
      response.on("close", () => this.stalled.delete(response));
      return;
    }
    // Kept alive, as a live subscription is: to a device with an idle bound, a silent held stream is indistinguishable from a stopped server.
    const keepalive = setInterval(() => {
      response.write(renderFrame({ comment: "keepalive" }));
    }, KEEPALIVE_MS);
    keepalive.unref();
    this.held.add(keepalive);
    const stop = (): void => {
      clearInterval(keepalive);
      this.held.delete(keepalive);
    };
    response.on("close", stop);
    response.on("error", stop);
  }
}
