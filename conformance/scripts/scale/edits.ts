import { appendFileSync } from "node:fs";
import { resolve } from "node:path";
import {
  matchArrivals,
  type Reading,
  type Written,
} from "../../src/utils/scale/arrivals.js";
import { CpuMeter } from "../../src/utils/scale/cpu.js";
import { distribution, scalar } from "../../src/utils/scale/figures.js";
import { editPollPath } from "../../src/utils/scale/folder-figures.js";
import {
  api,
  connect,
  log,
  ok,
  sleep,
  type Connection,
  type Recorder,
} from "./context.js";
import {
  cliEnv,
  HeldProcess,
  readTree,
  type ProcessReading,
} from "./processes.js";

export const SPACING_MS = 4_000;
const POLL_MS = 250;
/** Of one second's processor time: a watch at rest uses about 0.01. */
const AT_REST_CPU_S = 0.1;
const MARKER = /edit\d+z[0-9a-f]+/g;

export interface WatchedFolder {
  dir: string;
  source: string;
  key: string;
  registry: string;
  pathOf: (position: number) => string;
}

export interface EditFigures {
  toServer: string;
  cpu: string;
}

export function messageOf(error: unknown): string {
  return String(error instanceof Error ? error.message : error);
}

export function recordNoEdits(
  recorder: Recorder,
  figures: EditFigures,
  error: unknown,
): void {
  recorder.add(
    distribution(figures.toServer, "ms", [], {
      errors: 1,
      note: messageOf(error),
    }),
  );
}

/** A running `marfa folders watch`, and a poll of the server that sees the edits it sends. */
export class EditedWatch {
  private readonly readings: Reading[] = [];
  private readonly written: Written[] = [];
  private readonly meter = new CpuMeter();
  private polling = true;
  private pollFailures = 0;
  private counter = 0;
  private readonly poller: Promise<void>;
  private readonly held: HeldProcess;

  constructor(private readonly folder: WatchedFolder) {
    this.poller = this.poll({ ...connect(), key: folder.key });
    this.held = HeldProcess.start(
      ["folders", "watch", folder.dir],
      cliEnv({ key: folder.key, registry: folder.registry }),
      () => undefined,
    );
  }

  private async poll(connection: Connection): Promise<void> {
    while (this.polling) {
      // Taken before the request is sent, so the time the page takes to come
      // back is never added to an edit's latency.
      const seenAt = performance.now();
      const answer = await api(
        "GET",
        editPollPath(this.folder.source),
        undefined,
        connection,
      );
      if (ok(answer)) {
        const found = answer.text.match(MARKER);
        if (found !== null) {
          this.readings.push({ text: [...new Set(found)].join(" "), seenAt });
        }
      } else {
        this.pollFailures++;
      }
      await sleep(POLL_MS);
    }
  }

  private append(position: number): Written {
    const marker = `edit${this.counter++}z${Math.random().toString(16).slice(2, 8)}`;
    appendFileSync(
      resolve(this.folder.dir, this.folder.pathOf(position)),
      `\nEdited ${marker}.\n`,
    );
    return { marker, wroteAt: performance.now() };
  }

  stillWatching(): void {
    if (!this.held.running) {
      throw new Error(
        `the watch ended with ${this.held.exitCode}: ${this.held.stderr.slice(-300)}`,
      );
    }
  }

  tree(): ProcessReading[] {
    return readTree(this.held.pid);
  }

  /** Not counted: the first edit may be found by the watch's own first pass over the folder, and a second, written after the first has arrived, can only come from the live watch. */
  async warmUp(limitMs: number): Promise<void> {
    const begun = performance.now();
    for (let warm = 0; warm < 2; warm++) {
      if (!(await this.arrive([this.append(1)], limitMs))) {
        throw new Error("the watch sent no edit within its start-up limit");
      }
    }
    log(
      `the watch is live after ${((performance.now() - begun) / 1000).toFixed(1)} s`,
    );
  }

  edit(position: number): Written {
    this.stillWatching();
    const change = this.append(position);
    this.written.push(change);
    return change;
  }

  get edits(): number {
    return this.written.length;
  }

  private cpuSeconds(): number {
    return this.tree().reduce((sum, p) => sum + p.cpuSeconds, 0);
  }

  readCpu(): void {
    this.meter.read(new Map(this.tree().map((p) => [p.pid, p.cpuSeconds])));
  }

  private async arrive(
    changes: readonly Written[],
    limitMs: number,
  ): Promise<boolean> {
    const waited = performance.now();
    const arrived = () =>
      matchArrivals(changes, this.readings).missing.length === 0;
    while (!arrived() && performance.now() - waited < limitMs) {
      this.stillWatching();
      await sleep(POLL_MS);
    }
    return arrived();
  }

  /** Until the watch has done its work on the last edit, or the limit passes. That work goes on after the edit has arrived, and would delay the next one. */
  async rest(limitMs: number): Promise<void> {
    const waited = performance.now();
    let before = this.cpuSeconds();
    while (performance.now() - waited < limitMs) {
      await sleep(1_000);
      this.stillWatching();
      const now = this.cpuSeconds();
      if (now - before < AT_REST_CPU_S) return;
      before = now;
    }
  }

  /** Waits for the changes named, or for every edit so far, and goes on without one that takes longer than the limit: `record` counts it. */
  async settle(
    limitMs: number,
    changes: readonly Written[] = this.written,
  ): Promise<void> {
    await this.arrive(changes, limitMs);
  }

  record(recorder: Recorder, figures: EditFigures, limited?: string): void {
    const edits = this.written.length;
    const noteOf = (...parts: (string | undefined)[]) => {
      const kept = parts.filter((part) => part !== undefined);
      return kept.length === 0 ? {} : { note: kept.join("; ") };
    };
    recorder.add(
      scalar(
        figures.cpu,
        "s",
        this.meter.usedSinceFirstRead() / edits,
        noteOf(
          `CPU seconds for one edit, over ${edits} edits, on ${process.platform}`,
          limited,
        ),
      ),
    );
    const { latenciesMs, missing } = matchArrivals(this.written, this.readings);
    recorder.add(
      distribution(figures.toServer, "ms", latenciesMs, {
        errors: missing.length + (this.pollFailures > 5 ? 1 : 0),
        ...noteOf(
          missing.length > 0
            ? `${missing.length} of ${edits} edits never reached the server`
            : undefined,
          limited,
        ),
      }),
    );
  }

  async stopPolling(): Promise<void> {
    this.polling = false;
    await this.poller;
  }

  async stop(): Promise<void> {
    await this.stopPolling();
    await this.held.stop();
  }
}
