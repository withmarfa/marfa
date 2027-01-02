/** A step never reads the URL from the job's environment: a restart can move the server to another port. */
import {
  existsSync,
  mkdirSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { resolve } from "node:path";
import { parseEnvFile } from "../../src/utils/target.js";
import {
  fragmentOf,
  type Figure,
  type Fragment,
} from "../../src/utils/scale/figures.js";
import { parseFragment } from "../../src/utils/scale/report.js";

export const DEFAULT_ITEMS = 250_000;

export function targetItems(): number {
  const raw = process.env.MARFA_SCALE_ITEMS;
  if (raw === undefined || raw.trim() === "") return DEFAULT_ITEMS;
  const items = Number(raw);
  if (!Number.isSafeInteger(items) || items < 1_000) {
    throw new Error(
      `MARFA_SCALE_ITEMS is ${raw}; it needs a whole number of at least 1,000`,
    );
  }
  return items;
}

export function stateDir(): string {
  const state = process.env.MARFA_SCALE_STATE;
  if (state === undefined || state === "") {
    throw new Error(
      "MARFA_SCALE_STATE names the state directory of the booted server",
    );
  }
  return resolve(state);
}

export const REPORTS_DIR = resolve("reports", "scale");

export function log(message: string): void {
  console.log(`[scale ${new Date().toISOString()}] ${message}`);
}

export const sleep = (ms: number) =>
  new Promise<void>((done) => setTimeout(done, ms));

export interface Connection {
  url: string;
  key: string;
}

export function connect(): Connection {
  const file = resolve(stateDir(), "env");
  const env = parseEnvFile(readFileSync(file, "utf8"));
  const url = env.MARFA_API_URL;
  const key = env.MARFA_API_KEY;
  if (!url || !key) throw new Error(`${file} names no server and key`);
  return { url: url.replace(/\/$/, ""), key };
}

export interface Answer {
  status: number;
  ms: number;
  text: string;
  json: () => unknown;
}

/** A 429 is waited out and retried. The clock starts once, before the first try, so a limiter cannot make a request look quick. */
export async function api(
  method: "GET" | "POST" | "PATCH" | "DELETE",
  path: string,
  body?: string | object,
  connection: Connection = connect(),
): Promise<Answer> {
  const payload =
    body === undefined
      ? undefined
      : typeof body === "string"
        ? body
        : JSON.stringify(body);
  const start = performance.now();
  for (let attempt = 0; ; attempt++) {
    let status = 0;
    let text = "";
    try {
      const response = await fetch(`${connection.url}${path}`, {
        method,
        headers: {
          Authorization: `Bearer ${connection.key}`,
          ...(payload === undefined
            ? {}
            : { "Content-Type": "application/json" }),
        },
        body: payload,
        signal: AbortSignal.timeout(900_000),
      });
      const body = await response.text();
      status = response.status;
      text = body;
      if (status === 429 && attempt < 8) {
        await sleep(Number(response.headers.get("retry-after") ?? "5") * 1000);
        continue;
      }
    } catch (error) {
      text = String(error);
    }
    return {
      status,
      ms: performance.now() - start,
      text,
      json: () => JSON.parse(text) as unknown,
    };
  }
}

export const ok = (answer: Answer) =>
  answer.status >= 200 && answer.status < 300;

export interface Sample {
  ids: string[];
  childIds: string[];
  /** Null where the seed could not make it. */
  largestCollection: string | null;
}

export function sampleFile(): string {
  return resolve(stateDir(), "scale-sample.json");
}

export function readSample(): Sample {
  if (!existsSync(sampleFile())) {
    throw new Error("the seed step left no sample of ids; it did not finish");
  }
  return JSON.parse(readFileSync(sampleFile(), "utf8")) as Sample;
}

type Kind = "whole" | "partial" | "first";

const SUFFIX: Record<Kind, string> = {
  whole: "",
  partial: ".partial",
  first: ".first",
};

function fragmentPath(step: string, kind: Kind): string {
  return resolve(REPORTS_DIR, `${step}${SUFFIX[kind]}.json`);
}

function readKind(step: string, kind: Kind): Fragment | null {
  const file = fragmentPath(step, kind);
  if (!existsSync(file)) return null;
  const fragment = parseFragment(readFileSync(file, "utf8"));
  if (fragment === null) log(`${file} is not a whole fragment; it is ignored`);
  return fragment;
}

export function readFragment(step: string, partial = false): Fragment | null {
  return readKind(step, partial ? "partial" : "whole");
}

export function writeFragment(fragment: Fragment): void {
  mkdirSync(REPORTS_DIR, { recursive: true });
  writeFileSync(
    fragmentPath(fragment.step, "whole"),
    JSON.stringify(fragment, null, 2),
  );
}

/** A step's first run, kept aside while it is measured again: the rerun's recorder clears the step's whole fragment, so a rerun killed by its step's timeout would otherwise leave nothing that names the figure that missed. */
export function setFirstRunAside(fragment: Fragment): void {
  mkdirSync(REPORTS_DIR, { recursive: true });
  writeFileSync(
    fragmentPath(fragment.step, "first"),
    JSON.stringify(fragment, null, 2),
  );
}

export function readFirstRunAside(step: string): Fragment | null {
  return readKind(step, "first");
}

export function dropFirstRunAside(step: string): void {
  rmSync(fragmentPath(step, "first"), { force: true });
}

/** A step's figures are written to a partial file at once, so a step that crashes or times out keeps what it had measured; `finish` makes the fragment whole, which tells the merge the step completed. */
export class Recorder {
  private figures: Figure[] = [];
  private items: number | undefined;

  constructor(readonly step: string) {
    mkdirSync(REPORTS_DIR, { recursive: true });
    rmSync(fragmentPath(step, "whole"), { force: true });
    this.save();
  }

  add(figure: Figure): Figure {
    this.figures.push(figure);
    this.save();
    const verdict = figure.passed ? "ok" : "MISSED";
    log(
      `${figure.name} = ${figure.value.toFixed(2)} ${figure.unit}` +
        `${figure.ceiling === null ? "" : ` (ceiling ${figure.ceiling})`} ${verdict}`,
    );
    return figure;
  }

  learnedItems(items: number): void {
    this.items = items;
    this.save();
  }

  private fragment(): Fragment {
    return fragmentOf(
      this.step,
      this.figures,
      this.items === undefined ? {} : { items: this.items },
    );
  }

  private save(): void {
    writeFileSync(
      fragmentPath(this.step, "partial"),
      JSON.stringify(this.fragment(), null, 2),
    );
  }

  finish(): void {
    writeFileSync(
      fragmentPath(this.step, "whole"),
      JSON.stringify(this.fragment(), null, 2),
    );
    rmSync(fragmentPath(this.step, "partial"), { force: true });
  }
}

export function supervisorPid(): number {
  const pid = Number(
    readFileSync(resolve(stateDir(), "server.pid"), "utf8").trim(),
  );
  if (!Number.isInteger(pid) || pid <= 0)
    throw new Error("server.pid names no process");
  return pid;
}
