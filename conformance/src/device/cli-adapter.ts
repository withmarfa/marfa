import { execFile, spawn } from "node:child_process";
import { dirname, join } from "node:path";
import { promisify } from "node:util";
import { keychainEnv } from "../utils/keychain.js";
import {
  type Attached,
  type BodyLinks,
  type CatchUpReport,
  type Change,
  type DeviceUnderTest,
  type Draft,
  type DrainReport,
  type Edge,
  type EdgeDraft,
  type EdgeType,
  type Edit,
  type FolderItem,
  type FollowReport,
  type Found,
  type HeldTables,
  type HydrateReport,
  type Item,
  type ItemType,
  type LinkCandidates,
  type LinkParts,
  type ListFilters,
  type Listing,
  type PinReport,
  type Outcome,
  type QueuedWrite,
  type Refusal,
  type SearchFilters,
  type ServerAnswer,
  type SearchHit,
  type SliceTier,
  type TableFill,
  type TableHold,
  type FileCache,
  type KeptFetch,
  type SetAsideReport,
  type Status,
  type UnsentWrite,
  type Tier,
} from "./protocol.js";
import { stopChildAtCleanup, tempFolder } from "../utils/temp-folder.js";

const run = promisify(execFile);

export interface CopyChanges {
  cursor: string;
  everything: boolean;
  items: string[];
  removed_items: string[];
  edges: string[];
  removed_edges: string[];
  tables: Array<{ item: string; table: string }>;
}

function rows<T, R>(outcome: Outcome<T>, of: (answer: T) => R): Outcome<R> {
  return outcome.ok ? { ok: true, value: of(outcome.value) } : outcome;
}

function classify(stderr: string, exitCode: number | null): Refusal {
  const raw = stderr.trim();
  const last = refusalLine(raw);
  if (exitCode === 2 && !last.startsWith("{")) {
    return { code: "usage", local: null, server: null, raw };
  }
  type Envelope = {
    error?: {
      code?: unknown;
      local?: { code?: unknown } | null;
      server?: { status?: unknown; code?: unknown; details?: unknown } | null;
    };
  };
  let envelope: Envelope;
  try {
    envelope = JSON.parse(last) as Envelope;
  } catch {
    return { code: "unclassified", local: null, server: null, raw };
  }
  const code = envelope.error?.code;
  const local = envelope.error?.local?.code;
  const answered = envelope.error?.server;
  const server: ServerAnswer | null =
    answered && typeof answered.status === "number"
      ? {
          status: answered.status,
          code: typeof answered.code === "string" ? answered.code : null,
          details: answered.details ?? null,
        }
      : null;
  return typeof code === "string"
    ? { code, local: typeof local === "string" ? local : null, server, raw }
    : { code: "unclassified", local: null, server: null, raw };
}

export function refusalLine(stderr: string): string {
  return stderr.trim().split("\n").at(-1) ?? "";
}

export function withoutWriteLine(stderr: string): string {
  return stderr
    .split("\n")
    .filter((line) => !line.startsWith("marfa: writing to "))
    .join("\n")
    .trim();
}

const STOP_NOTICE = "marfa-test: stop raised";
const STOP_NOTICE_WAIT_MS = 10_000;

export interface HeldCommand {
  readonly stderr: string;
  readonly stdout: string;
  running: () => boolean;
  pid: () => number;
  exitCode: () => number | null;
  exited: () => Promise<void>;
  interrupt: () => void;
  /**
   * Ctrl-C only asks for a stop, which the command sets a moment later: wait for this before releasing a held answer after `interrupt`.
   * Rejects if the command ends first, as a binary that is not a debug build does.
   */
  // Ctrl-C only asks: a thread in the command sets its stop a moment later, so a fixture that releases a held answer straight after `interrupt` can win the race and waits here.
  stopRaised: () => Promise<void>;
  closeStdout: () => void;
  stop: () => Promise<void>;
}

export interface CliDeviceOptions {
  binary: string;
  store: string;
  url?: string;
  key?: string;
  reader?: boolean;
  registry?: string;
  home?: string;
  keychain?: string;
  timeZone?: string;
}

export function newStore(label: string): string {
  return join(tempFolder(`marfa-device-${label}-`), "core.sqlite");
}

function repeated(
  flag: string,
  value: string | string[] | undefined,
): string[] {
  if (value === undefined) return [];
  return (Array.isArray(value) ? value : [value]).flatMap((entry) => [
    flag,
    entry,
  ]);
}

export class CliDevice implements DeviceUnderTest {
  constructor(private readonly options: CliDeviceOptions) {}

  get store(): string {
    return this.options.store;
  }

  reopen(
    overrides: {
      url?: string;
      key?: string;
      reader?: boolean;
      store?: string;
    } = {},
  ): CliDevice {
    return new CliDevice({ ...this.options, ...overrides });
  }

  async follow(
    seconds: number,
  ): Promise<Outcome<{ changes: Change[]; report: FollowReport }>> {
    const lines = await this.lines([
      "follow",
      "--for-seconds",
      String(seconds),
      ...this.server(),
    ]);
    if (!lines.ok) return lines;
    const report = lines.value.at(-1) as FollowReport | undefined;
    if (report === undefined) {
      throw new Error("the follow printed nothing, not even its report");
    }
    return {
      ok: true,
      value: { changes: lines.value.slice(0, -1) as Change[], report },
    };
  }

  holdFollow(seconds?: number): HeldCommand {
    return this.hold(
      seconds === undefined
        ? ["follow"]
        : ["follow", "--for-seconds", String(seconds)],
    );
  }

  async hydrate(
    types: string[],
    tier: SliceTier,
    options: { edgeTypes?: string[]; inPlaceOnly?: boolean } = {},
  ): Promise<Outcome<HydrateReport>> {
    return this.json<HydrateReport>([
      "hydrate",
      ...this.server(),
      // An empty list reaches the device as one empty type, which it refuses.
      ...(types.length === 0
        ? ["--type", ""]
        : types.flatMap((type) => ["--type", type])),
      "--tier",
      tier,
      ...(options.edgeTypes ?? []).flatMap((type) => ["--edge-type", type]),
      ...(options.inPlaceOnly === true ? ["--in-place-only"] : []),
    ]);
  }

  async refill(): Promise<Outcome<HydrateReport>> {
    return this.json<HydrateReport>(["refill", ...this.server()]);
  }

  async pin(id: string): Promise<Outcome<PinReport>> {
    return this.json<PinReport>(["pin", ...this.server(), id]);
  }

  async unpin(id: string): Promise<Outcome<PinReport>> {
    return this.json<PinReport>(["unpin", id]);
  }

  async holdTable(type: string, table: string): Promise<Outcome<TableHold>> {
    return this.json<TableHold>([
      "tables",
      "hold",
      type,
      table,
      ...this.server(),
    ]);
  }

  async letGoTable(
    type: string,
    table: string,
  ): Promise<Outcome<{ was_held: boolean }>> {
    return this.json<{ was_held: boolean }>(["tables", "forget", type, table]);
  }

  async heldTables(): Promise<Outcome<HeldTables>> {
    return rows(
      await this.json<{
        data: HeldTables["tables"];
        choices: HeldTables["choices"];
      }>(["tables", "held"]),
      (answer) => ({ choices: answer.choices, tables: answer.data }),
    );
  }

  async fillTables(): Promise<Outcome<TableFill | null>> {
    return this.json<TableFill | null>(["tables", "fill", ...this.server()]);
  }

  async writeRows(
    item: string,
    table: string,
    operations: Record<string, unknown>[],
  ): Promise<Outcome<QueuedWrite>> {
    return this.json<QueuedWrite>([
      "rows",
      "write",
      item,
      table,
      "--body",
      JSON.stringify({ operations }),
    ]);
  }

  async writeRowsText(
    item: string,
    table: string,
    operations: string,
  ): Promise<Outcome<QueuedWrite>> {
    return this.json<QueuedWrite>([
      "rows",
      "write",
      item,
      table,
      "--body",
      `{"operations":${operations}}`,
    ]);
  }

  async undoRows(
    item: string,
    table: string,
    batch: string,
  ): Promise<Outcome<QueuedWrite>> {
    return this.json<QueuedWrite>(["rows", "undo", item, table, batch]);
  }

  async counts(
    ids: string[],
    counted: { backref: string } | { edge: string } | { table: string },
    { fromServer = false }: { fromServer?: boolean } = {},
  ): Promise<Outcome<{ counts: DeviceCount[] }>> {
    const [flag, name] = Object.entries(counted)[0] as [string, string];
    return this.json<{ counts: DeviceCount[] }>([
      "items",
      "counts",
      ...ids,
      `--${flag}`,
      name,
      ...(fromServer ? ["--from-server"] : []),
      ...this.server(),
    ]);
  }

  async tableRead<T>(args: string[]): Promise<Outcome<T & { held: boolean }>> {
    return this.json<T & { held: boolean }>([
      "rows",
      ...args,
      ...this.server(),
    ]);
  }

  async catchUp(): Promise<Outcome<CatchUpReport>> {
    return this.json<CatchUpReport>(["catch-up", ...this.server()]);
  }

  async list(filters: ListFilters = {}): Promise<Outcome<Item[]>> {
    return rows(await this.listAnswer(filters), (answer) => answer.items);
  }

  async listAnswer(filters: ListFilters = {}): Promise<Outcome<Listing>> {
    const args = ["items", "list"];
    args.push(...repeated("--type", filters.type));
    args.push(...repeated("--state", filters.state));
    if (filters.allStates === true) args.push("--state", "any");
    if (filters.occurredAfter !== undefined)
      args.push("--occurred-after", filters.occurredAfter);
    if (filters.occurredBefore !== undefined)
      args.push("--occurred-before", filters.occurredBefore);
    if (filters.tier !== undefined) args.push("--tier", filters.tier);
    if (filters.source !== undefined) args.push("--source", filters.source);
    if (filters.updatedAfter !== undefined)
      args.push("--updated-after", filters.updatedAfter);
    if (filters.updatedBefore !== undefined)
      args.push("--updated-before", filters.updatedBefore);
    if (filters.sort !== undefined)
      args.push(
        "--sort",
        filters.sort.startsWith("properties.")
          ? filters.sort
          : filters.sort.replaceAll("_", "-"),
      );
    if (filters.direction !== undefined)
      args.push("--direction", filters.direction);
    for (const tag of filters.tags ?? []) args.push("--tag", tag);
    if (filters.limit !== undefined)
      args.push("--limit", String(filters.limit));
    if (filters.filter !== undefined) args.push("--filter", filters.filter);
    if (filters.beneath !== undefined) args.push("--beneath", filters.beneath);
    return this.listing(args);
  }

  private async listing(args: string[]): Promise<Outcome<Listing>> {
    return rows(
      await this.json<{ data: Item[]; completeness: Listing["completeness"] }>(
        args,
      ),
      (answer) => ({ items: answer.data, completeness: answer.completeness }),
    );
  }

  async get(id: string): Promise<Outcome<Item>> {
    return this.json<Item>(["items", "get", id]);
  }

  async getText(id: string): Promise<Outcome<string>> {
    return this.invokeText([...this.prefix(), "items", "get", id]);
  }

  async folder(id: string): Promise<Outcome<FolderItem>> {
    return this.json<FolderItem>(["folders", "get", id]);
  }

  async createFolder(
    settings: Record<string, unknown>,
  ): Promise<Outcome<FolderItem>> {
    return this.json<FolderItem>([
      "folders",
      "create",
      ...this.server(),
      "--body",
      JSON.stringify(settings),
    ]);
  }

  async changeFolder(
    id: string,
    changes: Record<string, unknown>,
    version: number,
  ): Promise<Outcome<FolderItem>> {
    return this.json<FolderItem>([
      "folders",
      "update",
      ...this.server(),
      id,
      "--version",
      String(version),
      "--body",
      JSON.stringify(changes),
    ]);
  }

  async revokeFolder(id: string): Promise<Outcome<FolderItem>> {
    return this.json<FolderItem>(["folders", "revoke", ...this.server(), id]);
  }

  async thumbnail(
    id: string,
    out: string,
  ): Promise<
    Outcome<{
      id: string;
      thumbnail: {
        mime_type: string;
        size_bytes: number;
        path: string | null;
      } | null;
    }>
  > {
    return this.json(["items", "thumbnail", id, "--out", out]);
  }

  async search(
    query: string,
    filters: SearchFilters = {},
    limit?: number,
  ): Promise<Outcome<SearchHit[]>> {
    return rows(
      await this.searchAnswer(query, filters, limit),
      (answer) => answer.hits,
    );
  }

  async searchAnswer(
    query: string,
    filters: SearchFilters = {},
    limit?: number,
  ): Promise<Outcome<Found>> {
    const args = ["search", query];
    args.push(...repeated("--state", filters.state));
    if (filters.allStates === true) args.push("--state", "any");
    args.push(...repeated("--type", filters.type));
    if (filters.tier !== undefined) args.push("--tier", filters.tier);
    if (filters.occurredAfter !== undefined)
      args.push("--occurred-after", filters.occurredAfter);
    if (filters.occurredBefore !== undefined)
      args.push("--occurred-before", filters.occurredBefore);
    if (filters.source !== undefined) args.push("--source", filters.source);
    if (filters.updatedAfter !== undefined)
      args.push("--updated-after", filters.updatedAfter);
    if (filters.updatedBefore !== undefined)
      args.push("--updated-before", filters.updatedBefore);
    for (const tag of filters.tags ?? []) args.push("--tag", tag);
    if (filters.filter !== undefined) args.push("--filter", filters.filter);
    if (filters.beneath !== undefined) args.push("--beneath", filters.beneath);
    if (limit !== undefined) args.push("--limit", String(limit));
    return rows(
      await this.json<{
        data: Found["hits"];
        completeness: Found["completeness"];
      }>(args),
      (answer) => ({ hits: answer.data, completeness: answer.completeness }),
    );
  }

  async queue(): Promise<Outcome<QueuedWrite[]>> {
    return this.data<QueuedWrite>(["queue"]);
  }

  async create(draft: Draft): Promise<Outcome<QueuedWrite>> {
    const args = [
      "items",
      "create",
      "--type",
      draft.type,
      "--properties",
      draft.propertiesText ?? JSON.stringify(draft.properties ?? {}),
    ];
    for (const tag of draft.tags ?? []) args.push("--tag", tag);
    if (draft.tier !== undefined) args.push("--tier", draft.tier);
    if (draft.state !== undefined) args.push("--state", draft.state);
    if (draft.captureLatitude !== undefined)
      args.push("--capture-latitude", String(draft.captureLatitude));
    if (draft.captureLongitude !== undefined)
      args.push("--capture-longitude", String(draft.captureLongitude));
    if (draft.edges !== undefined)
      args.push("--edges", JSON.stringify(draft.edges));
    if (draft.source !== undefined) args.push("--source", draft.source);
    if (draft.sourceId !== undefined) args.push("--source-id", draft.sourceId);
    if (draft.occurredAt !== undefined)
      args.push("--occurred-at", draft.occurredAt);
    if (draft.id !== undefined) args.push("--id", draft.id);
    if (draft.version !== undefined)
      args.push("--version", String(draft.version));
    return this.json<QueuedWrite>(args);
  }

  async update(id: string, edit: Edit): Promise<Outcome<QueuedWrite>> {
    const args = [
      "items",
      "update",
      id,
      "--properties",
      JSON.stringify(edit.properties),
    ];
    // Absent rather than sent empty, so a fixture asserting that an update with no version is refused drives the same command a caller would.
    if (edit.version !== undefined)
      args.push("--version", String(edit.version));
    if (edit.asRead === true) args.push("--as-read");
    if (edit.exact === true) args.push("--exact");
    if (edit.type !== undefined) args.push("--type", edit.type);
    if (edit.tier !== undefined) args.push("--tier", edit.tier);
    if (edit.replace === true) args.push("--replace");
    if (edit.occurredAt !== undefined)
      args.push("--occurred-at", edit.occurredAt);
    if (edit.clearOccurredAt === true) args.push("--clear-occurred-at");
    for (const name of edit.clear ?? []) args.push("--clear-property", name);
    return this.json<QueuedWrite>(args);
  }

  async drain(): Promise<Outcome<DrainReport>> {
    const result = await this.process([
      ...this.prefix(),
      "drain",
      ...this.server(),
    ]);
    if (withoutWriteLine(result.stderr) !== "" && result.code !== 0) {
      return { ok: false, refusal: classify(result.stderr, result.code) };
    }
    const report = JSON.parse(result.stdout) as DrainReport;
    if (
      !Array.isArray(report.verdicts) ||
      typeof report.answered !== "number" ||
      typeof report.undelivered !== "number" ||
      !("stopped" in report) ||
      !("unavailable" in report)
    ) {
      throw new Error("the drain did not print a complete report");
    }
    const expected =
      report.stopped !== null
        ? 5
        : report.unavailable !== null || report.undelivered > 0
          ? 3
          : 0;
    if (result.code !== expected || withoutWriteLine(result.stderr) !== "") {
      throw new Error(
        `the drain report requires exit ${String(expected)}, received ${String(result.code)}: ${result.stderr}`,
      );
    }
    return { ok: true, value: report };
  }

  async release(
    target: { id: string; reason?: string } | { reason: string },
  ): Promise<Outcome<number>> {
    const args = ["release"];
    if ("id" in target) args.push(target.id);
    if (target.reason !== undefined) args.push("--reason", target.reason);
    return this.json<number>(args);
  }

  async withdraw(id: string): Promise<Outcome<string[]>> {
    return this.json<string[]>(["withdraw", id, ...this.server()]);
  }

  async forget(ids?: string[]): Promise<Outcome<number>> {
    // The command clears every answered write when it is given no `--id`, so an empty list is not sent.
    if (ids?.length === 0) return { ok: true, value: 0 };
    return this.json<number>([
      "forget",
      ...(ids ?? []).flatMap((id) => ["--id", id]),
    ]);
  }

  async discard(id: string): Promise<Outcome<boolean>> {
    return this.json<boolean>(["discard", id]);
  }

  async status(): Promise<Outcome<Status>> {
    return this.json<Status>(["status"]);
  }

  async unsent(): Promise<Outcome<UnsentWrite[]>> {
    return this.data<UnsentWrite>(["unsent"]);
  }

  async check(): Promise<Outcome<{ path: string; whole: boolean }>> {
    return this.json<{ path: string; whole: boolean }>(["check"]);
  }

  async setAside(): Promise<Outcome<SetAsideReport>> {
    return this.json<SetAsideReport>(["set-aside"]);
  }

  async itemTypes(): Promise<Outcome<ItemType[]>> {
    return this.data<ItemType>(["types", "list"]);
  }

  async declareTypes(
    definitions: Array<Record<string, unknown>>,
  ): Promise<Outcome<{ declared: number }>> {
    return this.json<{ declared: number }>([
      "types",
      "declare",
      "--definitions",
      JSON.stringify(definitions),
    ]);
  }

  async declaredTypes(): Promise<Outcome<Array<{ id: string }>>> {
    return this.data<{ id: string }>(["types", "declared"]);
  }

  async itemType(id: string): Promise<Outcome<ItemType>> {
    return this.json<ItemType>(["types", "get", id]);
  }

  async edgeTypes(): Promise<Outcome<EdgeType[]>> {
    return this.data<EdgeType>(["edge-types", "list"]);
  }

  async edgeType(id: string): Promise<Outcome<EdgeType>> {
    return this.json<EdgeType>(["edge-types", "get", id]);
  }

  async servedItemTypes(): Promise<Outcome<ItemType[]>> {
    return this.data<ItemType>(["types", "served", ...this.server()]);
  }

  async servedEdgeTypes(): Promise<Outcome<EdgeType[]>> {
    return this.data<EdgeType>(["edge-types", "served", ...this.server()]);
  }

  async text(args: string[]): Promise<Outcome<string>> {
    return this.invokeText([
      "device",
      "--db",
      this.options.store,
      ...args,
      ...this.server(),
    ]);
  }

  async rootText(args: string[]): Promise<Outcome<string>> {
    return this.invokeText([...args, ...this.server()]);
  }

  async attempt(args: string[]): Promise<Outcome<unknown>> {
    return this.json<unknown>(args);
  }

  async root<T>(args: string[]): Promise<Outcome<T>> {
    return this.invoke<T>(["--json", ...args]);
  }

  async rootReport<T>(args: string[]): Promise<Outcome<T & { exit: number }>> {
    const result = await this.process(["--json", ...args, ...this.server()]);
    const text = result.stdout.trim();
    if (
      result.code === 0 ||
      ((result.code === 3 || result.code === 5) && text.startsWith("{"))
    ) {
      return {
        ok: true,
        value: { ...(JSON.parse(text) as T), exit: result.code },
      };
    }
    if (result.stderr.trim() === "") {
      throw new Error(
        `the device exited ${String(result.code)} saying nothing, so there is no refusal to read`,
      );
    }
    return { ok: false, refusal: classify(result.stderr, result.code) };
  }

  async rootReportText(
    args: string[],
  ): Promise<Outcome<{ text: string; exit: number }>> {
    const result = await this.process([...args, ...this.server()]);
    if (
      result.code === 0 ||
      ((result.code === 3 || result.code === 5) && result.stdout.trim() !== "")
    ) {
      return { ok: true, value: { text: result.stdout, exit: result.code } };
    }
    if (result.stderr.trim() === "") {
      throw new Error(
        `the device exited ${String(result.code)} saying nothing, so there is no refusal to read`,
      );
    }
    return { ok: false, refusal: classify(result.stderr, result.code) };
  }

  /** A store has one writer for as long as its process lives, so the one-writer rule is only observable with a command left running. The caller stops it, or later cases fail as the rule. */
  hold(
    args: string[],
    at: "device" | "root" | "text" = "device",
    env: NodeJS.ProcessEnv = {},
  ): HeldCommand {
    const faults = [
      env.MARFA_TEST_FAULT ?? this.env().MARFA_TEST_FAULT,
      "stop-notice",
    ]
      .filter((one) => one !== undefined && one !== "")
      .join(",");
    const child = spawn(
      this.options.binary,
      [
        ...(at === "device" ? this.prefix() : at === "root" ? ["--json"] : []),
        ...args,
        ...this.server(),
      ],
      {
        env: { ...this.env(), ...env, MARFA_TEST_FAULT: faults },
        stdio: ["ignore", "pipe", "pipe"],
      },
    );
    stopChildAtCleanup(child);
    let stderr = "";
    let stdout = "";
    let raised = false;
    let notice: () => void = () => {};
    let noNotice: (reason: Error) => void = () => {};
    const stopRaised = new Promise<void>((resolve, reject) => {
      notice = resolve;
      noNotice = reject;
    });
    // Nothing waits on it unless a fixture asks, so a rejection nobody reads must not fail the run.
    stopRaised.catch(() => {});
    let partial = "";
    child.stderr.on("data", (chunk: Buffer) => {
      const lines = (partial + chunk.toString()).split("\n");
      partial = lines.pop() ?? "";
      for (const line of lines) {
        if (line === STOP_NOTICE) {
          raised = true;
          notice();
        } else {
          stderr += line + "\n";
        }
      }
    });
    child.stdout.on("data", (chunk: Buffer) => {
      stdout += chunk.toString();
    });
    const exited = new Promise<void>((resolve) => {
      child.once("close", () => {
        if (!raised)
          noNotice(
            new Error(
              "the command ended without saying it had raised its stop; a binary that is not a debug build never does",
            ),
          );
        resolve();
      });
    });
    return {
      get stderr() {
        return stderr + partial;
      },
      get stdout() {
        return stdout;
      },
      running: () => child.exitCode === null && !child.killed,
      pid: () => {
        if (child.pid === undefined)
          throw new Error("the command never started");
        return child.pid;
      },
      exitCode: () => child.exitCode,
      exited: () => exited,
      interrupt: () => {
        child.kill("SIGINT");
      },
      stopRaised: () => {
        let timer: NodeJS.Timeout | undefined;
        const late = new Promise<never>((_, reject) => {
          timer = setTimeout(
            () =>
              reject(
                new Error(
                  `the command did not say it had raised its stop within ${STOP_NOTICE_WAIT_MS} ms`,
                ),
              ),
            STOP_NOTICE_WAIT_MS,
          );
        });
        return Promise.race([stopRaised, late]).finally(() =>
          clearTimeout(timer),
        );
      },
      closeStdout: () => {
        child.stdout.destroy();
      },
      stop: async () => {
        if (child.exitCode === null) child.kill("SIGKILL");
        await exited;
      },
    };
  }

  async deleteItem(id: string): Promise<Outcome<QueuedWrite>> {
    return this.json<QueuedWrite>(["items", "trash", id]);
  }

  async trashNamedItem(id: string): Promise<Outcome<QueuedWrite>> {
    return this.json<QueuedWrite>(["items", "trash-named", id]);
  }

  async purgeItem(
    id: string,
    version?: number,
  ): Promise<Outcome<{ id: string; purged: boolean }>> {
    return this.json<{ id: string; purged: boolean }>([
      "items",
      "purge",
      ...this.server(),
      ...(version === undefined ? [] : ["--version", String(version)]),
      id,
    ]);
  }

  async bin(
    options: { type?: string; cursor?: string; limit?: number } = {},
  ): Promise<Outcome<{ data: Item[]; next_cursor: string | null }>> {
    return this.json<{ data: Item[]; next_cursor: string | null }>([
      "items",
      "bin",
      ...this.server(),
      ...(options.type === undefined ? [] : ["--type", options.type]),
      ...(options.cursor === undefined ? [] : ["--cursor", options.cursor]),
      ...(options.limit === undefined
        ? []
        : ["--limit", String(options.limit)]),
    ]);
  }

  async restoreItem(id: string): Promise<Outcome<QueuedWrite>> {
    return this.json<QueuedWrite>(["items", "restore", id]);
  }

  async transitionItem(
    id: string,
    state: string,
    from?: string,
  ): Promise<Outcome<QueuedWrite>> {
    return this.json<QueuedWrite>([
      "items",
      "transition",
      id,
      "--state",
      state,
      ...(from === undefined ? [] : ["--from", from]),
    ]);
  }

  async createEdge(edge: EdgeDraft): Promise<Outcome<QueuedWrite>> {
    return this.json<QueuedWrite>(edgeDraftArgs("create", edge));
  }

  async checkEdge(edge: EdgeDraft): Promise<Outcome<{ refused: false }>> {
    return this.json<{ refused: false }>(edgeDraftArgs("check", edge));
  }

  async checkEdgeMove(
    id: string,
    to: { from_id: string } | { to_id: string },
  ): Promise<Outcome<{ refused: false }>> {
    const [flag, end] =
      "from_id" in to ? ["--from-id", to.from_id] : ["--to-id", to.to_id];
    return this.json<{ refused: false }>([
      "edges",
      "check-move",
      id,
      flag,
      end,
    ]);
  }

  async updateEdge(
    id: string,
    edit: {
      properties: Record<string, unknown>;
      propertiesText?: string;
      version?: number;
      from_id?: string;
      to_id?: string;
    },
  ): Promise<Outcome<QueuedWrite | null>> {
    const args = [
      "edges",
      "update",
      id,
      "--properties",
      edit.propertiesText ?? JSON.stringify(edit.properties),
    ];
    if (edit.version !== undefined)
      args.push("--version", String(edit.version));
    if (edit.from_id !== undefined) args.push("--from-id", edit.from_id);
    if (edit.to_id !== undefined) args.push("--to-id", edit.to_id);
    return this.json<QueuedWrite | null>(args);
  }

  async deleteEdge(id: string): Promise<Outcome<QueuedWrite>> {
    return this.json<QueuedWrite>(["edges", "delete", id]);
  }

  async edgesFrom(item: string): Promise<Outcome<Edge[]>> {
    return this.data<Edge>(["edges", "list", item]);
  }

  async edgesTo(item: string): Promise<Outcome<Edge[]>> {
    return this.data<Edge>(["edges", "to", item]);
  }

  async addTag(item: string, tag: string): Promise<Outcome<QueuedWrite>> {
    return this.json<QueuedWrite>(["tags", "add", item, tag]);
  }

  async removeTag(item: string, tag: string): Promise<Outcome<QueuedWrite>> {
    return this.json<QueuedWrite>(["tags", "remove", item, tag]);
  }

  async replaceTags(
    item: string,
    tags: string[],
  ): Promise<Outcome<QueuedWrite>> {
    return this.json<QueuedWrite>(["tags", "replace", item, ...tags]);
  }

  async writeExtension(
    item: string,
    namespace: string,
    body: Record<string, unknown>,
    readRevision?: string,
  ): Promise<Outcome<QueuedWrite>> {
    return this.writeExtensionText(
      item,
      namespace,
      JSON.stringify(body),
      readRevision,
    );
  }

  async writeExtensionText(
    item: string,
    namespace: string,
    text: string,
    readRevision?: string,
  ): Promise<Outcome<QueuedWrite>> {
    return this.json<QueuedWrite>([
      "extensions",
      "write",
      item,
      namespace,
      "--body",
      text,
      ...readRevisionArgs(readRevision),
    ]);
  }

  async deleteExtension(
    item: string,
    namespace: string,
    readRevision?: string,
  ): Promise<Outcome<QueuedWrite>> {
    return this.json<QueuedWrite>([
      "extensions",
      "delete",
      item,
      namespace,
      ...readRevisionArgs(readRevision),
    ]);
  }

  async putBlob(
    path: string,
    mimeType?: string,
  ): Promise<Outcome<QueuedWrite>> {
    const args = ["blobs", "put", path];
    if (mimeType !== undefined) args.push("--mime-type", mimeType);
    return this.json<QueuedWrite>(args);
  }

  async blob(hash: string): Promise<Outcome<{ hash: string; path: string }>> {
    return this.json<{ hash: string; path: string }>([
      "blobs",
      "get",
      hash,
      ...this.server(),
    ]);
  }

  async fileBudget(
    value?: string,
    options: { trim?: boolean } = {},
  ): Promise<Outcome<{ file_cache: FileCache; trimmed_bytes: number | null }>> {
    const args = ["blobs", "budget"];
    if (value !== undefined) args.push(value);
    if (options.trim === true) args.push("--trim");
    return this.json<{ file_cache: FileCache; trimmed_bytes: number | null }>(
      args,
    );
  }

  async fetchKept(): Promise<Outcome<KeptFetch>> {
    return this.json<KeptFetch>(["blobs", "fetch-kept", ...this.server()]);
  }

  async attach(
    item: string,
    path: string,
    options: {
      mimeType?: string;
      title?: string;
      type?: string;
      tier?: Tier;
    } = {},
  ): Promise<Outcome<Attached>> {
    const args = ["items", "attach", item, path];
    if (options.tier !== undefined) args.push("--tier", options.tier);
    if (options.mimeType !== undefined)
      args.push("--mime-type", options.mimeType);
    if (options.title !== undefined) args.push("--title", options.title);
    if (options.type !== undefined) args.push("--type", options.type);
    return this.json<Attached>(args);
  }

  async bodyLinks(id: string): Promise<Outcome<BodyLinks>> {
    return this.json<BodyLinks>(["items", "links", id]);
  }

  async linkParts(text: string): Promise<Outcome<LinkParts[]>> {
    return this.data<LinkParts>(["items", "link-parts", "--", text]);
  }

  async linkCandidates(
    targets: string[],
    item?: string,
  ): Promise<Outcome<LinkCandidates[]>> {
    return this.data<LinkCandidates>([
      "items",
      "link-candidates",
      ...(item === undefined ? [] : ["--item", item]),
      "--",
      ...targets,
    ]);
  }

  async bulkLinks(ids: string[]): Promise<Outcome<Record<string, BodyLinks>>> {
    return this.json<Record<string, BodyLinks>>([
      "items",
      "bulk-links",
      "--",
      ...ids,
    ]);
  }

  async bulkGet(
    ids: string[],
    options: { includeBin?: boolean } = {},
  ): Promise<Outcome<Listing>> {
    return this.listing([
      "items",
      "bulk-get",
      ...(options.includeBin === true ? ["--include-bin"] : []),
      "--",
      ...ids,
    ]);
  }

  async edge(id: string): Promise<Outcome<Edge>> {
    return this.json<Edge>(["edges", "get", id]);
  }

  async bulkGetEdges(ids: string[]): Promise<Outcome<Edge[]>> {
    return this.data<Edge>(["edges", "bulk-get", "--", ...ids]);
  }

  async changed(
    options: { since?: string; most?: number } = {},
  ): Promise<Outcome<CopyChanges>> {
    return this.json<CopyChanges>([
      "changed",
      ...(options.since === undefined ? [] : ["--since", options.since]),
      ...(options.most === undefined ? [] : ["--most", String(options.most)]),
    ]);
  }

  async embedText(
    host: string,
    file: string,
  ): Promise<Outcome<{ embed: string }>> {
    return this.json<{ embed: string }>(["items", "embed", host, file]);
  }

  async addFile(
    path: string,
    options: {
      mimeType?: string;
      title?: string;
      type?: string;
      tier?: Tier;
      tags?: string[];
    } = {},
  ): Promise<Outcome<QueuedWrite[]>> {
    const args = ["items", "add", path];
    if (options.tier !== undefined) args.push("--tier", options.tier);
    if (options.mimeType !== undefined)
      args.push("--mime-type", options.mimeType);
    if (options.title !== undefined) args.push("--title", options.title);
    if (options.type !== undefined) args.push("--type", options.type);
    for (const tag of options.tags ?? []) args.push("--tag", tag);
    return this.json<QueuedWrite[]>(args);
  }

  private server(): string[] {
    const args: string[] = [];
    if (this.options.url !== undefined) args.push("--url", this.options.url);
    if (this.options.key !== undefined) args.push("--key", this.options.key);
    return args;
  }

  private prefix(): string[] {
    return [
      "--json",
      "device",
      "--db",
      this.options.store,
      ...(this.options.reader === true ? ["--reader"] : []),
    ];
  }

  private env(): NodeJS.ProcessEnv {
    const env: NodeJS.ProcessEnv = { ...process.env, ...keychainEnv() };
    if (this.options.keychain !== undefined)
      env.MARFA_KEYCHAIN = this.options.keychain;
    if (this.options.timeZone !== undefined) env.TZ = this.options.timeZone;
    if (this.options.home !== undefined) {
      env.HOME = this.options.home;
      delete env.MARFA_FOLDER_REGISTRY;
      delete env.XDG_DATA_HOME;
    } else if (this.options.registry !== undefined) {
      env.MARFA_FOLDER_REGISTRY = this.options.registry;
    }
    return env;
  }

  private async lines(args: string[]): Promise<Outcome<unknown[]>> {
    const outcome = await this.invokeText([...this.prefix(), ...args]);
    if (!outcome.ok) return outcome;
    try {
      return {
        ok: true,
        value: outcome.value
          .split("\n")
          .filter((line) => line.trim() !== "")
          .map((line) => JSON.parse(line) as unknown),
      };
    } catch {
      throw new Error(
        `the device printed a line that is not JSON: ${outcome.value.slice(0, 200)}`,
      );
    }
  }

  private async data<T>(args: string[]): Promise<Outcome<T[]>> {
    return rows(
      await this.json<{ data: T[]; next_cursor: string | null }>(args),
      (answer) => answer.data,
    );
  }

  /** A refusal is a non-zero exit with stderr and nothing else; anything else throws, or a broken device would pass every fixture that asserts a refusal. */
  private async json<T>(args: string[]): Promise<Outcome<T>> {
    return this.invoke<T>([...this.prefix(), ...args]);
  }

  private async invoke<T>(full: string[]): Promise<Outcome<T>> {
    const outcome = await this.invokeText(full);
    if (!outcome.ok) return outcome;
    const text = outcome.value.trim();
    if (text === "") return { ok: true, value: null as T };
    try {
      return { ok: true, value: JSON.parse(text) as T };
    } catch {
      throw new Error(
        `the device exited cleanly and printed something that is not JSON: ${text.slice(0, 200)}`,
      );
    }
  }

  private async invokeText(full: string[]): Promise<Outcome<string>> {
    const result = await this.process(full);
    if (result.code === 0) return { ok: true, value: result.stdout };
    if (result.stderr.trim() === "") {
      throw new Error(
        `the device exited ${String(result.code)} saying nothing, so there is no refusal to read`,
      );
    }
    return { ok: false, refusal: classify(result.stderr, result.code) };
  }

  private async process(
    full: string[],
  ): Promise<{ code: number; stdout: string; stderr: string }> {
    try {
      const { stdout, stderr } = await run(this.options.binary, full, {
        env: this.env(),
        timeout: 60_000,
        maxBuffer: 32 * 1024 * 1024,
      });
      return { code: 0, stdout, stderr };
    } catch (error) {
      const failure = error as {
        stdout?: string;
        stderr?: string;
        code?: number | string;
        killed?: boolean;
        message?: string;
      };
      if (failure.killed === true) {
        throw new Error(
          `the device did not answer \`${full.join(" ")}\` within its bound`,
        );
      }
      if (typeof failure.code !== "number") {
        throw new Error(
          `the device could not be run: ${failure.message ?? String(failure.code)}`,
        );
      }
      return {
        code: failure.code,
        stdout: failure.stdout ?? "",
        stderr: failure.stderr ?? "",
      };
    }
  }
}

export interface FolderSettings {
  title?: string;
  query?: {
    types?: string[];
    tier?: Tier | "all";
    state?: Array<"active" | "archived">;
    filter?: string;
    beneath?: string;
  };
  defaults?: {
    type?: string;
    tier?: Tier;
    properties?: Record<string, unknown>;
    tags?: string[];
    edges?: Record<string, string[]>;
  };
  include?: string[];
  ignore?: string[];
  first_placement?: Record<string, string>;
  removal_threshold?: { files?: number; fraction?: number; ceiling?: number };
  full_pass_interval_seconds?: number;
  addition_threshold?: { files?: number; fraction?: number };
  outside_query?: "send" | "hold";
}

export interface ScanReport {
  created: number;
  updated: number;
  renamed: number;
  unchanged: number;
  waiting: number;
  missing: number;
  deleted: number;
  trashed: string[];
  unsure: Array<{ path: string; reason: string; directory?: string }>;
  registry: string | null;
  moved_away: number;
  skipped: number;
  settling: string[];
  requeued: number;
  lost: number;
  flagged: FlaggedFile[];
  embeds: FlaggedFile[];
  unreached: number;
  carried: number;
  directories: FlaggedFile[];
  secrets: string[];
  paused: number;
  paused_additions: number;
  held_outside: number;
  warnings: FlaggedFile[];
  root_gone: string | null;
  lookup_refused: string | null;
}

export interface StatusReport {
  beneath_waiting?: string;
  beneath_waiting_reason?: string;
  directories: FlaggedFile[];
  left: LeftChange[];
  files: Array<{
    path: string;
    item_id?: string;
    status:
      "in_step" | "waiting" | "held" | "unmatched" | "unreached" | "outside";
    waits?: string[];
    flag?: string;
    reason?: string;
    directory?: string;
    warning?: string;
  }>;
  paused: {
    disk: number;
    pull: number;
    additions: number;
    outside_query: number;
  };
  to_confirm: Array<{
    kind: "removals" | "additions";
    count: number;
    gone: number;
    taken_away: number;
    digest: string;
  }>;
  sync_paused: boolean;
  unwatched: number;
  unavailable: boolean;
  fingerprints_withheld: boolean;
  watch_stopped?: string | null;
  watch_access?: {
    dir: string;
    reason: string;
    title: string;
    description: string;
  } | null;
  first_sync?: {
    plan: { write: number; send: number; beside: number; left: number } | null;
  };
}

export interface FlaggedFile {
  path: string;
  flag:
    | "unreadable"
    | "encoding"
    | "refused"
    | "behind"
    | "edges"
    | "embed"
    | "waiting"
    | "name"
    | "package"
    | "gone"
    | "unwritten"
    | "outside"
    | "unsuited"
    | "absent"
    | "attachment"
    | "busy"
    | "kept";
  reason: string;
  item?: string;
}

export interface PullReport {
  limited?: { retry_after_seconds: number | null };
  written: number;
  rewritten: number;
  moved: number;
  unchanged: number;
  skipped: number;
  unwritten: number;
  busy: number;
  revived: number;
  beside: number;
  placed: number;
  unsuited: number;
  unplaced: number;
  outside: number;
  removed: number;
  purged: number;
  kept: number;
  unmatched: number;
  paused: number;
  elsewhere: number;
  ended: number;
  relinked: number;
  unrelinked: number;
  absent: number;
  settings: SettingsFileReport;
  flagged: FlaggedFile[];
  uncarried: Array<{ type: string; property: string }>;
  embeds: FlaggedFile[];
  root_gone: string | null;
  /** Only in the report of `folders pull`; `null` where it caught up with nothing, because no server was named or `--no-catch-up` was given. */
  catch_up?: CatchUpOutcome | null;
}

export interface CatchUpOutcome {
  caught_up?: CatchUpReport | null;
  hydrated?: HydrateReport | null;
  failed?: string;
}

export interface SettingsFileReport {
  sent: boolean;
  written: boolean;
  flagged: string | null;
  unwritten: string | null;
}

export interface PushReport {
  hydrated: HydrateReport | null;
  settings: SettingsFileReport;
  scan: ScanReport;
  beneath: {
    path: string;
    resolved: string | null;
    waiting: string | null;
  } | null;
  drain: DrainReport & {
    gave_way: number;
    /** Files judging bound that keep a line their item's record shows a pull took out, and deleted files whose item the server kept; absent when none. */
    flagged?: FlaggedFile[];
  };
  catch_up: CatchUpOutcome;
  rebuilt: HydrateReport | null;
  pull: PullReport | null;
  exit: number;
}

export interface SendOnlyReport {
  send_only: true;
  pulled: false;
  hydrated: HydrateReport | null;
  settings: SettingsFileReport;
  scan: ScanReport;
  drain: PushReport["drain"];
  rebuilt: HydrateReport | null;
  exit: number;
}

export interface UnmatchedFile {
  path: string;
  item_id?: string;
  kept?: string;
  held?: string;
}

export interface KeptFile {
  path: string;
  from: string;
  writers: "open" | "unknown" | "none";
  until?: string;
  reason: string;
  stopped_discard: boolean;
}

export interface KeptDiscard {
  discarded: string[];
  put_back: string[];
  kept: KeptFile[];
  declined: boolean;
}

export interface KeptForgotten {
  forgotten: string[];
  not_forgotten: Array<{ path: string; reason: string }>;
  declined: boolean;
}

export interface HeldFile {
  path: string;
  item: string;
  missing_since: string;
  reason: string;
  directory?: string;
  kept: boolean;
}

export interface HeldSettled {
  trashed: string[];
  gone: string[];
  moved: string[];
  kept: string[];
  left_in_place: string[];
  written_back: string[];
  not_written_back: Array<{ path: string; flag: string; reason: string }>;
  not_settled: Array<{ path: string; reason: string }>;
  declined: boolean;
}

export interface ConflictedFile {
  path: string;
  item: string;
  reason: string;
}

/** A change the folder keeps that no file there shows. */
export interface LeftChange {
  item: string;
  title?: string;
  path?: string;
  reason: string;
  bytes?: number;
}

export interface ConflictsSettled {
  settled: Array<{ path: string; kept?: string; waits?: string }>;
  not_settled: Array<{ path: string; reason: string }>;
  exit: number;
}

export interface FolderLeft {
  dir: string;
  reason: string;
}

export interface ForgetReport {
  dir: string;
  listed: boolean;
  folders: Array<{
    dir: string;
    folder: string;
    held: Array<HeldFile & { still_waits_on: string[] }>;
  }>;
  not_read: FolderLeft[];
  alike: string[];
  declined: boolean;
  forgotten: Array<{
    dir: string;
    folder: string;
    released: string[];
    still_held: Array<{ path: string; still_waits_on: string[] }>;
    not_released: string[];
  }>;
  not_changed: FolderLeft[];
  exit: number;
}

export interface UnmatchedRemoval {
  removed: UnmatchedFile[];
  kept: UnmatchedFile[];
  ended: number;
  declined: boolean;
}

export class CliFolder {
  constructor(
    readonly dir: string,
    private readonly options: {
      binary: string;
      url: string;
      key?: string;
      registry?: string;
      home?: string;
    },
  ) {}

  get store(): string {
    return join(this.dir, ".marfa", "core.sqlite");
  }

  device(): CliDevice {
    return new CliDevice({
      binary: this.options.binary,
      store: this.store,
      url: this.options.url,
      key: this.options.key,
      registry:
        this.options.registry ?? join(dirname(this.dir), "folders.json"),
      home: this.options.home,
    });
  }

  async list(): Promise<Outcome<RegisteredFolder[]>> {
    return rows(
      await this.run<{ data: RegisteredFolder[] }>(["folders", "list"]),
      (answer) => answer.data,
    );
  }

  async status(): Promise<Outcome<StatusReport>> {
    return this.run<StatusReport>(["folders", "status", this.dir]);
  }

  async statusText(): Promise<Outcome<string>> {
    return this.device().rootText(["folders", "status", this.dir]);
  }

  async pause(): Promise<Outcome<PauseReport>> {
    return this.run<PauseReport>([
      "folders",
      "pause",
      this.dir,
      ...this.server(),
    ]);
  }

  async resume(): Promise<Outcome<PauseReport>> {
    return this.run<PauseReport>([
      "folders",
      "resume",
      this.dir,
      ...this.server(),
    ]);
  }

  async confirm(
    options: {
      kind?: "removals" | "additions";
      digest?: string;
      yes?: boolean;
    } = {},
  ): Promise<
    Outcome<{
      first_sync: boolean;
      deleted: number;
      moved: number;
      unsure: Array<{ path: string; reason: string }>;
      removed: number;
      added: number;
      refused: Array<{ path: string; reason: string }>;
      declined: boolean;
    }>
  > {
    return this.run([
      "folders",
      "confirm",
      this.dir,
      ...(options.kind === undefined ? [] : [`--${options.kind}`]),
      ...(options.digest === undefined ? [] : ["--digest", options.digest]),
      ...(options.yes ? ["--yes"] : []),
    ]);
  }

  async restore(): Promise<
    Outcome<{
      put_back: number;
      not_written_back: FlaggedFile[];
      moved: Array<{ path: string; reason: string }>;
      unsure: Array<{ path: string; reason: string }>;
      restored: number;
      pull: PullReport;
    }>
  > {
    return this.run(["folders", "restore", this.dir, ...this.server()]);
  }

  async remove(): Promise<Outcome<FolderRemovalJson>> {
    return this.run(["folders", "remove", this.dir]);
  }

  async add(
    folder: string,
    options: { confirm?: boolean } = {},
  ): Promise<Outcome<AddedFolder>> {
    return this.run<AddedFolder>([
      "folders",
      "add",
      this.dir,
      "--folder",
      folder,
      ...(options.confirm === false ? [] : ["--yes"]),
      ...this.server(),
    ]);
  }

  async pushWaiting(): Promise<Outcome<{ first_sync: FirstSyncJson }>> {
    return this.run<{ first_sync: FirstSyncJson }>([
      "folders",
      "push",
      this.dir,
      ...this.server(),
    ]);
  }

  async hydrate(): Promise<Outcome<HydrateReport>> {
    return this.run<HydrateReport>([
      "folders",
      "hydrate",
      this.dir,
      ...this.server(),
    ]);
  }

  async scan(): Promise<Outcome<ScanReport>> {
    return this.run<ScanReport>(["folders", "scan", this.dir]);
  }

  /** Writes the copy as the last catch-up left it, so a fixture scripts each catch-up itself. */
  async pull(): Promise<Outcome<PullReport>> {
    return this.run<PullReport>([
      "folders",
      "pull",
      this.dir,
      "--no-catch-up",
      ...this.server(),
    ]);
  }

  /** As `pull`, for one that leaves something undone and ends 3. */
  async pullWithExit(): Promise<Outcome<PullReport & { exit: number }>> {
    return this.device().rootReport<PullReport>([
      "folders",
      "pull",
      this.dir,
      "--no-catch-up",
    ]);
  }

  async pullCatchingUp(): Promise<Outcome<PullReport & { exit: number }>> {
    return this.device().rootReport<PullReport>(["folders", "pull", this.dir]);
  }

  async push(): Promise<Outcome<PushReport>> {
    return this.device().rootReport<PushReport>(["folders", "push", this.dir]);
  }

  async pushConfirmingAdditions(): Promise<Outcome<PushReport>> {
    return this.device().rootReport<PushReport>([
      "folders",
      "push",
      this.dir,
      "--confirm-additions",
    ]);
  }

  async pushSendOnly(): Promise<Outcome<SendOnlyReport>> {
    return this.device().rootReport<SendOnlyReport>([
      "folders",
      "push",
      this.dir,
      "--send-only",
    ]);
  }

  async pushSendOnlyText(): Promise<Outcome<string>> {
    const said = await this.device().rootReportText([
      "folders",
      "push",
      this.dir,
      "--send-only",
    ]);
    return said.ok ? { ok: true, value: said.value.text } : said;
  }

  async unmatched(): Promise<Outcome<{ unmatched: UnmatchedFile[] }>> {
    return this.run(["folders", "unmatched", this.dir]);
  }

  async removeUnmatched(
    options: { yes?: boolean } = {},
  ): Promise<Outcome<UnmatchedRemoval>> {
    return this.run([
      "folders",
      "unmatched",
      this.dir,
      "--remove",
      ...(options.yes === true ? ["--yes"] : []),
    ]);
  }

  async kept(): Promise<Outcome<{ kept: KeptFile[] }>> {
    return this.run(["folders", "kept", this.dir]);
  }

  async discardKept(): Promise<Outcome<KeptDiscard>> {
    return this.run(["folders", "kept", this.dir, "--discard", "--yes"]);
  }

  async forgetKept(paths: string[]): Promise<Outcome<KeptForgotten>> {
    return this.run([
      "folders",
      "kept",
      this.dir,
      "--forget",
      ...paths,
      "--yes",
    ]);
  }

  async held(): Promise<Outcome<{ held: HeldFile[] }>> {
    return this.run(["folders", "held", this.dir]);
  }

  async trashHeld(paths: string[]): Promise<Outcome<HeldSettled>> {
    return this.run([
      "folders",
      "held",
      this.dir,
      "--trash",
      ...paths,
      "--yes",
    ]);
  }

  async keepHeld(
    paths: string[],
    options: { writeBack?: boolean } = {},
  ): Promise<Outcome<HeldSettled>> {
    return this.run([
      "folders",
      "held",
      this.dir,
      "--keep",
      ...paths,
      ...(options.writeBack === true ? ["--write-back"] : []),
    ]);
  }

  async conflicts(): Promise<
    Outcome<{ conflicts: ConflictedFile[]; left: LeftChange[] }>
  > {
    return this.run(["folders", "conflicts", this.dir]);
  }

  async settleConflicts(
    text: "item" | "file",
    ...paths: string[]
  ): Promise<Outcome<ConflictsSettled>> {
    return this.device().rootReport<ConflictsSettled>([
      "folders",
      "conflicts",
      this.dir,
      `--use-${text}`,
      ...paths,
    ]);
  }

  async forget(
    dir: string,
    options: { yes?: boolean } = {},
  ): Promise<Outcome<ForgetReport>> {
    return this.device().rootReport<Omit<ForgetReport, "exit">>([
      "folders",
      "forget",
      dir,
      ...(options.yes === true ? ["--yes"] : []),
    ]);
  }

  async forgetText(
    dir: string,
    options: { yes?: boolean } = {},
  ): Promise<Outcome<{ text: string; exit: number }>> {
    return this.device().rootReportText([
      "folders",
      "forget",
      dir,
      ...(options.yes === true ? ["--yes"] : []),
    ]);
  }

  hold(args: string[], env: NodeJS.ProcessEnv = {}): HeldCommand {
    return this.device().hold(args, "root", env);
  }

  watch(): HeldCommand {
    return this.device().hold(["folders", "watch", this.dir], "root");
  }

  watchText(): HeldCommand {
    return this.device().hold(["folders", "watch", this.dir], "text");
  }

  watchEvery(env: NodeJS.ProcessEnv = {}): HeldCommand {
    return this.device().hold(["folders", "watch"], "root", env);
  }

  watchEveryText(): HeldCommand {
    return this.device().hold(["folders", "watch"], "text");
  }

  async pullText(): Promise<Outcome<string>> {
    return this.device().rootText([
      "folders",
      "pull",
      this.dir,
      "--no-catch-up",
    ]);
  }

  async pushText(): Promise<Outcome<string>> {
    const said = await this.pushTextWithExit();
    return said.ok ? { ok: true, value: said.value.text } : said;
  }

  async pushTextWithExit(): Promise<Outcome<{ text: string; exit: number }>> {
    return this.device().rootReportText(["folders", "push", this.dir]);
  }

  private server(): string[] {
    return [
      "--url",
      this.options.url,
      ...(this.options.key === undefined ? [] : ["--key", this.options.key]),
    ];
  }

  private async run<T>(args: string[]): Promise<Outcome<T>> {
    return this.device().root<T>(args);
  }
}

export interface FolderRemovalJson {
  dir: string;
  removed: boolean;
  reason?: string | null;
  folder?: string | null;
  unsent?: number;
  files?: Array<{
    change: "changed" | "new" | "moved" | "deleted";
    path?: string | null;
    from?: string | null;
    item?: string | null;
  }>;
}

export interface FirstSyncJson {
  waiting: boolean;
  write: number | null;
  send: number | null;
  beside: number | null;
  left: number | null;
  unread: string | null;
}

export interface AddedFolder {
  dir: string;
  folder: string;
  first_sync: FirstSyncJson;
}

export interface PauseReport {
  dir: string;
  paused: boolean;
  changed: boolean;
}

export interface RegisteredFolder {
  dir: string;
  folder: string;
  paused: boolean;
  root?: string;
}

function edgeDraftArgs(command: "create" | "check", edge: EdgeDraft): string[] {
  const args = [
    "edges",
    command,
    "--from-id",
    edge.source,
    "--to-id",
    edge.target,
    "--type",
    edge.type,
    "--properties",
    edge.propertiesText ?? JSON.stringify(edge.properties ?? {}),
  ];
  if (edge.id !== undefined) args.push("--id", edge.id);
  return args;
}

export interface DeviceCount {
  id: string;
  total: number;
  status_groups?: Record<string, number>;
  held: boolean;
}

function readRevisionArgs(readRevision: string | undefined): string[] {
  return readRevision === undefined ? [] : ["--read-revision", readRevision];
}
