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

/** What `device changed` answers. */
export interface CopyChanges {
  cursor: string;
  everything: boolean;
  items: string[];
  removed_items: string[];
  edges: string[];
  removed_edges: string[];
  /** Each table whose state or rows changed (`device/changed-tables`). */
  tables: Array<{ item: string; table: string }>;
}

/**
 * The `marfa` binary, driven as the device under test.
 *
 * There is one device implementation and it is the binary; nothing here is a
 * second engine. The adapter's whole job is translation: an operation becomes
 * a command, stdout becomes an answer, and a non-zero exit becomes a refusal.
 */

/** The items of an answer that also says how whole the copy was. */
function rows<T, R>(outcome: Outcome<T>, of: (answer: T) => R): Outcome<R> {
  return outcome.ok ? { ok: true, value: of(outcome.value) } : outcome;
}

/**
 * Under `--json` the binary reports a refusal as one JSON object on the last
 * line of stderr, `{"error":{"code":...},"exit":N}`, after any plain line
 * such as a warning or the write line, and the code is what the adapter reads.
 * A command line the binary does not offer is refused that way too, with the
 * code `usage`: the device refusing an operation rather than the core
 * refusing one it does. Without `--json` that refusal is the usage text and
 * exit 2, read here as the same `usage`.
 */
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

/** The last line of stderr, where `--json` puts a refusal (`cli/command-json-refusal-last`). */
export function refusalLine(stderr: string): string {
  return stderr.trim().split("\n").at(-1) ?? "";
}

/** Stderr without the line that names the server a write goes to (`cli/command-write-line`). */
export function withoutWriteLine(stderr: string): string {
  return stderr
    .split("\n")
    .filter((line) => !line.startsWith("marfa: writing to "))
    .join("\n")
    .trim();
}

/** What a debug build says on stderr once it has set its stop, where `stop-notice` is a fault it was given. */
const STOP_NOTICE = "marfa-test: stop raised";
const STOP_NOTICE_WAIT_MS = 10_000;

/** A device command left running, for the one-writer rule. */
export interface HeldCommand {
  /** What it has printed to stderr, less the line that says a stop was raised. */
  readonly stderr: string;
  /** What it has printed so far, for a command that reports as it runs. */
  readonly stdout: string;
  running: () => boolean;
  /** Its process id. */
  pid: () => number;
  /** Its exit code once it has exited, and null before. */
  exitCode: () => number | null;
  /** Resolves once it has exited, however it exited. */
  exited: () => Promise<void>;
  /** What Ctrl-C at a terminal sends it. */
  interrupt: () => void;
  /**
   * Resolves once the command has set its stop, which Ctrl-C only asks for: a
   * thread in the command takes the signal and sets it a moment later. A
   * fixture that releases a held answer straight after `interrupt` can win
   * that race, so it waits for this. Rejects if the command ends first, as it
   * does for a binary that is not a debug build, which never says so.
   */
  stopRaised: () => Promise<void>;
  /** Closes the pipe it prints to, as a reader that went away would. */
  closeStdout: () => void;
  stop: () => Promise<void>;
}

export interface CliDeviceOptions {
  /** The built binary. The conformance job exports it; a local run may point at a debug build. */
  binary: string;
  store: string;
  url?: string;
  key?: string;
  /** Open the store to read only (`device/reader-not-writer`). */
  reader?: boolean;
  /**
   * The folder registry the binary reads, standing in for one machine's
   * (`folder-setup/registry-lists-folders`); the run's own where unnamed.
   */
  registry?: string;
  /**
   * A home for the binary in place of the run's, with no registry named, so
   * it finds the machine's own registry under it.
   */
  home?: string;
  /** A keychain file in place of the run's, for a device that must meet no sign-in another file kept. */
  keychain?: string;
  /** The IANA zone the binary reads as the machine's own, through `TZ`. */
  timeZone?: string;
}

export function newStore(label: string): string {
  return join(tempFolder(`marfa-device-${label}-`), "core.sqlite");
}

/** A flag once for each value of a filter that takes one or several. */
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

  /**
   * Holds the event stream open for `seconds` (`device/follow-applies`): a line per
   * event that changed the copy, then the report.
   */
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

  /**
   * The same follow, left running, so a fixture can read what it prints
   * while the stream is still held. Without `seconds` it runs until it is
   * interrupted.
   */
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

  /** `marfa device rows write`: one batch, laid over the copy and queued. */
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

  /** As `writeRows`, from the text of the operations, which keeps the digits a number was written with. */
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

  /** `marfa device rows undo`: queued, and never laid over the copy. */
  async undoRows(
    item: string,
    table: string,
    batch: string,
  ): Promise<Outcome<QueuedWrite>> {
    return this.json<QueuedWrite>(["rows", "undo", item, table, batch]);
  }

  /** `fromServer` requests every count from the copy's server. */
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

  /** `marfa device rows <command>`, as the copy or the server answers it, with `held`. */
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

  /** `list`, with whether the copy it read is whole (`device/read-partial-says`). */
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
    // A built-in field is spelled with hyphens on the command line; a property keeps its name.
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

  /** The item as the device prints it, unparsed, so the digits of a number can be read as held. */
  async getText(id: string): Promise<Outcome<string>> {
    return this.invokeText([...this.prefix(), "items", "get", id]);
  }

  /** A folder's settings as the copy holds them. */
  async folder(id: string): Promise<Outcome<FolderItem>> {
    return this.json<FolderItem>(["folders", "get", id]);
  }

  /** Sent through the folder door at once, never queued (`device/folder-write-at-once` and `device/folder-write-unqueued`). */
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

  /**
   * The thumbnail an item carries (`device/thumbnail-from-item`), its bytes written to
   * `out`; `thumbnail` is null for an item that carries none.
   */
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

  /** `search`, with whether the copy it read is whole (`device/read-partial-says`). */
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
    // Absent rather than sent empty, so a fixture asserting that an update
    // with no version is refused drives the same command a caller would.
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
    // The command clears every answered write when it is given no `--id`, so
    // an empty list is not sent.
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

  /** The writes the store holds unsent, whichever build made it. */
  async unsent(): Promise<Outcome<UnsentWrite[]>> {
    return this.data<UnsentWrite>(["unsent"]);
  }

  /** Reads every page of the store (`device/store-damaged`). */
  async check(): Promise<Outcome<{ path: string; whole: boolean }>> {
    return this.json<{ path: string; whole: boolean }>(["check"]);
  }

  /** Sets a damaged store aside for a new one (`device/set-aside`). */
  async setAside(): Promise<Outcome<SetAsideReport>> {
    return this.json<SetAsideReport>(["set-aside"]);
  }

  async itemTypes(): Promise<Outcome<ItemType[]>> {
    return this.data<ItemType>(["types", "list"]);
  }

  /** The types this app saves, which the copy checks a write against. */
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

  /** The declarations the copy holds, as they were made. */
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

  /**
   * A device command as a person at a terminal runs it, without `--json`,
   * for the lines the binary prints for a person rather than the document
   * it prints for a program.
   */
  async text(args: string[]): Promise<Outcome<string>> {
    return this.invokeText([
      "device",
      "--db",
      this.options.store,
      ...args,
      ...this.server(),
    ]);
  }

  /** A command at the binary's root, without `--json`. */
  async rootText(args: string[]): Promise<Outcome<string>> {
    return this.invokeText([...args, ...this.server()]);
  }

  /** An operation the binary offers no command for at all, for the refusal statements. */
  async attempt(args: string[]): Promise<Outcome<unknown>> {
    return this.json<unknown>(args);
  }

  /**
   * A command at the binary's root rather than under `device`: a folder's,
   * which names its directory and carries its own store.
   */
  async root<T>(args: string[]): Promise<Outcome<T>> {
    return this.invoke<T>(["--json", ...args]);
  }

  /**
   * A command that prints its whole report on standard output and ends with
   * the environment's exit 3 where it left work undone, or the credential's
   * exit 5 where a refused credential stopped it, a drain's report among
   * them (`cli/command-exit-undelivered`). The report is the
   * outcome either way, and its `exit` says which; any other failure is a
   * refusal, read from standard error as ever.
   */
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

  /** `rootReport`, printed for a person. */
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

  /**
   * Starts a command and leaves it running, for the rules that are about two
   * processes at once.
   *
   * One store has one writer, and a writer holds its claim for as long as the
   * process lives. Every other operation here is one command that opens the
   * store, does its work and exits, so two of them never overlap and both are
   * legitimately the writer. Observing the rule needs a command still running
   * while another starts, which is what this is for.
   *
   * The caller stops it. A held process that outlived its fixture would hold
   * the store for every case after it, and they would fail as the rule rather
   * than as the leak.
   *
   * `env` is laid over the binary's own environment, such as a keychain file
   * of the fixture's own.
   */
  hold(
    args: string[],
    at: "device" | "root" | "text" = "device",
    env: NodeJS.ProcessEnv = {},
  ): HeldCommand {
    // Asks a debug build to say when it has set its stop (`stopRaised`), on
    // top of any fault the fixture sets.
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
    // Nothing waits on it unless a fixture asks, so a rejection nobody reads
    // must not fail the run.
    stopRaised.catch(() => {});
    // The notice is matched only as a whole line, so a line is held back until
    // its newline arrives.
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

  /** The data as JSON text, where a number's digits are the point. */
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

  /** Each link and embed of a file in an item's body, with what it names
   *  (`device/body-links-read`). */
  async bodyLinks(id: string): Promise<Outcome<BodyLinks>> {
    return this.json<BodyLinks>(["items", "links", id]);
  }

  /** The links in a text, split into their parts and placed in UTF-16
   *  code units (`device/link-parts`). */
  async linkParts(text: string): Promise<Outcome<LinkParts[]>> {
    return this.data<LinkParts>(["items", "link-parts", "--", text]);
  }

  /** What each link could name, from the copy alone, read as a link in
   *  `item`'s body where one is given (`device/link-candidates`). */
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

  /** `bodyLinks` for many items in one read, by item id
   *  (`device/bulk-links-same`). */
  async bulkLinks(ids: string[]): Promise<Outcome<Record<string, BodyLinks>>> {
    return this.json<Record<string, BodyLinks>>([
      "items",
      "bulk-links",
      "--",
      ...ids,
    ]);
  }

  /** Many items by id from one read of the copy (`device/bulk-get-order`). */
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

  /** One edge by id (`device/edge-get`). */
  async edge(id: string): Promise<Outcome<Edge>> {
    return this.json<Edge>(["edges", "get", id]);
  }

  /** Many edges by id (`device/edge-bulk-get`). */
  async bulkGetEdges(ids: string[]): Promise<Outcome<Edge[]>> {
    return this.data<Edge>(["edges", "bulk-get", "--", ...ids]);
  }

  /** What changed in the copy since a cursor (`device/changed-names`). */
  async changed(
    options: { since?: string; most?: number } = {},
  ): Promise<Outcome<CopyChanges>> {
    return this.json<CopyChanges>([
      "changed",
      ...(options.since === undefined ? [] : ["--since", options.since]),
      ...(options.most === undefined ? [] : ["--most", String(options.most)]),
    ]);
  }

  /** The text that embeds a file item in an item's body (`device/embed-text`). */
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

  /** Every device operation is a `device` command on one store, answered as JSON. */
  private prefix(): string[] {
    return [
      "--json",
      "device",
      "--db",
      this.options.store,
      ...(this.options.reader === true ? ["--reader"] : []),
    ];
  }

  /** What the binary runs under: the run's keychain or the one this device
   *  names, and the registry this device names, where it names one. */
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

  /** A command that prints one JSON value per line as it runs. */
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

  /** A list as every list prints it: the rows under `data`, and `next_cursor`. */
  private async data<T>(args: string[]): Promise<Outcome<T[]>> {
    return rows(
      await this.json<{ data: T[]; next_cursor: string | null }>(args),
      (answer) => answer.data,
    );
  }

  /**
   * A refusal is a non-zero exit with something on stderr, and nothing else.
   *
   * Everything else the spawn can do — a binary that is not there, a hang, a
   * clean exit printing something that is not JSON — throws. Reporting one of
   * those as a refusal would make every fixture whose whole assertion is that
   * the device refused pass against a device that is simply broken, which is
   * the one way this suite could be green about nothing.
   */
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

/** A `system.folder`'s settings, as the folder door takes them. */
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
  /** What the folder does with a new file its query would not hold
   *  (`folder-guards/outside-query-default-send`). */
  outside_query?: "send" | "hold";
}

export interface ScanReport {
  created: number;
  updated: number;
  renamed: number;
  unchanged: number;
  /** Files as they were whose write the server has not answered. */
  waiting: number;
  missing: number;
  deleted: number;
  /** The paths of those, each found in no directory on the machine
   *  (`folder-files/missing-file-trashed`). */
  trashed: string[];
  /** Journaled files held, since the other folders could not all be read
   *  (`folder-files/uncertain-move-deferred`). */
  unsure: Array<{ path: string; reason: string }>;
  /** Why the registry could not be read, where it could not. */
  registry: string | null;
  /** Journaled files found in another directory on the machine and let go here,
   *  so nothing was trashed (`folder-files/moved-file-count`). */
  moved_away: number;
  skipped: number;
  /** Files whose bytes a watch left for a later pass, still changing: files
   *  that are not documents (`folder-speed/binary-waits-for-settle`) and file
   *  items at a document name (`folder-speed/file-item-doc-name-settle`). */
  settling: string[];
  /** Files bound to an item the copy lost, queued again because they changed
   *  or moved (`folder-files/lost-item-edit-retried`). Counted in `created` too. */
  requeued: number;
  /** Files bound to an item the copy lost and unchanged since, so nothing was
   *  sent (`folder-files/lost-item-unchanged-held`). */
  lost: number;
  /** Files this scan read and holds rather than sends (`folder-documents/refused-edit-report`, `folder-documents/encoding-flag` and `folder-documents/edge-line-invalid-report`). */
  flagged: FlaggedFile[];
  /** Embeds in the files this scan read that name no file it sends
   *  (`folder-documents/embed-outside`, `folder-documents/embed-unreadable-target` and `folder-documents/embed-ambiguous-target`), each flagged `embed`. */
  embeds: FlaggedFile[];
  /** Bound files the walk did not reach, held rather than journaled
   *  (`folder-documents/excluded-binding-kept` and `folder-documents/unreadable-bindings`). */
  unreached: number;
  /** Bound files gone from their paths whose items a file the scan holds for
   *  its name, or does not send, carries, kept rather than journaled
   *  (`folder-files/missing-file-carried-count`). */
  carried: number;
  /** Directories the walk did not enter, each flagged `package` or
   *  `unreadable` (`folder-documents/package-scan` and `folder-documents/unreadable-directory`), or `gone` where one went away while
   *  the walk read it (`folder-files/walk-directory-gone`). */
  directories: FlaggedFile[];
  /** Files the built-in secrets list refuses (`folder-documents/secrets-reported`). */
  secrets: string[];
  /** Deletes of files gone from the disk that wait, a large removal
   *  (`folder-guards/disk-removal-paused`). */
  paused: number;
  /** New files a large drop holds back, so they are not sent
   *  (`folder-guards/addition-paused`). */
  paused_additions: number;
  /** New files the query would not hold, left unsent by `outside_query: "hold"`
   *  (`folder-guards/outside-query-held`). */
  held_outside: number;
  /** Texts near the server's limit, each flagged `size` (`folder-guards/size-warning`). */
  warnings: FlaggedFile[];
  /** Why the scan read nothing, where the folder's directory is gone
   *  (`folder-files/root-gone-scan-report`). */
  root_gone: string | null;
  /** Why links by name wait though the server answered, where they do: it
   *  refused a title lookup as a whole or has none
   *  (`folder-documents/edge-lookup-call-told`). */
  lookup_refused: string | null;
}

/** Where every file stands (`folder-guards/status-files`). */
export interface StatusReport {
  /** The path of the file the folder's query narrows beneath while that file
   *  has no item, where one does (`folder-setup/beneath-file-waits`). */
  beneath_waiting?: string;
  /** Why the path still names no item, from the last sync that tried to name
   *  it (`folder-setup/beneath-file-waits-why`). */
  beneath_waiting_reason?: string;
  /** Directory holds or intentional package exclusions observed by the inventory. */
  directories: FlaggedFile[];
  files: Array<{
    path: string;
    item_id?: string;
    status:
      "in_step" | "waiting" | "held" | "unmatched" | "unreached" | "outside";
    waits?: string[];
    flag?: string;
    reason?: string;
    warning?: string;
  }>;
  paused: {
    disk: number;
    pull: number;
    additions: number;
    outside_query: number;
  };
  /** Whether the person paused the directory's sync (`folder-sync/pause-status`). */
  sync_paused: boolean;
  /** How many directories the watch could not watch when it last reported (`folder-sync/unwatched-status`). */
  unwatched: number;
  /** Why a watch stopped the folder, where another instance answers at its server (`folder-sync/status-watch-instance-changed`). */
  watch_stopped?: string | null;
  /** Present while the first sync waits to be confirmed (`folder-setup/first-sync-status`). */
  first_sync?: {
    plan: { write: number; send: number; beside: number; left: number } | null;
  };
}

/** A file the folder holds rather than sends, and why: `edges` for edge
 *  lines that change nothing (`folder-documents/edge-line-invalid-report`), `embed` for an embed read
 *  as nothing (`folder-documents/embed-outside`, `folder-documents/embed-unreadable-target` and `folder-documents/embed-ambiguous-target`), `encoding` for a document that is not
 *  UTF-8 (`folder-documents/encoding-flag`), and `name` for a name another file holds in
 *  another case or form (`folder-documents/name-comparison`). A directory the walk did not
 *  enter is `package` or `unreadable` (`folder-documents/package-scan` and `folder-documents/unreadable-directory`), or `gone`
 *  (`folder-files/walk-directory-gone`). A pull names an item whose file it did not write as
 *  `unwritten`, `outside`, `unsuited` or `absent`, the count it is in
 *  (`folder-sync/pull-flagged-items`), one a program holds open for writing as `busy`
 *  (`folder-files/write-open-writer-kept`). A pull names a document as
 *  `attachment` where its attached file is written in another directory
 *  (`folder-documents/attachment-written-once-report`) or could not be read
 *  (`folder-documents/attachment-unread-reported`). A scan or a pull names a person's
 *  file it moved out of its path and kept beside it or under a reserved name as `kept`
 *  (`folder-files/write-kept-reported`). */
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
  /** The item whose file a pull did not write (`folder-sync/pull-flagged-items`). */
  item?: string;
}

export interface PullReport {
  written: number;
  rewritten: number;
  moved: number;
  unchanged: number;
  skipped: number;
  unwritten: number;
  /** Files a program holds open for writing, left as they are for a later
   *  pull (`folder-files/write-open-writer-kept`). */
  busy: number;
  /** Files the person deleted, written back because their item changed
   *  elsewhere before their delete was sent and no other folder on the
   *  machine holds their move (`folder-files/delete-remote-revives`,
   *  `folder-files/missing-file-changed-revives`). */
  revived: number;
  /** Items whose placement another item holds, written at a free path
   *  beside it (`folder-files/placement-collision-number`). */
  beside: number;
  /** Placements written: an `in-folder` edge made, or its path moved to
   *  where the file is (`folder-files/placement-create` and `folder-files/placement-rename-only`). */
  placed: number;
  /** Items whose placement would make them another kind of file, left
   *  unwritten (`folder-files/placement-unsuited`). */
  unsuited: number;
  /** Placements the server refused, not sent again until the key or the
   *  settings change, or the item's placement moves on (`folder-files/placement-refusal-no-repeat`). */
  unplaced: number;
  outside: number;
  /** Files of items trashed, purged or out of the query's states, taken
   *  away (`folder-files/departed-file-removed` and `folder-files/purged-file-remove`). */
  removed: number;
  /** Of `removed`, the files of items purged (`folder-files/purged-file-count`). */
  purged: number;
  /** The same, left where they are because the person changed them. */
  kept: number;
  /** Files whose item the query no longer matches otherwise, left where
   *  they are (`folder-files/unmatched-file-kept`). */
  unmatched: number;
  /** Files left in place whose items left elsewhere in a large removal
   *  (`folder-guards/pull-removal-paused`). */
  paused: number;
  /** Items whose file was moved to another directory on the machine, so none
   *  is written here (`folder-files/moved-awaiting-peer`). */
  elsewhere: number;
  /** Placements deleted because their file left the folder for good
   *  (`folder-files/placement-end-count`). */
  ended: number;
  /** Documents whose body links were rewritten to follow a retitled item
   *  (`folder-documents/body-link-retitled`). */
  relinked: number;
  /** Documents whose links to a retitled item were left as they were
   *  because of an error, tried again by the next pull. */
  unrelinked: number;
  /** File items whose bytes could not be had, so no file was written (`folder-files/blob-absent`). */
  absent: number;
  /** The settings file, rewritten where the settings moved on. */
  settings: SettingsFileReport;
  /** Files left as the person wrote them, their bytes not taken. */
  flagged: FlaggedFile[];
  /** Properties a type the folder holds declares under a name no file can
   *  carry as a property (`folder-documents/uncarried-report`). */
  uncarried: Array<{ type: string; property: string }>;
  /** Embeds whose file this pull did not write where they say
   *  (`folder-documents/embed-outside`, `folder-documents/embed-unreadable-target` and `folder-documents/embed-ambiguous-target`), each flagged `embed`. */
  embeds: FlaggedFile[];
  /** Why the pull wrote nothing, where the folder's directory is gone
   *  (`folder-files/root-gone-pull-report`). */
  root_gone: string | null;
}

/** What became of the folder's settings file (`folder-setup/settings-file`). */
export interface SettingsFileReport {
  /** An edit of the file went through the folder door and landed. */
  sent: boolean;
  /** The file was written from the settings the copy holds. */
  written: boolean;
  /** Why the file's edit is not in force, where it is not. */
  flagged: string | null;
  /** Why the file could not be written, where it could not (`folder-files/write-settings-failure`). */
  unwritten: string | null;
}

export interface PushReport {
  /** The hydration a copy that could not answer took first, if it needed one. */
  hydrated: HydrateReport | null;
  /** The person's edit of the settings file, sent before anything else. */
  settings: SettingsFileReport;
  scan: ScanReport;
  /** What the sync did to name the item the query narrows beneath, where the
   *  query named a file's path (`folder-setup/beneath-file-one-pass`). */
  beneath: {
    path: string;
    resolved: string | null;
    waiting: string | null;
  } | null;
  /** With the edits the server refused `ancestor_unavailable`, sent again on
   *  the version the copy holds (`folder-documents/version-ancestor-missing`). */
  drain: DrainReport & {
    rebased: number;
    /** Placements another machine made first, withdrawn for the server's
     *  (`folder-files/placement-give-way-count`). */
    gave_way: number;
  };
  /** A catch-up from the copy's cursor, a hydration where the log had aged
   *  past it, or the reason the server could not be reached for either. */
  catch_up: {
    caught_up?: CatchUpReport | null;
    hydrated?: HydrateReport | null;
    failed?: string;
  };
  /** The hydration the drain took where the server said the copy's read
   *  reach had changed, before it sent the writes still waiting
   *  (`folder-sync/reach-changed-push-rebuilds`). */
  rebuilt: HydrateReport | null;
  /** `null` where a failed catch-up left no copy to pull from. */
  pull: PullReport | null;
  /** The exit the command ended with: 0; 3 where it left a write
   *  undelivered or could not catch up; 5 where a refused credential stopped
   *  it. Not part of the report; the adapter adds it. */
  exit: number;
}

/** What `folders push --send-only` reports (`folder-sync/send-only-report-sent`). */
export interface SendOnlyReport {
  send_only: true;
  /** Always false: the run catches up with nothing and pulls nothing. */
  pulled: false;
  hydrated: HydrateReport | null;
  settings: SettingsFileReport;
  scan: ScanReport;
  drain: PushReport["drain"];
  rebuilt: HydrateReport | null;
  /** The exit the command ended with, added by the adapter. */
  exit: number;
}

/** A file the folder keeps whose item its query no longer matches (`folder-guards/unmatched-list`). */
export interface UnmatchedFile {
  path: string;
  item_id?: string;
  /** Why removing the file would keep it, where it would. */
  kept?: string;
  /** Why the file has no item, where its folder holds it outside the query
   *  (`folder-guards/outside-query-unmatched`). */
  held?: string;
}

/** A file a directory keeps under a reserved name because a program might
 *  still write to it (`folder-files/write-retained-listed`). */
export interface KeptFile {
  path: string;
  from: string;
  writers: "open" | "unknown" | "none";
  until?: string;
  reason: string;
}

/** What `folders kept --discard` did (`folder-files/write-retained-discard`). */
export interface KeptDiscard {
  discarded: string[];
  put_back: string[];
  kept: KeptFile[];
  declined: boolean;
}

/** A missing file whose deletion the folder holds (`folder-files/missing-file-held`). */
export interface HeldFile {
  path: string;
  item: string;
  missing_since: string;
  reason: string;
}

/** What `folders held --trash` or `--keep` did. */
export interface HeldSettled {
  trashed: string[];
  gone: string[];
  moved: string[];
  kept: string[];
  written_back: string[];
  not_written_back: Array<{ path: string; flag: string; reason: string }>;
  not_settled: Array<{ path: string; reason: string }>;
  declined: boolean;
}

/** A folder `folders forget` did not read or change, and why. */
export interface FolderLeft {
  dir: string;
  reason: string;
}

/**
 * What `folders forget` showed and, once confirmed, did
 * (`folder-files/forget-remembered`). `exit` is 3 where it named a folder it
 * could not read or change, or the registry lists the directory.
 */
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

/** What `folders unmatched --remove` did (`folder-guards/unmatched-remove-file`). */
export interface UnmatchedRemoval {
  removed: UnmatchedFile[];
  kept: UnmatchedFile[];
  ended: number;
  declined: boolean;
}

/**
 * A directory driven as a folder.
 *
 * Separate from `CliDevice` because a folder is addressed by its directory
 * and carries its own store under `.marfa`: pointing one at another store
 * would be two folders sharing a mapping, and neither would be right about
 * the other's files.
 */
export class CliFolder {
  constructor(
    readonly dir: string,
    private readonly options: {
      binary: string;
      url: string;
      /** Unnamed, a command reads the credential the keychain keeps. */
      key?: string;
      /** The registry of the machine this folder is on (`folder-setup/registry-lists-folders`). */
      registry?: string;
      /** A home whose own registry the binary finds, in place of either. */
      home?: string;
    },
  ) {}

  /** The store this folder keeps its working copy and queue in. */
  get store(): string {
    return join(this.dir, ".marfa", "core.sqlite");
  }

  /** The folder's device, for the queue and the reads. */
  device(): CliDevice {
    return new CliDevice({
      binary: this.options.binary,
      store: this.store,
      url: this.options.url,
      key: this.options.key,
      // Unnamed, the registry sits beside the directory, shared only by
      // folders with the same parent.
      registry:
        this.options.registry ?? join(dirname(this.dir), "folders.json"),
      home: this.options.home,
    });
  }

  /** The folders the registry of this folder's machine lists. */
  async list(): Promise<Outcome<RegisteredFolder[]>> {
    return rows(
      await this.run<{ data: RegisteredFolder[] }>(["folders", "list"]),
      (answer) => answer.data,
    );
  }

  /** Where every file stands, read from the folder's own store. */
  async status(): Promise<Outcome<StatusReport>> {
    return this.run<StatusReport>(["folders", "status", this.dir]);
  }

  /** Where every file stands, printed for a person. */
  async statusText(): Promise<Outcome<string>> {
    return this.device().rootText(["folders", "status", this.dir]);
  }

  /** Pauses the directory's sync (`folder-sync/pause-command`). */
  async pause(): Promise<Outcome<PauseReport>> {
    return this.run<PauseReport>([
      "folders",
      "pause",
      this.dir,
      ...this.server(),
    ]);
  }

  /** Lets a paused directory's sync go on (`folder-sync/resume-command`). */
  async resume(): Promise<Outcome<PauseReport>> {
    return this.run<PauseReport>([
      "folders",
      "resume",
      this.dir,
      ...this.server(),
    ]);
  }

  /** Lets the first sync go, or a paused large removal. */
  async confirm(): Promise<
    Outcome<{
      first_sync: boolean;
      deleted: number;
      moved: number;
      unsure: Array<{ path: string; reason: string }>;
      removed: number;
      added: number;
      refused: Array<{ path: string; reason: string }>;
    }>
  > {
    return this.run(["folders", "confirm", this.dir]);
  }

  /** Cancels a paused large removal. */
  async restore(): Promise<
    Outcome<{
      put_back: number;
      not_written_back: FlaggedFile[];
      restored: number;
      pull: PullReport;
    }>
  > {
    return this.run(["folders", "restore", this.dir, ...this.server()]);
  }

  /** Takes the folder off its machine, leaving its files. */
  async remove(): Promise<Outcome<FolderRemovalJson>> {
    return this.run(["folders", "remove", this.dir]);
  }

  /**
   * Binds the directory to the `system.folder` whose settings it follows.
   * Confirms the first sync with `--yes` unless `confirm` is false, which
   * leaves the add to say what the first sync will do and wait.
   */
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

  /** A push that answered with the first sync waiting, not with a sync. */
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

  async pull(): Promise<Outcome<PullReport>> {
    return this.run<PullReport>([
      "folders",
      "pull",
      this.dir,
      ...this.server(),
    ]);
  }

  async push(): Promise<Outcome<PushReport>> {
    return this.device().rootReport<PushReport>(["folders", "push", this.dir]);
  }

  /** A push told to send every new file, however many
   *  (`folder-guards/addition-confirm-flag`). */
  async pushConfirmingAdditions(): Promise<Outcome<PushReport>> {
    return this.device().rootReport<PushReport>([
      "folders",
      "push",
      this.dir,
      "--confirm-additions",
    ]);
  }

  /** A push that sends what the folder holds and pulls nothing. */
  async pushSendOnly(): Promise<Outcome<SendOnlyReport>> {
    return this.device().rootReport<SendOnlyReport>([
      "folders",
      "push",
      this.dir,
      "--send-only",
    ]);
  }

  /** A send-only push, printed for a person. */
  async pushSendOnlyText(): Promise<Outcome<string>> {
    const said = await this.device().rootReportText([
      "folders",
      "push",
      this.dir,
      "--send-only",
    ]);
    return said.ok ? { ok: true, value: said.value.text } : said;
  }

  /** The files the folder keeps whose items its query no longer matches. */
  async unmatched(): Promise<Outcome<{ unmatched: UnmatchedFile[] }>> {
    return this.run(["folders", "unmatched", this.dir]);
  }

  /**
   * Removes them. Without `yes` and without a terminal the command refuses,
   * which is what a fixture without a pty meets.
   */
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

  /** The files the folder keeps because a program might still write to them. */
  async kept(): Promise<Outcome<{ kept: KeptFile[] }>> {
    return this.run(["folders", "kept", this.dir]);
  }

  /** Discards them, confirmed. */
  async discardKept(): Promise<Outcome<KeptDiscard>> {
    return this.run(["folders", "kept", this.dir, "--discard", "--yes"]);
  }

  /** The files whose deletion the folder holds for the person (`folder-files/missing-file-held`). */
  async held(): Promise<Outcome<{ held: HeldFile[] }>> {
    return this.run(["folders", "held", this.dir]);
  }

  /** Trashes the items of these held files, confirmed (`folder-files/missing-file-held-trash`). */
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

  /** Keeps the items of these held files (`folder-files/missing-file-held-keep`). */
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

  /**
   * Has the folders this folder's registry lists forget a directory they
   * remember (`folder-files/forget-remembered`). Without `yes` and without a
   * terminal the command only shows what it would do.
   */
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

  /** `forget`, printed for a person. */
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

  /** A folder command left running, such as one waiting for a watch to let
   *  the folder go, which the caller stops. */
  hold(args: string[], env: NodeJS.ProcessEnv = {}): HeldCommand {
    return this.device().hold(args, "root", env);
  }

  /** A watch left running, which the caller stops. */
  watch(): HeldCommand {
    return this.device().hold(["folders", "watch", this.dir], "root");
  }

  /** A watch left running that prints for a person, not a program. */
  watchText(): HeldCommand {
    return this.device().hold(["folders", "watch", this.dir], "text");
  }

  /**
   * A watch of every folder this folder's machine lists, left running, which
   * the caller stops. It names this folder's server and key, as the person's
   * own server.
   */
  watchEvery(env: NodeJS.ProcessEnv = {}): HeldCommand {
    return this.device().hold(["folders", "watch"], "root", env);
  }

  /** A watch of every folder, printed for a person. */
  watchEveryText(): HeldCommand {
    return this.device().hold(["folders", "watch"], "text");
  }

  /** A pull, printed for a person. */
  async pullText(): Promise<Outcome<string>> {
    return this.device().rootText(["folders", "pull", this.dir]);
  }

  /** A push, printed for a person. */
  async pushText(): Promise<Outcome<string>> {
    const said = await this.pushTextWithExit();
    return said.ok ? { ok: true, value: said.value.text } : said;
  }

  /** A push, printed for a person, with the exit it ended with. */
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
    // A folder command names its directory and finds its own store under
    // `.marfa`, so it runs at the root, with no `--db` at all.
    return this.device().root<T>(args);
  }
}

/** What a folder's removal did (`folder-setup/remove-instance-changed-files`). */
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

/** What a folder's first sync will do, or that it is confirmed (`folder-setup/first-sync-plan`). */
export interface FirstSyncJson {
  waiting: boolean;
  write: number | null;
  send: number | null;
  beside: number | null;
  /** Items whose file is not written, because a file that is not sent is at
   *  the path (`folder-setup/first-sync-plan-left`). */
  left: number | null;
  /** Why the folder could not be read for a plan now, where it could not. */
  unread: string | null;
}

export interface AddedFolder {
  dir: string;
  folder: string;
  first_sync: FirstSyncJson;
}

/** A folder a machine's registry lists (`folder-setup/registry-lists-folders`). */
/** What `folders pause` and `folders resume` answer. */
export interface PauseReport {
  dir: string;
  paused: boolean;
  /** False where the directory was already as the command left it. */
  changed: boolean;
}

export interface RegisteredFolder {
  dir: string;
  folder: string;
  /** Whether the directory's sync is paused (`folder-sync/pause-list`). */
  paused: boolean;
  /** An opaque identity of the directory the folder opened. */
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

/** One item's count, as `marfa device items counts` answers it. */
export interface DeviceCount {
  id: string;
  total: number;
  status_groups?: Record<string, number>;
  held: boolean;
}

function readRevisionArgs(readRevision: string | undefined): string[] {
  return readRevision === undefined ? [] : ["--read-revision", readRevision];
}
