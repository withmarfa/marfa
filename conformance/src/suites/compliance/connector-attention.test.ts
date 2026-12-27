import { randomUUID } from "node:crypto";
import { afterAll, beforeAll, expect, it } from "vitest";
import { MarfaClient } from "../../client/api.js";
import { controlRequest } from "../../utils/control-request.js";
import {
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  type FreshServer,
} from "../../utils/fresh-server.js";
import {
  DAY_MS,
  HOUR_MS,
  jumpClock,
  MINUTE_MS,
} from "../../utils/moved-clock.js";
import { withInstanceDatabase } from "../../utils/instance-database.js";
import { linkedHost } from "../../utils/plugin-connector.js";
import {
  connectorOn,
  type RegisteredConnector,
} from "../../utils/registered-connector.js";

// A server of its own: the tests move its clock, and the attention list is the whole instance's.
let server: FreshServer;
let owner: MarfaClient;

beforeAll(async () => {
  server = await bootFreshServer("connector-attention");
  owner = new MarfaClient({
    baseUrl: server.apiUrl,
    controlSocket: server.controlSocket,
  });
}, FRESH_SERVER_TIMEOUT_MS);

afterAll(async () => {
  await server?.stop();
}, FRESH_SERVER_TIMEOUT_MS);

interface Concern {
  kind: string;
  reference: string;
  title: string;
  description: string;
}

async function connectorConcerns(): Promise<Concern[]> {
  const listed = await controlRequest(server.controlSocket, "/attention");
  expect(listed.status).toBe(200);
  const { data } = listed.body as { data: Concern[] };
  expect(data.filter((concern) => concern.kind === "unavailable")).toEqual([]);
  return data.filter((concern) => concern.kind === "connector");
}

async function said(reference: string): Promise<Concern | undefined> {
  const mine = (await connectorConcerns()).filter(
    (concern) => concern.reference === reference,
  );
  expect(mine.length).toBeLessThanOrEqual(1);
  return mine[0];
}

const QUIET = {
  title: expect.stringMatching(/ has gone quiet$/),
  description: "Nothing heard from it for more than a day.",
};

async function silentFor(ms: number): Promise<void> {
  await server.advanceClock(ms);
}

async function whileAhead(work: () => Promise<void>): Promise<void> {
  await jumpClock(server, 365 * DAY_MS);
  try {
    await work();
  } finally {
    await jumpClock(server, -365 * DAY_MS);
  }
}

async function heartbeat(by: MarfaClient, id: string): Promise<void> {
  const beat = await by.sendConnectorHeartbeat(id);
  expect(beat.status, JSON.stringify(beat.error)).toBe(200);
}

async function run(
  by: MarfaClient,
  id: string,
  outcome: "succeeded" | "failed",
  error?: string,
  summary?: string,
): Promise<void> {
  const reported = await by.reportConnectorRun(
    {
      outcome,
      started_at: "2026-01-01T00:00:00.000Z",
      finished_at: "2026-01-01T00:00:01.000Z",
      ...(error === undefined ? {} : { error }),
      ...(summary === undefined ? {} : { summary }),
    },
    id,
  );
  expect(reported.status, JSON.stringify(reported.error)).toBe(201);
}

async function reportProblems(
  by: MarfaClient,
  id: string,
  problems: Record<string, string>,
): Promise<void> {
  const process = randomUUID();
  const held = await by.takeConnectorHold(id, process);
  expect(held.status, JSON.stringify(held.error)).toBe(200);
  const stored = await by.replaceConnectorState(id, {
    process,
    state: {},
    problems,
  });
  expect(stored.status, JSON.stringify(stored.error)).toBe(200);
}

async function control(
  held: RegisteredConnector,
  act: "pause" | "resume",
): Promise<void> {
  const done = await owner.controlConnector(held.plugin, act);
  expect(done.status, JSON.stringify(done.error)).toBe(200);
}

async function assign(
  held: RegisteredConnector,
  host: string | null,
): Promise<void> {
  const done = await owner.assignConnector(held.plugin, host);
  expect(done.status, JSON.stringify(done.error)).toBe(200);
}

it("lists a source whose key was replaced once, with its problems, and as quiet only a day after its next key was last heard", async () => {
  const held = await connectorOn(server, "Replaced");
  await reportProblems(held.client, held.id, { feed: "Feed unavailable" });
  await silentFor(DAY_MS - HOUR_MS);
  const next = await held.remint();
  const registered = await next.client.registerConnector({ name: "Replaced" });
  const { id } = registered.data;

  await silentFor(2 * HOUR_MS);
  const concerns = await connectorConcerns();
  expect(
    concerns.filter((one) => one.description.includes("Feed unavailable")),
  ).toEqual([
    expect.objectContaining({
      reference: id,
      description: "It reports a problem: Feed unavailable.",
    }),
  ]);
  await reportProblems(next.client, id, {});
  expect(await said(id)).toBeUndefined();

  // The witness: the same registration, silent, is listed.
  await silentFor(DAY_MS);
  expect(await said(id)).toMatchObject(QUIET);
});

it("goes on listing a silent connector as quiet once its host mints a key that never registers", async () => {
  const held = await connectorOn(server, "Never registered");
  await silentFor(DAY_MS + HOUR_MS);
  expect(await said(held.id)).toMatchObject(QUIET);
  await held.remint();
  expect(await said(held.id)).toMatchObject(QUIET);
});

it("lists nothing of a connector assigned to no host, and counts its silence from its next assignment", async () => {
  const held = await connectorOn(server, "Unassigned");
  await run(held.client, held.id, "failed", "The feed is gone");
  await reportProblems(held.client, held.id, { feed: "Feed unavailable" });
  expect(await said(held.id)).toMatchObject({
    title: "Unassigned failed its last run",
  });
  await assign(held, null);
  expect(await said(held.id)).toBeUndefined();
  await silentFor(DAY_MS + HOUR_MS);
  expect(await said(held.id)).toBeUndefined();

  const other = await linkedHost(server, `attention ${randomUUID()}`);
  await assign(held, other.id);
  const failing = {
    title: "Unassigned failed its last run",
    description:
      "The last run failed: The feed is gone. It reports a problem: Feed unavailable.",
  };
  expect(await said(held.id)).toMatchObject(failing);
  await silentFor(DAY_MS - HOUR_MS);
  expect(await said(held.id)).toMatchObject(failing);
  // Naming the host the connector already has is no new assignment.
  await assign(held, other.id);
  await silentFor(2 * HOUR_MS);
  expect(await said(held.id)).toMatchObject({
    description: `${failing.description} ${QUIET.description}`,
  });

  const removed = await owner.removeConnectorHost(other.id);
  expect(removed.status, JSON.stringify(removed.error)).toBe(200);
  expect(await said(held.id)).toBeUndefined();
});

it("never says a paused connector has gone quiet, still tells its failed run and its problems, and counts its silence from when it is resumed", async () => {
  const silent = await connectorOn(server, "Paused");
  const failing = await connectorOn(server, "Paused failing");
  await run(failing.client, failing.id, "failed", "The feed is gone.");
  await reportProblems(failing.client, failing.id, { feed: "Unavailable" });
  await control(silent, "pause");
  await control(failing, "pause");
  await silentFor(DAY_MS + HOUR_MS);
  expect(await said(silent.id)).toBeUndefined();
  expect(await said(failing.id)).toMatchObject({
    title: "Paused failing failed its last run",
    description:
      "The last run failed: The feed is gone. It reports a problem: Unavailable.",
  });

  await control(silent, "resume");
  expect(await said(silent.id)).toBeUndefined();
  await silentFor(DAY_MS - HOUR_MS);
  expect(await said(silent.id)).toBeUndefined();
  // Resuming a connector that is not paused changes nothing.
  await control(silent, "resume");
  await silentFor(2 * HOUR_MS);
  expect(await said(silent.id)).toMatchObject(QUIET);
});

it("calls a connector quiet a day after its key first registered, however often that key registers again", async () => {
  const held = await connectorOn(server, "Restarted");
  await silentFor(DAY_MS + HOUR_MS);
  const next = await held.remint();
  const start = async () => {
    const started = await next.client.registerConnector({ name: "Restarted" });
    expect([started.status, started.data.id]).toEqual([200, held.id]);
  };
  await start();
  expect(await said(held.id)).toBeUndefined();
  for (let half = 0; half < 2; half += 1) {
    await silentFor(DAY_MS / 2 - MINUTE_MS);
    await start();
    expect(await said(held.id)).toBeUndefined();
  }
  await silentFor(HOUR_MS);
  await start();
  expect(await said(held.id)).toMatchObject(QUIET);
});

it("takes no time far ahead of the clock as word from a connector, and a clock set back by a minute as no silence", async () => {
  let held!: RegisteredConnector;
  let unstarted!: RegisteredConnector;
  await whileAhead(async () => {
    unstarted = await connectorOn(server, "Ahead", { register: false });
    held = await connectorOn(server, "Ahead");
    await heartbeat(held.client, held.id);
    await run(held.client, held.id, "succeeded");
    expect(await said(held.id)).toBeUndefined();
    expect(await said(unstarted.plugin)).toBeUndefined();
  });
  expect(await said(held.id)).toMatchObject(QUIET);
  expect(await said(unstarted.plugin)).toBeDefined();

  await heartbeat(held.client, held.id);
  await jumpClock(server, -MINUTE_MS);
  try {
    expect(await said(held.id)).toBeUndefined();
  } finally {
    await jumpClock(server, MINUTE_MS);
  }
  await silentFor(DAY_MS + HOUR_MS);
  expect(await said(held.id)).toMatchObject(QUIET);
});

it("keeps, lists and judges a connector's runs in the order it reported them, though a clock that ran ahead dated some later", async () => {
  const held = await connectorOn(server, "Ordered");
  const report = (outcome: "succeeded" | "failed", summary: string) =>
    run(held.client, held.id, outcome, undefined, summary);
  await whileAhead(async () => {
    for (let n = 1; n <= 99; n += 1) {
      await report("succeeded", `ahead ${String(n)}`);
    }
    await report("failed", "ahead 100");
  });
  expect(await said(held.id)).toMatchObject({
    title: "Ordered failed its last run",
  });
  await report("succeeded", "after");
  expect(await said(held.id)).toBeUndefined();

  const registration = await owner.getConnector(held.id);
  expect(registration.data.last_run?.summary).toBe("after");
  const listed: (string | null | undefined)[] = [];
  let cursor: string | undefined;
  do {
    const page = await owner.listConnectorRuns(held.id, { limit: 60, cursor });
    expect(page.status, JSON.stringify(page.error)).toBe(200);
    listed.push(...page.data.data.map((one) => one.summary));
    cursor = page.data.next_cursor ?? undefined;
  } while (cursor !== undefined);
  expect(listed).toEqual([
    "after",
    ...Array.from({ length: 99 }, (_, n) => `ahead ${String(100 - n)}`),
  ]);
});

it("lists a connector with no registration by its plugin, once a day has passed since it was last expected to start", async () => {
  const held = await connectorOn(server, "Unstarted", { register: false });
  const host = await owner.getConnectorHost(held.hostId);
  expect(host.status, JSON.stringify(host.error)).toBe(200);
  const unstarted = {
    kind: "connector",
    reference: held.plugin,
    title: `The connector of plugin ${held.plugin} hasn't started`,
    description: `The connector host ${host.data.name} was to start it, but it hasn't registered with this server. Run \`marfa-connector-host status\` on that machine to see why. If that machine no longer runs connectors, choose another host with \`marfa plugins assign ${held.plugin} --host <HOST>\`.`,
  };
  await silentFor(DAY_MS - HOUR_MS);
  expect(await said(held.plugin)).toBeUndefined();
  await silentFor(2 * HOUR_MS);
  expect(await said(held.plugin)).toEqual(unstarted);
  const next = await held.remint();
  expect(await said(held.plugin)).toEqual(unstarted);

  await control(held, "pause");
  expect(await said(held.plugin)).toBeUndefined();
  await control(held, "resume");
  expect(await said(held.plugin)).toBeUndefined();
  await silentFor(DAY_MS + HOUR_MS);
  expect(await said(held.plugin)).toEqual(unstarted);

  const started = await next.client.registerConnector({ name: "Unstarted" });
  expect(started.status, JSON.stringify(started.error)).toBe(201);
  expect(await said(held.plugin)).toBeUndefined();
  await silentFor(DAY_MS + HOUR_MS);
  expect(await said(started.data.id)).toMatchObject(QUIET);
  expect(await said(held.plugin)).toBeUndefined();

  // As a connector host does before the next version starts.
  const deleted = await next.client.deleteConnector(started.data.id);
  expect(deleted.status, JSON.stringify(deleted.error)).toBe(200);
  expect(await said(held.plugin)).toBeUndefined();
  await silentFor(DAY_MS + HOUR_MS);
  expect(await said(held.plugin)).toEqual(unstarted);
  await assign(held, null);
  expect(await said(held.plugin)).toBeUndefined();
});

it("judges each connector when the times in another's record do not read", async () => {
  const unread = await connectorOn(server, "Unread");
  const reads = await connectorOn(server, "Reads");
  for (const held of [unread, reads]) {
    await run(held.client, held.id, "failed", "Service unavailable.");
  }
  const failed = { description: "The last run failed: Service unavailable." };
  withInstanceDatabase(server.sqlitePath, (db) => {
    db.prepare(
      "UPDATE plugin_connectors SET run_requested_at = 'soon', expected_from = 'soon' WHERE plugin = ?",
    ).run(unread.plugin);
  });
  expect(await said(reads.id)).toMatchObject(failed);
  expect(await said(unread.id)).toMatchObject(failed);
  // The list is the whole server's, and other reads of this record refuse.
  const removed = await owner.removePlugin(unread.plugin);
  expect(removed.status, JSON.stringify(removed.error)).toBe(200);
});

it("ends the error of a connector's last run as a sentence, whatever it ends with", async () => {
  const held = await connectorOn(server, "Worded");
  await reportProblems(held.client, held.id, { feed: "Feed unavailable" });
  for (const [error, sentence] of [
    ["Each is owner/repo or owner/*", "Each is owner/repo or owner/*."],
    ["The feed is gone.", "The feed is gone."],
    ["Is the feed gone?", "Is the feed gone?"],
    ["The feed is gone!", "The feed is gone!"],
    ["Still waiting…", "Still waiting…"],
    ["Still waiting...", "Still waiting..."],
    ["It answered “gone.”", "It answered “gone.”"],
    ['It answered "gone"', 'It answered "gone".'],
    ["It timed out (30 seconds)", "It timed out (30 seconds)."],
    ["The feed is gone \n", "The feed is gone."],
  ] as const) {
    await run(held.client, held.id, "failed", error);
    expect((await said(held.id))?.description, error).toBe(
      `The last run failed: ${sentence} It reports a problem: Feed unavailable.`,
    );
  }
  for (const nothing of ["", " "]) {
    await run(held.client, held.id, "failed", nothing);
    expect((await said(held.id))?.description).toBe(
      "The last run failed. It reports a problem: Feed unavailable.",
    );
  }
});
