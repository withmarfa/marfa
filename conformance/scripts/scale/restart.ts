/** The first restart follows the seeding, so it also pays for checkpointing a database just written and is recorded on its own. Three are too few for a p95 to mean more than the slowest, so the ceiling's figure is the slowest of the three after it. */
import { restartServer } from "../marfa-server.js";
import { scalar } from "../../src/utils/scale/figures.js";
import { readServerMemory } from "../../src/utils/scale/memory.js";
import { log, Recorder, sleep, stateDir, supervisorPid } from "./context.js";

const WARM_UP_RESTARTS = 1;
const RESTARTS = 3;
const POLL_MS = 10;
const SETTLE_MS = Number(process.env.MARFA_SCALE_SETTLE_MS ?? "30000");

export async function restart(): Promise<void> {
  const recorder = new Recorder("restart");
  const times: number[] = [];
  let first = 0;
  for (let i = 0; i < WARM_UP_RESTARTS + RESTARTS; i++) {
    const started = performance.now();
    await restartServer({ state: stateDir(), pollMs: POLL_MS }, "SIGTERM");
    const took = performance.now() - started;
    log(`restart ${i + 1} took ${Math.round(took)} ms`);
    if (i < WARM_UP_RESTARTS) first = took;
    else times.push(took);
  }
  recorder.add(scalar("server_restart_first", "ms", first));
  recorder.add(
    scalar("server_restart", "ms", Math.max(...times), {
      note: `the slowest of ${times.length} restarts after the first`,
    }),
  );
  await sleep(SETTLE_MS);
  const memory = readServerMemory(supervisorPid());
  recorder.add(scalar("rss_at_rest", "MB", memory.rssMb));
  recorder.finish();
}
