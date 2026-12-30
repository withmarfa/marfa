import { fork, type ChildProcess } from "node:child_process";
import { fileURLToPath } from "node:url";
import type {
  Outcome,
  Refusal,
  ServerAnswer,
  SliceTier,
  Tier,
} from "./protocol.js";
import type { FolderRemovalJson } from "./cli-adapter.js";

export interface BindingItem {
  id: string;
  type: string;
  properties: Record<string, unknown>;
  state: string;
  version: number;
  tags: string[];
  readOnly: boolean;
  readOnlyReason?: string | null;
  updatedAt: string;
  lastActivityAt: string;
}

export interface BindingHydrateReport {
  types: string[];
  tier: SliceTier;
  edgeTypes: string[];
  items: number;
  edges: number;
  pages: number;
  cursor: string;
}

export interface BindingCatchUpReport {
  applied: number;
  skipped: number;
  readOnlyHeld: number;
  cursor: string;
  catalogChanged: boolean;
  tables: {
    whole: number;
    online: number;
    unfilled: number;
    pages: number;
    rows: number;
    failed: number;
    failure?: string | null;
  };
}

export interface BindingDrainVerdict {
  id: string;
  kind: string;
  itemId?: string;
  edgeId?: string;
  verdict?: { verdict: string };
  refusals: number;
  replayed: boolean;
}

export interface BindingDrainReport {
  answered: number;
  held: number;
  undelivered: number;
  unsent: number;
  unmade: number;
  unavailable?: string;
  verdicts: BindingDrainVerdict[];
  stopped?: string;
  unclaimedSources: string[];
  retryAfterSeconds?: number;
}

export interface BindingQueuedWrite {
  id: string;
  kind: string;
  itemId?: string;
  toId?: string;
  edgeId?: string;
  idempotencyKey: string;
  dependsOn: string[];
  follows?: string;
  verdict?: { verdict: string; reason?: string; [field: string]: unknown };
  waiting: boolean;
  body: Record<string, unknown>;
  answer?: string;
  refusals: number;
  seq: number;
  queuedAt: string;
  answeredAfterSeq?: number;
}

export interface BindingItemType {
  id: string;
  label?: string;
  parent?: string;
  version: number;
  revision?: string;
  fields: Array<{ name: string; type: string; declaredBy: string }>;
}

export interface BindingItemDisplay {
  name?: string;
  preview?: string;
}

export interface BindingEdgeType {
  id: string;
  label: string;
  reverseLabel: string;
  cardinality: string;
}

export interface BindingStatus {
  serverOrigin?: string;
  instanceId?: string;
  sliceTypes: string[];
  sliceTier?: SliceTier;
  pinned: string[];
  eventCursor?: string;
  hydration: "never" | "in_progress" | "complete" | "expired";
  items: number;
  edges: number;
  catalogVersion?: number;
  syncedAt?: string;
}

export type BindingChange =
  | {
      kind: "applied";
      event: string;
      itemId?: string;
      edgeId?: string;
      cursor: string;
    }
  | { kind: "catalogChanged"; cursor: string }
  | { kind: "serverUnreachable"; reason: string; cursor: string }
  | { kind: "serverReachable"; cursor: string }
  | { kind: "queueDrained"; report: BindingDrainReport; cursor: string }
  | { kind: "queueNotDrained"; code: string; reason: string; cursor: string }
  | { kind: "saved"; dataVersion: number; cursor: string }
  | { kind: "watchFailed"; code: string; reason: string; cursor: string }
  | { kind: "tableFilled"; itemId: string; table: string; cursor: string };

export interface BindingError {
  code?: string;
  message: string;
  [field: string]: unknown;
}

export interface ClockWait {
  askedMs: number;
  leftMs: number | null;
}

export interface BindingDraft {
  type: string;
  id?: string;
  properties?: Record<string, unknown>;
  tags?: string[];
  tier?: Tier;
  source?: string;
  sourceId?: string;
  edges?: Record<string, string[]>;
}

export interface BindingTrashTaken {
  id: string;
  type: string;
  version: number;
}

export interface BindingTrashPreview {
  items: Array<
    BindingTrashTaken & {
      takes: BindingTrashTaken[];
      count: number;
      truncated: boolean;
    }
  >;
  count: number;
  digest: string;
}

export interface BindingTrashReport {
  settled: boolean;
  behind?: string;
}

export interface BindingDeviceOptions {
  module: string;
  store: string;
  url?: string;
  key?: string;
  reader?: boolean;
  registry?: string;
  env?: NodeJS.ProcessEnv;
}

export interface ListenerOptions {
  toldUnreachable?: boolean;
  slowMs?: number;
  throwAt?: number;
  openOnEnd?: { path: string; url?: string; key?: string };
}

export interface OpenAttempt {
  opened: boolean;
  handle?: "writer" | "reader";
  error?: BindingError;
}

const MAIN = "main";

const HOST = fileURLToPath(new URL("./binding-host.mjs", import.meta.url));

export class Call<T> implements PromiseLike<Outcome<T>> {
  private ended = false;
  private readonly outcome: Promise<Outcome<T>>;

  constructor(
    readonly method: string,
    started: Promise<Outcome<T>>,
  ) {
    this.outcome = started.then((outcome) => {
      this.ended = true;
      return outcome;
    });
    // A call a fixture started and never awaited, because it failed first,
    // is not a second failure when the host ends under it.
    this.outcome.catch(() => {});
  }

  get settled(): boolean {
    return this.ended;
  }

  then<R1 = Outcome<T>, R2 = never>(
    onfulfilled?: ((value: Outcome<T>) => R1 | PromiseLike<R1>) | null,
    onrejected?: ((reason: unknown) => R2 | PromiseLike<R2>) | null,
  ): PromiseLike<R1 | R2> {
    return this.outcome.then(onfulfilled, onrejected);
  }
}

export class StopHandle {
  constructor(
    private readonly device: BindingDevice,
    readonly name: string,
  ) {}

  async raise(): Promise<void> {
    await this.device.request({
      op: "stop",
      name: this.name,
      action: "raise",
    });
  }
}

export class Subscription<T extends { kind: string } = BindingChange> {
  readonly changes: T[] = [];
  readonly afterEnd: T[] = [];
  readonly ended: Promise<BindingError | null>;
  endings = 0;
  openedOnEnd: OpenAttempt | undefined;
  private resolveEnded: (error: BindingError | null) => void = () => {};
  private over = false;

  constructor(
    private readonly device: BindingDevice,
    readonly name: string,
  ) {
    this.ended = new Promise((resolve) => {
      this.resolveEnded = (error) => {
        this.over = true;
        resolve(error);
      };
    });
  }

  get kinds(): string[] {
    return this.changes.map((change) => change.kind);
  }

  get isOver(): boolean {
    return this.over;
  }

  /** @internal */
  told(change: T): void {
    (this.over ? this.afterEnd : this.changes).push(change);
  }

  /** @internal */
  end(error: BindingError | null, opened?: OpenAttempt): void {
    this.endings += 1;
    this.openedOnEnd ??= opened;
    this.resolveEnded(error);
  }

  async stop(): Promise<BindingError | null> {
    if (!this.over) {
      await this.device.request({ op: "unsubscribe", name: this.name });
    }
    return this.ended;
  }
}

type Reply =
  | { id: number; ok: true; value: unknown }
  | { id: number; ok: false; error: BindingError };

type FromHost =
  | Reply
  | { event: "change"; name: string; change: BindingChange }
  | { event: "folder-change"; name: string; change: BindingFolderEvent }
  | {
      event: "end";
      name: string;
      error: BindingError | null;
      opened?: OpenAttempt;
    };

const CLOSE_WAIT_MS = 5_000;

export class BindingDevice {
  private readonly pending = new Map<
    number,
    { resolve: (reply: Reply) => void; reject: (error: Error) => void }
  >();
  private readonly subscriptions = new Map<string, Subscription>();
  private readonly folderSubscriptions = new Map<
    string,
    Subscription<BindingFolderEvent>
  >();
  private next = 0;
  private numbered = 0;
  private errors = "";
  private gone: Error | undefined;
  private readonly exited: Promise<void>;

  private constructor(
    private readonly child: ChildProcess,
    readonly store: string,
  ) {
    child.on("message", (message: FromHost) => {
      this.received(message);
    });
    child.stderr?.on("data", (chunk: Buffer) => {
      this.errors += chunk.toString("utf8");
    });
    this.exited = new Promise((resolve) => {
      child.once("exit", (code, signal) => {
        this.gone = new Error(
          `the binding host ended (${signal ?? String(code)}) with calls unanswered. What it printed to stderr: ${this.errors}`,
        );
        for (const waiting of this.pending.values()) {
          waiting.reject(this.gone);
        }
        this.pending.clear();
        for (const subscription of [
          ...this.subscriptions.values(),
          ...this.folderSubscriptions.values(),
        ]) {
          if (!subscription.isOver) {
            subscription.end({
              message: this.gone.message,
              code: "host_ended",
            });
          }
        }
        this.subscriptions.clear();
        resolve();
      });
    });
  }

  static async start(options: BindingDeviceOptions): Promise<BindingDevice> {
    const child = fork(HOST, [], {
      env: {
        ...process.env,
        MARFA_DEVICE_MODULE: options.module,
        ...(options.registry === undefined
          ? {}
          : { MARFA_FOLDER_REGISTRY: options.registry }),
        ...options.env,
      },
      execArgv: ["--expose-gc"],
      stdio: ["ignore", "inherit", "pipe", "ipc"],
    });
    const device = new BindingDevice(child, options.store);
    const opened = await device.request({
      op: "open",
      handle: MAIN,
      path: options.store,
      url: options.url,
      key: options.key,
      reader: options.reader,
    });
    if (!opened.ok) {
      await device.close();
      throw new Error(
        `the binding could not open ${options.store}: ${JSON.stringify(opened.error)}`,
      );
    }
    return device;
  }

  get stderr(): string {
    return this.errors;
  }

  private received(message: FromHost): void {
    if ("event" in message) {
      if (message.event === "folder-change") {
        this.folderSubscriptions.get(message.name)?.told(message.change);
      } else if (message.event === "change") {
        this.subscriptions.get(message.name)?.told(message.change);
      } else {
        (
          this.subscriptions.get(message.name) ??
          this.folderSubscriptions.get(message.name)
        )?.end(message.error, message.opened);
      }
      return;
    }
    const waiting = this.pending.get(message.id);
    this.pending.delete(message.id);
    waiting?.resolve(message);
  }

  /** @internal */
  request(message: Record<string, unknown>): Promise<Reply> {
    if (this.gone !== undefined) return Promise.reject(this.gone);
    const id = this.next++;
    return new Promise((resolve, reject) => {
      this.pending.set(id, { resolve, reject });
      this.child.send({ ...message, id }, (error) => {
        if (error !== null) {
          this.pending.delete(id);
          reject(error);
        }
      });
    });
  }

  call<T>(method: string, ...args: unknown[]): Call<T> {
    return new Call(
      method,
      this.request({ op: "call", handle: MAIN, method, args }).then(
        (reply): Outcome<T> =>
          reply.ok
            ? { ok: true, value: reply.value as T }
            : { ok: false, refusal: refusalOf(reply.error) },
      ),
    );
  }

  async probeReentry(action: "start" | "answers" | "stop"): Promise<{
    hydrationError?: string;
    catchUpError?: string;
  } | null> {
    const reply = await this.request({ op: "reentry", action, handle: MAIN });
    if (!reply.ok) throw new Error(JSON.stringify(reply.error));
    return reply.value as {
      hydrationError?: string;
      catchUpError?: string;
    } | null;
  }

  listFolders(): Call<Array<{ dir: string; folder: string }>> {
    return this.folderCall("list");
  }

  remembering(dir: string): Call<BindingRemembered> {
    return this.folderCall("remembering", dir);
  }

  forgetRemembered(remembered: BindingRemembered): Call<BindingForgotten> {
    return this.folderCall("forgetRemembered", remembered);
  }

  folder(dir: string): BindingFolder {
    return new BindingFolder(this, dir);
  }

  folderCall<T>(method: string, ...args: unknown[]): Call<T> {
    return new Call(
      method,
      this.request({ op: "folder-call", method, args }).then(
        (reply): Outcome<T> =>
          reply.ok
            ? { ok: true, value: reply.value as T }
            : { ok: false, refusal: refusalOf(reply.error) },
      ),
    );
  }

  async folderWatch(
    dir: string,
  ): Promise<Outcome<Subscription<BindingFolderEvent>>> {
    const name = `folder-${String(this.numbered++)}`;
    const subscription = new Subscription<BindingFolderEvent>(this, name);
    this.folderSubscriptions.set(name, subscription);
    const started = await this.request({ op: "folder-watch", name, dir });
    if (!started.ok) {
      this.folderSubscriptions.delete(name);
      return { ok: false, refusal: refusalOf(started.error) };
    }
    return { ok: true, value: subscription };
  }

  async newStop(): Promise<StopHandle> {
    const name = `stop-${String(this.numbered++)}`;
    await this.request({ op: "stop", name, action: "new" });
    return new StopHandle(this, name);
  }

  private async start(
    kind: "follow" | "watch",
    options: ListenerOptions,
  ): Promise<Outcome<Subscription>> {
    const name = `${kind}-${String(this.numbered++)}`;
    const subscription = new Subscription(this, name);
    this.subscriptions.set(name, subscription);
    const started = await this.request({
      op: "subscribe",
      handle: MAIN,
      name,
      kind,
      ...options,
    });
    if (!started.ok) {
      this.subscriptions.delete(name);
      return { ok: false, refusal: refusalOf(started.error) };
    }
    return { ok: true, value: subscription };
  }

  private async subscribe(
    kind: "follow" | "watch",
    options: ListenerOptions,
  ): Promise<Subscription> {
    const started = await this.start(kind, options);
    if (!started.ok) {
      throw new Error(
        `${kind} did not start: ${JSON.stringify(started.refusal)}`,
      );
    }
    return started.value;
  }

  follow(options: { toldUnreachable?: boolean } = {}): Promise<Subscription> {
    return this.subscribe("follow", options);
  }

  watch(options: ListenerOptions = {}): Promise<Subscription> {
    return this.subscribe("watch", options);
  }

  tryWatch(options: ListenerOptions = {}): Promise<Outcome<Subscription>> {
    return this.start("watch", options);
  }

  async forget(): Promise<void> {
    await this.request({ op: "forget", handle: MAIN });
  }

  async replaceRefused(url?: string, key?: string): Promise<Outcome<null>> {
    const reply = await this.request({
      op: "replace-refused",
      handle: MAIN,
      path: this.store,
      url,
      key,
    });
    return reply.ok
      ? { ok: true, value: null }
      : { ok: false, refusal: refusalOf(reply.error) };
  }

  /** Call `forget` first, or the binding's own core holds the store. */
  async readUnsent(path: string = this.store): Promise<
    Outcome<{
      writes: {
        id: string;
        kind: string;
        itemId?: string;
        body: string;
        verdict?: string;
      }[];
      confirmation: string;
    }>
  > {
    const reply = await this.request({ op: "read-unsent", path });
    return reply.ok
      ? {
          ok: true,
          value: reply.value as {
            writes: {
              id: string;
              kind: string;
              itemId?: string;
              body: string;
              verdict?: string;
            }[];
            confirmation: string;
          },
        }
      : { ok: false, refusal: refusalOf(reply.error) };
  }

  /** Call `forget` first, or the binding's own core holds the store. */
  async removeStore(confirmation: string): Promise<Outcome<null>> {
    const reply = await this.request({
      op: "remove-store",
      path: this.store,
      confirmation,
    });
    return reply.ok
      ? { ok: true, value: null }
      : { ok: false, refusal: refusalOf(reply.error) };
  }

  /** Call `forget` first. */
  async removeStoreLosingAll(): Promise<Outcome<null>> {
    const reply = await this.request({
      op: "remove-store-all",
      path: this.store,
    });
    return reply.ok
      ? { ok: true, value: null }
      : { ok: false, refusal: refusalOf(reply.error) };
  }

  async tryOpen(url?: string, key?: string): Promise<OpenAttempt> {
    const reply = await this.request({
      op: "try-open",
      path: this.store,
      url,
      key,
    });
    if (!reply.ok) throw new Error(JSON.stringify(reply.error));
    return reply.value as OpenAttempt;
  }

  hydrate(
    types: string[],
    tier: SliceTier = "library",
    stop?: StopHandle,
  ): Call<BindingHydrateReport> {
    return this.call(
      "hydrate",
      types,
      tier,
      ...(stop === undefined ? [] : [{ $stop: stop.name }]),
    );
  }

  refill(stop?: StopHandle): Call<BindingHydrateReport> {
    return this.call(
      "refill",
      ...(stop === undefined ? [] : [{ $stop: stop.name }]),
    );
  }

  catchUp(stop?: StopHandle): Call<BindingCatchUpReport> {
    return this.call(
      "catchUp",
      ...(stop === undefined ? [] : [{ $stop: stop.name }]),
    );
  }

  drain(stop?: StopHandle): Call<BindingDrainReport> {
    return this.call(
      "drain",
      ...(stop === undefined ? [] : [{ $stop: stop.name }]),
    );
  }

  queue(): Call<BindingQueuedWrite[]> {
    return this.call("queue");
  }

  status(): Call<BindingStatus> {
    return this.call("status");
  }

  get(id: string): Call<BindingItem | null> {
    return this.call("get", id);
  }

  dataVersion(): Call<number> {
    return this.call("dataVersion");
  }

  itemTypes(): Call<BindingItemType[]> {
    return this.call("itemTypes");
  }

  itemDisplays(
    items: { type: string; properties: Record<string, unknown>; id?: string }[],
  ): Call<BindingItemDisplay[]> {
    return this.call("itemDisplays", items);
  }

  edgeTypes(): Call<BindingEdgeType[]> {
    return this.call("edgeTypes");
  }

  updateItem(
    id: string,
    edit: { properties: Record<string, unknown>; baseVersion?: number },
  ): Call<BindingQueuedWrite> {
    return this.call("updateItem", id, edit);
  }

  updateEdge(
    id: string,
    edit: {
      properties: Record<string, unknown>;
      baseVersion?: number;
      moves?: { end: "from" | "to"; to: string };
    },
  ): Call<BindingQueuedWrite> {
    return this.call("updateEdge", id, edit);
  }

  edgesFrom(id: string): Call<{ id: string }[]> {
    return this.call("edgesFrom", id);
  }

  pin(id: string): Call<{ pinned: boolean; wasPinned: boolean }> {
    return this.call("pin", id);
  }

  createItem(draft: BindingDraft): Call<BindingQueuedWrite> {
    return this.call("createItem", draft);
  }

  deleteItem(id: string): Call<BindingQueuedWrite> {
    return this.call("deleteItem", id);
  }

  trashNamedItem(id: string): Call<BindingQueuedWrite> {
    return this.call("trashNamedItem", id);
  }

  release(id: string): Call<boolean> {
    return this.call("release", id);
  }

  previewTrash(ids: string[]): Call<BindingTrashPreview> {
    return this.call("previewTrash", ids);
  }

  trashItems(preview: BindingTrashPreview): Call<BindingTrashReport> {
    return this.call("trashItems", preview);
  }

  purgeItem(id: string): Call<null> {
    return this.call("purgeItem", id);
  }

  /** A folder's settings change, which only the debug build offers. */
  async changeFolder(
    id: string,
    changes: Record<string, unknown>,
    version: number,
  ): Promise<Outcome<null>> {
    const reply = await this.request({
      op: "change-folder",
      handle: MAIN,
      item: id,
      changes,
      version,
    });
    return reply.ok
      ? { ok: true, value: null }
      : { ok: false, refusal: refusalOf(reply.error) };
  }

  withdraw(id: string): Call<string[]> {
    return this.call("withdraw", id);
  }

  discard(id: string): Call<boolean> {
    return this.call("discard", id);
  }

  takeAnswered(): Call<BindingQueuedWrite[]> {
    return this.call("takeAnswered");
  }

  forgetAnswered(): Call<number> {
    return this.call("forgetAnswered");
  }

  addTag(id: string, tag: string): Call<BindingQueuedWrite> {
    return this.call("addTag", id, tag);
  }

  readonly hooks = {
    hold: async (point: string): Promise<void> => {
      this.armed.add(point);
      await this.control("hook", "hold", point);
    },
    fail: async (point: string, on = true): Promise<void> => {
      await this.control("hook", "fail", point, on);
    },
    release: async (point: string): Promise<void> => {
      await this.control("hook", "release", point);
    },
    reached: async (point: string): Promise<number> =>
      (await this.control("hook", "reached", point)) as number,
    waiting: async (point: string): Promise<number> =>
      (await this.control("hook", "waiting", point)) as number,
  };

  readonly clock = {
    manual: async (on = true): Promise<void> => {
      await this.control("clock", "manual", on);
    },
    advance: async (ms: number): Promise<void> => {
      await this.control("clock", "advance", ms);
    },
    waits: async (): Promise<ClockWait[]> =>
      (await this.control("clock", "waits")) as ClockWait[],
  };

  async fault(fault: string | null): Promise<void> {
    const reply = await this.request({ op: "fault", fault });
    if (!reply.ok) {
      throw new Error(`fault failed: ${JSON.stringify(reply.error)}`);
    }
  }

  private async control(
    op: "hook" | "clock",
    name: string,
    argument?: unknown,
    second?: unknown,
  ): Promise<unknown> {
    const reply = await this.request(
      op === "hook"
        ? { op, name, point: argument, arg: second }
        : { op, name, arg: argument },
    );
    if (!reply.ok) {
      throw new Error(`${op} ${name} failed: ${JSON.stringify(reply.error)}`);
    }
    return reply.value;
  }

  async close(): Promise<void> {
    if (this.gone !== undefined) return;
    // The deadline starts first: a subscription held at a point, or a call
    // that never answers, must not keep the host alive.
    const killed = setTimeout(() => {
      this.child.kill("SIGKILL");
    }, CLOSE_WAIT_MS);
    try {
      await this.releaseHolds();
      const subscriptions = [
        ...this.subscriptions.values(),
        ...this.folderSubscriptions.values(),
      ];
      await Promise.all(
        subscriptions.map(async (subscription) => {
          await subscription.stop().catch(() => null);
        }),
      );
      this.child.send({ op: "exit", id: -1 }, () => {});
      await this.exited;
    } finally {
      clearTimeout(killed);
    }
  }

  private readonly armed = new Set<string>();

  private async releaseHolds(): Promise<void> {
    await Promise.all(
      [...this.armed].map((point) => this.hooks.release(point).catch(() => {})),
    );
  }
}

function refusalOf(error: BindingError): Refusal {
  const local = (error.local as { code?: unknown } | undefined)?.code;
  const answered = error.server as
    { status?: unknown; code?: unknown; details?: unknown } | undefined;
  const server: ServerAnswer | null =
    answered && typeof answered.status === "number"
      ? {
          status: answered.status,
          code: typeof answered.code === "string" ? answered.code : null,
          details: answered.details ?? null,
        }
      : null;
  return {
    code: typeof error.code === "string" ? error.code : "unclassified",
    local: typeof local === "string" ? local : null,
    server,
    raw: JSON.stringify(error),
  };
}

export interface BindingFolderScan {
  created: number;
  updated: number;
  renamed: number;
  unchanged: number;
  waiting: number;
  missing: number;
  deleted: number;
  skipped: number;
  movedAway: number;
  paused: number;
  pausedAdditions: number;
  heldOutside: number;
  trashed: string[];
  rootGone?: string;
  lookupRefused?: string;
}

export interface BindingFolderPull {
  written: number;
  rewritten: number;
  moved: number;
  unchanged: number;
  skipped: number;
  removed: number;
  purged: number;
  kept: number;
  unwritten: number;
  busy: number;
  absent: number;
  unplaced: number;
  unmatched: number;
  paused: number;
  rootGone?: string;
}

export interface BindingFolderPass {
  settings: {
    sent: boolean;
    written: boolean;
    flagged?: string;
    unwritten?: string;
  };
  scan: BindingFolderScan;
  drain: BindingDrainReport;
  gaveWay: number;
  pull?: BindingFolderPull;
  flagged: Array<{ path: string; flag: string; reason: string; item?: string }>;
}

export interface BindingFolderStatus {
  files: Array<{
    path: string;
    itemId?: string;
    state: string;
    waits: string[];
    flag?: string;
    reason?: string;
  }>;
  directories: Array<{ path: string; flag: string; reason: string }>;
  paused: {
    disk: number;
    pull: number;
    additions: number;
    outsideQuery: number;
  };
  toConfirm: Array<{
    kind: "removals" | "additions";
    count: number;
    gone: number;
    takenAway: number;
    digest: string;
  }>;
  firstSync?: {
    plan?: { write: number; send: number; beside: number; left: number };
  };
}

export type BindingFolderSync =
  | {
      kind: "waiting";
      plan: { write: number; send: number; beside: number; left: number };
    }
  | {
      kind: "done";
      sync: {
        hydrated?: BindingHydrateReport;
        catchUpError?: BindingError;
        pass: BindingFolderPass;
      };
    };

export type BindingFolderEvent =
  | { kind: "watching"; dir: string }
  | { kind: "passed"; pass: BindingFolderPass }
  | { kind: "retrying"; error: BindingError; waitMs: number }
  | { kind: "unreachable" | "waiting"; reason: string }
  | { kind: "watcherFailed"; message: string }
  | {
      kind:
        | "reachable"
        | "handedOver"
        | "takenBack"
        | "watchedAgain"
        | "heldElsewhere"
        | "paused"
        | "removed"
        | "unlisted";
    };

export interface BindingRemembered {
  dir: string;
  listed: boolean;
  folders: Array<{
    dir: string;
    folder: string;
    store: string;
    held: Array<{
      path: string;
      item: string;
      missingSince: string;
      reason: string;
      stillWaitsOn: string[];
    }>;
  }>;
  notRead: Array<{ dir: string; reason: string }>;
  alike: string[];
}

export interface BindingForgotten {
  dir: string;
  listed: boolean;
  forgotten: Array<{
    dir: string;
    folder: string;
    released: string[];
    stillHeld: Array<{ path: string; stillWaitsOn: string[] }>;
    notReleased: string[];
  }>;
  notChanged: Array<{ dir: string; reason: string }>;
}

export interface BindingHeldSettled {
  trashed: string[];
  gone: string[];
  moved: string[];
  kept: string[];
  writtenBack: string[];
  notWrittenBack: Array<{ path: string; flag: string; reason: string }>;
  notSettled: Array<{ path: string; reason: string }>;
}

export interface BindingConflictsSettled {
  settled: Array<{ path: string; kept?: string; waits?: string }>;
  notSettled: Array<{ path: string; reason: string }>;
}

export interface BindingKeptFile {
  path: string;
  from: string;
  writers: "open" | "unknown" | "not_looked";
  until?: string;
  reason: string;
  stoppedDiscard: boolean;
}

export class BindingFolder {
  constructor(
    readonly device: BindingDevice,
    readonly dir: string,
  ) {}

  add(folder: string): Call<{ dir: string; folder: string }> {
    return this.device.folderCall("add", this.dir, folder);
  }
  status(): Call<BindingFolderStatus> {
    return this.device.folderCall("status", this.dir);
  }
  sync(): Call<BindingFolderSync> {
    return this.device.folderCall("sync", this.dir);
  }
  confirmFirstSync(): Call<boolean> {
    return this.device.folderCall("confirmFirstSync", this.dir);
  }
  confirm(
    kind: "removals" | "additions" | "every" = "every",
    digest?: string,
  ): Call<{
    deleted: number;
    moved: number;
    removed: number;
    added: number;
    unsure: Array<{ path: string; reason: string }>;
    refused: Array<{ path: string; reason: string }>;
  }> {
    return this.device.folderCall("confirm", this.dir, kind, digest);
  }
  restore(): Call<{
    putBack: number;
    moved: Array<{ path: string; reason: string }>;
    unsure: Array<{ path: string; reason: string }>;
    restored: number;
    pull: BindingFolderPull;
  }> {
    return this.device.folderCall("restore", this.dir);
  }
  remove(): Call<FolderRemovalJson> {
    return this.device.folderCall("remove", this.dir);
  }
  removeUnmatched(paths: string[]): Call<{
    removed: Array<{ path: string; itemId?: string }>;
    kept: Array<{ path: string; itemId?: string; reason: string }>;
    ended: number;
  }> {
    return this.device.folderCall("removeUnmatched", this.dir, paths);
  }
  kept(): Call<BindingKeptFile[]> {
    return this.device.folderCall("kept", this.dir);
  }
  discardKept(): Call<{
    discarded: string[];
    putBack: string[];
    kept: BindingKeptFile[];
  }> {
    return this.device.folderCall("discardKept", this.dir);
  }
  held(): Call<
    Array<{ path: string; item: string; missingSince: string; reason: string }>
  > {
    return this.device.folderCall("held", this.dir);
  }
  trashHeld(paths: string[]): Call<BindingHeldSettled> {
    return this.device.folderCall("trashHeld", this.dir, paths);
  }
  keepHeld(paths: string[], writeBack: boolean): Call<BindingHeldSettled> {
    return this.device.folderCall("keepHeld", this.dir, paths, writeBack);
  }
  conflicts(): Call<Array<{ path: string; item: string; reason: string }>> {
    return this.device.folderCall("conflicts", this.dir);
  }
  settleConflicts(
    paths: string[],
    text: "item" | "file",
  ): Call<BindingConflictsSettled> {
    return this.device.folderCall("settleConflicts", this.dir, paths, text);
  }
  pause(): Call<boolean> {
    return this.device.folderCall("pause", this.dir);
  }
  resume(): Call<boolean> {
    return this.device.folderCall("resume", this.dir);
  }
  testOpen(): Call<void> {
    return this.device.folderCall("testOpen", this.dir);
  }
  testClose(): Call<void> {
    return this.device.folderCall("testClose");
  }
  testPull(): Call<BindingFolderPull> {
    return this.device.folderCall("testPull");
  }
  testHydrate(): Call<BindingHydrateReport> {
    return this.device.folderCall("testHydrate");
  }
  testScan(): Call<BindingFolderScan> {
    return this.device.folderCall("testScan");
  }
  testDrain(): Call<{
    drain: BindingDrainReport;
    gaveWay: number;
  }> {
    return this.device.folderCall("testDrain");
  }
  testCatchUp(): Call<{
    caughtUp?: BindingCatchUpReport;
    hydrated?: BindingHydrateReport;
  }> {
    return this.device.folderCall("testCatchUp");
  }
  testSubmitSettingsFile(): Call<BindingFolderPass["settings"]> {
    return this.device.folderCall("testSubmitSettingsFile");
  }
  tryWatch(): Promise<Outcome<Subscription<BindingFolderEvent>>> {
    return this.device.folderWatch(this.dir);
  }
  async watch(): Promise<Subscription<BindingFolderEvent>> {
    const started = await this.tryWatch();
    if (!started.ok) throw new Error(JSON.stringify(started.refusal));
    return started.value;
  }
}
