import { execFileSync } from "node:child_process";
import { readFileSync } from "node:fs";
import { join } from "node:path";
import { expect } from "vitest";

export function serverRssMiB(state: string): number {
  const group = Number(readFileSync(join(state, "server.pid"), "utf8").trim());
  const table = execFileSync("ps", ["-axo", "pgid=,rss=,command="], {
    encoding: "utf8",
  });
  let kib = 0;
  for (const row of table.split("\n")) {
    const [pgid, rss, ...command] = row.trim().split(/\s+/);
    if (Number(pgid) === group && command.join(" ").includes("marfa-server")) {
      kib += Number(rss);
    }
  }
  expect(
    kib,
    "no server process was found in the server's group",
  ).toBeGreaterThan(0);
  return kib / 1024;
}
