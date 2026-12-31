import { afterAll, beforeAll, describe, expect, it } from "vitest";
import { MarfaClient } from "../../client/api.js";
import type { ApiResponse } from "../../client/types.js";
import {
  approvedApp,
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  type FreshServer,
} from "../../utils/fresh-server.js";
import { expectMatchesSchema } from "../../utils/openapi.js";
import {
  connectorBundle,
  connectorSection,
  fresh,
  ownerKey,
} from "../../utils/plugin-connector.js";

// The clock moves here, so this file owns its server.
let server: FreshServer;
let owner: MarfaClient;
let local: MarfaClient;
const MINUTE = 60 * 1000;
const CHALLENGE =
  'Bearer error="insufficient_user_authentication", max_age="900"';

const SETTINGS = [
  { name: "client_id", label: "Client ID", kind: "text", required: false },
  {
    name: "client_secret",
    label: "Client secret",
    kind: "text",
    secret: true,
    required: false,
  },
  {
    name: "refresh_token",
    label: "Refresh token",
    kind: "text",
    secret: true,
    required: false,
  },
  {
    name: "api_key",
    label: "API key",
    kind: "text",
    secret: true,
    required: false,
  },
];

const SIGN_IN = {
  kind: "oauth2",
  provider: "google",
  scopes: ["https://www.googleapis.com/auth/calendar.readonly"],
  client_id_setting: "client_id",
  client_secret_setting: "client_secret",
  token_setting: "refresh_token",
};

function code(version: string, digit: string) {
  return {
    url: `https://example.com/releases/v${version}/entries.connector.mjs`,
    sha256: digit.repeat(64),
    size: 4096,
  };
}

beforeAll(async () => {
  server = await bootFreshServer("plugin-code-step-up");
  // Schema checks read the served document. A file that boots its own server has no shared one.
  if (!process.env.MARFA_API_URL) {
    process.env.MARFA_API_URL = server.apiUrl;
  }
  owner = (await ownerKey(server, ["schema.write", "connectors.manage"]))
    .client;
  local = new MarfaClient({
    baseUrl: server.apiUrl,
    controlSocket: server.controlSocket,
  });
}, FRESH_SERVER_TIMEOUT_MS);

afterAll(async () => {
  await server?.stop();
}, FRESH_SERVER_TIMEOUT_MS);

type Plugin = {
  name: string;
  root: string;
  version: (
    version: string,
    extra?: Record<string, unknown>,
    fields?: Record<string, unknown>,
  ) => Record<string, unknown>;
};

function plugin(): Plugin {
  const part = fresh();
  const root = `codestep${part}`;
  const name = `code-step-${part}`;
  return {
    name,
    root,
    version: (version, extra = {}, fields = {}) =>
      connectorBundle(name, root, name, {
        version,
        connector: connectorSection(`${root}.entry`, name, {
          settings: SETTINGS,
          sign_in: SIGN_IN,
          code: code("1.0.0", "a"),
          ...extra,
        }),
        ...fields,
      }),
  };
}

async function installed(
  client: MarfaClient,
  bundle: Record<string, unknown>,
  status: number,
): Promise<void> {
  const answer = await client.installPlugin(bundle);
  expect(answer.status, JSON.stringify(answer.error)).toBe(status);
}

async function held(name: string): Promise<Record<string, unknown>> {
  const read = await owner.getPlugin(name);
  expect(read.status, JSON.stringify(read.error)).toBe(200);
  return read.data;
}

async function apiKeySet(name: string): Promise<boolean> {
  const read = await owner.getConnectorSettings(name);
  expect(read.status, JSON.stringify(read.error)).toBe(200);
  const entry = (read.data.settings as { name: string; set: boolean }[]).find(
    (setting) => setting.name === "api_key",
  );
  return entry!.set;
}

function expectKeyRefused(answer: ApiResponse<unknown>, what: string): void {
  expect(answer.status, `${what} ${JSON.stringify(answer.error)}`).toBe(403);
  expect(answer.headers.get("www-authenticate"), what).toBeNull();
  expect(answer.error?.error.code, what).toBe("app_sign_in_required");
}

function expectChallenged(answer: ApiResponse<unknown>, what: string): void {
  expect(answer.status, `${what} ${JSON.stringify(answer.error)}`).toBe(401);
  expect(answer.headers.get("www-authenticate"), what).toBe(CHALLENGE);
  expect(answer.error?.error.code, what).toBe(
    "insufficient_user_authentication",
  );
  expect(answer.error?.error.details, what).toEqual({ max_age: 900 });
}

describe("a key holding schema.write and connectors.manage", () => {
  it("is refused a newer version that changes its connector's code or sign-in with 403 app_sign_in_required, whether or not a secret is set, and writes nothing", async () => {
    const held1 = plugin();
    const first = held1.version("1.0.0");
    await installed(owner, first, 201);
    const set = await owner.setConnectorSettings(held1.name, {
      api_key: `key-${fresh()}`,
    });
    expect(set.status, JSON.stringify(set.error)).toBe(200);
    const before = await held(held1.name);

    const changes: [string, Record<string, unknown>][] = [
      ["another code", { code: code("1.1.0", "b") }],
      ["another digest at the same address", { code: code("1.0.0", "b") }],
      [
        "another size at the same digest",
        { code: { ...code("1.0.0", "a"), size: 8192 } },
      ],
      ["no code", { code: undefined }],
      [
        "another scope",
        { sign_in: { ...SIGN_IN, scopes: [...SIGN_IN.scopes, "openid"] } },
      ],
      ["no sign-in", { sign_in: undefined }],
      [
        "a new address with another scope",
        {
          code: code("1.1.0", "a"),
          sign_in: { ...SIGN_IN, scopes: [...SIGN_IN.scopes, "openid"] },
        },
      ],
    ];
    for (const [what, extra] of changes) {
      const refused = await owner.installPlugin(held1.version("1.1.0", extra));
      expectKeyRefused(refused, what);
      await expectMatchesSchema("POST", "/plugins", 403, refused.error);
      expect(await held(held1.name), what).toEqual(before);
      expect(await apiKeySet(held1.name), what).toBe(true);
    }

    const cleared = await owner.setConnectorSettings(held1.name, {
      api_key: null,
    });
    expect(cleared.status, JSON.stringify(cleared.error)).toBe(200);
    expect(await apiKeySet(held1.name)).toBe(false);
    const unset = await owner.installPlugin(
      held1.version("1.1.0", { code: code("1.1.0", "b") }),
    );
    expectKeyRefused(unset, "another code with no secret set");
    expect((await held(held1.name)).version).toBe("1.0.0");

    // The witness: the same version installs once a sign-in is not in question.
    await installed(
      local,
      held1.version("1.1.0", { code: code("1.1.0", "b") }),
      200,
    );
    expect((await held(held1.name)).version).toBe("1.1.0");

    const added = plugin();
    await installed(owner, added.version("1.0.0", { code: undefined }), 201);
    expectKeyRefused(
      await owner.installPlugin(added.version("1.1.0")),
      "a code where none was",
    );
    expect((await held(added.name)).connector).not.toHaveProperty("code");
  });

  it("takes a newer version that gives its connector's code a new address and keeps its digest, with no sign-in asked, and keeps each setting and secret", async () => {
    const moved = plugin();
    await installed(owner, moved.version("1.0.0"), 201);
    const set = await owner.setConnectorSettings(moved.name, {
      client_id: "kept-client",
      api_key: `key-${fresh()}`,
    });
    expect(set.status, JSON.stringify(set.error)).toBe(200);
    const before = await owner.getConnectorSettings(moved.name);

    const newer = await owner.installPlugin(
      moved.version("1.1.0", { code: code("1.1.0", "a") }),
    );
    expect(newer.status, JSON.stringify(newer.error)).toBe(200);
    expect(newer.data.outcome).toBe("updated");
    expect((await held(moved.name)).connector).toHaveProperty(
      "code",
      code("1.1.0", "a"),
    );
    const after = await owner.getConnectorSettings(moved.name);
    expect(after.data.settings).toEqual(before.data.settings);
    expect(await apiKeySet(moved.name)).toBe(true);
  });

  it("is refused other code for a connector after a version that leaves out its connector, or after its code was taken away", async () => {
    const gone = plugin();
    await installed(owner, gone.version("1.0.0"), 201);
    const set = await owner.setConnectorSettings(gone.name, {
      api_key: `key-${fresh()}`,
    });
    expect(set.status, JSON.stringify(set.error)).toBe(200);

    const without = await owner.installPlugin(
      gone.version("1.1.0", {}, { connector: undefined }),
    );
    expect(without.status, JSON.stringify(without.error)).toBe(409);
    expect(without.error?.error.code).toBe("plugin_narrows");

    // Only the owner can take the code away, so the key's next version still meets the check.
    await installed(local, gone.version("1.1.0", { code: undefined }), 200);
    for (const digit of ["b", "a"]) {
      expectKeyRefused(
        await owner.installPlugin(
          gone.version("1.2.0", { code: code("1.2.0", digit) }),
        ),
        `code ${digit} where the version installed has none`,
      );
    }
    expect((await held(gone.name)).version).toBe("1.1.0");
    expect(await apiKeySet(gone.name)).toBe(true);
  });

  it("installs a plugin with a connector, takes a newer version that keeps its connector's code and sign-in, and takes a version that adds a connector, with no sign-in asked", async () => {
    const kept = plugin();
    await installed(owner, kept.version("1.0.0"), 201);
    const set = await owner.setConnectorSettings(kept.name, {
      api_key: `key-${fresh()}`,
    });
    expect(set.status, JSON.stringify(set.error)).toBe(200);

    const first = kept.version("1.0.0") as { types: Record<string, any>[] };
    const types = first.types.map((type) => ({
      ...type,
      fields: { ...type.fields, summary: { type: "string" } },
    }));
    const newer = await owner.installPlugin(
      kept.version("1.1.0", {}, { types }),
    );
    expect(newer.status, JSON.stringify(newer.error)).toBe(200);
    expect(newer.data.outcome).toBe("updated");
    expect((await held(kept.name)).version).toBe("1.1.0");
    expect(await apiKeySet(kept.name)).toBe(true);

    // A plugin installed with no connector holds no setting, so a version that adds one is as a first install.
    const added = plugin();
    await installed(
      owner,
      added.version("1.0.0", {}, { connector: undefined }),
      201,
    );
    const withConnector = await owner.installPlugin(added.version("1.1.0"));
    expect(withConnector.status, JSON.stringify(withConnector.error)).toBe(200);
    expect(withConnector.data.outcome).toBe("updated");
    expect((await held(added.name)).connector).toBeTruthy();
  });
});

describe("an app's token holding schema.write and connectors.manage", () => {
  it("takes a newer version that changes its connector's code when its owner signed in within fifteen minutes, and is challenged with 401 insufficient_user_authentication and max_age once that was longer ago, writing nothing", async () => {
    const moved = plugin();
    // An app is approved for a type that exists.
    await installed(local, moved.version("1.0.0"), 201);
    const asked = [
      "schema.write",
      "connectors.manage",
      `${moved.root}.entry:write`,
    ];
    const { token } = await approvedApp(server, asked, asked.join(" "));
    const app = new MarfaClient({ baseUrl: server.apiUrl, apiKey: token });
    await installed(
      app,
      moved.version("1.1.0", { code: code("1.1.0", "b") }),
      200,
    );
    expect((await held(moved.name)).version).toBe("1.1.0");

    await server.advanceClock(16 * MINUTE);
    const before = await held(moved.name);
    const refused = await app.installPlugin(
      moved.version("1.2.0", { code: code("1.1.0", "c") }),
    );
    expectChallenged(refused, "another digest at the same address");
    await expectMatchesSchema("POST", "/plugins", 401, refused.error);
    expect(await held(moved.name)).toEqual(before);

    // The witness: the same token, now stale, still takes the same code at a new address.
    await installed(
      app,
      moved.version("1.2.0", { code: code("1.2.0", "b") }),
      200,
    );
  });
});

describe("the private socket", () => {
  it("takes a newer version that changes its connector's code or sign-in with no sign-in", async () => {
    const moved = plugin();
    await installed(local, moved.version("1.0.0"), 201);
    await server.advanceClock(16 * MINUTE);
    await installed(
      local,
      moved.version("1.1.0", { code: code("1.1.0", "b") }),
      200,
    );
    await installed(local, moved.version("1.2.0", { sign_in: undefined }), 200);
    const after = await held(moved.name);
    expect(after.version).toBe("1.2.0");
    expect(after.connector).not.toHaveProperty("sign_in");
  });
});
