import { execFile } from "node:child_process";
import { readFileSync, rmSync, writeFileSync } from "node:fs";
import { resolve } from "node:path";
import { fileURLToPath } from "node:url";
import { promisify } from "node:util";
import { pickStoredNights } from "../../src/utils/scale/nights.js";
import {
  parseFiguresFile,
  type FiguresFile,
} from "../../src/utils/scale/report.js";
import { fixedNights, type Baseline } from "../../src/utils/scale/slower.js";
import { tempFolder } from "../../src/utils/temp-folder.js";
import { log, targetItems } from "./context.js";

const run = promisify(execFile);

const BASELINE_FILE = fileURLToPath(
  new URL("../../src/utils/scale/baseline.json", import.meta.url),
);
const LOOKUP_BUDGET_MS = 120_000;
const AT_ONCE = 8;

/** The first Rust night starts a new baseline, since the nights before it measured another program. */
export function profileName(): string {
  return `scale-${targetItems()}-rust`;
}

export function readBaseline(): Baseline {
  return JSON.parse(readFileSync(BASELINE_FILE, "utf8")) as Baseline;
}

export interface StoredNights {
  nights: FiguresFile[];
  unread: number;
}

/** The nights of `main` GitHub still keeps, of tonight's profile, newest first. One that cannot be read is counted and left out. */
export async function storedNights(): Promise<StoredNights> {
  const repo = process.env.GITHUB_REPOSITORY;
  if (!repo) throw new Error("GITHUB_REPOSITORY names no repository");
  const signal = AbortSignal.timeout(LOOKUP_BUDGET_MS);
  const listing = await run(
    "gh",
    ["api", `repos/${repo}/actions/artifacts?name=scale-figures&per_page=100`],
    { signal },
  );
  const ids = pickStoredNights(
    JSON.parse(listing.stdout),
    process.env.GITHUB_RUN_ID ?? "",
  );
  const directory = tempFolder("scale-nights-");
  const readNight = async (id: number): Promise<FiguresFile | null> => {
    try {
      const { stdout } = await run(
        "gh",
        ["api", `repos/${repo}/actions/artifacts/${id}/zip`],
        { signal, encoding: "buffer" },
      );
      const zip = resolve(directory, `${id}.zip`);
      writeFileSync(zip, stdout);
      const figures = await run("unzip", ["-p", zip, "figures.json"], {
        signal,
      });
      const night = parseFiguresFile(figures.stdout);
      if (night === null) throw new Error("it holds no figures");
      return night;
    } catch (error) {
      log(
        `could not read the stored night ${id}: ${String(error).slice(0, 300)}`,
      );
      return null;
    }
  };
  const read: FiguresFile[] = [];
  try {
    for (let at = 0; at < ids.length; at += AT_ONCE) {
      const batch = await Promise.all(
        ids.slice(at, at + AT_ONCE).map(readNight),
      );
      read.push(...batch.filter((night) => night !== null));
    }
  } finally {
    rmSync(directory, { recursive: true, force: true });
  }
  if (ids.length > 0 && read.length === 0) {
    throw new Error(`none of the ${ids.length} stored nights could be read`);
  }
  return {
    nights: read.filter((night) => night.profile === profileName()),
    unread: ids.length - read.length,
  };
}

const DAY = /^\d{4}-\d{2}-\d{2}$/;

/** Moves the named figures' fixed nights, for a figure that is new or that got slower on purpose. */
export async function moveBaseline(): Promise<void> {
  const [from = "", to = "", ...names] = process.argv.slice(3);
  if (!DAY.test(from) || !DAY.test(to) || names.length === 0) {
    throw new Error(
      "usage: GITHUB_REPOSITORY=<owner/name> pnpm scale baseline <first day> <last day> <figure>...",
    );
  }
  const { nights, unread } = await storedNights();
  if (unread > 0) throw new Error(`${unread} stored nights could not be read`);
  const baseline = readBaseline();
  for (const name of names) {
    const moved = fixedNights(nights, name, from, to);
    if (moved === null) {
      throw new Error(
        `no processor measured ${name} on two nights from ${from} to ${to}`,
      );
    }
    baseline.figures[name] = moved;
  }
  writeFileSync(BASELINE_FILE, `${JSON.stringify(baseline, null, 2)}\n`);
  log(`moved ${names.join(", ")} to the nights from ${from} to ${to}`);
}
