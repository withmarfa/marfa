import { randomUUID } from "node:crypto";
import { postSignInForm, signInOutcome } from "../../client/owner-session.js";
import { afterAll, afterEach, beforeAll, describe, expect, it } from "vitest";
import {
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  stopFreshServers,
  type FreshServer,
} from "../../utils/fresh-server.js";
import { issuerOrigin } from "../../utils/signed-in.js";
import { TEST_OWNER } from "../../utils/target.js";

// `hold:bulk-page=2` stops a page at its second entry, so the first is done and the page has not answered. Own server: one test sets the write wait, and the limiter counts in memory.
// Longer than a slow disk takes to flush a page, which beats no pulse.
const BUDGET_MS = 1500;
const PAGE = 20;
const SCHEDULER_NEVER_POLLS_MS = "3600000";

let server: FreshServer;

beforeAll(async () => {
  server = await bootFreshServer("bulk-page-answers-others", {
    MARFA_TEST_TUNING: `write_wait_ms=${String(BUDGET_MS)},housekeeping_poll_ms=${SCHEDULER_NEVER_POLLS_MS}`,
    MARFA_RATE_LIMIT_ENABLED: "true",
    MARFA_RATE_LIMIT_REQUESTS: "1000000",
    MARFA_RATE_LIMIT_KEYS_REQUESTS: "1000",
  });
}, 2 * FRESH_SERVER_TIMEOUT_MS);

afterAll(stopFreshServers, 2 * FRESH_SERVER_TIMEOUT_MS);

function send(method: string, path: string, body?: unknown) {
  return fetch(`${server.apiUrl}${path}`, {
    method,
    headers: {
      Authorization: `Bearer ${server.workingKey}`,
      ...(body !== undefined && { "Content-Type": "application/json" }),
    },
    ...(body !== undefined && { body: JSON.stringify(body) }),
  });
}

function notes(tag: string, body: string, atomic: boolean) {
  return {
    mode: "upsert",
    atomic,
    items: Array.from({ length: PAGE }, (_, i) => ({
      type: "core.note",
      source_id: `${tag}-${String(i)}`,
      properties: { title: `${tag} ${String(i)}`, body },
    })),
  };
}

// A second run of a test finds what the first one made.
const fresh = (name: string) => `${name}-${randomUUID().slice(0, 8)}`;

async function seed(tag: string): Promise<string[]> {
  const response = await send(
    "POST",
    "/items/bulk",
    notes(tag, "before", true),
  );
  expect(response.status).toBe(200);
  const { results } = (await response.json()) as {
    results: { id: string; outcome: string }[];
  };
  expect(results.every(({ outcome }) => outcome === "created")).toBe(true);
  return results.map(({ id }) => id);
}

async function bodyOf(id: string): Promise<string> {
  const response = await send("GET", `/items/${id}`);
  expect(response.status).toBe(200);
  return ((await response.json()) as { item: { properties: { body: string } } })
    .item.properties.body;
}

function track(request: Promise<Response>) {
  const state = { answered: false };
  const response = request.then((answer) => {
    state.answered = true;
    return answer;
  });
  return { response, state };
}

async function heldPage(request: () => Promise<Response>, signal: AbortSignal) {
  await server.setFault("hold:bulk-page=2");
  const page = track(request());
  await server.waitForHold("hold:bulk-page", signal);
  expect(page.state.answered, "the page ended before it was seen").toBe(false);
  return page;
}

// The budget is time, so a pause is the measure.
async function stillQueuedPastBudget(
  action: string,
  request: { state: { answered: boolean } },
  signal: AbortSignal,
) {
  await server.waitForQueuedWrite(action, signal);
  await new Promise((resolve) => setTimeout(resolve, 2 * BUDGET_MS));
  expect(request.state.answered).toBe(false);
}

async function release(page: { response: Promise<Response> }) {
  await server.clearFault("hold:bulk-page");
  return page.response;
}

afterEach(async () => {
  await server.clearFault();
});

describe("a bulk page leaves the server answering other requests", () => {
  it("answers a read of an item an atomic items page is updating, with the item as it was", async ({
    signal,
  }) => {
    const tag = fresh("atomic-read");
    const ids = await seed(tag);
    const page = await heldPage(
      () => send("POST", "/items/bulk", notes(tag, "after", true)),
      signal,
    );

    expect(await bodyOf(ids[0]!)).toBe("before");
    expect(page.state.answered).toBe(false);

    expect((await release(page)).status).toBe(200);
    expect(await bodyOf(ids[0]!)).toBe("after");
  }, 120_000);

  it("answers a read of an item an items page under atomic: false is updating, with the item as it was", async ({
    signal,
  }) => {
    const tag = fresh("partial-read");
    const ids = await seed(tag);
    const page = await heldPage(
      () => send("POST", "/items/bulk", notes(tag, "after", false)),
      signal,
    );

    expect(await bodyOf(ids[0]!)).toBe("before");
    expect(page.state.answered).toBe(false);

    expect((await release(page)).status).toBe(200);
    expect(await bodyOf(ids[0]!)).toBe("after");
    expect(await bodyOf(ids[PAGE - 1]!)).toBe("after");
  }, 120_000);

  it("answers a read while an atomic edges page is written", async ({
    signal,
  }) => {
    const tag = fresh("edges-read");
    const [hub, ...targets] = await seed(tag);
    const page = await heldPage(
      () =>
        send("POST", "/edges/bulk", {
          atomic: true,
          edges: targets.map((target) => ({
            from_id: hub!,
            to_id: target,
            edge_type: "about",
          })),
        }),
      signal,
    );

    expect(await bodyOf(hub!)).toBe("before");
    expect(page.state.answered).toBe(false);

    const answered = await release(page);
    expect(answered.status).toBe(200);
    const { counts } = (await answered.json()) as {
      counts: { created: number };
    };
    expect(counts.created).toBe(PAGE - 1);
  }, 120_000);
});

describe("a write that waits behind a bulk page", () => {
  it("lands after an atomic page that holds the lock longer than the write wait", async ({
    signal,
  }) => {
    const tag = fresh("waiting-write");
    await seed(tag);
    const page = await heldPage(
      () => send("POST", "/items/bulk", notes(tag, "after", true)),
      signal,
    );

    const single = track(
      send("POST", "/items", {
        type: "core.note",
        properties: { title: "behind the page", body: "waited" },
      }),
    );
    await stillQueuedPastBudget("item.create", single, signal);

    expect((await release(page)).status).toBe(200);
    expect((await single.response).status).toBe(201);
  }, 120_000);

  it("lands after a best-effort page that holds the lock longer than the write wait", async ({
    signal,
  }) => {
    const tag = fresh("waiting-partial");
    await seed(tag);
    const page = await heldPage(
      () => send("POST", "/items/bulk", notes(tag, "after", false)),
      signal,
    );

    const single = track(
      send("POST", "/items", {
        type: "core.note",
        properties: { title: "behind the best-effort page", body: "waited" },
      }),
    );
    await stillQueuedPastBudget("item.create", single, signal);

    expect((await release(page)).status).toBe(200);
    expect((await single.response).status).toBe(201);
  }, 120_000);

  it("counts a sign-in attempt after an atomic page that holds the lock longer than the write wait", async ({
    signal,
  }) => {
    const origin = await issuerOrigin(server);
    const tag = fresh("waiting-sign-in");
    await seed(tag);
    const page = await heldPage(
      () => send("POST", "/items/bulk", notes(tag, "after", true)),
      signal,
    );

    const attempt = track(
      postSignInForm(server.apiUrl, origin, {
        username: TEST_OWNER.username,
        password: "not the owner's password",
      }),
    );
    await stillQueuedPastBudget("auth.sign_in.failed", attempt, signal);

    expect((await release(page)).status).toBe(200);
    expect(signInOutcome(await attempt.response)).toBe("invalid_credentials");
  }, 120_000);

  it("is still refused 503 write_contention behind a lock held for longer than the budget", async () => {
    await server.setFault("refuse:write-lock");
    const refused = await send("POST", "/items", {
      type: "core.note",
      properties: { title: "behind a stalled holder", body: "refused" },
    });
    expect(refused.status).toBe(503);
    const { error } = (await refused.json()) as {
      error: { code: string; details: { budget_ms: number } };
    };
    expect(error.code).toBe("write_contention");
    expect(error.details.budget_ms).toBe(BUDGET_MS);
  }, 120_000);
});
