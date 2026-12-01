import { spawn } from "node:child_process";
import { once } from "node:events";
import { afterEach, describe, expect, it } from "vitest";
import { signalGroup, waitUntilGone } from "./server-process.js";

const groups: number[] = [];

afterEach(() => {
  for (const group of groups.splice(0)) signalGroup(group, "SIGKILL");
});

describe("waiting for a server's process group to end", () => {
  it("is not over when the leader has ended and another process of the group has not", async () => {
    const stay = "setInterval(() => {}, 1000)";
    const lead = `require("node:child_process").spawn(process.execPath, ["-e", ${JSON.stringify(stay)}], { stdio: "ignore" }).unref()`;
    const leader = spawn(process.execPath, ["-e", lead], {
      detached: true,
      stdio: "ignore",
    });
    const group = leader.pid!;
    groups.push(group);
    const [code] = await once(leader, "exit");
    expect(code).toBe(0);
    // The witness that the leader is gone, so the group is held by the other.
    expect(() => process.kill(group, 0)).toThrow();

    expect(await waitUntilGone(group, Date.now() + 500)).toBe(false);

    signalGroup(group, "SIGKILL");
    expect(await waitUntilGone(group, Date.now() + 10_000)).toBe(true);
  });
});
