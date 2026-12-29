import { createHash } from "node:crypto";
import {
  closeSync,
  existsSync,
  mkdirSync,
  openSync,
  readdirSync,
  statSync,
  writeFileSync,
  writeSync,
} from "node:fs";
import { DatabaseSync } from "node:sqlite";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { v7 as uuidv7 } from "uuid";
import { BindingDevice } from "../../device/binding-adapter.js";
import {
  CliDevice,
  CliFolder,
  newStore,
  type AddedFolder,
  type FolderSettings,
} from "../../device/cli-adapter.js";
import type { Outcome, QueuedWrite } from "../../device/protocol.js";
import type {
  Answer,
  RecordedRequest,
  Responder,
  StreamFeed,
} from "../../device/scripted-server.js";
import { ScriptedServer } from "../../device/scripted-server.js";
import {
  answers,
  edgeTypeCatalog,
  refusal,
  edgesPage,
  copyHeadRead,
  copyLiveReplay,
  copyReplay,
  SCRIPTED_REACH,
  itemsPage,
  typeCatalog,
  wireEdge,
  wireItem,
  writeAnswers,
  type WireEdgeOptions,
  type WireItemOptions,
} from "../../device/marfa-answers.js";
import { tempFolder } from "../../utils/temp-folder.js";

export const KEY = "device-fixture-key";

/** Leaves a store as schema 17 held it, before its items held `restored_at`. */
export function asStoreBeforeRestoredAt(store: string): void {
  asStoreBeforeFingerprints(store);
  const db = new DatabaseSync(store);
  try {
    db.exec(
      [
        "ALTER TABLE items DROP COLUMN restored_at",
        "PRAGMA user_version = 17",
      ].join("; "),
    );
  } finally {
    db.close();
  }
}

/** Leaves a store as schema 31 held it, before a file's record named the fields it shows otherwise than its item. */
export function asStoreBeforeFieldBases(store: string): void {
  const db = new DatabaseSync(store);
  try {
    db.exec(
      [
        "ALTER TABLE queue DROP COLUMN known_at_send",
        "ALTER TABLE answer_receipts DROP COLUMN known_at_send",
        "ALTER TABLE held_states DROP COLUMN restored_at",
        "ALTER TABLE row_receipts DROP COLUMN whole",
        "ALTER TABLE row_receipts DROP COLUMN passed",
        `CREATE TABLE row_receipts_past (
           item_id TEXT NOT NULL,
           name TEXT NOT NULL,
           id TEXT NOT NULL,
           batch TEXT NOT NULL,
           removal INTEGER NOT NULL,
           answered_at INTEGER NOT NULL,
           fingerprint TEXT,
           ord INTEGER NOT NULL,
           undoes TEXT,
           PRIMARY KEY (item_id, name, id, ord)
         ) WITHOUT ROWID`,
        "CREATE INDEX row_receipts_past_answered ON row_receipts_past (answered_at)",
        "DROP INDEX queue_item",
        "CREATE INDEX queue_item ON queue (item_id)",
        `CREATE TABLE held_outcomes (
           item_id TEXT NOT NULL,
           name TEXT NOT NULL,
           id TEXT NOT NULL,
           op TEXT NOT NULL CHECK (op IN ('put', 'patch', 'delete')),
           patch TEXT,
           fingerprint TEXT,
           at TEXT NOT NULL,
           PRIMARY KEY (item_id, name, id)
         ) WITHOUT ROWID`,
        "DROP INDEX IF EXISTS answer_receipts_copies",
        `UPDATE folder_files SET bases = json_set(bases, '$.held', json((
           SELECT json_group_array(json(json_remove(value, '$.apart')))
             FROM json_each(bases, '$.held'))))
           WHERE bases IS NOT NULL`,
        "PRAGMA user_version = 31",
      ].join("; "),
    );
  } finally {
    db.close();
  }
}

/** A store as a build before folders kept a record of each carried item left it, at schema 26, where each was bound at the path its file left and a journal row named the file that carries it. */
export function asStoreBeforeCarriedRecords(store: string): void {
  asStoreBeforeFieldBases(store);
  const db = new DatabaseSync(store);
  try {
    const columns =
      "item_id, identity, content_hash, presentation, blob, written_hash, links, edge_lines, edit_line, writes, embeds, bases, hold, hold_detail";
    db.exec(
      [
        "DROP TABLE aside_rows",
        "DROP TABLE aside_tables",
        "DROP TABLE row_receipts_past",
        "ALTER TABLE row_receipts DROP COLUMN undoes",
        "DROP TABLE fill_aside",
        "ALTER TABLE answer_receipts DROP COLUMN conflicted_copy_id",
        "ALTER TABLE folder_files DROP COLUMN volume",
        "CREATE TEMP TABLE carried AS SELECT * FROM folder_carried",
        "DROP TABLE folder_carried",
        "DROP TRIGGER folder_files_not_carried",
        "DROP TRIGGER folder_files_not_carried_update",
        `INSERT INTO folder_files (path, seen_at, ${columns})
           SELECT home, since, ${columns} FROM carried`,
        "CREATE TEMP TABLE journal_kept AS SELECT path, item_id, missing_since, kept, reason, identity, content_hash, waits_on FROM folder_journal",
        "DROP TABLE folder_journal",
        `CREATE TABLE folder_journal (
           path TEXT NOT NULL,
           item_id TEXT NOT NULL,
           missing_since TEXT NOT NULL,
           kept TEXT CHECK (kept IN ('arriving', 'unsure', 'carried')),
           reason TEXT,
           identity TEXT,
           content_hash TEXT,
           waits_on TEXT,
           PRIMARY KEY (path, item_id)
         ) WITHOUT ROWID`,
        "INSERT INTO folder_journal (path, item_id, missing_since, kept, reason, identity, content_hash, waits_on) SELECT path, item_id, missing_since, kept, reason, identity, content_hash, waits_on FROM journal_kept",
        `INSERT INTO folder_journal (path, item_id, missing_since, kept, reason, identity, content_hash)
           SELECT home, item_id, since, 'carried', carrier, identity, content_hash FROM carried`,
        "PRAGMA user_version = 26",
      ].join("; "),
    );
  } finally {
    db.close();
  }
}

/** A store as a build before a refused body link kept where the server's log stood left it, at schema 25. */
function asStoreBeforeRefusalHeads(store: string): void {
  asStoreBeforeCarriedRecords(store);
  const db = new DatabaseSync(store);
  try {
    db.exec(
      [
        "ALTER TABLE body_names DROP COLUMN refused_instance",
        "ALTER TABLE body_names DROP COLUMN refused_head",
        "PRAGMA user_version = 25",
      ].join("; "),
    );
  } finally {
    db.close();
  }
}

/** A store as a build before folders kept each hold by its kind left it, at schema 24, where each binding held the words its hold showed. */
export function asStoreBeforeHoldKinds(store: string): void {
  asStoreBeforeRefusalHeads(store);
  const db = new DatabaseSync(store);
  try {
    db.exec(
      [
        "ALTER TABLE folder_files ADD COLUMN held TEXT",
        `UPDATE folder_files SET held = CASE hold
           WHEN 'refused' THEN 'refused: ' || hold_detail
           WHEN 'refused_locally' THEN 'refused: local item validation: ' || hold_detail
           WHEN 'over_limit' THEN 'refused: local item validation: validation (over_request_limit): This write is ' || hold_detail
           WHEN 'base_unproven' THEN 'unproven: Marfa can''t tell which version of the item this file shows, so it compares the file with each version it holds and keeps the file as a conflicted copy if none matches'
           WHEN 'base_gone' THEN 'judging: the version it was edited from is no longer on the server'
           WHEN 'copy_withdrawn' THEN 'unproven: the conflicted copy asked for it was withdrawn'
           WHEN 'same_as_copy' THEN 'unproven: it holds the text of a conflicted copy another file here is bound to'
           WHEN 'copy_refused' THEN 'unproven: ' || hold_detail
           WHEN 'not_utf8' THEN 'unreadable: it is not UTF-8 text; saved as UTF-8, it is sent'
           WHEN 'holds_nul' THEN 'unreadable: it holds a NUL byte, as UTF-16 text does, so it is not read as text; saved as UTF-8 with no NUL, it is sent'
           WHEN 'unreadable' THEN 'unreadable: ' || hold_detail
           WHEN 'edges' THEN 'edges: ' || hold_detail
           ELSE 'edges, waiting: ' || hold_detail
         END
         WHERE hold IS NOT NULL`,
        "ALTER TABLE folder_files DROP COLUMN hold_detail",
        "ALTER TABLE folder_files DROP COLUMN hold",
        "PRAGMA user_version = 24",
      ].join("; "),
    );
  } finally {
    db.close();
  }
}

/** A store as a build before its items held their own read-only mark left it, at schema 22. */
export function asStoreBeforeReadOnlyMark(store: string): void {
  asStoreBeforeHoldKinds(store);
  const db = new DatabaseSync(store);
  try {
    db.exec(
      [
        "DROP TABLE events_taken",
        "DROP INDEX items_marked",
        "ALTER TABLE items DROP COLUMN read_only_marked",
        "ALTER TABLE items DROP COLUMN read_only_reason",
        "PRAGMA user_version = 22",
      ].join("; "),
    );
  } finally {
    db.close();
  }
}

/** A store as a build before folders kept a record of each item's edge and tag lines left it, at schema 21, where each binding held its item's tag record and nothing recorded edge lines. */
export function asStoreBeforeItemRecord(store: string): void {
  asStoreBeforeReadOnlyMark(store);
  const db = new DatabaseSync(store);
  try {
    db.exec(
      [
        "ALTER TABLE folder_files ADD COLUMN own TEXT",
        `UPDATE folder_files SET own = (
           SELECT json_object(
             'line', json_extract(record, '$.tags.line'),
             'agreed', json(json_extract(record, '$.tags.agreed')),
             'moved', json_object(
               'tags_added', json(COALESCE(json_extract(record, '$.tags.moved.added'), '[]')),
               'tags_removed', json(COALESCE(json_extract(record, '$.tags.moved.removed'), '[]')),
               'states', json(COALESCE(json_extract(record, '$.tags.states'), '[]'))))
             FROM folder_shown
            WHERE folder_shown.item_id = folder_files.item_id
              AND json_type(record, '$.tags') IS NOT NULL)`,
        "DROP TABLE folder_shown",
        "PRAGMA user_version = 21",
      ].join("; "),
    );
  } finally {
    db.close();
  }
}

/** A store as a build before its items held `last_activity_at` left it, at schema 20. */
export function asStoreBeforeLastActivity(store: string): void {
  asStoreBeforeItemRecord(store);
  const db = new DatabaseSync(store);
  try {
    db.exec(
      [
        "DROP TRIGGER queue_activity_insert",
        "DROP TRIGGER queue_activity_update",
        "DROP TRIGGER queue_activity_delete",
        "DROP VIEW waiting_activity",
        "DROP INDEX items_last_activity",
        "DROP INDEX items_state_last_activity",
        "ALTER TABLE items DROP COLUMN last_activity_at",
        "ALTER TABLE items DROP COLUMN server_last_activity_at",
        "PRAGMA user_version = 20",
      ].join("; "),
    );
  } finally {
    db.close();
  }
}

/** A store as a build before folders kept a record of each file's bases left it, at schema 19. */
export function asStoreBeforeFolderBases(store: string): void {
  asStoreBeforeLastActivity(store);
  const db = new DatabaseSync(store);
  try {
    db.exec(
      "ALTER TABLE folder_files DROP COLUMN bases; PRAGMA user_version = 19",
    );
  } finally {
    db.close();
  }
}

/** A store as a build before devices kept fingerprints left it, at schema 18. */
export function asStoreBeforeFingerprints(store: string): void {
  asStoreBeforeFolderBases(store);
  const db = new DatabaseSync(store);
  try {
    db.exec(
      [
        "DROP TRIGGER queue_rows_gone",
        `CREATE TRIGGER queue_rows_gone AFTER DELETE ON queue
           WHEN OLD.kind = 'write_rows'
         BEGIN
           INSERT OR IGNORE INTO rows_dirty (item_id, name, id)
             SELECT item_id, name, id FROM rows_laid WHERE write_id = OLD.id AND batch IS NULL;
           DELETE FROM rows_laid WHERE write_id = OLD.id AND batch IS NULL;
         END`,
        "DROP TABLE held_outcomes",
        "DROP TABLE row_bases",
        "DROP TABLE held_states",
        "DROP TABLE held_reaches",
        "ALTER TABLE row_receipts DROP COLUMN patch",
        "ALTER TABLE row_receipts DROP COLUMN ord",
        "ALTER TABLE answer_receipts DROP COLUMN fingerprint",
        "ALTER TABLE answer_receipts DROP COLUMN kind",
        "ALTER TABLE answer_receipts DROP COLUMN body",
        "ALTER TABLE answer_receipts DROP COLUMN base",
        "ALTER TABLE answer_receipts DROP COLUMN base_version",
        "ALTER TABLE answer_receipts DROP COLUMN base_fingerprint",
        "ALTER TABLE queue DROP COLUMN base_fingerprint",
        "ALTER TABLE row_receipts DROP COLUMN fingerprint",
        "DROP TABLE recoveries",
        "PRAGMA user_version = 18",
      ].join("; "),
    );
  } finally {
    db.close();
  }
}

/** The print of the last event the copy took, as the store keeps it: the event's kind, id, version and time, then its fingerprint where it has one. */
export function lastEventPrint(store: string): string {
  const db = new DatabaseSync(store, { readOnly: true });
  try {
    const row = db.prepare("SELECT print FROM event_anchor").get() as
      { print: string } | undefined;
    if (row === undefined) throw new Error("the copy holds no last event");
    return row.print;
  } finally {
    db.close();
  }
}

/** Leaves the last event the copy took held without its fingerprint, its last space-separated token, and the cursor without its event fingerprint, as a copy that took it before devices kept fingerprints holds them. The store stays at its schema, so no refill is owed. */
export function withoutLastEventFingerprint(store: string): string {
  const print = lastEventPrint(store);
  const tokens = print.split(" ");
  const last = tokens.pop() ?? "";
  if (!last.startsWith("1:") || tokens.length === 0) {
    throw new Error(`the last event's print has no fingerprint: ${print}`);
  }
  const stripped = tokens.join(" ");
  const db = new DatabaseSync(store);
  try {
    db.prepare("UPDATE event_anchor SET print = ?").run(stripped);
    const dropped = db
      .prepare("DELETE FROM meta WHERE key = 'event_cursor_fingerprint'")
      .run();
    if (dropped.changes !== 1) {
      throw new Error("the cursor holds no event fingerprint");
    }
  } finally {
    db.close();
  }
  return stripped;
}

/** An edit that changes nothing queues none, and fails the fixture here. */
export function queuedEdit(
  outcome: Outcome<QueuedWrite | null>,
): Outcome<QueuedWrite> {
  if (!outcome.ok) return outcome;
  if (outcome.value === null) {
    throw new Error("the edge edit queued no write, though it was meant to");
  }
  return { ok: true, value: outcome.value };
}

export function readsOf(server: ScriptedServer, id: string): number {
  return server.requests.filter(
    (request) =>
      (request.method === "GET" && request.pathname === `/items/${id}`) ||
      (request.method === "POST" &&
        request.pathname === "/items/bulk-get" &&
        (JSON.parse(request.body) as { ids: string[] }).ids.includes(id)),
  ).length;
}

export function requireBinary(): string {
  const binary = process.env.MARFA_DEVICE_BIN;
  if (binary === undefined || binary === "") {
    throw new Error(
      "MARFA_DEVICE_BIN is unset. Build the binary (`cargo build -p marfa-cli` under core/) and point this at it; the conformance job does both.",
    );
  }
  refuseIfStale({
    artifact: binary,
    name: "MARFA_DEVICE_BIN",
    crates: ["marfa-rules", "marfa-core", "marfa-cli"],
    rebuild: "`cargo build -p marfa-cli` under core/",
  });
  return binary;
}

/** A debug build: the binding fixtures hold the engine at a point and move the clock it waits by, which a release build leaves out. */
export function requireModule(): string {
  const module = process.env.MARFA_DEVICE_MODULE;
  if (module === undefined || module === "") {
    throw new Error(
      "MARFA_DEVICE_MODULE is unset. Build the module (`pnpm --ignore-workspace install && pnpm --ignore-workspace run build:debug` under core/bindings/node/) and point this at the marfa-core.*.node file it writes there; the conformance job does both.",
    );
  }
  refuseIfStale({
    artifact: module,
    name: "MARFA_DEVICE_MODULE",
    // The module is compiled from the binding's crate and the engine, and not from the command's.
    crates: ["marfa-rules", "marfa-core", "bindings/node"],
    rebuild:
      "`pnpm --ignore-workspace run build:debug` under core/bindings/node/",
  });
  return module;
}

/** This suite tests an artifact, not a checkout: nothing in the local chain rebuilds it, so a run after an edit exercises the previous build and a change that breaks the device reads as green. */
function refuseIfStale(options: {
  artifact: string;
  name: string;
  crates: string[];
  rebuild: string;
}): void {
  const { artifact, name, crates, rebuild } = options;
  let built: number;
  try {
    built = statSync(artifact).mtimeMs;
  } catch {
    throw new Error(
      `${name} points at ${artifact}, which does not exist. Build it with ${rebuild}.`,
    );
  }
  const core = resolve(
    fileURLToPath(new URL(".", import.meta.url)),
    "../../../../core",
  );
  // A binding beside these crates, or a test under a crate's `tests/`, is not in the binary, so counting it would refuse a binary that `cargo build -p marfa-cli` has no reason to relink.
  const sources = crates
    .map((crate) => join(core, crate, "src"))
    .filter((source) => existsSync(source));
  let newest = 0;
  let newestPath = "";
  const walk = (dir: string): void => {
    for (const entry of readdirSync(dir, { withFileTypes: true })) {
      if (entry.name === "target" || entry.name === "node_modules") continue;
      const full = join(dir, entry.name);
      if (entry.isDirectory()) {
        walk(full);
      } else if (
        entry.name.endsWith(".rs") ||
        entry.name === "schema.sql" ||
        entry.name === "builtin_catalog.json"
      ) {
        const at = statSync(full).mtimeMs;
        if (at > newest) {
          newest = at;
          newestPath = full;
        }
      }
    }
  };
  for (const source of sources) walk(source);
  if (newest > built) {
    throw new Error(
      `${name} is older than the source it is built from — ${newestPath} changed after ` +
        `${artifact} was built, so this run would measure the previous build and report it as this one. ` +
        `Run ${rebuild} and try again.`,
    );
  }
}

export interface Harness {
  server: ScriptedServer;
  device: CliDevice;
  stop: () => Promise<void>;
}

export async function startHarness(label: string): Promise<Harness> {
  const server = await ScriptedServer.start();
  const device = new CliDevice({
    binary: requireBinary(),
    store: newStore(label),
    url: server.url,
    key: KEY,
  });
  return {
    server,
    device,
    /** Stopping is where a door nobody scripted is reported: it answers 501, a device reads that as one more refusal, and a fixture then reads it as the refusal it was testing for. */
    stop: async () => {
      const unscripted = [...server.unmatchedRequests];
      await server.stop();
      if (unscripted.length > 0) {
        throw new Error(
          `the device went to a door no answer was scripted for, and read the 501 as a refusal: ${unscripted.join(", ")}`,
        );
      }
    },
  };
}

export interface BindingHarness {
  server: ScriptedServer;
  device: BindingDevice;
  reader: () => Promise<BindingDevice>;
  stop: () => Promise<void>;
}

export async function startBindingHarness(
  label: string,
  options: { server?: boolean } = {},
): Promise<BindingHarness> {
  const module = requireModule();
  const server = await ScriptedServer.start();
  const readers: BindingDevice[] = [];
  const device = await BindingDevice.start({
    module,
    store: newStore(label),
    ...(options.server === false ? {} : { url: server.url, key: KEY }),
  });
  return {
    server,
    device,
    reader: async () => {
      const reading = await BindingDevice.start({
        module,
        store: device.store,
        reader: true,
      });
      readers.push(reading);
      return reading;
    },
    stop: async () => {
      const unscripted = [...server.unmatchedRequests];
      // The device first: it may hold a stream or a request the server would
      // otherwise wait on.
      await Promise.all(readers.map((reading) => reading.close()));
      await device.close();
      await server.stop();
      if (unscripted.length > 0) {
        throw new Error(
          `the binding went to a door no answer was scripted for, and read the 501 as a refusal: ${unscripted.join(", ")}`,
        );
      }
    },
  };
}

/** Answers for a door are consumed in order and the last one repeats, so a fixture writes the whole sequence before the device runs: an answer appended after the device has been through a door queues behind the one still answering. */
export function scriptHydration(
  server: ScriptedServer,
  options: {
    head: string | (() => string);
    replay?: (cursor: string) => Answer;
    statusReport?: Responder[];
    instance?: () => string;
    items?: Record<string, Array<{ item: WireItemOptions; tags?: string[] }>>;
    edges?: Record<string, WireEdgeOptions[]>;
    catalog?: Responder;
    edgeTypes?: Responder;
    lookup?: (text: string) => Answer | undefined;
    key?: Responder[];
    pageSize?: number;
    drop?: (offset: number) => boolean | Answer;
    statsHeldUntil?: Promise<void>;
    pagesHeldUntil?: Promise<void>;
    firstPageDropped?: boolean;
    reading?: FilterReading;
  },
): void {
  server.answer(
    "PUT",
    /^\/folders\/[^/]+\/status$/,
    ...(options.statusReport ?? [
      (request) => ({
        kind: "json",
        status: 200,
        body: {
          accepted: true,
          sequence: (JSON.parse(request.body) as { sequence: number }).sequence,
          received_at: "2026-01-01T00:00:00.000Z",
        },
      }),
    ]),
  );
  server.answer("DELETE", /^\/folders\/[^/]+\/status\/[^/]+$/, () => ({
    kind: "json",
    status: 200,
    body: { ok: true, remaining: 0 },
  }));
  const copyInstance = (answer: Answer): Answer => {
    if (options.instance === undefined || answer.kind !== "sse") return answer;
    return {
      ...answer,
      frames: answer.frames.map((frame) =>
        frame.event === "stream_cursor" || frame.event === "stream_live"
          ? {
              ...frame,
              data: {
                ...(frame.data as Record<string, unknown>),
                instance_id: options.instance!(),
              },
            }
          : frame,
      ),
    };
  };
  const head = (): string =>
    typeof options.head === "string" ? options.head : options.head();
  const items = options.items ?? {};
  const edges = options.edges;
  if (edges !== undefined) {
    server.copyAnswer("GET", "/edges", (request) => {
      const type = request.query.get("edge_type") ?? "";
      return edgesPage(
        (edges[type] ?? []).map((edge) =>
          wireEdge({ ...edge, edge_type: type }),
        ),
      );
    });
  }
  server.copyAnswer(
    "GET",
    "/edge-types",
    options.edgeTypes ?? edgeTypeCatalog(),
  );
  scriptKey(server, ...(options.key ?? []));
  server.copyAnswer(
    "GET",
    "/events",
    (request) => {
      if (
        request.query.toString() !== "edges=all&copy=true" ||
        request.headers["last-event-id"] !== undefined ||
        request.headers["x-marfa-reach"] !== undefined
      )
        return refusal(
          400,
          "validation_error",
          "invalid copy bootstrap request",
        );
      return copyInstance(copyHeadRead(head()));
    },
    (request) => {
      const cursor = request.headers["last-event-id"];
      const fence = request.headers["x-marfa-reach"];
      if (request.query.toString() !== "edges=all&copy=true")
        return refusal(400, "validation_error", "invalid copy stream query");
      if (cursor === undefined && fence === undefined)
        return copyInstance(copyHeadRead(head()));
      if (
        cursor === undefined ||
        !/^(0|[1-9][0-9]*)$/.test(cursor) ||
        BigInt(cursor) > 9223372036854775807n ||
        fence !== SCRIPTED_REACH
      )
        return refusal(400, "validation_error", "invalid copy replay request");
      return copyInstance(options.replay?.(cursor) ?? copyReplay(head(), []));
    },
  );
  server.copyAnswer("GET", "/types", options.catalog ?? typeCatalog());
  scriptStats(
    server,
    items,
    options.statsHeldUntil,
    options.reading,
    edges ?? {},
  );
  const pageHeld = (request: RecordedRequest, page: Answer): Answer => {
    const first =
      request.query.get("cursor") === null &&
      request.query.get("filter") === null;
    if (first && options.firstPageDropped === true) return { kind: "drop" };
    return first && options.pagesHeldUntil !== undefined
      ? { kind: "gated", until: options.pagesHeldUntil, then: page }
      : page;
  };
  server.copyAnswer("GET", "/items", (request) => {
    const type = request.query.get("type");
    const forType =
      type === null
        ? Object.values(items)
            .flat()
            .filter((row) => !isHiddenType(row.item.type ?? ""))
        : (items[type] ?? []);
    // The state parameter is honored rather than ignored: a scripted server more generous than the real one lets a device that stopped asking for every state stay green (`device/list-default-active`).
    const asked = inStates(request.query.get("state") ?? "active");
    const tier = request.query.get("tier");
    const allOf = (request.query.get("tags") ?? "")
      .split(",")
      .filter((tag) => tag !== "");
    const filter = request.query.get("filter");
    const byId = filter === null ? null : /^id eq "([^"]*)"$/.exec(filter);
    const matches =
      filter === null || byId !== null
        ? null
        : (options.reading?.(filter) ?? scriptedFilter(filter));
    if (matches === undefined)
      return refusal(400, "validation_error", `no scripted filter: ${filter}`);
    const reached = beneathOf(request.query.get("beneath"), edges ?? {});
    const inState = forType
      .filter(
        (row) => reached === null || reached.has(String(wireItem(row.item).id)),
      )
      .filter((row) => asked(row.item.state ?? "active"))
      .filter(
        (row) =>
          tier === null ||
          tier === "all" ||
          (row.item.tier ?? "library") === tier,
      )
      .filter((row) => allOf.every((tag) => (row.tags ?? []).includes(tag)))
      .filter((row) => matches === null || matches(row));
    if (byId === null) {
      const size = options.pageSize ?? Math.max(inState.length, 1);
      const offset = Number(request.query.get("cursor") ?? "0");
      const dropped = offset > 0 ? options.drop?.(offset) : undefined;
      if (dropped === true) return { kind: "drop" };
      if (dropped !== undefined && dropped !== false) return dropped;
      const next = offset + size;
      return pageHeld(
        request,
        itemsPage(
          inState.slice(offset, next).map((row) => ({
            item: wireItem(
              reached === null ? row.item : withOwnEdges(row.item, edges ?? {}),
            ),
            tags: row.tags,
          })),
          next < inState.length ? { nextCursor: String(next) } : {},
        ),
      );
    }
    return itemsPage(
      inState
        .filter((row) => row.item.id === byId[1])
        .map((row) => ({ item: wireItem(row.item), tags: row.tags })),
    );
  });
  scriptTitles(server, items, options.lookup, options.catalog);
}

function withOwnEdges(
  item: WireItemOptions,
  edges: Record<string, WireEdgeOptions[]>,
): WireItemOptions {
  if (item.edges !== undefined) return item;
  const drawn: Record<string, unknown> = {};
  for (const [type, all] of Object.entries(edges)) {
    const own = all.filter((edge) => edge.from_id === item.id);
    if (own.length > 0)
      drawn[type] = {
        data: own.map((edge) => wireEdge({ ...edge, edge_type: type })),
        next_cursor: null,
      };
  }
  return { ...item, edges: drawn };
}

function beneathOf(
  root: string | null,
  edges: Record<string, WireEdgeOptions[]>,
): Set<string> | null {
  if (root === null) return null;
  const reached = new Set([root]);
  let grown = true;
  while (grown) {
    grown = false;
    for (const edge of edges["parent-of"] ?? []) {
      if (reached.has(edge.from_id) && !reached.has(edge.to_id)) {
        reached.add(edge.to_id);
        grown = true;
      }
    }
  }
  return reached;
}

function inStates(asked: string): (state: string) => boolean {
  if (asked === "any") return () => true;
  const states = asked.split(",");
  return (state) => states.includes(state);
}

type FilteredItem = { item: WireItemOptions; tags?: string[] };

export type FilterReading = (
  filter: string,
) => ((row: FilteredItem) => boolean) | undefined;

export function scriptedFilter(
  filter: string,
): ((row: FilteredItem) => boolean) | undefined {
  const anyOf = filter
    .split(/\s+OR\s+/)
    .map((part) => part.split(/\s+AND\s+/).map(scriptedTerm));
  if (anyOf.some((allOf) => allOf.some((term) => term === undefined)))
    return undefined;
  const terms = anyOf as Array<Array<(row: FilteredItem) => boolean>>;
  return (row) => terms.some((allOf) => allOf.every((term) => term(row)));
}

function scriptedTerm(
  term: string,
): ((row: FilteredItem) => boolean) | undefined {
  const parts =
    /^(tags|source|id|properties\.[A-Za-z0-9_]+) (eq|neq|gt|gte|lt|lte|contains|exists|not_exists)(?: (".*"|-?[0-9.]+|true|false))?$/.exec(
      term.trim(),
    );
  if (parts === null) return undefined;
  const [, field, op, raw] = parts;
  const value: unknown = raw === undefined ? undefined : JSON.parse(raw);
  const read = (row: FilteredItem): unknown => {
    if (field === "tags") return row.tags ?? [];
    const item = wireItem(row.item);
    if (field === "source" || field === "id") return item[field];
    return (item.properties as Record<string, unknown>)[
      field.slice("properties.".length)
    ];
  };
  const present = (held: unknown) =>
    held !== undefined &&
    held !== null &&
    !(Array.isArray(held) && held.length === 0);
  switch (op) {
    case "exists":
      return raw === undefined ? (row) => present(read(row)) : undefined;
    case "not_exists":
      return raw === undefined ? (row) => !present(read(row)) : undefined;
    case "contains":
      if (field !== "tags" || typeof value !== "string") return undefined;
      return (row) => (read(row) as string[]).includes(value);
    case "eq":
      return raw === undefined ? undefined : (row) => read(row) === value;
    case "neq":
      return raw === undefined ? undefined : (row) => read(row) !== value;
    default: {
      if (typeof value !== "number") return undefined;
      const compare = {
        gt: (a: number) => a > value,
        gte: (a: number) => a >= value,
        lt: (a: number) => a < value,
        lte: (a: number) => a <= value,
      }[op as "gt" | "gte" | "lt" | "lte"];
      return (row) => {
        const held = read(row);
        return typeof held === "number" && compare(held);
      };
    }
  }
}

/** The white space Unicode names, which the server trims from a name. */
const WHITE_SPACE = /^\p{White_Space}+|\p{White_Space}+$/gu;

/** A name as the server folds it for `POST /items/titles`: trimmed, in NFC, lowercased one code point at a time, and in NFC again. */
export function foldedName(text: string): string {
  let lowered = "";
  for (const point of text.replace(WHITE_SPACE, "").normalize("NFC"))
    lowered += point.toLowerCase();
  return lowered.normalize("NFC");
}

function isHiddenType(type: string): boolean {
  return type.startsWith("system.") || type.startsWith("app.");
}

/** The items one name answers with, as the server lists at most. */
const TITLES_PER_NAME = 20;

export function scriptTitles(
  server: ScriptedServer,
  items: Record<string, Array<{ item: WireItemOptions }>>,
  lookup?: (text: string) => Answer | undefined,
  catalog: Responder = typeCatalog(),
): void {
  server.answer("POST", "/items/titles", (request) => {
    const asked = (JSON.parse(request.body) as { names: string[] }).names;
    for (const name of asked) {
      const standIn = lookup?.(name);
      if (standIn !== undefined) return standIn;
    }
    const declared = new Map(
      (
        (typeof catalog === "function" ? catalog(request) : catalog) as {
          body: { data: Array<Record<string, unknown>> };
        }
      ).body.data.map((type) => [String(type.id), type]),
    );
    const titleFieldOf = (type: string): string => {
      const seen = new Set<string>();
      for (
        let at = declared.get(type);
        at !== undefined && !seen.has(String(at.id));
        at =
          at.parent === undefined ? undefined : declared.get(String(at.parent))
      ) {
        seen.add(String(at.id));
        const hints = at.display_hints as { title_field?: string } | undefined;
        if (hints?.title_field !== undefined) return hints.title_field;
      }
      return "title";
    };
    const titleOf = (item: Record<string, unknown>): unknown =>
      (item.properties as Record<string, unknown>)[
        titleFieldOf(String(item.type))
      ];
    const held = Object.values(items)
      .flat()
      .map((row) => wireItem(row.item))
      .filter(
        (item) =>
          !isHiddenType(String(item.type)) &&
          (item.state === "active" || item.state === "archived"),
      );
    return answers.titles(
      asked.map((name) => {
        const key = foldedName(name);
        const found =
          key === ""
            ? []
            : held
                .filter((item) => {
                  const title = titleOf(item);
                  return typeof title === "string" && foldedName(title) === key;
                })
                .sort((one, other) =>
                  String(one.id).localeCompare(String(other.id)),
                );
        return {
          name,
          items: found.slice(0, TITLES_PER_NAME).map((item) => {
            const properties = item.properties as Record<string, unknown>;
            return {
              id: String(item.id),
              type: String(item.type),
              title: String(titleOf(item)),
              has_blob: typeof properties.blob_ref === "string",
            };
          }),
          more: found.length > TITLES_PER_NAME,
        };
      }),
    );
  });
}

export function scriptStats(
  server: ScriptedServer,
  items: Record<string, Array<FilteredItem>> = {},
  heldUntil?: Promise<void>,
  reading?: FilterReading,
  edges: Record<string, WireEdgeOptions[]> = {},
): void {
  server.answer("GET", "/items/stats", (request) => {
    if (request.headers["x-marfa-reach"] !== undefined)
      return refusal(400, "validation_error", "not a conditional read");
    const tier = request.query.get("tier");
    const state = inStates(request.query.get("state") ?? "any");
    const filter = request.query.get("filter");
    const matches =
      filter === null ? null : (reading?.(filter) ?? scriptedFilter(filter));
    if (matches === undefined)
      return refusal(400, "validation_error", `no scripted filter: ${filter}`);
    const reached = beneathOf(request.query.get("beneath"), edges);
    const hidden = request.query.get("include") === "hidden";
    const byType = request.query.get("by") === "type";
    const counts: Record<string, number> = {};
    for (const held of Object.values(items)) {
      for (const row of held) {
        const type = String(wireItem(row.item).type);
        if (isHiddenType(type) && !hidden) continue;
        if (
          tier !== null &&
          tier !== "all" &&
          (row.item.tier ?? "library") !== tier
        )
          continue;
        const rowState = row.item.state ?? "active";
        if (!state(rowState)) continue;
        if (matches !== null && !matches(row)) continue;
        if (reached !== null && !reached.has(String(wireItem(row.item).id)))
          continue;
        const key = byType ? type : rowState;
        counts[key] = (counts[key] ?? 0) + 1;
      }
    }
    const answer: Answer = { kind: "json", status: 200, body: counts };
    return heldUntil === undefined
      ? answer
      : { kind: "gated", until: heldUntil, then: answer };
  });
}

export function scriptKey(server: ScriptedServer, ...key: Responder[]): void {
  server.copyAnswer(
    "GET",
    "/keys/current",
    ...(key.length > 0
      ? key
      : [answers.currentKey("fixture-key", { "*": "write" })]),
  );
}

/** A write refuses on a store that has never pulled a slice, so a fixture asserting something about a write would otherwise be asserting the hydration refusal. */
export async function hydratedHarness(
  label: string,
  options: {
    head?: string;
    items?: Record<string, Array<{ item: WireItemOptions; tags?: string[] }>>;
    types?: string[];
    registered?: ReadonlyArray<Record<string, unknown>>;
    catalog?: Responder;
  } = {},
): Promise<Harness> {
  const harness = await startHarness(label);
  scriptHydration(harness.server, {
    head: options.head ?? "1",
    items: options.items,
    ...(options.catalog !== undefined
      ? { catalog: options.catalog }
      : options.registered === undefined
        ? {}
        : { catalog: () => typeCatalog(options.registered) }),
  });
  const hydrated = await harness.device.hydrate(
    options.types ?? ["core.note"],
    "library",
  );
  if (!hydrated.ok) {
    await harness.stop();
    throw new Error(
      `the fixture could not hydrate the device it is about to write to: ${JSON.stringify(hydrated.refusal)}`,
    );
  }
  return harness;
}

/** An unscripted door answers 501, and a device reads that as one more refusal, so the harness collects the unmatched requests and reports them. */
export interface ScriptedWrites {
  create?: Responder[];
  /** Where creates are scripted and this is not, no item holds any key. */
  lookup?: Responder[];
  update?: Responder[];
  read?: Responder[];
  /** `GET /items/{id}/versions`, which a device reads with no reach proof. */
  history?: Responder[];
  tags?: Responder[];
  extensions?: Responder[];
  edges?: Responder[];
}

export function scriptWrites(
  server: ScriptedServer,
  options: ScriptedWrites = {},
): void {
  if (options.create !== undefined)
    server.answer("POST", "/items", ...options.create);
  if (options.create !== undefined || options.lookup !== undefined)
    server.answer(
      "POST",
      "/items/lookup",
      ...(options.lookup ?? [answers.lookup([])]),
    );
  if (options.update !== undefined)
    server.answer("PATCH", /^\/items\/[^/]+$/, ...options.update);
  // A receipt cannot establish present read access (`device/read-back-keeps-verdict`), so reconciliation after an accepted or refused write needs a certified read.
  if (options.read !== undefined)
    server.copyAnswer("GET", /^\/items\/[^/]+$/, ...options.read);
  if (options.history !== undefined)
    server.answer("GET", /^\/items\/[^/]+\/versions$/, ...options.history);
  if (options.tags !== undefined) {
    server.answer("POST", /^\/items\/[^/]+\/tags$/, ...options.tags);
    server.answer("DELETE", /^\/items\/[^/]+\/tags\/[^/]+$/, ...options.tags);
    server.answer("PUT", /^\/items\/[^/]+\/tags$/, ...options.tags);
  }
  if (options.extensions !== undefined) {
    const door = /^\/items\/[^/]+\/extensions\/[^/]+$/;
    server.answer("PUT", door, ...options.extensions);
    server.answer("DELETE", door, ...options.extensions);
  }
  if (options.edges !== undefined) {
    server.answer("POST", "/edges", ...options.edges);
    server.answer("PATCH", /^\/edges\/[^/]+$/, ...options.edges);
    server.answer("DELETE", /^\/edges\/[^/]+$/, ...options.edges);
  }
}

/** The directory is real and temporary: a folder's rules are about paths, inodes and birth times, which only a filesystem can assert. */
export interface FolderHarness {
  server: ScriptedServer;
  folder: CliFolder;
  dir: string;
  settings: FolderItem;
  items: Record<string, Array<{ item: WireItemOptions; tags?: string[] }>>;
  registry: string;
  added: AddedFolder;
  stop: () => Promise<void>;
}

export interface FolderItem {
  id: string;
  version: number;
  settings: FolderSettings;
}

export function folderItem(row: FolderItem): Record<string, unknown> {
  return wireItem({
    id: row.id,
    type: "system.folder",
    version: row.version,
    properties: { title: "folder", ...row.settings },
  });
}

/** Scripted before any fixture's own read door, so the first-matching route is this one. */
export function scriptFolderItem(
  server: ScriptedServer,
  settings: FolderSettings,
): FolderItem {
  const row: FolderItem = { id: uuidv7(), version: 1, settings };
  server.copyAnswer("GET", `/items/${row.id}`, () =>
    answers.updated(folderItem(row)),
  );
  return row;
}

export async function folderHarness(
  label: string,
  options: {
    settings?: FolderSettings;
    edges?: Record<string, WireEdgeOptions[]>;
    sharing?: { server: ScriptedServer; key: string };
    folder?: FolderItem;
    head?: string;
    statusReport?: Responder[];
    items?: Record<string, Array<{ item: WireItemOptions; tags?: string[] }>>;
    key?: Responder[];
    hydrate?: boolean;
    confirm?: boolean;
    files?: Record<string, string>;
    registry?: string;
    home?: string;
    catalog?: Responder;
    edgeTypes?: Responder;
    lookup?: (text: string) => Answer | undefined;
    /** Scripted here rather than by the fixture, because a door with one answer left repeats it: an answer appended after the hydration queues behind the head read still answering, which looks like the device ignoring the events. */
    events?: Responder[];
    /** Writes to, or ends, the follow's held stream. */
    stream?: StreamFeed;
    pageSize?: number;
    beforeAdd?: (server: ScriptedServer) => void;
    drop?: (offset: number) => boolean;
    statsHeldUntil?: Promise<void>;
    pagesHeldUntil?: Promise<void>;
    firstPageDropped?: boolean;
    reading?: FilterReading;
  } = {},
): Promise<FolderHarness> {
  const server = options.sharing?.server ?? (await ScriptedServer.start());
  const root = tempFolder(`marfa-folder-${label}-`);
  const dir = join(root, "notes");
  const registry = options.registry ?? join(root, "registry", "folders.json");
  const folder = new CliFolder(dir, {
    binary: requireBinary(),
    url: server.url,
    key: options.sharing?.key ?? KEY,
    registry,
    home: options.home,
  });
  const settings =
    options.folder ??
    scriptFolderItem(
      server,
      options.settings ?? { query: { types: ["core.note"] } },
    );
  const stop = async (): Promise<void> => {
    const unscripted = [...server.unmatchedRequests];
    // A shared server is its owner's to stop.
    if (options.sharing === undefined) await server.stop();
    if (unscripted.length > 0) {
      throw new Error(
        `the folder went to a door no answer was scripted for, and read the 501 as a refusal: ${unscripted.join(", ")}`,
      );
    }
  };
  // Before the add, which reads the catalog; a shared server's doors are its owner's.
  if (options.sharing === undefined) {
    scriptHydration(server, {
      head: options.head ?? "1",
      // Held open as a server holds a follow's stream: a watch sends only while the stream that passed its checks stays open.
      replay: () => ({
        ...copyLiveReplay(options.head ?? "1", []),
        feed: options.stream,
      }),
      statusReport: options.statusReport,
      items: options.items,
      edges: options.edges ?? {},
      catalog: options.catalog,
      edgeTypes: options.edgeTypes,
      lookup: options.lookup,
      key: options.key,
      pageSize: options.pageSize,
      drop: options.drop,
      statsHeldUntil: options.statsHeldUntil,
      pagesHeldUntil: options.pagesHeldUntil,
      firstPageDropped: options.firstPageDropped,
      reading: options.reading,
    });
  }
  for (const [name, text] of Object.entries(options.files ?? {})) {
    mkdirSync(dirname(join(dir, name)), { recursive: true });
    writeFileSync(join(dir, name), text);
  }
  options.beforeAdd?.(server);
  const added = await folder.add(settings.id, { confirm: options.confirm });
  if (!added.ok) {
    await stop();
    throw new Error(
      `the fixture could not make a folder: ${JSON.stringify(added.refusal)}`,
    );
  }
  if (options.events !== undefined) {
    server.copyAnswer("GET", "/events", ...options.events);
  }
  if (options.hydrate !== false) {
    const hydrated = await folder.hydrate();
    if (!hydrated.ok) {
      await stop();
      throw new Error(
        `the fixture could not hydrate the folder: ${JSON.stringify(hydrated.refusal)}`,
      );
    }
  }
  return {
    server,
    folder,
    dir,
    settings,
    items: options.items ?? {},
    registry,
    added: added.value,
    stop,
  };
}

export function hashOf(bytes: Buffer): string {
  return `sha256:${createHash("sha256").update(bytes).digest("hex")}`;
}

const scriptedBlobs = new WeakMap<ScriptedServer, Set<string>>();

/** `refused` is asked at each request for the link; where it answers, no link is given. */
export function scriptBlob(
  server: ScriptedServer,
  bytes: Buffer,
  served: Buffer = bytes,
  refused: () => Answer | undefined = () => undefined,
): string {
  const hash = hashOf(bytes);
  const hex = hash.slice("sha256:".length);
  let known = scriptedBlobs.get(server);
  if (known === undefined) {
    known = new Set();
    scriptedBlobs.set(server, known);
  }
  known.add(hash);
  server.copyAnswer(
    "GET",
    `/blobs/${hash}/url`,
    () => refused() ?? writeAnswers.link(`${server.url}/links/${hex}`),
  );
  server.copyAnswer("GET", `/links/${hex}`, {
    kind: "bytes",
    status: 200,
    body: served,
  });
  return hash;
}

export function fileOf(name: string, contents: string | Buffer): string {
  const path = join(tempFolder("marfa-file-"), name);
  writeFileSync(path, contents);
  return path;
}

export function acceptUploads(server: ScriptedServer): void {
  server.answer("POST", "/blobs", (request) => {
    const hash = hashOf(request.raw);
    if (!scriptedBlobs.get(server)?.has(hash)) scriptBlob(server, request.raw);
    return writeAnswers.uploaded(
      hash,
      request.headers["content-type"] ?? "",
      request.raw.length,
    );
  });
}

/** Overwrites the page of a device's store that holds `table`'s rows, as a failing disk or a copy taken while it was written leaves it. */
export function damageTable(store: string, table: string): void {
  const db = new DatabaseSync(store, { readOnly: true });
  let size: number;
  let root: number;
  try {
    size = (db.prepare("PRAGMA page_size").get() as { page_size: number })
      .page_size;
    root = (
      db
        .prepare(
          "SELECT rootpage FROM sqlite_master WHERE type = 'table' AND name = ?",
        )
        .get(table) as { rootpage: number }
    ).rootpage;
  } finally {
    db.close();
  }
  const file = openSync(store, "r+");
  try {
    writeSync(file, Buffer.alloc(size, 0xa5), 0, size, (root - 1) * size);
  } finally {
    closeSync(file);
  }
}
