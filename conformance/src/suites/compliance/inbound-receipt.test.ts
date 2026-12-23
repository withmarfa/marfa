import { createHmac, randomUUID } from "node:crypto";
import { rmSync } from "node:fs";
import { dirname, join } from "node:path";
import { DatabaseSync } from "node:sqlite";
import { afterAll, beforeAll, describe, expect, it } from "vitest";
import { MarfaClient } from "../../client/api.js";
import type { InboundDeliveryRow } from "../../client/types.js";
import { local, paths } from "../../utils/connector-plugin.js";
import {
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  type FreshServer,
} from "../../utils/fresh-server.js";
import { codeOf, send, type RawAnswer } from "../../utils/inbound-sender.js";
import { attentionOf } from "../../utils/backups.js";
import {
  DAY_MS,
  jobs,
  operatorOf,
  QUIET_SCHEDULE,
  quiet,
  runJob,
  movedClock,
} from "../../utils/moved-clock.js";
import { pollUntil } from "../../utils/wait.js";
import {
  connectorOn,
  type RegisteredConnector,
} from "../../utils/registered-connector.js";

const SECRET = "top-secret-value";

function sign(
  body: string,
  secret = SECRET,
  algorithm = "sha256",
  encoding: "hex" | "base64" = "hex",
  prefix = "sha256=",
): string {
  return prefix + createHmac(algorithm, secret).update(body).digest(encoding);
}

function expectDeclined(answer: RawAnswer): void {
  expect(answer.status, answer.body).toBe(202);
  expect(JSON.parse(answer.body)).toEqual({});
}

function expectStored(answer: RawAnswer): string {
  expect(answer.status, answer.body).toBe(202);
  const id = (JSON.parse(answer.body) as { id?: string }).id;
  expect(id).toEqual(expect.any(String));
  return id as string;
}

function expectInvalid(answer: RawAnswer): void {
  expect(answer.status, answer.body).toBe(400);
  expect(codeOf(answer)).toBe("signature_invalid");
}

async function rows(
  client: MarfaClient,
  id: string,
): Promise<InboundDeliveryRow[]> {
  const listed = await client.listInboundDeliveries(id, { state: "any" });
  expect(listed.status, JSON.stringify(listed.error)).toBe(200);
  return listed.data.data;
}

async function setEnabled(
  owner: MarfaClient,
  plugin: string,
  enabled: Record<string, boolean>,
  targets: Record<string, string>,
): Promise<void> {
  const read = await owner.getConnectorMapping(plugin);
  expect(read.status, JSON.stringify(read.error)).toBe(200);
  const kinds: Record<string, unknown> = {};
  for (const [name, on] of Object.entries(enabled)) {
    kinds[name] = { enabled: on, target_type: targets[name] };
  }
  const saved = await owner.saveConnectorMapping(plugin, {
    version: read.data.version,
    kinds,
  });
  expect(saved.status, JSON.stringify(saved.error)).toBe(200);
}

function bundle(
  name: string,
  source: string,
  type: string,
  inbound: Record<string, unknown> | null,
): Record<string, unknown> {
  return {
    format: 1,
    name,
    title: "Entries",
    description: "Entries for the inbound fixture.",
    mark: "lucide:rss",
    maker: "Marfa",
    marfa: "0.0.1",
    version: "1.0.0",
    types: [
      {
        id: type,
        description: "An entry a service holds.",
        fields: { note: { type: "string" } },
      },
    ],
    edge_types: [],
    connector: {
      source,
      source_name: "Example service",
      kinds: [{ name: "issue", type, direction: "in" }],
      settings: [
        {
          name: "signing_secret",
          label: "Secret",
          kind: "text",
          secret: true,
          required: false,
        },
        {
          name: "plain",
          label: "Plain",
          kind: "text",
          secret: false,
          required: false,
        },
      ],
      runs: { on: "host" },
      ...(inbound === null ? {} : { inbound }),
    },
  };
}

function declared(
  events: Record<string, string[]>,
  unread?: string[],
): Record<string, unknown> {
  return {
    event_header: "X-Event",
    events,
    when_any_kind: ["ping"],
    ...(unread === undefined ? {} : { unread }),
    signature: {
      header: "X-Signature",
      algorithm: "sha256",
      encoding: "hex",
      prefix: "sha256=",
      secret: "signing_secret",
    },
  };
}

describe("deliveries a plugin's inbound declaration keeps", () => {
  let server: FreshServer;
  let owner: MarfaClient;
  let connector: RegisteredConnector;
  let path: string;
  let issue: string;
  let note: string;
  const targets: Record<string, string> = {};

  beforeAll(async () => {
    server = await bootFreshServer("inbound-receipt", {
      MARFA_RATE_LIMIT_ENABLED: "false",
    });
    owner = local(server);
    const part = randomUUID().replaceAll("-", "").slice(0, 8);
    issue = `in${part}.issue`;
    note = `in${part}.note`;
    targets.issue = issue;
    targets.note = note;
    connector = await connectorOn(server, "filter", {
      source: `in-${part}`,
      types: [
        {
          id: issue,
          description: "An issue.",
          fields: { note: { type: "string" } },
        },
        {
          id: note,
          description: "A note.",
          fields: { note: { type: "string" } },
        },
      ],
      connector: {
        settings: [
          {
            name: "signing_secret",
            label: "Secret",
            kind: "text",
            secret: true,
            required: false,
          },
        ],
        kinds: [
          { name: "issue", type: issue, direction: "in" },
          { name: "note", type: note, direction: "in" },
        ],
        inbound: declared({ issue: ["issues"], note: ["notes"] }),
      },
    });
    const set = await owner.setConnectorSettings(connector.plugin, {
      signing_secret: SECRET,
    });
    expect(set.status, JSON.stringify(set.error)).toBe(200);
    const made = await connector.client.createInboundEndpoint(connector.id);
    expect(made.status, JSON.stringify(made.error)).toBe(201);
    path = made.data.path;
  }, FRESH_SERVER_TIMEOUT_MS);

  afterAll(async () => {
    await server?.stop();
  }, FRESH_SERVER_TIMEOUT_MS);

  function post(
    body: string,
    event: string | null,
    signature: string | null,
    extra: string[] = [],
  ): Promise<RawAnswer> {
    return send(server.apiUrl, path, body, [
      ...extra,
      ...(event === null ? [] : ["X-Event", event]),
      ...(signature === null ? [] : ["X-Signature", signature]),
    ]);
  }

  it("declines a verified delivery whose event only a kind that is off reads, and leaves the backlog and the retained count unchanged", async () => {
    await setEnabled(
      owner,
      connector.plugin,
      { issue: false, note: true },
      targets,
    );
    // The witness: a kind that is on stores, so the list afterwards is that delivery and nothing this decline added.
    const already = (await rows(connector.client, connector.id)).map(
      (row) => row.id,
    );
    const kept = expectStored(await post("kept", "notes", sign("kept")));
    const before = (await rows(connector.client, connector.id)).map(
      (row) => row.id,
    );
    expect(before).toEqual([...already, kept]);
    expectDeclined(await post("dropped", "issues", sign("dropped")));
    expect(
      (await rows(connector.client, connector.id)).map((row) => row.id),
    ).toEqual(before);
  });

  it("stores a verified delivery whose event a kind that is on reads", async () => {
    await setEnabled(
      owner,
      connector.plugin,
      { issue: true, note: false },
      targets,
    );
    const body = "on";
    const digest = createHmac("sha256", SECRET).update(body).digest("hex");
    const id = expectStored(
      await post(body, "issues", `sha256=${digest.toUpperCase()}`),
    );
    expect(
      (await rows(connector.client, connector.id)).map((row) => row.id),
    ).toContain(id);
  });

  it("stores a verified delivery whose event the declaration does not name while the kind that would read it is on", async () => {
    await setEnabled(owner, connector.plugin, { issue: true }, targets);
    const body = "missing-line";
    const id = expectStored(await post(body, "issues-unlisted", sign(body)));
    expect(
      (await rows(connector.client, connector.id)).some((row) => row.id === id),
    ).toBe(true);
  });

  it("stores a verified delivery that carries no event header", async () => {
    const body = "no-header";
    const id = expectStored(await post(body, null, sign(body)));
    expect(
      (await rows(connector.client, connector.id)).some((row) => row.id === id),
    ).toBe(true);
  });

  it("stores a verified delivery whose event header value is not a declared event", async () => {
    const body = "other-value";
    const id = expectStored(await post(body, "nope", sign(body)));
    expect(
      (await rows(connector.client, connector.id)).some((row) => row.id === id),
    ).toBe(true);
  });

  it("stores a verified delivery that carries the same off-kind event twice", async () => {
    await setEnabled(
      owner,
      connector.plugin,
      { issue: false, note: true },
      targets,
    );
    const before = (await rows(connector.client, connector.id)).map(
      (row) => row.id,
    );
    const body = "twice-off";
    const id = expectStored(
      await send(server.apiUrl, path, body, [
        "X-Event",
        "issues",
        "X-Event",
        "issues",
        "X-Signature",
        sign(body),
      ]),
    );
    expect(
      (await rows(connector.client, connector.id)).map((row) => row.id),
    ).toEqual([...before, id]);
  });

  it("stores a verified delivery whose event header arrives twice when one value is a kind that is on", async () => {
    await setEnabled(
      owner,
      connector.plugin,
      { issue: false, note: true },
      targets,
    );
    const before = (await rows(connector.client, connector.id)).map(
      (row) => row.id,
    );
    const body = "mixed-events";
    const id = expectStored(
      await send(server.apiUrl, path, body, [
        "X-Event",
        "issues",
        "X-Event",
        "notes",
        "X-Signature",
        sign(body),
      ]),
    );
    expect(
      (await rows(connector.client, connector.id)).map((row) => row.id),
    ).toEqual([...before, id]);
  });

  it("answers signature_invalid, not 202, for a wrong signature when the event header arrives twice, and stores nothing", async () => {
    await setEnabled(
      owner,
      connector.plugin,
      { issue: false, note: true },
      targets,
    );
    const before = (await rows(connector.client, connector.id)).map(
      (row) => row.id,
    );
    const answer = await send(server.apiUrl, path, "twice-wrong", [
      "X-Event",
      "issues",
      "X-Event",
      "notes",
      "X-Signature",
      "sha256=00",
    ]);
    expectInvalid(answer);
    expect(answer.status).not.toBe(202);
    expect(
      (await rows(connector.client, connector.id)).map((row) => row.id),
    ).toEqual(before);
  });

  it("answers signature_invalid for a missing signature, a wrong signature and trailing junk, and stores nothing", async () => {
    await setEnabled(owner, connector.plugin, { issue: true }, targets);
    const before = (await rows(connector.client, connector.id)).map(
      (row) => row.id,
    );
    expectInvalid(await post("missing", "issues", null));
    expectInvalid(await post("wrong", "issues", "sha256=00"));
    const digest = createHmac("sha256", SECRET).update("junk").digest("hex");
    expectInvalid(await post("junk", "issues", `sha256=${digest}zz`));
    expect(
      (await rows(connector.client, connector.id)).map((row) => row.id),
    ).toEqual(before);
  });

  it("stores a delivery whose signature header arrives twice when either value verifies, and refuses one when neither does", async () => {
    await setEnabled(owner, connector.plugin, { issue: true }, targets);
    const before = (await rows(connector.client, connector.id)).map(
      (row) => row.id,
    );
    const badFirst = expectStored(
      await post("bad-first", "issues", null, [
        "X-Signature",
        "sha256=00",
        "X-Signature",
        sign("bad-first"),
      ]),
    );
    const goodFirst = expectStored(
      await post("good-first", "issues", null, [
        "X-Signature",
        sign("good-first"),
        "X-Signature",
        "sha256=00",
      ]),
    );
    expectInvalid(
      await post("both-bad", "issues", null, [
        "X-Signature",
        "sha256=00",
        "X-Signature",
        sign("other body"),
      ]),
    );
    expect(
      (await rows(connector.client, connector.id)).map((row) => row.id),
    ).toEqual([...before, badFirst, goodFirst]);
  });

  it("answers signature_invalid, not 202, for a wrong signature on an event that would have been declined", async () => {
    await setEnabled(
      owner,
      connector.plugin,
      { issue: false, note: false },
      targets,
    );
    const before = (await rows(connector.client, connector.id)).length;
    const answer = await post("would-decline", "issues", "sha256=00");
    expectInvalid(answer);
    expect(answer.status).not.toBe(202);
    expect((await rows(connector.client, connector.id)).length).toBe(before);
  });

  it("stores the next delivery after its kind is turned on, keeps the earlier one when the kind is turned off, and declines the next", async () => {
    await setEnabled(owner, connector.plugin, { issue: false }, targets);
    expectDeclined(await post("first-off", "issues", sign("first-off")));
    await setEnabled(owner, connector.plugin, { issue: true }, targets);
    const stored = expectStored(
      await post("then-on", "issues", sign("then-on")),
    );
    await setEnabled(owner, connector.plugin, { issue: false }, targets);
    const before = (await rows(connector.client, connector.id)).length;
    expectDeclined(await post("off-again", "issues", sign("off-again")));
    const listed = await rows(connector.client, connector.id);
    expect(listed).toHaveLength(before);
    expect(listed.some((row) => row.id === stored)).toBe(true);
  });

  it("stores a delivery whose kind is turned on while the request is held, and declines one whose kind is turned off while it is held", async ({
    signal,
  }) => {
    await setEnabled(owner, connector.plugin, { issue: false }, targets);
    await server.setFault("hold:inbound-reserved=1");
    const turnedOn = post("held-on", "issues", sign("held-on"));
    try {
      await server.waitForHold("hold:inbound-reserved", signal);
      await setEnabled(owner, connector.plugin, { issue: true }, targets);
    } finally {
      await server.clearFault("hold:inbound-reserved");
    }
    const stored = expectStored(await turnedOn);

    await server.setFault("hold:inbound-reserved=1");
    const turnedOff = post("held-off", "issues", sign("held-off"));
    try {
      await server.waitForHold("hold:inbound-reserved", signal);
      await setEnabled(owner, connector.plugin, { issue: false }, targets);
    } finally {
      await server.clearFault("hold:inbound-reserved");
    }
    expectDeclined(await turnedOff);
    const ids = (await rows(connector.client, connector.id)).map(
      (row) => row.id,
    );
    expect(ids).toContain(stored);
    expect(ids.filter((id) => id === stored)).toHaveLength(1);
  });

  it("decides store or decline on the mapping at the write, when it changes while the write waits", async ({
    signal,
  }) => {
    // `hold:write` holds the receipt after the body is read and checked once, before the write reads the mapping again.
    await setEnabled(owner, connector.plugin, { issue: false }, targets);
    await server.setFault("hold:write=inbound.receive");
    const turnedOn = post("write-on", "issues", sign("write-on"));
    try {
      await server.waitForHold("hold:write", signal);
      await setEnabled(owner, connector.plugin, { issue: true }, targets);
    } finally {
      await server.clearFault("hold:write");
    }
    const stored = expectStored(await turnedOn);

    await server.setFault("hold:write=inbound.receive");
    const turnedOff = post("write-off", "issues", sign("write-off"));
    try {
      await server.waitForHold("hold:write", signal);
      await setEnabled(owner, connector.plugin, { issue: false }, targets);
    } finally {
      await server.clearFault("hold:write");
    }
    expectDeclined(await turnedOff);
    const ids = (await rows(connector.client, connector.id)).map(
      (row) => row.id,
    );
    expect(ids.filter((id) => id === stored)).toHaveLength(1);
    expect(ids.at(-1)).toBe(stored);
  });

  it("stores the enabled kind's event and an event kept while any kind is on, and declines another kind's event", async () => {
    await setEnabled(
      owner,
      connector.plugin,
      { issue: true, note: false },
      targets,
    );
    const before = (await rows(connector.client, connector.id)).length;
    const issueId = expectStored(
      await post("issue-on", "issues", sign("issue-on")),
    );
    expectDeclined(await post("note-off", "notes", sign("note-off")));
    const pingId = expectStored(await post("any-on", "ping", sign("any-on")));
    const ids = (await rows(connector.client, connector.id)).map(
      (row) => row.id,
    );
    expect(ids).toEqual(expect.arrayContaining([issueId, pingId]));
    expect(ids).toHaveLength(before + 2);
  });

  it("declines an event kept while any kind is on when every kind is off, and still stores an undeclared event", async () => {
    await setEnabled(
      owner,
      connector.plugin,
      { issue: false, note: false },
      targets,
    );
    const before = (await rows(connector.client, connector.id)).length;
    expectDeclined(await post("ping-off", "ping", sign("ping-off")));
    const id = expectStored(await post("still", "undeclared", sign("still")));
    const listed = await rows(connector.client, connector.id);
    expect(listed).toHaveLength(before + 1);
    expect(listed.some((row) => row.id === id)).toBe(true);
  });

  it("stores an event that a kind that is on and a kind that is off both read, and declines it once both are off", async () => {
    const part = randomUUID().replaceAll("-", "").slice(0, 8);
    const kinds = { issue: `sh${part}.issue`, note: `sh${part}.note` };
    const shared = await connectorOn(server, "shared", {
      types: Object.values(kinds).map((id) => ({
        id,
        description: "An entry.",
        fields: { note: { type: "string" } },
      })),
      connector: {
        kinds: [
          { name: "issue", type: kinds.issue, direction: "in" },
          { name: "note", type: kinds.note, direction: "in" },
        ],
        settings: [
          {
            name: "signing_secret",
            label: "Secret",
            kind: "text",
            secret: true,
            required: false,
          },
        ],
        inbound: declared({ issue: ["shared"], note: ["shared"] }),
      },
    });
    const set = await owner.setConnectorSettings(shared.plugin, {
      signing_secret: SECRET,
    });
    expect(set.status, JSON.stringify(set.error)).toBe(200);
    const made = await shared.client.createInboundEndpoint(shared.id);
    expect(made.status, JSON.stringify(made.error)).toBe(201);
    const deliver = (body: string) =>
      send(server.apiUrl, made.data.path, body, [
        "X-Event",
        "shared",
        "X-Signature",
        sign(body),
      ]);
    await setEnabled(owner, shared.plugin, { issue: true, note: false }, kinds);
    const first = expectStored(await deliver("issue-on"));
    await setEnabled(owner, shared.plugin, { issue: false, note: true }, kinds);
    const second = expectStored(await deliver("note-on"));
    // The witness: the same event is declined once no kind that reads it is on.
    await setEnabled(
      owner,
      shared.plugin,
      { issue: false, note: false },
      kinds,
    );
    expectDeclined(await deliver("both-off"));
    expect((await rows(shared.client, shared.id)).map((row) => row.id)).toEqual(
      [first, second],
    );
  });

  it("declines a verified delivery whose event no kind reads whether its kinds are on or off, and stores the next once a newer version has a kind read it", async () => {
    const part = randomUUID().replaceAll("-", "").slice(0, 8);
    const kinds = { issue: `nr${part}.issue` };
    const inbound = (events: string[], unread?: string[]) =>
      declared({ issue: events }, unread);
    const listing = await connectorOn(server, "unread-list", {
      types: [
        {
          id: kinds.issue,
          description: "An issue.",
          fields: { note: { type: "string" } },
        },
      ],
      connector: {
        kinds: [{ name: "issue", type: kinds.issue, direction: "in" }],
        settings: [
          {
            name: "signing_secret",
            label: "Secret",
            kind: "text",
            secret: true,
            required: false,
          },
        ],
        inbound: inbound(["issues"], ["workflow_run"]),
      },
    });
    const set = await owner.setConnectorSettings(listing.plugin, {
      signing_secret: SECRET,
    });
    expect(set.status, JSON.stringify(set.error)).toBe(200);
    const made = await listing.client.createInboundEndpoint(listing.id);
    expect(made.status, JSON.stringify(made.error)).toBe(201);
    const deliver = (body: string, event: string, signature = sign(body)) =>
      send(server.apiUrl, made.data.path, body, [
        "X-Event",
        event,
        "X-Signature",
        signature,
      ]);
    // The witness: an event the declaration names nowhere is stored, so each decline below is not a store that lost its id.
    const kept = expectStored(await deliver("nowhere", "push"));
    await setEnabled(owner, listing.plugin, { issue: true }, kinds);
    expectDeclined(await deliver("kind-on", "workflow_run"));
    expectInvalid(await deliver("forged", "workflow_run", "sha256=00"));
    await setEnabled(owner, listing.plugin, { issue: false }, kinds);
    expectDeclined(await deliver("kind-off", "workflow_run"));
    expect(
      (await rows(listing.client, listing.id)).map((row) => row.id),
    ).toEqual([kept]);

    const newer = (declaration: Record<string, unknown>) =>
      owner.installPlugin({
        ...listing.bundle,
        version: "1.0.1",
        connector: {
          ...(listing.bundle.connector as Record<string, unknown>),
          inbound: declaration,
        },
      });
    const both = await newer(
      inbound(["issues", "workflow_run"], ["workflow_run"]),
    );
    expect(both.status).toBe(400);
    expect(paths(both.error)).toEqual(["/connector/inbound/unread/0"]);
    const moved = await newer(inbound(["issues", "workflow_run"]));
    expect(moved.status, JSON.stringify(moved.error)).toBe(200);
    await setEnabled(owner, listing.plugin, { issue: true }, kinds);
    const read = expectStored(await deliver("now-read", "workflow_run"));
    expect(
      (await rows(listing.client, listing.id)).map((row) => row.id),
    ).toEqual([kept, read]);
  });

  it("stores every delivery and declines none while the signing secret is unset", async () => {
    const part = randomUUID().replaceAll("-", "").slice(0, 8);
    const issue = `un${part}.issue`;
    const unset = await connectorOn(server, "unset", {
      types: [
        {
          id: issue,
          description: "An issue.",
          fields: { note: { type: "string" } },
        },
      ],
      connector: {
        kinds: [{ name: "issue", type: issue, direction: "in" }],
        settings: [
          {
            name: "signing_secret",
            label: "Secret",
            kind: "text",
            secret: true,
            required: false,
          },
        ],
        inbound: declared({ issue: ["issues"] }),
      },
    });
    await setEnabled(owner, unset.plugin, { issue: false }, { issue });
    const made = await unset.client.createInboundEndpoint(unset.id);
    expect(made.status, JSON.stringify(made.error)).toBe(201);
    const deliver = (body: string, signature: string) =>
      send(server.apiUrl, made.data.path, body, [
        "X-Event",
        "issues",
        "X-Signature",
        signature,
      ]);
    const kept = [
      expectStored(await deliver("never-set-wrong", "sha256=00")),
      expectStored(await deliver("never-set-off", sign("never-set-off"))),
    ];

    // The witness: once the secret is stored, the same deliveries are refused and declined.
    const stored = await owner.setConnectorSettings(unset.plugin, {
      signing_secret: SECRET,
    });
    expect(stored.status, JSON.stringify(stored.error)).toBe(200);
    expectInvalid(await deliver("set-wrong", "sha256=00"));
    expectDeclined(await deliver("set-off", sign("set-off")));

    const cleared = await owner.setConnectorSettings(unset.plugin, {
      signing_secret: null,
    });
    expect(cleared.status, JSON.stringify(cleared.error)).toBe(200);
    kept.push(
      expectStored(await deliver("cleared-wrong", "sha256=00")),
      expectStored(await deliver("cleared-off", sign("cleared-off"))),
    );
    expect((await rows(unset.client, unset.id)).map((row) => row.id)).toEqual(
      kept,
    );
  });

  it("stores a delivery whose write waits while the successor registers, and lists it once", async ({
    signal,
  }) => {
    const current = await connectorOn(server, "rebind");
    const made = await current.client.createInboundEndpoint(current.id);
    expect(made.status, JSON.stringify(made.error)).toBe(201);
    await server.setFault("hold:write=inbound.receive");
    const held = send(server.apiUrl, made.data.path, "while-rebinding");
    let next: Awaited<ReturnType<typeof current.remint>>;
    let registered: string;
    try {
      await server.waitForHold("hold:write", signal);
      next = await current.remint();
      const answer = await next.client.registerConnector({
        name: "Successor",
      });
      expect(answer.status, JSON.stringify(answer.error)).toBe(201);
      registered = answer.data.id;
    } finally {
      await server.clearFault("hold:write");
    }
    const id = expectStored(await held);
    expect((await rows(next.client, registered)).map((row) => row.id)).toEqual([
      id,
    ]);
  });

  it("stores a delivery and does not refuse a bad signature when the plugin declares no inbound object", async () => {
    const plain = await connectorOn(server, "plain");
    const made = await plain.client.createInboundEndpoint(plain.id);
    expect(made.status, JSON.stringify(made.error)).toBe(201);
    const answer = await send(server.apiUrl, made.data.path, "unsigned", [
      "X-Signature",
      "sha256=00",
    ]);
    const id = expectStored(answer);
    expect(codeOf(answer)).not.toBe("signature_invalid");
    expect((await rows(plain.client, plain.id)).map((row) => row.id)).toEqual([
      id,
    ]);
  });

  it("does not record a declined delivery as the original of a later one", async () => {
    await setEnabled(owner, connector.plugin, { issue: false }, targets);
    const made = await connector.client.createInboundEndpoint(connector.id, {
      duplicate_header: "X-Delivery",
    });
    expect(made.status, JSON.stringify(made.error)).toBe(201);
    const dropped = await send(server.apiUrl, made.data.path, "dup-off", [
      "X-Event",
      "issues",
      "X-Signature",
      sign("dup-off"),
      "X-Delivery",
      "same",
    ]);
    expectDeclined(dropped);
    await setEnabled(owner, connector.plugin, { issue: true }, targets);
    const answer = await send(server.apiUrl, made.data.path, "dup-on", [
      "X-Event",
      "issues",
      "X-Signature",
      sign("dup-on"),
      "X-Delivery",
      "same",
    ]);
    const id = expectStored(answer);
    const row = (await rows(connector.client, connector.id)).find(
      (item) => item.id === id,
    );
    expect(row?.duplicate_of).toBeNull();
    const later = await send(server.apiUrl, made.data.path, "dup-again", [
      "X-Event",
      "issues",
      "X-Signature",
      sign("dup-again"),
      "X-Delivery",
      "same",
    ]);
    const again = expectStored(later);
    const named = (await rows(connector.client, connector.id)).find(
      (item) => item.id === again,
    );
    expect(named?.duplicate_of).toEqual({ id, outcome: null });
  });

  it("stores and declines an empty body that verifies by the same rules as any other body", async () => {
    await setEnabled(owner, connector.plugin, { issue: true }, targets);
    const before = await rows(connector.client, connector.id);
    const stored = expectStored(await post("", "issues", sign("")));
    await setEnabled(owner, connector.plugin, { issue: false }, targets);
    expectDeclined(await post("", "issues", sign("")));
    const listed = await rows(connector.client, connector.id);
    expect(listed.filter((row) => row.id === stored)).toHaveLength(1);
    const zerosBefore = before
      .filter((row) => row.size === 0)
      .map((row) => row.id);
    expect(listed.filter((row) => row.size === 0).map((row) => row.id)).toEqual(
      [...zerosBefore, stored],
    );
  });

  it("stores a delivery while the successor key is minted and not yet registered, and that registration lists it once", async () => {
    const current = await connectorOn(server, "successor");
    const made = await current.client.createInboundEndpoint(current.id);
    expect(made.status, JSON.stringify(made.error)).toBe(201);
    const next = await current.remint();
    const id = expectStored(await send(server.apiUrl, made.data.path, "gap"));
    const registered = await next.client.registerConnector({
      name: "Successor",
    });
    expect(registered.status, JSON.stringify(registered.error)).toBe(201);
    expect(
      (await rows(next.client, registered.data.id)).map((row) => row.id),
    ).toEqual([id]);
    const manager = new MarfaClient({
      baseUrl: server.apiUrl,
      apiKey: server.managementKey,
    });
    const old = await manager.listInboundEndpoints(current.id);
    expect(old.status, JSON.stringify(old.error)).toBe(200);
    expect(old.data.data).toEqual([]);
  });

  it("verifies a delivery signed with sha1 and one signed with sha512 in base64", async () => {
    const part = randomUUID().replaceAll("-", "").slice(0, 8);
    const sha1Type = `s1${part}.entry`;
    const sha1Connector = await connectorOn(server, "sha1", {
      types: [
        {
          id: sha1Type,
          description: "An entry.",
          fields: { note: { type: "string" } },
        },
      ],
      connector: {
        kinds: [{ name: "issue", type: sha1Type, direction: "in" }],
        settings: [
          {
            name: "signing_secret",
            label: "Secret",
            kind: "text",
            secret: true,
            required: false,
          },
        ],
        inbound: {
          event_header: "X-Event",
          events: { issue: ["issues"] },
          when_any_kind: [],
          signature: {
            header: "X-Signature",
            algorithm: "sha1",
            encoding: "hex",
            prefix: "sha1=",
            secret: "signing_secret",
          },
        },
      },
    });
    expect(
      (
        await owner.setConnectorSettings(sha1Connector.plugin, {
          signing_secret: SECRET,
        })
      ).status,
    ).toBe(200);
    const sha1Endpoint = await sha1Connector.client.createInboundEndpoint(
      sha1Connector.id,
    );
    expect(sha1Endpoint.status).toBe(201);
    expectStored(
      await send(server.apiUrl, sha1Endpoint.data.path, "sha1-body", [
        "X-Event",
        "issues",
        "X-Signature",
        sign("sha1-body", SECRET, "sha1", "hex", "sha1="),
      ]),
    );

    const sha512Type = `s5${part}.entry`;
    const sha512Connector = await connectorOn(server, "sha512", {
      types: [
        {
          id: sha512Type,
          description: "An entry.",
          fields: { note: { type: "string" } },
        },
      ],
      connector: {
        kinds: [{ name: "issue", type: sha512Type, direction: "in" }],
        settings: [
          {
            name: "signing_secret",
            label: "Secret",
            kind: "text",
            secret: true,
            required: false,
          },
        ],
        inbound: {
          event_header: "X-Event",
          events: { issue: ["issues"] },
          when_any_kind: [],
          signature: {
            header: "X-Signature",
            algorithm: "sha512",
            encoding: "base64",
            prefix: "",
            secret: "signing_secret",
          },
        },
      },
    });
    expect(
      (
        await owner.setConnectorSettings(sha512Connector.plugin, {
          signing_secret: SECRET,
        })
      ).status,
    ).toBe(200);
    const sha512Endpoint = await sha512Connector.client.createInboundEndpoint(
      sha512Connector.id,
    );
    expect(sha512Endpoint.status).toBe(201);
    expectStored(
      await send(server.apiUrl, sha512Endpoint.data.path, "sha512-body", [
        "X-Event",
        "issues",
        "X-Signature",
        sign("sha512-body", SECRET, "sha512", "base64", ""),
      ]),
    );
  });

  it("refuses an inbound object with no signature, an unknown algorithm or an unknown key, naming each path and installing nothing", async () => {
    const part = randomUUID().replaceAll("-", "").slice(0, 8);
    const type = `bad${part}.entry`;
    const source = `bad-${part}`;
    const without = declared({ issue: ["issues"] });
    delete without.signature;
    const missing = await owner.installPlugin(
      bundle(`bad-missing-${part}`, source, type, without),
    );
    expect(missing.status).toBe(400);
    expect(paths(missing.error)).toEqual(["/connector/inbound/signature"]);
    expect((await owner.getPlugin(`bad-missing-${part}`)).status).toBe(404);

    const odd = declared({ issue: ["issues"] });
    (odd.signature as { algorithm: string }).algorithm = "md5";
    odd.nope = true;
    const refused = await owner.installPlugin(
      bundle(`bad-shape-${part}`, `${source}-2`, type, odd),
    );
    expect(refused.status).toBe(400);
    expect(paths(refused.error)).toEqual([
      "/connector/inbound/nope",
      "/connector/inbound/signature/algorithm",
    ]);
    expect((await owner.getPlugin(`bad-shape-${part}`)).status).toBe(404);
    // The witness: the same connector with a signature the declaration allows is installed.
    const taken = await owner.installPlugin(
      bundle(
        `bad-ok-${part}`,
        `${source}-3`,
        `${type}b`,
        declared({ issue: ["issues"] }),
      ),
    );
    expect(taken.status, JSON.stringify(taken.error)).toBe(201);
  });

  it("refuses an inbound declaration that names an unknown kind, a setting that is not secret or an unread event a kind reads, naming each path and installing nothing", async () => {
    const part = randomUUID().replaceAll("-", "").slice(0, 8);
    const type = `name${part}.entry`;
    const inbound = declared({ other: ["created"] }, [
      "pushed",
      "created",
      "ping",
    ]);
    (inbound.signature as { secret: string }).secret = "plain";
    const name = `bad-names-${part}`;
    const refused = await owner.installPlugin(
      bundle(name, `names-${part}`, type, inbound),
    );
    expect(refused.status).toBe(400);
    expect(paths(refused.error)).toEqual([
      "/connector/inbound/events/other",
      "/connector/inbound/unread/1",
      "/connector/inbound/unread/2",
      "/connector/inbound/signature/secret",
    ]);
    expect((await owner.getPlugin(name)).status).toBe(404);
    const taken = await owner.installPlugin(
      bundle(
        `names-ok-${part}`,
        `names-ok-${part}`,
        type,
        declared({ issue: ["issues"] }, ["pushed"]),
      ),
    );
    expect(taken.status, JSON.stringify(taken.error)).toBe(201);
  });

  it("refuses an inbound declaration whose event or signature header is one the server drops, or whose two headers are one, naming each path and installing nothing", async () => {
    const part = randomUUID().replaceAll("-", "").slice(0, 8);
    const type = `hdr${part}.entry`;
    const dropped = declared({ issue: ["issues"] });
    dropped.event_header = "Tailscale-Event";
    (dropped.signature as { header: string }).header = "tailscale-signature";
    const droppedName = `hdr-dropped-${part}`;
    const refused = await owner.installPlugin(
      bundle(droppedName, `hdr-${part}`, type, dropped),
    );
    expect(refused.status).toBe(400);
    expect(paths(refused.error)).toEqual([
      "/connector/inbound/event_header",
      "/connector/inbound/signature/header",
    ]);
    expect((await owner.getPlugin(droppedName)).status).toBe(404);

    const same = declared({ issue: ["issues"] });
    (same.signature as { header: string }).header = "x-event";
    const sameName = `hdr-same-${part}`;
    const twice = await owner.installPlugin(
      bundle(sameName, `hdr-${part}-2`, `${type}b`, same),
    );
    expect(twice.status).toBe(400);
    expect(paths(twice.error)).toEqual(["/connector/inbound/signature/header"]);
    expect((await owner.getPlugin(sameName)).status).toBe(404);

    // The witness: the same bundle with two headers of its own that the server keeps is installed.
    const taken = await owner.installPlugin(
      bundle(
        `hdr-ok-${part}`,
        `hdr-${part}-3`,
        `${type}c`,
        declared({ issue: ["issues"] }),
      ),
    );
    expect(taken.status, JSON.stringify(taken.error)).toBe(201);
  });
});

describe("a full backlog or retained limit", () => {
  let server: FreshServer;
  let owner: MarfaClient;
  let connector: RegisteredConnector;
  let path: string;
  const targets: Record<string, string> = {};

  beforeAll(async () => {
    server = await bootFreshServer("inbound-receipt-full", {
      MARFA_RATE_LIMIT_ENABLED: "false",
      MARFA_INBOUND_BACKLOG_DELIVERIES: "1",
      MARFA_INBOUND_RETAINED_DELIVERIES: "2",
    });
    owner = local(server);
    const part = randomUUID().replaceAll("-", "").slice(0, 8);
    const issue = `full${part}.issue`;
    targets.issue = issue;
    connector = await connectorOn(server, "full", {
      types: [
        {
          id: issue,
          description: "An issue.",
          fields: { note: { type: "string" } },
        },
      ],
      connector: {
        kinds: [{ name: "issue", type: issue, direction: "in" }],
        settings: [
          {
            name: "signing_secret",
            label: "Secret",
            kind: "text",
            secret: true,
            required: false,
          },
        ],
        inbound: declared({ issue: ["issues"] }),
      },
    });
    expect(
      (
        await owner.setConnectorSettings(connector.plugin, {
          signing_secret: SECRET,
        })
      ).status,
    ).toBe(200);
    const made = await connector.client.createInboundEndpoint(connector.id);
    expect(made.status).toBe(201);
    path = made.data.path;
  }, FRESH_SERVER_TIMEOUT_MS);

  afterAll(async () => {
    await server?.stop();
  }, FRESH_SERVER_TIMEOUT_MS);

  function post(body: string): Promise<RawAnswer> {
    return send(server.apiUrl, path, body, [
      "X-Event",
      "issues",
      "X-Signature",
      sign(body),
    ]);
  }

  it("answers 503 to a delivery that would be stored when the backlog or the retained limit is full, and 202 with nothing stored to one that would be declined", async () => {
    await setEnabled(owner, connector.plugin, { issue: true }, targets);
    const first = expectStored(await post("fills-backlog"));
    await setEnabled(owner, connector.plugin, { issue: false }, targets);
    expectDeclined(await post("decline-while-backlog-full"));
    expect(
      (await rows(connector.client, connector.id)).map((row) => row.id),
    ).toEqual([first]);
    await setEnabled(owner, connector.plugin, { issue: true }, targets);
    const backlog = await post("backlog-full");
    expect(backlog.status).toBe(503);
    expect(codeOf(backlog)).toBe("inbound_unavailable");
    expect(
      (
        await connector.client.markInboundDeliveriesHandled(connector.id, {
          ids: [first],
          outcome: "processed",
        })
      ).status,
    ).toBe(200);
    const second = expectStored(await post("fills-retained"));
    await setEnabled(owner, connector.plugin, { issue: false }, targets);
    expectDeclined(await post("decline-while-retained-full"));
    const marked = await connector.client.markInboundDeliveriesHandled(
      connector.id,
      {
        ids: [second],
        outcome: "processed",
      },
    );
    expect(marked.status, JSON.stringify(marked.error)).toBe(200);
    await setEnabled(owner, connector.plugin, { issue: true }, targets);
    const retained = await post("retained-full");
    expect(retained.status).toBe(503);
    expect(codeOf(retained)).toBe("inbound_unavailable");
    expect(
      (await rows(connector.client, connector.id)).map((row) => row.id),
    ).toEqual([first, second]);
  });
});

describe("a declined delivery and the address rate limit", () => {
  let server: FreshServer;
  let owner: MarfaClient;
  let connector: RegisteredConnector;
  let path: string;

  beforeAll(async () => {
    server = await bootFreshServer("inbound-receipt-rate", {
      MARFA_RATE_LIMIT_ENABLED: "true",
      MARFA_RATE_LIMIT_INBOUND_REQUESTS: "2",
      MARFA_RATE_LIMIT_WINDOW_SECONDS: "60",
    });
    owner = local(server);
    const part = randomUUID().replaceAll("-", "").slice(0, 8);
    const issue = `rate${part}.issue`;
    connector = await connectorOn(server, "rate", {
      types: [
        {
          id: issue,
          description: "An issue.",
          fields: { note: { type: "string" } },
        },
      ],
      connector: {
        kinds: [{ name: "issue", type: issue, direction: "in" }],
        settings: [
          {
            name: "signing_secret",
            label: "Secret",
            kind: "text",
            secret: true,
            required: false,
          },
        ],
        inbound: declared({ issue: ["issues"] }),
      },
    });
    expect(
      (
        await owner.setConnectorSettings(connector.plugin, {
          signing_secret: SECRET,
        })
      ).status,
    ).toBe(200);
    await setEnabled(owner, connector.plugin, { issue: false }, { issue });
    const made = await connector.client.createInboundEndpoint(connector.id);
    expect(made.status).toBe(201);
    path = made.data.path;
  }, FRESH_SERVER_TIMEOUT_MS);

  afterAll(async () => {
    await server?.stop();
  }, FRESH_SERVER_TIMEOUT_MS);

  it("counts a declined delivery toward the address rate limit", async () => {
    const post = (body: string) =>
      send(server.apiUrl, path, body, [
        "X-Event",
        "issues",
        "X-Signature",
        sign(body),
      ]);
    expectDeclined(await post("one"));
    expectDeclined(await post("two"));
    const limited = await post("three");
    expect(limited.status).toBe(429);
    expect(codeOf(limited)).toBe("rate_limited");
    // The witness: another address of the same registration still accepts.
    const other = await connector.client.createInboundEndpoint(connector.id);
    expect(other.status).toBe(201);
    expectDeclined(
      await send(server.apiUrl, other.data.path, "other", [
        "X-Event",
        "issues",
        "X-Signature",
        sign("other"),
      ]),
    );
  });
});

describe("two copies of the same off-kind event", () => {
  let server: FreshServer;
  let owner: MarfaClient;

  beforeAll(async () => {
    server = await bootFreshServer("inbound-repeat-retained", {
      MARFA_RATE_LIMIT_ENABLED: "false",
      MARFA_INBOUND_BACKLOG_DELIVERIES: "10",
      MARFA_INBOUND_RETAINED_DELIVERIES: "2",
    });
    owner = local(server);
  }, FRESH_SERVER_TIMEOUT_MS);

  afterAll(async () => {
    await server?.stop();
  }, FRESH_SERVER_TIMEOUT_MS);

  it("stores two copies of the same off-kind event and the next is refused once they fill the retained limit", async () => {
    const part = randomUUID().replaceAll("-", "").slice(0, 8);
    const issue = `rep${part}.issue`;
    const connector = await connectorOn(server, "repeat-limit", {
      types: [
        {
          id: issue,
          description: "An issue.",
          fields: { note: { type: "string" } },
        },
      ],
      connector: {
        kinds: [{ name: "issue", type: issue, direction: "in" }],
        settings: [
          {
            name: "signing_secret",
            label: "Secret",
            kind: "text",
            secret: true,
            required: false,
          },
        ],
        inbound: declared({ issue: ["issues"] }),
      },
    });
    expect(
      (
        await owner.setConnectorSettings(connector.plugin, {
          signing_secret: SECRET,
        })
      ).status,
    ).toBe(200);
    await setEnabled(owner, connector.plugin, { issue: false }, { issue });
    const made = await connector.client.createInboundEndpoint(connector.id);
    expect(made.status, JSON.stringify(made.error)).toBe(201);
    const post = (body: string) =>
      send(server.apiUrl, made.data.path, body, [
        "X-Event",
        "issues",
        "X-Event",
        "issues",
        "X-Signature",
        sign(body),
      ]);
    const first = expectStored(await post("copy-one"));
    const second = expectStored(await post("copy-two"));
    const third = await post("copy-three");
    expect(third.status).toBe(503);
    expect(codeOf(third)).toBe("inbound_unavailable");
    expect(
      (await rows(connector.client, connector.id)).map((row) => row.id),
    ).toEqual([first, second]);
  });
});

describe("a declined delivery and the retained bytes", () => {
  let server: FreshServer;

  // A server of its own: the retained bytes are set so exactly one more stored delivery fits.
  beforeAll(async () => {
    server = await bootFreshServer("inbound-receipt-bytes", {
      MARFA_RATE_LIMIT_ENABLED: "false",
      MARFA_INBOUND_RETAINED_BYTES: "20000",
    });
  }, FRESH_SERVER_TIMEOUT_MS);

  afterAll(async () => {
    await server?.stop();
  }, FRESH_SERVER_TIMEOUT_MS);

  it("counts no byte of a declined delivery toward the retained bytes", async () => {
    const owner = local(server);
    const part = randomUUID().replaceAll("-", "").slice(0, 8);
    const issue = `by${part}.issue`;
    const note = `by${part}.note`;
    const connector = await connectorOn(server, "bytes", {
      types: [issue, note].map((id) => ({
        id,
        description: "An entry.",
        fields: { note: { type: "string" } },
      })),
      connector: {
        kinds: [
          { name: "issue", type: issue, direction: "in" },
          { name: "note", type: note, direction: "in" },
        ],
        settings: [
          {
            name: "signing_secret",
            label: "Secret",
            kind: "text",
            secret: true,
            required: false,
          },
        ],
        inbound: declared({ issue: ["issues"], note: ["notes"] }),
      },
    });
    expect(
      (
        await owner.setConnectorSettings(connector.plugin, {
          signing_secret: SECRET,
        })
      ).status,
    ).toBe(200);
    await setEnabled(
      owner,
      connector.plugin,
      { issue: true, note: false },
      { issue, note },
    );
    const made = await connector.client.createInboundEndpoint(connector.id);
    expect(made.status, JSON.stringify(made.error)).toBe(201);
    // Each body is 9000 bytes and its headers well under 1000, so two stored ones fit in 20000 and three do not.
    const deliver = (event: string, fill: string) => {
      const body = fill.repeat(9000);
      return send(server.apiUrl, made.data.path, body, [
        "X-Event",
        event,
        "X-Signature",
        sign(body),
      ]);
    };
    const first = expectStored(await deliver("issues", "a"));
    expectDeclined(await deliver("notes", "b"));
    const second = expectStored(await deliver("issues", "c"));
    // The witness: a third delivery of the same size, stored, passes the bound the declined one would have.
    const third = await deliver("issues", "d");
    expect(third.status, third.body).toBe(503);
    expect(codeOf(third)).toBe("inbound_unavailable");
    expect(
      (await rows(connector.client, connector.id)).map((row) => row.id),
    ).toEqual([first, second]);
  });
});

interface Holding {
  server: FreshServer;
  owner: () => MarfaClient;
  connector: RegisteredConnector;
  issue: string;
  reader: () => MarfaClient;
  deliver: (
    body: string,
    signature: string,
    event?: string,
    repeat?: string,
  ) => Promise<RawAnswer>;
  loseKey: () => Promise<void>;
}

// A server of its own: losing the settings key leaves every secret on it unreadable. The
// clean-up job runs only when asked or brought forward, so a release shows what brought it on.
async function holding(name: string, signal: AbortSignal): Promise<Holding> {
  const server = await bootFreshServer(name, {
    ...QUIET_SCHEDULE,
    MARFA_RATE_LIMIT_ENABLED: "false",
  });
  const owner = () => local(server);
  const part = randomUUID().replaceAll("-", "").slice(0, 8);
  const issue = `ur${part}.issue`;
  const connector = await connectorOn(server, "unread", {
    types: [
      {
        id: issue,
        description: "An issue.",
        fields: { note: { type: "string" } },
      },
    ],
    connector: {
      kinds: [{ name: "issue", type: issue, direction: "in" }],
      settings: [
        {
          name: "signing_secret",
          label: "Secret",
          kind: "text",
          secret: true,
          required: false,
        },
      ],
      inbound: declared({ issue: ["issues"] }, ["workflow_run"]),
    },
  });
  const set = await owner().setConnectorSettings(connector.plugin, {
    signing_secret: SECRET,
  });
  expect(set.status, JSON.stringify(set.error)).toBe(200);
  await setEnabled(owner(), connector.plugin, { issue: false }, { issue });
  const made = await connector.client.createInboundEndpoint(connector.id, {
    duplicate_header: "X-Delivery",
  });
  expect(made.status, JSON.stringify(made.error)).toBe(201);
  await quiet(server, ["inbound-delivery-cleanup"], signal);
  return {
    server,
    owner,
    connector,
    issue,
    reader: () =>
      new MarfaClient({ baseUrl: server.apiUrl, apiKey: connector.key }),
    deliver: (body, signature, event = "issues", repeat) =>
      send(server.apiUrl, made.data.path, body, [
        "X-Event",
        event,
        "X-Signature",
        signature,
        ...(repeat === undefined ? [] : ["X-Delivery", repeat]),
      ]),
    loseKey: async () => {
      const key = join(dirname(server.sqlitePath), "marfa.settings.key");
      await server.restart(() => rmSync(key));
      await quiet(server, ["inbound-delivery-cleanup"], signal);
    },
  };
}

async function pending(client: MarfaClient, id: string): Promise<string[]> {
  const listed = await client.listInboundDeliveries(id, { state: "pending" });
  expect(listed.status, JSON.stringify(listed.error)).toBe(200);
  return listed.data.data.map((row) => row.id);
}

async function defaultList(client: MarfaClient, id: string): Promise<string[]> {
  const listed = await client.listInboundDeliveries(id);
  expect(listed.status, JSON.stringify(listed.error)).toBe(200);
  return listed.data.data.map((row) => row.id);
}

function byId(listed: InboundDeliveryRow[], id: string): InboundDeliveryRow {
  const row = listed.find((each) => each.id === id);
  expect(row, id).toBeDefined();
  return row as InboundDeliveryRow;
}

async function heldLines(
  server: FreshServer,
): Promise<Record<string, unknown>[]> {
  return (await server.output())
    .split("\n")
    .filter((line) => line.startsWith("{"))
    .map((line) => JSON.parse(line) as Record<string, unknown>)
    .filter(
      (line) =>
        typeof line.message === "string" &&
        line.message.includes("signing secret does not read"),
    );
}

describe("a signing secret that does not read", () => {
  it(
    "holds each delivery it does not decline while the signing secret does not read, raises one attention entry, and once the secret is set offers those that verify and rejects the rest",
    async () => {
      const signal = AbortSignal.timeout(3 * FRESH_SERVER_TIMEOUT_MS);
      const at = await holding("inbound-secret-held", signal);
      const { server, connector } = at;
      try {
        const reference = `${connector.plugin}/signing_secret`;
        const entries = async () =>
          (await attentionOf(server)).filter(
            (concern) => concern.reference === reference,
          );
        // The witness: while the secret reads, the same deliveries are refused and declined, and one the declaration does not name is offered.
        expectInvalid(await at.deliver("reads-wrong", "sha256=00"));
        expectDeclined(await at.deliver("reads-off", sign("reads-off")));
        const before = expectStored(
          await at.deliver("reads-push", sign("reads-push"), "push"),
        );
        expect(await defaultList(at.reader(), connector.id)).toEqual([before]);
        expect(await entries()).toEqual([]);

        await at.loseKey();
        const later = "a-secret-set-again";
        const good = expectStored(
          await at.deliver("held-good", sign("held-good", later), "push", "r1"),
        );
        const again = expectStored(
          await at.deliver(
            "held-again",
            sign("held-again", later),
            "push",
            "r1",
          ),
        );
        const forged = expectStored(
          await at.deliver("held-forged", "sha256=00", "push", "f1"),
        );
        const reader = at.reader();
        expect(await defaultList(reader, connector.id)).toEqual([before]);
        expect(await pending(reader, connector.id)).toEqual([before]);
        const held = await rows(reader, connector.id);
        expect(held.map((row) => row.id)).toEqual([
          before,
          good,
          again,
          forged,
        ]);
        expect(byId(held, before).signature).toBeNull();
        for (const id of [good, again, forged]) {
          expect(byId(held, id)).toMatchObject({
            signature: "held",
            handled_at: null,
            outcome: null,
          });
        }
        expect(byId(held, again).duplicate_of).toBeNull();

        const body = await reader.getInboundDeliveryBody(connector.id, good);
        expect(body.status).toBe(409);
        expect(
          ((await body.json()) as { error: { code: string } }).error.code,
        ).toBe("conflict");
        const marked = await reader.markInboundDeliveriesHandled(connector.id, {
          ids: [before, good],
          outcome: "processed",
        });
        expect(marked.status, JSON.stringify(marked.data)).toBe(409);
        expect(marked.error?.error.code).toBe("conflict");
        expect(
          byId(await rows(reader, connector.id), before).handled_at,
        ).toBeNull();

        const reported = await heldLines(server);
        expect(reported).toHaveLength(3);
        for (const line of reported) {
          expect(line).toMatchObject({
            level: "error",
            plugin: connector.plugin,
            setting: "signing_secret",
          });
        }
        const raised = await entries();
        expect(raised).toHaveLength(1);
        expect(raised[0]!.kind).toBe("setting");
        expect(raised[0]!.description).toContain(connector.source);

        const set = await at.owner().setConnectorSettings(connector.plugin, {
          signing_secret: later,
        });
        expect(set.status, JSON.stringify(set.error)).toBe(200);
        await pollUntil(
          "the held deliveries that verify to be offered",
          async () =>
            (await pending(reader, connector.id)).length === 3
              ? true
              : undefined,
          signal,
        );
        expect(await pending(reader, connector.id)).toEqual([
          before,
          good,
          again,
        ]);
        const checked = await rows(reader, connector.id);
        expect(byId(checked, good).signature).toBeNull();
        expect(byId(checked, again)).toMatchObject({
          signature: null,
          duplicate_of: { id: good, outcome: null },
        });
        expect(byId(checked, forged)).toMatchObject({
          signature: "failed",
          outcome: "rejected",
          handled_at: expect.any(String),
        });
        const result = await pollUntil(
          "the clean-up run to finish",
          async () => {
            const row = (await jobs(server))["inbound-delivery-cleanup"];
            return row?.running_since === null ? row.last_result : undefined;
          },
          signal,
        );
        expect(result).toEqual({
          deleted: 0,
          remaining: false,
          released: 2,
          rejected: 1,
        });

        const read = await reader.getInboundDeliveryBody(connector.id, good);
        expect(read.status).toBe(200);
        expect(await read.text()).toBe("held-good");
        const settled = await reader.markInboundDeliveriesHandled(
          connector.id,
          {
            ids: [good],
            outcome: "processed",
          },
        );
        expect(settled.status, JSON.stringify(settled.error)).toBe(200);
        expect(await pending(reader, connector.id)).toEqual([before, again]);

        const real = expectStored(
          await at.deliver("real-f1", sign("real-f1", later), "push", "f1"),
        );
        expect(
          byId(await rows(reader, connector.id), real).duplicate_of,
        ).toBeNull();
        expect(await entries()).toEqual([]);
      } finally {
        await server.stop();
      }
    },
    4 * FRESH_SERVER_TIMEOUT_MS,
  );

  it(
    "offers every held delivery unchecked once the owner clears the signing secret",
    async () => {
      const signal = AbortSignal.timeout(3 * FRESH_SERVER_TIMEOUT_MS);
      const at = await holding("inbound-secret-cleared", signal);
      const { server, connector } = at;
      try {
        await at.loseKey();
        const held = expectStored(
          await at.deliver("held-wrong", "sha256=00", "push"),
        );
        const reader = at.reader();
        // The witness: the delivery is held, not offered, before the secret is cleared.
        expect(await pending(reader, connector.id)).toEqual([]);
        expect(byId(await rows(reader, connector.id), held).signature).toBe(
          "held",
        );

        const cleared = await at
          .owner()
          .setConnectorSettings(connector.plugin, {
            signing_secret: null,
          });
        expect(cleared.status, JSON.stringify(cleared.error)).toBe(200);
        await pollUntil(
          "the held delivery to be offered",
          async () =>
            (await pending(reader, connector.id)).length === 1
              ? true
              : undefined,
          signal,
        );
        expect(byId(await rows(reader, connector.id), held)).toMatchObject({
          signature: null,
          handled_at: null,
        });
      } finally {
        await server.stop();
      }
    },
    4 * FRESH_SERVER_TIMEOUT_MS,
  );

  it(
    "declines a delivery whose event only a kind that is off reads, or that no kind reads, while the signing secret does not read, and holds one whose kind is on",
    async () => {
      const signal = AbortSignal.timeout(3 * FRESH_SERVER_TIMEOUT_MS);
      const at = await holding("inbound-secret-declined", signal);
      const { server, connector } = at;
      try {
        await at.loseKey();
        const reader = at.reader();
        // The witness: in the same state, a delivery no decline covers is held, so the answer below is a decline and not a store that lost its id.
        const undeclared = expectStored(
          await at.deliver("held-push", "sha256=00", "push"),
        );
        expect(
          byId(await rows(reader, connector.id), undeclared).signature,
        ).toBe("held");
        expectDeclined(
          await at.deliver("off-issue", sign("off-issue"), "issues"),
        );
        expectDeclined(
          await at.deliver("off-issue-forged", "sha256=00", "issues"),
        );
        expect((await rows(reader, connector.id)).map((row) => row.id)).toEqual(
          [undeclared],
        );

        await setEnabled(
          at.owner(),
          connector.plugin,
          { issue: true },
          { issue: at.issue },
        );
        const on = expectStored(
          await at.deliver("on-issue", "sha256=00", "issues"),
        );
        expectDeclined(
          await at.deliver("unread-forged", "sha256=00", "workflow_run"),
        );
        const listed = await rows(reader, connector.id);
        expect(listed.map((row) => row.id)).toEqual([undeclared, on]);
        expect(byId(listed, on)).toMatchObject({
          signature: "held",
          handled_at: null,
        });
        expect(await pending(reader, connector.id)).toEqual([]);
      } finally {
        await server.stop();
      }
    },
    4 * FRESH_SERVER_TIMEOUT_MS,
  );

  it(
    "rejects a held delivery whose stored headers or body do not read, names it in the log, still offers the others and lists every one",
    async () => {
      const signal = AbortSignal.timeout(3 * FRESH_SERVER_TIMEOUT_MS);
      const at = await holding("inbound-secret-damaged", signal);
      const { server, connector } = at;
      try {
        await at.loseKey();
        const later = "a-secret-set-again";
        const held = async (body: string) =>
          expectStored(await at.deliver(body, sign(body, later), "push"));
        const first = await held("first");
        const bodiless = await held("bodiless");
        const unread = await held("unread-headers");
        const last = await held("last");
        await server.restart(() => {
          const db = new DatabaseSync(server.sqlitePath);
          try {
            db.prepare(
              `UPDATE inbound_deliveries SET headers = '{"not":"pairs"}' WHERE id = ?`,
            ).run(unread);
            db.prepare(
              "DELETE FROM inbound_bodies WHERE delivery_seq = (SELECT seq FROM inbound_deliveries WHERE id = ?)",
            ).run(bodiless);
          } finally {
            db.close();
          }
        });
        await quiet(server, ["inbound-delivery-cleanup"], signal);
        const reader = at.reader();
        expect(await pending(reader, connector.id)).toEqual([]);

        const set = await at.owner().setConnectorSettings(connector.plugin, {
          signing_secret: later,
        });
        expect(set.status, JSON.stringify(set.error)).toBe(200);
        // The release is seen first, so the run read below is the one the setting started.
        await pollUntil(
          "the held deliveries that read and verify to be offered",
          async () =>
            (await pending(reader, connector.id)).length === 2
              ? true
              : undefined,
          signal,
        );
        const finished = await pollUntil(
          "the clean-up run to finish",
          async () => {
            const row = (await jobs(server))["inbound-delivery-cleanup"];
            return row?.running_since === null && row.last_outcome !== null
              ? row
              : undefined;
          },
          signal,
        );
        expect(finished.last_outcome, finished.last_error ?? "").toBe(
          "succeeded",
        );
        expect(finished.last_result).toEqual({
          deleted: 0,
          remaining: false,
          released: 2,
          rejected: 2,
        });
        expect(await pending(reader, connector.id)).toEqual([first, last]);
        const named = (await server.output())
          .split("\n")
          .filter((line) => line.startsWith("{"))
          .map((line) => JSON.parse(line) as Record<string, unknown>)
          .filter((line) => line.level === "warn" && "delivery" in line)
          .map((line) => line.delivery);
        expect(named.sort()).toEqual([bodiless, unread].sort());

        const listed = await reader.listInboundDeliveries(connector.id, {
          state: "any",
        });
        expect(listed.status, JSON.stringify(listed.error)).toBe(200);
        expect(
          listed.data.data.map((row) => ({
            id: row.id,
            signature: row.signature,
            outcome: row.outcome,
            handled: row.handled_at !== null,
            headers: row.headers.length > 0,
            unreadable: row.headers_unreadable ?? false,
          })),
        ).toEqual([
          {
            id: first,
            signature: null,
            outcome: null,
            handled: false,
            headers: true,
            unreadable: false,
          },
          {
            id: bodiless,
            signature: "failed",
            outcome: "rejected",
            handled: true,
            headers: true,
            unreadable: false,
          },
          {
            id: unread,
            signature: "failed",
            outcome: "rejected",
            handled: true,
            headers: false,
            unreadable: true,
          },
          {
            id: last,
            signature: null,
            outcome: null,
            handled: false,
            headers: true,
            unreadable: false,
          },
        ]);
      } finally {
        await server.stop();
      }
    },
    4 * FRESH_SERVER_TIMEOUT_MS,
  );
});

function keyRows(sqlitePath: string, id: string): number {
  const db = new DatabaseSync(sqlitePath, { readOnly: true });
  try {
    const row = db
      .prepare("SELECT count(*) AS n FROM api_keys WHERE id = ?")
      .get(id) as { n: number | bigint };
    return Number(row.n);
  } finally {
    db.close();
  }
}

describe("an address whose registration key has been purged", () => {
  it(
    "stores a delivery after the registration's key is purged while a successor holds the source, and answers 404 with nothing stored when none does",
    async ({ signal }) => {
      const server = await bootFreshServer("inbound-key-purged", {
        ...QUIET_SCHEDULE,
        MARFA_RATE_LIMIT_ENABLED: "false",
      });
      try {
        const clock = movedClock(server);
        const operator = operatorOf(server);
        const opened = async (label: string) => {
          const current = await connectorOn(server, label);
          const made = await current.client.createInboundEndpoint(current.id);
          expect(made.status, JSON.stringify(made.error)).toBe(201);
          return { current, path: made.data.path };
        };
        const open = await opened("purged-open");
        const closed = await opened("purged-closed");
        expect((await operator.revokeKey(open.current.keyId)).status).toBe(200);
        expect((await operator.revokeKey(closed.current.keyId)).status).toBe(
          200,
        );

        await clock.advance(2 * DAY_MS);
        expect(
          (await runJob(server, "credential-cleanup", signal)).outcome,
        ).toBe("succeeded");
        expect(keyRows(server.sqlitePath, open.current.keyId)).toBe(1);
        expect(keyRows(server.sqlitePath, closed.current.keyId)).toBe(1);

        await clock.advance(29 * DAY_MS);
        expect(
          (await runJob(server, "credential-cleanup", signal)).outcome,
        ).toBe("succeeded");
        expect(keyRows(server.sqlitePath, open.current.keyId)).toBe(0);
        expect(keyRows(server.sqlitePath, closed.current.keyId)).toBe(0);

        const next = await open.current.remint();
        const id = expectStored(
          await send(server.apiUrl, open.path, "after-purge"),
        );
        const registered = await next.client.registerConnector({
          name: "Successor",
        });
        expect(registered.status, JSON.stringify(registered.error)).toBe(201);
        expect(
          (await rows(next.client, registered.data.id)).map((row) => row.id),
        ).toEqual([id]);

        const missing = await send(server.apiUrl, closed.path, "no-successor");
        expect(missing.status).toBe(404);
        expect(codeOf(missing)).toBe("not_found");
        const later = await closed.current.remint();
        const none = await later.client.registerConnector({ name: "None" });
        expect(none.status, JSON.stringify(none.error)).toBe(201);
        expect(await rows(later.client, none.data.id)).toEqual([]);
      } finally {
        await server.stop();
      }
    },
    4 * FRESH_SERVER_TIMEOUT_MS,
  );
});
