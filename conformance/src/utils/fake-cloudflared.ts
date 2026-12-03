import {
  chmodSync,
  existsSync,
  mkdirSync,
  readFileSync,
  rmSync,
  writeFileSync,
} from "node:fs";
import { join } from "node:path";
import { onCleanup, tempFolder } from "./temp-folder.js";
import { waitFor } from "./wait.js";

/** The file at `path` is a small Node program with a shebang and the folder baked in, because the server gives the connector none of its own environment and no shell stands between them. */
export interface FakeCloudflared {
  path: string;
  folder: string;
  plan(entries: PlanEntry[]): void;
  ready(on: boolean): void;
  refuseNow(tokens: string[]): void;
  starts(): Start[];
  waitForStarts(count: number, timeoutMs?: number): Promise<Start[]>;
  uninstall(): void;
  install(): void;
}

export interface PlanEntry {
  ready?: boolean;
  refuse?: string[] | "*";
  refusal?: string;
  echoToken?: boolean;
  lines?: string[];
  exit?: { code: number; afterMs: number };
  onTerminate?: {
    socketPath: string;
    path: string;
    headers: Record<string, string>;
    body: string;
  };
}

export interface Start {
  index: number;
  pid: number;
  parentPid: number;
  argv: string[];
  env: Record<string, string>;
  at: number;
  tokenFile: { path: string; mode: string; text: string } | null;
}

const PROGRAM = String.raw`
const { appendFileSync, existsSync, readFileSync, statSync, writeFileSync } = require("node:fs");
const { createServer, request } = require("node:http");

const argv = process.argv.slice(2);
const read = (name, fallback) => {
  try {
    return JSON.parse(readFileSync(folder + "/" + name, "utf8"));
  } catch {
    return fallback;
  }
};
const index = read("count.json", 0);
writeFileSync(folder + "/count.json", JSON.stringify(index + 1));
const plan = read("plan.json", []);
const entry = plan.length === 0 ? {} : plan[Math.min(index, plan.length - 1)];

const after = (flag) => {
  const at = argv.indexOf(flag);
  return at === -1 ? undefined : argv[at + 1];
};
const tokenPath = after("--token-file");
let tokenFile = null;
if (tokenPath !== undefined) {
  try {
    tokenFile = {
      path: tokenPath,
      mode: (statSync(tokenPath).mode & 0o777).toString(8),
      text: readFileSync(tokenPath, "utf8"),
    };
  } catch {
    tokenFile = null;
  }
}
appendFileSync(
  folder + "/starts.jsonl",
  JSON.stringify({
    index,
    pid: process.pid,
    parentPid: process.ppid,
    argv,
    env: process.env,
    at: Date.now(),
    tokenFile,
  }) + "\n",
);

const say = (text) => process.stderr.write(new Date().toISOString().slice(0, 19) + "Z " + text + "\n");
say("INF Starting tunnel tunnelID=00000000-0000-0000-0000-000000000000");
say("WRN No ingress rules were defined in provided config (if any) nor from the cli, cloudflared will return 502 for all incoming HTTP requests");
for (const line of entry.lines ?? []) say(line);
if (entry.echoToken && tokenFile !== null) say("INF token " + tokenFile.text);

let refused = false;
const refuse = () => {
  if (refused) return;
  refused = true;
  say("ERR Register tunnel error from server side error=\"" + (entry.refusal ?? "Unauthorized: Invalid tunnel secret") + "\" connIndex=0");
};
const refusedNow = () => {
  const tokens = read("refuse-now.json", []);
  return tokenFile !== null && tokens.includes(tokenFile.text.trim());
};
const planned =
  tokenFile !== null &&
  (entry.refuse === "*" || (entry.refuse ?? []).includes(tokenFile.text.trim()));
if (planned) setTimeout(refuse, 100);
setInterval(() => {
  if (refusedNow()) refuse();
}, 100);

const metrics = after("--metrics");
if (metrics !== undefined) {
  const at = metrics.lastIndexOf(":");
  createServer((request, response) => {
    if (request.url !== "/ready") {
      response.writeHead(404).end();
      return;
    }
    const up =
      existsSync(folder + "/ready") || (entry.ready === true && !refused && !planned);
    response
      .writeHead(up ? 200 : 503, { "content-type": "application/json" })
      .end(JSON.stringify({ status: up ? 200 : 503, readyConnections: up ? 4 : 0 }));
  }).listen(Number(metrics.slice(at + 1)), metrics.slice(0, at));
} else {
  setInterval(() => {}, 1000);
}

if (entry.onTerminate !== undefined) {
  process.on("SIGTERM", () => {
    const { socketPath, path, headers, body } = entry.onTerminate;
    const sent = request({ socketPath, path, method: "POST", headers }, (res) => {
      res.once("end", () => process.exit(0));
      res.resume();
    });
    sent.once("error", () => process.exit(1));
    sent.end(body);
  });
}

if (entry.exit !== undefined) {
  setTimeout(() => process.exit(entry.exit.code), entry.exit.afterMs);
}
`;

export function fakeCloudflared(): FakeCloudflared {
  const folder = tempFolder("fc-");
  const path = join(folder, "cloudflared");
  const script = `#!${process.execPath}\nconst folder = ${JSON.stringify(folder)};${PROGRAM}`;
  const install = () => {
    writeFileSync(path, script);
    chmodSync(path, 0o755);
  };
  install();
  mkdirSync(join(folder, "records"), { recursive: true });
  const starts = (): Start[] => {
    const file = join(folder, "starts.jsonl");
    if (!existsSync(file)) return [];
    return readFileSync(file, "utf8")
      .split("\n")
      .filter((line) => line !== "")
      .map((line) => JSON.parse(line) as Start);
  };
  onCleanup(() => {
    for (const start of starts()) {
      try {
        process.kill(start.pid, "SIGKILL");
      } catch {}
    }
  });
  return {
    path,
    folder,
    plan: (entries) => {
      writeFileSync(join(folder, "plan.json"), JSON.stringify(entries));
    },
    ready: (on) => {
      const file = join(folder, "ready");
      if (on) writeFileSync(file, "");
      else rmSync(file, { force: true });
    },
    refuseNow: (tokens) => {
      writeFileSync(join(folder, "refuse-now.json"), JSON.stringify(tokens));
    },
    starts,
    waitForStarts: (count, timeoutMs = 30_000) =>
      waitFor(
        `${String(count)} starts of the connector`,
        async () => (starts().length >= count ? starts() : undefined),
        timeoutMs,
        50,
      ),
    uninstall: () => rmSync(path, { force: true }),
    install,
  };
}
