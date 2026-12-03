import { Worker } from "node:worker_threads";

/** The shortest pause that may have let a folder watch read the file: its 250 ms settle window less 20 ms, because a file system's clock can stamp a change up to a tick early. */
const NEVER_SETTLED_MS = 230;

/**
 * Appends from a thread of its own, so a pause in the test's event loop cannot leave the file unchanged for as long as a watch waits.
 * A stalled thread can still let a watch rightly send it, so ask `neverSettled` once the writer stopped.
 */
export interface SteadyWriter {
  /** Settles once the first append is done, so a watch started afterward never sees the file before it began to change. */
  started: Promise<void>;
  longestPause(): number;
  neverSettled(): boolean;
  stop(): Promise<void>;
}

const SOURCE = `
const { appendFileSync, statSync } = require("node:fs");
const { parentPort, workerData } = require("node:worker_threads");
const { path, every, shared } = workerData;
const state = new Int32Array(shared);
const sleeper = new Int32Array(new SharedArrayBuffer(4));
let last;
let written = 0;
while (Atomics.load(state, 0) === 0) {
  written += 1;
  appendFileSync(path, Buffer.alloc(1024, written % 256));
  const changed = statSync(path, { bigint: true }).ctimeNs;
  if (last === undefined) {
    parentPort.postMessage("started");
  } else {
    const pause = Number((changed - last) / 1000000n);
    if (pause > Atomics.load(state, 1)) Atomics.store(state, 1, pause);
  }
  last = changed;
  Atomics.wait(sleeper, 0, 0, every);
}
if (last !== undefined) {
  const pause = Number((BigInt(Date.now()) * 1000000n - last) / 1000000n);
  if (pause > Atomics.load(state, 1)) Atomics.store(state, 1, pause);
}
`;

export function writeSteadily(path: string, everyMs: number): SteadyWriter {
  const shared = new SharedArrayBuffer(8);
  const state = new Int32Array(shared);
  const worker = new Worker(SOURCE, {
    eval: true,
    workerData: { path, every: everyMs, shared },
  });
  let failure: unknown;
  worker.once("error", (error: unknown) => {
    failure = error;
  });
  const exited = new Promise<void>((resolve) =>
    worker.once("exit", () => resolve()),
  );
  const started = new Promise<void>((resolve) => {
    worker.once("message", () => resolve());
    worker.once("exit", () => resolve());
  });
  const longestPause = () => Atomics.load(state, 1);
  return {
    started,
    longestPause,
    neverSettled: () => longestPause() < NEVER_SETTLED_MS,
    async stop() {
      Atomics.store(state, 0, 1);
      await exited;
      if (failure !== undefined) throw failure as Error;
    },
  };
}
