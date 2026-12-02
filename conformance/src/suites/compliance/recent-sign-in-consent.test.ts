import {
  postSignInForm,
  sessionCookieOf,
  signInOutcome,
} from "../../client/owner-session.js";
import { afterAll, beforeAll, describe, expect, it } from "vitest";
import {
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  type FreshServer,
} from "../../utils/fresh-server.js";
import {
  approveAsDrawn,
  authorize,
  authorizeQuery,
  CALLBACK,
  chosenFields,
  codeFor,
  issuerOrigin,
  pkce,
  registerApp,
  sentTo,
  token,
  type App,
} from "../../utils/signed-in.js";
import { checkDeviceCode } from "../../utils/device-check.js";
import {
  asDrawn,
  decodeEntities,
  heldOn,
  readControls,
} from "../../utils/approval-form.js";
import { visibleText } from "../../utils/page-html.js";
import { TEST_OWNER } from "../../utils/target.js";

/**
 * What a browser session that signed in more than fifteen minutes ago may and
 * may not approve on either consent screen. A session's age is the server's clock
 * moved forward, and the clock only goes forward, so each case signs the stale
 * session in first, lets six minutes pass, and signs the fresh one in after.
 * Each sign-in comes from an address of its own, so the per-address sign-in
 * limit never holds this file back.
 */
let server: FreshServer;
let origin: string;

const CLIENT_HEADER = "x-conformance-client";
const MINUTE = 60 * 1000;
let addresses = 0;

beforeAll(async () => {
  server = await bootFreshServer("recent-sign-in-consent", {
    MARFA_TRUSTED_PROXY_HEADER: CLIENT_HEADER,
    MARFA_TRUSTED_PROXY_CIDRS: "127.0.0.0/8",
  });
  origin = await issuerOrigin(server);
}, 2 * FRESH_SERVER_TIMEOUT_MS);

afterAll(async () => {
  await server.stop();
}, 2 * FRESH_SERVER_TIMEOUT_MS);

function nextAddress(): string {
  addresses += 1;
  return `198.51.100.${String(addresses)}`;
}

async function signIn(): Promise<string> {
  const response = await postSignInForm(server.apiUrl, origin, TEST_OWNER, {
    [CLIENT_HEADER]: nextAddress(),
  });
  expect(signInOutcome(response)).toBe("signed_in");
  const cookie = /(?:^|,\s*)([\w.-]*marfa_session=[^;]+)/.exec(
    response.headers.get("set-cookie") ?? "",
  )?.[1];
  expect(cookie, "sign-in set no session cookie").toBeTruthy();
  return cookie!;
}

async function pass(ms: number): Promise<void> {
  await server.advanceClock(ms);
}

/**
 * A browser session more than fifteen minutes old, and one made just now. The
 * time passed is longer than the fifteen minutes that sign-in stays recent
 * and the device code lookups of one owner are counted over, so a case never
 * spends the lookups of the one before it.
 */
async function staleAndFresh(): Promise<{ stale: string; fresh: string }> {
  const stale = await signIn();
  await pass(16 * MINUTE);
  return { stale, fresh: await signIn() };
}

function ownerPost(
  path: string,
  cookie: string,
  form: URLSearchParams,
  headers: Record<string, string> = {},
): Promise<Response> {
  return fetch(`${server.apiUrl}${path}`, {
    method: "POST",
    redirect: "manual",
    headers: {
      ...headers,
      cookie,
      origin,
      "content-type": "application/x-www-form-urlencoded",
      [CLIENT_HEADER]: nextAddress(),
    },
    body: form,
  });
}

function ownerGet(path: string, cookie: string): Promise<Response> {
  return fetch(`${server.apiUrl}${path}`, {
    redirect: "manual",
    headers: { cookie, [CLIENT_HEADER]: nextAddress() },
  });
}

async function refused(response: Response): Promise<void> {
  expect(response.status).toBe(403);
  expect(response.headers.get("x-error-code")).toBe("forbidden");
  await response.body?.cancel();
}

/** What a browser sends with a form it submits. */
const BROWSER = {
  accept: "text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8",
};

/** What the approval page's own script sends. */
const SCRIPT = { accept: "application/json, text/html" };

/** A refusal whose body is the JSON the dialog reads. */
async function refusedForScript(response: Response): Promise<void> {
  expect(response.status).toBe(403);
  expect(response.headers.get("content-type")).toContain("application/json");
  const body = (await response.json()) as {
    error: { code: string; details?: { needs?: string } };
  };
  expect(body.error.code).toBe("forbidden");
  expect(body.error.details?.needs).toBe("recent_sign_in");
}

/** The Sign In link of the page a form posted without script is refused with. */
async function signInLinkOf(response: Response): Promise<string> {
  expect(response.status).toBe(403);
  expect(response.headers.get("x-error-code")).toBe("forbidden");
  expect(response.headers.get("content-type")).toContain("text/html");
  expect(response.headers.get("location")).toBeNull();
  const href = /<a\b[^>]*href="([^"]*)"[^>]*>Sign In<\/a>/.exec(
    await response.text(),
  )?.[1];
  expect(href, "the page holds no Sign In link").toBeTruthy();
  return decodeEntities(href!);
}

/**
 * Follows `link` as the browser holding `cookie`, sends the sign-in form as it
 * is drawn, and answers where the server then sends the new session.
 */
async function signInThrough(
  link: string,
  cookie: string,
): Promise<{ cookie: string; location: URL }> {
  const shown = await ownerGet(link, cookie);
  expect(shown.status).toBe(200);
  const controls = readControls(await shown.text());
  expect(controls.some((c) => c.type === "password")).toBe(true);
  const hidden = controls
    .filter((c) => c.type === "hidden")
    .map((c): [string, string] => [c.name, c.value]);
  const signedIn = await ownerPost(
    "/auth/sign-in",
    cookie,
    new URLSearchParams([
      ...hidden,
      ["username", TEST_OWNER.username],
      ["password", TEST_OWNER.password],
    ]),
    BROWSER,
  );
  expect(signInOutcome(signedIn)).toBe("signed_in");
  const next = sessionCookieOf(signedIn);
  expect(next, "sign-in set no session cookie").toBeTruthy();
  return {
    cookie: next!,
    location: new URL(signedIn.headers.get("location")!, server.apiUrl),
  };
}

// ---------------------------------------------------------------------------
// The device screen
// ---------------------------------------------------------------------------

interface Device {
  clientId: string;
  userCode: string;
  deviceCode: string;
}

async function registerDeviceClient(): Promise<string> {
  const response = await fetch(`${server.apiUrl}/oauth/register`, {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify({
      client_name: "recent-sign-in device",
      application_type: "native",
      grant_types: [
        "urn:ietf:params:oauth:grant-type:device_code",
        "refresh_token",
      ],
      response_types: [],
      token_endpoint_auth_method: "none",
    }),
  });
  expect(response.status).toBe(201);
  return ((await response.json()) as { client_id: string }).client_id;
}

async function deviceCode(scope: string, clientId?: string): Promise<Device> {
  const id = clientId ?? (await registerDeviceClient());
  const response = await fetch(`${server.apiUrl}/oauth/device-authorization`, {
    method: "POST",
    headers: { "content-type": "application/x-www-form-urlencoded" },
    body: new URLSearchParams({ client_id: id, scope }),
  });
  expect(response.status).toBe(200);
  const body = (await response.json()) as {
    user_code: string;
    device_code: string;
  };
  return {
    clientId: id,
    userCode: body.user_code,
    deviceCode: body.device_code,
  };
}

/** The owner confirms the code on the check page from the browser `cookie`. */
function checked(device: Device, cookie: string): Promise<void> {
  return checkDeviceCode(server.apiUrl, origin, cookie, device.userCode, {
    [CLIENT_HEADER]: nextAddress(),
  });
}

async function deviceScreen(device: Device, cookie: string): Promise<Response> {
  await checked(device, cookie);
  return ownerGet(
    `/auth/device/consent?user_code=${encodeURIComponent(device.userCode)}`,
    cookie,
  );
}

async function deviceApproval(
  device: Device,
  cookie: string,
  scopes: readonly string[],
  headers: Record<string, string> = {},
  held = "",
): Promise<Response> {
  await checked(device, cookie);
  return ownerPost(
    "/auth/device/consent",
    cookie,
    new URLSearchParams([
      ["user_code", device.userCode],
      ["decision", "approve"],
      ...chosenFields(scopes, held),
    ]),
    headers,
  );
}

async function devicePoll(
  device: Device,
): Promise<{ status: number; scope?: string; accessToken?: string }> {
  const response = await fetch(`${server.apiUrl}/oauth/token`, {
    method: "POST",
    headers: { "content-type": "application/x-www-form-urlencoded" },
    body: new URLSearchParams({
      grant_type: "urn:ietf:params:oauth:grant-type:device_code",
      device_code: device.deviceCode,
      client_id: device.clientId,
    }),
  });
  const body = (await response.json()) as {
    scope?: string;
    access_token?: string;
  };
  return {
    status: response.status,
    scope: body.scope,
    accessToken: body.access_token,
  };
}

function scopesOf(scope: string | undefined): string[] {
  return (scope ?? "").split(" ").filter(Boolean).sort();
}

describe("approving a device", () => {
  it("refuses a session that signed in more than fifteen minutes ago 403 for a permission, and a fresh session approves the same code", async () => {
    const { stale, fresh } = await staleAndFresh();
    const device = await deviceCode("core.note:read keys.manage");
    await refused(
      await deviceApproval(device, stale, ["core.note:read", "keys.manage"]),
    );
    // The witness: the refusal left the code pending, so a fresh session
    // approves the very request, and the token carries the permission.
    const approved = await deviceApproval(device, fresh, [
      "core.note:read",
      "keys.manage",
    ]);
    expect(approved.status).toBe(200);
    await approved.body?.cancel();
    const polled = await devicePoll(device);
    expect(polled.status).toBe(200);
    expect(scopesOf(polled.scope)).toEqual(["core.note:read", "keys.manage"]);
  });

  it("refuses a session that signed in more than fifteen minutes ago 403 for a write, and a fresh session approves the same code", async () => {
    const { stale, fresh } = await staleAndFresh();
    for (const write of ["core.note:write", "*:write", "content:write"]) {
      const device = await deviceCode(`core.note:read ${write}`);
      await refused(
        await deviceApproval(device, stale, ["core.note:read", write]),
      );
      const approved = await deviceApproval(device, fresh, [
        "core.note:read",
        write,
      ]);
      expect(approved.status, write).toBe(200);
      await approved.body?.cancel();
      const polled = await devicePoll(device);
      expect(polled.status, write).toBe(200);
      expect(scopesOf(polled.scope), write).toEqual(
        ["core.note:read", write].sort(),
      );
    }
  });

  it("approves from a session that signed in more than fifteen minutes ago the scopes that only read, and not the ones left off", async () => {
    const { stale } = await staleAndFresh();
    const device = await deviceCode(
      "core.note:read edge.parent-of:read metadata:read profile.name:read keys.manage core.note:write",
    );
    const approved = await deviceApproval(device, stale, [
      "core.note:read",
      "edge.parent-of:read",
      "metadata:read",
      "profile.name:read",
    ]);
    expect(approved.status).toBe(200);
    await approved.body?.cancel();
    const polled = await devicePoll(device);
    expect(polled.status).toBe(200);
    expect(scopesOf(polled.scope)).toEqual(
      [
        "core.note:read",
        "edge.parent-of:read",
        "metadata:read",
        "profile.name:read",
      ].sort(),
    );
  });

  it("approves from a session that signed in more than fifteen minutes ago a permission the app was approved for before", async () => {
    const stale = await signIn();
    const client = await registerDeviceClient();
    const first = await deviceCode("core.note:read keys.manage", client);
    const approvedFirst = await deviceApproval(first, stale, [
      "core.note:read",
      "keys.manage",
    ]);
    expect(approvedFirst.status).toBe(200);
    await approvedFirst.body?.cancel();
    expect((await devicePoll(first)).status).toBe(200);
    await pass(16 * MINUTE);
    const again = await deviceCode("core.note:read keys.manage", client);
    const held = heldOn(await (await deviceScreen(again, stale)).text());
    const approved = await deviceApproval(
      again,
      stale,
      ["core.note:read", "keys.manage"],
      {},
      held,
    );
    expect(approved.status).toBe(200);
    await approved.body?.cancel();
    const issued = await devicePoll(again);
    expect(issued.status).toBe(200);
    expect(issued.scope?.split(" ").sort()).toEqual([
      "core.note:read",
      "keys.manage",
    ]);
    // The permission it held is not the only one: a second one is refused.
    const widened = await deviceCode(
      "core.note:read keys.manage blobs.manage",
      client,
    );
    await refused(
      await deviceApproval(
        widened,
        stale,
        ["core.note:read", "keys.manage", "blobs.manage"],
        {},
        held,
      ),
    );
  });

  it("refuses a browser that approves a device code for a permission or a write on a screen left open past fifteen minutes 403, whatever it asks for, and leaves the code pending", async () => {
    const { stale, fresh } = await staleAndFresh();
    for (const scope of ["keys.manage", "core.note:write"]) {
      const device = await deviceCode(`core.note:read ${scope}`);
      const scopes = ["core.note:read", scope];
      for (const headers of [BROWSER, { accept: "application/json" }, {}]) {
        await refused(await deviceApproval(device, stale, scopes, headers));
      }
      await refusedForScript(
        await deviceApproval(device, stale, scopes, SCRIPT),
      );
      // The witness: the refusals left the code pending, so a fresh session
      // approves the very same code.
      const approved = await deviceApproval(device, fresh, scopes, BROWSER);
      expect(approved.status, scope).toBe(200);
      await approved.body?.cancel();
      expect(scopesOf((await devicePoll(device)).scope), scope).toEqual(
        [...scopes].sort(),
      );
    }
  });

  it("offers a device approval posted without script from an old sign-in a Sign In link that returns to the same code, which the owner then approves", async () => {
    const { stale } = await staleAndFresh();
    const device = await deviceCode("core.note:read core.note:write");
    const query = `user_code=${encodeURIComponent(device.userCode)}`;
    /** Posts the approval page as `cookie` was shown it. */
    const allow = async (cookie: string): Promise<Response> => {
      const shown = await ownerGet(`/auth/device/consent?${query}`, cookie);
      expect(shown.status).toBe(200);
      return ownerPost(
        "/auth/device/consent",
        cookie,
        new URLSearchParams([
          ["user_code", device.userCode],
          ["decision", "approve"],
          ...asDrawn(await shown.text()),
        ]),
        BROWSER,
      );
    };
    await checked(device, stale);
    const link = await signInLinkOf(await allow(stale));
    expect(new URL(link, server.apiUrl).searchParams.get("prompt")).toBe(
      "login",
    );
    const { cookie, location } = await signInThrough(link, stale);
    expect(location.pathname).toBe("/auth/device/check");
    expect(location.searchParams.get("user_code")).toBe(device.userCode);
    const check = await ownerGet(
      `${location.pathname}${location.search}`,
      cookie,
    );
    expect(check.status).toBe(200);
    await check.body?.cancel();
    await checked(device, cookie);
    const approved = await allow(cookie);
    expect(approved.status).toBe(200);
    await approved.body?.cancel();
    const polled = await devicePoll(device);
    expect(polled.status).toBe(200);
    expect(scopesOf(polled.scope)).toEqual([
      "core.note:read",
      "core.note:write",
    ]);
  });
});

describe("the device screen", () => {
  it("shows a session that signed in more than fifteen minutes ago the request for a permission or a write, with the way to confirm it's them", async () => {
    const { stale, fresh } = await staleAndFresh();
    for (const scope of ["core.note:read keys.manage", "core.note:write"]) {
      const device = await deviceCode(scope);
      const screen = await deviceScreen(device, stale);
      expect(screen.status, scope).toBe(200);
      const text = visibleText(await screen.text());
      expect(text, scope).toContain("Confirm it's you");
      // The same request is shown to a session that signed in just now, so a
      // screen left open can ask when its fifteen minutes run out.
      const shown = await deviceScreen(device, fresh);
      expect(shown.status, scope).toBe(200);
      expect(visibleText(await shown.text()), scope).toContain(
        "Confirm it's you",
      );
    }
  });

  it("shows a session that signed in more than fifteen minutes ago a request that only reads, with no question", async () => {
    const { stale } = await staleAndFresh();
    const reading = await deviceCode("core.note:read profile.name:read");
    const shown = await deviceScreen(reading, stale);
    expect(shown.status).toBe(200);
    expect(visibleText(await shown.text())).not.toContain("Confirm it's you");
  });
});

// ---------------------------------------------------------------------------
// The authorization screen
// ---------------------------------------------------------------------------

/** The consent screen's address for a request, reached as `cookie`. */
async function consentFor(
  app: App,
  scope: string,
  cookie: string,
  extra: Record<string, string> = {},
): Promise<{ url: URL; verifier: string }> {
  const proof = pkce();
  const landed = await sentTo(
    server,
    await authorize(
      server,
      authorizeQuery(app.clientId, scope, proof, extra),
      cookie,
    ),
  );
  expect(landed?.pathname).toBe("/auth/consent");
  return { url: landed!, verifier: proof.verifier };
}

function decision(
  consent: URL,
  cookie: string,
  scopes: readonly string[],
  headers: Record<string, string> = {},
  held = "",
): Promise<Response> {
  return ownerPost(
    "/auth/consent",
    cookie,
    new URLSearchParams([
      ["decision", "approve"],
      ["authorization_request", consent.search.slice(1)],
      ...chosenFields(scopes, held),
    ]),
    headers,
  );
}

/** The `held` value of the consent screen at `consent`. */
async function heldOnScreen(consent: URL, cookie: string): Promise<string> {
  const screen = await ownerGet(`${consent.pathname}${consent.search}`, cookie);
  return heldOn(await screen.text());
}

async function codeOf(response: Response): Promise<string | null | undefined> {
  const landed = await sentTo(server, response);
  expect(landed?.href.startsWith(CALLBACK)).toBe(true);
  return landed?.searchParams.get("code");
}

describe("approving an app", () => {
  it("refuses a session that signed in more than fifteen minutes ago 403 for a permission or a write, and a fresh session approves the same request", async () => {
    const { stale, fresh } = await staleAndFresh();
    for (const gated of ["keys.manage", "core.note:write", "content:write"]) {
      const scope = `core.note:read ${gated}`;
      const app = await registerApp(server, scope);
      const { url } = await consentFor(app, scope, stale);
      await refused(await decision(url, stale, scope.split(" ")));
      const code = await codeOf(await decision(url, fresh, scope.split(" ")));
      expect(code, gated).toBeTruthy();
    }
  });

  it("approves from a session that signed in more than fifteen minutes ago the scopes that only read, and the scopes left off", async () => {
    const { stale } = await staleAndFresh();
    const reads = [
      "core.note:read",
      "edge.parent-of:read",
      "metadata:read",
      "profile:read",
      "offline_access",
    ];
    const scope = [...reads, "keys.manage", "core.note:write"].join(" ");
    const app = await registerApp(server, scope);
    const { url, verifier } = await consentFor(app, scope, stale);
    const code = await codeOf(await decision(url, stale, reads));
    expect(code).toBeTruthy();
    const exchanged = await token(server, {
      grant_type: "authorization_code",
      code: code!,
      redirect_uri: CALLBACK,
      code_verifier: verifier,
      client_id: app.clientId,
    });
    expect(exchanged.status).toBe(200);
    expect(scopesOf(exchanged.body.scope)).toEqual([...reads].sort());
  });

  it("approves from a session that signed in more than fifteen minutes ago a permission the app was approved for before, and refuses a second one", async () => {
    const first = await signIn();
    const scope = "core.note:read keys.manage";
    const app = await registerApp(server, `${scope} blobs.manage`);
    await codeFor(server, origin, first, app, scope);
    await pass(16 * MINUTE);
    // The witness: the same session is refused a permission the app does not
    // hold, in the same request.
    const wider = `${scope} blobs.manage`;
    const asked = await consentFor(app, wider, first, { prompt: "consent" });
    await refused(
      await decision(
        asked.url,
        first,
        wider.split(" "),
        {},
        await heldOnScreen(asked.url, first),
      ),
    );
    const held = await consentFor(app, scope, first, { prompt: "consent" });
    expect(
      await codeOf(
        await decision(
          held.url,
          first,
          scope.split(" "),
          {},
          await heldOnScreen(held.url, first),
        ),
      ),
    ).toBeTruthy();
  });

  it("refuses a browser that approves a request for a permission or a write on a screen left open past fifteen minutes 403, whatever it asks for, and issues no code", async () => {
    const { stale, fresh } = await staleAndFresh();
    for (const gated of ["keys.manage", "core.note:write"]) {
      const scope = `core.note:read ${gated}`;
      const app = await registerApp(server, scope);
      const { url } = await consentFor(app, scope, stale);
      for (const headers of [BROWSER, { accept: "application/json" }, {}])
        await refused(await decision(url, stale, scope.split(" "), headers));
      await refusedForScript(
        await decision(url, stale, scope.split(" "), SCRIPT),
      );
      // The witness: a fresh session approves the very same request.
      expect(
        await codeOf(await decision(url, fresh, scope.split(" "), BROWSER)),
        gated,
      ).toBeTruthy();
    }
  });

  it("offers a form posted without script from an old sign-in a Sign In link that returns to the same request, which the owner then approves", async () => {
    const { stale } = await staleAndFresh();
    const scope = "core.note:read core.note:write";
    const app = await registerApp(server, scope);
    const { url } = await consentFor(app, scope, stale);
    const link = await signInLinkOf(
      await decision(url, stale, scope.split(" "), BROWSER),
    );
    // A `return_to` added to the posted request is not signed, and the link
    // the page offers still returns to the consent screen, never to it.
    const added = new URL(url);
    added.searchParams.append("return_to", "https://elsewhere.example/");
    const pointed = await signInThrough(
      await signInLinkOf(
        await decision(added, stale, scope.split(" "), BROWSER),
      ),
      stale,
    );
    expect(pointed.location.origin).toBe(new URL(server.apiUrl).origin);
    expect(pointed.location.pathname).toBe("/auth/consent");
    const { cookie, location } = await signInThrough(link, stale);
    expect(location.pathname).toBe("/auth/consent");
    expect([...location.searchParams]).toEqual([...url.searchParams]);
    const landed = await approveAsDrawn(server, origin, cookie, location);
    expect(landed?.href.startsWith(CALLBACK)).toBe(true);
    expect(landed?.searchParams.get("code")).toBeTruthy();
  });
});

describe("the authorization screen", () => {
  it("shows a session that signed in more than fifteen minutes ago the request for a permission or a write, with the way to confirm it's them", async () => {
    const { stale, fresh } = await staleAndFresh();
    for (const scope of ["core.note:read keys.manage", "core.note:write"]) {
      const app = await registerApp(server, scope);
      const { url } = await consentFor(app, scope, stale);
      const screen = await ownerGet(`${url.pathname}${url.search}`, stale);
      expect(screen.status, scope).toBe(200);
      const text = visibleText(await screen.text());
      expect(text, scope).toContain("Confirm it's you");
      // The same request is shown to a session that signed in just now, so a
      // screen left open can ask when its fifteen minutes run out.
      const shown = await ownerGet(`${url.pathname}${url.search}`, fresh);
      expect(shown.status, scope).toBe(200);
      expect(visibleText(await shown.text()), scope).toContain(
        "Confirm it's you",
      );
    }
  });

  it("shows a session that signed in more than fifteen minutes ago a request that only reads, with no question", async () => {
    const { stale } = await staleAndFresh();
    const scope = "core.note:read edge.parent-of:read profile:read";
    const app = await registerApp(server, scope);
    const { url } = await consentFor(app, scope, stale);
    const shown = await ownerGet(`${url.pathname}${url.search}`, stale);
    expect(shown.status).toBe(200);
    expect(visibleText(await shown.text())).not.toContain("Confirm it's you");
  });

  it("answers a request a standing consent covers with a code, whatever the age of the session", async () => {
    const first = await signIn();
    const scope = "core.note:read keys.manage";
    const app = await registerApp(server, scope);
    await codeFor(server, origin, first, app, scope);
    await pass(16 * MINUTE);
    const { silent } = await codeFor(server, origin, first, app, scope);
    expect(silent).toBe(true);
  });

  it("shows the sign-in form to a browser that holds a session and opens the sign-in page with prompt=login", async () => {
    const { stale } = await staleAndFresh();
    const page = await ownerGet(
      `/auth/sign-in?prompt=login&return_to=${encodeURIComponent("/auth/forgot-password")}`,
      stale,
    );
    expect(page.status).toBe(200);
    expect(
      readControls(await page.text()).some((c) => c.type === "password"),
    ).toBe(true);
  });
});
