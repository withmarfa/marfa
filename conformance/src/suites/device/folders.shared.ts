import { randomUUID } from "node:crypto";
import {
  cpSync,
  existsSync,
  mkdirSync,
  readFileSync,
  renameSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { execFile, spawnSync } from "node:child_process";
import { promisify } from "node:util";
import { expect } from "vitest";
import { join } from "node:path";
import {
  answers,
  connected,
  edgeEvent,
  edgesPage,
  copyHeadRead,
  copyItemEvent,
  copyLiveReplay,
  copyStreamCursor,
  copyStreamLive,
  refusal,
  SCRIPTED_EDGE_TYPES,
  wireEdge,
  wireItem,
  writeAnswers,
} from "../../device/marfa-answers.js";
import { KEY, folderItem, requireBinary, scriptWrites } from "./harness.js";
import { CliFolder } from "../../device/cli-adapter.js";
import { detachImageAtCleanup, tempFolder } from "../../utils/temp-folder.js";
import { keychainEnv } from "../../utils/keychain.js";
import { ScriptedServer } from "../../device/scripted-server.js";
import {
  FolderDoor,
  type DoorCreate,
  type DoorItem,
} from "../../device/folder-door.js";
import type { FolderHarness } from "./harness.js";
import type { DrainVerdict, QueuedWrite } from "../../device/protocol.js";
import type {
  Answer,
  RecordedRequest,
  Responder,
  SseFrame,
  StreamFeed,
} from "../../device/scripted-server.js";
import type { WireEdgeOptions } from "../../device/marfa-answers.js";

export function isContentWrite(request: RecordedRequest): boolean {
  return (
    request.method !== "GET" &&
    !(request.method === "POST" && request.pathname === "/items/bulk-get") &&
    !(
      request.method === "PUT" &&
      /^\/folders\/[^/]+\/status$/.test(request.pathname)
    )
  );
}

export function isFormOnly(request: RecordedRequest): boolean {
  if (request.method !== "PATCH" || !request.pathname.startsWith("/edges/")) {
    return false;
  }
  const body = JSON.parse(request.body || "{}") as {
    properties?: Record<string, unknown>;
  };
  const changed = Object.keys(body.properties ?? {});
  return changed.length === 1 && changed[0] === "form";
}

/** The status report a folder last sent, with its problems in the order of their codes: the order a device lists them in is not a rule. */
export function lastReport(harness: FolderHarness): {
  sequence: number;
  pending_uploads: number;
  problems: Array<{ code: string; count: number }>;
} {
  const sent = harness.server.requests.filter(
    (request) =>
      request.method === "PUT" &&
      request.pathname === `/folders/${harness.settings.id}/status`,
  );
  const body = sent.at(-1)?.body;
  if (body === undefined) throw new Error("the folder sent no report");
  const report = JSON.parse(body) as ReturnType<typeof lastReport>;
  report.problems.sort((left, right) => left.code.localeCompare(right.code));
  return report;
}

export function put(
  harness: FolderHarness,
  name: string,
  text: string,
): string {
  const path = join(harness.dir, name);
  mkdirSync(join(path, ".."), { recursive: true });
  writeFileSync(path, text);
  return path;
}

export function read(harness: FolderHarness, name: string): string {
  return readFileSync(join(harness.dir, name), "utf8");
}

export function settingsFile(harness: FolderHarness): string {
  return join(harness.dir, ".marfa", "folder.yaml");
}

export function scriptFolderChanges(
  harness: FolderHarness,
  answer?: Answer,
  options: { once?: boolean } = {},
): Array<Record<string, unknown>> {
  const sent: Array<Record<string, unknown>> = [];
  harness.server.answer(
    "PATCH",
    `/folders/${harness.settings.id}`,
    (request) => {
      const body = JSON.parse(request.body) as Record<string, unknown>;
      sent.push(body);
      if (
        answer !== undefined &&
        (options.once !== true || sent.length === 1)
      ) {
        return answer;
      }
      const { version: _version, ...changed } = body;
      harness.settings.settings = { ...harness.settings.settings, ...changed };
      harness.settings.version += 1;
      return answers.updated(folderItem(harness.settings));
    },
  );
  return sent;
}

export function idIn(harness: FolderHarness, name: string): string | undefined {
  return /marfa_id:\s*(\S+)/.exec(read(harness, name))?.[1];
}

/** Replaces a file as an editor's atomic save does: the path holds a new inode with a new birth time. */
export function saveAtomically(
  harness: FolderHarness,
  name: string,
  text: string | Buffer,
): void {
  const beside = join(harness.dir, `.saving-${name.replaceAll("/", "-")}`);
  writeFileSync(beside, text);
  renameSync(beside, join(harness.dir, name));
}

function createdItemId(answer: Answer): string | undefined {
  if (answer.kind !== "json" || answer.status >= 300) return undefined;
  const id = (answer.body as { item?: { id?: unknown } }).item?.id;
  return typeof id === "string" ? id : undefined;
}

export function scriptFolderWrites(
  harness: FolderHarness,
  options: {
    door?: (door: FolderDoor) => void;
    edges?: EdgeDoor;
    tagging?: (request: RecordedRequest) => Answer | undefined;
    creating?: (answer: Answer, request: RecordedRequest) => Answer;
    /** An answer given instead of the door's, which then applies nothing. */
    updating?: (request: RecordedRequest) => Answer | undefined;
    reading?: (answer: Answer, request: RecordedRequest) => Answer;
    historying?: (request: RecordedRequest) => Answer | undefined;
  } = {},
): Map<string, DoorItem> {
  const door = new FolderDoor(
    Object.values(harness.items)
      .flat()
      .map((row): [string, DoorItem] => {
        const item = wireItem(row.item);
        return [
          row.item.id,
          {
            properties: item.properties as Record<string, unknown>,
            type: String(item.type),
            source: String(item.source),
            source_id:
              typeof item.source_id === "string" ? item.source_id : null,
            version: Number(item.version),
            tier: item.tier as "library" | "feed",
            ...(item.state === "active" ? {} : { state: String(item.state) }),
            ...(row.tags === undefined ? {} : { tags: row.tags }),
          },
        ];
      }),
  );
  options.door?.(door);
  const edges = options.edges ?? new EdgeDoor();
  edges.holds = (id) => door.rows.has(id);
  scriptWrites(harness.server, {
    create: [
      (request) => {
        const asked = JSON.parse(request.body) as DoorCreate;
        const { answer, minted } = door.create(asked);
        const sent = options.creating?.(answer, request) ?? answer;
        const answered = createdItemId(sent);
        // An answer naming an item the door already holds is that item, so the pull must not hear it created again.
        if (
          answered !== undefined &&
          minted !== undefined &&
          answered !== minted &&
          door.rows.has(answered)
        ) {
          door.rows.delete(minted);
        } else {
          edges.logItem("item.created", sent);
        }
        return asked.conflicted_copy_of === undefined
          ? sent
          : edges.copyEdges(asked.conflicted_copy_of, sent);
      },
    ],
    update: [
      (request) => {
        const instead = options.updating?.(request);
        if (instead !== undefined) return instead;
        const answer = door.update(
          request.pathname.split("/").at(-1) ?? "unknown",
          JSON.parse(request.body) as Parameters<FolderDoor["update"]>[1],
          { resolve: request.query.get("conflict") === "auto" },
        );
        edges.logItem("item.updated", answer);
        return answer;
      },
    ],
    read: [
      (request) => {
        const id = request.pathname.split("/").at(-1) ?? "";
        const answer =
          request.query.get("include") === "versions"
            ? door.readWithVersions(id)
            : door.read(id);
        return options.reading?.(answer, request) ?? answer;
      },
    ],
    history: [
      (request) =>
        options.historying?.(request) ??
        door.versions(request.pathname.split("/").at(-2) ?? ""),
    ],
    tags: [
      (request) => {
        const standIn = options.tagging?.(request);
        if (standIn !== undefined) return standIn;
        const [, , id = "", door_, tag] = request.pathname.split("/");
        const row = door.rows.get(id);
        if (row !== undefined && door_ === "tags") {
          const held = row.tags ?? [];
          const tags =
            request.method === "POST"
              ? [
                  ...new Set([
                    ...held,
                    ...(JSON.parse(request.body) as { tags: string[] }).tags,
                  ]),
                ]
              : held.filter((named) => named !== decodeURIComponent(tag ?? ""));
          door.rows.set(id, { ...row, tags });
        }
        return writeAnswers.tags(door.rows.get(id)?.tags ?? []);
      },
    ],
    extensions: [{ kind: "json", status: 200, body: {} }],
  });
  harness.server.answer("POST", "/items/bulk", (request) =>
    options.creating === undefined
      ? pageOf(
          (JSON.parse(request.body) as { items: DoorCreate[] }).items.map(
            (entry) => {
              const { answer } = door.create(entry);
              edges.logItem("item.created", answer);
              return answer;
            },
          ),
        )
      : // A fixture standing in for the create door means each create meets it, so the page is refused whole and each goes on its own.
        refusal(400, "validation_error", "Not a page this fixture answers"),
  );
  harness.server.answer("DELETE", /^\/items\/[^/]+$/, (request) => {
    door.rows.delete(request.pathname.split("/").at(-1) ?? "");
    return { kind: "json", status: 204, body: {} };
  });
  harness.server.answer("POST", /^\/items\/[^/]+\/transition$/, (request) =>
    door.transition(
      request.pathname.split("/").at(-2) ?? "",
      String((JSON.parse(request.body) as { state?: unknown }).state),
    ),
  );
  edges.script(harness.server);
  return door.rows;
}

function pageOf(answered: Answer[]): Answer {
  const results = answered.map((answer, index) => {
    const body = (answer.kind === "json" ? answer.body : {}) as {
      item?: { id?: string };
      edge?: { id?: string };
      acknowledged?: boolean;
      error?: { code: string; message: string };
    };
    const id = body.item?.id ?? body.edge?.id;
    if (answer.kind === "json" && answer.status === 201)
      return { index, outcome: "created", id };
    if (body.acknowledged === true)
      return { index, outcome: "skipped", id, reason: "duplicate_id" };
    return {
      index,
      outcome: "errored",
      error: body.error ?? { code: "internal_error", message: "Not created" },
    };
  });
  const counts = { created: 0, updated: 0, skipped: 0, errored: 0 };
  for (const result of results)
    counts[result.outcome as keyof typeof counts] += 1;
  return { kind: "json", status: 200, body: { counts, results } };
}

export class EdgeDoor {
  readonly edges = new Map<string, WireEdgeOptions & { version: number }>();
  /** Every change as its event, ids counting on from the head read's `1`. */
  readonly events: SseFrame[] = [];
  readonly history: string[][] = [];
  placing?: (edge: WireEdgeOptions) => Answer | undefined;
  deleting?: (edge: WireEdgeOptions) => Answer | undefined;
  failListings = 0;
  listing?: (source: string) => Answer | undefined;
  reading?: (id: string) => Answer | undefined;
  /** Edges an item's listing serves as they were, once each: a read answered before a change the copy has since taken. */
  readonly behind = new Map<string, WireEdgeOptions & { version: number }>();
  holds: (id: string) => boolean = () => true;
  private minted = 0;

  hold(edge: WireEdgeOptions): this {
    this.edges.set(edge.id, {
      ...edge,
      version: edge.version ?? 1,
      created_at: edge.created_at ?? this.stamp(),
    });
    return this;
  }

  create(body: WireEdgeOptions): Answer {
    const standIn = this.placing?.(body);
    if (standIn !== undefined) return standIn;
    const repeated = this.edges.get(body.id);
    if (repeated !== undefined) return writeAnswers.edgeRepeated(repeated);
    const held = [...this.edges.values()].some(
      (edge) =>
        edge.from_id === body.from_id &&
        edge.to_id === body.to_id &&
        edge.edge_type === body.edge_type,
    );
    if (held) {
      return answers.edgeDuplicate(
        {
          from_id: body.from_id,
          to_id: body.to_id,
          edge_type: body.edge_type ?? "references",
        },
        this.head(),
      );
    }
    if (
      body.edge_type === "parent-of" &&
      [...this.edges.values()].some(
        (edge) => edge.edge_type === "parent-of" && edge.to_id === body.to_id,
      )
    ) {
      return answers.edgeCardinality(
        { to_id: body.to_id, edge_type: "parent-of" },
        this.head(),
      );
    }
    const edge = { ...body, version: 1, created_at: this.stamp() };
    this.edges.set(edge.id, edge);
    this.log("edge.created", edge);
    return writeAnswers.edge(edge, 201);
  }

  /** Another client deletes the edge. */
  remove(id: string): void {
    const held = this.edges.get(id);
    if (held === undefined) throw new Error(`no edge ${id}`);
    this.edges.delete(id);
    this.log("edge.deleted", held);
  }

  script(server: ScriptedServer): void {
    server.answer("POST", "/edges", (request) =>
      this.create(JSON.parse(request.body) as WireEdgeOptions),
    );
    server.answer("POST", "/edges/bulk", (request) =>
      pageOf(
        (JSON.parse(request.body) as { edges: WireEdgeOptions[] }).edges.map(
          (edge) => this.create(edge),
        ),
      ),
    );
    server.answer("PATCH", /^\/edges\/[^/]+$/, (request) => {
      const held = this.edges.get(request.pathname.split("/").at(-1) ?? "");
      const body = JSON.parse(request.body) as {
        properties?: Record<string, unknown>;
        from_id?: string;
        to_id?: string;
        version: number;
      };
      if (held === undefined) {
        return refusal(404, "edge_not_found", "No such edge");
      }
      // The real door's order: the version, then the ends, then the body.
      if (body.version !== held.version) {
        return answers.edgeVersionConflict(wireEdge(held));
      }
      const ends = {
        from_id: body.from_id ?? held.from_id,
        to_id: body.to_id ?? held.to_id,
      };
      const refused = moveRefusal(held, ends);
      if (refused !== undefined) return refused;
      const moves = ends.from_id !== held.from_id || ends.to_id !== held.to_id;
      for (const end of ["from", "to"] as const) {
        const id = ends[`${end}_id`];
        if (moves && !this.holds(id)) return answers.edgeEndNotFound(end, id);
      }
      if (!moves && body.properties === undefined) {
        return answers.edgeChangesNothing();
      }
      const standIn = this.placing?.({
        ...held,
        ...ends,
        properties: { ...held.properties, ...body.properties },
      });
      if (standIn !== undefined) return standIn;
      const edge = {
        ...held,
        ...ends,
        properties: { ...held.properties, ...body.properties },
        version: held.version + 1,
        updated_at: this.stamp(),
      };
      this.edges.set(edge.id, edge);
      this.log("edge.updated", edge);
      return writeAnswers.edge(edge, 200);
    });
    server.copyAnswer("GET", /^\/edges\/[^/]+$/, (request) => {
      if (this.failListings > 0) {
        this.failListings -= 1;
        return refusal(503, "unavailable", "Try again");
      }
      const id = request.pathname.split("/").at(-1) ?? "";
      const standIn = this.reading?.(id);
      if (standIn !== undefined) return standIn;
      const edge = this.edges.get(id);
      return edge === undefined
        ? refusal(404, "edge_not_found", "No such edge")
        : writeAnswers.edge(edge, 200);
    });
    server.copyAnswer("GET", /^\/items\/[^/]+\/edges$/, (request) => {
      if (this.failListings > 0) {
        this.failListings -= 1;
        return refusal(503, "unavailable", "Try again");
      }
      const source = request.pathname.split("/").at(-2) ?? "";
      const standIn = this.listing?.(source);
      if (standIn !== undefined) return standIn;
      const type = request.query.get("edge_type");
      return edgesPage(
        [...this.edges.values()]
          .filter(
            (edge) =>
              edge.from_id === source &&
              (type === null || edge.edge_type === type),
          )
          .map((edge) => {
            const older = this.behind.get(edge.id);
            this.behind.delete(edge.id);
            return wireEdge(older ?? edge);
          }),
      );
    });
    server.answer("DELETE", /^\/edges\/[^/]+$/, (request) => {
      const id = request.pathname.split("/").at(-1) ?? "";
      const held = this.edges.get(id);
      if (held === undefined) {
        return refusal(404, "edge_not_found", "No such edge");
      }
      const standIn = this.deleting?.(held);
      if (standIn !== undefined) return standIn;
      this.edges.delete(id);
      this.log("edge.deleted", held);
      return writeAnswers.ok();
    });
  }

  relocate(source: string, folderId: string, path: string): void {
    const held = [...this.edges.values()].find(
      (edge) =>
        edge.edge_type === "in-folder" &&
        edge.from_id === source &&
        edge.to_id === folderId,
    );
    if (held === undefined) throw new Error(`${source} has no placement`);
    const edge = {
      ...held,
      properties: { path },
      version: held.version + 1,
      updated_at: this.stamp(),
    };
    this.edges.set(edge.id, edge);
    this.log("edge.updated", edge);
  }

  placements(folderId: string): Map<string, unknown> {
    return new Map(
      [...this.edges.values()]
        .filter(
          (edge) => edge.edge_type === "in-folder" && edge.to_id === folderId,
        )
        .map((edge) => [edge.from_id, edge.properties?.path]),
    );
  }

  /** The id of the newest event the door's stream names. */
  head(): string {
    return String(this.events.length + 1);
  }

  stream(): (request: RecordedRequest) => Answer {
    return (request) => {
      const after = request.headers["last-event-id"];
      const head = this.head();
      if (after === undefined) return copyHeadRead(head);
      return copyLiveReplay(
        head,
        this.events.filter((frame) => Number(frame.id) > Number(after)),
      );
    };
  }

  held(feed: StreamFeed): (request: RecordedRequest) => Answer {
    return (request) => {
      const after = Number(request.headers["last-event-id"] ?? "0");
      return {
        kind: "sse",
        frames: [
          connected,
          copyStreamCursor(this.head()),
          ...this.events.filter((frame) => Number(frame.id) > after),
          copyStreamLive(this.head()),
        ],
        hold: true,
        feed,
      };
    };
  }

  /** Gives a copy the create answered each outbound edge of its original, in the answer and as events, as `versions/copy-edges-own` does for the edge types the fixtures use. */
  copyEdges(original: string, answer: Answer): Answer {
    if (answer.kind !== "json" || answer.status !== 201) return answer;
    const body = answer.body as { item?: Record<string, unknown> };
    const copy = String(body.item?.id);
    const given = [...this.edges.values()]
      .filter(
        (edge) =>
          edge.from_id === original && edge.edge_type !== "derived-from",
      )
      .map((edge) => {
        const made = {
          ...edge,
          id: randomUUID(),
          from_id: copy,
          version: 1,
          created_at: this.stamp(),
        };
        this.edges.set(made.id, made);
        this.log("edge.created", made);
        return made;
      });
    if (given.length === 0) return answer;
    const held = (body.item?.edges ?? {}) as Record<
      string,
      { data: unknown[]; next_cursor: null }
    >;
    const edges = { ...held };
    for (const edge of given) {
      const type = edge.edge_type ?? "references";
      edges[type] = {
        data: [...(edges[type]?.data ?? []), wireEdge(edge)],
        next_cursor: null,
      };
    }
    return { ...answer, body: { ...body, item: { ...body.item, edges } } };
  }

  logItem(kind: string, answer: Answer): void {
    if (answer.kind !== "json" || answer.status >= 300) return;
    const { item, metadata } = answer.body as {
      item?: Record<string, unknown>;
      metadata?: { tags?: string[] };
    };
    if (item === undefined) return;
    this.events.push(
      copyItemEvent(String(this.events.length + 2), kind, item, {
        tags: metadata?.tags ?? [],
      }),
    );
  }

  private log(kind: string, edge: WireEdgeOptions): void {
    this.events.push(
      edgeEvent(String(this.events.length + 2), kind, wireEdge(edge)),
    );
    this.history.push(heldEdges(this));
  }

  /** A moment later than every one before it, so an older edge reads older. */
  private stamp(): string {
    this.minted += 1;
    return new Date(Date.UTC(2026, 8, 18) + this.minted * 1000).toISOString();
  }
}

export function moveRefusal(
  held: WireEdgeOptions,
  ends: { from_id: string; to_id: string },
): Answer | undefined {
  const movesSource = ends.from_id !== held.from_id;
  const movesTarget = ends.to_id !== held.to_id;
  if (!movesSource && !movesTarget) return undefined;
  const edgeType = held.edge_type ?? "references";
  if (movesSource && movesTarget) {
    return answers.edgeMoveRefused(
      "from_id",
      "An update moves one end of an edge at a time; delete it and create the edge wanted",
    );
  }
  const cardinality =
    SCRIPTED_EDGE_TYPES.find((type) => type.id === edgeType)?.cardinality ??
    "many-to-many";
  const keptHoldsOne = movesSource
    ? cardinality === "one-to-one" || cardinality === "one-to-many"
    : cardinality === "one-to-one" || cardinality === "many-to-one";
  if (keptHoldsOne) return undefined;
  return answers.edgeMoveRefused(
    movesSource ? "from_id" : "to_id",
    `Edge "${edgeType}" is ${cardinality}, so the end that stays can hold more than this edge and there is none to replace; create the edge wanted and delete this one`,
  );
}

export function sentCreates(
  harness: FolderHarness,
): Array<Record<string, unknown>> {
  return harness.server.requests.flatMap((request) => {
    if (request.method !== "POST") return [];
    if (request.pathname === "/items")
      return [JSON.parse(request.body) as Record<string, unknown>];
    if (request.pathname === "/items/bulk")
      return (JSON.parse(request.body) as { items: Record<string, unknown>[] })
        .items;
    return [];
  });
}

export function sentTitles(harness: FolderHarness): string[] {
  return sentCreates(harness).map((sent) =>
    String((sent.properties as Record<string, unknown>).title),
  );
}

export function sentUpdates(
  harness: FolderHarness,
): Array<{ id: string; body: Record<string, unknown> }> {
  return harness.server.requests
    .filter(
      (request) =>
        request.method === "PATCH" && /^\/items\/[^/]+$/.test(request.pathname),
    )
    .map((request) => ({
      id: request.pathname.split("/").at(-1) ?? "",
      body: JSON.parse(request.body) as Record<string, unknown>,
    }));
}

export function withoutPlacements(
  harness: FolderHarness,
  rows: QueuedWrite[],
): QueuedWrite[] {
  return rows.filter(
    (row) => !(row.kind.endsWith("_edge") && row.to_id === harness.settings.id),
  );
}

export function itemVerdicts(verdicts: DrainVerdict[]): DrainVerdict[] {
  return verdicts.filter((entry) => !entry.kind.endsWith("_edge"));
}

export function frontOf(harness: FolderHarness, name: string): string {
  return /^---\n[\s\S]*?\n---\n/.exec(read(harness, name))?.[0] ?? "";
}

export function bodyOf(harness: FolderHarness, name: string): string {
  return read(harness, name).slice(frontOf(harness, name).length);
}

export function heldEdges(door: EdgeDoor): string[] {
  return [...door.edges.values()]
    .filter((edge) => edge.edge_type !== "in-folder")
    .map(
      (edge) =>
        `${edge.from_id} ${edge.edge_type ?? "references"} ${edge.to_id}`,
    )
    .sort();
}

export function sentEdgeWrites(harness: FolderHarness): string[] {
  return harness.server.requests.flatMap((request) => {
    if (
      request.method === "POST" &&
      (request.pathname === "/edges" || request.pathname === "/edges/bulk")
    ) {
      const edges =
        request.pathname === "/edges"
          ? [JSON.parse(request.body) as WireEdgeOptions]
          : (JSON.parse(request.body) as { edges: WireEdgeOptions[] }).edges;
      return edges
        .filter((edge) => edge.edge_type !== "in-folder")
        .map(
          (edge) => `create ${edge.from_id} ${edge.edge_type} ${edge.to_id}`,
        );
    }
    if (request.method === "DELETE" && request.pathname.startsWith("/edges/")) {
      return [`delete ${request.pathname.split("/").at(-1) ?? ""}`];
    }
    if (request.method === "PATCH" && request.pathname.startsWith("/edges/")) {
      const id = request.pathname.split("/").at(-1) ?? "";
      const body = JSON.parse(request.body) as {
        from_id?: string;
        to_id?: string;
      };
      if (body.from_id !== undefined) {
        return [`move ${id} source ${body.from_id}`];
      }
      if (body.to_id !== undefined) {
        return [`move ${id} target ${body.to_id}`];
      }
    }
    return [];
  });
}

export function edit(
  harness: FolderHarness,
  name: string,
  from: string | RegExp,
  to: string,
): void {
  const text = read(harness, name);
  const next = text.replace(from, to);
  if (next === text) {
    throw new Error(`${name} does not carry ${String(from)}:\n${text}`);
  }
  writeFileSync(join(harness.dir, name), next);
}

/** Moves the folder onto a volume that keeps names differing only in case apart: a case-sensitive APFS image on a Mac, the temporary folder's own file system elsewhere. */
export async function onCaseSensitiveVolume(
  moved: FolderHarness,
): Promise<void> {
  const scratch = tempFolder("marfa-case-sensitive-");
  const mount = join(scratch, "volume");
  mkdirSync(mount);
  if (process.platform === "darwin") {
    const image = join(scratch, "case.sparseimage");
    const made = spawnSync("hdiutil", [
      "create",
      "-size",
      "256m",
      "-type",
      "SPARSE",
      "-fs",
      "Case-sensitive APFS",
      "-volname",
      "conformance",
      image,
    ]);
    expect(made.status, String(made.stderr)).toBe(0);
    const attached = spawnSync("hdiutil", [
      "attach",
      image,
      "-mountpoint",
      mount,
      "-nobrowse",
      "-noautoopen",
    ]);
    expect(attached.status, String(attached.stderr)).toBe(0);
    detachImageAtCleanup(mount);
  }
  const dir = join(mount, "notes");
  cpSync(moved.dir, dir, { recursive: true });
  rmSync(moved.dir, { recursive: true });
  moved.dir = dir;
  moved.folder = new CliFolder(dir, {
    binary: requireBinary(),
    url: moved.server.url,
    key: KEY,
    registry: moved.registry,
  });
  writeFileSync(join(dir, "case.probe"), "");
  expect(existsSync(join(dir, "CASE.probe"))).toBe(false);
  rmSync(join(dir, "case.probe"));
}

/** A stream answer given twice: to the restore checks a push that sends passes first (`folder-setup/restored-checked-before-send`), then to its catch-up. */
export function checkedThenCaught(answer: Responder): Responder[] {
  return [answer, answer];
}

const execute = promisify(execFile);

export type Between = ["delete", string] | ["append", string, string];

/** Runs `folders <command> <directory>` at a terminal, and once it asks `question`, makes the changes and answers. */
export async function answeredAtTerminal(
  made: FolderHarness,
  [command, ...flags]: [string, ...string[]],
  question: string,
  answer: string,
  between: Between[] = [],
): Promise<{ output: string }> {
  const script = String.raw`
import errno, json, os, pty, select, signal, sys, time
answer = sys.argv[1]
actions = json.loads(sys.argv[2])
question = sys.argv[3].encode()
pid, master = pty.fork()
if pid == 0:
    os.execv(sys.argv[4], sys.argv[4:])
output = b""
answered = False
finished = False
try:
    deadline = time.monotonic() + 15
    while time.monotonic() < deadline:
        if not select.select([master], [], [], 0.1)[0]:
            continue
        try:
            chunk = os.read(master, 65536)
        except OSError as error:
            if error.errno == errno.EIO:
                break
            raise
        if not chunk:
            break
        output += chunk
        sys.stdout.buffer.write(chunk)
        sys.stdout.buffer.flush()
        if not answered and question in output:
            for action in actions:
                if action[0] == "delete":
                    os.remove(action[1])
                else:
                    with open(action[1], "a") as handle:
                        handle.write(action[2])
            os.write(master, (answer + "\n").encode())
            answered = True
    else:
        raise RuntimeError("terminal command did not finish")
    _, status = os.waitpid(pid, 0)
    finished = True
    sys.exit(os.waitstatus_to_exitcode(status))
finally:
    if not finished:
        os.kill(pid, signal.SIGKILL)
        os.waitpid(pid, 0)
    os.close(master)
`;
  const actions = between.map((action) =>
    action[0] === "delete"
      ? ["delete", join(made.dir, action[1])]
      : ["append", join(made.dir, action[1]), action[2]],
  );
  const { stdout } = await execute(
    "python3",
    [
      "-I",
      "-c",
      script,
      answer,
      JSON.stringify(actions),
      question,
      requireBinary(),
      "folders",
      command,
      made.dir,
      ...flags,
    ],
    {
      env: {
        ...process.env,
        ...keychainEnv(),
        MARFA_FOLDER_REGISTRY: made.registry,
      },
    },
  );
  return { output: stdout };
}
