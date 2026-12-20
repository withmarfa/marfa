import { describe, it, expect, beforeAll, afterAll } from "vitest";
import { MarfaClient } from "../../client/api.js";
import {
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  stopFreshServers,
  type FreshServer,
} from "../../utils/fresh-server.js";
import { codeOf, idOf, send } from "../../utils/inbound-sender.js";
import { connectorOn } from "../../utils/registered-connector.js";
import type { SseEvent } from "../../utils/sse.js";
import {
  collectUntil,
  withStream,
  withStreamAtCursor,
} from "../../utils/stream.js";
import { controlRequest } from "../../utils/control-request.js";
import { pollUntil } from "../../utils/wait.js";

// The lock is a fault: the client serializes its own calls, so concurrent writes never reach contention, and `refuse:write-lock` makes a write wait as for a lock held elsewhere until the write wait is spent, then refuse it.
// Two servers, because the claim is about a setting: one with the write wait at zero, one on the default; against the run's shared server this would change the budget for every other file.
// The housekeeping scheduler is off on the impatient server: `trash-purge` falls due seconds after boot, and a scheduled run that claims the job as the lock is taken fails to record its end, so the housekeeping test's released run would be refused with `409 housekeeping_job_running`.
// A poll interval at the setting's ceiling means the scheduler never claims anything, and a run asked for over HTTP does not wait on a poll.
const SCHEDULER_NEVER_POLLS_MS = "3600000";

let impatient: FreshServer | undefined;
let patient: FreshServer | undefined;

beforeAll(async () => {
  impatient = await bootFreshServer("contention-impatient", {
    MARFA_TEST_TUNING: `write_wait_ms=0,housekeeping_poll_ms=${SCHEDULER_NEVER_POLLS_MS}`,
  });
  patient = await bootFreshServer("contention-patient");
}, 4 * FRESH_SERVER_TIMEOUT_MS);

afterAll(stopFreshServers, 2 * FRESH_SERVER_TIMEOUT_MS);

async function takeLock(server: FreshServer): Promise<{
  release: () => Promise<void>;
}> {
  await server.setFault("refuse:write-lock");
  return { release: () => server.clearFault("refuse:write-lock") };
}

function clientFor(server: FreshServer): MarfaClient {
  return new MarfaClient({
    baseUrl: server.apiUrl,
    apiKey: server.workingKey,
  });
}

function aNote(title: string) {
  return {
    type: "core.note",
    properties: { title, body: "a write that wants the lock" },
  };
}

describe("contention on the write lock", () => {
  it("answers 503 write_contention, never 500", async () => {
    const client = clientFor(impatient!);
    const lock = await takeLock(impatient!);
    try {
      const refused = await client.createItem(aNote("refused"));

      expect(
        refused.ok,
        `the write was not refused while the lock was held: ${String(refused.status)}`,
      ).toBe(false);
      // The point of the line. A `500` says the instance is broken
      // about the one failure that clears itself, and a device retries a
      // `5xx` without counting it against the write
      // (`queue-and-verdicts/environmental-uncounted`), so a `500` would be retryable by
      // accident while naming the wrong reason.
      expect(refused.status).toBe(503);
      expect(refused.error?.error.code).toBe("write_contention");
    } finally {
      await lock.release();
    }

    // The witness. The lock is the whole of it: released, the same write
    // through the same client lands.
    const landed = await client.createItem(aNote("landed"));
    expect(
      landed.ok,
      `the write still failed after the lock was released: ${JSON.stringify(landed.error)}`,
    ).toBe(true);
    expect(landed.status).toBe(201);
  }, 120_000);

  it("refuses a non-atomic bulk page rather than reporting it entry by entry", async () => {
    // A per-entry `errored` outcome is a verdict on the entry, and the
    // page still answers `200` because the rest of it landed. Contention
    // is not a verdict on anything: nothing was written and the next
    // attempt would land. Folded into a `200` it tells a device that
    // retries a `5xx` without counting it there is nothing to retry.
    const client = clientFor(impatient!);
    const lock = await takeLock(impatient!);
    try {
      const page = await client.bulkItems({
        items: [aNote("bulk one"), aNote("bulk two")],
        atomic: false,
      });
      expect(
        page.ok,
        `a contended page answered ${String(page.status)}: ${JSON.stringify(page.data)}`,
      ).toBe(false);
      expect(page.status).toBe(503);
      expect(page.error?.error.code).toBe("write_contention");
    } finally {
      await lock.release();
    }

    // The witness. An entry that is genuinely wrong is still reported
    // beside its siblings at `200`, so what changed is which refusals
    // count as a verdict on an entry and not whether any do.
    const mixed = await client.bulkItems({
      items: [aNote("good"), { type: "NOT a valid type", properties: {} }],
      atomic: false,
    });
    expect(mixed.ok).toBe(true);
    expect(mixed.status).toBe(200);
    expect(mixed.data.counts.errored).toBe(1);
    expect(mixed.data.counts.created).toBe(1);
  }, 120_000);

  it("names the write wait it spent in details.budget_ms", async () => {
    // The wiring from the write wait through config to the
    // retry is otherwise invisible: a server that ignored the variable
    // would answer the same `503` five seconds later, and a fixture
    // asserting the status alone would pass either way.
    const client = clientFor(impatient!);
    const lock = await takeLock(impatient!);
    try {
      const refused = await client.createItem(aNote("budget"));
      expect(refused.status).toBe(503);
      expect(refused.error?.error.details).toMatchObject({ budget_ms: 0 });
    } finally {
      await lock.release();
    }
  }, 120_000);

  it("refuses a housekeeping run, which writes outside a request's transaction", async () => {
    // A housekeeping run writes outside a request's transaction, and this
    // door must still answer `503` as every other one does, not `500`.
    const operator = new MarfaClient({
      baseUrl: impatient!.apiUrl,
      apiKey: impatient!.managementKey,
    });

    // The premise of the whole test: no run of this job has started on this
    // server, so the only runs are the two asked for below.
    const before = await operator.rawRequest<{
      data: {
        name: string;
        running_since: string | null;
        last_started_at: string | null;
      }[];
    }>("/housekeeping");
    expect(before.ok, JSON.stringify(before.error)).toBe(true);
    expect(
      before.data.data.find((job) => job.name === "trash-purge"),
      "the scheduler ran trash-purge on a server booted with it switched off",
    ).toMatchObject({ running_since: null, last_started_at: null });

    const lock = await takeLock(impatient!);
    try {
      const run = await operator.rawRequest("/housekeeping/trash-purge/run", {
        method: "POST",
      });
      expect(
        run.status,
        `a contended housekeeping run answered ${String(run.status)}`,
      ).toBe(503);
      expect(run.error?.error.code).toBe("write_contention");
    } finally {
      await lock.release();
    }

    // The witness: released, the same run is served.
    const served = await operator.rawRequest("/housekeeping/trash-purge/run", {
      method: "POST",
    });
    expect(served.ok, JSON.stringify(served.error)).toBe(true);
  }, 120_000);

  it.each(["impatient", "patient"] as const)(
    "serves cold and warm key reads promptly while another writer is held (%s)",
    async (mode) => {
      const server = mode === "impatient" ? impatient! : patient!;
      const operator = new MarfaClient({
        baseUrl: server.apiUrl,
        apiKey: server.managementKey,
      });
      const minted = await clientFor(server).createKey({
        label: "first-use",
        source: "first-use",
        type_permissions: { "*": "read" },
      });
      expect(minted.status).toBe(201);
      expect(minted.data.last_used_at).toBeNull();
      const read = async () => {
        const response = await fetch(`${server.apiUrl}/items`, {
          headers: { Authorization: `Bearer ${minted.data.key}` },
          signal: AbortSignal.timeout(1000),
        });
        await response.body?.cancel();
        return response.status;
      };
      const readStamp = async () => {
        const listed = await operator.listKeys();
        expect(listed.status).toBe(200);
        return listed.data.data.find((row) => row.id === minted.data.id)!
          .last_used_at;
      };
      expect(await readStamp()).toBeNull();
      const lock = await takeLock(server);
      try {
        expect(await read()).toBe(200);
        expect(await read()).toBe(200);
        expect(await readStamp()).toBeNull();
      } finally {
        await lock.release();
      }
      // A fresh use retries a dropped stamp after the failure throttle.
      await expect
        .poll(
          async () => {
            expect(await read()).toBe(200);
            return readStamp();
          },
          { timeout: 10_000 },
        )
        .toEqual(expect.any(String));
      const stamp = await readStamp();
      const heldAgain = await takeLock(server);
      try {
        expect(await read()).toBe(200);
        expect(await readStamp()).toBe(stamp);
      } finally {
        await heldAgain.release();
      }
    },
    120_000,
  );

  it("refuses a client registration, which writes with no credential", async () => {
    const register = () =>
      fetch(`${impatient!.apiUrl}/oauth/register`, {
        method: "POST",
        headers: { "content-type": "application/json" },
        body: JSON.stringify({
          client_name: "contention",
          redirect_uris: ["https://example.com/callback"],
          token_endpoint_auth_method: "none",
        }),
      });
    const lock = await takeLock(impatient!);
    try {
      const refused = await register();
      expect(
        refused.status,
        `a contended registration answered ${String(refused.status)}`,
      ).toBe(503);
      const body = (await refused.json()) as { error?: { code?: string } };
      expect(body.error?.code).toBe("write_contention");
    } finally {
      await lock.release();
    }

    // The witness: released, the same registration is served.
    const served = await register();
    expect(served.status).toBe(201);
  }, 120_000);

  it("refuses an inbound receipt 503 write_contention and stores nothing, then takes the same receipt once the lock is gone", async () => {
    const own = await connectorOn(impatient!, "contention-receipt");
    const made = await own.client.createInboundEndpoint(own.id);
    expect(made.status).toBe(201);

    const lock = await takeLock(impatient!);
    try {
      const refused = await send(impatient!.apiUrl, made.data.path, "pending");
      expect(
        refused.status,
        `a contended receipt answered ${String(refused.status)}`,
      ).toBe(503);
      expect(codeOf(refused)).toBe("write_contention");
    } finally {
      await lock.release();
    }
    const none = await own.client.listInboundDeliveries(own.id, {
      state: "any",
    });
    expect(none.data.data).toEqual([]);

    // The witness: released, the receipt the sender sends again is stored.
    const id = idOf(await send(impatient!.apiUrl, made.data.path, "pending"));
    const stored = await own.client.listInboundDeliveries(own.id);
    expect(stored.data.data.map((row) => row.id)).toEqual([id]);
  }, 120_000);

  it("waits out a briefly held lock on the default budget", async () => {
    // The second witness, and the one that makes the budget the subject:
    // the same held lock against a server that waits is not a refusal at
    // all, because the holder lets go inside the budget and the retry
    // gets through.
    const client = clientFor(patient!);
    const lock = await takeLock(patient!);
    try {
      // Well inside the five-second default, so the write waits and then
      // lands rather than racing the budget: the margin is the budget
      // itself, which is what keeps this from being a timing test.
      const releasing = new Promise<void>((resolve, reject) => {
        setTimeout(() => void lock.release().then(resolve, reject), 400);
      });

      const landed = await client.createItem(aNote("waited"));
      expect(
        landed.ok,
        `a briefly held lock refused a write on the default budget: ${JSON.stringify(landed.error)}`,
      ).toBe(true);
      expect(landed.status).toBe(201);
      await releasing;
    } finally {
      // Idempotent, and the point of the `finally`: an assertion above
      // that throws before the timer has fired would otherwise leave a
      // process holding the lock for the rest of the run.
      await lock.release();
    }
  }, 120_000);
  it("announces nothing and keeps no item for a write it refused with 503, on the stream open at the time and on a replay", async ({
    signal,
  }) => {
    const client = clientFor(impatient!);
    const titleOf = (e: SseEvent): unknown =>
      (e.data as { item?: { properties?: { title?: unknown } } })?.item
        ?.properties?.title;
    const titles = (events: SseEvent[]): unknown[] => events.map(titleOf);

    const written = await withStreamAtCursor(
      impatient!.apiUrl,
      impatient!.workingKey,
      { signal },
      async (stream) => {
        // The witness that the stream is live for this write: a write that
        // lands is announced, so a refused one that was not is not for want
        // of a subscriber.
        const landed = await client.createItem(aNote("contention-landed"));
        expect(landed.status).toBe(201);
        const landedFrame = await collectUntil(
          stream,
          (seen) => titles(seen).includes("contention-landed"),
          "the write that landed before the lock",
          signal,
        );
        const landedEvent = landedFrame.events.find(
          (e) => titleOf(e) === "contention-landed",
        );

        const lock = await takeLock(impatient!);
        try {
          const refused = await client.createItem(aNote("contention-refused"));
          expect(refused.status).toBe(503);
          expect(refused.error?.error.code).toBe("write_contention");
        } finally {
          await lock.release();
        }

        const sentinel = await client.createItem(aNote("contention-sentinel"));
        expect(sentinel.status).toBe(201);
        const { events } = await collectUntil(
          stream,
          (seen) => titles(seen).includes("contention-sentinel"),
          "the sentinel written after the refused write",
          signal,
        );
        return { live: events, cursor: landedEvent!.id! };
      },
    );
    expect(titles(written.live)).not.toContain("contention-refused");

    const replayed = await withStream(
      impatient!.apiUrl,
      impatient!.workingKey,
      { lastEventId: written.cursor },
      async (stream) => {
        const { events } = await collectUntil(
          stream,
          (seen) => titles(seen).includes("contention-sentinel"),
          "the sentinel in a replay from before the refused write",
          signal,
        );
        return events;
      },
    );
    expect(titles(replayed)).toContain("contention-sentinel");
    expect(titles(replayed)).not.toContain("contention-refused");

    const listed = await client.listItems({ type: "core.note", limit: 100 });
    expect(listed.ok, JSON.stringify(listed.error)).toBe(true);
    const held = listed.data.data.map((item) => item.properties.title);
    expect(held).toContain("contention-sentinel");
    expect(held).not.toContain("contention-refused");
  }, 120_000);

  it("refuses an export with 503 before its stream starts, and records nothing of it", async () => {
    const client = clientFor(impatient!);
    const exportRuns = async (): Promise<number> => {
      const rows = await client.listAudit({ action: "export.run" });
      expect(rows.ok, JSON.stringify(rows.error)).toBe(true);
      return rows.data.data.length;
    };
    const ask = () =>
      fetch(`${impatient!.apiUrl}/export?format=ndjson`, {
        headers: { Authorization: `Bearer ${impatient!.workingKey}` },
      });

    const before = await exportRuns();
    const lock = await takeLock(impatient!);
    try {
      const refused = await ask();
      expect(refused.status).toBe(503);
      expect(refused.headers.get("Content-Type")).toContain("application/json");
      const body = (await refused.json()) as { error?: { code?: string } };
      expect(body.error?.code).toBe("write_contention");
      expect(await exportRuns()).toBe(before);
    } finally {
      await lock.release();
    }

    // The witness: released, the same export streams, and its record is the
    // one entry the refused attempt did not leave.
    const served = await ask();
    expect(served.status).toBe(200);
    expect(served.headers.get("Content-Type")).toContain(
      "application/x-ndjson",
    );
    await served.text();
    expect(await exportRuns()).toBe(before + 1);
  }, 120_000);
});

// A clock move makes housekeeping jobs due, and a write one queues behind a held writer runs before a session renewal, which waits for no write.
async function untilHousekeepingRests(
  server: FreshServer,
  signal: AbortSignal,
): Promise<void> {
  await pollUntil(
    "the housekeeping jobs the clock move made due to finish",
    async () => {
      const clock = await controlRequest(
        server.controlSocket,
        "/_control/test/clock",
      );
      const jobs = await controlRequest(server.controlSocket, "/housekeeping");
      const now = Date.parse(clock.body.now as string);
      const busy = (
        jobs.body.data as {
          running_since: string | null;
          next_run_at: string | null;
        }[]
      ).some(
        (job) =>
          job.running_since !== null ||
          (job.next_run_at !== null && Date.parse(job.next_run_at) <= now),
      );
      return busy ? undefined : true;
    },
    signal,
  );
}

it("serves a session read without waiting for renewal and keeps its durable idle expiry", async ({
  signal,
}) => {
  const server = await bootFreshServer("session-use-contention", {
    MARFA_TEST_TUNING: `housekeeping_poll_ms=${SCHEDULER_NEVER_POLLS_MS}`,
  });
  const read = () =>
    fetch(`${server.apiUrl}/owner/passkeys`, {
      headers: { cookie: server.ownerCookie },
      signal: AbortSignal.timeout(1000),
    });
  type SignIn = { kind: string; last_used_at: string; expires_at: string };
  const session = async () => {
    const listed = await controlRequest(
      server.controlSocket,
      "/owner/sign-ins",
    );
    expect(listed.status).toBe(200);
    const browsers = (listed.body.data as SignIn[]).filter(
      (row) => row.kind === "browser",
    );
    expect(browsers).toHaveLength(1);
    return browsers[0]!;
  };
  const used = async () => {
    const response = await read();
    expect(response.status).toBe(200);
    await response.body?.cancel();
    return session();
  };
  const before = await used();
  await server.advanceClock(61_000);
  await untilHousekeepingRests(server, signal);
  const lock = await takeLock(server);
  try {
    const response = await read();
    expect(response.status).toBe(200);
    expect(response.headers.get("set-cookie")).toBeNull();
    await response.body?.cancel();
    expect(await session()).toEqual(before);
  } finally {
    await lock.release();
  }
  const renewed = await used();
  expect(Date.parse(renewed.last_used_at)).toBeGreaterThan(
    Date.parse(before.last_used_at),
  );
  expect(
    Date.parse(renewed.expires_at) - Date.parse(renewed.last_used_at),
  ).toBe((7 * 86400 + 60) * 1000);
  await server.advanceClock((7 * 86400 + 120) * 1000);
  const expired = await read();
  expect(expired.status).toBe(401);
  await expired.body?.cancel();
}, 120_000);

// The claim is a latency bound: a pass on the second try would pass a slow read.
it(
  "serves a session read promptly while a bulk page holds the writer, and renews once it is let go",
  { retry: 0, timeout: 120_000 },
  async ({ signal }) => {
    const server = await bootFreshServer("session-use-bulk");
    const read = () =>
      fetch(`${server.apiUrl}/owner/passkeys`, {
        headers: { cookie: server.ownerCookie },
        signal: AbortSignal.timeout(5000),
      });
    const lastUsed = async () => {
      const listed = await controlRequest(
        server.controlSocket,
        "/owner/sign-ins",
      );
      expect(listed.status).toBe(200);
      const browsers = (
        listed.body.data as { kind: string; last_used_at: string }[]
      ).filter((row) => row.kind === "browser");
      expect(browsers).toHaveLength(1);
      return browsers[0]!.last_used_at;
    };
    const before = await lastUsed();
    await server.advanceClock(61_000);
    await untilHousekeepingRests(server, signal);
    await server.setFault("hold:bulk-page=2");
    const page = fetch(`${server.apiUrl}/items/bulk`, {
      method: "POST",
      headers: {
        Authorization: `Bearer ${server.workingKey}`,
        "Content-Type": "application/json",
      },
      body: JSON.stringify({
        mode: "upsert",
        items: Array.from({ length: 5 }, (_, i) => ({
          type: "core.note",
          source_id: `session-use-bulk-${String(i)}`,
          properties: { title: `held ${String(i)}` },
        })),
      }),
    });
    try {
      await server.waitForHold("hold:bulk-page", signal);
      const started = Date.now();
      const response = await read();
      const took = Date.now() - started;
      expect(response.status).toBe(200);
      expect(response.headers.get("set-cookie")).toBeNull();
      await response.body?.cancel();
      expect(took).toBeLessThan(600);
      expect(await lastUsed()).toBe(before);
    } finally {
      await server.clearFault("hold:bulk-page");
      expect((await page).status).toBe(200);
    }
    const renewed = await read();
    expect(renewed.status).toBe(200);
    await renewed.body?.cancel();
    expect(Date.parse(await lastUsed())).toBeGreaterThan(Date.parse(before));
  },
);
