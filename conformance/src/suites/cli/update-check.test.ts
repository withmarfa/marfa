import { afterAll, beforeAll, expect, it } from "vitest";
import { MarfaClient } from "../../client/api.js";
import type { UpdateStatus } from "../../client/types.js";
import {
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  type FreshServer,
} from "../../utils/fresh-server.js";
import { MINUTE_MS, QUIET_SCHEDULE } from "../../utils/moved-clock.js";
import {
  rateLimited,
  releaseAfter,
  ReleaseFeed,
} from "../../utils/release-feed.js";
import { Cli, requireBinary } from "./harness.js";

let feed: ReleaseFeed;
// A server of its own, since the stored check is the instance's.
let server: FreshServer;
let keyed: Cli;
let local: Cli;
let newest: string;

beforeAll(async () => {
  feed = await ReleaseFeed.start();
  server = await bootFreshServer("cli-update-check", QUIET_SCHEDULE);
  await server.setFault(feed.fault);
  const binary = requireBinary();
  keyed = new Cli(binary, server.apiUrl, server.managementKey);
  local = new Cli(binary, server.apiUrl, undefined, server.controlSocket);
  newest = releaseAfter((await status()).release);
}, FRESH_SERVER_TIMEOUT_MS);

afterAll(async () => {
  await server?.stop();
  await feed?.stop();
}, FRESH_SERVER_TIMEOUT_MS);

const status = () => keyed.json<UpdateStatus>(["update", "status"]);

async function holding(permission: string): Promise<Cli> {
  const owner = new MarfaClient({
    baseUrl: server.apiUrl,
    controlSocket: server.controlSocket,
  });
  const minted = await owner.createKey({
    label: permission,
    source: `update-check-${permission}`,
    permissions: [permission],
    type_permissions: {},
    extension_permissions: {},
    edge_permissions: {},
    metadata_permissions: {},
    profile_permissions: {},
  });
  expect(minted.status, JSON.stringify(minted.error)).toBe(201);
  return keyed.as(minted.data.key);
}

it("runs the release check and prints what update status prints", async () => {
  feed.answer = feed.release(newest);
  for (const cli of [keyed, local]) {
    const before = feed.asked;
    const checked = await cli.json<UpdateStatus>(["update", "check"]);
    expect(feed.asked).toBe(before + 1);
    expect(checked).toMatchObject({
      check_error: null,
      latest: { release: newest },
      available: true,
    });
    expect(checked.next_check_at).toEqual(expect.any(String));
    expect(checked).toEqual(await status());
  }
  const plain = await keyed.run(["update", "check"]);
  expect(plain.code, plain.stderr).toBe(0);
  expect(plain.stdout).toBe((await keyed.run(["update", "status"])).stdout);
});

it("exits 3 with the reason when the check fails, so a script does not read it as nothing newer", async () => {
  const now = Date.now();
  feed.answer = rateLimited(now, now + 40 * MINUTE_MS);
  const plain = await keyed.run(["update", "check"]);
  expect(plain.code).toBe(3);
  const read = await status();
  expect(read.check_error?.message).toContain(read.next_check_at);
  expect(plain.stderr).toContain(read.check_error?.message);
  expect(plain.stdout).toBe((await keyed.run(["update", "status"])).stdout);

  const json = await keyed.refused(["update", "check"]);
  expect(json.code).toBe(3);
  expect(json.envelope.error).toMatchObject({
    code: "release_check_failed",
    server: null,
  });
  expect(json.envelope.error.message).toContain(
    (await status()).check_error?.message,
  );

  // A run that fails leaves the last check's answer as it was, which is not this check's.
  feed.answer = feed.release(newest);
  await keyed.json(["update", "check"]);
  await server.setFault("fail:housekeeping:release-check");
  try {
    const failed = await keyed.refused(["update", "check"]);
    expect((await status()).check_error, "the witness").toBeNull();
    expect(failed.code).toBe(3);
    expect(failed.envelope.error.code).toBe("release_check_failed");
  } finally {
    await server.clearFault("fail:housekeeping:release-check");
  }
});

it("exits 3 while a check is already running, saying where to read what it finds", async ({
  signal,
}) => {
  feed.answer = feed.release(newest);
  const hold = "hold:housekeeping:release-check";
  await server.setFault(hold);
  const first = keyed.run(["update", "check"]);
  try {
    await server.waitForHold(hold, signal);
    const second = await keyed.run(["update", "check"]);
    expect(second.code, second.stderr).toBe(3);
    expect(second.stderr).toMatch(/already running.*`marfa update status`/);
    expect(second.stdout).toBe("");
    const json = await keyed.refused(["update", "check"]);
    expect(json.code).toBe(3);
    expect(json.envelope.error.server).toMatchObject({
      status: 409,
      code: "housekeeping_job_running",
    });
  } finally {
    await server.clearFault(hold);
  }
  // The witness: the check that was running finishes.
  const finished = await first;
  expect(finished.code, finished.stderr).toBe(0);
});

it("says that the check is off and how to turn it on while update_check_enabled is false", async () => {
  feed.answer = feed.release(newest);
  await keyed.run(["config", "set", "update_check_enabled", "false"]);
  const before = feed.asked;
  const off = await keyed.run(["update", "check"]);
  expect(off.code).toBe(1);
  expect(off.stdout).toBe("");
  expect(off.stderr).not.toMatch(/housekeeping/);
  const way = /`marfa (config set update_check_enabled true)`/.exec(off.stderr);
  expect(way, off.stderr).not.toBeNull();
  const json = await keyed.refused(["update", "check"]);
  expect(json.envelope.error).toMatchObject({
    code: "not_found",
    server: { status: 404, code: "housekeeping_job_not_found" },
  });
  expect(feed.asked).toBe(before);

  // The witness: what it says to run turns the check on.
  const on = await keyed.run(way![1]!.split(" "));
  expect(on.code, on.stderr).toBe(0);
  await keyed.json(["update", "check"]);
  expect(feed.asked).toBe(before + 1);
});

it("refuses a key without instance.maintain before anything is asked, and one without instance.read once the check has run", async () => {
  feed.answer = feed.release(newest);
  const before = feed.asked;
  const reader = await (
    await holding("instance.read")
  ).refused(["update", "check"]);
  expect(reader.code).toBe(1);
  expect(reader.envelope.error.server?.code).toBe("forbidden");
  expect(reader.envelope.error.message).toContain("instance.maintain");
  expect(feed.asked).toBe(before);

  const maintainer = await (
    await holding("instance.maintain")
  ).refused(["update", "check"]);
  expect(maintainer.code).toBe(1);
  expect(maintainer.envelope.error.server?.code).toBe("forbidden");
  expect(maintainer.envelope.error.message).toContain("instance.read");
  expect(feed.asked, "the witness: the check ran").toBe(before + 1);
});
