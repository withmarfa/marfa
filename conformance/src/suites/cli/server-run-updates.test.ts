import { execFile, spawnSync } from "node:child_process";
import {
  copyFileSync,
  existsSync,
  mkdirSync,
  readFileSync,
  renameSync,
  rmSync,
  statSync,
  writeFileSync,
} from "node:fs";
import { join } from "node:path";
import { DatabaseSync } from "node:sqlite";
import { setTimeout as sleep } from "node:timers/promises";
import { promisify } from "node:util";
import { describe, expect, it } from "vitest";
import { withInstanceDatabase } from "../../utils/instance-database.js";
import { callTool, connectMcp, toolError } from "../../utils/mcp.js";
import { ON_MACOS } from "../../utils/platform.js";
import { loadDump, OLD_SCHEMA } from "../../utils/release-dump.js";
import {
  NEW_RELEASE,
  OLD_RELEASE,
  supervised,
  type Supervised,
} from "../../utils/supervised-install.js";
import { tuning, QUIET_TUNING } from "../../utils/tuning.js";

// The limits of 10 minutes and 2 hours are shortened through the variables a debug build of `marfa` reads (`TARGET-INTERFACE.md`).

const REPORTS_OTHER = "8.8.8";
const REFUSES = `#!/bin/sh
echo 'this release will not open the database' >&2
exit 78
`;

interface Pending {
  starts: number;
}

interface Last {
  outcome: string;
  release: string;
  reason: string | null;
  finished_at: string;
}

const starts = (install: Supervised) =>
  install.record<Pending>("pending.json")?.starts ?? null;

const last = (install: Supervised) => install.record<Last>("last.json");

const next = (install: Supervised) => join(install.programs, ".marfa.next");

function userVersion(install: Supervised): number {
  return withInstanceDatabase(install.database, (db) => {
    const row = db.prepare("PRAGMA user_version").get();
    return (row as { user_version: number }).user_version;
  });
}

function setUserVersion(install: Supervised, version: number): void {
  withInstanceDatabase(install.database, (db) => {
    db.exec(`PRAGMA user_version = ${String(version)}`);
  });
}

function loadEarlierDatabase(install: Supervised): void {
  for (const suffix of ["", "-wal", "-shm"]) {
    rmSync(`${install.database}${suffix}`, { force: true });
  }
  loadDump(install.database);
}

function expectOldPrograms(install: Supervised): void {
  expect(install.digest(join(install.programs, "marfa-server"))).toBe(
    install.before.server,
  );
  expect(install.digest(join(install.programs, "marfa"))).toBe(
    install.before.marfa,
  );
  expect(existsSync(next(install))).toBe(false);
}

function expectNewPrograms(install: Supervised): void {
  expect(install.digest(join(install.programs, "marfa-server"))).toBe(
    install.next.server,
  );
  expect(install.digest(join(install.programs, "marfa"))).toBe(
    install.next.marfa,
  );
  expect(existsSync(next(install))).toBe(false);
}

async function endsWith(
  install: Supervised,
  status: number,
  env: Record<string, string> = {},
) {
  const run = install.run({ env });
  expect(await run.exited, run.said()).toBe(status);
  return run;
}

async function expectOldRuns(install: Supervised, outcome: string) {
  const run = install.run();
  await install.healthy();
  const read = await install.client.getUpdate();
  expect(read.data.release).toBe(OLD_RELEASE);
  expect(read.data.progress).toEqual({ state: "idle", release: null });
  expect(read.data.last).toMatchObject({ outcome, release: NEW_RELEASE });
  return run;
}

async function progress(install: Supervised) {
  return (await install.client.getUpdate()).data.progress;
}

async function outcome(install: Supervised, expected: string): Promise<Last> {
  await expect
    .poll(() => last(install)?.outcome, { timeout: 60_000, interval: 100 })
    .toBe(expected);
  return last(install)!;
}

// For an update whose record goes: the outcome is kept first, so it is there once the record is not.
async function settled(install: Supervised): Promise<Last> {
  await expect
    .poll(() => install.record("pending.json"), {
      timeout: 60_000,
      interval: 100,
    })
    .toBeNull();
  return last(install)!;
}

// A folder where a record file's partial write goes makes writing that file fail, as a full disk does.
function unwritable(install: Supervised, name: string): string {
  const partial = join(install.dir, "data", "update", `${name}.partial`);
  mkdirSync(partial, { recursive: true, mode: 0o700 });
  return partial;
}

// The update's record, renamed for how the update ended when that could not be written.
const markerOf = (install: Supervised, ended: string) =>
  install.record<{ to: string }>(`ended-${ended}.json`);

async function marked(install: Supervised, ended: string): Promise<Last> {
  await expect
    .poll(() => markerOf(install, ended), { timeout: 60_000, interval: 100 })
    .not.toBeNull();
  return (await install.client.getUpdate()).data.last as Last;
}

const LATER_RELEASE = "9.9.10";

async function startsAudited(install: Supervised): Promise<number> {
  const listed = await install.client.listAudit({
    action: "instance.update.started",
  });
  expect(listed.status, JSON.stringify(listed.error)).toBe(200);
  return listed.data.data.length;
}

async function refusedStart(install: Supervised) {
  const answer = await install.client.startUpdate();
  expect(answer.status, JSON.stringify(answer.data)).toBe(409);
  const { error } = answer.error as {
    error: {
      code: string;
      message: string;
      details: { step: string; release?: string };
    };
  };
  expect(error.code).toBe("update_unavailable");
  expect(error.message).toContain(error.details.step);
  return error;
}

async function marfaUpdateStart(install: Supervised) {
  const marfa = process.env.MARFA_DEVICE_BIN!;
  return promisify(execFile)(marfa, ["update", "start"], {
    env: {
      PATH: "/usr/bin:/bin",
      HOME: install.home,
      MARFA_NO_KEYCHAIN: "1",
      MARFA_API_URL: install.apiUrl,
      MARFA_API_KEY: install.apiKey,
    },
  }).then(
    () => ({ code: 0, said: "" }),
    (failed: { code: number; stdout: string; stderr: string }) => ({
      code: failed.code,
      said: failed.stdout + failed.stderr,
    }),
  );
}

describe("a start while an earlier update's record is kept", () => {
  it("refuses another start while an ended update's record is kept, before and after a restart, and keeps what it said", async () => {
    const install = await supervised();
    await install.swap("serve");
    const newMarfa = join(install.root, "new-marfa");
    renameSync(next(install), newMarfa);
    install.replace(
      ".marfa-server.previous",
      `#!/bin/sh
echo '{"schema":1,"standing":"current"}'
`,
    );
    const first = install.run();
    const ended = await outcome(install, "failed");
    await install.healthy();
    install.announce(LATER_RELEASE);
    await install.check();
    const before = await startsAudited(install);
    const kept = install.record("last.json");
    const said = (await install.client.getUpdate()).data;
    expect(said.available, "an update is on offer").toBe(true);

    const refusedWhole = async () => {
      const error = await refusedStart(install);
      expect(error.details.release).toBe(NEW_RELEASE);
      expect(error.details.step).toContain(
        `Install release ${NEW_RELEASE} on this server's host`,
      );
      expect(install.record("last.json")).toEqual(kept);
      expect((await install.client.getUpdate()).data.last).toEqual(said.last);
      expect(await startsAudited(install)).toBe(before);
      return error;
    };
    const error = await refusedWhole();

    const cli = await marfaUpdateStart(install);
    expect(cli.code, cli.said).not.toBe(0);
    expect(cli.said).toContain(NEW_RELEASE);
    expect(cli.said).toContain(error.details.step);
    const connection = await connectMcp(
      install.apiUrl,
      install.apiKey,
      "2026-07-28",
      "/mcp/admin",
    );
    try {
      const refused = toolError(
        await callTool(connection, "marfa_update_server", {}),
      );
      expect(refused.code).toBe("update_unavailable");
      expect(JSON.stringify(refused)).toContain(error.details.step);
    } finally {
      await connection.close();
    }
    await refusedWhole();

    first.signal("SIGTERM");
    await first.exited;
    const second = install.run();
    await install.healthy();
    await install.check();
    await refusedWhole();
    expect(ended.reason).toContain(`Install release ${NEW_RELEASE}`);
    expect(error.details.step).toMatch(
      /then restart this server's service\. If you have done both, wait for the update to settle\.$/,
    );

    // The witness: the owner follows the step, and the same start is taken.
    second.signal("SIGTERM");
    await second.exited;
    renameSync(newMarfa, join(install.programs, "marfa"));
    install.run();
    await install.healthy();
    expect((await settled(install)).outcome).toBe("succeeded");
    await install.check();
    const begun = await install.client.startUpdate();
    expect(begun.status, JSON.stringify(begun.error)).toBe(202);
    expect(await startsAudited(install)).toBe(before + 1);
    await expect
      .poll(() => last(install)?.release, { timeout: 60_000, interval: 100 })
      .toBe(LATER_RELEASE);
  });

  it("refuses another start while an update has not settled, and records no start", async () => {
    const install = await supervised();
    await install.swap("serve");
    install.run();
    await install.healthy();
    install.announce(LATER_RELEASE);
    await install.check();
    const before = await startsAudited(install);
    expect(await progress(install)).toEqual({
      state: "settling",
      release: NEW_RELEASE,
    });
    const error = await refusedStart(install);
    expect(error.details.release).toBe(NEW_RELEASE);
    expect(error.message).toContain("has not settled");
    expect(install.record("last.json")).toBeNull();
    expect(await startsAudited(install)).toBe(before);

    // The witness: once it has settled, the same start is taken.
    expect((await settled(install)).outcome).toBe("succeeded");
    const begun = await install.client.startUpdate();
    expect(begun.status, JSON.stringify(begun.error)).toBe(202);
    expect(await startsAudited(install)).toBe(before + 1);
  });

  it("refuses a start over an update record it cannot read, and starts once the owner follows the step", async () => {
    const install = await supervised();
    const folder = join(install.dir, "data", "update");
    mkdirSync(folder, { recursive: true, mode: 0o700 });
    writeFileSync(join(folder, "pending.json"), "not a record");
    // The swap that kept the record had not finished: its `marfa` still waits.
    copyFileSync(join(install.programs, "marfa"), next(install));
    await install.check();
    const before = await startsAudited(install);

    const error = await refusedStart(install);
    expect(error.details.release).toBeUndefined();
    expect(error.details.step).toContain(join(folder, "pending.json"));
    expect(error.details.step).toContain(next(install));
    expect(error.details.step).toContain(
      "install the release `marfa-server` reports",
    );
    expect(error.details.step).toMatch(/restart this server's service\.$/);
    expect(install.record("last.json")).toBeNull();
    expect(await startsAudited(install)).toBe(before);
    expect(install.digest(join(install.programs, "marfa-server"))).toBe(
      install.before.server,
    );

    // The witness: the owner follows the step, and the same start is taken.
    install.service.signal("SIGTERM");
    await install.service.exited;
    rmSync(join(folder, "pending.json"));
    rmSync(next(install));
    const restarted = install.run();
    await install.healthy();
    await install.check();
    const begun = await install.client.startUpdate();
    expect(begun.status, JSON.stringify(begun.error)).toBe(202);
    expect(await startsAudited(install)).toBe(before + 1);
    expect(await restarted.exited, restarted.said()).toBe(75);
  });

  it("refuses a start over an outcome it cannot read, and the step it gives puts the update back on trial without putting the old release back", async () => {
    const install = await supervised();
    await install.swap("serve");
    rmSync(next(install));
    // The old release opens the database at another schema, so it cannot be put back.
    install.replace(
      ".marfa-server.previous",
      `#!/bin/sh
echo '{"schema":1,"standing":"current"}'
`,
    );
    const folder = join(install.dir, "data", "update");
    writeFileSync(join(folder, "last.json"), "not a record");
    const first = install.run();
    await install.healthy();
    install.announce(LATER_RELEASE);
    await install.check();
    const before = await startsAudited(install);

    const error = await refusedStart(install);
    expect(error.details.release).toBe(NEW_RELEASE);
    expect(error.details.step).toBe(
      `On this server's host, remove ${join(folder, "last.json")}, then restart this server's service.`,
    );
    expect(await startsAudited(install)).toBe(before);

    // The witness: the owner follows the step, and the update reads again.
    first.signal("SIGTERM");
    await first.exited;
    rmSync(join(folder, "last.json"));
    install.run();
    await install.healthy();
    expect((await outcome(install, "failed")).release).toBe(NEW_RELEASE);
    expect(install.record("pending.json")).not.toBeNull();
    expect(install.digest(join(install.programs, "marfa-server"))).toBe(
      install.next.server,
    );
    expect(last(install)?.reason).toContain("cannot be put back");
    const again = await refusedStart(install);
    expect(again.details.step).toContain(`Install release ${NEW_RELEASE}`);
    expect(await startsAudited(install)).toBe(before);
  });
});

const modes = (...paths: string[]) =>
  paths.map((path) => (statSync(path).mode & 0o777).toString(8));

describe("the new release's server settles the update", () => {
  // The claim is an elapsed time, so a second run is not the same test.
  it(
    "settles an update as succeeded once the new release has stayed up, putting the new marfa in place",
    { retry: 0 },
    async () => {
      const install = await supervised();
      expect(await progress(install)).toEqual({ state: "idle", release: null });
      await install.swap("serve");

      const began = Date.now();
      const limit = 45_000;
      const run = install.run({
        env: { MARFA_TEST_TRIAL_LIMIT_MS: String(limit) },
      });
      await install.healthy();
      const settling = (await install.client.getUpdate()).data;
      expect(settling.release).toBe(NEW_RELEASE);
      expect(settling.progress).toEqual({
        state: "settling",
        release: NEW_RELEASE,
      });
      expect(install.digest(join(install.programs, "marfa"))).toBe(
        install.before.marfa,
      );
      expect(existsSync(next(install))).toBe(true);

      expect(await settled(install)).toMatchObject({
        outcome: "succeeded",
        release: NEW_RELEASE,
      });
      expect(Date.now() - began).toBeGreaterThanOrEqual(20_000);
      expectNewPrograms(install);
      for (const name of ["marfa", "marfa-server"]) {
        const asked = spawnSync(join(install.programs, name), ["--version"], {
          encoding: "utf8",
        });
        expect(asked.stdout.trim()).toBe(`${name} ${NEW_RELEASE}`);
      }
      expect(await progress(install)).toEqual({ state: "idle", release: null });

      // A start that settled is not ended when its limit passes.
      await sleep(Math.max(0, began + limit + 3_000 - Date.now()));
      expect(run.running(), run.said()).toBe(true);
      await install.healthy();
    },
  );

  it("marks that the database upgrade began before it changes the database, and that it ended", async () => {
    const install = await supervised({
      settings: tuning(...QUIET_TUNING, "write_wait_ms=60000"),
    });
    await install.swap("serve");
    loadEarlierDatabase(install);
    expect(install.record("upgrade.json")).toBeNull();

    // While this holds the write lock, the server cannot change the database.
    const holder = new DatabaseSync(install.database);
    try {
      holder.exec("BEGIN IMMEDIATE");
      install.run();
      await expect
        .poll(() => install.record("upgrade.json"), { timeout: 60_000 })
        .toBe("began");
      expect(holder.prepare("PRAGMA user_version").get()).toEqual({
        user_version: OLD_SCHEMA,
      });
      holder.exec("ROLLBACK");
    } finally {
      holder.close();
    }
    await expect
      .poll(() => install.record("upgrade.json"), {
        timeout: 60_000,
        interval: 50,
      })
      .toBe("ended");
    expect(userVersion(install)).toBeGreaterThan(OLD_SCHEMA);
  });

  it("marks again and again that a database upgrade gets further", async () => {
    const install = await supervised({
      settings: tuning(...QUIET_TUNING, "upgrade_report_ms=1"),
    });
    await install.swap("serve");
    loadEarlierDatabase(install);
    withInstanceDatabase(install.database, (db) => {
      db.exec(
        "UPDATE items SET properties = jsonb_set(properties, '$.body', hex(randomblob(20000000))) WHERE seq = (SELECT min(seq) FROM items)",
      );
    });
    const mark = join(install.dir, "data", "update", "upgrade.json");
    const began = new Set<number>();
    install.run();
    await expect
      .poll(
        () => {
          const at = statSync(mark, { throwIfNoEntry: false })?.mtimeMs;
          const word = install.record<string>("upgrade.json");
          if (at !== undefined && word === "began") began.add(at);
          return word;
        },
        { timeout: 60_000, interval: 1 },
      )
      .toBe("ended");
    expect(began.size).toBeGreaterThan(2);
  });

  it("marks the vacuum a start owes to an earlier upgrade as it marks an upgrade", async () => {
    const install = await supervised();
    await install.swap("serve");
    const first = install.run();
    await install.healthy();
    first.signal("SIGTERM");
    await first.exited;
    expect(install.record("upgrade.json"), "the witness").toBeNull();
    withInstanceDatabase(install.database, (db) => {
      db.exec("INSERT INTO instance (key, value) VALUES ('vacuum_owed', '1')");
    });

    install.run();
    await expect
      .poll(() => install.record("upgrade.json"), {
        timeout: 60_000,
        interval: 50,
      })
      .toBe("ended");
  });

  it("puts the old release back when the server program no longer reports the new release at the settle", async () => {
    const install = await supervised();
    await install.swap("serve");
    const run = install.run();
    await install.healthy();
    install.replace(
      "marfa-server",
      `#!/bin/sh\necho 'marfa-server ${REPORTS_OTHER}'\n`,
    );
    expect(await run.exited, run.said()).toBe(75);
    expect(last(install)?.reason).toContain(
      `marfa-server reports 'marfa-server ${REPORTS_OTHER}'`,
    );
    expectOldPrograms(install);
  });

  it("puts the old release back when a program does not report the new release, and answers that it is restarting into the old one", async () => {
    const install = await supervised();
    const reader = await install.itemReader();
    await install.swap("serve");
    // The new `marfa` answers only when told, which holds the settle open.
    const answer = join(install.root, "answer");
    const asked = join(install.root, "marfa-asked");
    install.replace(
      ".marfa.next",
      `#!/bin/sh
echo "$0" >> '${asked}'
while [ ! -e '${answer}' ]; do sleep 0.05; done
echo 'marfa ${REPORTS_OTHER}'
`,
    );
    const run = install.run();
    await install.healthy();
    await expect
      .poll(() => existsSync(asked), { timeout: 60_000, interval: 50 })
      .toBe(true);

    // The server reads the database from four connections. With each held, a
    // read of the update waits, and is answered while the server is stopping,
    // which clears the hold.
    await install.setFault("hold:read-hydration");
    const held = Array.from({ length: 4 }, () => reader());
    await expect
      .poll(() => install.waitingAt("hold:read-hydration"), {
        timeout: 60_000,
        interval: 50,
      })
      .toBe(4);
    const reading = install.client.getUpdate();
    await sleep(1_000);
    writeFileSync(answer, "");
    const read = await reading;
    expect(read.data.progress).toEqual({
      state: "restarting",
      release: OLD_RELEASE,
    });
    await Promise.all(held);

    expect(await run.exited, run.said()).toBe(75);
    expect(readFileSync(asked, "utf8")).toContain(
      `${join(install.programs, "marfa")}\n`,
    );
    const ended = last(install)!;
    expect(ended).toMatchObject({
      outcome: "rolled_back",
      release: NEW_RELEASE,
    });
    expect(ended.reason).toContain(`marfa reports 'marfa ${REPORTS_OTHER}'`);
    expect(ended.reason).toContain(
      `marfa-server reports 'marfa-server ${NEW_RELEASE}'`,
    );
    expect(ended.reason).toContain(`release ${OLD_RELEASE} was put back`);
    expectOldPrograms(install);
    await expectOldRuns(install, "rolled_back");
  });

  it(
    "keeps how a settled update ended though its record cannot be removed",
    ON_MACOS,
    async () => {
      const install = await supervised();
      await install.swap("serve");
      install.run();
      await install.healthy();
      // Locked only once the start is counted, so that nothing but the removal fails.
      const record = join(install.dir, "data", "update", "pending.json");
      expect(spawnSync("chflags", ["uchg", record]).status).toBe(0);
      try {
        // The witness: the removal was tried and failed.
        await expect
          .poll(() => install.log(), { timeout: 60_000, interval: 200 })
          .toContain("update's record could not be cleared");
        expect(install.record("pending.json")).not.toBeNull();
        const read = (await install.client.getUpdate()).data;
        expect(read.last).toMatchObject({
          outcome: "succeeded",
          release: NEW_RELEASE,
        });
        expect(read.progress).toEqual({ state: "idle", release: null });
        install.announce(LATER_RELEASE);
        await install.check();
        const refused = await refusedStart(install);
        expect(refused.details.release).toBe(NEW_RELEASE);
        expect(refused.message).toContain(
          "succeeded, but its record could not be removed",
        );
        expect(refused.details.step).toContain(`remove ${record}`);
      } finally {
        spawnSync("chflags", ["nouchg", record]);
      }
    },
  );

  // The claim is an elapsed time, so a second run is not the same test.
  it(
    "keeps a success it cannot write as the last update, never ends or puts back that release, and refuses a start until it is written",
    { retry: 0 },
    async () => {
      const install = await supervised();
      await install.swap("serve");
      const partial = unwritable(install, "last.json");
      const began = Date.now();
      const limit = 30_000;
      const run = install.run({
        env: { MARFA_TEST_TRIAL_LIMIT_MS: String(limit) },
      });
      await install.healthy();
      await marked(install, "succeeded");
      expect(install.record("pending.json")).toBeNull();
      expect(last(install)).toBeNull();
      const read = (await install.client.getUpdate()).data;
      expect(read.release).toBe(NEW_RELEASE);
      expect(read.last).toMatchObject({
        outcome: "succeeded",
        release: NEW_RELEASE,
      });
      expect(read.progress).toEqual({ state: "idle", release: null });
      expectNewPrograms(install);

      // A start that settled is not ended when its limit passes, nor put back.
      await sleep(Math.max(0, began + limit + 3_000 - Date.now()));
      expect(run.running(), run.said()).toBe(true);
      await install.healthy();
      expectNewPrograms(install);

      install.announce(LATER_RELEASE);
      await install.check();
      const before = await startsAudited(install);
      const refused = await refusedStart(install);
      expect(refused.details.release).toBe(NEW_RELEASE);
      expect(refused.details.step).toBe(
        `On this server's host, free disk space where ${join(install.dir, "data", "update")} is, then start the update again.`,
      );
      expect(await startsAudited(install)).toBe(before);
      expect(markerOf(install, "succeeded")).not.toBeNull();

      // The witness: once the outcome can be written, the start writes it and is taken.
      rmSync(partial, { recursive: true });
      const begun = await install.client.startUpdate();
      expect(begun.status, JSON.stringify(begun.error)).toBe(202);
      expect(await startsAudited(install)).toBe(before + 1);
      expect(markerOf(install, "succeeded")).toBeNull();
      expect(last(install)).not.toBeNull();
    },
  );

  it("starts on a full disk and answers how the last update ended", async () => {
    const install = await supervised();
    await install.swap("serve");
    const unwritten = unwritable(install, "last.json");
    const run = install.run();
    await install.healthy();
    const ended = await marked(install, "succeeded");
    // With the record's writes failing too, nothing but renames and removals can be done there.
    const uncounted = unwritable(install, "pending.json");
    run.signal("SIGTERM");
    await run.exited;

    const again = install.run();
    await install.healthy();
    const read = (await install.client.getUpdate()).data;
    expect(read.release).toBe(NEW_RELEASE);
    expect(read.last).toMatchObject({
      outcome: "succeeded",
      release: NEW_RELEASE,
      finished_at: ended.finished_at,
    });
    expect(read.progress).toEqual({ state: "idle", release: null });
    expect(markerOf(install, "succeeded")).not.toBeNull();
    expect(last(install)).toBeNull();
    expect(again.running(), again.said()).toBe(true);
    expect(existsSync(uncounted)).toBe(true);
    expect(existsSync(unwritten)).toBe(true);
    expectNewPrograms(install);
  });

  it("ends a half-swapped update as failed with the step for the host when the old release cannot be put back, and puts the old marfa back", async () => {
    const install = await supervised();
    await install.swap("serve");
    const asked = join(install.root, "marfa-asked");
    install.replace(
      ".marfa.next",
      `#!/bin/sh
echo "$0" >> '${asked}'
echo 'marfa ${REPORTS_OTHER}'
`,
    );
    install.replace(".marfa-server.previous", REFUSES);
    const run = install.run();
    await install.healthy();
    expect(await progress(install)).toEqual({
      state: "settling",
      release: NEW_RELEASE,
    });

    const ended = await outcome(install, "failed");
    expect(ended.reason).toContain(`release ${OLD_RELEASE} cannot be put back`);
    expect(ended.reason).toContain(
      `Install release ${NEW_RELEASE} on this host`,
    );
    expect(readFileSync(asked, "utf8")).toContain(
      `${join(install.programs, "marfa")}\n`,
    );
    expect(install.digest(join(install.programs, "marfa"))).toBe(
      install.before.marfa,
    );
    expect(install.digest(join(install.programs, "marfa-server"))).toBe(
      install.next.server,
    );
    expect(install.record("pending.json")).not.toBeNull();
    expect(await progress(install)).toEqual({ state: "idle", release: null });
    expect(run.running(), run.said()).toBe(true);
  });

  it("reports a half-swapped update as failed with the step for the host when the new marfa is gone and the database has changed", async () => {
    const install = await supervised();
    await install.swap("serve");
    rmSync(next(install));
    install.replace(
      ".marfa-server.previous",
      `#!/bin/sh
echo '{"schema":1,"standing":"current"}'
`,
    );
    install.run();
    const ended = await outcome(install, "failed");
    expect(ended.reason).toContain("changed the database's schema");
    expect(ended.reason).toContain(
      `Install release ${NEW_RELEASE} on this host`,
    );
    expect(install.digest(join(install.programs, "marfa-server"))).toBe(
      install.next.server,
    );
    await install.healthy();
    expect(await progress(install)).toEqual({ state: "idle", release: null });
  });

  it("keeps starting the new server with the old marfa when the new marfa cannot be put in place, counting nothing and never putting the old server back", async () => {
    const install = await supervised();
    await install.swap("exit 78");
    const schema = userVersion(install);
    // The old release will not open a database a newer one wrote, and a folder
    // where the old `marfa` is kept aside stops the new one taking its place.
    setUserVersion(install, schema + 1);
    mkdirSync(join(install.programs, ".marfa.previous", "in-the-way"), {
      recursive: true,
    });
    await endsWith(install, 75);

    const ended = last(install)!;
    expect(ended).toMatchObject({ outcome: "failed", release: NEW_RELEASE });
    expect(ended.reason).toContain("marfa could not be put in place");
    expect(ended.reason).toContain(
      `Install release ${NEW_RELEASE} on this host`,
    );
    expect(starts(install)).toBe(1);
    expect(install.digest(join(install.programs, "marfa"))).toBe(
      install.before.marfa,
    );

    install.behave("exit 3");
    await endsWith(install, 3);
    await endsWith(install, 3);
    expect(starts(install), "no later start is counted").toBe(1);

    // Now the old server could open the database again, so that only the
    // update's having ended keeps the settle from putting it back.
    setUserVersion(install, schema);
    install.behave("serve");
    const run = install.run();
    await install.healthy();
    const read = (await install.client.getUpdate()).data;
    expect(read.release).toBe(NEW_RELEASE);
    expect(read.progress).toEqual({ state: "idle", release: null });
    expect(read.last).toMatchObject({ outcome: "failed" });
    await expect
      .poll(() => install.log(), { timeout: 60_000, interval: 200 })
      .toContain("programs are still not all in place");
    expect(install.digest(join(install.programs, "marfa-server"))).toBe(
      install.next.server,
    );
    expect(
      install.digest(join(install.programs, ".marfa-server.previous")),
    ).toBe(install.before.server);
    expect(last(install)).toEqual(ended);
    expect(starts(install)).toBe(1);
    expect(run.running(), run.said()).toBe(true);
  });
});

describe("marfa server run counts and times the starts of a new release", () => {
  it("counts a start of the new release before it runs any program of it", async () => {
    const install = await supervised();
    await install.swap("exit 1");
    expect(starts(install)).toBe(0);
    await endsWith(install, 75);
    const [first] = install.asked();
    expect(JSON.parse(first!.slice("asked ".length))).toMatchObject({
      starts: 1,
    });
  });

  it("runs the new release when it cannot count the start, and counts the next start once it can", async () => {
    const install = await supervised();
    await install.swap("exit 1");
    const uncounted = unwritable(install, "pending.json");
    const run = await endsWith(install, 75);
    expect(run.said()).toContain("could not be counted");
    expect(install.starts()).toEqual(["start"]);
    expect(starts(install)).toBe(0);

    // The witness: with room, the same start is counted.
    rmSync(uncounted, { recursive: true });
    await endsWith(install, 75);
    expect(install.starts()).toEqual(["start", "start"]);
    expect(starts(install)).toBe(1);
  });

  it("starts and settles a new release on a disk too full to count its start", async () => {
    const install = await supervised();
    await install.swap("serve");
    // Stands in for a full disk: the record cannot be written again, though `last.json` can.
    unwritable(install, "pending.json");
    const run = install.run();
    await install.healthy();
    expect(starts(install)).toBe(0);
    expect(run.said()).toContain("could not be counted");
    expect((await settled(install)).outcome).toBe("succeeded");
    expectNewPrograms(install);
    expect(run.running(), run.said()).toBe(true);
  });

  // The claim is an elapsed time, so a second run is not the same test.
  it(
    "waits 30 seconds for the last server of the install to let go, and counts and puts back nothing while it holds on",
    { retry: 0 },
    async () => {
      const install = await supervised();
      await install.swap("exit 1");
      // Each of the three locks alone is waited for. A run that waits for
      // nothing counts its start and ends well within these 3 seconds.
      const soon = { MARFA_TEST_LET_GO_MS: "3000" };
      for (const lock of ["database", "blobs", "socket"] as const) {
        const holder = await install.lingeringServer(lock);
        const run = await endsWith(install, 75, soon);
        expect(run.said(), lock).toContain("still holds");
        expect(starts(install), lock).toBe(0);
        expect(install.asked(), lock).toEqual([]);
        holder.signal("SIGTERM");
        await holder.exited;
      }

      const lingering = await install.lingeringServer();

      const began = Date.now();
      const refused = await endsWith(install, 75);
      expect(Date.now() - began).toBeGreaterThanOrEqual(30_000);
      expect(refused.said()).toContain("still holds");
      expect(refused.said()).toContain("after 30 seconds");
      expect(starts(install)).toBe(0);
      expect(install.asked()).toEqual([]);
      lingering.signal("SIGTERM");
      await lingering.exited;

      // Two starts that end, so that the next would put the old release back.
      await endsWith(install, 75);
      await endsWith(install, 75);
      expect(starts(install)).toBe(2);
      const again = await install.lingeringServer();
      const held = await endsWith(install, 75, soon);
      expect(held.said()).toContain("still holds");
      expect(starts(install)).toBe(2);
      expect(install.digest(join(install.programs, "marfa-server"))).toBe(
        install.next.server,
      );
      expect(last(install)).toBeNull();

      again.signal("SIGTERM");
      await again.exited;
      await endsWith(install, 75);
      expect(last(install)?.outcome).toBe("rolled_back");
      expectOldPrograms(install);
    },
  );

  it("ends a start that has not settled within its limit, keeps it counted, and names the limit when it puts the old release back", async () => {
    const install = await supervised();
    await install.swap("hang");
    const env = { MARFA_TEST_TRIAL_LIMIT_MS: "5000" };
    const why = "did not settle within 5 seconds of starting";
    for (const round of [1, 2]) {
      const run = await endsWith(install, 75, env);
      expect(run.said()).toContain(why);
      expect(starts(install)).toBe(round);
      expect(install.starts()).toHaveLength(round);
    }
    await endsWith(install, 75, env);
    const ended = last(install)!;
    expect(ended.outcome).toBe("rolled_back");
    expect(ended.reason).toContain("ended 2 times before it settled");
    expect(ended.reason).toContain(why);
    expectOldPrograms(install);
  });

  // The claim is an elapsed time, so a second run is not the same test.
  it(
    "times a database upgrade apart from the start, ends one that outlasts its own limit, and times the start again from its end",
    { retry: 0 },
    async () => {
      const install = await supervised();
      await install.swap("upgrade-hang");
      const began = Date.now();
      const upgrading = await endsWith(install, 75, {
        MARFA_TEST_TRIAL_LIMIT_MS: "3000",
        MARFA_TEST_UPGRADE_LIMIT_MS: "6000",
      });
      expect(Date.now() - began).toBeGreaterThanOrEqual(6_000);
      expect(upgrading.said()).toContain(
        "showed no progress in upgrading the database for 6 seconds",
      );
      expect(starts(install)).toBe(1);

      install.forgetAsked();
      install.behave("upgrade-then-hang 7");
      const again = Date.now();
      const upgraded = await endsWith(install, 75, {
        MARFA_TEST_TRIAL_LIMIT_MS: "4000",
        MARFA_TEST_UPGRADE_LIMIT_MS: "60000",
      });
      expect(Date.now() - again).toBeGreaterThanOrEqual(7_000 + 4_000);
      expect(install.starts()).toEqual(["start", "upgraded"]);
      const why = "did not settle within 4 seconds of upgrading the database";
      expect(upgraded.said()).toContain(why);
      expect(starts(install)).toBe(2);

      await endsWith(install, 75);
      expect(last(install)?.outcome).toBe("rolled_back");
      expect(last(install)?.reason).toContain(why);
    },
  );

  // The claim is an elapsed time, so a second run is not the same test.
  it(
    "gives a database upgrade its limit again each time the server marks that it got further",
    { retry: 0 },
    async () => {
      const install = await supervised();
      await install.swap("upgrade-gets-further 9");
      const began = Date.now();
      const run = await endsWith(install, 75, {
        MARFA_TEST_TRIAL_LIMIT_MS: "3000",
        MARFA_TEST_UPGRADE_LIMIT_MS: "5000",
      });
      // The last of the nine marks, a second apart, and the limit after it.
      expect(Date.now() - began).toBeGreaterThanOrEqual(8_000 + 5_000);
      expect(run.said()).toContain(
        "showed no progress in upgrading the database for 5 seconds",
      );
      expect(starts(install)).toBe(1);
    },
  );

  it("ends with status 75 when the new release ends before it settles, whatever its status, and puts the old release back after two such starts", async () => {
    const install = await supervised();
    await install.swap("exit 0");
    const first = await endsWith(install, 75);
    expect(first.said()).toContain("ended before it settled (exit status 0)");
    install.behave("exit 1");
    const second = await endsWith(install, 75);
    expect(second.said()).toContain("ended before it settled (exit status 1)");
    expect(starts(install)).toBe(2);
    expect(last(install)).toBeNull();

    await endsWith(install, 75);
    expect(install.starts(), "the new release is not run again").toHaveLength(
      2,
    );
    expect(last(install)).toMatchObject({
      outcome: "rolled_back",
      release: NEW_RELEASE,
    });
    expectOldPrograms(install);
    await expectOldRuns(install, "rolled_back");
  });

  it("does not count a start that a stop asked of the service ended", async () => {
    const install = await supervised();
    await install.swap("hang");
    const run = install.run();
    await expect
      .poll(() => install.starts(), { timeout: 60_000, interval: 50 })
      .toEqual(["start"]);
    expect(starts(install)).toBe(1);
    run.signal("SIGTERM");
    expect(await run.exited, run.said()).toBe(0);
    expect(starts(install)).toBe(0);
    expect(last(install)).toBeNull();
  });

  it("puts the old release back at once when the new release ends with status 78", async () => {
    const install = await supervised();
    await install.swap("exit 78");
    await endsWith(install, 75);
    expect(install.starts()).toHaveLength(1);
    const ended = last(install)!;
    expect(ended.outcome).toBe("rolled_back");
    expect(ended.reason).toContain("exit status 78");
    expect(install.record("pending.json")).toBeNull();
    expectOldPrograms(install);
    await expectOldRuns(install, "rolled_back");
  });

  it("keeps a put-back it cannot write as the last update, and marfa server run writes it before it starts the server once the disk has room", async () => {
    const install = await supervised();
    await install.swap("exit 78");
    const partial = unwritable(install, "last.json");
    await endsWith(install, 75);
    expect(install.starts()).toHaveLength(1);
    expect(markerOf(install, "rolled_back")).toMatchObject({
      to: NEW_RELEASE,
    });
    expect(install.record("pending.json")).toBeNull();
    expect(last(install)).toBeNull();
    expectOldPrograms(install);
    const old = await expectOldRuns(install, "rolled_back");
    const ended = (await install.client.getUpdate()).data.last as Last;
    old.signal("SIGTERM");
    await old.exited;
    expect(last(install)).toBeNull();

    // A server program that only sleeps writes nothing, so the outcome written is the CLI's.
    install.replace(
      "marfa-server",
      `#!/bin/sh
case "$1" in
--version) echo 'marfa-server ${OLD_RELEASE}' ;;
*) exec sleep 600 ;;
esac
`,
    );
    rmSync(partial, { recursive: true });
    const sleeping = install.run();
    await expect
      .poll(() => last(install), { timeout: 60_000, interval: 100 })
      .toMatchObject({
        outcome: "rolled_back",
        release: NEW_RELEASE,
        finished_at: ended.finished_at,
      });
    expect(markerOf(install, "rolled_back")).toBeNull();
    expect(sleeping.running(), sleeping.said()).toBe(true);
  });

  it("ends the update as failed and keeps the new release whole when the old release will not open the database", async () => {
    const install = await supervised();
    await install.swap("exit 78");
    setUserVersion(install, userVersion(install) + 1);
    await endsWith(install, 75);
    const ended = last(install)!;
    expect(ended).toMatchObject({ outcome: "failed", release: NEW_RELEASE });
    expect(ended.reason).toContain(
      `release ${OLD_RELEASE} cannot be put back: release ${OLD_RELEASE} will not open the database`,
    );
    expectNewPrograms(install);
    expect(install.record("pending.json")).toBeNull();
  });

  it("ends the update as failed and keeps the new release whole when the database's schema has changed since the swap", async () => {
    const install = await supervised();
    await install.swap("exit 78");
    loadEarlierDatabase(install);
    await endsWith(install, 75);
    const ended = last(install)!;
    expect(ended.outcome).toBe("failed");
    expect(ended.reason).toMatch(
      new RegExp(`changed the database's schema from \\d+ to ${OLD_SCHEMA}`),
    );
    expectNewPrograms(install);
  });

  it(
    "ends the update as failed and runs the new release again when the old server cannot be moved back into place",
    ON_MACOS,
    async () => {
      const install = await supervised();
      await install.swap("exit 1");
      await endsWith(install, 75);
      await endsWith(install, 75);
      const server = join(install.programs, "marfa-server");
      expect(spawnSync("chflags", ["uchg", server]).status).toBe(0);
      try {
        await endsWith(install, 75);
      } finally {
        spawnSync("chflags", ["nouchg", server]);
      }
      const ended = last(install)!;
      expect(ended.outcome).toBe("failed");
      expect(ended.reason).toContain(
        `release ${OLD_RELEASE} could not be put back:`,
      );
      expectNewPrograms(install);
      expect(install.record("pending.json")).toBeNull();
      install.behave("exit 3");
      await endsWith(install, 3);
      expect(install.starts()).toHaveLength(3);
    },
  );
});

describe("what marfa makes under a umask that opens it to the group", () => {
  /** The folder the run's own shell made, which shows the umask was in force. */
  const witness = (install: Supervised) => join(install.root, "witness");

  it("makes the data folder, the update folder and the files of the update's record private to its account", async () => {
    const install = await supervised();
    await install.swap("exit 1");
    const record = join(install.dir, "data", "update");
    const counted = install.run({ umask: "002" });
    expect(await counted.exited, counted.said()).toBe(75);
    expect(modes(witness(install))).toEqual(["775"]);
    expect(modes(join(record, "pending.json"))).toEqual(["600"]);
    install.behave("exit 78");
    const ended = install.run({ umask: "002" });
    expect(await ended.exited, ended.said()).toBe(75);
    expect(modes(join(record, "last.json"))).toEqual(["600"]);

    const data = join(install.dir, "data");
    renameSync(data, join(install.root, "data-kept"));
    install.run({ umask: "002" });
    await install.healthy();
    expect(modes(data, record, join(record, "supervisor.lock"))).toEqual([
      "700",
      "700",
      "600",
    ]);
  });

  it(
    "gives what marfa server run creates without a mode of its own no bits for group or others",
    ON_MACOS,
    async () => {
      const install = await supervised();
      install.service.signal("SIGTERM");
      expect(await install.service.exited).toBe(0);
      const logs = join(install.home, "Library", "Logs", "Marfa");
      rmSync(logs, { recursive: true });
      install.run({ umask: "002" });
      await install.healthy();
      expect(modes(witness(install))).toEqual(["775"]);
      expect(modes(logs)).toEqual(["700"]);
    },
  );

  it("makes each folder above the install folder writable by its own account alone", async () => {
    const install = await supervised({
      dir: ["srv", "apps", "marfa"],
      umask: "002",
    });
    expect(modes(witness(install))).toEqual(["775"]);
    const above = join(install.root, "srv");
    expect(modes(above, join(above, "apps"), install.dir)).toEqual([
      "755",
      "755",
      "700",
    ]);
  });
});
