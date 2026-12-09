import { describe, it, expect, beforeAll, afterAll } from "vitest";
import { connectorOn } from "../../utils/registered-connector.js";
import { MarfaClient } from "../../client/api.js";
import type { InboundDeliveryRow } from "../../client/types.js";
import {
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  type FreshServer,
} from "../../utils/fresh-server.js";
import { idOf, send } from "../../utils/inbound-sender.js";
import {
  DAY_MS,
  HOUR_MS,
  movedClock,
  type Moment,
  playOut,
  quiet,
} from "../../utils/moved-clock.js";
import { QUIET_TUNING, tuning } from "../../utils/tuning.js";

const BOOT_HOOK_MS = 2 * FRESH_SERVER_TIMEOUT_MS + 60_000;

// The age of a delivery is a clock a fixture cannot wait out, so each case moves the server's clock and runs the pass through the operator.

/** Past every year of clock the cases below move, which `QUIET_SCHEDULE`'s year is not. */
const BEYOND_THE_CLOCK_MS = "3153600000000";

let server: FreshServer;
let clock: ReturnType<typeof movedClock>;
let serial = 0;

beforeAll(async () => {
  const signal = AbortSignal.timeout(BOOT_HOOK_MS);

  server = await bootFreshServer("inbound-retention", {
    ...tuning(
      ...QUIET_TUNING,
      `interval.inbound-delivery-cleanup=${BEYOND_THE_CLOCK_MS}`,
    ),
    // Room for a body past the 32 MiB a pass removes at most.
    MARFA_INBOUND_MAX_BYTES: String(40 * 1024 * 1024),
  });
  await quiet(server, ["inbound-delivery-cleanup"], signal);
  clock = movedClock(server);
}, BOOT_HOOK_MS);

afterAll(async () => {
  await server.stop();
}, 2 * FRESH_SERVER_TIMEOUT_MS);

function operator(): MarfaClient {
  return new MarfaClient({
    baseUrl: server.apiUrl,
    apiKey: server.managementKey,
  });
}

function minter(): MarfaClient {
  return new MarfaClient({ baseUrl: server.apiUrl, apiKey: server.workingKey });
}

interface World {
  readonly client: MarfaClient;
  id: string;
  path: string;
  deliver(body: string, headers?: string[]): Promise<string>;
  deliverSized(label: string, size: number): Promise<InboundDeliveryRow>;
  repeats(): Promise<
    Record<string, { of: string; outcome: string | null } | null>
  >;
  handle(delivery: string): Promise<void>;
  kept(): Promise<string[]>;
}

/** A registration and an address of its own, removed with its deliveries
 *  when the test is done, so no test's records reach the next one's pass. */
async function world(duplicateHeader?: string): Promise<World> {
  serial += 1;
  const label = `retention-${String(serial)}`;
  const connector = await connectorOn(server, label);
  const current = connector.client;
  const made = await current.createInboundEndpoint(
    connector.id,
    duplicateHeader === undefined ? {} : { duplicate_header: duplicateHeader },
  );
  expect(made.status).toBe(201);
  const id = connector.id;
  const bodies = new Map<string, string>();
  const everything = async (): Promise<InboundDeliveryRow[]> => {
    const found: InboundDeliveryRow[] = [];
    let cursor: string | undefined;
    do {
      const page = await current.listInboundDeliveries(id, {
        state: "any",
        limit: 200,
        cursor,
      });
      expect(page.status).toBe(200);
      found.push(...page.data.data);
      cursor = page.data.next_cursor ?? undefined;
    } while (cursor !== undefined);
    return found;
  };
  return {
    client: current,
    id,
    path: made.data.path,
    async deliver(body, headers = []) {
      const delivered = idOf(
        await send(server.apiUrl, made.data.path, body, headers),
      );
      bodies.set(delivered, body);
      return delivered;
    },
    async deliverSized(label, size) {
      const delivered = idOf(
        await send(server.apiUrl, made.data.path, Buffer.alloc(size, 0x61)),
      );
      bodies.set(delivered, label);
      const row = (await everything()).find((r) => r.id === delivered);
      if (row === undefined) throw new Error("the delivery was not kept");
      return row;
    },
    async repeats() {
      const rows = await everything();
      return Object.fromEntries(
        rows.map((row) => [
          bodies.get(row.id) ?? row.id,
          row.duplicate_of === null
            ? null
            : {
                of: bodies.get(row.duplicate_of.id) ?? row.duplicate_of.id,
                outcome: row.duplicate_of.outcome,
              },
        ]),
      );
    },
    async handle(delivery) {
      const marked = await current.markInboundDeliveriesHandled(id, {
        ids: [delivery],
        outcome: "processed",
      });
      expect(marked.status).toBe(200);
    },
    async kept() {
      return (await everything())
        .map((row) => bodies.get(row.id) ?? row.id)
        .sort();
    },
  };
}

async function sweep() {
  const run = await operator().runHousekeeping("inbound-delivery-cleanup");
  expect(run.status).toBe(200);
  expect(run.data.outcome, String(run.data.error)).toBe("succeeded");
  return run.data.result;
}

async function configured(
  overrides: Record<string, number>,
): Promise<() => Promise<void>> {
  const before = await minter().getConfig();
  expect(before.status).toBe(200);
  const changed = await minter().updateConfig({
    ...(before.data as Record<string, unknown>),
    ...overrides,
  });
  expect(changed.status, JSON.stringify(changed.error)).toBe(200);
  return async () => {
    expect((await minter().updateConfig({})).status).toBe(200);
  };
}

describe("the pass that removes deliveries past their retention", () => {
  it("removes handled deliveries seven days after they were handled and pending ones thirty days after they arrived, and keeps the rest", async () => {
    const w = await world();
    const ids: Record<string, string> = {};
    const received = (name: string, before: number): Moment => ({
      before,
      run: async () => {
        ids[name] = await w.deliver(name);
      },
    });
    const handled = (name: string, before: number): Moment => ({
      before,
      run: () => w.handle(ids[name]!),
    });
    // Stamped at the retention itself, a delivery is past it by the time the
    // pass runs, and an hour inside it is not. The handled ones arrived long
    // ago, so their age is the handling's alone.
    const handledNames = [
      "handled inside",
      "handled at",
      "handled past",
      "handled now, arrived long ago",
    ];
    await playOut(clock, [
      ...handledNames.map((name) => received(name, 100 * DAY_MS)),
      handled("handled inside", 7 * DAY_MS - HOUR_MS),
      handled("handled at", 7 * DAY_MS),
      handled("handled past", 7 * DAY_MS + HOUR_MS),
      handled("handled now, arrived long ago", 60_000),
      received("pending inside", 30 * DAY_MS - HOUR_MS),
      received("pending at", 30 * DAY_MS),
      received("pending past", 30 * DAY_MS + HOUR_MS),
      received("pending eight days", 8 * DAY_MS),
    ]);
    const handledAt = ids["handled at"]!;
    const handledIn = ids["handled inside"]!;
    const pendingOut = ids["pending past"]!;
    const pendingEight = ids["pending eight days"]!;
    expect(await w.kept()).toHaveLength(8);

    expect(await sweep()).toEqual({
      deleted: 4,
      remaining: false,
      released: 0,
      rejected: 0,
    });
    expect(await w.kept()).toEqual([
      "handled inside",
      "handled now, arrived long ago",
      "pending eight days",
      "pending inside",
    ]);
    const body = (id: string) => w.client.getInboundDeliveryBody(w.id, id);
    expect((await body(handledAt)).status).toBe(404);
    expect((await body(pendingOut)).status).toBe(404);
    expect((await body(handledIn)).status).toBe(200);
    expect((await body(pendingEight)).status).toBe(200);

    expect(await sweep()).toEqual({
      deleted: 0,
      remaining: false,
      released: 0,
      rejected: 0,
    });
    expect((await w.client.deleteConnector(w.id)).status).toBe(200);
  });

  it("keeps a class whose retention is zero, whatever its age", async () => {
    const w = await world();
    const reset = await configured({
      inbound_handled_retention_days: 0,
      inbound_pending_retention_days: 2,
    });
    try {
      await playOut(clock, [
        {
          before: 400 * DAY_MS,
          run: async () => w.handle(await w.deliver("handled long ago")),
        },
        {
          before: 3 * DAY_MS,
          run: async () => void (await w.deliver("pending three days")),
        },
        {
          before: DAY_MS,
          run: async () => void (await w.deliver("pending a day")),
        },
      ]);
      expect(await sweep()).toEqual({
        deleted: 1,
        remaining: false,
        released: 0,
        rejected: 0,
      });
      expect(await w.kept()).toEqual(["handled long ago", "pending a day"]);

      await clock.advance(400 * DAY_MS);
      expect(
        (
          await minter().updateConfig({
            inbound_handled_retention_days: 0,
            inbound_pending_retention_days: 0,
          })
        ).status,
      ).toBe(200);
      expect(await sweep()).toEqual({
        deleted: 0,
        remaining: false,
        released: 0,
        rejected: 0,
      });
      expect(await w.kept()).toEqual(["handled long ago", "pending a day"]);
    } finally {
      await reset();
      await w.client.deleteConnector(w.id);
    }
  });

  it("ages each class by the retention the instance names for it, and by the default for one it does not", async () => {
    const w = await world();
    const reset = await configured({ inbound_handled_retention_days: 1 });
    try {
      const handledAfter = (name: string, before: number): Moment => ({
        before,
        run: async () => w.handle(await w.deliver(name)),
      });
      const pendingAfter = (name: string, before: number): Moment => ({
        before,
        run: async () => void (await w.deliver(name)),
      });
      await playOut(clock, [
        handledAfter("handled two days", 2 * DAY_MS),
        handledAfter("handled twelve hours", 12 * HOUR_MS),
        pendingAfter("pending twenty days", 20 * DAY_MS),
        pendingAfter("pending thirty-one days", 31 * DAY_MS),
      ]);

      expect(await sweep()).toEqual({
        deleted: 2,
        remaining: false,
        released: 0,
        rejected: 0,
      });
      expect(await w.kept()).toEqual([
        "handled twelve hours",
        "pending twenty days",
      ]);
    } finally {
      await reset();
      await w.client.deleteConnector(w.id);
    }
  });

  it("removes at most 500 deliveries in a pass, the oldest first, and says that work remains", async () => {
    const w = await world();
    // The first is the oldest, delivered before the next.
    for (let i = 0; i < 501; i++) await w.deliver(`past ${String(i)}`);
    await clock.advance(40 * DAY_MS);
    expect(await w.kept()).toHaveLength(501);

    expect(await sweep()).toEqual({
      deleted: 500,
      remaining: true,
      released: 0,
      rejected: 0,
    });
    expect(await w.kept()).toEqual(["past 500"]);
    expect(await sweep()).toEqual({
      deleted: 1,
      remaining: false,
      released: 0,
      rejected: 0,
    });
    expect(await w.kept()).toEqual([]);
    expect((await w.client.deleteConnector(w.id)).status).toBe(200);
  }, 120_000);
});

describe("the pass that removes deliveries, by the bytes they charge", () => {
  const MIB = 1024 * 1024;
  const TARGET = 32 * MIB;

  function charge(row: InboundDeliveryRow, size: number) {
    const headers = row.headers.reduce(
      (sum, [name, value]) =>
        sum + Buffer.byteLength(name) + Buffer.byteLength(value),
      0,
    );
    return size + Buffer.byteLength(row.query) + headers;
  }

  /** Content-Length has the same width for sizes with the same digit count. */
  async function sizeCharging(total: number): Promise<number> {
    const probe = await world();
    try {
      const size = total - 1000;
      const row = await probe.deliverSized("probe", size);
      return total - (charge(row, size) - size);
    } finally {
      await probe.client.deleteConnector(probe.id);
    }
  }

  async function pastPendingRetention(): Promise<void> {
    await clock.advance(40 * DAY_MS);
  }

  it("removes in one pass no more of the oldest than 32 MiB of their charges, taking a set of exactly 32 MiB", async () => {
    const exact = await world();
    const half = await sizeCharging(TARGET / 2);
    const a = await exact.deliverSized("a", half);
    const b = await exact.deliverSized("b", half);
    expect(charge(a, half) + charge(b, half)).toBe(TARGET);
    await exact.deliver("small");
    await pastPendingRetention();
    expect(await sweep()).toEqual({
      deleted: 2,
      remaining: true,
      released: 0,
      rejected: 0,
    });
    expect(await exact.kept()).toEqual(["small"]);
    expect(await sweep()).toEqual({
      deleted: 1,
      remaining: false,
      released: 0,
      rejected: 0,
    });
    expect(await exact.kept()).toEqual([]);
    expect((await exact.client.deleteConnector(exact.id)).status).toBe(200);

    const over = await world();
    const overHalf = await sizeCharging(TARGET / 2);
    const c = await over.deliverSized("c", overHalf);
    const d = await over.deliverSized("d", overHalf + 1);
    expect(charge(c, overHalf) + charge(d, overHalf + 1)).toBe(TARGET + 1);
    await pastPendingRetention();
    expect(await sweep()).toEqual({
      deleted: 1,
      remaining: true,
      released: 0,
      rejected: 0,
    });
    expect(await over.kept()).toEqual(["d"]);
    expect(await sweep()).toEqual({
      deleted: 1,
      remaining: false,
      released: 0,
      rejected: 0,
    });
    expect(await over.kept()).toEqual([]);
    expect((await over.client.deleteConnector(over.id)).status).toBe(200);
  }, 300_000);

  it("removes a delivery that alone charges more than 32 MiB, the oldest of those past their retention", async () => {
    const w = await world();
    const large = await w.deliverSized("large", TARGET);
    expect(charge(large, TARGET)).toBeGreaterThan(TARGET);
    await w.deliver("small");
    await pastPendingRetention();

    expect(await sweep()).toEqual({
      deleted: 1,
      remaining: true,
      released: 0,
      rejected: 0,
    });
    expect(await w.kept()).toEqual(["small"]);
    expect(await sweep()).toEqual({
      deleted: 1,
      remaining: false,
      released: 0,
      rejected: 0,
    });
    expect(await w.kept()).toEqual([]);
    expect((await w.client.deleteConnector(w.id)).status).toBe(200);
  }, 300_000);
});

describe("the repeat of a delivery whose first was removed by age", () => {
  it("marks a repeat against the earliest delivery that remains once the first of its value is removed", async () => {
    const w = await world("X-GitHub-Delivery");
    const header = ["X-GitHub-Delivery", "guid-1"];
    await w.deliver("first", header);
    await clock.advance(40 * DAY_MS);
    const second = await w.deliver("second", header);
    await w.deliver("third", header);
    await w.handle(second);

    expect(await w.repeats()).toEqual({
      first: null,
      second: { of: "first", outcome: null },
      third: { of: "first", outcome: null },
    });

    expect(await sweep()).toEqual({
      deleted: 1,
      remaining: false,
      released: 0,
      rejected: 0,
    });
    const after = await w.repeats();
    expect(Object.keys(after).sort()).toEqual(["second", "third"]);
    expect(after["third"]).toEqual({ of: "second", outcome: "processed" });
    expect((await w.client.deleteConnector(w.id)).status).toBe(200);
  });
});

describe("the cleanup job's interval", () => {
  it(
    "lists inbound-delivery-cleanup every 60000 milliseconds",
    async () => {
      const own = await bootFreshServer("inbound-cleanup-interval");
      try {
        const interval = async (): Promise<number | undefined> => {
          const listed = await new MarfaClient({
            baseUrl: own.apiUrl,
            apiKey: own.managementKey,
          }).listHousekeeping();
          expect(listed.status).toBe(200);
          return listed.data.data.find(
            (row) => row.name === "inbound-delivery-cleanup",
          )?.interval_seconds;
        };
        expect(await interval()).toBe(60);
      } finally {
        await own.stop();
      }
    },
    3 * FRESH_SERVER_TIMEOUT_MS,
  );
});
