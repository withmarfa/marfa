import { cpuSecondsPerMinute, CpuMeter } from "../../src/utils/scale/cpu.js";
import { scalar } from "../../src/utils/scale/figures.js";
import { folderNote } from "../../src/utils/scale/folder-generator.js";
import { Recorder, sleep } from "./context.js";
import {
  EditedWatch,
  messageOf,
  recordNoEdits,
  SPACING_MS,
  type EditFigures,
} from "./edits.js";
import { readBench } from "./folder.js";

const EDITS = 30;
const READY_LIMIT_MS = 90_000;
const ARRIVAL_LIMIT_MS = 60_000;
const CPU_SAMPLE_MS = 5_000;
const SETTLE_MS = 20_000;
const FIGURES: EditFigures = {
  toServer: "folder_edit_to_server",
  cpu: "folder_edit_cpu",
};

export function quietMinutes(): number {
  const raw = process.env.MARFA_SCALE_QUIET_MINUTES;
  if (raw === undefined || raw.trim() === "") return 10;
  const minutes = Number(raw);
  if (!Number.isFinite(minutes) || minutes <= 0) {
    throw new Error(`MARFA_SCALE_QUIET_MINUTES is ${raw}; it needs minutes`);
  }
  return minutes;
}

export async function watch(): Promise<void> {
  const recorder = new Recorder("watch");
  const bench = readBench();
  const watched = new EditedWatch({
    ...bench,
    pathOf: (position) => folderNote(position, bench.attempt).path,
  });

  try {
    await watched.warmUp(READY_LIMIT_MS);
    await sleep(SPACING_MS);
    watched.readCpu();
    for (let n = 0; n < EDITS; n++) {
      watched.edit(2 + Math.floor((n * (bench.notes - 1)) / EDITS));
      await sleep(SPACING_MS);
      watched.readCpu();
    }
    await watched.settle(ARRIVAL_LIMIT_MS);
    watched.readCpu();
    watched.record(recorder, FIGURES);
  } catch (error) {
    recordNoEdits(recorder, FIGURES, error);
    await watched.stop();
    recorder.finish();
    throw error;
  }
  await watched.stopPolling();

  const quietMs = quietMinutes() * 60_000;
  try {
    await sleep(SETTLE_MS);
    watched.stillWatching();
    const meter = new CpuMeter();
    let peakMb = 0;
    const sample = () => {
      const tree = watched.tree();
      meter.read(new Map(tree.map((p) => [p.pid, p.cpuSeconds])));
      const mb = tree.reduce((sum, p) => sum + (p.rssMb ?? 0), 0);
      peakMb = Math.max(peakMb, mb);
    };
    const begun = performance.now();
    sample();
    while (performance.now() - begun < quietMs) {
      await sleep(CPU_SAMPLE_MS);
      watched.stillWatching();
      sample();
    }
    const windowMs = performance.now() - begun;
    recorder.add(
      scalar(
        "folder_watch_cpu",
        "cpu_s_per_min",
        cpuSecondsPerMinute(meter.usedSinceFirstRead(), windowMs),
        {
          note: `${(windowMs / 60_000).toFixed(1)} minutes with no edits, on ${process.platform}`,
        },
      ),
    );
    recorder.add(scalar("folder_watch_rss", "MB", peakMb));
  } catch (error) {
    recorder.add(
      scalar("folder_watch_cpu", "cpu_s_per_min", 0, {
        errors: 1,
        note: messageOf(error),
      }),
    );
  } finally {
    await watched.stop();
  }
  recorder.finish();
}
