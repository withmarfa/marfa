import { randomUUID } from "node:crypto";
import { existsSync, rmSync } from "node:fs";
import { dirname, join } from "node:path";
import { gunzipSync } from "node:zlib";
import { afterAll, beforeAll, describe, expect, it } from "vitest";
import { MarfaClient } from "../../client/api.js";
import { listEntries } from "../../utils/archive.js";
import { attentionOf, ownerOf, textUnder } from "../../utils/backups.js";
import {
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  serverOutput,
  type FreshServer,
} from "../../utils/fresh-server.js";
import {
  arriveAt,
  granted,
  runProvider,
  type Answer,
  type Asked,
  type Provider,
} from "../../utils/oauth-provider.js";
import { expectMatchesSchema } from "../../utils/openapi.js";
import {
  connectorBundle,
  connectorKey,
  connectorSection,
  fresh,
  linkedHost,
  ownerKey,
  type LinkedHost,
} from "../../utils/plugin-connector.js";
import {
  CALLBACK,
  connect,
  issuerOrigin,
  registerApp,
  signIn,
} from "../../utils/signed-in.js";
import { tempFolder } from "../../utils/temp-folder.js";

// Boots a server of its own: the file moves its clock. A `sign-in-provider` fault points the token address at a provider this file runs, so nothing leaves the machine.

let server: FreshServer;
let owner: MarfaClient;
let host: LinkedHost;
let provider: Provider;
let issuer: string;

const DISK = {
  MARFA_OBJECT_STORE_BUCKET: "",
  MARFA_OBJECT_STORE_SECRET_ACCESS_KEY: "",
  MARFA_BACKUP_INTERVAL_SECONDS: "0",
};

const SCOPES = ["https://www.googleapis.com/auth/drive.readonly", "openid"];
const FIVE_MINUTES_MS = 5 * 60 * 1000;
const LIFE_SECONDS = 3599;

const SETTINGS = [
  { name: "client_id", label: "Client ID", kind: "text", required: true },
  {
    name: "client_secret",
    label: "Client secret",
    kind: "text",
    secret: true,
    required: true,
  },
  {
    name: "refresh_token",
    label: "Refresh token",
    kind: "text",
    secret: true,
    required: false,
  },
  {
    name: "spare",
    label: "Spare",
    kind: "text",
    secret: true,
    required: false,
  },
];

const SIGN_IN = {
  kind: "oauth2",
  provider: "google",
  scopes: SCOPES,
  client_id_setting: "client_id",
  client_secret_setting: "client_secret",
  token_setting: "refresh_token",
};

let issued = 0;

function refreshed(): Answer {
  issued += 1;
  return {
    status: 200,
    body: {
      access_token: `access-${String(issued)}-${randomUUID()}`,
      expires_in: LIFE_SECONDS,
      scope: SCOPES.join(" "),
      token_type: "Bearer",
    },
  };
}

let refresh: (asked: Asked) => Answer = refreshed;
const grants: Answer[] = [];

beforeAll(async () => {
  [server, provider] = await Promise.all([
    bootFreshServer("connector-access-token", DISK),
    runProvider(),
  ]);
  provider.answer = (asked) => {
    if (asked.form.get("grant_type") === "refresh_token") return refresh(asked);
    const answer = granted();
    grants.push(answer);
    return answer;
  };
  owner = (
    await ownerKey(server, [
      "schema.write",
      "connectors.manage",
      "keys.manage",
      "keys.mint",
      "backups.manage",
      "audit.read",
    ])
  ).client;
  host = await linkedHost(server, "access token host");
  issuer = await issuerOrigin(server);
  await server.setFault(`sign-in-provider=${provider.origin}`);
}, FRESH_SERVER_TIMEOUT_MS);

afterAll(async () => {
  await Promise.all([server?.stop(), provider?.close()]);
}, FRESH_SERVER_TIMEOUT_MS);

function signInBundle(
  prefix: string,
  signInSection: Record<string, unknown> | null = SIGN_IN,
): { name: string; bundle: Record<string, unknown> } {
  const name = `${prefix}-${fresh()}`;
  const root = name.replaceAll("-", "");
  const extra: Record<string, unknown> = { settings: SETTINGS };
  if (signInSection !== null) extra.sign_in = signInSection;
  return {
    name,
    bundle: connectorBundle(name, root, name, {
      connector: connectorSection(`${root}.entry`, name, extra),
    }),
  };
}

async function installed(prefix: string): Promise<{
  name: string;
  clientId: string;
  clientSecret: string;
}> {
  const { name, bundle } = signInBundle(prefix);
  const made = await owner.installPlugin(bundle);
  expect(made.status, JSON.stringify(made.error)).toBe(201);
  const clientId = `${fresh()}.apps.googleusercontent.com`;
  const clientSecret = `GOCSPX-${randomUUID()}`;
  const set = await owner.setConnectorSettings(name, {
    client_id: clientId,
    client_secret: clientSecret,
  });
  expect(set.status, JSON.stringify(set.error)).toBe(200);
  return { name, clientId, clientSecret };
}

type Arrived = Awaited<ReturnType<typeof arriveAt>>;

async function finishSignIn(name: string): Promise<string> {
  const start = await owner.startConnectorSignIn(name);
  expect(start.status, JSON.stringify(start.error)).toBe(201);
  const state = new URL(start.data.url as string).searchParams.get("state");
  const before = grants.length;
  const arrived: Arrived = await arriveAt(server.apiUrl, {
    state: state ?? "",
    code: `4/${randomUUID()}`,
  });
  expect(arrived.status, arrived.text.slice(0, 300)).toBe(200);
  expect(grants.length).toBe(before + 1);
  return (grants[before]!.body as { refresh_token: string }).refresh_token;
}

type Connector = {
  name: string;
  clientId: string;
  clientSecret: string;
  refresh: string;
  client: MarfaClient;
  key: string;
  id: string;
};

async function signedIn(prefix: string, finish = true): Promise<Connector> {
  const made = await installed(prefix);
  const refreshToken = finish ? await finishSignIn(made.name) : "";
  const assigned = await owner.assignConnector(made.name, host.id);
  expect(assigned.status, JSON.stringify(assigned.error)).toBe(200);
  const key = await connectorKey(server, host, made.name);
  const registered = await key.client.registerConnector({ name: made.name });
  expect(registered.status, JSON.stringify(registered.error)).toBe(201);
  return {
    ...made,
    refresh: refreshToken,
    client: key.client,
    key: key.key,
    id: registered.data.id,
  };
}

function refreshesFrom(from: number): Asked[] {
  return provider.asked
    .slice(from)
    .filter((asked) => asked.form.get("grant_type") === "refresh_token");
}

async function statusOf(name: string): Promise<Record<string, any>> {
  const read = await owner.getConnectorSignIn(name);
  expect(read.status, JSON.stringify(read.error)).toBe(200);
  return read.data;
}

// The stored refresh token is answered to no request, so the provider's next request shows it.
async function nextRefreshToken(
  connector: Pick<Connector, "client" | "id">,
): Promise<string> {
  const scripted = refresh;
  refresh = refreshed;
  const from = provider.asked.length;
  try {
    await server.advanceClock(LIFE_SECONDS * 1000);
    const answer = await connector.client.getConnectorAccessToken(connector.id);
    expect(answer.status, JSON.stringify(answer.error)).toBe(200);
  } finally {
    refresh = scripted;
  }
  const asked = refreshesFrom(from);
  expect(asked).toHaveLength(1);
  return asked[0]!.form.get("refresh_token") ?? "";
}

async function tokenEntries(name: string): Promise<Record<string, any>[]> {
  const audit = await owner.listAudit({ resource_id: name, limit: 200 });
  expect(audit.status, JSON.stringify(audit.error)).toBe(200);
  return (audit.data.data as unknown as Record<string, any>[]).filter((entry) =>
    (entry.action as string).startsWith("connector.token_refresh"),
  );
}

async function appClient(): Promise<MarfaClient> {
  const scope = "connectors.manage";
  const app = await registerApp(server, scope, { redirect_uris: [CALLBACK] });
  const tokens = await connect(
    server,
    issuer,
    await signIn(server, issuer),
    app,
    scope,
  );
  return new MarfaClient({
    baseUrl: server.apiUrl,
    apiKey: tokens.access_token!,
  });
}

function restore(): void {
  refresh = refreshed;
}

describe("an access token", () => {
  it("answers the connector's own key an access token made from the stored refresh token, the owner's client ID and secret, with its expiry and the provider's scopes", async () => {
    const connector = await signedIn("first");
    const from = provider.asked.length;
    const answer = await connector.client.getConnectorAccessToken(connector.id);
    expect(answer.status, JSON.stringify(answer.error)).toBe(200);
    expect(answer.headers.get("cache-control")).toMatch(/no-store/);
    await expectMatchesSchema(
      "POST",
      "/connectors/{id}/access-token",
      200,
      answer.data,
    );

    const asked = refreshesFrom(from);
    expect(asked).toHaveLength(1);
    expect(asked[0]!.method).toBe("POST");
    expect(asked[0]!.path).toBe("/token");
    expect(asked[0]!.contentType).toMatch(
      /^application\/x-www-form-urlencoded/,
    );
    expect(asked[0]!.form.get("refresh_token")).toBe(connector.refresh);
    expect(asked[0]!.form.get("client_id")).toBe(connector.clientId);
    expect(asked[0]!.form.get("client_secret")).toBe(connector.clientSecret);

    expect(answer.data.access_token).toMatch(/^access-\d+-/);
    expect(answer.data.scopes).toEqual(SCOPES);
    const left =
      Date.parse(answer.data.expires_at) - (Date.now() + server.clockOffsetMs);
    expect(left).toBeGreaterThan(FIVE_MINUTES_MS);
    expect(left).toBeLessThanOrEqual(LIFE_SECONDS * 1000 + 1000);
  });

  it("answers no scopes where the provider reports none", async () => {
    const connector = await signedIn("noscope");
    refresh = () => {
      const answer = refreshed();
      delete (answer.body as { scope?: string }).scope;
      return answer;
    };
    try {
      const answer = await connector.client.getConnectorAccessToken(
        connector.id,
      );
      expect(answer.status, JSON.stringify(answer.error)).toBe(200);
      expect(answer.data.scopes).toEqual([]);
    } finally {
      restore();
    }
  });

  it("reuses the token it holds while it has more than five minutes left, and refreshes once it has five minutes or less", async () => {
    const connector = await signedIn("reuse");
    const from = provider.asked.length;
    const first = await connector.client.getConnectorAccessToken(connector.id);
    expect(first.status, JSON.stringify(first.error)).toBe(200);
    const again = await connector.client.getConnectorAccessToken(connector.id);
    expect(again.data).toEqual(first.data);
    expect(refreshesFrom(from)).toHaveLength(1);

    await server.advanceClock((LIFE_SECONDS - 600) * 1000);
    const later = await connector.client.getConnectorAccessToken(connector.id);
    expect(later.data).toEqual(first.data);
    expect(refreshesFrom(from)).toHaveLength(1);

    await server.advanceClock(400 * 1000);
    const renewed = await connector.client.getConnectorAccessToken(
      connector.id,
    );
    expect(renewed.status, JSON.stringify(renewed.error)).toBe(200);
    expect(renewed.data.access_token).not.toBe(first.data.access_token);
    expect(refreshesFrom(from)).toHaveLength(2);
    expect(
      Date.parse(renewed.data.expires_at) - (Date.now() + server.clockOffsetMs),
    ).toBeGreaterThan(FIVE_MINUTES_MS);
  });

  it("makes one refresh for callers of one plugin that arrive together, and answers each the same token", async () => {
    const connector = await signedIn("together");
    const from = provider.asked.length;
    refresh = () => ({ ...refreshed(), delayMs: 800 });
    try {
      const answers = await Promise.all(
        Array.from({ length: 6 }, () =>
          connector.client.getConnectorAccessToken(connector.id),
        ),
      );
      for (const answer of answers) {
        expect(answer.status, JSON.stringify(answer.error)).toBe(200);
      }
      expect(
        new Set(answers.map((answer) => answer.data.access_token)).size,
      ).toBe(1);
      expect(refreshesFrom(from)).toHaveLength(1);
    } finally {
      restore();
    }
  });

  it("stores a refresh token the provider answers, audits the refresh by its word, and uses the new token for the next refresh", async () => {
    const connector = await signedIn("rotated");
    const rotated = `1//rotated-${randomUUID()}`;
    refresh = () => {
      const answer = refreshed();
      (answer.body as Record<string, unknown>).refresh_token = rotated;
      return answer;
    };
    const from = provider.asked.length;
    try {
      const first = await connector.client.getConnectorAccessToken(
        connector.id,
      );
      expect(first.status, JSON.stringify(first.error)).toBe(200);

      const held = await connector.client.getConnectorAccessToken(connector.id);
      expect(held.data).toEqual(first.data);
      expect(refreshesFrom(from)).toHaveLength(1);

      await server.advanceClock(LIFE_SECONDS * 1000);
      const next = await connector.client.getConnectorAccessToken(connector.id);
      expect(next.status, JSON.stringify(next.error)).toBe(200);
      const asked = refreshesFrom(from);
      expect(asked).toHaveLength(2);
      expect(asked[0]!.form.get("refresh_token")).toBe(connector.refresh);
      expect(asked[1]!.form.get("refresh_token")).toBe(rotated);
    } finally {
      restore();
    }
    const entries = await tokenEntries(connector.name);
    expect(entries.map((entry) => entry.action)).toEqual([
      "connector.token_refreshed",
      "connector.token_refreshed",
    ]);
    expect(entries.map((entry) => entry.details.outcome)).toEqual([
      "refreshed",
      "rotated",
    ]);
  });

  it("answers 503 changed_since_start to a refresh that began before a new sign-in finished, storing, auditing and holding nothing it carried", async () => {
    const connector = await signedIn("stale");
    const older = `1//older-${randomUUID()}`;
    const from = provider.asked.length;
    let newer = "";
    refresh = () => {
      const answer = { ...refreshed(), delayMs: 1500 };
      (answer.body as Record<string, unknown>).refresh_token = older;
      return answer;
    };
    let late = "";
    try {
      const waiting = connector.client.getConnectorAccessToken(connector.id);
      await expect.poll(() => refreshesFrom(from).length).toBe(1);
      newer = await finishSignIn(connector.name);
      const answered = await waiting;
      expect(answered.status, JSON.stringify(answered.error)).toBe(503);
      expect(answered.error?.error.code).toBe("connector_sign_in_unavailable");
      expect(
        (answered.error?.error.details as { reason?: string }).reason,
      ).toBe("changed_since_start");
      expect(answered.headers.get("retry-after")).toBe("1");
      late = JSON.stringify(answered.error);

      // The witness: the late answer carried a refresh token to store.
      expect(older).not.toBe(newer);
      expect(await tokenEntries(connector.name)).toEqual([]);
    } finally {
      restore();
    }
    expect(late).not.toContain("access-");
    const next = await connector.client.getConnectorAccessToken(connector.id);
    expect(next.status, JSON.stringify(next.error)).toBe(200);
    const asked = refreshesFrom(from);
    expect(asked).toHaveLength(2);
    expect(asked[1]!.form.get("refresh_token")).toBe(newer);
    expect(
      (await tokenEntries(connector.name)).map(
        (entry) => entry.details.outcome,
      ),
    ).toEqual(["refreshed"]);
  });

  it("holds nothing for a sign-in whose client secret changed, and refreshes with the new one", async () => {
    const connector = await signedIn("secret");
    const first = await connector.client.getConnectorAccessToken(connector.id);
    expect(first.status, JSON.stringify(first.error)).toBe(200);
    const from = provider.asked.length;
    const changed = `GOCSPX-${randomUUID()}`;
    const set = await owner.setConnectorSettings(connector.name, {
      client_secret: changed,
    });
    expect(set.status, JSON.stringify(set.error)).toBe(200);
    const next = await connector.client.getConnectorAccessToken(connector.id);
    expect(next.status, JSON.stringify(next.error)).toBe(200);
    expect(next.data.access_token).not.toBe(first.data.access_token);
    const asked = refreshesFrom(from);
    expect(asked).toHaveLength(1);
    expect(asked[0]!.form.get("client_secret")).toBe(changed);
  });
});

describe("a sign-in the provider refuses", () => {
  it("marks the sign-in as needing the owner when the provider answers invalid_grant, invalid_client or unauthorized_client, on its status and on the attention list, and asks the provider no more until a new sign-in finishes", async () => {
    for (const word of [
      "invalid_grant",
      "invalid_client",
      "unauthorized_client",
    ]) {
      const connector = await signedIn(`refused-${word.replace("_", "")}`);
      const from = provider.asked.length;
      const written = `written-by-the-provider-${randomUUID()}`;
      refresh = () => ({
        status: 400,
        body: { error: word, error_description: written },
      });
      try {
        const before = await attentionOf(server);
        expect(
          before.filter((concern) =>
            concern.reference.startsWith(`${connector.name}/`),
          ),
        ).toEqual([]);

        const refused = await connector.client.getConnectorAccessToken(
          connector.id,
        );
        expect(refused.status, JSON.stringify(refused.error)).toBe(409);
        expect(refused.error?.error.code).toBe("connector_sign_in_required");
        expect(
          (refused.error?.error.details as { reason?: string }).reason,
        ).toBe(word);
        expect(JSON.stringify(refused.error)).not.toContain(written);
        expect(refreshesFrom(from)).toHaveLength(1);

        const status = await statusOf(connector.name);
        expect(status.refused_reason).toBe(word);
        expect(typeof status.refused_at).toBe("string");
        await expectMatchesSchema(
          "GET",
          "/plugins/{name}/connector/sign-in",
          200,
          status,
        );
        const concerns = (await attentionOf(server)).filter(
          (concern) =>
            concern.reference === `${connector.name}/connector/sign-in`,
        );
        expect(concerns).toHaveLength(1);
        expect(concerns[0]!.kind).toBe("setting");
        expect(JSON.stringify(concerns)).not.toContain(written);

        const again = await connector.client.getConnectorAccessToken(
          connector.id,
        );
        expect(again.status).toBe(409);
        expect(again.error?.error.code).toBe("connector_sign_in_required");
        await server.advanceClock(2 * 60 * 60 * 1000);
        const later = await connector.client.getConnectorAccessToken(
          connector.id,
        );
        expect(later.status).toBe(409);
        expect(refreshesFrom(from)).toHaveLength(1);

        const entries = await tokenEntries(connector.name);
        expect(entries.map((entry) => entry.action)).toEqual([
          "connector.token_refresh_failed",
        ]);
        expect(entries[0]!.details).toEqual({ outcome: word });
        expect(JSON.stringify(entries)).not.toContain(written);

        restore();
        await finishSignIn(connector.name);
        const cleared = await statusOf(connector.name);
        expect(cleared.refused_reason).toBeNull();
        expect(cleared.refused_at).toBeNull();
        expect(
          (await attentionOf(server)).filter(
            (concern) =>
              concern.reference === `${connector.name}/connector/sign-in`,
          ),
        ).toEqual([]);
        const renewed = await connector.client.getConnectorAccessToken(
          connector.id,
        );
        expect(renewed.status, JSON.stringify(renewed.error)).toBe(200);
        expect(refreshesFrom(from)).toHaveLength(2);
      } finally {
        restore();
      }
    }
  });

  it("answers a refusal that waited behind a refresh the provider refused without asking the provider again", async () => {
    const connector = await signedIn("queued");
    const from = provider.asked.length;
    refresh = () => ({
      status: 400,
      body: { error: "invalid_grant" },
      delayMs: 600,
    });
    try {
      const answers = await Promise.all(
        Array.from({ length: 4 }, () =>
          connector.client.getConnectorAccessToken(connector.id),
        ),
      );
      for (const answer of answers) {
        expect(answer.status, JSON.stringify(answer.error)).toBe(409);
        expect(answer.error?.error.code).toBe("connector_sign_in_required");
      }
      expect(refreshesFrom(from)).toHaveLength(1);
    } finally {
      restore();
    }
  });
});

describe("a provider that does not give a token", () => {
  it("answers 503 connector_sign_in_unavailable with Retry-After for a provider that does not answer in time, marks nothing, and does not ask again within its short wait", async () => {
    const connector = await signedIn("slow");
    const from = provider.asked.length;
    await server.setFault("sign-in-deadline=500");
    refresh = () => ({ ...refreshed(), delayMs: 5000 });
    try {
      const began = Date.now();
      const slow = await connector.client.getConnectorAccessToken(connector.id);
      expect(Date.now() - began).toBeLessThan(4000);
      expect(slow.status, JSON.stringify(slow.error)).toBe(503);
      expect(slow.error?.error.code).toBe("connector_sign_in_unavailable");
      expect((slow.error?.error.details as { reason?: string }).reason).toBe(
        "timeout",
      );
      const wait = Number(slow.headers.get("retry-after"));
      expect(wait).toBeGreaterThanOrEqual(1);
      expect(wait).toBeLessThanOrEqual(60);

      const status = await statusOf(connector.name);
      expect(status.refused_reason).toBeNull();
      expect(
        (await attentionOf(server)).filter((concern) =>
          concern.reference.startsWith(`${connector.name}/`),
        ),
      ).toEqual([]);

      const waiting = await connector.client.getConnectorAccessToken(
        connector.id,
      );
      expect(waiting.status).toBe(503);
      expect(refreshesFrom(from)).toHaveLength(1);

      restore();
      await server.clearFault("sign-in-deadline");
      await server.advanceClock(2 * 60 * 1000);
      const after = await connector.client.getConnectorAccessToken(
        connector.id,
      );
      expect(after.status, JSON.stringify(after.error)).toBe(200);
      expect(refreshesFrom(from)).toHaveLength(2);
      expect(await tokenEntries(connector.name)).toHaveLength(1);
    } finally {
      restore();
      await server.clearFault("sign-in-deadline");
      await server.setFault(`sign-in-provider=${provider.origin}`);
    }
  });

  it("answers 503 for a provider that answers 5xx or an error that is not the owner's, with its outcome word, and marks nothing", async () => {
    const cases: [Answer, string][] = [
      [
        { status: 503, body: { error: "temporarily_unavailable" } },
        "status_503",
      ],
      [{ status: 500, body: "not an object" }, "status_500"],
      [{ status: 200, body: "not an object" }, "unreadable_answer"],
      [{ status: 400, body: { error: "invalid_request" } }, "invalid_request"],
      [
        { status: 200, body: { expires_in: LIFE_SECONDS } },
        "unreadable_answer",
      ],
      [
        { status: 200, body: { access_token: "a", expires_in: 5 } },
        "unreadable_answer",
      ],
    ];
    for (const [answer, word] of cases) {
      const connector = await signedIn("failing");
      refresh = () => answer;
      try {
        const failed = await connector.client.getConnectorAccessToken(
          connector.id,
        );
        expect(failed.status, JSON.stringify(failed.error)).toBe(503);
        expect(failed.error?.error.code).toBe("connector_sign_in_unavailable");
        expect(
          (failed.error?.error.details as { reason?: string }).reason,
        ).toBe(word);
        expect((await statusOf(connector.name)).refused_reason).toBeNull();
        expect(await tokenEntries(connector.name)).toEqual([]);
      } finally {
        restore();
      }
    }
  });

  it("answers 503 unreadable_answer to an answer with five minutes or less of life left when it arrives, counted from when the server asked, and answers one with more", async () => {
    const answers: [string, number, number][] = [
      ["a life of exactly five minutes", 300, 0],
      ["a life that a slow answer spent", 302, 2500],
    ];
    for (const [what, seconds, delayMs] of answers) {
      const connector = await signedIn("short");
      refresh = () => {
        const answer = { ...refreshed(), delayMs };
        (answer.body as Record<string, unknown>).expires_in = seconds;
        return answer;
      };
      try {
        const failed = await connector.client.getConnectorAccessToken(
          connector.id,
        );
        expect(failed.status, `${what}: ${JSON.stringify(failed.error)}`).toBe(
          503,
        );
        expect(failed.error?.error.code).toBe("connector_sign_in_unavailable");
        expect(
          (failed.error?.error.details as { reason?: string }).reason,
        ).toBe("unreadable_answer");
        expect(JSON.stringify(failed.error)).not.toContain("access-");
        expect(await tokenEntries(connector.name)).toEqual([]);
      } finally {
        restore();
      }
    }

    // The witness: the same life without the delay is answered, with more than five minutes.
    const connector = await signedIn("short-witness");
    refresh = () => {
      const answer = refreshed();
      (answer.body as Record<string, unknown>).expires_in = 302;
      return answer;
    };
    try {
      const answered = await connector.client.getConnectorAccessToken(
        connector.id,
      );
      expect(answered.status, JSON.stringify(answered.error)).toBe(200);
      expect(
        Date.parse(answered.data.expires_at) -
          (Date.now() + server.clockOffsetMs),
      ).toBeGreaterThan(FIVE_MINUTES_MS);
    } finally {
      restore();
    }
  });

  it("keeps the refresh token a provider rotated in an answer it refuses for its life, and asks with it after the wait", async () => {
    const lives: [string, number][] = [
      ["a life of exactly five minutes", 300],
      ["a life under five minutes", 200],
    ];
    for (const [what, seconds] of lives) {
      const connector = await signedIn("short-rotated");
      const from = provider.asked.length;
      const rotated = `1//rotated-${randomUUID()}`;
      refresh = () => {
        const answer = refreshed();
        const body = answer.body as Record<string, unknown>;
        body.expires_in = seconds;
        body.refresh_token = rotated;
        return answer;
      };
      try {
        const failed = await connector.client.getConnectorAccessToken(
          connector.id,
        );
        expect(failed.status, `${what}: ${JSON.stringify(failed.error)}`).toBe(
          503,
        );
        expect(
          (failed.error?.error.details as { reason?: string }).reason,
        ).toBe("unreadable_answer");
        expect(JSON.stringify(failed.error)).not.toContain("access-");
        expect(rotated).not.toBe(connector.refresh);
        expect(await tokenEntries(connector.name)).toEqual([]);
      } finally {
        restore();
      }
      await server.advanceClock(2 * 60 * 1000);
      const next = await connector.client.getConnectorAccessToken(connector.id);
      expect(next.status, `${what}: ${JSON.stringify(next.error)}`).toBe(200);
      const asked = refreshesFrom(from);
      expect(asked).toHaveLength(2);
      expect(asked[1]!.form.get("refresh_token")).toBe(rotated);
    }
  });

  it("answers 503 unreadable_answer to a refresh whose new refresh token the setting does not take, holding and auditing nothing, and answers one it takes", async () => {
    const taken = `1//rotated-${randomUUID()}`;
    const untaken: [string, string][] = [
      ["a token with white space before it", ` 1//padded-${randomUUID()}`],
      ["a token with white space after it", `1//padded-${randomUUID()}\n`],
    ];
    for (const [what, rotated] of [...untaken, ["a token it takes", taken]]) {
      const connector = await signedIn("rotated-refused");
      const from = provider.asked.length;
      refresh = () => {
        const answer = refreshed();
        (answer.body as Record<string, unknown>).refresh_token = rotated;
        return answer;
      };
      try {
        const answered = await connector.client.getConnectorAccessToken(
          connector.id,
        );
        if (rotated === taken) {
          // The witness: the same answer with a token the setting takes is stored, audited and answered.
          expect(answered.status, JSON.stringify(answered.error)).toBe(200);
          expect(
            (await tokenEntries(connector.name)).map(
              (entry) => entry.details.outcome,
            ),
          ).toEqual(["rotated"]);
          expect(await nextRefreshToken(connector), what).toBe(rotated);
          continue;
        }
        expect(
          answered.status,
          `${what}: ${JSON.stringify(answered.error)}`,
        ).toBe(503);
        expect(answered.error?.error.code).toBe(
          "connector_sign_in_unavailable",
        );
        expect(
          (answered.error?.error.details as { reason?: string }).reason,
        ).toBe("unreadable_answer");
        expect(JSON.stringify(answered.error)).not.toContain("access-");
        expect(await tokenEntries(connector.name), what).toEqual([]);
      } finally {
        restore();
      }
      await server.advanceClock(2 * 60 * 1000);
      const next = await connector.client.getConnectorAccessToken(connector.id);
      expect(next.status, `${what}: ${JSON.stringify(next.error)}`).toBe(200);
      const asked = refreshesFrom(from);
      expect(asked, what).toHaveLength(2);
      expect(asked[1]!.form.get("refresh_token"), what).toBe(connector.refresh);
    }
  });

  it("answers 503 for a provider nothing answers at, and marks nothing", async () => {
    const connector = await signedIn("nowhere");
    await server.setFault("sign-in-provider=http://127.0.0.1:9");
    try {
      const failed = await connector.client.getConnectorAccessToken(
        connector.id,
      );
      expect(failed.status, JSON.stringify(failed.error)).toBe(503);
      expect((failed.error?.error.details as { reason?: string }).reason).toBe(
        "unreachable",
      );
      expect((await statusOf(connector.name)).refused_reason).toBeNull();
    } finally {
      await server.setFault(`sign-in-provider=${provider.origin}`);
    }
  });
});

describe("who may ask, and for what", () => {
  it("asks the provider nothing for a connector the owner has not signed in, answers 409 for one that declares no sign-in or lacks a client setting, and asks once the owner signs in", async () => {
    const from = provider.asked.length;
    const none = await signedIn("unsigned", false);
    const notSigned = await none.client.getConnectorAccessToken(none.id);
    expect(notSigned.status, JSON.stringify(notSigned.error)).toBe(409);
    expect(notSigned.error?.error.code).toBe("connector_not_signed_in");
    expect(provider.asked.length).toBe(from);

    // The witness: the same connector asks the provider once it is signed in.
    await finishSignIn(none.name);
    const afterSignIn = provider.asked.length;
    const signed = await none.client.getConnectorAccessToken(none.id);
    expect(signed.status, JSON.stringify(signed.error)).toBe(200);
    expect(refreshesFrom(afterSignIn)).toHaveLength(1);

    const cleared = await owner.setConnectorSettings(none.name, {
      client_id: null,
    });
    expect(cleared.status, JSON.stringify(cleared.error)).toBe(200);
    const missing = await none.client.getConnectorAccessToken(none.id);
    expect(missing.status, JSON.stringify(missing.error)).toBe(409);
    expect(missing.error?.error.code).toBe(
      "connector_sign_in_settings_missing",
    );
    expect(missing.error?.error.details).toEqual({ settings: ["client_id"] });

    const { name, bundle } = signInBundle("plain", null);
    const made = await owner.installPlugin(bundle);
    expect(made.status, JSON.stringify(made.error)).toBe(201);
    expect((await owner.assignConnector(name, host.id)).status).toBe(200);
    const key = await connectorKey(server, host, name);
    const registered = await key.client.registerConnector({ name });
    expect(registered.status, JSON.stringify(registered.error)).toBe(201);
    const plain = await key.client.getConnectorAccessToken(registered.data.id);
    expect(plain.status, JSON.stringify(plain.error)).toBe(409);
    expect(plain.error?.error.code).toBe("connector_sign_in_not_declared");
    expect(refreshesFrom(afterSignIn)).toHaveLength(1);
  });

  it("answers 403 forbidden to the owner, an app, the private socket and another connector's key, 401 to the host's key, 404 to an ID no connector has, and asks the provider nothing for them", async () => {
    const connector = await signedIn("judged");
    const other = await signedIn("other");
    const app = await appClient();
    const from = provider.asked.length;

    const refused = [
      ["another connector's key", other.client],
      ["the owner's key", owner],
      ["an app's token", app],
      ["the private socket", ownerOf(server)],
    ] as const;
    for (const [who, client] of refused) {
      const answer = await client.getConnectorAccessToken(connector.id);
      expect(answer.status, `${who}: ${JSON.stringify(answer.error)}`).toBe(
        403,
      );
      expect(answer.error?.error.code).toBe("forbidden");
    }
    const byHost = await host.client.getConnectorAccessToken(connector.id);
    expect(byHost.status, JSON.stringify(byHost.error)).toBe(401);
    const unknown =
      await connector.client.getConnectorAccessToken(randomUUID());
    expect(unknown.status, JSON.stringify(unknown.error)).toBe(404);
    expect(unknown.error?.error.code).toBe("connector_not_found");
    expect(provider.asked.length).toBe(from);

    // The witness: the registration's own key gets its token.
    const own = await connector.client.getConnectorAccessToken(connector.id);
    expect(own.status, JSON.stringify(own.error)).toBe(200);
    expect(refreshesFrom(from)).toHaveLength(1);
  });

  it("refuses a key that is revoked, drops what a removed plugin held, and gives a plugin installed again under its name no token until its owner signs in", async () => {
    const connector = await signedIn("removed");
    const first = await connector.client.getConnectorAccessToken(connector.id);
    expect(first.status, JSON.stringify(first.error)).toBe(200);
    expect((await owner.removePlugin(connector.name)).status).toBe(200);
    const from = provider.asked.length;
    const gone = await connector.client.getConnectorAccessToken(connector.id);
    expect(gone.status, JSON.stringify(gone.error)).toBe(401);

    const again = signInBundle("removed").bundle;
    again.name = connector.name;
    const root = connector.name.replaceAll("-", "");
    again.types = [
      {
        id: `${root}.entry`,
        description: "An entry a service holds.",
        fields: { note: { type: "string" } },
      },
    ];
    again.connector = connectorSection(`${root}.entry`, connector.name, {
      settings: SETTINGS,
      sign_in: SIGN_IN,
    });
    const reinstalled = await owner.installPlugin(again);
    expect(reinstalled.status, JSON.stringify(reinstalled.error)).toBe(201);
    expect(
      (
        await owner.setConnectorSettings(connector.name, {
          client_id: connector.clientId,
          client_secret: connector.clientSecret,
        })
      ).status,
    ).toBe(200);
    expect((await owner.assignConnector(connector.name, host.id)).status).toBe(
      200,
    );
    const key = await connectorKey(server, host, connector.name);
    const registered = await key.client.registerConnector({
      name: connector.name,
    });
    expect(registered.status, JSON.stringify(registered.error)).toBe(201);
    const none = await key.client.getConnectorAccessToken(registered.data.id);
    expect(none.status, JSON.stringify(none.error)).toBe(409);
    expect(none.error?.error.code).toBe("connector_not_signed_in");
    expect(provider.asked.length).toBe(from);
  });
});

describe("a refresh that outlasts what it answers", () => {
  function slowRotation(rotated: string): void {
    refresh = () => {
      const answer = { ...refreshed(), delayMs: 1500 };
      (answer.body as Record<string, unknown>).refresh_token = rotated;
      return answer;
    };
  }

  it("answers 401 to a refresh whose plugin was removed while the provider answered, and stores, audits and holds nothing from it", async () => {
    const connector = await signedIn("outlived");
    const from = provider.asked.length;
    slowRotation(`1//rotated-${randomUUID()}`);
    try {
      const waiting = connector.client.getConnectorAccessToken(connector.id);
      await expect.poll(() => refreshesFrom(from).length).toBe(1);
      expect((await owner.removePlugin(connector.name)).status).toBe(200);
      const answered = await waiting;
      expect(answered.status, JSON.stringify(answered.error)).toBe(401);
      expect(JSON.stringify(answered.error)).not.toContain("access-");
      expect(await tokenEntries(connector.name)).toEqual([]);
    } finally {
      restore();
    }
  });

  it("answers 401 to a refresh whose key was replaced while the provider answered, keeping the refresh token it rotated and auditing and holding nothing, and answers the new key from that token", async () => {
    const connector = await signedIn("reminted");
    const from = provider.asked.length;
    const rotated = `1//rotated-${randomUUID()}`;
    slowRotation(rotated);
    try {
      const waiting = connector.client.getConnectorAccessToken(connector.id);
      await expect.poll(() => refreshesFrom(from).length).toBe(1);
      const replacement = await connectorKey(server, host, connector.name);
      const answered = await waiting;
      expect(answered.status, JSON.stringify(answered.error)).toBe(401);
      expect(JSON.stringify(answered.error)).not.toContain("access-");
      expect(await tokenEntries(connector.name)).toEqual([]);

      const registered = await replacement.client.registerConnector({
        name: connector.name,
      });
      expect(registered.status, JSON.stringify(registered.error)).toBe(200);
      // The witness: the answer carried a token that is not the one stored before it.
      expect(rotated).not.toBe(connector.refresh);

      const own = await replacement.client.getConnectorAccessToken(
        registered.data.id,
      );
      expect(own.status, JSON.stringify(own.error)).toBe(200);
      const asked = refreshesFrom(from);
      expect(asked).toHaveLength(2);
      expect(asked[0]!.form.get("refresh_token")).toBe(connector.refresh);
      expect(asked[1]!.form.get("refresh_token")).toBe(rotated);
      expect(
        (await tokenEntries(connector.name)).map(
          (entry) => entry.details.outcome,
        ),
      ).toEqual(["refreshed"]);
    } finally {
      restore();
    }
  });

  it("answers 404 connector_not_found to a refresh whose registration was deleted and made again under the same key, keeping the refresh token it rotated and auditing and holding nothing", async () => {
    const connector = await signedIn("remade");
    const from = provider.asked.length;
    const rotated = `1//rotated-${randomUUID()}`;
    slowRotation(rotated);
    try {
      const waiting = connector.client.getConnectorAccessToken(connector.id);
      await expect.poll(() => refreshesFrom(from).length).toBe(1);
      const deleted = await owner.deleteConnector(connector.id);
      expect(deleted.status, JSON.stringify(deleted.error)).toBe(200);
      const registered = await connector.client.registerConnector({
        name: connector.name,
      });
      expect(registered.status, JSON.stringify(registered.error)).toBe(201);
      expect(registered.data.id).not.toBe(connector.id);
      const answered = await waiting;
      expect(answered.status, JSON.stringify(answered.error)).toBe(404);
      expect(answered.error?.error.code).toBe("connector_not_found");
      expect(JSON.stringify(answered.error)).not.toContain("access-");
      expect(await tokenEntries(connector.name)).toEqual([]);
      expect(rotated).not.toBe(connector.refresh);

      const own = await connector.client.getConnectorAccessToken(
        registered.data.id,
      );
      expect(own.status, JSON.stringify(own.error)).toBe(200);
      expect(refreshesFrom(from)[1]!.form.get("refresh_token")).toBe(rotated);
    } finally {
      restore();
    }
  });

  it("answers 503 changed_since_start to a refresh whose newer version declares no sign-in, or names another token setting that holds the same refresh token, while the provider answers, storing, auditing and holding nothing it carried", async () => {
    for (const [prefix, signInSection] of [
      ["undeclared", null],
      ["moved", { ...SIGN_IN, token_setting: "spare" }],
    ] as const) {
      const connector = await signedIn(prefix);
      const same = await owner.setConnectorSettings(connector.name, {
        spare: connector.refresh,
      });
      expect(same.status, JSON.stringify(same.error)).toBe(200);
      const from = provider.asked.length;
      const rotated = `1//rotated-${randomUUID()}`;
      let release = () => {};
      const until = new Promise<void>((done) => (release = done));
      refresh = () => {
        const answer = refreshed();
        (answer.body as Record<string, unknown>).refresh_token = rotated;
        return { ...answer, until };
      };
      try {
        const waiting = connector.client.getConnectorAccessToken(connector.id);
        await expect.poll(() => refreshesFrom(from).length).toBe(1);
        const updated = await ownerOf(server).installPlugin(
          newerVersion(connector, signInSection),
        );
        expect(updated.status, JSON.stringify(updated.error)).toBe(200);
        release();
        const answered = await waiting;
        expect(answered.status, JSON.stringify(answered.error)).toBe(503);
        expect(answered.error?.error.details?.reason).toBe(
          "changed_since_start",
        );
      } finally {
        release();
        restore();
      }
      const own = await ownSettings(connector);
      expect(own.of("refresh_token"), prefix).toMatchObject(UNSET);
      expect(own.text, prefix).not.toContain(rotated);
      expect(await tokenEntries(connector.name), prefix).toEqual([]);
      if (signInSection !== null) {
        // The witness: the sign-in still answers, from the token its new setting holds.
        expect(await nextRefreshToken(connector)).toBe(connector.refresh);
      }
    }
  });

  it("answers 401 to a refresh the provider refused after its key was replaced, and still marks the sign-in it refused", async () => {
    const connector = await signedIn("refused-reminted");
    const from = provider.asked.length;
    refresh = () => ({
      status: 400,
      body: { error: "invalid_grant" },
      delayMs: 1500,
    });
    try {
      const waiting = connector.client.getConnectorAccessToken(connector.id);
      await expect.poll(() => refreshesFrom(from).length).toBe(1);
      const replacement = await connectorKey(server, host, connector.name);
      const answered = await waiting;
      expect(answered.status, JSON.stringify(answered.error)).toBe(401);
      expect(answered.error?.error.code).toBe("unauthorized");
      expect(JSON.stringify(answered.error)).not.toContain(connector.name);

      const status = await statusOf(connector.name);
      expect(status.refused_reason).toBe("invalid_grant");
      expect(
        (await tokenEntries(connector.name)).map((entry) => entry.action),
      ).toEqual(["connector.token_refresh_failed"]);
      const registered = await replacement.client.registerConnector({
        name: connector.name,
      });
      expect(registered.status, JSON.stringify(registered.error)).toBe(200);
      const next = await replacement.client.getConnectorAccessToken(
        registered.data.id,
      );
      expect(next.status, JSON.stringify(next.error)).toBe(409);
      expect(next.error?.error.code).toBe("connector_sign_in_required");
      expect(refreshesFrom(from)).toHaveLength(1);
    } finally {
      restore();
    }
  });

  it("answers 401 to a refresh the provider refused after its plugin was removed, and marks and audits nothing", async () => {
    const connector = await signedIn("refused-removed");
    const from = provider.asked.length;
    refresh = () => ({
      status: 400,
      body: { error: "invalid_grant" },
      delayMs: 1500,
    });
    try {
      const waiting = connector.client.getConnectorAccessToken(connector.id);
      await expect.poll(() => refreshesFrom(from).length).toBe(1);
      expect((await owner.removePlugin(connector.name)).status).toBe(200);
      const answered = await waiting;
      expect(answered.status, JSON.stringify(answered.error)).toBe(401);
      expect(await tokenEntries(connector.name)).toEqual([]);
    } finally {
      restore();
    }
  });

  it("answers 401 to a refresh whose key was replaced or plugin removed while the provider failed, whatever the provider answered", async () => {
    const failures: [string, Answer][] = [
      ["a server error", { status: 500, body: "not an object" }],
      [
        "an error that is not the owner's",
        { status: 400, body: { error: "invalid_request" } },
      ],
      ["an answer with no token", { status: 200, body: {} }],
    ];
    for (const [what, answer] of failures) {
      for (const end of ["replaced", "removed"]) {
        const connector = await signedIn(`failed-${end}`);
        const from = provider.asked.length;
        refresh = () => ({ ...answer, delayMs: 1200 });
        try {
          const waiting = connector.client.getConnectorAccessToken(
            connector.id,
          );
          await expect.poll(() => refreshesFrom(from).length).toBe(1);
          if (end === "replaced") {
            await connectorKey(server, host, connector.name);
          } else {
            expect((await owner.removePlugin(connector.name)).status).toBe(200);
          }
          const answered = await waiting;
          expect(
            answered.status,
            `${what}, ${end}: ${JSON.stringify(answered.error)}`,
          ).toBe(401);
        } finally {
          restore();
        }
      }
    }
  });

  it("answers 503 unreadable_answer to an answer whose life ran down while its write waited behind another, and answers one released at once", async ({
    signal,
  }) => {
    async function holdWriter(): Promise<() => Promise<void>> {
      await server.setFault("hold:bulk-page=2");
      const page = fetch(`${server.apiUrl}/items/bulk`, {
        method: "POST",
        headers: {
          Authorization: `Bearer ${server.workingKey}`,
          "Content-Type": "application/json",
        },
        body: JSON.stringify({
          mode: "upsert",
          atomic: true,
          items: Array.from({ length: 3 }, (_, i) => ({
            type: "core.note",
            source_id: `held-${randomUUID()}-${String(i)}`,
            properties: { title: "held", body: "held" },
          })),
        }),
      });
      await server.waitForHold("hold:bulk-page", signal);
      return async () => {
        await server.clearFault("hold:bulk-page");
        expect((await page).status).toBe(200);
      };
    }
    // Five minutes and ten seconds of life: more than five minutes on arrival, and less once
    // the held wait below has spent twelve.
    refresh = () => {
      const answer = refreshed();
      (answer.body as Record<string, unknown>).expires_in = 310;
      return answer;
    };
    try {
      const connector = await signedIn("queued-life");
      const release = await holdWriter();
      const waiting = connector.client.getConnectorAccessToken(connector.id);
      await server.waitForQueuedWrite("connector.token_refreshed", signal);
      // The wait is real time: the held writer stops the clock's own write too.
      await new Promise((resolve) => setTimeout(resolve, 12_000));
      await release();
      const answered = await waiting;
      expect(answered.status, JSON.stringify(answered.error)).toBe(503);
      expect(answered.error?.error.code).toBe("connector_sign_in_unavailable");
      expect(
        (answered.error?.error.details as { reason?: string }).reason,
      ).toBe("unreadable_answer");
      expect(JSON.stringify(answered.error)).not.toContain("access-");
      expect(await tokenEntries(connector.name)).toEqual([]);

      // The witness: the same answer released at once is answered.
      const witness = await signedIn("queued-life-witness");
      const releaseWitness = await holdWriter();
      const asking = witness.client.getConnectorAccessToken(witness.id);
      await server.waitForQueuedWrite("connector.token_refreshed", signal);
      await releaseWitness();
      const given = await asking;
      expect(given.status, JSON.stringify(given.error)).toBe(200);
      expect(
        Date.parse(given.data.expires_at) - (Date.now() + server.clockOffsetMs),
      ).toBeGreaterThan(FIVE_MINUTES_MS);
    } finally {
      restore();
      await server.clearFault("hold:bulk-page");
    }
  });
});

describe("what is never shown", () => {
  it("shows the access token nowhere but in its own answer: no other answer, audit entry, log line, archive or backup", async () => {
    const connector = await signedIn("shown");
    const rotated = `1//rotated-${randomUUID()}`;
    refresh = () => {
      const answer = refreshed();
      (answer.body as Record<string, unknown>).refresh_token = rotated;
      return answer;
    };
    let access = "";
    try {
      const answer = await connector.client.getConnectorAccessToken(
        connector.id,
      );
      expect(answer.status, JSON.stringify(answer.error)).toBe(200);
      access = answer.data.access_token as string;
    } finally {
      restore();
    }
    const written = `written-by-the-provider-${randomUUID()}`;
    const refused = await signedIn("shown-refused");
    refresh = () => ({
      status: 400,
      body: { error: "invalid_grant", error_description: written },
    });
    let refusal = "";
    try {
      refusal = JSON.stringify(
        (await refused.client.getConnectorAccessToken(refused.id)).error,
      );
    } finally {
      restore();
    }

    const seen: string[] = [refusal];
    const keep = (answer: { data?: unknown; error?: unknown }) =>
      seen.push(JSON.stringify(answer.data ?? answer.error));
    keep(await owner.getPlugin(connector.name));
    keep(await owner.listPlugins());
    keep(await owner.getConnectorSettings(connector.name));
    keep(await connector.client.readOwnConnectorSettings(connector.id));
    keep(await owner.getConnectorSignIn(connector.name));
    keep(await owner.getConnectorSignIn(refused.name));
    keep(await owner.getConnector(connector.id));
    keep(await owner.listAudit({ resource_id: connector.name, limit: 200 }));
    keep(await owner.listAudit({ resource_id: refused.name, limit: 200 }));
    seen.push(JSON.stringify(await attentionOf(server)));
    const archive = await owner.exportArchive({});
    expect(archive.status).toBe(200);
    const text = listEntries(archive.data)
      .map(({ body }) =>
        (body[0] === 0x1f && body[1] === 0x8b
          ? gunzipSync(body)
          : body
        ).toString("utf8"),
      )
      .join("\n");
    // The witness: the archive carries the plugin, and the provider was asked.
    expect(text).toContain(connector.name);
    expect(
      provider.asked.some(
        (asked) => asked.form.get("refresh_token") === connector.refresh,
      ),
    ).toBe(true);
    // The witness: the provider was sent the client secret, which no answer holds.
    expect(
      provider.asked.some(
        (asked) => asked.form.get("client_secret") === connector.clientSecret,
      ),
    ).toBe(true);
    const log = await serverOutput(server.stateDir);

    const folder = tempFolder("marfa-access-token-backups-");
    const local = ownerOf(server);
    const pointed = await local.patchConfig({ backup_path: folder });
    expect(pointed.status, JSON.stringify(pointed.error)).toBe(200);
    let backup = "";
    try {
      const run = await local.runBackup();
      expect(run.status, JSON.stringify(run.error)).toBe(200);
      backup = textUnder(folder);
    } finally {
      await local.patchConfig({ backup_path: null });
    }
    // The witness: the backup carries the plugin.
    expect(backup).toContain(connector.name);

    const hidden = {
      access,
      written,
      rotated,
      stored: connector.refresh,
      clientSecret: connector.clientSecret,
    };
    for (const [what, value] of Object.entries(hidden)) {
      for (const [index, shown] of seen.entries()) {
        expect(
          shown.includes(value),
          `${what} in answer ${String(index)}`,
        ).toBe(false);
      }
      expect(text.includes(value), `${what} in the archive`).toBe(false);
      expect(log.includes(value), `${what} in the log`).toBe(false);
      expect(backup.includes(value), `${what} in the backup`).toBe(false);
    }
    // The witness: the refresh stored the token, which the provider's next request carries.
    expect(await nextRefreshToken(connector)).toBe(rotated);
  });
});

function newerVersion(
  connector: Pick<Connector, "name">,
  signInSection: Record<string, unknown> | null,
  version = "1.1.0",
): Record<string, unknown> {
  const type = `${connector.name.replaceAll("-", "")}.entry`;
  const extra: Record<string, unknown> = { settings: SETTINGS };
  if (signInSection !== null) extra.sign_in = signInSection;
  return {
    ...connectorBundle(
      connector.name,
      type.replace(".entry", ""),
      connector.name,
    ),
    version,
    connector: connectorSection(type, connector.name, extra),
  };
}

async function ownSettings(
  connector: Pick<Connector, "client" | "id">,
): Promise<{ text: string; of: (name: string) => unknown }> {
  const read = await connector.client.readOwnConnectorSettings(connector.id);
  expect(read.status, JSON.stringify(read.error)).toBe(200);
  const settings = read.data.settings as Record<string, unknown>[];
  return {
    text: JSON.stringify(read.data),
    of: (name) => settings.find((entry) => entry.name === name),
  };
}

const WITHHELD = { value: null, set: true, unreadable: false };
const UNSET = { value: null, set: false, unreadable: false };

describe("a sign-in's secrets", () => {
  it("answers a signed-in connector's own key no refresh token and no client secret, set true beside every other secret opened, and still answers an access token", async () => {
    const connector = await signedIn("withheld");
    const spare = `spare-${randomUUID()}`;
    const stored = await owner.setConnectorSettings(connector.name, { spare });
    expect(stored.status, JSON.stringify(stored.error)).toBe(200);
    const read = await connector.client.readOwnConnectorSettings(connector.id);
    expect(read.status, JSON.stringify(read.error)).toBe(200);
    expect(read.data.missing).toEqual([]);
    const held = (name: string) =>
      (read.data.settings as Record<string, unknown>[]).find(
        (entry) => entry.name === name,
      );
    expect(held("refresh_token")).toMatchObject({
      value: null,
      set: true,
      unreadable: false,
    });
    expect(held("client_secret")).toMatchObject({
      value: null,
      set: true,
      unreadable: false,
    });
    expect(held("client_id")).toMatchObject({ value: connector.clientId });
    expect(held("spare")).toMatchObject({ value: spare, set: true });
    expect(JSON.stringify(read.data)).not.toContain(connector.refresh);
    expect(JSON.stringify(read.data)).not.toContain(connector.clientSecret);

    // The witness: the refresh token and the client secret, on a connector that declares no sign-in, are opened.
    const { name, bundle } = signInBundle("plain", null);
    const made = await owner.installPlugin(bundle);
    expect(made.status, JSON.stringify(made.error)).toBe(201);
    const secrets = {
      client_secret: `GOCSPX-${randomUUID()}`,
      refresh_token: `1//plain-${randomUUID()}`,
    };
    const filled = await owner.setConnectorSettings(name, {
      client_id: "plain",
      ...secrets,
    });
    expect(filled.status, JSON.stringify(filled.error)).toBe(200);
    const assigned = await owner.assignConnector(name, host.id);
    expect(assigned.status, JSON.stringify(assigned.error)).toBe(200);
    const key = await connectorKey(server, host, name);
    const registered = await key.client.registerConnector({ name });
    expect(registered.status, JSON.stringify(registered.error)).toBe(201);
    const plain = await key.client.readOwnConnectorSettings(registered.data.id);
    expect(plain.status, JSON.stringify(plain.error)).toBe(200);
    for (const [secret, value] of Object.entries(secrets)) {
      expect(
        (plain.data.settings as Record<string, unknown>[]).find(
          (entry) => entry.name === secret,
        ),
      ).toMatchObject({ value, set: true });
    }

    const answer = await connector.client.getConnectorAccessToken(connector.id);
    expect(answer.status, JSON.stringify(answer.error)).toBe(200);
    expect(answer.data.access_token).toMatch(/^access-\d+-/);
  });

  it("drops the grant when a newer version declares no sign-in, so the connector's settings answer it unset and the provider is asked nothing more", async () => {
    const connector = await signedIn("dropped");
    const first = await connector.client.getConnectorAccessToken(connector.id);
    expect(first.status, JSON.stringify(first.error)).toBe(200);
    const from = provider.asked.length;
    // A change to the sign-in needs a recent sign-in, which a key never has.
    const updated = await ownerOf(server).installPlugin(
      newerVersion(connector, null),
    );
    expect(updated.status, JSON.stringify(updated.error)).toBe(200);
    const read = await connector.client.readOwnConnectorSettings(connector.id);
    expect(read.status, JSON.stringify(read.error)).toBe(200);
    const token = (read.data.settings as Record<string, unknown>[]).find(
      (entry) => entry.name === "refresh_token",
    );
    expect(token).toMatchObject({ value: null, set: false });
    expect(JSON.stringify(read.data)).not.toContain(connector.refresh);
    const after = await connector.client.getConnectorAccessToken(connector.id);
    expect(after.status).toBe(409);
    expect(after.error?.error.code).toBe("connector_sign_in_not_declared");
    expect(provider.asked.length).toBe(from);
    const status = await owner.getConnectorSignIn(connector.name);
    expect(status.status).toBe(409);
    expect(status.error?.error.code).toBe("connector_sign_in_not_declared");
  });

  it("drops the grant when a newer version names another secret setting as the token setting, so the old one answers unset and no access token is issued", async () => {
    const connector = await signedIn("renamed");
    const first = await connector.client.getConnectorAccessToken(connector.id);
    expect(first.status, JSON.stringify(first.error)).toBe(200);
    const from = provider.asked.length;
    const updated = await ownerOf(server).installPlugin(
      newerVersion(connector, { ...SIGN_IN, token_setting: "spare" }),
    );
    expect(updated.status, JSON.stringify(updated.error)).toBe(200);
    const read = await connector.client.readOwnConnectorSettings(connector.id);
    expect(read.status, JSON.stringify(read.error)).toBe(200);
    expect(
      (read.data.settings as Record<string, unknown>[]).find(
        (entry) => entry.name === "refresh_token",
      ),
    ).toMatchObject({ set: false });
    expect(JSON.stringify(read.data)).not.toContain(connector.refresh);
    const after = await connector.client.getConnectorAccessToken(connector.id);
    expect(after.status).toBe(409);
    expect(after.error?.error.code).toBe("connector_not_signed_in");
    expect(provider.asked.length).toBe(from);
    expect((await statusOf(connector.name)).status).toBe("none");
  });

  it("drops the client secret when a newer version declares no sign-in, so the connector's settings answer it unset, where they withheld it before", async () => {
    const connector = await signedIn("secret-dropped");
    expect((await ownSettings(connector)).of("client_secret")).toMatchObject(
      WITHHELD,
    );
    const updated = await ownerOf(server).installPlugin(
      newerVersion(connector, null),
    );
    expect(updated.status, JSON.stringify(updated.error)).toBe(200);
    const after = await ownSettings(connector);
    expect(after.of("client_secret")).toMatchObject(UNSET);
    expect(after.text).not.toContain(connector.clientSecret);
    // The witness: a value the sign-in's secrets do not include follows the update.
    expect(after.of("client_id")).toMatchObject({ value: connector.clientId });
  });

  it("drops the client secret when a newer version names another secret setting as the client secret setting, keeps the refresh token, and answers an access token once the owner sets the new one", async () => {
    const connector = await signedIn("secret-renamed");
    expect((await ownSettings(connector)).of("client_secret")).toMatchObject(
      WITHHELD,
    );
    const updated = await ownerOf(server).installPlugin(
      newerVersion(connector, { ...SIGN_IN, client_secret_setting: "spare" }),
    );
    expect(updated.status, JSON.stringify(updated.error)).toBe(200);
    const after = await ownSettings(connector);
    expect(after.of("client_secret")).toMatchObject(UNSET);
    expect(after.of("refresh_token")).toMatchObject(WITHHELD);
    expect(after.text).not.toContain(connector.clientSecret);
    const missing = await connector.client.getConnectorAccessToken(
      connector.id,
    );
    expect(missing.status).toBe(409);
    expect(missing.error?.error.code).toBe(
      "connector_sign_in_settings_missing",
    );
    expect(missing.error?.error.details).toEqual({ settings: ["spare"] });

    const set = await owner.setConnectorSettings(connector.name, {
      spare: `GOCSPX-${randomUUID()}`,
    });
    expect(set.status, JSON.stringify(set.error)).toBe(200);
    expect(await nextRefreshToken(connector)).toBe(connector.refresh);
  });

  it("drops the client secret and the refresh token when a newer version names each one's setting for the other, so both answer unset", async () => {
    const connector = await signedIn("swapped");
    const before = await ownSettings(connector);
    expect(before.of("client_secret")).toMatchObject(WITHHELD);
    expect(before.of("refresh_token")).toMatchObject(WITHHELD);
    const updated = await ownerOf(server).installPlugin(
      newerVersion(connector, {
        ...SIGN_IN,
        client_secret_setting: "refresh_token",
        token_setting: "client_secret",
      }),
    );
    expect(updated.status, JSON.stringify(updated.error)).toBe(200);
    const after = await ownSettings(connector);
    expect(after.of("client_secret")).toMatchObject(UNSET);
    expect(after.of("refresh_token")).toMatchObject(UNSET);
  });

  it("clears the provider's refusal when a newer version drops the grant, keeps it while the sign-in stays declared, and marks nothing for a refusal that arrives after the update", async () => {
    const concerned = async (name: string) =>
      (await attentionOf(server)).filter(
        (concern) => concern.reference === `${name}/connector/sign-in`,
      );
    for (const [prefix, signInSection, late] of [
      ["refused-undeclared", null, false],
      ["refused-moved", { ...SIGN_IN, token_setting: "spare" }, false],
      ["late-undeclared", null, true],
      ["late-moved", { ...SIGN_IN, token_setting: "spare" }, true],
    ] as const) {
      const connector = await signedIn(prefix);
      const from = provider.asked.length;
      let release = () => {};
      const until = new Promise<void>((done) => (release = done));
      refresh = () => ({
        status: 400,
        body: { error: "invalid_grant" },
        ...(late ? { until } : {}),
      });
      try {
        const asking = connector.client.getConnectorAccessToken(connector.id);
        await expect.poll(() => refreshesFrom(from).length).toBe(1);
        if (!late) {
          expect((await asking).status).toBe(409);
          const same = await owner.installPlugin(
            newerVersion(connector, SIGN_IN, "1.0.5"),
          );
          expect(same.status, JSON.stringify(same.error)).toBe(200);
          // The witness: a version that keeps the sign-in keeps its refusal.
          expect((await statusOf(connector.name)).refused_reason).toBe(
            "invalid_grant",
          );
          expect(await concerned(connector.name)).toHaveLength(1);
        }
        const updated = await ownerOf(server).installPlugin(
          newerVersion(connector, signInSection),
        );
        expect(updated.status, JSON.stringify(updated.error)).toBe(200);
        release();
        await asking;
        expect(await concerned(connector.name), prefix).toEqual([]);
        if (signInSection !== null) {
          expect(await statusOf(connector.name), prefix).toMatchObject({
            refused_reason: null,
            refused_at: null,
          });
        }
      } finally {
        release();
        restore();
      }
    }
  });

  it("answers the sign-in as none once the refresh token is cleared, where it was signed in", async () => {
    const connector = await signedIn("cleared-grant");
    expect((await statusOf(connector.name)).status).toBe("signed_in");
    const cleared = await owner.setConnectorSettings(connector.name, {
      refresh_token: null,
    });
    expect(cleared.status, JSON.stringify(cleared.error)).toBe(200);
    expect((await statusOf(connector.name)).status).toBe("none");
    const token = await connector.client.getConnectorAccessToken(connector.id);
    expect(token.status).toBe(409);
    expect(token.error?.error.code).toBe("connector_not_signed_in");
  });

  it("answers the sign-in as none once an update names another token setting, where it was signed in", async () => {
    const connector = await signedIn("renamed-status");
    expect((await statusOf(connector.name)).status).toBe("signed_in");
    const updated = await ownerOf(server).installPlugin(
      newerVersion(connector, { ...SIGN_IN, token_setting: "spare" }),
    );
    expect(updated.status, JSON.stringify(updated.error)).toBe(200);
    expect((await statusOf(connector.name)).status).toBe("none");
  });

  // A server of its own: losing the settings key leaves every secret on the shared server unreadable.
  it(
    "answers the sign-in as none once the server can no longer open the refresh token, where it was signed in and a restart alone kept it",
    async () => {
      const own = await bootFreshServer("connector-sign-in-unreadable", DISK);
      try {
        const { client: ownOwner, key: ownKey } = await ownerKey(own, [
          "schema.write",
          "connectors.manage",
        ]);
        // A restart moves the server to another port.
        const there = () =>
          new MarfaClient({ baseUrl: own.apiUrl, apiKey: ownKey });
        const { name, bundle } = signInBundle("unreadable");
        const made = await ownOwner.installPlugin(bundle);
        expect(made.status, JSON.stringify(made.error)).toBe(201);
        const set = await ownOwner.setConnectorSettings(name, {
          client_id: `${fresh()}.apps.googleusercontent.com`,
          client_secret: `GOCSPX-${randomUUID()}`,
        });
        expect(set.status, JSON.stringify(set.error)).toBe(200);
        await own.setFault(`sign-in-provider=${provider.origin}`);
        const start = await ownOwner.startConnectorSignIn(name);
        expect(start.status, JSON.stringify(start.error)).toBe(201);
        const arrived = await arriveAt(own.apiUrl, {
          state: new URL(start.data.url as string).searchParams.get("state")!,
          code: `4/${randomUUID()}`,
        });
        expect(arrived.status, arrived.text.slice(0, 300)).toBe(200);
        const statusThere = async (): Promise<unknown> => {
          const read = await there().getConnectorSignIn(name);
          expect(read.status, JSON.stringify(read.error)).toBe(200);
          return read.data.status;
        };
        expect(await statusThere()).toBe("signed_in");

        // The witness: a restart that keeps the settings key keeps the sign-in.
        await own.restart();
        expect(await statusThere()).toBe("signed_in");

        const key = join(dirname(own.sqlitePath), "marfa.settings.key");
        expect(existsSync(key)).toBe(true);
        await own.restart(() => rmSync(key));
        const settings = await there().getConnectorSettings(name);
        expect(settings.status, JSON.stringify(settings.error)).toBe(200);
        expect(
          (settings.data.settings as Record<string, unknown>[]).find(
            (entry) => entry.name === "refresh_token",
          ),
        ).toMatchObject({ set: false, unreadable: true });
        expect(await statusThere()).toBe("none");
      } finally {
        await own.stop();
      }
    },
    3 * FRESH_SERVER_TIMEOUT_MS,
  );

  it("keeps the grant and the client secret when a newer version keeps the sign-in and the settings it names", async () => {
    const connector = await signedIn("kept");
    const updated = await owner.installPlugin(newerVersion(connector, SIGN_IN));
    expect(updated.status, JSON.stringify(updated.error)).toBe(200);
    const after = await ownSettings(connector);
    expect(after.of("refresh_token")).toMatchObject(WITHHELD);
    expect(after.of("client_secret")).toMatchObject(WITHHELD);
    const from = provider.asked.length;
    expect(await nextRefreshToken(connector)).toBe(connector.refresh);
    expect(refreshesFrom(from)[0]!.form.get("client_secret")).toBe(
      connector.clientSecret,
    );
  });

  it("answers an access token after the server restarts, made from the refresh token the earlier run stored, with no new sign-in", async () => {
    const connector = await signedIn("restarted");
    const from = provider.asked.length;
    const first = await connector.client.getConnectorAccessToken(connector.id);
    expect(first.status, JSON.stringify(first.error)).toBe(200);
    await server.restart();
    await server.setFault(`sign-in-provider=${provider.origin}`);
    const again = new MarfaClient({
      baseUrl: server.apiUrl,
      apiKey: connector.key,
    });
    const after = await again.getConnectorAccessToken(connector.id);
    expect(after.status, JSON.stringify(after.error)).toBe(200);
    expect(after.data.access_token).not.toBe(first.data.access_token);

    // The witness: the restart dropped the held token, so the provider was asked again.
    const asked = refreshesFrom(from);
    expect(asked).toHaveLength(2);
    expect(asked[1]!.form.get("refresh_token")).toBe(connector.refresh);
  });
});
