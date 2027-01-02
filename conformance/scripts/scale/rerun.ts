import { settleRerun, worthRunningAgain } from "../../src/utils/scale/rerun.js";
import {
  dropFirstRunAside,
  log,
  readFragment,
  setFirstRunAside,
  writeFragment,
} from "./context.js";

/** Steps that can be measured twice on the one server: read-only, or leaving nothing the second run counts. */
const RERUN_AFTER_A_TIME_MISS = new Set([
  "restart",
  "reads",
  "device",
  "folder",
  "collection",
]);

export async function runStep(
  name: string,
  step: (attempt: number) => Promise<void> | void,
): Promise<void> {
  dropFirstRunAside(name);
  await step(0);
  if (!RERUN_AFTER_A_TIME_MISS.has(name)) return;
  const first = readFragment(name);
  if (first === null || !worthRunningAgain(first)) return;
  log(`step ${name} missed a time ceiling; measuring it once more`);
  setFirstRunAside(first);
  try {
    await step(1);
    const second = readFragment(name);
    if (second === null) throw new Error("the rerun left no figures");
    writeFragment(settleRerun(first, second));
  } catch (error) {
    writeFragment(first);
    throw error;
  } finally {
    dropFirstRunAside(name);
  }
}
