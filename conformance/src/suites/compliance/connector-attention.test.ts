import { randomUUID } from "node:crypto";
import { afterAll, beforeAll, expect, it } from "vitest";
import { MarfaClient } from "../../client/api.js";
import { controlRequest } from "../../utils/control-request.js";
import {
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  type FreshServer,
} from "../../utils/fresh-server.js";
import { DAY_MS, HOUR_MS } from "../../utils/moved-clock.js";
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

async function said(id: string): Promise<Concern | undefined> {
  const mine = (await connectorConcerns()).filter(
    (concern) => concern.reference === id,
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

async function run(
  by: MarfaClient,
  id: string,
  outcome: "succeeded" | "failed",
  error?: string,
): Promise<void> {
  const reported = await by.reportConnectorRun(
    {
      outcome,
      started_at: "2026-01-01T00:00:00.000Z",
      finished_at: "2026-01-01T00:00:01.000Z",
      ...(error === undefined ? {} : { error }),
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
