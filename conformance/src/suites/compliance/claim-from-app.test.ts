import { postSignInForm, signInOutcome } from "../../client/owner-session.js";
import { rm } from "node:fs/promises";
import { describe, expect, it } from "vitest";
import {
  bootUnclaimedServer,
  stopServer,
} from "../../../scripts/marfa-server.js";
import {
  asDrawn,
  offeredValues,
  readControls,
  visibleText,
} from "../../utils/approval-form.js";
import { serveClientDocuments } from "../../utils/client-documents.js";
import { controlRequest } from "../../utils/control-request.js";
import {
  FRESH_SERVER_TIMEOUT_MS,
  keepStatusLog,
} from "../../utils/fresh-server.js";
import {
  ADMIN_TOOLS,
  connectMcp,
  DEFAULT_TOOLS,
  SOURCE_TOOLS,
  toolNames,
} from "../../utils/mcp.js";
import {
  appMarks,
  describedWords,
  visibleLines,
} from "../../utils/page-html.js";
import { runPageScript, scriptOf } from "../../utils/page-script.js";
import { CALLBACK, pkce } from "../../utils/signed-in.js";
import { tempFolder } from "../../utils/temp-folder.js";

const CLIENT = "x-real-ip";
const PROXIED = {
  MARFA_TRUSTED_PROXY_HEADER: CLIENT,
  MARFA_TRUSTED_PROXY_CIDRS: "127.0.0.0/8",
};
const OWNER = { username: "owner", password: "correct horse battery" };
const AUTHORIZE = "/oauth/authorize?client_id=an-app&state=kept%20state";
const DEVICE_CODE_MS = 10 * 60_000;
const SETUP_SESSION_MS = 15 * 60_000;
const BUDGET_MS = 3 * FRESH_SERVER_TIMEOUT_MS;

const CODE_PLACE = "in Marfa’s terminal, or its host’s log";
const APP_CONNECTS = "Then the app can connect.";
const WRONG_CODE = "That code isn’t right. Use the newest code Marfa printed.";
const DEVICE_EXPIRED = "That code has expired. Start again on your device.";

interface Instance {
  url: string;
  origin: string;
  code(): Promise<string>;
  ticket(): Promise<string>;
  advanceClock(ms: number): Promise<void>;
  setFault(spec: string): Promise<void>;
  restart(): Promise<void>;
}

async function withInstance(
  env: Record<string, string>,
  run: (instance: Instance) => Promise<void>,
): Promise<void> {
  const state = tempFolder("marfa-claim-from-app-");
  let running = false;
  let controlSocket = "";
  const boot = async (): Promise<string> => {
    const server = await bootUnclaimedServer({
      state,
      env: { ...PROXIED, ...env },
    });
    running = true;
    controlSocket = server.controlSocket;
    return server.url;
  };
  const control = async (
    path: string,
    body: unknown,
    method: "POST" | "PUT" = "POST",
  ): Promise<Record<string, unknown>> => {
    const answer = await controlRequest(controlSocket, path, {
      method,
      body,
    });
    expect(answer.status, path).toBe(200);
    return answer.body;
  };
  try {
    const url = await boot();
    const instance: Instance = {
      url,
      origin: new URL(url).origin,
      code: async () =>
        (await control("/_control/setup/code", {})).code as string,
      ticket: async () =>
        (await control("/_control/setup/ticket", {})).ticket as string,
      advanceClock: async (ms) => {
        await control("/_control/test/clock", { advance_ms: ms });
      },
      setFault: async (spec) => {
        const at = spec.indexOf("=");
        await control(
          "/_control/test/faults",
          { name: spec.slice(0, at), arg: spec.slice(at + 1) },
          "PUT",
        );
      },
      restart: async () => {
        await stopServer({ state });
        running = false;
        instance.url = await boot();
        instance.origin = new URL(instance.url).origin;
      },
    };
    await run(instance);
  } finally {
    if (running) {
      await stopServer({ state });
      keepStatusLog(state);
    }
    await rm(state, { recursive: true, force: true });
  }
}

class Browser {
  private readonly jar = new Map<string, string>();

  constructor(
    private readonly instance: Instance,
    private readonly address: string,
  ) {}

  holds(name: string): boolean {
    return this.jar.has(name);
  }

  cookie(): string {
    return [...this.jar].map(([name, value]) => `${name}=${value}`).join("; ");
  }

  private keep(response: Response): Response {
    for (const line of response.headers.getSetCookie()) {
      const [pair = "", ...attributes] = line.split(";");
      const at = pair.indexOf("=");
      const name = pair.slice(0, at).trim();
      const value = pair.slice(at + 1).trim();
      const ended =
        value === "" ||
        attributes.some((attribute) => /^\s*max-age=0\s*$/i.test(attribute));
      if (ended) this.jar.delete(name);
      else this.jar.set(name, value);
    }
    return response;
  }

  private headers(): Record<string, string> {
    return {
      accept: "text/html",
      [CLIENT]: this.address,
      ...(this.jar.size === 0 ? {} : { cookie: this.cookie() }),
    };
  }

  async get(path: string): Promise<Response> {
    return this.keep(
      await fetch(new URL(path, this.instance.url), {
        redirect: "manual",
        headers: this.headers(),
      }),
    );
  }

  /** A request the page's own script makes, as a browser sends it from the instance's page. */
  async scriptRequest(path: string, init: RequestInit): Promise<Response> {
    return this.keep(
      await fetch(new URL(path, this.instance.url), {
        ...init,
        redirect: "manual",
        headers: {
          ...(init.headers as Record<string, string>),
          ...this.headers(),
          origin: this.instance.origin,
        },
      }),
    );
  }

  async post(path: string, fields: [string, string][]): Promise<Response> {
    return this.keep(
      await fetch(new URL(path, this.instance.url), {
        method: "POST",
        redirect: "manual",
        headers: {
          ...this.headers(),
          origin: this.instance.origin,
          "content-type": "application/x-www-form-urlencoded",
        },
        body: new URLSearchParams(fields),
      }),
    );
  }
}

function location(response: Response): string {
  expect([302, 303], `a redirect, not ${String(response.status)}`).toContain(
    response.status,
  );
  const sent = response.headers.get("location");
  expect(sent).not.toBeNull();
  return sent!;
}

function pathAndQuery(target: string, base: string): string {
  const url = new URL(target, base);
  return `${url.pathname}${url.search}`;
}

function carried(html: string): string[] {
  return offeredValues(html, "return_to");
}

function hiddenFields(html: string): [string, string][] {
  return readControls(html)
    .filter((control) => control.type === "hidden")
    .map((control) => [control.name, control.value]);
}

function throughSignIn(back: string): string {
  return `/auth/sign-in?return_to=${encodeURIComponent(back)}`;
}

function links(html: string): string[] {
  return [...html.matchAll(/href="([^"]*)"/g)].map((match) =>
    match[1]!.replaceAll("&amp;", "&"),
  );
}

interface Discovery {
  registration_endpoint: string;
  token_endpoint: string;
  device_authorization_endpoint: string;
}

async function discover(
  instance: Instance,
): Promise<{ scope: string; resource: string; discovery: Discovery }> {
  const challenged = await fetch(`${instance.url}/mcp/admin`, {
    method: "POST",
    headers: {
      "content-type": "application/json",
      accept: "application/json, text/event-stream",
    },
    body: JSON.stringify({ jsonrpc: "2.0", id: 1, method: "tools/list" }),
  });
  expect(challenged.status).toBe(401);
  const metadataUrl = /resource_metadata="([^"]+)"/.exec(
    challenged.headers.get("www-authenticate") ?? "",
  )?.[1];
  expect(metadataUrl).toBeDefined();
  const metadata = (await (await fetch(metadataUrl!)).json()) as {
    resource: string;
    scopes_supported: string[];
    authorization_servers: string[];
  };
  const discovery = (await (
    await fetch(
      `${metadata.authorization_servers[0]!}/.well-known/oauth-authorization-server`,
    )
  ).json()) as Discovery;
  return {
    scope: metadata.scopes_supported.join(" "),
    resource: metadata.resource,
    discovery,
  };
}

async function adminToolsListed(
  instance: Instance,
  token: string,
): Promise<string[]> {
  const connection = await connectMcp(
    instance.url,
    token,
    "2026-07-28",
    "/mcp/admin",
  );
  try {
    return await toolNames(connection);
  } finally {
    await connection.close();
  }
}

async function claimThrough(
  browser: Browser,
  instance: Instance,
  signIn: string,
  back: string,
  connects: string,
): Promise<Response> {
  const codePage = await browser.get(signIn);
  expect(codePage.status).toBe(200);
  const codeHtml = await codePage.text();
  expect(visibleText(codeHtml)).toContain(CODE_PLACE);
  expect(visibleText(codeHtml)).toContain(connects);
  expect(carried(codeHtml)).toEqual([back]);

  const exchanged = await browser.post("/setup/exchange", [
    ["code", await instance.code()],
    ["return_to", back],
  ]);
  expect(exchanged.status).toBe(303);
  expect(location(exchanged)).toBe(
    `/setup?return_to=${encodeURIComponent(back)}`,
  );
  expect(browser.holds("marfa_setup")).toBe(true);

  const details = await browser.get(location(exchanged));
  expect(details.status).toBe(200);
  const detailsHtml = await details.text();
  expect(detailsHtml).toContain('id="owner-form"');
  expect(carried(detailsHtml)).toEqual([back]);

  return browser.post("/setup/claim", [
    ["username", OWNER.username],
    ["password", OWNER.password],
    ["confirm_password", OWNER.password],
    ["name", ""],
    ["return_to", back],
  ]);
}

describe("claiming in the sign-in page an app opens", () => {
  it(
    "takes an authorization-code client from 401 through setup to consent and a token listed every admin tool",
    async () => {
      await withInstance({}, async (instance) => {
        const { scope, resource, discovery } = await discover(instance);
        const registered = await fetch(discovery.registration_endpoint, {
          method: "POST",
          headers: { "content-type": "application/json" },
          body: JSON.stringify({
            client_name: "claiming client",
            application_type: "native",
            redirect_uris: [CALLBACK],
            grant_types: ["authorization_code", "refresh_token"],
            response_types: ["code"],
            token_endpoint_auth_method: "none",
            scope,
          }),
        });
        expect(registered.status).toBe(201);
        const clientId = ((await registered.json()) as { client_id: string })
          .client_id;
        const proof = pkce();
        const request = `/oauth/authorize?${new URLSearchParams({
          response_type: "code",
          client_id: clientId,
          redirect_uri: CALLBACK,
          state: "claim-from-app",
          scope,
          resource,
          code_challenge: proof.challenge,
          code_challenge_method: "S256",
        }).toString()}`;

        const browser = new Browser(instance, "192.0.2.10");
        const signIn = location(await browser.get(request));
        const back =
          new URL(signIn, instance.url).searchParams.get("return_to") ?? "";
        const goesOn = new URL(back, instance.url);
        expect(goesOn.pathname).toBe("/oauth/authorize");
        for (const [name, value] of new URL(request, instance.url)
          .searchParams) {
          expect(goesOn.searchParams.getAll(name), name).toEqual([value]);
        }
        expect(new URL(signIn, instance.url).pathname).toBe("/auth/sign-in");

        const claimed = await claimThrough(
          browser,
          instance,
          signIn,
          back,
          "Then claiming client can connect.",
        );
        expect(claimed.status).toBe(303);
        expect(location(claimed)).toBe(back);
        expect(browser.holds("marfa_session")).toBe(true);
        expect(browser.holds("marfa_setup")).toBe(false);

        const consentUrl = new URL(
          location(await browser.get(location(claimed))),
          instance.url,
        );
        expect(consentUrl.pathname).toBe("/auth/consent");
        const consent = await browser.get(
          pathAndQuery(consentUrl.href, instance.url),
        );
        expect(consent.status).toBe(200);
        const decided = await browser.post("/auth/consent", [
          ["decision", "approve"],
          ["authorization_request", consentUrl.search.slice(1)],
          ...asDrawn(await consent.text()),
        ]);
        const landed = new URL(location(decided));
        expect(`${landed.origin}${landed.pathname}`).toBe(CALLBACK);
        const code = landed.searchParams.get("code");
        expect(code).not.toBeNull();

        const issued = await fetch(discovery.token_endpoint, {
          method: "POST",
          headers: { "content-type": "application/x-www-form-urlencoded" },
          body: new URLSearchParams({
            grant_type: "authorization_code",
            code: code!,
            redirect_uri: CALLBACK,
            client_id: clientId,
            code_verifier: proof.verifier,
            resource,
          }),
        });
        expect(issued.status).toBe(200);
        const token = ((await issued.json()) as { access_token: string })
          .access_token;
        expect(await adminToolsListed(instance, token)).toEqual(
          [...DEFAULT_TOOLS, ...SOURCE_TOOLS, ...ADMIN_TOOLS].sort(),
        );
      });
    },
    BUDGET_MS,
  );

  it(
    "takes a device-code client from 401 through setup to consent and a token listed every admin tool",
    async () => {
      await withInstance({}, async (instance) => {
        const { scope, discovery } = await discover(instance);
        const flow = await startDevice(discovery, scope);
        const browser = new Browser(instance, "192.0.2.20");
        const back = `/auth/device/check?user_code=${encodeURIComponent(flow.userCode)}`;
        const signIn = await deviceSignIn(browser, flow);
        expect(signIn).toBe(throughSignIn(back));

        const claimed = await claimThrough(
          browser,
          instance,
          signIn,
          back,
          APP_CONNECTS,
        );
        expect(claimed.status).toBe(303);
        expect(location(claimed)).toBe(back);
        expect(browser.holds("marfa_session")).toBe(true);

        const check = await browser.get(back);
        expect(check.status).toBe(200);
        const checked = await browser.post("/auth/device/check", [
          ["user_code", flow.userCode],
        ]);
        const consent = await browser.get(location(checked));
        expect(consent.status).toBe(200);
        const approved = await browser.post("/auth/device/consent", [
          ["user_code", flow.userCode],
          ["decision", "approve"],
          ...asDrawn(await consent.text()),
        ]);
        expect(approved.status).toBe(200);

        const polled = await pollDevice(discovery, flow);
        expect(polled.access_token, JSON.stringify(polled)).toBeDefined();
        expect(await adminToolsListed(instance, polled.access_token!)).toEqual(
          [...DEFAULT_TOOLS, ...SOURCE_TOOLS, ...ADMIN_TOOLS].sort(),
        );
      });
    },
    BUDGET_MS,
  );

  it(
    "says to start again on the device when the device code ended during setup",
    async () => {
      await withInstance({}, async (instance) => {
        const { scope, discovery } = await discover(instance);
        const flow = await startDevice(discovery, scope);
        const browser = new Browser(instance, "192.0.2.30");
        const back = `/auth/device/check?user_code=${encodeURIComponent(flow.userCode)}`;
        const signIn = await deviceSignIn(browser, flow);

        const codePage = await browser.get(signIn);
        expect(carried(await codePage.text())).toEqual([back]);
        const exchanged = await browser.post("/setup/exchange", [
          ["code", await instance.code()],
          ["return_to", back],
        ]);
        expect(exchanged.status).toBe(303);

        await instance.advanceClock(DEVICE_CODE_MS + 1_000);
        const details = await browser.get(location(exchanged));
        expect(await details.text()).toContain('id="owner-form"');
        const claimed = await browser.post("/setup/claim", [
          ["username", OWNER.username],
          ["password", OWNER.password],
          ["confirm_password", OWNER.password],
          ["return_to", back],
        ]);
        expect(location(claimed)).toBe(back);

        const entry = location(await browser.get(back));
        expect(new URL(entry, instance.url).searchParams.get("error")).toBe(
          "expired_code",
        );
        const page = await browser.get(entry);
        expect(page.status).toBe(200);
        expect(visibleText(await page.text())).toContain(DEVICE_EXPIRED);
        expect((await pollDevice(discovery, flow)).error).toBe("expired_token");
      });
    },
    BUDGET_MS,
  );
});

interface DeviceFlow {
  clientId: string;
  userCode: string;
  deviceCode: string;
  verification: string;
}

async function startDevice(
  discovery: Discovery,
  scope: string,
): Promise<DeviceFlow> {
  const registered = await fetch(discovery.registration_endpoint, {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify({
      client_name: "claiming device",
      application_type: "native",
      grant_types: [
        "urn:ietf:params:oauth:grant-type:device_code",
        "refresh_token",
      ],
      response_types: [],
      token_endpoint_auth_method: "none",
      scope,
    }),
  });
  expect(registered.status).toBe(201);
  const clientId = ((await registered.json()) as { client_id: string })
    .client_id;
  const asked = await fetch(discovery.device_authorization_endpoint, {
    method: "POST",
    headers: { "content-type": "application/x-www-form-urlencoded" },
    body: new URLSearchParams({ client_id: clientId, scope }),
  });
  expect(asked.status).toBe(200);
  const code = (await asked.json()) as {
    device_code: string;
    user_code: string;
    verification_uri_complete: string;
  };
  return {
    clientId,
    userCode: code.user_code,
    deviceCode: code.device_code,
    verification: code.verification_uri_complete,
  };
}

async function deviceSignIn(
  browser: Browser,
  flow: DeviceFlow,
): Promise<string> {
  const check = location(await browser.get(flow.verification));
  return location(await browser.get(check));
}

async function pollDevice(
  discovery: Discovery,
  flow: DeviceFlow,
): Promise<{ access_token?: string; error?: string }> {
  const answer = await fetch(discovery.token_endpoint, {
    method: "POST",
    headers: { "content-type": "application/x-www-form-urlencoded" },
    body: new URLSearchParams({
      grant_type: "urn:ietf:params:oauth:grant-type:device_code",
      device_code: flow.deviceCode,
      client_id: flow.clientId,
    }),
  });
  return (await answer.json()) as { access_token?: string; error?: string };
}

describe("the setup code page an app opens", () => {
  const document = (name: string, redirect: string) => ({
    client_name: name,
    application_type: redirect.startsWith("https:") ? "web" : "native",
    redirect_uris: [redirect],
    grant_types: ["authorization_code"],
    response_types: ["code"],
    token_endpoint_auth_method: "none",
    scope: "core.note:read",
  });

  async function register(
    instance: Instance,
    name: string,
    redirect: string,
  ): Promise<string> {
    const registered = await fetch(`${instance.url}/oauth/register`, {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify(document(name, redirect)),
    });
    expect(registered.status).toBe(201);
    return ((await registered.json()) as { client_id: string }).client_id;
  }

  function requestFor(clientId: string, redirect: string): string {
    return `/oauth/authorize?${new URLSearchParams({
      response_type: "code",
      client_id: clientId,
      redirect_uri: redirect,
      state: "named",
      scope: "core.note:read",
      code_challenge: pkce().challenge,
      code_challenge_method: "S256",
    }).toString()}`;
  }

  async function setupPage(
    instance: Instance,
    clientId: string,
    redirect: string,
  ): Promise<string> {
    const browser = new Browser(instance, "192.0.2.80");
    const request = requestFor(clientId, redirect);
    const page = await browser.get(location(await browser.get(request)));
    expect(page.status).toBe(200);
    return page.text();
  }

  it(
    "names an unverified app with where it sends the person back to, an app on this device included",
    async () => {
      await withInstance({}, async (instance) => {
        for (const [name, redirect, place] of [
          ["Web Notes", "https://notes.example/callback", "notes.example"],
          ["Mac Notes", "com.example.notes:/callback", "an app on this device"],
          ["Local Notes", CALLBACK, "an app on this device"],
        ] as const) {
          const clientId = await register(instance, name, redirect);
          const page = await setupPage(instance, clientId, redirect);
          expect(visibleText(page)).toContain(`Then ${name} can connect.`);
          expect(visibleText(page)).not.toContain(APP_CONNECTS);
          expect(appMarks(page, name)).toEqual([
            `Unverified: any app can use this name. It sends you back to ${place}.`,
          ]);
        }
      });
    },
    BUDGET_MS,
  );

  it(
    "names an app verified for its website when its document and every redirect are on that website",
    async () => {
      await withInstance({}, async (instance) => {
        const documents = await serveClientDocuments(
          instance,
          "website.claim-from-app.example",
        );
        try {
          const clientId = documents.publish({});
          const { host, origin } = new URL(clientId);
          const redirect = `${origin}/callback`;
          documents.replace(clientId, document("Website Notes", redirect));
          const page = await setupPage(instance, clientId, redirect);
          expect(
            visibleLines(page).some((line) =>
              line.endsWith("Then Website Notes can connect."),
            ),
          ).toBe(true);
          expect(appMarks(page, "Website Notes")).toEqual([
            `Verified website: ${host}`,
          ]);
        } finally {
          await documents.close();
        }
      });
    },
    BUDGET_MS,
  );

  it(
    "names an app, and again after a wrong code, only for the request the person goes on to",
    async () => {
      await withInstance({}, async (instance) => {
        const website = "https://next.example/callback";
        const clientId = await register(instance, "Next Notes", website);
        const browser = new Browser(instance, "192.0.2.82");
        const signIn = new URL(
          location(await browser.get(requestFor(clientId, website))),
          instance.url,
        );
        const opened = async () =>
          (await browser.get(`${signIn.pathname}${signIn.search}`)).text();
        const wrongCode = async (html: string): Promise<string> => {
          const answer = await browser.post("/setup/exchange", [
            ...hiddenFields(html),
            ["code", "WRONG-CODE-0000"],
          ]);
          expect(answer.status).toBe(401);
          const page = await answer.text();
          expect(describedWords(page, "code")).toEqual([WRONG_CODE]);
          return page;
        };
        const named = (page: string) => {
          expect(visibleText(page)).toContain("Then Next Notes can connect.");
          expect(appMarks(page, "Next Notes")).toEqual([
            "Unverified: any app can use this name. It sends you back to next.example.",
          ]);
        };
        const other = await register(instance, "Other Notes", CALLBACK);
        const elsewhere = requestFor(other, CALLBACK);
        const unnamed = (page: string) => {
          expect(visibleText(page)).not.toContain("Next Notes");
          expect(appMarks(page, "Next Notes")).toEqual([]);
          expect(visibleText(page)).toContain(APP_CONNECTS);
          expect(carried(page)).toEqual([elsewhere]);
        };

        // The witness: the page the instance sent the person to names the app.
        const genuine = await opened();
        named(genuine);
        signIn.searchParams.set("return_to", elsewhere);
        const swapped = await opened();
        unnamed(swapped);
        named(await wrongCode(genuine));
        unnamed(await wrongCode(swapped));

        const exchanged = await browser.post("/setup/exchange", [
          ...hiddenFields(swapped),
          ["code", await instance.code()],
        ]);
        expect(location(exchanged)).toBe(
          `/setup?return_to=${encodeURIComponent(elsewhere)}`,
        );
      });
    },
    BUDGET_MS,
  );
});

describe("return_to through setup", () => {
  it(
    "keeps return_to on the refusal pages for a wrong code, a replaced code and an ended setup session, and answers a wrong and a replaced code alike",
    async () => {
      await withInstance({}, async (instance) => {
        const browser = new Browser(instance, "192.0.2.40");
        const codeHtml = await (
          await browser.get(throughSignIn(AUTHORIZE))
        ).text();
        expect(carried(codeHtml)).toEqual([AUTHORIZE]);

        const refusal = async (code: string) => {
          const answer = await browser.post("/setup/exchange", [
            ["code", code],
            ["return_to", AUTHORIZE],
          ]);
          const html = await answer.text();
          return {
            status: answer.status,
            carried: carried(html),
            described: describedWords(html, "code"),
          };
        };
        const replaced = await instance.code();
        await instance.restart();
        const wrong = await refusal("WRONG-CODE-0000");
        expect(wrong).toEqual({
          status: 401,
          carried: [AUTHORIZE],
          described: [WRONG_CODE],
        });
        // The witness: the page before a wrong code describes the field with its hint.
        expect(visibleText(codeHtml)).not.toContain(WRONG_CODE);
        const hint = describedWords(codeHtml, "code");
        expect(hint).toHaveLength(1);
        expect(hint[0]).toContain(CODE_PLACE);
        expect(await refusal(replaced)).toEqual(wrong);

        const exchanged = await browser.post("/setup/exchange", [
          ["code", await instance.code()],
          ["return_to", AUTHORIZE],
        ]);
        expect(exchanged.status).toBe(303);
        // The witness: the session opens the details page while it stands.
        const standing = await (await browser.get(location(exchanged))).text();
        expect(standing).toContain('id="owner-form"');
        await instance.advanceClock(SETUP_SESSION_MS + 1_000);
        const ended = await (await browser.get(location(exchanged))).text();
        expect(ended).not.toContain('id="owner-form"');
        expect(carried(ended)).toEqual([AUTHORIZE]);
        const claim = await browser.post("/setup/claim", [
          ["username", OWNER.username],
          ["password", OWNER.password],
          ["confirm_password", OWNER.password],
          ["return_to", AUTHORIZE],
        ]);
        expect(claim.status).toBe(401);
        expect(carried(await claim.text())).toEqual([AUTHORIZE]);
      });
    },
    BUDGET_MS,
  );

  it(
    "reads a return_to that leaves the instance as the default page at every step of setup",
    async () => {
      await withInstance({}, async (instance) => {
        const foreign = "https://elsewhere.example/oauth/authorize?client_id=a";
        const browser = new Browser(instance, "192.0.2.50");
        // The witness: a return_to on this instance is carried.
        expect(
          carried(await (await browser.get(throughSignIn(AUTHORIZE))).text()),
        ).toEqual([AUTHORIZE]);
        expect(
          carried(await (await browser.get(throughSignIn(foreign))).text()),
        ).toEqual(["/"]);
        expect(
          carried(
            await (
              await browser.get(
                `/setup?return_to=${encodeURIComponent(foreign)}`,
              )
            ).text(),
          ),
        ).toEqual(["/"]);

        const exchanged = await browser.post("/setup/exchange", [
          ["code", await instance.code()],
          ["return_to", foreign],
        ]);
        expect(location(exchanged)).toBe("/setup");
        const claimed = await browser.post("/setup/claim", [
          ["username", OWNER.username],
          ["password", OWNER.password],
          ["confirm_password", OWNER.password],
          ["return_to", foreign],
        ]);
        expect(location(claimed)).toBe("/auth/sign-in");
      });
    },
    BUDGET_MS,
  );

  it(
    "refuses return_to on POST /owner without consuming the setup code",
    async () => {
      await withInstance({}, async (instance) => {
        const code = await instance.code();
        const owner = (body: Record<string, string>) =>
          fetch(`${instance.url}/owner`, {
            method: "POST",
            headers: { "content-type": "application/json" },
            body: JSON.stringify(body),
          });
        const refused = await owner({ ...OWNER, code, return_to: AUTHORIZE });
        expect(refused.status).toBe(400);
        const body = (await refused.json()) as {
          error: { code: string; details: { unknown_body_fields: string[] } };
        };
        expect(body.error.code).toBe("validation_error");
        expect(body.error.details.unknown_body_fields).toEqual(["return_to"]);
        expect((await owner({ ...OWNER, code })).status).toBe(201);
      });
    },
    BUDGET_MS,
  );

  it(
    "refuses return_to in a JSON body on POST /setup/exchange and POST /setup/claim without spending the setup code",
    async () => {
      await withInstance({}, async (instance) => {
        const code = await instance.code();
        const json = (path: string, body: Record<string, unknown>) =>
          fetch(`${instance.url}${path}`, {
            method: "POST",
            headers: {
              "content-type": "application/json",
              origin: instance.origin,
              [CLIENT]: "192.0.2.80",
            },
            body: JSON.stringify(body),
          });
        const refused = async (path: string, body: Record<string, unknown>) => {
          const answer = await json(path, body);
          expect(answer.status, path).toBe(400);
          const error = (
            (await answer.json()) as {
              error: {
                code: string;
                details: { unknown_body_fields: string[] };
              };
            }
          ).error;
          expect(error.code, path).toBe("validation_error");
          expect(error.details.unknown_body_fields, path).toEqual([
            "return_to",
          ]);
        };
        for (const back of [AUTHORIZE, 5]) {
          await refused("/setup/exchange", { code, return_to: back });
          await refused("/setup/claim", { ...OWNER, code, return_to: back });
        }
        // The witness: the same bodies without return_to exchange the code
        // and claim the instance.
        expect((await json("/setup/exchange", { code })).status).toBe(200);
        expect((await json("/setup/claim", { ...OWNER, code })).status).toBe(
          201,
        );
      });
    },
    BUDGET_MS,
  );

  it(
    "refuses a code form that names a purpose other than recovery, or recovery with return_to, without spending the setup code",
    async () => {
      await withInstance({}, async (instance) => {
        const browser = new Browser(instance, "192.0.2.81");
        const code = await instance.code();
        for (const fields of [
          [
            ["code", code],
            ["purpose", "setup"],
          ],
          [
            ["code", code],
            ["purpose", "recovery"],
            ["return_to", AUTHORIZE],
          ],
        ] as [string, string][][]) {
          const answer = await browser.post("/setup/exchange", fields);
          expect(answer.status).toBe(400);
        }
        expect(browser.holds("marfa_setup")).toBe(false);
        // The witness: the setup code form exchanges the same code.
        const exchanged = await browser.post("/setup/exchange", [
          ["code", code],
          ["return_to", AUTHORIZE],
        ]);
        expect(exchanged.status).toBe(303);
        expect(browser.holds("marfa_setup")).toBe(true);
      });
    },
    BUDGET_MS,
  );
});

describe("a claim another tab or a refused sign-in finished", () => {
  it(
    "answers a second tab's setup forms with the claimed notice, whose sign-in continues to return_to, and spends no recovery attempt",
    async () => {
      await withInstance({ MARFA_OWNER_RECOVERY: "true" }, async (instance) => {
        const first = new Browser(instance, "192.0.2.60");
        const second = new Browser(instance, "192.0.2.61");
        const code = await instance.code();
        for (const tab of [first, second]) {
          const exchanged = await tab.post("/setup/exchange", [
            ["code", code],
            ["return_to", AUTHORIZE],
          ]);
          expect(exchanged.status).toBe(303);
        }
        const claimed = await first.post("/setup/claim", [
          ["username", OWNER.username],
          ["password", OWNER.password],
          ["confirm_password", OWNER.password],
          ["return_to", AUTHORIZE],
        ]);
        expect(location(claimed)).toBe(AUTHORIZE);

        const notices = [
          await second.post("/setup/claim", [
            ["username", "another"],
            ["password", "another owner password"],
            ["confirm_password", "another owner password"],
            ["return_to", AUTHORIZE],
          ]),
          await second.post("/setup/exchange", [
            ["code", code],
            ["return_to", AUTHORIZE],
          ]),
          await second.post("/setup/exchange", [
            ["code", "   "],
            ["return_to", AUTHORIZE],
          ]),
          await second.get(`/setup?return_to=${encodeURIComponent(AUTHORIZE)}`),
        ];
        for (const notice of notices) {
          const html = await notice.text();
          expect(visibleText(html)).toContain(
            "This Marfa already has an owner",
          );
          expect(links(html)).toContain(throughSignIn(AUTHORIZE));
        }
        expect(notices.map((notice) => notice.status)).toEqual([
          409, 409, 409, 200,
        ]);

        const signInHtml = await (
          await second.get(throughSignIn(AUTHORIZE))
        ).text();
        expect(signInHtml).toContain('name="password"');
        expect(carried(signInHtml)).toEqual([AUTHORIZE]);
        const signedIn = await second.post("/auth/sign-in", [
          ["username", OWNER.username],
          ["password", OWNER.password],
          ["return_to", AUTHORIZE],
        ]);
        expect(location(signedIn)).toBe(AUTHORIZE);

        const stale = new Browser(instance, "192.0.2.62");
        for (let i = 0; i < 11; i++) {
          const answer = await stale.post("/setup/exchange", [
            ["code", `STALE-CODE-${String(i)}`],
            ["return_to", AUTHORIZE],
          ]);
          expect(answer.status).toBe(409);
        }
        const recovery = (browser: Browser) =>
          browser.post("/setup/exchange", [
            ["code", "WRONG-RECOVERY"],
            ["purpose", "recovery"],
          ]);
        expect((await recovery(stale)).status).toBe(401);
        // The witness: ten recovery codes spend an address's attempts.
        const spender = new Browser(instance, "192.0.2.63");
        for (let i = 0; i < 10; i++)
          expect((await recovery(spender)).status).toBe(401);
        expect((await recovery(spender)).status).toBe(429);
      });
    },
    BUDGET_MS,
  );

  it(
    "reads a code form from a plain /setup page left open while the instance was claimed as a setup code, with or without its return_to, and spends no recovery attempt",
    async () => {
      await withInstance({ MARFA_OWNER_RECOVERY: "true" }, async (instance) => {
        const stale = new Browser(instance, "192.0.2.64");
        const setupHtml = await (await stale.get("/setup")).text();
        expect(setupHtml).toContain('action="/setup/exchange"');
        const setupForm = hiddenFields(setupHtml);
        const owner = await fetch(`${instance.url}/owner`, {
          method: "POST",
          headers: { "content-type": "application/json" },
          body: JSON.stringify({ ...OWNER, code: await instance.code() }),
        });
        expect(owner.status).toBe(201);
        await instance.restart();
        const recoveryHtml = await (await stale.get("/setup")).text();
        expect(visibleText(recoveryHtml)).toContain("Recover your account");
        const recoveryForm = hiddenFields(recoveryHtml);

        for (let i = 0; i < 11; i++) {
          const answer = await stale.post("/setup/exchange", [
            ...(i === 0 ? setupForm : []),
            ["code", `STALE-CODE-${String(i)}`],
          ]);
          expect(answer.status).toBe(409);
          expect(visibleText(await answer.text())).toContain(
            "This Marfa already has an owner",
          );
        }
        const recovery = (browser: Browser) =>
          browser.post("/setup/exchange", [
            ...recoveryForm,
            ["code", "WRONG-RECOVERY"],
          ]);
        expect((await recovery(stale)).status).toBe(401);
        // The witness: ten codes from the recovery page's form spend an
        // address's attempts.
        const spender = new Browser(instance, "192.0.2.65");
        for (let i = 0; i < 10; i++)
          expect((await recovery(spender)).status).toBe(401);
        expect((await recovery(spender)).status).toBe(429);
      });
    },
    BUDGET_MS,
  );

  it(
    "sends a claim whose sign-in is refused to the sign-in page that continues to return_to",
    async () => {
      await withInstance({}, async (instance) => {
        const address = "192.0.2.70";
        for (let i = 0; i < 10; i++) {
          const refused = await postSignInForm(
            instance.url,
            instance.origin,
            { ...OWNER, password: "incorrect password" },
            { [CLIENT]: address },
          );
          expect(signInOutcome(refused)).toBe("invalid_credentials");
        }
        const browser = new Browser(instance, address);
        const exchanged = await browser.post("/setup/exchange", [
          ["code", await instance.code()],
          ["return_to", AUTHORIZE],
        ]);
        expect(exchanged.status).toBe(303);
        const claimed = await browser.post("/setup/claim", [
          ["username", OWNER.username],
          ["password", OWNER.password],
          ["confirm_password", OWNER.password],
          ["return_to", AUTHORIZE],
        ]);
        expect(location(claimed)).toBe(throughSignIn(AUTHORIZE));
        expect(browser.holds("marfa_session")).toBe(false);

        const signInHtml = await (await browser.get(location(claimed))).text();
        expect(carried(signInHtml)).toEqual([AUTHORIZE]);
        const elsewhere = new Browser(instance, "192.0.2.71");
        const signedIn = await elsewhere.post("/auth/sign-in", [
          ["username", OWNER.username],
          ["password", OWNER.password],
          ["return_to", AUTHORIZE],
        ]);
        expect(location(signedIn)).toBe(AUTHORIZE);
      });
    },
    BUDGET_MS,
  );

  it(
    "keeps return_to through a handoff link, refuses one setup refuses, and claims on to the app",
    async () => {
      await withInstance({}, async (instance) => {
        const opened = async (
          browser: Browser,
          search: string,
        ): Promise<string> => {
          const page = await browser.get(`/setup${search}`);
          expect(page.status).toBe(200);
          const run = runPageScript(
            scriptOf(await page.text()),
            {
              pathname: "/setup",
              search,
              hash: `#handoff=${await instance.ticket()}`,
            },
            (path, init) => browser.scriptRequest(path, init),
          );
          await run.settled();
          expect(run.replaced).toHaveLength(1);
          return run.replaced[0]!;
        };

        // A return_to that leaves the instance is read as the default after the handoff.
        const outside = new Browser(instance, "192.0.2.80");
        const outsideSearch = `?return_to=${encodeURIComponent("https://elsewhere.example/oauth/authorize")}`;
        const outsideTarget = await opened(outside, outsideSearch);
        expect(outsideTarget).toBe(`/setup${outsideSearch}`);
        expect(outside.holds("marfa_setup")).toBe(true);
        const outsideHtml = await (await outside.get(outsideTarget)).text();
        expect(carried(outsideHtml)).toEqual(["/"]);

        // The same handoff link with no query string loads plain setup.
        const plain = new Browser(instance, "192.0.2.81");
        expect(await opened(plain, "")).toBe("/setup");

        // The app's own request, encoded as the app wrote it, reaches the claim form and the claim continues to it.
        const browser = new Browser(instance, "192.0.2.82");
        const search = `?return_to=${encodeURIComponent(AUTHORIZE)}`;
        const target = await opened(browser, search);
        expect(target).toBe(`/setup${search}`);
        const details = await browser.get(target);
        expect(details.status).toBe(200);
        const html = await details.text();
        expect(html).toContain('id="owner-form"');
        expect(carried(html)).toEqual([AUTHORIZE]);
        const claimed = await browser.post("/setup/claim", [
          ["username", OWNER.username],
          ["password", OWNER.password],
          ["confirm_password", OWNER.password],
          ["name", ""],
          ["return_to", AUTHORIZE],
        ]);
        expect(location(claimed)).toBe(AUTHORIZE);
        expect(browser.holds("marfa_session")).toBe(true);
      });
    },
    BUDGET_MS,
  );
});

describe("GET /health on an instance with no owner", () => {
  it(
    "answers claimed false to a caller with no credential, and true once the instance is claimed",
    async () => {
      await withInstance({}, async (instance) => {
        const claimed = async () =>
          (
            (await (await fetch(`${instance.url}/health`)).json()) as {
              claimed: unknown;
            }
          ).claimed;
        expect(await claimed()).toBe(false);
        const owner = await fetch(`${instance.url}/owner`, {
          method: "POST",
          headers: { "content-type": "application/json" },
          body: JSON.stringify({ ...OWNER, code: await instance.code() }),
        });
        expect(owner.status).toBe(201);
        expect(await claimed()).toBe(true);
      });
    },
    BUDGET_MS,
  );
});
