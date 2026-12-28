import { randomUUID } from "node:crypto";
import { afterAll, beforeAll, describe, expect, it } from "vitest";
import { MarfaClient } from "../../client/api.js";
import {
  defaultSubmission,
  heldOn,
  offeredValues,
  readRows,
  visibleText,
} from "../../utils/approval-form.js";
import { checkDeviceCode } from "../../utils/device-check.js";
import {
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  type FreshServer,
} from "../../utils/fresh-server.js";
import {
  authorize,
  authorizeQuery,
  CALLBACK,
  connect,
  decide,
  issuerOrigin,
  pkce,
  registerApp,
  sentTo,
  signIn,
  token as exchange,
  type App,
} from "../../utils/signed-in.js";
import { collectUntil, withStream } from "../../utils/stream.js";

// Boots a server of its own: approval needs the instance's one owner.
let server: FreshServer;
let origin: string;
let cookie: string;
let owner: MarfaClient;
let note: string;

const DEVICE_GRANT = "urn:ietf:params:oauth:grant-type:device_code";
const CURSOR = "app.cursor";
const NOTES_APP = "notes-app";
const UNNAMEABLE = "my notes";

const as = (credential: string) =>
  new MarfaClient({ baseUrl: server.apiUrl, apiKey: credential });

beforeAll(async () => {
  server = await bootFreshServer("extension-scopes");
  origin = await issuerOrigin(server);
  cookie = await signIn(server, origin);
  owner = as(server.workingKey);
  note = await noteWith([CURSOR, NOTES_APP, UNNAMEABLE]);
}, 2 * FRESH_SERVER_TIMEOUT_MS);

afterAll(async () => {
  await server?.stop();
}, FRESH_SERVER_TIMEOUT_MS);

async function noteWith(namespaces: readonly string[]): Promise<string> {
  const made = await owner.createItem({
    type: "core.note",
    properties: { body: "carries details" },
  });
  expect(made.ok, JSON.stringify(made.error)).toBe(true);
  for (const namespace of namespaces) {
    const written = await owner.setItemExtension(
      made.data.item.id,
      encodeURIComponent(namespace),
      { kept: namespace },
    );
    expect(written.ok, JSON.stringify(written.error)).toBe(true);
  }
  return made.data.item.id;
}

async function signedIn(
  scope: string,
): Promise<{ app: App; client: MarfaClient; token: string; scope: string }> {
  const app = await registerApp(server, scope);
  const answer = await connect(server, origin, cookie, app, scope);
  return {
    app,
    client: as(answer.access_token!),
    token: answer.access_token!,
    scope: answer.scope!,
  };
}

async function consentScreen(
  app: App,
  scope: string,
  proof = pkce(),
): Promise<{ html: string; consent: URL }> {
  const landed = await sentTo(
    server,
    await authorize(server, authorizeQuery(app.clientId, scope, proof), cookie),
  );
  expect(landed?.pathname, String(landed)).toBe("/auth/consent");
  const page = await fetch(landed!, { headers: { cookie } });
  expect(page.status).toBe(200);
  return { html: await page.text(), consent: landed! };
}

async function devicePage(app: App, scope: string): Promise<string> {
  const issued = await fetch(`${server.apiUrl}/oauth/device-authorization`, {
    method: "POST",
    headers: { "content-type": "application/x-www-form-urlencoded" },
    body: new URLSearchParams({ client_id: app.clientId, scope }),
  });
  expect(issued.status).toBe(200);
  const { user_code } = (await issued.json()) as { user_code: string };
  await checkDeviceCode(server.apiUrl, origin, cookie, user_code);
  const page = await fetch(
    `${server.apiUrl}/auth/device/consent?user_code=${encodeURIComponent(user_code)}`,
    { headers: { cookie }, redirect: "manual" },
  );
  expect(page.status, page.headers.get("location") ?? "").toBe(200);
  return page.text();
}

async function bothPages(scope: string): Promise<[string, string][]> {
  const register = () =>
    registerApp(server, "core.note:read", {
      grant_types: ["authorization_code", "refresh_token", DEVICE_GRANT],
    });
  return [
    ["the consent screen", (await consentScreen(await register(), scope)).html],
    ["the device approval page", await devicePage(await register(), scope)],
  ];
}

function rowText(html: string, title: string): string {
  const row = readRows(html).find((one) => one.control.label === title);
  expect(row, `a row titled ${title}`).toBeDefined();
  return visibleText(row!.text);
}

function includedLines(html: string): [string | undefined, string][] {
  return readRows(html).flatMap(({ control, text }) =>
    (text.match(/(?:Included|Reading is included) in “[^.]*\./g) ?? []).map(
      (line): [string | undefined, string] => [control.label, line],
    ),
  );
}

async function namespacesRead(client: MarfaClient): Promise<string[]> {
  const listed = await client.listItemExtensions(note);
  expect(listed.status, JSON.stringify(listed.error)).toBe(200);
  return listed.data.data.map((one) => one.namespace);
}

async function narrow(app: App, scopes: string[]): Promise<void> {
  const headers = {
    authorization: `Bearer ${server.managementKey}`,
    "content-type": "application/json",
  };
  const grants = (await (
    await fetch(`${server.apiUrl}/grants`, { headers })
  ).json()) as { data: { id: string; client_id: string; scopes: string[] }[] };
  const grant = grants.data.find((one) => one.client_id === app.clientId)!;
  const narrowed = await fetch(`${server.apiUrl}/grants/${grant.id}`, {
    method: "PATCH",
    headers,
    body: JSON.stringify({ scopes, expected_scopes: grant.scopes }),
  });
  expect(narrowed.status, await narrowed.text()).toBe(200);
}

async function reachOf(token: string, signal: AbortSignal): Promise<string> {
  return withStream(
    server.apiUrl,
    token,
    {
      query: [
        ["edges", "all"],
        ["copy", "true"],
      ],
    },
    async (stream) => {
      const { events } = await collectUntil(
        stream,
        (frames) => frames.some((frame) => frame.event === "stream_live"),
        "the copy stream's live marker",
        signal,
      );
      const live = events.find((frame) => frame.event === "stream_live");
      return (live!.data as { reach: string }).reach;
    },
  );
}

const EVERY = "Details apps keep on your items";
const CURSOR_TITLE = "Details kept under app.cursor";
const LATER = "Covers what exists today, and anything added later";

describe("an extension scope on the approval pages", () => {
  it("offers the wildcard and a namespace by name on both pages, in words that never say extension", async () => {
    const scope =
      "extension.*:read extension.*:write extension.app.cursor:write";
    for (const [page, html] of await bothPages(scope)) {
      expect(offeredValues(html, "scopes").sort(), page).toEqual(
        scope.split(" ").sort(),
      );
      const every = rowText(html, EVERY);
      expect(every, page).toContain(
        "Read, change and delete details any app keeps on your items. Needs the same access to the item.",
      );
      expect(every, page).toContain(LATER);
      const cursor = rowText(html, CURSOR_TITLE);
      expect(cursor, page).toContain(
        "Read, change and delete details kept on your items under app.cursor, whoever added them. Needs the same access to the item.",
      );
      expect(cursor, page).not.toContain(LATER);
      const text = visibleText(html);
      expect(text, page).toContain(
        "Read and edit details apps keep on your items",
      );
      expect(text, page).toContain(
        "Read and edit details kept under app.cursor",
      );
      expect(text.toLowerCase(), page).not.toContain("extension");
    }
  });

  it("says of a read that it reads, on both pages", async () => {
    for (const [page, html] of await bothPages(
      "extension.*:read extension.app.cursor:read",
    )) {
      expect(rowText(html, EVERY), page).toContain(
        "Read details any app keeps on your items. Needs access to the item.",
      );
      expect(rowText(html, CURSOR_TITLE), page).toContain(
        "Read details kept on your items under app.cursor, whoever added them. Needs access to the item.",
      );
    }
  });

  it("says on a row another row covers at which of that row's choices it is included, for every kind of row, and not on one it does not cover", async () => {
    const titled = await owner.getType("core.note");
    expect(titled.ok, JSON.stringify(titled.error)).toBe(true);
    const about = (await owner.listEdgeTypes()).data.data.find(
      (one) => one.id === "about",
    );
    const noteTitle = String(titled.data.label);
    for (const [page, html] of await bothPages(
      "*:read *:write core.note:read core.note:write app.*:read edge.*:read " +
        "edge.about:read extension.*:read extension.app.cursor:write " +
        "metadata:read metadata:write metadata.types:read profile:read " +
        "profile.email:read",
    )) {
      expect(includedLines(html), page).toEqual([
        [
          noteTitle,
          "Included in “Your items” when that’s Read and Edit, and only reading when that’s Read Only.",
        ],
        [
          String(about?.label),
          "Included in “Links between items” when that’s Read Only.",
        ],
        [
          CURSOR_TITLE,
          `Reading is included in “${EVERY}” when that’s Read Only.`,
        ],
        [
          "Custom data types",
          "Included in “Definitions on your server” when that’s Read Only or Read and Edit.",
        ],
        ["Email address", "Included in “Your profile” when that’s Allow."],
      ]);
    }
    for (const [page, html] of await bothPages("*:read core.*:read"))
      expect(includedLines(html), page).toContainEqual([
        noteTitle,
        "Included in “Built-in types” when that’s Read Only.",
      ]);
  });

  it("says on the page of a sign-in for every scope only that reading the username is included in the profile, drawn once or again", async () => {
    const scope =
      "offline_access *:read *:write app.*:read app.*:write edge.*:read " +
      "edge.*:write extension.*:read extension.*:write metadata:read " +
      "metadata:write profile:read profile:write profile.username:write";
    const username = [
      [
        "Username",
        "Reading is included in “Your profile” when that’s Read Only or Read and Edit.",
      ],
    ];
    for (const [page, html] of await bothPages(scope)) {
      expect(includedLines(html), page).toEqual(username);
      const [path, link] = html.includes('name="user_code"')
        ? ["/auth/device/consent", "user_code"]
        : ["/auth/consent", "authorization_request"];
      const again = await fetch(`${server.apiUrl}${path}`, {
        method: "POST",
        headers: {
          cookie,
          origin,
          "content-type": "application/x-www-form-urlencoded",
        },
        body: new URLSearchParams([
          [link, defaultSubmission(html, link)[0] ?? ""],
          ["decision", "approve"],
          ["held", "other access"],
          ["scopes", "profile:write"],
        ]),
      });
      expect(again.status, page).toBe(409);
      expect(includedLines(await again.text()), page).toEqual(username);
    }

    const usernameWith = async (granted: string) => {
      const { token } = await signedIn(granted);
      const headers = {
        authorization: `Bearer ${token}`,
        "content-type": "application/json",
      };
      const read = await fetch(`${server.apiUrl}/profile`, { headers });
      const { username: held } = (await read.json()) as { username?: string };
      const written = await fetch(`${server.apiUrl}/profile`, {
        method: "PATCH",
        headers,
        body: JSON.stringify({ username: held }),
      });
      return { held, status: written.status };
    };
    const profileAlone = await usernameWith("profile:write");
    expect(profileAlone.held).toBeTruthy();
    expect(profileAlone.status).toBe(403);
    expect(
      (await usernameWith("profile:write profile.username:write")).status,
    ).toBe(200);
  });

  it("says that a row is included in a wider row already held at Read Only when that is set higher, and a token has it", async () => {
    const asked =
      "core.note:write extension.*:write extension.app.cursor:write";
    const app = await registerApp(server, asked);
    await connect(
      server,
      origin,
      cookie,
      app,
      "core.note:write extension.*:read",
    );
    const proof = pkce();
    const { html, consent } = await consentScreen(app, asked, proof);
    expect(includedLines(html)).toEqual([
      [CURSOR_TITLE, `Included in “${EVERY}” when that’s Read and Edit.`],
    ]);
    const sent = await decide(
      server,
      origin,
      cookie,
      consent,
      true,
      ["extension.*:write"],
      [],
      heldOn(html),
    );
    const answer = await exchange(server, {
      grant_type: "authorization_code",
      code: sent?.searchParams.get("code") ?? "",
      redirect_uri: CALLBACK,
      code_verifier: proof.verifier,
      client_id: app.clientId,
    });
    expect(answer.status, JSON.stringify(answer.body)).toBe(200);
    const written = await as(answer.body.access_token!).setItemExtension(
      note,
      CURSOR,
      { kept: CURSOR },
    );
    expect(written.status, JSON.stringify(written.error)).toBe(200);
  });
});

describe("what an extension scope gives", () => {
  it("reaches one namespace by its name, and no other", async () => {
    const { client, scope } = await signedIn(
      "core.note:write extension.app.cursor:write",
    );
    expect(scope).toBe("core.note:write extension.app.cursor:write");
    expect(await namespacesRead(client)).toEqual([CURSOR]);
    const read = await client.getItem(note);
    expect(read.data.metadata.extensions).toEqual({
      [CURSOR]: { kept: CURSOR },
    });
    const written = await client.setItemExtension(note, CURSOR, {
      kept: CURSOR,
    });
    expect(written.status, JSON.stringify(written.error)).toBe(200);
    expect(written.data.data.map((one) => one.namespace)).toEqual([CURSOR]);
    const refused = await client.setItemExtension(note, NOTES_APP, { x: 1 });
    expect(refused.status).toBe(403);
    expect(refused.error?.error.details?.grant).toEqual({
      kind: "extension",
      name: NOTES_APP,
      level: "write",
    });
    const exported = await client.exportItems({ type: "core.note" });
    const line = exported.data
      .trim()
      .split("\n")
      .map((one) => JSON.parse(one) as { item: { id: string } })
      .find((one) => one.item.id === note) as unknown as {
      metadata: { extensions: Record<string, unknown> };
    };
    expect(Object.keys(line.metadata.extensions)).toEqual([CURSOR]);
  });

  it("reads every namespace through the wildcard, one no scope can name included, and writes none through a read", async () => {
    const { client } = await signedIn("core.note:write extension.*:read");
    expect(await namespacesRead(client)).toEqual(
      [CURSOR, NOTES_APP, UNNAMEABLE].sort(),
    );
    for (const refused of [
      await client.setItemExtension(note, CURSOR, { x: 1 }),
      await client.deleteItemExtension(note, CURSOR),
    ]) {
      expect(refused.status).toBe(403);
    }
    // The witness: the wildcard at write deletes and writes.
    const other = await noteWith([CURSOR]);
    const writer = (await signedIn("core.note:write extension.*:write")).client;
    const written = await writer.setItemExtension(
      other,
      encodeURIComponent(UNNAMEABLE),
      { x: 1 },
    );
    expect(written.status, JSON.stringify(written.error)).toBe(200);
    const deleted = await writer.deleteItemExtension(other, CURSOR);
    expect(deleted.status, JSON.stringify(deleted.error)).toBe(200);
    expect(deleted.data.data.map((one) => one.namespace)).toEqual([UNNAMEABLE]);
  });

  it("answers an item its scopes do not read as a missing item, whatever extension scope it holds", async () => {
    const { client } = await signedIn("core.bookmark:read extension.*:read");
    for (const answer of [
      await client.listItemExtensions(note),
      await client.getItemExtension(note, CURSOR),
      await client.getItem(note),
    ]) {
      expect(answer.status).toBe(404);
      expect(answer.error?.error.code).toBe("item_not_found");
    }
    // The witness: the same scope reads the namespace beside the item's type.
    const reader = (await signedIn("core.note:read extension.*:read")).client;
    expect((await reader.getItemExtension(note, CURSOR)).status).toBe(200);
  });

  it("gives an app that holds every item and no extension scope none", async () => {
    const { client } = await signedIn("*:write app.*:write content:write");
    expect(await namespacesRead(client)).toEqual([]);
    expect((await client.getItemExtension(note, CURSOR)).status).toBe(403);
  });

  it("grants the wildcard and a name beside it as each is chosen", async () => {
    const scope = "core.note:write extension.*:write extension.app.cursor:read";
    const levels = async (client: MarfaClient, namespace: string) => {
      const read = await client.getItemExtension(note, namespace);
      const write = await client.setItemExtension(note, namespace, {
        kept: namespace,
      });
      return write.status === 200
        ? "write"
        : read.status === 200
          ? "read"
          : "none";
    };
    for (const [chosen, cursor, other] of [
      [["extension.*:write"], "write", "write"],
      [["extension.app.cursor:read"], "read", "none"],
      [["extension.*:write", "extension.app.cursor:read"], "read", "write"],
      [[], "none", "none"],
    ] as const) {
      const app = await registerApp(server, scope);
      const proof = pkce();
      const { html, consent } = await consentScreen(app, scope, proof);
      expect(defaultSubmission(html, "scopes").sort()).toEqual(
        scope.split(" ").sort(),
      );
      const sent = await decide(
        server,
        origin,
        cookie,
        consent,
        true,
        ["core.note:write", ...chosen],
        [],
        heldOn(html),
      );
      const answer = await exchange(server, {
        grant_type: "authorization_code",
        code: sent?.searchParams.get("code") ?? "",
        redirect_uri: CALLBACK,
        code_verifier: proof.verifier,
        client_id: app.clientId,
      });
      expect(answer.status, JSON.stringify(answer.body)).toBe(200);
      const client = as(answer.body.access_token!);
      const label = chosen.join(" ") || "neither";
      expect(await levels(client, CURSOR), label).toBe(cursor);
      expect(await levels(client, NOTES_APP), label).toBe(other);
    }
  });
});

describe("the reach of an app's access tokens", () => {
  it("differs once the app's extension reads widen or narrow, and is the same where only extension writes differ", async ({
    signal,
  }) => {
    const base = ["core.note:read", "extension.app.cursor:read"];
    const app = await registerApp(server, base.join(" "));
    const reachWith = async (scopes: string[]) => {
      const scope = scopes.join(" ");
      const answer = await connect(server, origin, cookie, app, scope);
      expect(answer.scope?.split(" ").sort()).toEqual([...scopes].sort());
      return reachOf(answer.access_token!, signal);
    };
    const named = await reachWith(base);
    expect(await reachWith([...base, "extension.*:read"])).not.toBe(named);
    expect(await reachWith([...base, "extension.app.cursor:write"])).toBe(
      named,
    );
    await narrow(app, ["core.note:read"]);
    expect(await reachWith(["core.note:read"])).not.toBe(named);
  });
});

describe("the form of an extension scope", () => {
  it("drops an extension scope that names no namespace a scope can name", async () => {
    const longest = `extension.${"n".repeat(128)}:read`;
    const kept = [
      "core.note:read",
      "extension.App_1.two-three:read",
      "extension.core.notes:read",
      longest,
    ];
    const malformed = [
      "extension:read",
      "extension.:read",
      "extension.app.cursor.*:read",
      "extension.app.*:write",
      "extension.a..b:read",
      "extension.caf%C3%A9:read",
      "extension.my+notes:read",
      "extension.core:read",
      "extension.marfa:write",
      "extension.system:read",
      `extension.${"n".repeat(129)}:read`,
    ];
    const app = await registerApp(server, "core.note:read");
    const { consent } = await consentScreen(
      app,
      [...kept, ...malformed].join(" "),
    );
    expect(consent.searchParams.get("scope")).toBe(kept.join(" "));
  });

  it("refuses a device code request that names one", async () => {
    const app = await registerApp(server, "core.note:read", {
      grant_types: [DEVICE_GRANT],
      response_types: [],
      redirect_uris: [],
    });
    const asking = (scope: string) =>
      fetch(`${server.apiUrl}/oauth/device-authorization`, {
        method: "POST",
        headers: { "content-type": "application/x-www-form-urlencoded" },
        body: new URLSearchParams({ client_id: app.clientId, scope }),
      });
    expect((await asking("extension.app.cursor:read")).status).toBe(200);
    for (const scope of [
      "extension.app.cursor.*:read",
      "extension.core:read",
    ]) {
      const refused = await asking(`core.note:read ${scope}`);
      expect(refused.status, scope).toBe(400);
      expect(((await refused.json()) as { error: string }).error).toBe(
        "invalid_scope",
      );
    }
  });

  it("publishes the wildcard and no namespace by name", async () => {
    // The witness: a named namespace is granted and in use.
    const { client } = await signedIn(
      "core.note:read extension.app.cursor:read",
    );
    expect(await namespacesRead(client)).toEqual([CURSOR]);
    const { scopes_supported } = (await (
      await fetch(`${server.apiUrl}/.well-known/oauth-authorization-server`)
    ).json()) as { scopes_supported: string[] };
    expect(
      scopes_supported.filter((one) => one.startsWith("extension")).sort(),
    ).toEqual(["extension.*:read", "extension.*:write"]);
  });
});

const EVERY_MAP = {
  type_permissions: { "*": "write" },
  extension_permissions: { "*": "write" },
  edge_permissions: { "*": "write" },
  metadata_permissions: { "*": "write" },
  profile_permissions: { "*": "write" },
} as const;
const EVERY_MAP_SCOPES =
  "*:write app.*:write edge.*:write extension.*:write metadata:write profile:write profile.username:write keys.mint";

function mint(client: MarfaClient, body: Record<string, unknown>) {
  return client.createKey({
    label: "made by an app",
    source: `made-${randomUUID()}`,
    ...body,
  } as never);
}

describe("the keys of an app that holds extension access", () => {
  it("makes a key with every map at its widest for a sign-in that holds every map", async () => {
    const { client } = await signedIn(EVERY_MAP_SCOPES);
    const made = await mint(client, EVERY_MAP);
    expect(made.status, JSON.stringify(made.error)).toBe(201);
    expect(made.data).toMatchObject(EVERY_MAP);
    expect(await namespacesRead(as(made.data.key))).toHaveLength(3);

    // A sign-in from before the scope could be asked for holds the rest.
    const before = await signedIn(
      EVERY_MAP_SCOPES.replace("extension.*:write ", ""),
    );
    const refused = await mint(before.client, EVERY_MAP);
    expect(refused.status).toBe(403);
    expect(refused.error?.error.message).toBe(
      'This reaches "Read and edit details apps keep on your items" (extension.*:write), which you do not hold. Ask for less, or sign in again asking for it.',
    );
    expect(refused.error?.error.details).toMatchObject({
      required_scope: "extension.*:write",
      grant: { kind: "extension", name: "*", level: "write" },
    });
  });

  it("makes a key for the namespace a scope names, and no other", async () => {
    const { client } = await signedIn(
      "core.note:read extension.app.cursor:read keys.mint",
    );
    const asking = (extensions: Record<string, string>) =>
      mint(client, {
        type_permissions: { "core.note": "read" },
        extension_permissions: extensions,
      });
    const made = await asking({ [CURSOR]: "read" });
    expect(made.status, JSON.stringify(made.error)).toBe(201);
    expect(await namespacesRead(as(made.data.key))).toEqual([CURSOR]);
    for (const [extensions, scope] of [
      [{ [CURSOR]: "write" }, "extension.app.cursor:write"],
      [{ [NOTES_APP]: "read" }, "extension.notes-app:read"],
      [{ "*": "read" }, "extension.*:read"],
      [{ [UNNAMEABLE]: "read" }, "extension.*:read"],
      [{ café: "read" }, "extension.*:read"],
    ] as const) {
      const refused = await asking(extensions);
      expect(refused.status, scope).toBe(403);
      expect(refused.error?.error.details?.required_scope).toBe(scope);
    }
  });

  it("ends a key an app made once the app is narrowed below its extension map, and keeps one within it", async () => {
    const scopes = "core.note:read extension.*:read keys.mint";
    const { app, client } = await signedIn(scopes);
    const holding = async (extensions: Record<string, string>) => {
      const made = await mint(client, {
        type_permissions: { "core.note": "read" },
        extension_permissions: extensions,
      });
      expect(made.status, JSON.stringify(made.error)).toBe(201);
      return as(made.data.key);
    };
    const wide = await holding({ "*": "read" });
    const cursor = await holding({ [CURSOR]: "read" });
    const bare = await holding({});
    expect((await wide.getCurrentKey()).status).toBe(200);

    await narrow(app, [
      "core.note:read",
      "extension.app.cursor:read",
      "keys.mint",
    ]);
    expect((await wide.getCurrentKey()).status).toBe(401);
    expect(await namespacesRead(cursor)).toEqual([CURSOR]);
    expect((await bare.getCurrentKey()).status).toBe(200);
  });

  it("leaves a key an app made its extension map once the app is disconnected", async () => {
    const { app, client, token } = await signedIn(
      "core.note:read extension.app.cursor:read keys.mint",
    );
    const made = await mint(client, {
      type_permissions: { "core.note": "read" },
      extension_permissions: { [CURSOR]: "read" },
    });
    expect(made.status, JSON.stringify(made.error)).toBe(201);
    const headers = { authorization: `Bearer ${server.managementKey}` };
    const grants = (await (
      await fetch(`${server.apiUrl}/grants`, { headers })
    ).json()) as { data: { id: string; client_id: string }[] };
    const grant = grants.data.find((one) => one.client_id === app.clientId)!;
    const ended = await fetch(`${server.apiUrl}/grants/${grant.id}`, {
      method: "DELETE",
      headers,
    });
    expect(ended.status).toBe(200);
    // The witness: the app itself is out.
    expect((await as(token).listItemExtensions(note)).status).toBe(401);
    expect(await namespacesRead(as(made.data.key))).toEqual([CURSOR]);
  });
});
