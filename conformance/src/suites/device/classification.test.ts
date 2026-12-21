import { writeFileSync } from "node:fs";
import { describe, it, expect, afterEach } from "vitest";
import {
  SCRIPTED_INSTANCE,
  SCRIPTED_REACH,
  answers,
  copyHeadRead,
  copyReplay,
  refusal,
  wireItem,
  withMetadata,
  wireEdge,
  writeAnswers,
} from "../../device/marfa-answers.js";
import type { DrainReport, Draft, QueuedWrite } from "../../device/protocol.js";
import { BUILT_FOR, type Answer } from "../../device/scripted-server.js";
import {
  damageTable,
  hydratedHarness,
  queuedEdit,
  scriptHydration,
  scriptWrites,
  startHarness,
} from "./harness.js";
import type { Harness, ScriptedWrites } from "./harness.js";

let harness: Harness | undefined;

afterEach(async () => {
  delete process.env.MARFA_TEST_FAULT;
  await harness?.stop();
  harness = undefined;
});

const HELD = { id: "01a00000-0000-7000-8000-00000000000a", version: 3 };

const BLOCKED_REASONS = [
  "credential_refused",
  "key_spent",
  "ancestor_unavailable",
  "conflict_unresolved",
  "awaiting_dependency",
  "failing_alone",
  "instance_changed",
  "record_unread",
  "server_restored",
  "reach_changed",
] as const;

function held() {
  return {
    "core.note": [
      {
        item: {
          id: HELD.id,
          version: HELD.version,
          properties: { title: "held", body: "held" },
        },
      },
    ],
  };
}

function serverRow(): ScriptedWrites["read"] {
  return [
    answers.updated(
      wireItem({
        id: HELD.id,
        version: HELD.version,
        properties: { title: "held", body: "held" },
      }),
    ),
  ];
}

/** The store's clock moved ahead by the debug build's `clock-offset` fault: the server's claim on a key lasts a minute and a keyed write can wait five on the wire, so a claim can stand six minutes after a send, which no fixture waits for. */
function clockAt(minutes: number): void {
  process.env.MARFA_TEST_FAULT = `clock-offset=${Math.round(minutes * 60_000)}`;
}

async function drainAgainst(
  harness: Harness,
  writes: ScriptedWrites,
  times = 1,
): Promise<DrainReport[]> {
  const edit = await harness.device.update(HELD.id, {
    properties: { title: "edited" },
    version: HELD.version,
  });
  expect(
    edit.ok,
    `the fixture could not queue the write it is about to drain: ${JSON.stringify(edit)}`,
  ).toBe(true);
  scriptWrites(harness.server, {
    read: [
      answers.updated(
        wireItem({
          id: HELD.id,
          version: 4,
          properties: { title: "edited", body: "held" },
        }),
      ),
    ],
    ...writes,
  });
  const reports: DrainReport[] = [];
  for (let attempt = 0; attempt < times; attempt += 1) {
    const drained = await harness.device.drain();
    expect(
      drained.ok,
      `a drain refused rather than answering the write: ${JSON.stringify(drained)}`,
    ).toBe(true);
    if (drained.ok) reports.push(drained.value);
  }
  return reports;
}

async function queueOf(harness: Harness): Promise<QueuedWrite[]> {
  const queued = await harness.device.queue();
  expect(
    queued.ok,
    `the device refused to report its queue: ${JSON.stringify(queued)}`,
  ).toBe(true);
  if (!queued.ok) throw new Error("unreachable: the assertion above threw");
  return queued.value;
}

describe("an environmental failure retries and is never counted", () => {
  it("retries an environmental failure past the ceiling without counting it", async () => {
    harness = await hydratedHarness("class-environmental", { items: held() });
    // Six attempts, one past the ceiling: a device that counted them would have killed the write on the fifth.
    const reports = await drainAgainst(
      harness,
      { update: [{ kind: "drop" }] },
      6,
    );
    for (const report of reports) {
      expect(
        report.verdicts[0]?.refusals,
        "a dropped connection was counted against the write, so an outage longer than five drains kills a write that was never refused",
      ).toBe(0);
      expect(
        report.verdicts[0]?.verdict,
        "a write nobody answered was given a verdict, and a device that could not ask has not been refused",
      ).toBeNull();
    }
    const row = (await queueOf(harness))[0];
    expect(
      row?.verdict,
      "six attempts past a network that never came back killed the write, so recovering it needs a person",
    ).toBeNull();
    // The control: the attempts happened. Without it a device that stopped
    // sending after the first failure would satisfy everything above.
    expect(
      harness.server.requests.filter((request) => request.method === "PATCH")
        .length,
      "the drain stopped attempting, so the counts above are the counts of nothing",
    ).toBe(6);
    expect(
      reports.map((report) => [report.answered, report.undelivered]),
      "a write that met a dropped connection was counted as answered, or not as waiting",
    ).toEqual(Array.from({ length: 6 }, () => [0, 1]));
  });

  it("ends the pass at the first write the server cannot take, leaving the rest untried and uncounted", async () => {
    harness = await hydratedHarness("class-environmental-ends", {
      items: held(),
    });
    const { server, device } = harness;
    for (const title of ["first", "second", "third"]) {
      const queued = await device.create({
        type: "core.note",
        properties: { title, body: title },
      });
      expect(queued.ok, JSON.stringify(queued)).toBe(true);
    }
    const current = new Map<string, Record<string, unknown>>();
    server.copyAnswer("GET", /^\/items\/[^/]+$/, (request) => {
      const row = current.get(request.pathname.split("/").at(-1) ?? "");
      return row
        ? { kind: "json", status: 200, body: withMetadata(row) }
        : refusal(404, "item_not_found", "not found");
    });
    const took = (request: { body: string }) => {
      const sent = JSON.parse(request.body) as {
        id: string;
        properties: Record<string, unknown>;
      };
      const row = wireItem({ id: sent.id, properties: sent.properties });
      current.set(sent.id, row);
      return answers.created(row);
    };
    scriptWrites(server, {
      create: [
        { kind: "drop" },
        refusal(503, "unavailable", "busy"),
        {
          kind: "json",
          status: 429,
          body: { error: { code: "rate_limited", message: "slow down" } },
          headers: { "Retry-After": "9" },
        },
        took,
      ],
    });
    const creates = () =>
      server.requests.filter(
        (request) => request.method === "POST" && request.pathname === "/items",
      ).length;

    const said: Array<string | null> = [];
    for (const expected of [1, 2, 3]) {
      const drained = await device.drain();
      expect(drained.ok, JSON.stringify(drained)).toBe(true);
      if (!drained.ok) return;
      expect(
        creates(),
        "a drain went on to the writes behind one the server could not take, so an unreachable server costs a timeout for every write in the queue",
      ).toBe(expected);
      expect(
        [drained.value.answered, drained.value.undelivered],
        "a drain that reached no server counted a write as answered, or did not say three wait",
      ).toEqual([0, 3]);
      said.push(drained.value.unavailable);
    }
    expect(said[0], "a drain that reached no server did not say so").toMatch(
      /could not be reached/,
    );
    expect(said[1]).toContain("503");
    expect(said[2]).toContain("429");
    const queue = await queueOf(harness);
    expect(
      queue.map((row) => [row.verdict, row.refusals]),
      "a write the server never took was given a verdict or counted",
    ).toEqual([
      [null, 0],
      [null, 0],
      [null, 0],
    ]);

    // The witness: once the server takes writes, all three go in one drain.
    const back = await device.drain();
    expect(back.ok && [back.value.answered, back.value.undelivered]).toEqual([
      3, 0,
    ]);
    expect(back.ok && back.value.unavailable).toBeNull();
    expect(creates()).toBe(6);
  });

  it("counts only the writes the server answered, and says why the rest were not delivered", async () => {
    harness = await hydratedHarness("class-counts", { items: held() });
    const { server, device } = harness;
    for (const title of ["refused", "unsent"]) {
      expect(
        (
          await device.create({
            type: "core.note",
            properties: { title, body: title },
          })
        ).ok,
      ).toBe(true);
    }
    scriptWrites(server, {
      create: [
        refusal(400, "invalid_properties", "no such property"),
        { kind: "drop" },
      ],
      read: [refusal(404, "item_not_found", "no such item")],
    });
    const drained = await device.drain();
    expect(drained.ok, JSON.stringify(drained)).toBe(true);
    if (!drained.ok) return;
    expect(
      {
        answered: drained.value.answered,
        undelivered: drained.value.undelivered,
      },
      "the report counted a write the server never answered, so an app shows offline as saved",
    ).toEqual({ answered: 1, undelivered: 1 });
    expect(drained.value.unavailable).toMatch(/could not be reached/);
    expect(drained.value.verdicts.map((verdict) => verdict.verdict)).toEqual([
      "refused",
      null,
    ]);
  });

  it.each([undefined, null])(
    "passes on the wait a read reconciling a refusal was asked for (contract %s)",
    async (contract) => {
      harness = await hydratedHarness("class-read-waits", { items: held() });
      const { server, device } = harness;
      expect(
        (
          await device.update(HELD.id, {
            properties: { title: "edited" },
            version: HELD.version,
          })
        ).ok,
      ).toBe(true);
      scriptWrites(server, {
        update: [refusal(400, "invalid_properties", "not a title")],
        read: [
          {
            kind: "json",
            status: 429,
            contract,
            body: { error: { code: "rate_limited", message: "slow down" } },
            headers: { "Retry-After": "7" },
          },
        ],
      });
      const drained = await device.drain();
      expect(drained.ok, JSON.stringify(drained)).toBe(true);
      if (!drained.ok) return;
      expect(drained.value.unavailable).toMatch(/429|rate/);
      expect(
        drained.value.retry_after_seconds,
        "the wait the server asked for on the read was lost, so a caller asks again at once",
      ).toBe(7);
    },
  );

  it("counts the writes it settled without sending apart from those the server answered", async () => {
    harness = await hydratedHarness("class-unsent", { items: held() });
    const { server, device } = harness;
    const created = await device.create({
      type: "core.note",
      properties: { title: "refused", body: "held" },
    });
    expect(created.ok).toBe(true);
    if (!created.ok) return;
    const edited = await device.update(created.value.item_id ?? "", {
      properties: { title: "behind it" },
      version: 0,
    });
    expect(edited.ok, JSON.stringify(edited)).toBe(true);
    scriptWrites(server, {
      create: [refusal(400, "invalid_properties", "no such property")],
      read: [refusal(404, "item_not_found", "no such item")],
    });
    const drained = await device.drain();
    expect(drained.ok, JSON.stringify(drained)).toBe(true);
    if (!drained.ok) return;
    expect(
      {
        answered: drained.value.answered,
        unsent: drained.value.unsent,
        undelivered: drained.value.undelivered,
        held: drained.value.held,
      },
      "the report's counts did not account for every write the pass came to",
    ).toEqual({ answered: 1, unsent: 1, undelivered: 0, held: 0 });
    // The witness: the edit was refused by the drain, never sent.
    expect(
      server.requests.filter((request) => request.method === "PATCH"),
    ).toHaveLength(0);
  });

  it("ends the pass at a read the server cannot answer, sending nothing after it", async () => {
    harness = await hydratedHarness("class-read-ends", { items: held() });
    const { server, device } = harness;
    const edit = await device.update(HELD.id, {
      properties: { title: "edited" },
      version: HELD.version,
    });
    expect(edit.ok, JSON.stringify(edit)).toBe(true);
    expect(
      (
        await device.create({
          type: "core.note",
          properties: { title: "behind", body: "held" },
        })
      ).ok,
    ).toBe(true);
    scriptWrites(server, {
      update: [refusal(400, "invalid_properties", "not a title")],
      read: [{ kind: "drop" }, { kind: "drop" }, ...(serverRow() ?? [])],
      create: [
        (request) => {
          const sent = JSON.parse(request.body) as { id: string };
          return answers.created(wireItem({ id: sent.id }));
        },
      ],
    });
    const creates = () =>
      server.requests.filter(
        (request) => request.method === "POST" && request.pathname === "/items",
      ).length;

    const first = await device.drain();
    expect(first.ok, JSON.stringify(first)).toBe(true);
    expect(
      creates(),
      "the pass went on to the write behind a refusal whose read could not reach the server",
    ).toBe(0);
    expect(first.ok && [first.value.answered, first.value.undelivered]).toEqual(
      [1, 1],
    );
    expect(first.ok && first.value.unavailable).toMatch(/could not be reached/);

    // The read owed is tried first, and still cannot reach the server.
    const second = await device.drain();
    expect(second.ok, JSON.stringify(second)).toBe(true);
    expect(
      creates(),
      "a drain sent a write when the read owed before it could not reach the server",
    ).toBe(0);
    expect(second.ok && second.value.unavailable).toMatch(
      /could not be reached/,
    );

    // The witness: once the read lands, the write behind it goes.
    const third = await device.drain();
    expect(third.ok && third.value.answered).toBe(1);
    expect(creates()).toBe(1);
  });

  it("retries a 5xx and a 429 without counting them", async () => {
    harness = await hydratedHarness("class-5xx", { items: held() });
    const reports = await drainAgainst(
      harness,
      {
        update: [
          {
            kind: "json",
            status: 503,
            body: { error: { code: "unavailable" } },
          },
          {
            kind: "json",
            status: 429,
            body: { error: { code: "rate_limited" } },
            headers: { "Retry-After": "12" },
          },
          answers.updated(wireItem({ id: HELD.id, version: 4 })),
        ],
      },
      3,
    );
    expect(
      reports.slice(0, 2).map((report) => report.verdicts[0]?.refusals),
      "a 5xx or a 429 spent the ceiling, and both of them clear without anybody doing anything",
    ).toEqual([0, 0]);
    expect(
      reports[1]?.retry_after_seconds,
      "the server said how long to wait and the device did not pass it on, so a caller draining in a loop ignores it",
    ).toBe(12);
    expect(
      reports[2]?.verdicts[0]?.verdict,
      "a write that waited out an outage was not taken when the server returned, so the outage cost the write",
    ).toBe("accepted");
  });

  it("passes on at most 300 seconds of the wait a write was asked for", async () => {
    harness = await hydratedHarness("class-retry-after-cap", { items: held() });
    const reports = await drainAgainst(
      harness,
      {
        update: [
          {
            kind: "json",
            status: 429,
            body: { error: { code: "rate_limited" } },
            headers: { "Retry-After": "86400" },
          },
        ],
      },
      1,
    );
    expect(
      reports[0]?.retry_after_seconds,
      "the device passed on a wait of a day, so a caller that honors it is parked by one answer",
    ).toBe(300);
  });
});

describe("a failure of the environment past the network itself", () => {
  it.each([408, 425])("retries a %i without counting it", async (status) => {
    harness = await hydratedHarness(`class-${String(status)}`, {
      items: held(),
    });
    const reports = await drainAgainst(
      harness,
      {
        update: [
          refusal(status, "try_again", "ask again later"),
          answers.updated(wireItem({ id: HELD.id, version: 4 })),
        ],
      },
      2,
    );
    expect(
      [
        reports[0]?.verdicts[0]?.verdict,
        reports[0]?.verdicts[0]?.refusals,
        reports[0]?.undelivered,
      ],
      `a ${String(status)} was given a verdict or counted against the write, and it says nothing of the write`,
    ).toEqual([null, 0, 1]);
    expect(reports[1]?.verdicts[0]?.verdict).toBe("accepted");
  });

  it("retries a write the server never answers, without counting it", async () => {
    harness = await hydratedHarness("class-stalled", { items: held() });
    const reports = await drainAgainst(
      harness,
      {
        update: [
          { kind: "stall" },
          answers.updated(wireItem({ id: HELD.id, version: 4 })),
        ],
      },
      2,
    );
    expect(
      [
        reports[0]?.verdicts[0]?.verdict,
        reports[0]?.verdicts[0]?.refusals,
        reports[0]?.undelivered,
      ],
      "a write whose answer never came was given a verdict or counted against",
    ).toEqual([null, 0, 1]);
    expect(reports[0]?.unavailable).not.toBeNull();
    expect(
      reports[1]?.verdicts[0]?.verdict,
      "the write that met a silent server was not sent again once the server answered",
    ).toBe("accepted");
  });
});

describe("a contract failure does not retry", () => {
  it.each([
    [405, "method_not_allowed"],
    [410, "gone"],
    [413, "payload_too_large"],
    [409, "edge_exists"],
    [422, "unprocessable"],
  ])(
    "refuses on the first answer a %i %s that names the contract",
    async (status, code) => {
      harness = await hydratedHarness(`class-refused-${String(status)}`, {
        items: held(),
      });
      const reports = await drainAgainst(
        harness,
        {
          update: [refusal(status, code, "refused for good")],
          read: serverRow(),
        },
        2,
      );
      expect(
        [
          reports[0]?.verdicts[0]?.verdict,
          reports[0]?.verdicts[0]?.reason,
          reports[0]?.verdicts[0]?.refusals,
        ],
        `a ${String(status)} ${code} naming the contract was retried or counted rather than refused, so the device would loop on a refusal that never changes`,
      ).toEqual(["refused", code, 0]);
      expect(
        harness.server.requests.filter((request) => request.method === "PATCH"),
        "a refused write was sent again",
      ).toHaveLength(1);
      expect(reports[1]?.verdicts).toEqual([]);
    },
  );

  it("refuses a contract failure on the first answer", async () => {
    harness = await hydratedHarness("class-contract", { items: held() });
    const [first] = await drainAgainst(harness, {
      update: [refusal(400, "invalid_properties", "body is required")],
      read: serverRow(),
    });
    expect(
      first?.verdicts[0]?.verdict,
      "a 400 was retried, and the same request sent again is the same request: the device would spend the ceiling on identical refusals",
    ).toBe("refused");
    expect(first?.verdicts[0]?.reason).toBe("invalid_properties");

    const before = harness.server.requests.filter(
      (request) => request.method === "PATCH",
    ).length;
    expect((await harness.device.drain()).ok).toBe(true);
    expect(
      harness.server.requests.filter((request) => request.method === "PATCH")
        .length,
      "a refused write went out a second time",
    ).toBe(before);
  });
});

describe("the class that is neither retries and is counted", () => {
  it("counts a write whose answer the copy cannot take, and goes on to the next", async () => {
    harness = await hydratedHarness("class-local", { items: held() });
    const { server, device } = harness;
    const edit = await device.update(HELD.id, {
      properties: { title: "edited" },
      version: HELD.version,
    });
    expect(edit.ok, JSON.stringify(edit)).toBe(true);
    expect(
      (
        await device.create({
          type: "core.note",
          properties: { title: "next", body: "held" },
        })
      ).ok,
    ).toBe(true);
    const createdRows = new Map<string, Record<string, unknown>>();
    scriptWrites(server, {
      update: [
        answers.updated({
          ...wireItem({ id: HELD.id, version: 4 }),
          id: undefined,
        }),
      ],
      read: [
        (request) => ({
          kind: "json",
          status: 200,
          body: withMetadata(
            createdRows.get(request.pathname.split("/").at(-1) ?? "")!,
          ),
        }),
      ],
      create: [
        (request) => {
          const sent = JSON.parse(request.body) as { id: string };
          const row = wireItem({ id: sent.id });
          createdRows.set(sent.id, row);
          return answers.created(row);
        },
      ],
    });
    const drained = await device.drain();
    expect(
      drained.ok,
      `a drain failed whole on an answer the copy could not take, so every write behind it waits on it for good: ${JSON.stringify(drained)}`,
    ).toBe(true);
    if (!drained.ok) return;
    const [update, create] = drained.value.verdicts;
    expect(
      [update?.verdict, update?.refusals],
      "a write whose answer the copy could not take was not counted, so it is retried forever",
    ).toEqual([null, 1]);
    expect(
      create?.verdict,
      "the write behind one the copy could not take was not sent",
    ).toBe("accepted");
  });

  /** The store failing or filling between an answer and its verdict cannot be timed from outside, so a debug build injects it for the write the fault names. */
  async function storeFaulted(label: string, fault: string) {
    harness = await hydratedHarness(label, { items: held() });
    const { server, device } = harness;
    const edit = await device.update(HELD.id, {
      properties: { title: "edited" },
      version: HELD.version,
    });
    const next = await device.create({
      type: "core.note",
      properties: { title: "next", body: "held" },
    });
    if (!edit.ok || !next.ok) throw new Error("the writes were not queued");
    const createdRows = new Map<string, Record<string, unknown>>();
    const edited = wireItem({
      id: HELD.id,
      version: HELD.version + 1,
      properties: { title: "edited", body: "held" },
    });
    scriptWrites(server, {
      update: [answers.updated(edited)],
      read: [
        (request) => {
          const id = request.pathname.split("/").at(-1) ?? "";
          return {
            kind: "json",
            status: 200,
            body: withMetadata(createdRows.get(id) ?? edited),
          };
        },
      ],
      create: [
        (request) => {
          const sent = JSON.parse(request.body) as { id: string };
          const row = wireItem({ id: sent.id });
          createdRows.set(sent.id, row);
          return answers.created(row);
        },
      ],
    });
    process.env.MARFA_TEST_FAULT = `${fault}=${edit.value.id}`;
    try {
      return {
        server,
        device,
        edit: edit.value.id,
        next: next.value.id,
        drained: await device.drain(),
      };
    } finally {
      delete process.env.MARFA_TEST_FAULT;
    }
  }

  it("counts a write whose answer the store failed to record, and goes on to the next", async () => {
    const { device, edit, next, drained } = await storeFaulted(
      "class-store-fails",
      "store-fails-at-answer",
    );
    expect(drained.ok, JSON.stringify(drained)).toBe(true);
    if (!drained.ok) return;
    const of = (id: string) =>
      drained.value.verdicts.find((entry) => entry.id === id);
    expect(
      [of(edit)?.verdict, of(edit)?.refusals],
      "a write whose answer the store could not record was not counted, so it is retried forever",
    ).toEqual([null, 1]);
    expect(of(edit)?.reason).toContain("could not take the answer");
    expect(
      of(next)?.verdict,
      "the write behind one the store could not record was not sent",
    ).toBe("accepted");
    const queue = await device.queue();
    expect(queue.ok).toBe(true);
    if (!queue.ok) return;
    expect(queue.value.find((row) => row.id === edit)?.refusals).toBe(1);
  });

  it("reports a write the store failed to record at the ceiling dead, with no reason", async () => {
    const { device, edit } = await storeFaulted(
      "class-store-fails-dead",
      "store-fails-at-answer",
    );
    process.env.MARFA_TEST_FAULT = `store-fails-at-answer=${edit}`;
    let last: DrainReport | undefined;
    try {
      for (let pass = 1; pass < 5; pass += 1) {
        const drained = await device.drain();
        expect(drained.ok, JSON.stringify(drained)).toBe(true);
        if (drained.ok) last = drained.value;
      }
    } finally {
      delete process.env.MARFA_TEST_FAULT;
    }
    const entry = last?.verdicts.find((verdict) => verdict.id === edit);
    expect(
      [entry?.verdict, entry?.refusals],
      "the fifth answer the store could not record did not make the write dead",
    ).toEqual(["dead", 5]);
    expect(
      entry?.reason,
      "the drain reported a dead write with a reason the queue does not hold",
    ).toBeNull();
  });

  it("ends the drain storage_full when the store fills as it takes an answer, counting nothing", async () => {
    const { server, device, edit, drained } = await storeFaulted(
      "class-store-full",
      "store-full-at-answer",
    );
    expect(drained.ok, JSON.stringify(drained)).toBe(false);
    if (drained.ok) return;
    expect(drained.refusal.code).toBe("storage_full");
    expect(
      server.requests.filter((request) => request.method === "POST"),
      "a write behind the one a full store could not record was sent",
    ).toEqual([]);
    const queue = await device.queue();
    expect(queue.ok).toBe(true);
    if (!queue.ok) return;
    const row = queue.value.find((entry) => entry.id === edit);
    expect(
      [row?.verdict, row?.refusals],
      "a full store spent the write's count, or gave it a verdict, though nothing was recorded",
    ).toEqual([null, 0]);
    // The witness: with room again, the same write goes under its key.
    const again = await device.drain();
    expect(again.ok, JSON.stringify(again)).toBe(true);
    if (!again.ok) return;
    expect(again.value.verdicts.map((entry) => entry.verdict)).toEqual([
      "accepted",
      "accepted",
    ]);
  });

  it("counts a write whose request cannot be made, and makes it dead at the ceiling", async () => {
    harness = await hydratedHarness("class-unmade", { items: held() });
    const { device, server } = harness;
    const path = `${device.store}.unmade`;
    writeFileSync(path, "bytes");
    // A MIME type no header can carry, so the request is never made.
    const queued = await device.putBlob(path, "text/plain\ninvalid");
    if (!queued.ok) throw new Error(JSON.stringify(queued));
    const reports: DrainReport[] = [];
    for (let pass = 0; pass < 5; pass += 1) {
      const drained = await device.drain();
      expect(drained.ok, JSON.stringify(drained)).toBe(true);
      if (drained.ok) reports.push(drained.value);
    }
    expect(
      reports.map((report) => [
        report.unmade,
        report.verdicts[0]?.verdict,
        report.verdicts[0]?.refusals,
      ]),
      "a request that could not be made was not counted, so it would be tried forever",
    ).toEqual([
      [1, null, 1],
      [1, null, 2],
      [1, null, 3],
      [1, null, 4],
      [1, "dead", 5],
    ]);
    expect(
      server.requests.filter((request) => request.pathname === "/blobs"),
      "the request went to the server, so nothing here is about one that could not be made",
    ).toEqual([]);
  });

  it("retries an answer it cannot read, and counts it", async () => {
    harness = await hydratedHarness("class-unreadable", { items: held() });
    const reports = await drainAgainst(
      harness,
      { update: [{ kind: "json", status: 200, body: "not an answer" }] },
      2,
    );
    expect(
      reports.map((report) => report.verdicts[0]?.refusals),
      "a success the device could not read was not counted, so `dead` is a verdict nothing reaches and the device retries forever",
    ).toEqual([1, 2]);
    expect(
      reports[0]?.verdicts[0]?.verdict,
      "an answer the device could not read was called accepted, so the copy reports a write the device cannot say the server took",
    ).toBeNull();
  });

  it("leaves a write whose key the server reports in flight waiting while the claim can stand, counting nothing", async () => {
    harness = await hydratedHarness("class-in-flight", { items: held() });
    const reports = await drainAgainst(
      harness,
      {
        update: [
          ...Array.from({ length: 5 }, () =>
            refusal(409, "idempotency_key_in_flight", "still answering"),
          ),
          answers.updated(wireItem({ id: HELD.id, version: 4 })),
        ],
      },
      6,
    );
    expect(
      reports.slice(0, 5).map((report) => report.verdicts[0]?.refusals),
      "an answer the server's claim could still stand behind was counted, so five drains inside one claim made the write dead",
    ).toEqual([0, 0, 0, 0, 0]);
    expect(
      reports.slice(0, 5).map((report) => report.verdicts[0]?.verdict),
      "a key still in flight was blocked, refused or marked dead, and a further attempt clears it",
    ).toEqual([null, null, null, null, null]);
    expect(
      reports[5]?.verdicts[0]?.verdict,
      "the write was not taken once the server finished with the key",
    ).toBe("accepted");
  });

  it("counts a key the server still reports in flight once the claim has lapsed, and marks the write dead at the ceiling", async () => {
    harness = await hydratedHarness("class-in-flight-lapsed", {
      items: held(),
    });
    const inFlight = refusal(
      409,
      "idempotency_key_in_flight",
      "still answering",
    );
    const edit = await harness.device.update(HELD.id, {
      properties: { title: "edited" },
      version: HELD.version,
    });
    expect(edit.ok, JSON.stringify(edit)).toBe(true);
    scriptWrites(harness.server, {
      read: [
        answers.updated(
          wireItem({
            id: HELD.id,
            version: 4,
            properties: { title: "edited", body: "held" },
          }),
        ),
      ],
      update: Array.from({ length: 7 }, () => inFlight),
    });
    const drain = async (): Promise<DrainReport> => {
      const drained = await harness!.device.drain();
      expect(drained.ok, JSON.stringify(drained)).toBe(true);
      if (!drained.ok)
        throw new Error("unreachable: the assertion above threw");
      return drained.value;
    };

    clockAt(0);
    const first = await drain();
    clockAt(5.5);
    const second = await drain();
    expect(
      [first, second].map((report) => report.verdicts[0]?.refusals),
      "an answer inside the claim was counted, which is what the later ones are held against",
    ).toEqual([0, 0]);

    clockAt(7);
    const lapsed: DrainReport[] = [];
    for (let attempt = 0; attempt < 5; attempt += 1) {
      lapsed.push(await drain());
    }
    expect(
      lapsed.map((report) => [
        report.verdicts[0]?.refusals,
        report.verdicts[0]?.verdict,
      ]),
      "a key held in flight past the claim was never counted, so a write the server never finishes retries forever",
    ).toEqual([
      [1, null],
      [2, null],
      [3, null],
      [4, null],
      [5, "dead"],
    ]);
  });

  it("begins the count of a key held in flight again after a send that met another answer, which may have taken the claim over", async () => {
    harness = await hydratedHarness("class-in-flight-timeout", {
      items: held(),
    });
    const inFlight = refusal(
      409,
      "idempotency_key_in_flight",
      "still answering",
    );
    const edit = await harness.device.update(HELD.id, {
      properties: { title: "edited" },
      version: HELD.version,
    });
    expect(edit.ok, JSON.stringify(edit)).toBe(true);
    scriptWrites(harness.server, {
      read: [
        answers.updated(
          wireItem({
            id: HELD.id,
            version: 4,
            properties: { title: "edited", body: "held" },
          }),
        ),
      ],
      update: [
        inFlight,
        inFlight,
        refusal(503, "unavailable", "the server timed out"),
        ...Array.from({ length: 6 }, () => inFlight),
      ],
    });
    const drain = async (minutes: number): Promise<DrainReport> => {
      clockAt(minutes);
      const drained = await harness!.device.drain();
      expect(drained.ok, JSON.stringify(drained)).toBe(true);
      if (!drained.ok)
        throw new Error("unreachable: the assertion above threw");
      return drained.value;
    };

    await drain(0);
    const counted = await drain(7);
    expect(
      counted.verdicts[0]?.refusals,
      "the answer after the claim lapsed was not counted",
    ).toBe(1);
    // The send that met a failure may have taken the lapsed claim over, so
    // the answers after it wait out the new claim.
    await drain(8);
    const waiting: DrainReport[] = [];
    for (const minutes of [9, 12, 14.5]) {
      waiting.push(await drain(minutes));
    }
    expect(
      waiting.map((report) => [
        report.verdicts[0]?.refusals,
        report.verdicts[0]?.verdict,
      ]),
      "an in-flight answer after a failed send was counted at once, behind a claim that send may have taken",
    ).toEqual([
      [1, null],
      [1, null],
      [1, null],
    ]);
    const lapsed = await drain(16);
    expect(
      lapsed.verdicts[0]?.refusals,
      "the count did not resume once the new claim could have lapsed",
    ).toBe(2);
  });

  it("measures the claim of a key held in flight from the first in-flight answer after a send that met another answer, not from that send", async () => {
    harness = await hydratedHarness("class-in-flight-after-503", {
      items: held(),
    });
    const inFlight = refusal(
      409,
      "idempotency_key_in_flight",
      "still answering",
    );
    const edit = await harness.device.update(HELD.id, {
      properties: { title: "edited" },
      version: HELD.version,
    });
    expect(edit.ok, JSON.stringify(edit)).toBe(true);
    scriptWrites(harness.server, {
      read: [
        answers.updated(
          wireItem({
            id: HELD.id,
            version: 4,
            properties: { title: "edited", body: "held" },
          }),
        ),
      ],
      update: [
        inFlight,
        // A gateway can answer this before the server has claimed the key, so
        // the send says nothing of a claim.
        refusal(503, "unavailable", "the gateway gave up"),
        ...Array.from({ length: 3 }, () => inFlight),
      ],
    });
    const drain = async (minutes: number): Promise<DrainReport> => {
      clockAt(minutes);
      const drained = await harness!.device.drain();
      expect(drained.ok, JSON.stringify(drained)).toBe(true);
      if (!drained.ok)
        throw new Error("unreachable: the assertion above threw");
      return drained.value;
    };

    await drain(0);
    await drain(3);
    // The 503 at 3:00 is no claim's start. The first in-flight answer after
    // it, at 4:00, anchors the claim, so 9:30 is within its six minutes though
    // past six minutes after the 503.
    const waiting: DrainReport[] = [];
    for (const minutes of [4, 9.5]) {
      waiting.push(await drain(minutes));
    }
    expect(
      waiting.map((report) => [
        report.verdicts[0]?.refusals,
        report.verdicts[0]?.verdict,
      ]),
      "an in-flight answer was counted a claim's lapse after a send answered 503, though the claim a later send holds can still stand",
    ).toEqual([
      [0, null],
      [0, null],
    ]);
    const lapsed = await drain(10.5);
    expect(
      lapsed.verdicts[0]?.refusals,
      "the count did not begin once the claim could have lapsed",
    ).toBe(1);
  });

  it("measures the claim of a key held in flight from the send whose answer was lost, not from the answer before it", async () => {
    harness = await hydratedHarness("class-in-flight-lost", { items: held() });
    const inFlight = refusal(
      409,
      "idempotency_key_in_flight",
      "still answering",
    );
    const edit = await harness.device.update(HELD.id, {
      properties: { title: "edited" },
      version: HELD.version,
    });
    expect(edit.ok, JSON.stringify(edit)).toBe(true);
    if (!edit.ok) return;
    scriptWrites(harness.server, {
      read: [
        answers.updated(
          wireItem({
            id: HELD.id,
            version: 4,
            properties: { title: "edited", body: "held" },
          }),
        ),
      ],
      update: [
        inFlight,
        // The send that takes the lapsed claim over: the answer reaches the
        // device, and the full store ends the drain before it is recorded.
        answers.updated(wireItem({ id: HELD.id, version: 4 })),
        ...Array.from({ length: 6 }, () => inFlight),
      ],
    });
    const drain = async (minutes: number, fault = ""): Promise<DrainReport> => {
      process.env.MARFA_TEST_FAULT = `clock-offset=${Math.round(minutes * 60_000)}${fault}`;
      const drained = await harness!.device.drain();
      expect(drained.ok, JSON.stringify(drained)).toBe(true);
      if (!drained.ok)
        throw new Error("unreachable: the assertion above threw");
      return drained.value;
    };

    await drain(0);
    process.env.MARFA_TEST_FAULT = `clock-offset=420000,store-full-at-answer=${edit.value.id}`;
    const lost = await harness.device.drain();
    expect(
      lost.ok,
      "the drain recorded an answer the full store could not take",
    ).toBe(false);
    const waiting: DrainReport[] = [];
    for (const minutes of [8, 10, 12.5]) {
      waiting.push(await drain(minutes));
    }
    expect(
      waiting.map((report) => [
        report.verdicts[0]?.refusals,
        report.verdicts[0]?.verdict,
      ]),
      "an in-flight answer after a lost answer was counted behind the claim the send whose answer was lost may hold",
    ).toEqual([
      [0, null],
      [0, null],
      [0, null],
    ]);
    const lapsed = await drain(14);
    expect(
      lapsed.verdicts[0]?.refusals,
      "the count did not begin once the claim of the send whose answer was lost could have lapsed",
    ).toBe(1);
  });
});

describe("the three refusals that park a write", () => {
  it("blocks the whole queue on a refused credential, and stops the drain", async () => {
    harness = await hydratedHarness("class-401", { items: held() });
    const first = await harness.device.update(HELD.id, {
      properties: { title: "one" },
      version: HELD.version,
    });
    const second = await harness.device.create({
      type: "core.note",
      properties: { title: "two", body: "two" },
    });
    const third = await harness.device.create({
      type: "core.note",
      properties: { title: "three", body: "three" },
    });
    expect(first.ok && second.ok && third.ok).toBe(true);
    if (!first.ok || !second.ok || !third.ok) return;

    scriptWrites(harness.server, {
      update: [refusal(401, "unauthorized", "this key was revoked")],
      create: [answers.created(wireItem({ id: "unused" }))],
    });
    const drained = await harness.device.drain();
    expect(drained.ok).toBe(true);
    if (!drained.ok) return;

    expect(
      drained.value.answered,
      "the drain worked through a queue every write of which carries the same refused credential, spending a request per write to be told the same thing",
    ).toBe(1);
    expect(
      drained.value.stopped,
      "the drain did not say why it stopped, so a caller sees a short pass and no reason",
    ).not.toBeNull();

    const queue = await queueOf(harness);
    expect(
      queue.map((row) => row.verdict),
      "a refused credential parked only the write that met it, and every other write carries the same credential",
    ).toEqual(["blocked", "blocked", "blocked"]);
    for (const row of queue) {
      expect(row.reason).toBe("credential_refused");
      expect(
        row.refusals,
        "a refused credential spent the ceiling, so a key left unreplaced for five drains kills the queue",
      ).toBe(0);
    }
  });

  it("blocks a spent key on the first refusal rather than spending the ceiling", async () => {
    harness = await hydratedHarness("class-key-spent", { items: held() });
    const [first] = await drainAgainst(harness, {
      update: [
        refusal(422, "idempotency_key_reused", "answered for another body"),
      ],
    });
    expect(
      first?.verdicts[0]?.verdict,
      "a spent key was retried, and re-sending the same key cannot clear it: the ceiling would be spent on five identical refusals and the write parked under a reason naming the wrong cause",
    ).toBe("blocked");
    expect(first?.verdicts[0]?.reason).toBe("key_spent");
    expect(
      first?.verdicts[0]?.refusals,
      "the first refusal of a spent key was counted, and it is the key that is spent rather than the write",
    ).toBe(0);
  });

  it.each([
    [409, "blocked", "key_spent"],
    [201, "accepted", null],
  ] as const)(
    "takes idempotency_contract_changed naming a first %i as %s",
    async (originalStatus, verdict, reason) => {
      harness = await hydratedHarness(
        `class-contract-changed-${String(originalStatus)}`,
        { items: held() },
      );
      const [first] = await drainAgainst(harness, {
        update: [
          refusal(
            422,
            "idempotency_contract_changed",
            "made under another contract version",
            { original_status: originalStatus },
          ),
        ],
      });
      expect(
        [first?.verdicts[0]?.verdict, first?.verdicts[0]?.reason ?? null],
        "the device took the answer to a key the server ran the write under as one that applied none of it, or the reverse",
      ).toEqual([verdict, reason]);
    },
  );

  it("blocks a write whose base version the server no longer holds", async () => {
    harness = await hydratedHarness("class-ancestor", { items: held() });
    const [first] = await drainAgainst(harness, {
      update: [
        refusal(409, "ancestor_unavailable", "no snapshot of that version"),
      ],
    });
    expect(
      first?.verdicts[0]?.verdict,
      "a write naming a version the server cannot reconstruct was retried, and the same write re-sent is refused identically however often anyone sends it",
    ).toBe("blocked");
    expect(first?.verdicts[0]?.reason).toBe("ancestor_unavailable");
  });

  it("blocks a conflict the server declined to resolve", async () => {
    harness = await hydratedHarness("class-conflict", { items: held() });
    const [first] = await drainAgainst(harness, {
      update: [refusal(409, "version_conflict", "the item moved under this")],
    });
    expect(
      first?.verdicts[0]?.verdict,
      "a conflict the server declined to resolve was retried or refused, and this device cannot settle it itself: it reports and stops",
    ).toBe("blocked");
    expect(first?.verdicts[0]?.reason).toBe("conflict_unresolved");
  });

  it("sends nothing in a later drain for a write blocked conflict_unresolved or key_spent", async () => {
    for (const [reason, refused] of [
      ["conflict_unresolved", refusal(409, "version_conflict", "moved")],
      [
        "key_spent",
        refusal(422, "idempotency_key_reused", "answered for another body"),
      ],
    ] as const) {
      const own = await hydratedHarness(`class-passed-over-${reason}`, {
        items: held(),
      });
      try {
        const reports = await drainAgainst(own, { update: [refused] }, 3);
        expect(
          [reports[0]?.verdicts[0]?.verdict, reports[0]?.verdicts[0]?.reason],
          "the write was not blocked, so the drains after say nothing of a blocked write",
        ).toEqual(["blocked", reason]);
        expect(
          reports.slice(1).map((report) => [report.answered, report.verdicts]),
          `a later drain settled a write blocked ${reason} again`,
        ).toEqual([
          [0, []],
          [0, []],
        ]);
        expect(
          own.server.requests.filter((request) => request.method === "PATCH"),
          `a write blocked ${reason} was sent again by a later drain, to be refused the same way`,
        ).toHaveLength(1);
        expect((await queueOf(own))[0]?.reason).toBe(reason);
      } finally {
        await own.stop();
      }
    }
  });
});

describe("the ceiling, and releasing what it stopped", () => {
  it("counts refusals rather than attempts, so a long outage does not exhaust the ceiling", async () => {
    harness = await hydratedHarness("class-outage", { items: held() });
    // Ten attempts nobody answered, then one counted refusal: the count is one, not eleven.
    const reports = await drainAgainst(
      harness,
      {
        update: [
          ...Array.from({ length: 10 }, () => ({ kind: "drop" }) as const),
          { kind: "json", status: 200, body: "not an answer" },
        ],
      },
      11,
    );
    expect(
      reports.map((report) => report.verdicts[0]?.refusals),
      "attempts were counted rather than refusals, so a week offline exhausts a ceiling that exists for failures the server actually gave",
    ).toEqual([0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1]);
  });

  it("reaches the ceiling on the fifth refusal", async () => {
    harness = await hydratedHarness("class-ceiling", { items: held() });
    const reports = await drainAgainst(
      harness,
      { update: [{ kind: "json", status: 200, body: "not an answer" }] },
      6,
    );
    expect(
      reports.slice(0, 4).map((report) => report.verdicts[0]?.verdict),
      "the write died before the fifth refusal, so the ceiling is some number smaller than the one the contract fixes",
    ).toEqual([null, null, null, null]);
    expect(
      reports[4]?.verdicts[0]?.verdict,
      "the fifth refusal did not reach the ceiling, so the ceiling is some number larger than the one the contract fixes",
    ).toBe("dead");
    expect(
      reports[5]?.answered,
      "a dead write was sent again, so reaching the ceiling stopped nothing",
    ).toBe(0);
  });

  it("reports one of the ten blocked reasons and no other", async () => {
    // Every answer that blocks, each in its own store, compared both ways against the ten: a reason outside them is a store no later build reads, and one that nothing produces is a promise the device cannot keep.
    const reached = new Set<string>();
    const blocking: ScriptedWrites[] = [
      { update: [refusal(401, "unauthorized", "revoked")] },
      { update: [refusal(422, "idempotency_key_reused", "spent")] },
      { update: [refusal(409, "ancestor_unavailable", "no snapshot")] },
      { update: [refusal(409, "version_conflict", "moved")] },
    ];
    for (const [index, writes] of blocking.entries()) {
      const own = await hydratedHarness(`class-reasons-${String(index)}`, {
        items: held(),
      });
      try {
        const [report] = await drainAgainst(own, writes);
        const reason = report?.verdicts[0]?.reason;
        expect(
          reason,
          `a blocking answer produced no reason at all: ${JSON.stringify(report)}`,
        ).not.toBeNull();
        if (reason !== null && reason !== undefined) reached.add(reason);
      } finally {
        await own.stop();
      }
    }

    // The fifth comes from a dependency rather than from an answer, which
    // is why reading only the refusals would leave it looking unreachable.
    const waiting = await hydratedHarness("class-reasons-dependency", {
      items: held(),
    });
    try {
      const created = await waiting.device.create({
        type: "core.note",
        properties: { title: "parent", body: "parent" },
      });
      expect(created.ok).toBe(true);
      if (created.ok) {
        const edit = await waiting.device.update(created.value.item_id ?? "a", {
          properties: { title: "child" },
          version: 0,
        });
        expect(edit.ok).toBe(true);
        scriptWrites(waiting.server, { create: [{ kind: "drop" }] });
        expect((await waiting.device.drain()).ok).toBe(true);
        const row = (await queueOf(waiting)).find(
          (row) => edit.ok && row.id === edit.value.id,
        );
        expect(row?.reason).not.toBeNull();
        if (row?.reason != null) reached.add(row.reason);
      }
    } finally {
      await waiting.stop();
    }

    const failing = await hydratedHarness("class-reasons-failing-alone", {
      items: held(),
    });
    try {
      const stuck = await failing.device.create({
        type: "core.note",
        properties: { title: "stuck", body: "stuck" },
      });
      expect(stuck.ok).toBe(true);
      const other = await failing.device.create({
        type: "core.note",
        properties: { title: "other", body: "other" },
      });
      expect(other.ok).toBe(true);
      const gateway: Answer = {
        kind: "json",
        status: 413,
        contract: null,
        body: null,
        raw: "<html>413 Request Entity Too Large</html>",
        headers: { "Content-Type": "text/html" },
      };
      scriptWrites(failing.server, {
        create: [
          (request) => {
            const sent = JSON.parse(request.body) as {
              id: string;
              properties?: { title?: string };
            };
            return sent.properties?.title === "stuck"
              ? gateway
              : answers.created(wireItem({ id: sent.id, properties: {} }));
          },
        ],
        read: [
          (request) =>
            answers.updated(
              wireItem({ id: request.pathname.split("/")[2], properties: {} }),
            ),
        ],
      });
      for (let drain = 0; drain < 3; drain += 1) {
        expect((await failing.device.drain()).ok).toBe(true);
      }
      // The store's clock six minutes on, by the debug build's fault.
      process.env.MARFA_TEST_FAULT = "clock-offset=360000";
      expect((await failing.device.drain()).ok).toBe(true);
      const row = (await queueOf(failing)).find(
        (row) => stuck.ok && row.id === stuck.value.id,
      );
      expect(row?.reason).not.toBeNull();
      if (row?.reason != null) reached.add(row.reason);
    } finally {
      delete process.env.MARFA_TEST_FAULT;
      await failing.stop();
    }

    const moved = await startHarness("class-reasons-instance-changed");
    try {
      let instance = SCRIPTED_INSTANCE;
      moved.server.copyAnswer("GET", "/", () =>
        answers.root(Number(BUILT_FOR), instance),
      );
      scriptHydration(moved.server, {
        head: "10",
        items: held(),
        instance: () => instance,
      });
      expect((await moved.device.hydrate(["core.note"], "library")).ok).toBe(
        true,
      );
      const queued = await moved.device.create({
        type: "core.note",
        properties: { title: "queued", body: "queued" },
      });
      expect(queued.ok).toBe(true);
      instance = "00000000-0000-7000-8000-0000000000ff";
      expect((await moved.device.hydrate(["core.note"], "library")).ok).toBe(
        true,
      );
      const row = (await queueOf(moved)).find(
        (row) => queued.ok && row.id === queued.value.id,
      );
      expect(row?.reason).not.toBeNull();
      if (row?.reason != null) reached.add(row.reason);
    } finally {
      await moved.stop();
    }

    const damaged = await hydratedHarness("class-reasons-record-unread", {
      items: held(),
    });
    try {
      const carried = await damaged.device.create({
        type: "core.note",
        properties: { title: "carried", body: "carried" },
      });
      expect(carried.ok).toBe(true);
      damageTable(damaged.device.store, "body_checks");
      expect((await damaged.device.setAside()).ok).toBe(true);
      const row = (await queueOf(damaged)).find(
        (row) => carried.ok && row.id === carried.value.id,
      );
      expect(row?.reason).not.toBeNull();
      if (row?.reason != null) reached.add(row.reason);
    } finally {
      await damaged.stop();
    }

    const restored = await startHarness("class-reasons-server-restored");
    try {
      let head = "10";
      const rows = held();
      scriptHydration(restored.server, { head: () => head, items: rows });
      expect((await restored.device.hydrate(["core.note"], "library")).ok).toBe(
        true,
      );
      head = "2";
      rows["core.note"] = [];
      restored.server.copyAnswer(
        "GET",
        `/items/${HELD.id}`,
        refusal(404, "not_found", "no such item"),
      );
      const caught = await restored.device.catchUp();
      expect(caught.ok ? "caught up" : caught.refusal.code).toBe(
        "copy_expired",
      );
      expect((await restored.device.hydrate(["core.note"], "library")).ok).toBe(
        true,
      );
      const row = (await queueOf(restored)).find(
        (row) => row.kind === "create_item" && row.item_id === HELD.id,
      );
      expect(row?.reason).not.toBeNull();
      if (row?.reason != null) reached.add(row.reason);
    } finally {
      await restored.stop();
    }

    const narrowed = await startHarness("class-reasons-reach-changed");
    try {
      let reach = SCRIPTED_REACH;
      scriptHydration(narrowed.server, { head: "10", items: held() });
      narrowed.server.copyAnswer("GET", "/events", (request) => {
        const answer =
          request.headers["last-event-id"] === undefined
            ? copyHeadRead("10")
            : copyReplay("10", []);
        if (answer.kind !== "sse") return answer;
        return {
          ...answer,
          frames: answer.frames.map((frame) =>
            frame.event === "stream_cursor" || frame.event === "stream_live"
              ? {
                  ...frame,
                  data: { ...(frame.data as Record<string, unknown>), reach },
                }
              : frame,
          ),
        };
      });
      expect((await narrowed.device.hydrate(["core.note"], "library")).ok).toBe(
        true,
      );
      const made = await narrowed.device.create({
        type: "core.note",
        properties: { title: "made", body: "made" },
      });
      expect(made.ok).toBe(true);
      const id = made.ok ? (made.value.item_id ?? "") : "";
      scriptWrites(narrowed.server, {
        create: [answers.created(wireItem({ id, properties: {} }))],
      });
      // The read after the create finds the server busy, so no read shows the write before the reach changes; under the new reach the item is gone.
      narrowed.server.copyAnswer("GET", `/items/${id}`, () =>
        reach === SCRIPTED_REACH
          ? refusal(503, "unavailable", "busy")
          : refusal(404, "not_found", "no such item"),
      );
      expect((await narrowed.device.drain()).ok).toBe(true);
      reach = "b".repeat(64);
      narrowed.server.reach = reach;
      const again = await narrowed.device.hydrate(["core.note"], "library");
      expect(again.ok, again.ok ? "" : again.refusal.raw).toBe(true);
      const row = (await queueOf(narrowed)).find(
        (row) =>
          row.kind === "create_item" &&
          row.item_id === id &&
          row.verdict === "blocked",
      );
      expect(row?.reason).not.toBeNull();
      if (row?.reason != null) reached.add(row.reason);
    } finally {
      await narrowed.stop();
    }

    expect(
      [...reached].sort(),
      "the reasons this device can reach are not the ten the contract names: a reason outside them is one the store refuses to record, and one inside them that nothing produces is a promise nothing keeps",
    ).toEqual([...BLOCKED_REASONS].sort());
  });

  it("releases a held write when its dependency is answered", async () => {
    harness = await hydratedHarness("class-release-dependency", {
      items: held(),
    });
    const created = await harness.device.create({
      type: "core.note",
      properties: { title: "parent", body: "parent" },
    });
    expect(created.ok).toBe(true);
    if (!created.ok) return;
    const id = created.value.item_id ?? "a";
    const edit = await harness.device.update(id, {
      properties: { title: "child" },
      version: 0,
    });
    expect(edit.ok).toBe(true);
    if (!edit.ok) return;

    // Both answers before the first drain: a door with one answer left
    // repeats it, so an answer appended afterwards queues behind the one
    // still in play and reads as the device ignoring it.
    scriptWrites(harness.server, {
      create: [{ kind: "drop" }, answers.created(wireItem({ id, version: 1 }))],
      update: [answers.updated(wireItem({ id, version: 2 }))],
      read: [
        answers.updated(wireItem({ id, version: 1 })),
        answers.updated(wireItem({ id, version: 2 })),
      ],
    });
    expect((await harness.device.drain()).ok).toBe(true);
    expect(
      (await queueOf(harness)).find((row) => row.id === edit.value.id)?.reason,
      "the update was not held although the create it waits for never landed",
    ).toBe("awaiting_dependency");

    const drained = await harness.device.drain();
    expect(drained.ok).toBe(true);
    if (!drained.ok) return;
    expect(
      drained.value.verdicts.map((verdict) => verdict.verdict),
      "the held write was not released when its create was answered, so it waits for a caller who was never told to release it",
    ).toEqual(["accepted", "accepted"]);
    expect(
      drained.value.answered,
      "the create and the write it released did not both go in one pass, so every dependency costs an extra drain",
    ).toBe(2);
  });

  it("will not release a write the server itself refused, dependency or not", async () => {
    harness = await hydratedHarness("class-release-server-refusal", {
      items: held(),
    });
    const created = await harness.device.create({
      type: "core.note",
      properties: { title: "parent", body: "parent" },
    });
    expect(
      created.ok,
      `the create was refused, so there is no dependency for the update to carry: ${JSON.stringify(created)}`,
    ).toBe(true);
    if (!created.ok) return;
    const id = created.value.item_id ?? "a";
    // The update names the create, so it carries a dependency, and is then refused on its own merits: a release that read the dependency alone would clear a terminal refusal and send the write a second time.
    const edit = await harness.device.update(id, {
      properties: { title: "child" },
      version: 0,
    });
    expect(
      edit.ok,
      `the update was not queued, so nothing below is about a refused dependant: ${JSON.stringify(edit)}`,
    ).toBe(true);
    if (!edit.ok) return;

    scriptWrites(harness.server, {
      create: [answers.created(wireItem({ id, version: 1 }))],
      update: [refusal(400, "invalid_properties", "not a title")],
      read: [
        answers.updated(
          wireItem({
            id,
            version: 1,
            properties: { title: "parent", body: "parent" },
          }),
        ),
      ],
    });
    expect((await harness.device.drain()).ok).toBe(true);

    const row = (await queueOf(harness)).find((it) => it.id === edit.value.id);
    expect(
      row?.verdict,
      "the update was not refused by the server at all, so the release below is about the wrong write",
    ).toBe("refused");
    expect(
      row?.depends_on ?? [],
      "the refused update carries no dependency, so releasing it could not have been confused for the never-sent case this guards",
    ).not.toEqual([]);

    const released = await harness.device.release({ id: edit.value.id });
    expect(
      released.ok,
      `the release door errored rather than declining: ${JSON.stringify(released)}`,
    ).toBe(true);
    if (!released.ok) return;
    expect(
      released.value,
      "a write the server refused was released because it happened to carry a dependency, so a terminal refusal is sent again and content the caller watched disappear comes back",
    ).toBe(0);
    expect(
      (await queueOf(harness)).find((it) => it.id === edit.value.id)?.verdict,
      "the refused verdict was cleared, so the next drain sends a write the server already refused",
    ).toBe("refused");
  });

  it("sends a released write again under a fresh key", async () => {
    harness = await hydratedHarness("class-release-key", { items: held() });
    const [first] = await drainAgainst(harness, {
      update: [
        refusal(422, "idempotency_key_reused", "answered for another body"),
        answers.updated(wireItem({ id: HELD.id, version: 4 })),
      ],
    });
    expect(first?.verdicts[0]?.verdict).toBe("blocked");
    const blocked = (await queueOf(harness))[0];
    expect(blocked).toBeDefined();
    if (blocked === undefined) return;

    const released = await harness.device.release({ id: blocked.id });
    expect(
      released.ok,
      `the device refused to release a blocked write: ${JSON.stringify(released)}`,
    ).toBe(true);
    if (!released.ok) return;
    expect(released.value).toBe(1);

    const after = (await queueOf(harness))[0];
    expect(
      after?.verdict,
      "a released write kept its verdict, so a drain still passes over it",
    ).toBeNull();
    expect(
      after?.idempotency_key,
      "a released write went back out under the key that was answered for another body, which is the same refusal that blocked it: releasing would mean nothing",
    ).not.toBe(blocked.idempotency_key);
    expect(
      after?.refusals,
      "a released write kept the refusals it had, so the next counted failure kills it at once",
    ).toBe(0);

    const drained = await harness.device.drain();
    expect(drained.ok).toBe(true);
    if (!drained.ok) return;
    expect(
      drained.value.verdicts[0]?.verdict,
      "a released write was not sent again, so a release is a state change nothing acts on",
    ).toBe("accepted");
    const keys = harness.server.requests
      .filter((request) => request.method === "PATCH")
      .map((request) => request.headers["idempotency-key"]);
    expect(
      new Set(keys).size,
      "the two attempts went under one key, so the server answered the second from the record of the first",
    ).toBe(2);
  });

  it("releases by reason the writes blocked for it, and never a dead one", async () => {
    const DEAD = { id: "01a00000-0000-7000-8000-00000000000d", version: 2 };
    harness = await hydratedHarness("class-release-reason", {
      items: {
        "core.note": [
          ...held()["core.note"],
          {
            item: {
              id: DEAD.id,
              version: DEAD.version,
              properties: { title: "dying", body: "dying" },
            },
          },
        ],
      },
    });
    const { device, server } = harness;
    for (const [id, version] of [
      [HELD.id, HELD.version],
      [DEAD.id, DEAD.version],
    ] as const) {
      const edit = await device.update(id, {
        properties: { title: "edited" },
        version,
      });
      expect(edit.ok, JSON.stringify(edit)).toBe(true);
    }
    scriptWrites(server, {
      update: [
        (request) =>
          request.pathname === `/items/${HELD.id}`
            ? refusal(
                422,
                "idempotency_key_reused",
                "answered for another body",
              )
            : { kind: "json", status: 200, body: "not an answer" },
      ],
    });
    for (let pass = 0; pass < 5; pass += 1) {
      expect((await device.drain()).ok).toBe(true);
    }
    const settled = await queueOf(harness);
    const settledOf = (id: string) => {
      const row = settled.find((queued) => queued.item_id === id);
      return [row?.verdict, row?.reason];
    };
    // The blocked write's reason is the witness that the queue reports the
    // column the dead row leaves empty.
    expect(
      [settledOf(HELD.id), settledOf(DEAD.id)],
      "the fixture did not reach one write blocked for a spent key and one dead one carrying no reason, so the release below is about neither",
    ).toEqual([
      ["blocked", "key_spent"],
      ["dead", null],
    ]);

    const released = await device.release({ reason: "key_spent" });
    expect(released.ok, JSON.stringify(released)).toBe(true);
    if (!released.ok) return;
    expect(
      released.value,
      "a release by reason took a write it does not name, and a dead write goes out again with nobody having asked for it",
    ).toBe(1);
    const after = await queueOf(harness);
    const now = (id: string) => after.find((row) => row.item_id === id);
    expect(now(HELD.id)?.verdict).toBeNull();
    expect(
      now(DEAD.id)?.verdict,
      "a release by reason released a dead write",
    ).toBe("dead");

    // The witness: the dead write is one a release takes, by its id.
    const dead = now(DEAD.id);
    expect(dead).toBeDefined();
    if (dead === undefined) return;
    const byId = await device.release({ id: dead.id });
    expect(byId.ok && byId.value).toBe(1);
    const revived = (await queueOf(harness)).find((row) => row.id === dead.id);
    expect(
      [revived?.verdict, revived?.refusals],
      "a released dead write kept its verdict or the refusals that killed it, so it would die again at once",
    ).toEqual([null, 0]);
    expect(
      revived?.idempotency_key,
      "a released dead write went back out under a key the server holds nothing under, so a write it took would be written twice",
    ).toBe(dead.idempotency_key);
    const sends = () =>
      server.requests.filter(
        (request) =>
          request.method === "PATCH" &&
          request.pathname === `/items/${DEAD.id}`,
      ).length;
    const before = sends();
    expect((await device.drain()).ok).toBe(true);
    expect(sends(), "the released dead write was not sent again").toBe(
      before + 1,
    );
  });

  it("releases no write held behind another, by the reason it waits under or by its id", async () => {
    harness = await hydratedHarness("class-release-held", { items: held() });
    const { device, server } = harness;
    const created = await device.create({
      type: "core.note",
      properties: { title: "parent", body: "parent" },
    });
    expect(created.ok, JSON.stringify(created)).toBe(true);
    if (!created.ok) return;
    const edit = await device.update(created.value.item_id ?? "a", {
      properties: { title: "child" },
      version: 0,
    });
    expect(edit.ok, JSON.stringify(edit)).toBe(true);
    if (!edit.ok) return;
    scriptWrites(server, { create: [{ kind: "drop" }] });
    expect((await device.drain()).ok).toBe(true);
    const before = await queueOf(harness);
    const waiting = before.find((row) => row.id === edit.value.id);
    // The witness: the queue holds a write under that reason, so a release
    // that took it would have something to release.
    expect([waiting?.verdict, waiting?.reason]).toEqual([
      "blocked",
      "awaiting_dependency",
    ]);

    const released = await device.release({ reason: "awaiting_dependency" });
    expect(
      released.ok,
      "a release by the reason a held write waits under was taken, though only the write it waits for being answered releases it",
    ).toBe(false);
    expect(
      await queueOf(harness),
      "a refused release changed the queue",
    ).toEqual(before);

    const byId = await device.release({ id: edit.value.id });
    expect(byId.ok, JSON.stringify(byId)).toBe(true);
    expect(
      byId.ok && byId.value,
      "a release by id took a write held behind another, though only the write it waits for being answered releases it",
    ).toBe(0);
    expect(
      await queueOf(harness),
      "a release that released nothing changed the queue",
    ).toEqual(before);
  });

  it("keeps a create blocked for its source, and the writes queued on it before the drain", async () => {
    harness = await hydratedHarness("class-unclaimed-kept", { items: held() });
    const { device, server } = harness;
    const created = await device.create({
      type: "core.note",
      properties: { title: "mine", body: "mine" },
      source: "notes",
      sourceId: "kept.md",
    });
    if (!created.ok) throw new Error(JSON.stringify(created));
    const local = created.value.item_id ?? "";
    const tagged = await device.addTag(local, "waiting");
    if (!tagged.ok) throw new Error(JSON.stringify(tagged));
    scriptWrites(server, {
      create: [
        refusal(
          403,
          "forbidden",
          'This credential may not write under the source "notes".',
          { source: "notes" },
        ),
      ],
    });
    const drained = await device.drain();
    expect(drained.ok, JSON.stringify(drained)).toBe(true);
    const queue = await device.queue();
    if (!queue.ok) throw new Error(JSON.stringify(queue));
    const of = (id: string) => queue.value.find((row) => row.id === id);
    expect([
      of(created.value.id)?.verdict,
      of(created.value.id)?.reason,
    ]).toEqual(["blocked", "credential_refused"]);
    expect(
      [of(tagged.value.id)?.verdict, of(tagged.value.id)?.reason],
      "the tag queued on the create before the drain was refused with it, so a claim granted later sends nothing",
    ).toEqual(["blocked", "awaiting_dependency"]);
    const shown = await device.get(local);
    expect(
      shown.ok && shown.value.properties.title,
      "the item the create shows was forgotten",
    ).toBe("mine");
  });

  it("holds a write behind a create blocked with another for a source its key does not claim", async () => {
    const KEYED = { id: "01a00000-0000-7000-8000-00000000000b", version: 2 };
    harness = await hydratedHarness("class-unclaimed-follower", {
      items: {
        "core.note": [
          ...held()["core.note"],
          {
            item: {
              id: KEYED.id,
              version: KEYED.version,
              source: "notes",
              source_id: "kept.md",
              properties: { title: "kept", body: "kept" },
            },
          },
        ],
      },
    });
    const { device, server } = harness;
    const first = await device.create({
      type: "core.note",
      properties: { title: "first", body: "first" },
      source: "notes",
      sourceId: "first.md",
    });
    const keyed = await device.create({
      type: "core.note",
      properties: { title: "again", body: "kept" },
      source: "notes",
      sourceId: "kept.md",
    });
    const edited = await device.update(KEYED.id, {
      properties: { title: "edited" },
      version: KEYED.version,
    });
    if (!first.ok || !keyed.ok || !edited.ok)
      throw new Error(JSON.stringify([first, keyed, edited]));
    expect(
      edited.value.follows,
      "the edit does not follow the create carrying its item's natural key, so nothing here is about that order",
    ).toBe(keyed.value.id);
    scriptWrites(server, {
      create: [
        refusal(
          403,
          "forbidden",
          'This credential may not write under the source "notes".',
          { source: "notes" },
        ),
      ],
    });
    const drained = await device.drain();
    expect(drained.ok, JSON.stringify(drained)).toBe(true);
    const queue = await device.queue();
    if (!queue.ok) throw new Error(JSON.stringify(queue));
    const of = (id: string) => queue.value.find((row) => row.id === id);
    expect([of(keyed.value.id)?.verdict, of(keyed.value.id)?.reason]).toEqual([
      "blocked",
      "credential_refused",
    ]);
    expect(
      server.requests.filter((request) => request.method === "PATCH"),
      "an edit went out ahead of the create it follows, which a refused claim parked unsent",
    ).toEqual([]);
    expect([of(edited.value.id)?.verdict, of(edited.value.id)?.reason]).toEqual(
      ["blocked", "awaiting_dependency"],
    );
  });

  it("blocks a create naming a source its key does not claim, and sends it once the key does", async () => {
    harness = await hydratedHarness("class-unclaimed-source", {
      items: held(),
    });
    const { device, server } = harness;
    // The key claims `notes` only once this flips.
    let claimed = false;
    const minted = new Map<string, string>();
    const current = new Map<string, Record<string, unknown>>();
    const edgeRows = new Map<string, Record<string, unknown>>();
    server.copyAnswer("GET", /^\/edges\/[^/]+$/, (request) => ({
      kind: "json",
      status: 200,
      body: { edge: edgeRows.get(request.pathname.split("/").at(-1) ?? "") },
    }));
    scriptWrites(server, {
      create: [
        (request) => {
          const sent = JSON.parse(request.body) as {
            id?: string;
            source?: string;
            source_id?: string;
            properties: Record<string, unknown>;
          };
          if (sent.source === "notes" && !claimed) {
            return refusal(
              403,
              "forbidden",
              'This credential may not write under the source "notes".',
              { source: "notes" },
            );
          }
          // A refusal naming the source beside anything else is not the
          // claim refusal, which names the source and nothing more.
          if (sent.source === "wider") {
            return refusal(403, "forbidden", "Refused for another reason", {
              source: "wider",
              reason: "something else",
            });
          }
          // The allow-list's refusal: the same status and code, naming the list beside the source.
          if (sent.source === "listed") {
            return refusal(
              403,
              "forbidden",
              'Source "listed" is not in the allow-list for type core.note',
              { type: "core.note", source: "listed", allowed: ["other"] },
            );
          }
          const key = sent.source_id ?? sent.id ?? "";
          const id =
            sent.id ??
            minted.get(key) ??
            `01a00000-0000-7000-8000-0000000000${String(10 + minted.size)}`;
          minted.set(key, id);
          const row = wireItem({
            id,
            version: 1,
            properties: sent.properties,
            ...(sent.source === undefined ? {} : { source: sent.source }),
            ...(sent.source_id === undefined
              ? {}
              : { source_id: sent.source_id }),
          });
          current.set(id, row);
          return answers.created(row);
        },
      ],
      update: [
        (request) => {
          const sent = JSON.parse(request.body) as {
            version: number;
            properties: Record<string, unknown>;
          };
          const row = wireItem({
            id: request.pathname.split("/").at(-1) ?? "",
            version: sent.version + 1,
            properties: sent.properties,
          });
          current.set(request.pathname.split("/").at(-1) ?? "", row);
          return answers.updated(row);
        },
      ],
      read: [
        (request) => {
          const row = current.get(request.pathname.split("/").at(-1) ?? "");
          return row
            ? { kind: "json", status: 200, body: withMetadata(row) }
            : refusal(404, "item_not_found", "no such item");
        },
      ],
      edges: [
        (request) => {
          const sent = JSON.parse(request.body) as {
            id?: string;
            from_id?: string;
            to_id?: string;
            version?: number;
          };
          const row =
            request.method === "POST"
              ? wireEdge({
                  id: sent.id ?? "",
                  from_id: sent.from_id ?? "",
                  to_id: sent.to_id ?? "",
                })
              : wireEdge({
                  id: request.pathname.split("/").at(-1) ?? "",
                  from_id: minted.get("a.md") ?? "",
                  to_id: HELD.id,
                  version: (sent.version ?? 0) + 1,
                });
          edgeRows.set(String(row.id), row);
          return {
            kind: "json",
            status: request.method === "POST" ? 201 : 200,
            body: { edge: row },
          };
        },
      ],
    });

    const first = await device.create({
      type: "core.note",
      properties: { title: "a", body: "a" },
      source: "notes",
      sourceId: "a.md",
      version: 0,
    });
    const second = await device.create({
      type: "core.note",
      properties: { title: "b", body: "b" },
      source: "notes",
      sourceId: "b.md",
      version: 0,
    });
    const own = await device.create({
      type: "core.note",
      properties: { title: "own", body: "own" },
    });
    const listed = await device.create({
      type: "core.note",
      properties: { title: "listed", body: "listed" },
      source: "listed",
      sourceId: "listed.md",
      version: 0,
    });
    const wider = await device.create({
      type: "core.note",
      properties: { title: "wider", body: "wider" },
      source: "wider",
      sourceId: "wider.md",
      version: 0,
    });
    expect(wider.ok).toBe(true);
    expect(first.ok && second.ok && own.ok && listed.ok).toBe(true);
    if (!first.ok || !second.ok || !own.ok || !listed.ok) return;
    const local = first.value.item_id ?? "";
    const other = await device.update(HELD.id, {
      properties: { title: "held, edited" },
      version: HELD.version,
    });
    expect(other.ok).toBe(true);

    const drained = await device.drain();
    expect(drained.ok, JSON.stringify(drained)).toBe(true);
    if (!drained.ok) return;
    const verdictOf = (id: string) =>
      drained.value.verdicts.find((entry) => entry.id === id);
    expect(
      [verdictOf(first.value.id)?.verdict, verdictOf(first.value.id)?.reason],
      "a create refused for a claim its key does not hold was refused as a write, so a claim granted afterwards would send nothing",
    ).toEqual(["blocked", "credential_refused"]);
    expect(
      [verdictOf(second.value.id)?.verdict, verdictOf(second.value.id)?.reason],
      "a second create naming the same source was not stopped with the first",
    ).toEqual(["blocked", "credential_refused"]);
    expect(
      server.requests.filter(
        (request) =>
          request.method === "POST" &&
          request.pathname === "/items" &&
          request.body.includes('"notes"'),
      ),
      "every create naming the unclaimed source went out, one refusal per create",
    ).toHaveLength(1);
    expect(verdictOf(own.value.id)?.verdict).toBe("accepted");
    expect(verdictOf(other.ok ? other.value.id : "")?.verdict).toBe("accepted");
    expect(drained.value.stopped).toBeNull();
    expect(
      [verdictOf(listed.value.id)?.verdict, verdictOf(listed.value.id)?.reason],
      "a source allow-list's refusal was read as a missing claim, which no claim granted can clear",
    ).toEqual(["refused", "forbidden"]);
    expect(
      [
        verdictOf(wider.ok ? wider.value.id : "")?.verdict,
        verdictOf(wider.ok ? wider.value.id : "")?.reason,
      ],
      "a refusal naming more than the source was read as a missing claim",
    ).toEqual(["refused", "forbidden"]);
    expect(
      drained.value.unclaimed_sources,
      "the drain did not say which source the key does not claim, and `credential_refused` alone reads as a key that no longer works",
    ).toEqual(["notes"]);

    expect((await device.get(local)).ok).toBe(true);
    const edit = await device.update(local, {
      properties: { title: "a, edited" },
      version: 0,
    });
    expect(edit.ok, JSON.stringify(edit)).toBe(true);
    if (!edit.ok) return;
    expect(
      edit.value.depends_on,
      "an edit of an item whose create is blocked did not wait for it, so it goes out to an id the server never held and is refused",
    ).toEqual([first.value.id]);
    const linked = await device.createEdge({
      source: local,
      target: HELD.id,
      type: "references",
    });
    expect(linked.ok, JSON.stringify(linked)).toBe(true);
    if (!linked.ok) return;
    expect(linked.value.depends_on).toEqual([first.value.id]);

    const before = server.requests.length;
    const again = await device.drain();
    expect(again.ok).toBe(true);
    if (!again.ok) return;
    expect(
      server.requests
        .slice(before)
        .map((request) => `${request.method} ${request.pathname}`)
        .filter((sent) => sent !== "GET /"),
    ).toEqual(["POST /items"]);
    const reworded = queuedEdit(
      await device.updateEdge(linked.value.edge_id ?? "", {
        properties: { note: "reworded" },
        version: 0,
      }),
    );
    expect(reworded.ok, JSON.stringify(reworded)).toBe(true);
    if (!reworded.ok) return;
    expect(
      reworded.value.depends_on,
      "an edit of an edge whose create is held did not wait for it",
    ).toEqual([linked.value.id]);

    claimed = true;
    const granted = await device.drain();
    expect(granted.ok, JSON.stringify(granted)).toBe(true);
    if (!granted.ok) return;
    const grantedOf = (id: string) =>
      granted.value.verdicts.find((entry) => entry.id === id)?.verdict;
    expect(
      [
        grantedOf(first.value.id),
        grantedOf(second.value.id),
        grantedOf(edit.value.id),
        grantedOf(linked.value.id),
        grantedOf(reworded.value.id),
      ],
      "a create blocked for a claim was not sent once the key claimed the source",
    ).toEqual(["accepted", "accepted", "accepted", "accepted", "accepted"]);
    expect(granted.value.unclaimed_sources).toEqual([]);
    const patch = server.requests
      .filter(
        (request) =>
          request.method === "PATCH" && request.pathname.startsWith("/items/"),
      )
      .at(-1);
    expect(patch?.pathname).toBe(`/items/${minted.get("a.md") ?? ""}`);
    expect(
      (JSON.parse(patch?.body ?? "{}") as { version?: number }).version,
    ).toBe(1);
  });
});

describe("a blocked write a later accepted edit covers", () => {
  const blockedBy = [
    [
      "ancestor_unavailable",
      refusal(409, "ancestor_unavailable", "no snapshot of that version"),
    ],
    [
      "conflict_unresolved",
      refusal(409, "version_conflict", "the item moved under this"),
    ],
    [
      "key_spent",
      refusal(422, "idempotency_key_reused", "answered for another body"),
    ],
  ] as const;

  it.each(blockedBy)(
    "shows the later edit the server took over a write blocked %s to the same field, and lays the write whole again on release",
    async (reason, refused) => {
      harness = await hydratedHarness(`class-covered-${reason}`, {
        items: held(),
      });
      const { device, server } = harness;
      const older = await device.update(HELD.id, {
        properties: { title: "older", body: "older body" },
        version: HELD.version,
      });
      expect(older.ok, JSON.stringify(older)).toBe(true);
      if (!older.ok) return;
      const later = (title: string, body: string, version: number) =>
        answers.updated(
          wireItem({ id: HELD.id, version, properties: { title, body } }),
        );
      let current = later("theirs", "theirs", HELD.version + 1);
      scriptWrites(server, {
        update: [
          refused,
          () => (current = later("later", "theirs", HELD.version + 2)),
          () => (current = later("older", "older body", HELD.version + 3)),
        ],
        read: [() => current],
      });
      expect((await device.drain()).ok).toBe(true);
      const [blocked] = await queueOf(harness);
      expect(
        [blocked?.verdict, blocked?.reason],
        "the write was not blocked, so nothing below is about a blocked write",
      ).toEqual(["blocked", reason]);
      // The witness: the blocked write is laid over the item until a later
      // edit the server takes covers it.
      const before = await device.get(HELD.id);
      expect(before.ok, JSON.stringify(before)).toBe(true);
      if (!before.ok) return;
      expect(before.value.properties).toMatchObject({
        title: "older",
        body: "older body",
      });

      const newer = await device.update(HELD.id, {
        properties: { title: "later" },
        version: before.value.version,
      });
      expect(newer.ok, JSON.stringify(newer)).toBe(true);
      if (!newer.ok) return;
      expect((await device.drain()).ok).toBe(true);
      const answered = await queueOf(harness);
      expect(
        answered.find((row) => row.id === newer.value.id)?.verdict,
        "the later edit was not accepted, so nothing covers the blocked write",
      ).toBe("accepted");
      const covered = await device.get(HELD.id);
      expect(covered.ok).toBe(true);
      if (!covered.ok) return;
      expect(
        covered.value.properties,
        "the copy laid the older blocked title over the later one the server took, so an app editing from it sends the older title again; or it dropped the blocked body, which nothing later wrote",
      ).toMatchObject({ title: "later", body: "older body" });
      expect(
        answered.find((row) => row.id === older.value.id),
        "the covered write left the queue or lost its verdict or body, so nothing can release or withdraw it",
      ).toMatchObject({ verdict: "blocked", reason, body: blocked?.body });

      expect((await device.forget()).ok).toBe(true);
      const cleared = await queueOf(harness);
      expect(
        cleared.map((row) => row.id),
        "clearing kept the accepted receipt, so the check below is not about a clearing",
      ).toEqual([older.value.id]);
      const afterClear = await device.get(HELD.id);
      expect(
        afterClear.ok && afterClear.value.properties.title,
        "clearing the accepted receipt laid the older blocked title back over the later one",
      ).toBe("later");

      const released = await device.release({ id: older.value.id });
      expect(released.ok && released.value, JSON.stringify(released)).toBe(1);
      const relaid = await device.get(HELD.id);
      expect(
        relaid.ok && relaid.value.properties,
        "the release did not lay the write's whole edit over the copy again",
      ).toMatchObject({ title: "older", body: "older body" });
      const patches = () =>
        server.requests.filter((request) => request.method === "PATCH");
      const patchedBefore = patches().length;
      if (reason === "ancestor_unavailable") {
        scriptWrites(server, {
          create: [
            (request) =>
              answers.created(
                wireItem({
                  ...(JSON.parse(request.body) as {
                    id: string;
                    properties: Record<string, unknown>;
                  }),
                  version: 1,
                }),
              ),
          ],
          read: [() => current],
          history: [
            {
              kind: "json",
              status: 200,
              body: {
                data: [
                  wireItem({
                    id: HELD.id,
                    version: HELD.version,
                    properties: { title: "restored", body: "restored" },
                  }),
                ],
                next_cursor: null,
              },
            },
          ],
        });
      }
      expect((await device.drain()).ok).toBe(true);
      if (reason === "ancestor_unavailable") {
        // `device/unproven-edit-released`: the server's history holds other text at the base the update named.
        expect(
          patches().length,
          "the update the server refused its base for was sent again",
        ).toBe(patchedBefore);
        const copy = server.requests
          .filter(
            (request) =>
              request.method === "POST" && request.pathname === "/items",
          )
          .at(-1);
        const asked = JSON.parse(copy?.body ?? "{}") as {
          conflicted_copy_of?: string;
          properties?: unknown;
        };
        expect(
          asked.conflicted_copy_of,
          "the release kept no conflicted copy of the item",
        ).toBe(HELD.id);
        expect(
          asked.properties,
          "the copy did not carry the write's whole edit",
        ).toMatchObject({ title: "older", body: "older body" });
      } else {
        const sent = patches().at(-1);
        expect(
          (JSON.parse(sent?.body ?? "{}") as { properties?: unknown })
            .properties,
          "the release did not send the write's whole body",
        ).toEqual({ title: "older", body: "older body" });
      }
      expect(server.unmatchedRequests).toEqual([]);
    },
  );
});

describe("an update blocked ancestor_unavailable, released", () => {
  it("sends an update blocked ancestor_unavailable again on release where a read shows the server holds its base with the fingerprint it named", async () => {
    harness = await hydratedHarness("class-unproven-proved", {
      items: held(),
    });
    const { device, server } = harness;
    const edit = await device.update(HELD.id, {
      properties: { title: "mine" },
      version: HELD.version,
    });
    expect(edit.ok, JSON.stringify(edit)).toBe(true);
    if (!edit.ok) return;
    let current = answers.updated(
      wireItem({
        id: HELD.id,
        version: HELD.version,
        properties: { title: "held", body: "held" },
      }),
    );
    scriptWrites(server, {
      update: [
        refusal(409, "ancestor_unavailable", "not filled yet"),
        () =>
          (current = answers.updated(
            wireItem({
              id: HELD.id,
              version: HELD.version + 1,
              properties: { title: "mine", body: "held" },
            }),
          )),
      ],
      read: [() => current],
    });
    expect((await device.drain()).ok).toBe(true);
    const [blocked] = await queueOf(harness);
    expect([blocked?.verdict, blocked?.reason]).toEqual([
      "blocked",
      "ancestor_unavailable",
    ]);

    const released = await device.release({ id: edit.value.id });
    expect(released.ok && released.value, JSON.stringify(released)).toBe(1);
    expect((await device.drain()).ok).toBe(true);
    const patches = server.requests.filter(
      (request) => request.method === "PATCH",
    );
    expect(patches).toHaveLength(2);
    const [first, again] = patches.map(
      (request) =>
        JSON.parse(request.body) as { version?: number; fingerprint?: string },
    );
    expect(first?.fingerprint, "the update named no fingerprint").toBeTypeOf(
      "string",
    );
    expect(again).toMatchObject({
      version: HELD.version,
      fingerprint: first?.fingerprint,
    });
    expect(
      server.requests.filter(
        (request) => request.method === "POST" && request.pathname === "/items",
      ),
      "a copy was asked for an update whose base the server holds",
    ).toEqual([]);
    expect(
      (await queueOf(harness)).find((row) => row.id === edit.value.id)?.verdict,
    ).toBe("accepted");
    expect(server.unmatchedRequests).toEqual([]);
  });
});

describe("withdrawing a write that can never be sent", () => {
  function movedOn(): ScriptedWrites["read"] {
    return [
      answers.updated(
        wireItem({
          id: HELD.id,
          version: HELD.version + 2,
          properties: { title: "theirs", body: "theirs" },
        }),
      ),
    ];
  }

  it("withdraws a write blocked ancestor_unavailable or conflict_unresolved, and puts the item back as the server holds it", async () => {
    for (const [reason, refused] of [
      [
        "ancestor_unavailable",
        refusal(409, "ancestor_unavailable", "no snapshot of that version"),
      ],
      [
        "conflict_unresolved",
        refusal(409, "version_conflict", "the item moved under this"),
      ],
    ] as const) {
      const own = await hydratedHarness(`class-withdraw-${reason}`, {
        items: held(),
      });
      try {
        const [first] = await drainAgainst(own, {
          update: [refused],
          read: movedOn(),
        });
        expect(
          [first?.verdicts[0]?.verdict, first?.verdicts[0]?.reason],
          "the write was not blocked, so the withdraw below is about some other write",
        ).toEqual(["blocked", reason]);
        const blocked = (await queueOf(own))[0];
        if (blocked === undefined) throw new Error("the queue lost the write");
        // The witness: a blocked write is laid over the item (35), so the
        // copy shows the edit until something takes it away.
        const before = await own.device.get(HELD.id);
        expect(before.ok && before.value.properties.title).toBe("edited");

        const withdrawn = await own.device.withdraw(blocked.id);
        expect(withdrawn.ok, JSON.stringify(withdrawn)).toBe(true);
        if (!withdrawn.ok) return;
        expect(
          withdrawn.value,
          `a write blocked ${reason} was not withdrawn, so an app shows text the server will never take for as long as it runs`,
        ).toEqual([blocked.id]);
        expect(
          await queueOf(own),
          "the withdrawn write is still queued, so a release or a reason clearing sends it again to be refused the same way",
        ).toEqual([]);
        const after = await own.device.get(HELD.id);
        expect(after.ok).toBe(true);
        if (!after.ok) return;
        expect(
          [after.value.properties.title, after.value.version],
          "the copy still shows the withdrawn edit, or the version it was based on, rather than the item the server holds",
        ).toEqual(["theirs", HELD.version + 2]);

        const sent = own.server.requests.filter(
          (request) => request.method === "PATCH",
        ).length;
        expect((await own.device.drain()).ok).toBe(true);
        expect(
          own.server.requests.filter((request) => request.method === "PATCH")
            .length,
          "a drain after the withdraw sent the write again",
        ).toBe(sent);
      } finally {
        await own.stop();
      }
    }
  });

  it("lays a write still waiting back over the item a withdraw puts back", async () => {
    harness = await hydratedHarness("class-withdraw-lays-over", {
      items: held(),
    });
    const { device, server } = harness;
    const [first] = await drainAgainst(harness, {
      update: [
        refusal(409, "ancestor_unavailable", "no snapshot of that version"),
        { kind: "drop" },
      ],
      read: movedOn(),
    });
    expect(first?.verdicts[0]?.reason).toBe("ancestor_unavailable");
    const blocked = (await queueOf(harness))[0];
    if (blocked === undefined) throw new Error("the queue lost the write");

    // A second edit, of another property, goes out and has no answer, so
    // it is still waiting when the first is withdrawn.
    const body = await device.update(HELD.id, {
      properties: { body: "mine" },
      version: HELD.version,
    });
    expect(body.ok, JSON.stringify(body)).toBe(true);
    expect((await device.drain()).ok).toBe(true);
    expect(
      (await queueOf(harness)).find((row) => row.id !== blocked.id)?.verdict,
      "the second edit was answered, so nothing below is about a write still waiting",
    ).toBeNull();

    const withdrawn = await device.withdraw(blocked.id);
    expect(withdrawn.ok && withdrawn.value, JSON.stringify(withdrawn)).toEqual([
      blocked.id,
    ]);
    const after = await device.get(HELD.id);
    expect(after.ok).toBe(true);
    if (!after.ok) return;
    expect(
      after.value.properties,
      "the item a withdraw put back dropped the edit still waiting, or kept the withdrawn one",
    ).toMatchObject({ title: "theirs", body: "mine" });
    expect(server.unmatchedRequests).toEqual([]);
  });

  it("will not withdraw a write that may yet land or be released", async () => {
    const setup = await createHeldFor("class-withdraw-refuses");
    harness = setup.harness;
    const { device } = harness;
    const edit = await device.update(HELD.id, {
      properties: { title: "edited" },
      version: HELD.version,
    });
    expect(edit.ok).toBe(true);
    if (!edit.ok) return;

    const unanswered = await device.withdraw(edit.value.id);
    expect(unanswered.ok, JSON.stringify(unanswered)).toBe(true);
    expect(
      unanswered.ok && unanswered.value,
      "a write that has not been answered was withdrawn, and it may yet land",
    ).toEqual([]);

    const waiting = await device.withdraw(setup.edit.id);
    expect(waiting.ok, JSON.stringify(waiting)).toBe(true);
    expect(
      waiting.ok && waiting.value,
      "a write held for a blocked create was withdrawn, and it goes once that create does",
    ).toEqual([]);
    expect(
      (await queueOf(harness)).map((row) => row.id),
      "a withdraw that withdrew nothing changed the queue",
    ).toEqual([setup.create.id, setup.edit.id, edit.value.id]);

    const unknown = await device.withdraw("not-a-queued-write");
    expect(unknown.ok).toBe(false);
    if (!unknown.ok) expect(unknown.refusal.code).toBe("not_found");

    // The witness: the create it waits for, blocked for a reason no
    // sending clears, is one a withdraw takes.
    const taken = await device.withdraw(setup.create.id);
    expect(taken.ok && taken.value, JSON.stringify(taken)).toEqual([
      setup.create.id,
    ]);
  });

  it("withdraws a write blocked key_spent without sending it, and the write behind it goes as it stands", async () => {
    harness = await hydratedHarness("class-withdraw-key-spent", {
      items: held(),
    });
    const { device, server } = harness;
    const [first] = await drainAgainst(harness, {
      update: [
        refusal(422, "idempotency_key_reused", "answered for another body"),
        { kind: "drop" },
      ],
      read: movedOn(),
    });
    expect(
      [first?.verdicts[0]?.verdict, first?.verdicts[0]?.reason],
      "the write was not blocked key_spent, so the withdraw below is about some other write",
    ).toEqual(["blocked", "key_spent"]);
    const spent = (await queueOf(harness))[0];
    if (spent === undefined) throw new Error("the queue lost the write");
    const sent = (value: string) =>
      server.requests.filter(
        (request) =>
          request.method === "PATCH" && request.body.includes(`"${value}"`),
      ).length;

    const behind = await device.update(HELD.id, {
      properties: { body: "mine" },
      version: HELD.version,
    });
    expect(behind.ok, JSON.stringify(behind)).toBe(true);
    if (!behind.ok) return;
    expect(
      behind.value.follows,
      "the second edit does not follow the blocked one, so nothing below is about a write behind it",
    ).toBe(spent.id);
    expect((await device.drain()).ok).toBe(true);
    expect(
      sent("mine"),
      "the edit behind a write blocked key_spent was held for it",
    ).toBe(1);

    const withdrawn = await device.withdraw(spent.id);
    expect(withdrawn.ok, JSON.stringify(withdrawn)).toBe(true);
    if (!withdrawn.ok) return;
    expect(
      withdrawn.value,
      "a write blocked key_spent was not withdrawn, so only a release, which sends it again under a fresh key, takes it from the queue",
    ).toEqual([spent.id]);
    expect(
      (await queueOf(harness)).map((row) => [row.id, row.verdict]),
      "the withdraw took out or answered the edit behind, which does not wait for the withdrawn write",
    ).toEqual([[behind.value.id, null]]);
    const after = await device.get(HELD.id);
    expect(after.ok).toBe(true);
    if (!after.ok) return;
    expect(
      after.value.properties,
      "the copy kept the withdrawn edit, or dropped the edit behind it",
    ).toMatchObject({ title: "theirs", body: "mine" });

    expect((await device.drain()).ok).toBe(true);
    expect(sent("edited"), "the withdrawn write was sent again").toBe(1);
    expect(
      sent("mine"),
      "the edit behind the withdrawn write was not sent again as it stands",
    ).toBe(2);
  });

  it("refuses unsent the writes held for a create withdrawn while blocked key_spent", async () => {
    harness = await hydratedHarness("class-withdraw-key-spent-create", {
      items: held(),
    });
    const { device, server } = harness;
    const created = await device.create({
      type: "core.note",
      properties: { title: "mine", body: "mine" },
      source: "notes",
      version: 0,
    });
    expect(created.ok, JSON.stringify(created)).toBe(true);
    if (!created.ok) return;
    const local = created.value.item_id ?? "";
    scriptWrites(server, {
      create: [
        refusal(422, "idempotency_key_reused", "answered for another body"),
      ],
      read: [refusal(404, "item_not_found", "Item not found")],
    });
    expect((await device.drain()).ok).toBe(true);
    const edit = await device.update(local, {
      properties: { title: "mine, edited" },
      version: 0,
    });
    expect(edit.ok, JSON.stringify(edit)).toBe(true);
    if (!edit.ok) return;
    expect((await device.drain()).ok).toBe(true);
    const queue = await queueOf(harness);
    expect(
      [
        queue.find((row) => row.id === created.value.id)?.reason,
        queue.find((row) => row.id === edit.value.id)?.depends_on,
      ],
      "the create was not blocked key_spent with the edit held for it, so nothing below is about a write held for it",
    ).toEqual(["key_spent", [created.value.id]]);

    const withdrawn = await device.withdraw(created.value.id);
    expect(withdrawn.ok && withdrawn.value, JSON.stringify(withdrawn)).toEqual([
      created.value.id,
    ]);
    const left = await queueOf(harness);
    expect(
      left.map((row) => [row.id, row.verdict, row.reason]),
      "the edit held for the withdrawn create was not refused unsent, so it waits for a write the queue no longer holds",
    ).toEqual([
      [edit.value.id, "refused", "the create_item it waits for was withdrawn"],
    ]);
    expect(
      (await device.get(local)).ok,
      "the copy kept the item a withdrawn create minted, which exists nowhere",
    ).toBe(false);
    const released = await device.release({ id: edit.value.id });
    expect(released.ok && released.value).toBe(0);
    expect((await device.drain()).ok).toBe(true);
    expect(
      [
        server.requests.filter(
          (request) =>
            request.method === "POST" && request.pathname === "/items",
        ).length,
        server.requests.filter((request) => request.method === "PATCH").length,
      ],
      "the withdrawn create, or the edit held for it, was sent again",
    ).toEqual([1, 0]);
  });

  it("sends the writes held for a create withdrawn while blocked key_spent to the item the create made, where the read finds it", async () => {
    harness = await hydratedHarness("class-withdraw-key-spent-landed", {
      items: held(),
    });
    const { device, server } = harness;
    const created = await device.create({
      type: "core.note",
      properties: { title: "mine", body: "mine" },
      source: "notes",
      version: 0,
    });
    expect(created.ok, JSON.stringify(created)).toBe(true);
    if (!created.ok) return;
    const local = created.value.item_id ?? "";
    let landed = false;
    const made = (version: number, title: string) =>
      wireItem({
        id: local,
        version,
        source: "notes",
        properties: { title, body: "mine" },
      });
    scriptWrites(server, {
      create: [
        refusal(422, "idempotency_key_reused", "answered for another body"),
      ],
      update: [answers.updated(made(2, "mine, edited"))],
      read: [
        (request) =>
          landed && request.pathname === `/items/${local}`
            ? answers.updated(made(1, "mine"))
            : refusal(404, "item_not_found", "Item not found"),
      ],
    });
    expect((await device.drain()).ok).toBe(true);
    const edit = await device.update(local, {
      properties: { title: "mine, edited" },
      version: 0,
    });
    expect(edit.ok, JSON.stringify(edit)).toBe(true);
    if (!edit.ok) return;
    expect((await device.drain()).ok).toBe(true);
    const before = await queueOf(harness);
    expect(
      [
        before.find((row) => row.id === created.value.id)?.reason,
        before.find((row) => row.id === edit.value.id)?.depends_on,
      ],
      "the create was not blocked key_spent with the edit held for it, so nothing below is about a write held for it",
    ).toEqual(["key_spent", [created.value.id]]);
    expect(
      server.requests.filter((request) => request.method === "PATCH"),
      "the edit held for the create was sent before the withdraw",
    ).toEqual([]);

    landed = true;
    const withdrawn = await device.withdraw(created.value.id);
    expect(withdrawn.ok && withdrawn.value, JSON.stringify(withdrawn)).toEqual([
      created.value.id,
    ]);
    const left = await queueOf(harness);
    expect(
      left.map((row) => [row.id, row.verdict === "refused", row.depends_on]),
      "the edit held for a withdrawn create the server holds was refused, or still waits for the create",
    ).toEqual([[edit.value.id, false, []]]);
    const shown = await device.get(local);
    expect(
      shown.ok && shown.value.properties,
      "the copy dropped the item the create made, or the edit laid over it",
    ).toMatchObject({ title: "mine, edited", body: "mine" });

    expect((await device.drain()).ok).toBe(true);
    const patches = server.requests.filter(
      (request) => request.method === "PATCH",
    );
    expect(
      patches.map((request) => [
        request.pathname,
        (JSON.parse(request.body) as { version?: number }).version,
        (JSON.parse(request.body) as { properties?: { title?: string } })
          .properties?.title,
      ]),
      "the edit was not sent once, on the version the create made, to the item the create made",
    ).toEqual([[`/items/${local}`, 1, "mine, edited"]]);
    expect(
      server.requests.filter(
        (request) => request.method === "POST" && request.pathname === "/items",
      ).length,
      "the withdrawn create was sent again",
    ).toBe(1);
    expect(
      (await queueOf(harness)).map((row) => [row.id, row.verdict]),
    ).toEqual([[edit.value.id, "accepted"]]);
  });

  async function keySpentCreate(
    label: string,
    draft: Draft,
    served: (id: string) => Record<string, unknown>,
  ): Promise<{
    harness: Harness;
    create: QueuedWrite;
    id: string;
    land: () => void;
  }> {
    const started = await hydratedHarness(label, { items: held() });
    harness = started;
    const created = await started.device.create(draft);
    expect(created.ok, JSON.stringify(created)).toBe(true);
    if (!created.ok) throw new Error(created.refusal.raw);
    const id = created.value.item_id ?? "";
    let landed = false;
    scriptWrites(started.server, {
      create: [
        refusal(422, "idempotency_key_reused", "answered for another body"),
      ],
      read: [
        (request) =>
          landed && request.pathname === `/items/${id}`
            ? answers.updated(served(id))
            : refusal(404, "item_not_found", "Item not found"),
      ],
    });
    expect((await started.device.drain()).ok).toBe(true);
    expect(
      (await queueOf(started)).find((row) => row.id === created.value.id)
        ?.reason,
      "the create was not blocked key_spent, so nothing below is about a create withdrawn while blocked key_spent",
    ).toBe("key_spent");
    return {
      harness: started,
      create: created.value,
      id,
      land: () => {
        landed = true;
      },
    };
  }

  it("sends a delete held for a create withdrawn while blocked key_spent on version 1, where the read finds the item at version 1", async () => {
    const {
      harness: started,
      create,
      id,
      land,
    } = await keySpentCreate(
      "class-withdraw-landed-delete",
      {
        type: "core.note",
        properties: { title: "mine", body: "mine" },
        source: "notes",
        version: 0,
      },
      (id) =>
        wireItem({
          id,
          version: 1,
          source: "notes",
          properties: { title: "mine", body: "mine" },
        }),
    );
    const { device, server } = started;
    server.answer("DELETE", /^\/items\/[^/]+$/, writeAnswers.ok());
    const deleted = await device.deleteItem(id);
    expect(deleted.ok, JSON.stringify(deleted)).toBe(true);
    if (!deleted.ok) return;
    expect(
      [deleted.value.base_version, deleted.value.depends_on],
      "the delete was not made on the create and held for it, so nothing below is about a delete held for a withdrawn create",
    ).toEqual([0, [create.id]]);

    land();
    const withdrawn = await device.withdraw(create.id);
    expect(withdrawn.ok && withdrawn.value, JSON.stringify(withdrawn)).toEqual([
      create.id,
    ]);
    const drained = await device.drain();
    expect(drained.ok, JSON.stringify(drained)).toBe(true);
    if (!drained.ok) return;
    expect(
      drained.value.verdicts.find((row) => row.id === deleted.value.id)
        ?.verdict,
      "the delete held for a withdrawn create the server holds was refused, so the item the person deleted stays on the server",
    ).toBe("accepted");
    expect(
      server.requests
        .filter((request) => request.method === "DELETE")
        .map((request) => [request.pathname, request.query.get("version")]),
      "the delete was not sent once, on the version the create made, to the item the create made",
    ).toEqual([[`/items/${id}`, "1"]]);
  });

  async function editSentAfterLandedWithdraw(
    label: string,
    served: { title: string; body: string },
  ): Promise<number | undefined> {
    const {
      harness: started,
      create,
      id,
      land,
    } = await keySpentCreate(
      label,
      {
        type: "core.note",
        properties: { title: "mine", body: "mine" },
        source: "notes",
        version: 0,
      },
      (id) => wireItem({ id, version: 2, source: "notes", properties: served }),
    );
    const { device, server } = started;
    scriptWrites(server, {
      update: [
        answers.updated(
          wireItem({
            id,
            version: 3,
            source: "notes",
            properties: { ...served, title: "mine, edited" },
          }),
        ),
      ],
    });
    const edit = await device.update(id, {
      properties: { title: "mine, edited" },
      version: 0,
    });
    expect(edit.ok, JSON.stringify(edit)).toBe(true);
    if (!edit.ok) return undefined;
    expect(
      edit.value.depends_on,
      "the edit was not held for the create, so nothing below is about an edit held for a withdrawn create",
    ).toEqual([create.id]);

    land();
    const withdrawn = await device.withdraw(create.id);
    expect(withdrawn.ok && withdrawn.value, JSON.stringify(withdrawn)).toEqual([
      create.id,
    ]);
    expect((await device.drain()).ok).toBe(true);
    const patches = server.requests.filter(
      (request) =>
        request.method === "PATCH" && request.pathname === `/items/${id}`,
    );
    expect(patches.length, "the edit was not sent once").toBe(1);
    return (JSON.parse(patches[0]?.body ?? "{}") as { version?: number })
      .version;
  }

  it("sends an edit held for a create withdrawn while blocked key_spent on the version the read finds past 1, where the item holds what the edit read", async () => {
    expect(
      await editSentAfterLandedWithdraw("class-withdraw-landed-edit-found", {
        title: "mine",
        body: "theirs",
      }),
      "the edit was not sent on the version the read found, though the item there holds the title the edit changed as the person saw it",
    ).toBe(2);
  });

  it("sends an edit held for a create withdrawn while blocked key_spent on version 1, where the read finds the item past 1 with the property the edit changed changed", async () => {
    expect(
      await editSentAfterLandedWithdraw("class-withdraw-landed-edit-moved", {
        title: "theirs",
        body: "mine",
      }),
      "the edit was not sent on version 1, so it overwrites a title another writer set that the person never saw",
    ).toBe(1);
  });

  async function deleteAfterLandedWithdraw(
    label: string,
    title: string,
    named:
      | { create: "time and source" }
      | { create: "neither"; occurredAt?: string },
  ): Promise<{
    sent: Array<string | null>;
    verdict: string | null | undefined;
  }> {
    const at = "2026-01-01T00:00:00.000Z";
    const createdAt = "2026-01-02T00:00:00.000Z";
    const {
      harness: started,
      create,
      id,
      land,
    } = await keySpentCreate(
      label,
      named.create === "time and source"
        ? {
            type: "core.note",
            properties: { title: "mine", body: "mine" },
            source: "notes",
            version: 0,
            occurredAt: at,
          }
        : {
            type: "core.note",
            properties: { title: "mine", body: "mine" },
            version: 0,
          },
      (id) =>
        named.create === "time and source"
          ? wireItem({
              id,
              version: 2,
              source: "notes",
              occurred_at: at,
              properties: { title, body: "mine" },
            })
          : {
              ...wireItem({
                id,
                version: 2,
                created_at: createdAt,
                occurred_at: named.occurredAt ?? createdAt,
                properties: { title, body: "mine" },
              }),
              schema_version: 2,
            },
    );
    const { device, server } = started;
    server.answer("DELETE", /^\/items\/[^/]+$/, writeAnswers.ok());
    const deleted = await device.deleteItem(id);
    expect(deleted.ok, JSON.stringify(deleted)).toBe(true);
    if (!deleted.ok) return { sent: [], verdict: undefined };
    expect(
      deleted.value.depends_on,
      "the delete was not held for the create, so nothing below is about a delete held for a withdrawn create",
    ).toEqual([create.id]);

    land();
    const withdrawn = await device.withdraw(create.id);
    expect(withdrawn.ok && withdrawn.value, JSON.stringify(withdrawn)).toEqual([
      create.id,
    ]);
    const drained = await device.drain();
    expect(drained.ok, JSON.stringify(drained)).toBe(true);
    return {
      sent: server.requests
        .filter((request) => request.method === "DELETE")
        .map((request) => request.query.get("version")),
      verdict: drained.ok
        ? drained.value.verdicts.find((row) => row.id === deleted.value.id)
            ?.verdict
        : undefined,
    };
  }

  it("sends a delete held for a create withdrawn while blocked key_spent on the version the read finds past 1, where the item holds what the delete read", async () => {
    expect(
      await deleteAfterLandedWithdraw(
        "class-withdraw-landed-delete-found",
        "mine",
        { create: "time and source" },
      ),
      "the delete was not sent once, on the version the read found, though the item there is what the person deleted",
    ).toEqual({ sent: ["2"], verdict: "accepted" });
  });

  it("sends a delete held for a create withdrawn while blocked key_spent on the version the read finds past 1, where the create named no time or source and the item holds what the delete read", async () => {
    expect(
      await deleteAfterLandedWithdraw(
        "class-withdraw-landed-delete-found-unnamed",
        "mine",
        { create: "neither" },
      ),
      "the delete was not sent once, on the version the read found, though the item there differs from what the person deleted only in the time, source and schema version the server chose for the create",
    ).toEqual({ sent: ["2"], verdict: "accepted" });
  });

  it("refuses unsent a delete held for a create withdrawn while blocked key_spent, where the read finds the item past 1 with content the delete did not read", async () => {
    expect(
      await deleteAfterLandedWithdraw(
        "class-withdraw-landed-delete-moved",
        "theirs",
        { create: "time and source" },
      ),
      "the delete was sent, so content another writer set goes to the bin unseen by the person who deleted",
    ).toEqual({ sent: [], verdict: "refused" });
  });

  it("refuses unsent a delete held for a create withdrawn while blocked key_spent that named no time, where the read finds the item past 1 with a time of its own", async () => {
    expect(
      await deleteAfterLandedWithdraw(
        "class-withdraw-landed-delete-moved-time",
        "mine",
        { create: "neither", occurredAt: "2026-03-01T00:00:00.000Z" },
      ),
      "the delete was sent, so a time another writer set goes to the bin unseen by the person who deleted",
    ).toEqual({ sent: [], verdict: "refused" });
  });

  it("reads the edges of a create withdrawn while blocked key_spent, where the read finds the item, and holds the server's edge in place of the one it showed", async () => {
    const servedEdge = "01a00000-0000-7000-8000-0000000000e2";
    const {
      harness: started,
      create,
      id,
      land,
    } = await keySpentCreate(
      "class-withdraw-landed-edges",
      {
        type: "core.note",
        properties: { title: "drawn", body: "drawn" },
        source: "notes",
        version: 0,
        edges: { references: [HELD.id] },
      },
      (id) =>
        wireItem({
          id,
          version: 1,
          source: "notes",
          properties: { title: "drawn", body: "drawn" },
        }),
    );
    const { device, server } = started;
    const shown = await device.edgesFrom(id);
    expect(
      shown.ok && shown.value.map((edge) => edge.to_id),
      "the create was not shown with the edge it was drawn with, so nothing below is about that edge",
    ).toEqual([HELD.id]);
    const drawn = shown.ok ? (shown.value[0]?.id ?? "") : "";
    expect(drawn).not.toBe(servedEdge);
    server.copyAnswer("GET", `/items/${id}/edges`, {
      kind: "json",
      status: 200,
      body: {
        data: [wireEdge({ id: servedEdge, from_id: id, to_id: HELD.id })],
        next_cursor: null,
      },
    });

    land();
    const withdrawn = await device.withdraw(create.id);
    expect(withdrawn.ok && withdrawn.value, JSON.stringify(withdrawn)).toEqual([
      create.id,
    ]);
    expect((await device.drain()).ok).toBe(true);
    expect(
      server.requests.filter(
        (request) =>
          request.method === "GET" && request.pathname === `/items/${id}/edges`,
      ).length,
      "the device did not read the item's edges, so it never holds the server's edge in place of the one it made",
    ).toBe(1);
    const held = await device.edgesFrom(id);
    expect(
      held.ok && held.value.map((edge) => [edge.id, edge.to_id]),
      "the copy kept the edge under the id it made, which the server never holds, or dropped the edge the server made",
    ).toEqual([[servedEdge, HELD.id]]);
  });

  it("keeps an item created over a create withdrawn while blocked key_spent, where the read finds the create's item", async () => {
    const {
      harness: started,
      create,
      id,
      land,
    } = await keySpentCreate(
      "class-withdraw-landed-keeps-item",
      {
        type: "core.note",
        properties: { title: "first", body: "first" },
        source: "notes",
        version: 0,
      },
      (id) =>
        wireItem({
          id,
          version: 1,
          source: "notes",
          properties: { title: "first", body: "first" },
        }),
    );
    const { device } = started;
    const second = await device.create({
      type: "core.note",
      properties: { title: "second", body: "second" },
      source: "notes",
      version: 0,
      edges: { references: [id] },
    });
    expect(second.ok, JSON.stringify(second)).toBe(true);
    if (!second.ok) return;
    const other = second.value.item_id ?? "";
    expect(
      [second.value.depends_on, (await device.get(other)).ok],
      "the second create did not wait for the first, or the copy did not show it, so nothing below is about a create held for a withdrawn one",
    ).toEqual([[create.id], true]);

    land();
    const withdrawn = await device.withdraw(create.id);
    expect(withdrawn.ok && withdrawn.value, JSON.stringify(withdrawn)).toEqual([
      create.id,
    ]);
    expect(
      (await queueOf(started)).map((row) => [row.id, row.depends_on]),
      "the create held for a withdrawn create the server holds left the queue, or still waits for it",
    ).toEqual([[second.value.id, []]]);
    const shown = await device.get(other);
    expect(
      shown.ok && shown.value.properties,
      "the copy dropped the item a create still queued makes, so the person loses it until the create is answered",
    ).toMatchObject({ title: "second", body: "second" });
    const drawn = await device.edgesFrom(other);
    expect(
      drawn.ok && drawn.value.map((edge) => edge.to_id),
      "the copy dropped the edge the queued create was drawn with",
    ).toEqual([id]);
  });

  it("keeps an edge created from a create withdrawn while blocked key_spent, where the read finds the create's item", async () => {
    const {
      harness: started,
      create,
      id,
      land,
    } = await keySpentCreate(
      "class-withdraw-landed-keeps-edge",
      {
        type: "core.note",
        properties: { title: "linked", body: "linked" },
        source: "notes",
        version: 0,
      },
      (id) =>
        wireItem({
          id,
          version: 1,
          source: "notes",
          properties: { title: "linked", body: "linked" },
        }),
    );
    const { device, server } = started;
    const linked = await device.createEdge({
      source: id,
      target: HELD.id,
      type: "references",
    });
    expect(linked.ok, JSON.stringify(linked)).toBe(true);
    if (!linked.ok) return;
    const edge = linked.value.edge_id ?? "";
    server.copyAnswer(
      "GET",
      `/edges/${edge}`,
      refusal(404, "edge_not_found", "Edge not found"),
    );
    const before = await device.edgesFrom(id);
    expect(
      [
        linked.value.depends_on,
        before.ok && before.value.map((shown) => shown.id),
      ],
      "the edge did not wait for the create, or the copy did not show it, so nothing below is about an edge held for a withdrawn create",
    ).toEqual([[create.id], [edge]]);

    land();
    const withdrawn = await device.withdraw(create.id);
    expect(withdrawn.ok && withdrawn.value, JSON.stringify(withdrawn)).toEqual([
      create.id,
    ]);
    expect(
      (await queueOf(started)).map((row) => [row.id, row.depends_on]),
      "the edge create held for a withdrawn create the server holds left the queue, or still waits for it",
    ).toEqual([[linked.value.id, []]]);
    const after = await device.edgesFrom(id);
    expect(
      after.ok && after.value.map((shown) => [shown.id, shown.to_id]),
      "the copy dropped the edge a create still queued makes",
    ).toEqual([[edge, HELD.id]]);
  });

  it("clears the own time of the item a create withdrawn while blocked key_spent made, to the creation time the read finds", async () => {
    const own = "2020-01-01T00:00:00.000Z";
    const createdAt = "2026-01-01T00:00:00.000Z";
    let row: Record<string, unknown> = {};
    const {
      harness: started,
      create,
      id,
      land,
    } = await keySpentCreate(
      "class-withdraw-landed-time",
      {
        type: "core.note",
        properties: { title: "timed", body: "timed" },
        source: "notes",
        version: 0,
        occurredAt: own,
      },
      () => row,
    );
    const { device, server } = started;
    row = wireItem({
      id,
      version: 1,
      source: "notes",
      occurred_at: own,
      created_at: createdAt,
      properties: { title: "timed", body: "timed" },
    });
    scriptWrites(server, {
      update: [
        (request) => {
          const edit = JSON.parse(request.body) as { occurred_at?: string };
          row = {
            ...row,
            version: (row.version as number) + 1,
            occurred_at: edit.occurred_at ?? row.occurred_at,
          };
          return answers.updated(row);
        },
      ],
    });
    const cleared = await device.update(id, {
      properties: {},
      version: 0,
      clearOccurredAt: true,
    });
    expect(cleared.ok, JSON.stringify(cleared)).toBe(true);

    land();
    const withdrawn = await device.withdraw(create.id);
    expect(withdrawn.ok && withdrawn.value, JSON.stringify(withdrawn)).toEqual([
      create.id,
    ]);
    expect((await device.drain()).ok).toBe(true);
    expect(
      server.requests
        .filter(
          (request) =>
            request.method === "PATCH" && request.pathname === `/items/${id}`,
        )
        .map(
          (request) =>
            (JSON.parse(request.body) as { occurred_at?: string }).occurred_at,
        )
        .filter((time) => time !== undefined),
      "the drain did not send the clear once, as the creation time the read found",
    ).toEqual([createdAt]);
    const shown = await device.get(id);
    expect(shown.ok && shown.value?.occurred_at).toBe(createdAt);
  });

  it("changes nothing when it cannot read the item back", async () => {
    harness = await hydratedHarness("class-withdraw-unread", {
      items: held(),
    });
    const { device } = harness;
    const [first] = await drainAgainst(harness, {
      update: [
        refusal(409, "ancestor_unavailable", "no snapshot of that version"),
      ],
      read: [{ kind: "drop" }, ...(movedOn() ?? [])],
    });
    expect(first?.verdicts[0]?.reason).toBe("ancestor_unavailable");
    const blocked = (await queueOf(harness))[0];
    if (blocked === undefined) throw new Error("the queue lost the write");

    const failed = await device.withdraw(blocked.id);
    expect(
      failed.ok,
      "a withdraw that could not read the item back answered as though it had",
    ).toBe(false);
    expect(
      (await queueOf(harness)).map((row) => [row.id, row.reason]),
      "a withdraw that could not read the item back took the write out of the queue anyway",
    ).toEqual([[blocked.id, "ancestor_unavailable"]]);
    const kept = await device.get(HELD.id);
    expect(
      kept.ok && kept.value.properties.title,
      "a withdraw that could not read the item back changed the copy",
    ).toBe("edited");

    // The witness: the same withdraw, once the server answers, goes.
    const withdrawn = await device.withdraw(blocked.id);
    expect(withdrawn.ok && withdrawn.value, JSON.stringify(withdrawn)).toEqual([
      blocked.id,
    ]);
  });

  it("withdraws a dead write, and puts the item back as the server holds it", async () => {
    harness = await hydratedHarness("class-withdraw-dead", { items: held() });
    const { device } = harness;
    const unreadable = { kind: "json", status: 200, body: "not an answer" };
    const reports = await drainAgainst(
      harness,
      {
        update: [unreadable as Answer],
        read: [{ kind: "drop" }, ...(movedOn() ?? [])],
      },
      5,
    );
    expect(
      reports[4]?.verdicts[0]?.verdict,
      "the write did not reach the ceiling, so the withdraw below is about some other write",
    ).toBe("dead");
    const dead = (await queueOf(harness))[0];
    if (dead === undefined) throw new Error("the queue lost the write");
    // The witness: a dead write is laid over the item, so the copy shows
    // the edit until something takes it away.
    const before = await device.get(HELD.id);
    expect(before.ok && before.value.properties.title).toBe("edited");

    const unread = await device.withdraw(dead.id);
    expect(
      unread.ok,
      "a withdraw that could not read the item back answered as though it had",
    ).toBe(false);
    expect(
      (await queueOf(harness)).map((row) => [row.id, row.verdict]),
      "a withdraw that could not read the item back took the dead write out of the queue anyway",
    ).toEqual([[dead.id, "dead"]]);

    const withdrawn = await device.withdraw(dead.id);
    expect(
      withdrawn.ok && withdrawn.value,
      "a dead write was not withdrawn, so nothing a person does takes it from the queue",
    ).toEqual([dead.id]);
    expect(await queueOf(harness)).toEqual([]);
    const after = await device.get(HELD.id);
    expect(after.ok).toBe(true);
    if (!after.ok) return;
    expect(
      [after.value.properties.title, after.value.version],
      "the copy still shows the dead edit rather than the item the server holds",
    ).toEqual(["theirs", HELD.version + 2]);

    const again = await device.withdraw(dead.id);
    expect(again.ok).toBe(false);
    if (!again.ok) expect(again.refusal.code).toBe("not_found");
  });

  it("withdraws a dead create, which a later edit of its item waited for, and keeps that edit refused", async () => {
    harness = await hydratedHarness("class-withdraw-dead-create", {
      items: held(),
    });
    const { device } = harness;
    const created = await device.create({
      type: "core.note",
      properties: { title: "mine", body: "mine" },
      source: "notes",
      version: 0,
    });
    expect(created.ok, JSON.stringify(created)).toBe(true);
    if (!created.ok) return;
    const local = created.value.item_id ?? "";
    const edit = await device.update(local, {
      properties: { title: "mine, edited" },
      version: 0,
    });
    expect(edit.ok, JSON.stringify(edit)).toBe(true);
    if (!edit.ok) return;
    scriptWrites(harness.server, {
      create: [{ kind: "json", status: 200, body: "not an answer" } as Answer],
      read: [refusal(404, "item_not_found", "Item not found")],
    });
    for (let pass = 0; pass < 5; pass += 1)
      expect((await device.drain()).ok).toBe(true);
    expect(
      (await queueOf(harness)).map((row) => [row.id, row.verdict]),
      "the create did not reach the ceiling with the edit refused behind it, so nothing below is about a dead create",
    ).toEqual([
      [created.value.id, "dead"],
      [edit.value.id, "refused"],
    ]);

    const withdrawn = await device.withdraw(created.value.id);
    expect(
      withdrawn.ok && withdrawn.value,
      "a dead create was not withdrawn",
    ).toEqual([created.value.id]);
    expect(
      (await queueOf(harness)).map((row) => [row.id, row.verdict]),
      "the edit that waited for the withdrawn create was taken out of the queue, or left able to be sent",
    ).toEqual([[edit.value.id, "refused"]]);
    const released = await device.release({ id: edit.value.id });
    expect(
      released.ok && released.value,
      "an edit that waited for a withdrawn create was released, and would go to an item that was never made",
    ).toBe(0);
    expect((await device.get(local)).ok).toBe(false);
  });

  async function createHeldFor(label: string): Promise<{
    harness: Harness;
    create: QueuedWrite;
    edit: QueuedWrite;
    local: string;
  }> {
    const own = await hydratedHarness(label, { items: held() });
    const created = await own.device.create({
      type: "core.note",
      properties: { title: "mine", body: "mine" },
      source: "notes",
      version: 0,
    });
    expect(created.ok, JSON.stringify(created)).toBe(true);
    if (!created.ok) throw new Error("unreachable: the assertion above threw");
    const local = created.value.item_id ?? "";
    scriptWrites(own.server, {
      // The server does not produce this refusal for an unkeyed create; the fixture isolates the withdraw classification.
      create: [
        answers.ancestorUnavailable(
          {
            id: local,
            version: 2,
            properties: { title: "gone" },
            tier: "library",
            occurred_at: "2026-01-01T00:00:00.000Z",
            source_id: null,
            type: "core.note",
          },
          0,
        ),
      ],
      read: [refusal(404, "item_not_found", "Item not found")],
    });
    expect((await own.device.drain()).ok).toBe(true);
    const edit = await own.device.update(local, {
      properties: { title: "mine, edited" },
      version: 0,
    });
    expect(edit.ok, JSON.stringify(edit)).toBe(true);
    if (!edit.ok) throw new Error("unreachable: the assertion above threw");
    expect((await own.device.drain()).ok).toBe(true);
    const queue = await queueOf(own);
    const create = queue.find((row) => row.id === created.value.id);
    const held_ = queue.find((row) => row.id === edit.value.id);
    expect(
      [create?.reason, held_?.depends_on],
      "the create was not blocked with the edit held for it, so nothing below is about a write held for a withdrawn one",
    ).toEqual(["ancestor_unavailable", [created.value.id]]);
    if (create === undefined || held_ === undefined)
      throw new Error("unreachable: the assertion above threw");
    return { harness: own, create, edit: held_, local };
  }

  it("refuses unsent the writes held for a withdrawn create, and never releases them", async () => {
    const setup = await createHeldFor("class-withdraw-held");
    harness = setup.harness;
    const { device, server } = harness;
    // The witness: before the withdraw, the minted item is held.
    expect((await device.get(setup.local)).ok).toBe(true);

    const withdrawn = await device.withdraw(setup.create.id);
    expect(withdrawn.ok && withdrawn.value, JSON.stringify(withdrawn)).toEqual([
      setup.create.id,
    ]);
    const queue = await queueOf(harness);
    expect(
      queue.map((row) => [row.id, row.verdict]),
      "the edit held for the withdrawn create was not refused, so it waits forever for a write the queue no longer holds",
    ).toEqual([[setup.edit.id, "refused"]]);
    expect(
      queue[0]?.reason,
      "the refusal does not name the withdrawn write it waited for",
    ).toBe("the create_item it waits for was withdrawn");
    const gone = await device.get(setup.local);
    expect(
      gone.ok,
      "the copy kept the item a withdrawn create minted, which exists nowhere",
    ).toBe(false);

    const released = await device.release({ id: setup.edit.id });
    expect(released.ok, JSON.stringify(released)).toBe(true);
    expect(
      released.ok && released.value,
      "a write refused for a withdrawn create was released, and it then waits for a write the queue no longer holds",
    ).toBe(0);
    expect((await device.drain()).ok).toBe(true);
    expect(
      server.requests.filter((request) => request.method === "PATCH"),
      "a write held for a withdrawn create was sent",
    ).toEqual([]);
  });

  it.each(["withdrawn", "accepted"] as const)(
    "settles a transitive edge dependency with its item create %s",
    async (outcome) => {
      harness = await hydratedHarness("class-withdraw-transitive", {
        items: held(),
      });
      const { device, server } = harness;
      const created = await device.create({
        type: "core.note",
        properties: { title: "local", body: "local" },
        version: 0,
      });
      expect(created.ok, JSON.stringify(created)).toBe(true);
      if (!created.ok) return;
      const local = created.value.item_id!;
      const linked = await device.createEdge({
        source: local,
        target: HELD.id,
        type: "references",
        properties: { note: "original" },
      });
      expect(linked.ok, JSON.stringify(linked)).toBe(true);
      if (!linked.ok) return;
      const edgeId = linked.value.edge_id!;
      const edited = queuedEdit(
        await device.updateEdge(edgeId, {
          version: 0,
          properties: { note: "edited" },
        }),
      );
      expect(edited.ok, JSON.stringify(edited)).toBe(true);
      if (!edited.ok) return;
      expect([
        created.value.depends_on,
        linked.value.depends_on,
        edited.value.depends_on,
      ]).toEqual([[], [created.value.id], [linked.value.id]]);
      let edgeVersion = 0;
      const edgeAnswer = (status: 200 | 201 = 200) =>
        writeAnswers.edge(
          {
            id: edgeId,
            from_id: local,
            to_id: HELD.id,
            version: edgeVersion,
            properties: { note: edgeVersion === 1 ? "original" : "edited" },
          },
          status,
        );
      scriptWrites(server, {
        // The server does not produce this refusal for an unkeyed create; the fixture isolates the withdraw classification.
        create: [
          outcome === "withdrawn"
            ? refusal(
                409,
                "ancestor_unavailable",
                "no snapshot of that version",
              )
            : answers.created(
                wireItem({
                  id: local,
                  properties: { title: "local", body: "local" },
                }),
              ),
        ],
        read: [
          outcome === "withdrawn"
            ? refusal(404, "item_not_found", "Item not found")
            : answers.updated(
                wireItem({
                  id: local,
                  properties: { title: "local", body: "local" },
                }),
              ),
        ],
        edges: [
          (request) => {
            edgeVersion++;
            return edgeAnswer(request.method === "POST" ? 201 : 200);
          },
        ],
      });
      server.copyAnswer("GET", /^\/edges\/[^/]+$/, () =>
        edgeVersion === 0
          ? refusal(404, "edge_not_found", "Edge not found")
          : edgeAnswer(),
      );
      const drained = await device.drain();
      expect(drained.ok, JSON.stringify(drained)).toBe(true);
      if (outcome === "accepted") {
        expect(
          drained.ok &&
            drained.value.verdicts.map((row) => [row.id, row.verdict]),
        ).toEqual([
          [created.value.id, "accepted"],
          [linked.value.id, "accepted"],
          [edited.value.id, "accepted"],
        ]);
        const sent = server.requests.filter(
          (request) =>
            request.pathname.startsWith("/edges") && request.method !== "GET",
        );
        expect(
          sent.map((request) => [request.method, request.pathname]),
        ).toEqual([
          ["POST", "/edges"],
          ["PATCH", `/edges/${edgeId}`],
        ]);
        expect(JSON.parse(sent[0]!.body)).toMatchObject({
          properties: { note: "original" },
        });
        expect(JSON.parse(sent[1]!.body)).toMatchObject({
          version: 1,
          properties: { note: "edited" },
        });
        const heldEdge = await device.edgesFrom(local);
        expect(
          heldEdge.ok &&
            heldEdge.value.map((edge) => [edge.id, edge.properties]),
        ).toEqual([[edgeId, { note: "edited" }]]);
        return;
      }
      expect(
        (await queueOf(harness)).map((row) => [
          row.id,
          row.verdict,
          row.reason,
        ]),
      ).toEqual([
        [created.value.id, "blocked", "ancestor_unavailable"],
        [linked.value.id, "blocked", "awaiting_dependency"],
        [edited.value.id, "blocked", "awaiting_dependency"],
      ]);
      expect((await device.get(local)).ok).toBe(true);
      const before = await device.edgesFrom(local);
      expect(
        before.ok && before.value.map((edge) => [edge.id, edge.properties]),
      ).toEqual([[edgeId, { note: "edited" }]]);
      const sentBefore = server.requests.filter(
        (request) => request.method === "POST" && request.pathname === "/items",
      );
      expect(sentBefore).toHaveLength(1);
      expect(JSON.parse(sentBefore[0]!.body).id).toBe(local);
      const withdrawn = await device.withdraw(created.value.id);
      expect(
        withdrawn.ok && withdrawn.value,
        JSON.stringify(withdrawn),
      ).toEqual([created.value.id]);
      const refused = await queueOf(harness);
      expect(
        refused.map((row) => [row.id, row.verdict, row.reason, row.depends_on]),
      ).toEqual([
        [
          linked.value.id,
          "refused",
          "the create_item it waits for was withdrawn",
          [created.value.id],
        ],
        [
          edited.value.id,
          "refused",
          "the create_item it waits for was withdrawn",
          [linked.value.id],
        ],
      ]);
      const gone = await device.get(local);
      expect(
        gone.ok ? "held" : [gone.refusal.code, gone.refusal.local],
      ).toEqual(["not_found", "not_held"]);
      const edges = await device.edgesFrom(local);
      expect(edges.ok && edges.value).toEqual([]);
      for (const row of [edited.value, linked.value]) {
        const released = await device.release({ id: row.id });
        expect(released.ok && released.value, JSON.stringify(released)).toBe(0);
      }
      const beforeDrain = server.requests.length;
      expect((await device.drain()).ok).toBe(true);
      expect(
        server.requests
          .slice(beforeDrain)
          .filter((request) => request.method !== "GET"),
      ).toEqual([]);
      expect(
        server.requests.filter(
          (request) =>
            request.pathname.startsWith("/edges") && request.method !== "GET",
        ),
      ).toEqual([]);
      expect(await queueOf(harness)).toEqual(refused);
    },
  );

  it("clears a named write refused unsent behind a withdrawn write, and keeps the one carrying content even when named", async () => {
    const setup = await createHeldFor("class-withdraw-forget-named");
    harness = setup.harness;
    const { device } = harness;
    const tagged = await device.addTag(setup.local, "mine");
    expect(tagged.ok, JSON.stringify(tagged)).toBe(true);
    if (!tagged.ok) return;
    expect((await device.withdraw(setup.create.id)).ok).toBe(true);
    const refusedRows = (await queueOf(harness)).map((row) => [
      row.id,
      row.verdict,
    ]);
    expect(
      refusedRows,
      "the withdraw did not refuse both writes held for the create",
    ).toEqual([
      [setup.edit.id, "refused"],
      [tagged.value.id, "refused"],
    ]);

    const none = await device.forget([]);
    expect(none.ok && none.value, JSON.stringify(none)).toBe(0);
    expect((await queueOf(harness)).map((row) => row.id)).toEqual([
      setup.edit.id,
      tagged.value.id,
    ]);
    const content = await device.forget([setup.edit.id]);
    expect(
      content.ok && content.value,
      "a named write that carried content was cleared",
    ).toBe(0);
    const cleared = await device.forget([tagged.value.id]);
    expect(
      cleared.ok && cleared.value,
      "a named write refused unsent behind a withdrawn write stayed",
    ).toBe(1);
    expect((await queueOf(harness)).map((row) => row.id)).toEqual([
      setup.edit.id,
    ]);
  });

  it("clears with the answered writes those only a withdrawn write was keeping, but for one carrying content", async () => {
    const setup = await createHeldFor("class-withdraw-forget-held");
    harness = setup.harness;
    const { device } = harness;
    // The witness: before the withdraw, clearing keeps both, the blocked
    // create a caller may still release and the edit waiting on it.
    const kept = await device.forget();
    expect(kept.ok && kept.value, JSON.stringify(kept)).toBe(0);
    expect(await queueOf(harness)).toHaveLength(2);
    const tagged = await device.addTag(setup.local, "mine");
    expect(tagged.ok, JSON.stringify(tagged)).toBe(true);

    expect((await device.withdraw(setup.create.id)).ok).toBe(true);
    // The edit held for the create carries what a person wrote, so it stays refused until discarded; the tag held for it goes with the clearing.
    const cleared = await device.forget();
    expect(cleared.ok, JSON.stringify(cleared)).toBe(true);
    expect(
      cleared.ok && cleared.value,
      "clearing took the edit refused for a withdrawn create, and the words it carried with it, or kept the tag that carried nothing",
    ).toBe(1);
    expect(
      (await queueOf(harness)).map((row) => [row.id, row.verdict]),
    ).toEqual([[setup.edit.id, "refused"]]);
    const discarded = await device.discard(setup.edit.id);
    expect(discarded.ok && discarded.value, JSON.stringify(discarded)).toBe(
      true,
    );
    expect(await queueOf(harness)).toEqual([]);

    const answered = await hydratedHarness("class-withdraw-forget-answered", {
      items: held(),
    });
    try {
      const created = await answered.device.create({
        type: "core.note",
        properties: { title: "parent", body: "parent" },
      });
      expect(created.ok).toBe(true);
      if (!created.ok) return;
      const id = created.value.item_id ?? "";
      const edit = await answered.device.update(id, {
        properties: { title: "child" },
        version: 0,
      });
      expect(edit.ok).toBe(true);
      if (!edit.ok) return;
      scriptWrites(answered.server, {
        create: [answers.created(wireItem({ id, version: 1 }))],
        update: [
          refusal(409, "ancestor_unavailable", "no snapshot of that version"),
        ],
        read: [
          answers.updated(
            wireItem({ id, version: 2, properties: { title: "theirs" } }),
          ),
        ],
      });
      expect((await answered.device.drain()).ok).toBe(true);
      expect(
        (await queueOf(answered)).map((row) => row.verdict),
        "the create was not answered with the edit of its item blocked behind it",
      ).toEqual(["accepted", "blocked"]);
      const before = await answered.device.forget();
      expect(
        before.ok && before.value,
        "clearing took the answered create a blocked edit depends on, so a release of that edit waits for a write that is gone",
      ).toBe(0);

      expect((await answered.device.withdraw(edit.value.id)).ok).toBe(true);
      const after = await answered.device.forget();
      expect(
        after.ok && after.value,
        "clearing kept the answered create after the only write keeping it was withdrawn",
      ).toBe(1);
      expect(await queueOf(answered)).toEqual([]);
    } finally {
      await answered.stop();
    }
  });
});
