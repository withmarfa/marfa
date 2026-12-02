import { randomUUID } from "node:crypto";
import { v7 as uuidv7 } from "uuid";
import { describe, it, expect, beforeAll, afterAll } from "vitest";
import { MarfaClient } from "../../client/api.js";
import type { TestContext } from "../../client/types.js";
import { controlRequest } from "../../utils/control-request.js";
import { idOf, send } from "../../utils/inbound-sender.js";
import { declareOversizeBody } from "../../utils/oversize.js";
import { connectorFor } from "../../utils/registered-connector.js";
import {
  cleanup,
  createSecondClient,
  createTestContext,
  getManagementClient,
} from "../../utils/setup.js";

/**
 * Where one request meets two refusals on the connector doors, which of the
 * two it is told. Each pair has its witnesses: the request with only the
 * first fault, and the request with only the second, so that the answer
 * names an order rather than a door that never reaches the later check.
 */

let ctx: TestContext;
let apiUrl: string;
let apiKey: string;
let owner: MarfaClient;
let stranger: MarfaClient;
let connectorId: string;

const STATE_CAP = 512 * 1024;
const RECORD_CAP = 16 * 1024;
const UNKNOWN = "01a0c000-0000-7000-8000-000000000000";

beforeAll(async () => {
  ({ ctx, apiUrl, apiKey } = await createTestContext(
    "compliance",
    "connector-check-order",
  ));
  const connector = await connectorFor(ctx, "owner", {
    register: { name: `${ctx.runId} order` },
  });
  owner = connector.client;
  connectorId = connector.id;
  stranger = await createSecondClient(ctx, "stranger");
});

afterAll(async () => {
  await cleanup(ctx);
});

interface Answer {
  status: number;
  code: string | undefined;
  details: Record<string, unknown> | undefined;
}

interface Call {
  method: "GET" | "POST" | "PUT" | "DELETE";
  /** The path under `/connectors/{id}`, query included. */
  path: string;
  body?: Record<string, unknown>;
}

async function answer(
  who: MarfaClient,
  id: string,
  call: Call,
): Promise<Answer> {
  const res = await who.rawRequest<unknown>(`/connectors/${id}${call.path}`, {
    method: call.method,
    body: call.body,
  });
  return {
    status: res.status,
    code: res.error?.error.code,
    details: res.error?.error.details,
  };
}

/** What one door takes: a request it refuses on its own terms, and one it
 *  would take from the connector's own key. */
interface Door {
  label: string;
  bad: Call;
  good: Call;
  /** What a key that is not the connector's is told by the good request. */
  stranger: { status: number; code: string };
}

const forbidden = { status: 403, code: "forbidden" };
const hidden = { status: 404, code: "connector_not_found" };

/** A registration of its own, so a hold taken here is nobody else's. */
async function freshConnector(
  label: string,
): Promise<{ client: MarfaClient; id: string }> {
  const connector = await connectorFor(ctx, label, {
    register: { name: `${ctx.runId} ${label}` },
  });
  return { client: connector.client, id: connector.id };
}

const bodyDoors: Door[] = [
  {
    label: "POST runs",
    bad: {
      method: "POST",
      path: "/runs",
      body: {
        outcome: "skipped",
        started_at: "2026-10-05T18:00:00Z",
        finished_at: "2026-10-05T18:00:01Z",
      },
    },
    good: {
      method: "POST",
      path: "/runs",
      body: {
        outcome: "succeeded",
        started_at: "2026-10-05T18:00:00Z",
        finished_at: "2026-10-05T18:00:01Z",
      },
    },
    stranger: forbidden,
  },
  {
    label: "POST hold",
    bad: { method: "POST", path: "/hold", body: { process: "" } },
    good: { method: "POST", path: "/hold", body: { process: "p" } },
    stranger: forbidden,
  },
  {
    label: "DELETE hold",
    bad: { method: "DELETE", path: "/hold" },
    good: { method: "DELETE", path: "/hold?process=p" },
    stranger: forbidden,
  },
  {
    label: "PUT state",
    bad: { method: "PUT", path: "/state", body: { process: "p", state: [] } },
    good: { method: "PUT", path: "/state", body: { process: "p", state: {} } },
    stranger: forbidden,
  },
  {
    label: "POST agreements",
    bad: {
      method: "POST",
      path: "/agreements",
      body: {
        process: "p",
        set: [{ item_id: UNKNOWN, waiting: "yes", record: {} }],
      },
    },
    good: {
      method: "POST",
      path: "/agreements",
      body: { process: "p", clear: [UNKNOWN] },
    },
    stranger: forbidden,
  },
  {
    label: "POST agreements/lookup",
    bad: { method: "POST", path: "/agreements/lookup", body: { item_ids: [] } },
    good: {
      method: "POST",
      path: "/agreements/lookup",
      body: { item_ids: [UNKNOWN] },
    },
    stranger: forbidden,
  },
  {
    label: "POST endpoints",
    bad: { method: "POST", path: "/endpoints", body: { label: "" } },
    good: { method: "POST", path: "/endpoints", body: {} },
    stranger: forbidden,
  },
  {
    label: "POST deliveries/handled",
    bad: {
      method: "POST",
      path: "/deliveries/handled",
      body: { ids: [UNKNOWN], outcome: "done" },
    },
    good: {
      method: "POST",
      path: "/deliveries/handled",
      body: { ids: [UNKNOWN], outcome: "processed" },
    },
    stranger: forbidden,
  },
  {
    label: "GET runs",
    bad: { method: "GET", path: "/runs?limit=0" },
    good: { method: "GET", path: "/runs" },
    stranger: hidden,
  },
  {
    label: "GET agreements",
    bad: { method: "GET", path: "/agreements?limit=0" },
    good: { method: "GET", path: "/agreements" },
    stranger: forbidden,
  },
  {
    label: "GET deliveries",
    bad: { method: "GET", path: "/deliveries?limit=0" },
    good: { method: "GET", path: "/deliveries" },
    stranger: forbidden,
  },
];

describe("a body or query the door refuses, against the registration and the key", () => {
  it("answers a request the door refuses 400 before the registration's 404 and the key's 403", async () => {
    for (const door of bodyDoors) {
      const own = await answer(owner, connectorId, door.bad);
      expect(own.status, `${door.label}: own key`).toBe(400);
      expect(own.code).toMatch(/^(validation_error|missing_required_field)$/);

      const notTheirs = await answer(stranger, connectorId, door.bad);
      expect(notTheirs.status, `${door.label}: another key`).toBe(400);
      expect(notTheirs.code, door.label).toBe(own.code);

      const noSuchRegistration = await answer(stranger, UNKNOWN, door.bad);
      expect(noSuchRegistration.status, `${door.label}: unknown id`).toBe(400);
      expect(noSuchRegistration.code, door.label).toBe(own.code);

      // The witnesses: with nothing wrong in the request, the same two
      // callers meet the refusals the bad request did not reach.
      const witnessKey = await answer(stranger, connectorId, door.good);
      expect(witnessKey.status, `${door.label}: another key, good`).toBe(
        door.stranger.status,
      );
      expect(witnessKey.code, door.label).toBe(door.stranger.code);
      const witnessId = await answer(stranger, UNKNOWN, door.good);
      expect(witnessId.status, `${door.label}: unknown id, good`).toBe(404);
      expect(witnessId.code, door.label).toBe("connector_not_found");
    }
  });
});

describe("a registration that is not there, against the key", () => {
  const retireDoor: Call = {
    method: "DELETE",
    path: `/endpoints/${UNKNOWN}`,
  };
  const noBody: { label: string; call: Call }[] = [
    { label: "GET state", call: { method: "GET", path: "/state" } },
    { label: "DELETE state", call: { method: "DELETE", path: "/state" } },
    { label: "GET endpoints", call: { method: "GET", path: "/endpoints" } },
    { label: "DELETE endpoints/{endpoint_id}", call: retireDoor },
    {
      label: "GET deliveries/{delivery_id}/body",
      call: { method: "GET", path: `/deliveries/${UNKNOWN}/body` },
    },
    { label: "DELETE connector", call: { method: "DELETE", path: "" } },
  ];

  it("answers a registration that is not there 404 before the key's 403, on every door the key reaches", async () => {
    const calls = [
      ...bodyDoors
        .filter((door) => door.stranger.status === 403)
        .map((door) => ({ label: door.label, call: door.good })),
      ...noBody,
    ];
    for (const { label, call } of calls) {
      const missing = await answer(stranger, UNKNOWN, call);
      expect(missing.status, `${label}: unknown id`).toBe(404);
      expect(missing.code, label).toBe("connector_not_found");
      // The witness: the same request to a registration that is there is
      // refused for the key.
      const refused = await answer(stranger, connectorId, call);
      expect(refused.status, `${label}: known id`).toBe(403);
      expect(refused.code, label).toBe("forbidden");
    }
    // The refused removal left the registration standing.
    expect((await owner.getConnector(connectorId)).status).toBe(200);
  });
});

describe("a heartbeat and a run report, against a key that is not the connector's own", () => {
  it("answers 403 forbidden to another key and to the operator, and 404 connector_not_found to an ID nothing holds", async () => {
    const runs = bodyDoors.find((door) => door.label === "POST runs")!;
    const own = await freshConnector("own-key doors");
    const doors: { label: string; call: Call }[] = [
      { label: "POST heartbeat", call: { method: "POST", path: "/heartbeat" } },
      { label: runs.label, call: runs.good },
    ];
    for (const { label, call } of doors) {
      for (const [who, name] of [
        [stranger, "another key"],
        [getManagementClient(), "operator"],
      ] as const) {
        const told = await answer(who, own.id, call);
        expect(told.status, `${label}: ${name}`).toBe(403);
        expect(told.code, `${label}: ${name}`).toBe("forbidden");
        const absent = await answer(who, UNKNOWN, call);
        expect(absent.status, `${label}: ${name} at an unknown ID`).toBe(404);
        expect(absent.code, `${label}: ${name} at an unknown ID`).toBe(
          "connector_not_found",
        );
      }
      // The witness: the connector's own key is taken at the same door.
      const taken = await answer(own.client, own.id, call);
      expect([200, 201], label).toContain(taken.status);
    }
  });
});

describe("a field the door does not declare, against the key and the fence", () => {
  const strays: {
    label: string;
    call: Call;
    fence: Call;
    /** What the management key is told: it reaches the operations that admit
     *  it, and is refused the rest. */
    operator?: number;
  }[] = [
    {
      label: "POST hold",
      call: {
        method: "POST",
        path: "/hold",
        body: { process: "p", window_ms: 1 },
      },
      fence: { method: "POST", path: "/hold", body: { process: "p" } },
    },
    {
      label: "PUT state",
      call: {
        method: "PUT",
        path: "/state",
        body: { process: "p", state: {}, merge: true },
      },
      fence: {
        method: "PUT",
        path: "/state",
        body: { process: "p", state: {} },
      },
    },
    {
      label: "POST agreements",
      call: {
        method: "POST",
        path: "/agreements",
        body: { process: "p", sets: [] },
      },
      fence: {
        method: "POST",
        path: "/agreements",
        body: { process: "p", clear: [UNKNOWN] },
      },
    },
    {
      label: "POST agreements/lookup",
      call: {
        method: "POST",
        path: "/agreements/lookup",
        body: { item_ids: [UNKNOWN], waiting: true },
      },
      fence: {
        method: "POST",
        path: "/agreements/lookup",
        body: { item_ids: [UNKNOWN] },
      },
    },
    {
      label: "POST runs",
      call: {
        method: "POST",
        path: "/runs",
        body: {
          outcome: "succeeded",
          started_at: "2026-10-05T18:00:00Z",
          finished_at: "2026-10-05T18:00:01Z",
          retries: 2,
        },
      },
      fence: {
        method: "POST",
        path: "/runs",
        body: {
          outcome: "succeeded",
          started_at: "2026-10-05T18:00:00Z",
          finished_at: "2026-10-05T18:00:01Z",
        },
      },
    },
    {
      label: "POST endpoints",
      call: {
        method: "POST",
        path: "/endpoints",
        body: { label: "stray", secret: "s" },
      },
      fence: { method: "POST", path: "/endpoints", body: { label: "stray" } },
      operator: 400,
    },
    {
      label: "POST deliveries/handled",
      call: {
        method: "POST",
        path: "/deliveries/handled",
        body: { ids: [UNKNOWN], outcome: "processed", note: "n" },
      },
      fence: {
        method: "POST",
        path: "/deliveries/handled",
        body: { ids: [UNKNOWN], outcome: "processed" },
      },
    },
  ];

  it("answers the key's 403 and the registration's 404 before a field the door does not declare", async () => {
    for (const { label, call, fence, operator: reached } of strays) {
      // The witness: the connector's own key is told of the field.
      const own = await answer(owner, connectorId, call);
      expect(own.status, `${label}: own key`).toBe(400);
      expect(own.code).toBe("validation_error");
      expect(own.details?.["unknown_body_fields"], label).toBeDefined();

      const told = forbidden;
      const refused = await answer(stranger, connectorId, call);
      expect(refused.status, `${label}: another key`).toBe(told.status);
      expect(refused.code, label).toBe(told.code);
      const operator = await answer(getManagementClient(), connectorId, call);
      expect(operator.status, `${label}: operator`).toBe(
        reached ?? told.status,
      );
      expect(operator.code, `${label}: operator`).toBe(
        reached === undefined ? told.code : "validation_error",
      );
      const missing = await answer(stranger, UNKNOWN, call);
      expect(missing.status, `${label}: unknown id`).toBe(404);
      expect(missing.code, label).toBe("connector_not_found");

      // And the request without the field is a good one at the door.
      const clean = await answer(stranger, connectorId, fence);
      expect(clean.status, `${label}: another key, no field`).toBe(told.status);
    }
  });

  it("answers a field the door does not declare 400 before the fence's 409", async () => {
    const { client: own, id } = await freshConnector("fence");
    const holder = randomUUID();
    expect((await own.takeConnectorHold(id, holder)).status).toBe(200);
    for (const { label, call, fence } of strays) {
      if (label !== "PUT state" && label !== "POST agreements") continue;
      const other = {
        ...call,
        body: { ...call.body, process: "another-process" },
      };
      const unfenced = await answer(own, id, other);
      expect(unfenced.status, `${label}: another process`).toBe(400);
      expect(unfenced.code, label).toBe("validation_error");
      expect(unfenced.details?.["unknown_body_fields"], label).toBeDefined();
      // The witness: without the field the same process is told it does not
      // hold the connector.
      const clean = await answer(own, id, {
        ...fence,
        body: { ...fence.body, process: "another-process" },
      });
      expect(clean.status, `${label}: another process, no field`).toBe(409);
      expect(clean.code, label).toBe("connector_held");
    }
  });

  it("answers a state or a batch the door refuses 400 before the fence's 409", async () => {
    const { client: own, id } = await freshConnector("fence-bodies");
    const holder = randomUUID();
    const other = "another-process";
    expect((await own.takeConnectorHold(id, holder)).status).toBe(200);
    const row = uuidv7();
    const refused: { label: string; call: Call; fence: Call }[] = [
      {
        label: "a state over its cap",
        call: {
          method: "PUT",
          path: "/state",
          body: { state: { s: "x".repeat(STATE_CAP) } },
        },
        fence: { method: "PUT", path: "/state", body: { state: {} } },
      },
      {
        label: "an item named twice",
        call: {
          method: "POST",
          path: "/agreements",
          body: {
            set: [
              { item_id: row, waiting: true, record: {} },
              { item_id: row, waiting: false, record: {} },
            ],
          },
        },
        fence: {
          method: "POST",
          path: "/agreements",
          body: { clear: [row] },
        },
      },
      {
        label: "a record over its cap",
        call: {
          method: "POST",
          path: "/agreements",
          body: {
            set: [
              {
                item_id: row,
                waiting: true,
                record: { r: "x".repeat(RECORD_CAP) },
              },
            ],
          },
        },
        fence: {
          method: "POST",
          path: "/agreements",
          body: { clear: [row] },
        },
      },
    ];
    for (const { label, call, fence } of refused) {
      const named = (c: Call, process: string): Call => ({
        ...c,
        body: { process, ...c.body },
      });
      // The witness that the request is refused on its own terms: the
      // holder is told so.
      const holding = await answer(own, id, named(call, holder));
      expect(holding.status, `${label}: the holder`).toBe(400);
      expect(holding.code, label).toBe("validation_error");

      const notHolding = await answer(own, id, named(call, other));
      expect(notHolding.status, `${label}: another process`).toBe(400);
      expect(notHolding.code, label).toBe("validation_error");

      // The witness for the fence: a request that is fine is refused by it.
      const clean = await answer(own, id, named(fence, other));
      expect(clean.status, `${label}: another process, a fine request`).toBe(
        409,
      );
      expect(clean.code, label).toBe("connector_held");
    }
    expect((await own.getConnectorState(id)).data.updated_at).toBeNull();
  });
});

describe("a body the door refuses once the key is the connector's own, against another key", () => {
  it("answers another key's 403 before the checks its body meets once the key is the connector's own", async () => {
    const row = uuidv7();
    const times = {
      outcome: "succeeded",
      started_at: "2026-10-05T18:00:00Z",
      finished_at: "2026-10-05T18:00:01Z",
    };
    const refused: { label: string; call: Call }[] = [
      {
        label: "a run that finishes before it starts",
        call: {
          method: "POST",
          path: "/runs",
          body: { ...times, finished_at: "2026-10-05T17:59:59Z" },
        },
      },
      {
        label: "a run time outside years 0000 to 9999",
        call: {
          method: "POST",
          path: "/runs",
          body: {
            ...times,
            started_at: "0000-01-01T00:00:00+00:01",
            finished_at: "0000-01-01T00:00:00Z",
          },
        },
      },
      {
        label: "a state over its cap",
        call: {
          method: "PUT",
          path: "/state",
          body: { process: "p", state: { s: "x".repeat(STATE_CAP) } },
        },
      },
      {
        label: "a record over its cap",
        call: {
          method: "POST",
          path: "/agreements",
          body: {
            process: "p",
            set: [
              {
                item_id: row,
                waiting: true,
                record: { r: "x".repeat(RECORD_CAP) },
              },
            ],
          },
        },
      },
      {
        label: "a batch naming an item twice",
        call: {
          method: "POST",
          path: "/agreements",
          body: {
            process: "p",
            set: [
              { item_id: row, waiting: true, record: {} },
              { item_id: row, waiting: false, record: {} },
            ],
          },
        },
      },
      {
        label: "a body with an undeclared field",
        call: {
          method: "POST",
          path: "/runs",
          body: { ...times, retries: 2 },
        },
      },
    ];
    for (const { label, call } of refused) {
      // The witness: the connector's own key is told what is wrong.
      const own = await answer(owner, connectorId, call);
      expect(own.status, `${label}: own key`).toBe(400);
      expect(own.code, label).toBe("validation_error");

      for (const [who, name] of [
        [stranger, "another key"],
        [getManagementClient(), "operator"],
      ] as const) {
        const told = await answer(who, connectorId, call);
        const meant = forbidden;
        expect(told.status, `${label}: ${name}`).toBe(meant.status);
        expect(told.code, `${label}: ${name}`).toBe(meant.code);
      }
    }
    expect((await owner.listConnectorRuns(connectorId)).data.data).toEqual([]);
    expect(
      (await owner.getConnectorState(connectorId)).data.updated_at,
    ).toBeNull();
  });
});

describe("a body the door refuses, against a limit and a delivery that is not there", () => {
  it("answers a body the door refuses 400 before the limit of ten live endpoints' 409", async () => {
    const { client: own, id } = await freshConnector("endpoint-limit-body");
    for (let i = 0; i < 10; i++) {
      expect((await own.createInboundEndpoint(id)).status).toBe(201);
    }
    // The witness that the limit is reached: a good body is refused for it.
    const eleventh = await own.createInboundEndpoint(id);
    expect(eleventh.status).toBe(409);
    expect(eleventh.error?.error.code).toBe("conflict");

    const refused: [string, Record<string, unknown>][] = [
      ["an empty label", { label: "" }],
      ["a label over 200 characters", { label: "l".repeat(201) }],
      ["a header that is no header name", { duplicate_header: "not a header" }],
      ["a field the door does not declare", { secret: "s" }],
    ];
    for (const [what, body] of refused) {
      const told = await answer(own, id, {
        method: "POST",
        path: "/endpoints",
        body,
      });
      expect(told.status, what).toBe(400);
      expect(told.code, what).toBe("validation_error");
    }
    expect((await own.listInboundEndpoints(id)).data.data).toHaveLength(10);
  });

  it("answers a handled mark the door refuses 400 before a delivery the registration does not hold's 404", async () => {
    const { client: own, id } = await freshConnector("handled-body");
    const { client: another, id: anotherId } =
      await freshConnector("handled-other");
    const made = await another.createInboundEndpoint(anotherId);
    expect(made.status).toBe(201);
    const theirs = idOf(await send(apiUrl, made.data.path, "theirs"));
    const mark = (body: Record<string, unknown>) =>
      answer(own, id, {
        method: "POST",
        path: "/deliveries/handled",
        body,
      });

    // The witnesses: a good mark naming an id nothing holds, and one naming
    // another registration's delivery, are told there is no such delivery.
    for (const named of [UNKNOWN, theirs]) {
      const absent = await mark({ ids: [named], outcome: "processed" });
      expect(absent.status, named).toBe(404);
      expect(absent.code, named).toBe("delivery_not_found");
    }

    for (const named of [UNKNOWN, theirs]) {
      const badOutcome = await mark({ ids: [named], outcome: "done" });
      expect(badOutcome.status, `a bad outcome, ${named}`).toBe(400);
      expect(badOutcome.code, `a bad outcome, ${named}`).toBe(
        "validation_error",
      );
      const stray = await mark({
        ids: [named],
        outcome: "processed",
        note: "n",
      });
      expect(stray.status, `a stray field, ${named}`).toBe(400);
      expect(stray.code, `a stray field, ${named}`).toBe("validation_error");
      expect(stray.details?.["unknown_body_fields"]).toBeDefined();
    }
    const unmarked = await another.listInboundDeliveries(anotherId);
    expect(unmarked.data.data.map((row) => row.handled_at)).toEqual([null]);
  });
});

describe("a credential that is missing, against what the body would be refused for", () => {
  const bare = async (
    method: string,
    path: string,
    text: string,
  ): Promise<Answer> => {
    const res = await fetch(`${apiUrl}${path}`, {
      method,
      headers: { "Content-Type": "application/json" },
      body: text,
    });
    const body = (await res.json()) as {
      error?: { code?: string; details?: Record<string, unknown> };
    };
    return {
      status: res.status,
      code: body.error?.code,
      details: body.error?.details,
    };
  };

  it("answers a missing credential 401 before a body the door would refuse", async () => {
    const doors: {
      label: string;
      method: string;
      path: string;
      bad: string;
    }[] = [
      {
        label: "POST /connectors",
        method: "POST",
        path: "/connectors",
        bad: JSON.stringify({ name: "" }),
      },
      {
        label: "POST runs",
        method: "POST",
        path: `/connectors/${UNKNOWN}/runs`,
        bad: JSON.stringify({ outcome: "skipped" }),
      },
      {
        label: "POST hold",
        method: "POST",
        path: `/connectors/${connectorId}/hold`,
        bad: JSON.stringify({ process: "" }),
      },
      {
        label: "PUT state",
        method: "PUT",
        path: `/connectors/${connectorId}/state`,
        bad: JSON.stringify({ process: "p", state: [] }),
      },
      {
        label: "POST agreements",
        method: "POST",
        path: `/connectors/${connectorId}/agreements`,
        bad: JSON.stringify({ process: "p", set: "none" }),
      },
      {
        label: "POST endpoints",
        method: "POST",
        path: `/connectors/${connectorId}/endpoints`,
        bad: JSON.stringify({ label: "" }),
      },
      {
        label: "POST deliveries/handled",
        method: "POST",
        path: `/connectors/${connectorId}/deliveries/handled`,
        bad: JSON.stringify({ ids: [], outcome: "done" }),
      },
    ];
    for (const { label, method, path, bad } of doors) {
      const unauthenticated = await bare(method, path, bad);
      expect(unauthenticated.status, label).toBe(401);
      expect(unauthenticated.code, label).toBe("unauthorized");
      // The witness: with a credential, the same body is the refusal.
      const res = await owner.rawRequest<unknown>(path, {
        method,
        body: JSON.parse(bad) as Record<string, unknown>,
      });
      expect(res.status, `${label}: with a credential`).toBe(400);
    }
  });

  it("answers a declared body over the cap 413 before a missing credential's 401, and a missing credential 401 before a body nested too deep", async () => {
    const REQUEST_CAP = 1024 * 1024;
    const BULK_CAP = 16 * 1024 * 1024;
    const doors: {
      label: string;
      method: "POST" | "PUT";
      path: string;
      body: Record<string, unknown>;
      /** The cap the operation holds a body to. */
      cap: number;
    }[] = [
      {
        label: "POST /connectors",
        method: "POST",
        path: "/connectors",
        body: { name: "capped" },
        cap: REQUEST_CAP,
      },
      {
        label: "POST runs",
        method: "POST",
        path: `/connectors/${UNKNOWN}/runs`,
        body: {
          outcome: "succeeded",
          started_at: "2026-10-05T18:00:00Z",
          finished_at: "2026-10-05T18:00:01Z",
        },
        cap: REQUEST_CAP,
      },
      {
        label: "POST hold",
        method: "POST",
        path: `/connectors/${connectorId}/hold`,
        body: { process: "p" },
        cap: REQUEST_CAP,
      },
      {
        label: "PUT state",
        method: "PUT",
        path: `/connectors/${connectorId}/state`,
        body: { process: "p", state: {} },
        cap: 2 * 512 * 1024 + 100 * 6 + 35,
      },
      {
        label: "POST agreements",
        method: "POST",
        path: `/connectors/${connectorId}/agreements`,
        body: { process: "p", clear: [UNKNOWN] },
        cap: BULK_CAP,
      },
      {
        label: "POST agreements/lookup",
        method: "POST",
        path: `/connectors/${connectorId}/agreements/lookup`,
        body: { item_ids: [UNKNOWN] },
        cap: REQUEST_CAP,
      },
      {
        label: "POST endpoints",
        method: "POST",
        path: `/connectors/${connectorId}/endpoints`,
        body: {},
        cap: REQUEST_CAP,
      },
      {
        label: "POST deliveries/handled",
        method: "POST",
        path: `/connectors/${connectorId}/deliveries/handled`,
        body: { ids: [UNKNOWN], outcome: "processed" },
        cap: REQUEST_CAP,
      },
    ];
    const nested = JSON.parse(`${"[".repeat(70)}${"]".repeat(70)}`) as unknown;

    for (const door of doors) {
      const { label, method, path } = door;
      // A field of its own, which a door ignores, so that what refuses the
      // deep body is its depth.
      const deep = { ...door.body, _nest: nested };
      const overCap = (headers: Record<string, string>) =>
        declareOversizeBody(`${apiUrl}${path}`, {
          method,
          headers: { "content-type": "application/json", ...headers },
          bytes: door.cap + 1,
        });

      // The witnesses: each body is refused for what it is when a credential
      // comes with it, and the plain body alone is a missing credential's.
      expect(
        (await bare(method, path, JSON.stringify(door.body))).status,
        `${label}: a plain body, no credential`,
      ).toBe(401);
      const withKey = await stranger.rawRequest<unknown>(path, {
        method,
        body: deep,
      });
      expect(withKey.status, `${label}: deep, with a credential`).toBe(400);
      expect(withKey.error?.error.code, label).toBe("validation_error");
      const sizedWith = await overCap({ Authorization: `Bearer ${apiKey}` });
      expect(
        sizedWith.status,
        `${label}: over the cap, with a credential`,
      ).toBe(413);

      const tooDeep = await bare(method, path, JSON.stringify(deep));
      expect(tooDeep.status, `${label}: deep`).toBe(401);
      expect(tooDeep.code, label).toBe("unauthorized");
      const sized = await overCap({});
      expect(sized.status, `${label}: over the cap`).toBe(413);
      expect(
        (JSON.parse(sized.body) as { error: { code: string } }).error.code,
        label,
      ).toBe("request_too_large");
    }
  });

  it("answers local authority 403 before a registration body it would be refused for", async () => {
    const minted = (
      await connectorFor(ctx, "order-witness", { register: false })
    ).client;
    for (const body of [{ name: "" }, {}, { name: "n".repeat(201) }]) {
      const refused = await controlRequest(
        process.env.MARFA_CONTROL_SOCKET!,
        "/connectors",
        { method: "POST", body },
      );
      expect(refused.status, JSON.stringify(body).slice(0, 30)).toBe(403);
      expect(refused.body).toMatchObject({ error: { code: "forbidden" } });
      // The witness: the key a host minted, sending the body, is refused for it.
      const invalid = await minted.rawRequest<unknown>("/connectors", {
        method: "POST",
        body,
      });
      expect(invalid.status, JSON.stringify(body).slice(0, 30)).toBe(400);
    }
  });
  it("answers a registration body it would refuse 400 before the 403 of a key no connector host minted", async () => {
    const minted = (await connectorFor(ctx, "order-body", { register: false }))
      .client;
    for (const body of [{ name: "" }, {}, { name: "n".repeat(201) }]) {
      const label = JSON.stringify(body).slice(0, 30);
      const plain = await stranger.rawRequest<unknown>("/connectors", {
        method: "POST",
        body,
      });
      expect(plain.status, label).toBe(400);
      // The witness: the key a host minted is refused for the same body.
      const witness = await minted.rawRequest<unknown>("/connectors", {
        method: "POST",
        body,
      });
      expect(witness.status, `${label}: minted`).toBe(400);
    }
    // The witness for the order: a body the door takes meets the key's refusal.
    const taken = await stranger.rawRequest<{ error: { code: string } }>(
      "/connectors",
      { method: "POST", body: { name: `${ctx.runId} order` } },
    );
    expect(taken.status).toBe(403);
    expect(taken.error?.error.code).toBe("plugin_install_required");
  });
});
