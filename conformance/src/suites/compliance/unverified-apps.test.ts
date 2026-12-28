import { readControls, readRows } from "../../utils/approval-form.js";
import {
  serveClientDocuments,
  type ClientDocuments,
} from "../../utils/client-documents.js";
import { checkDeviceCode } from "../../utils/device-check.js";
import {
  appMarks,
  pageField,
  pageFields,
  visibleLines,
  visibleText,
} from "../../utils/page-html.js";
import { approveAsDrawn, signIn } from "../../utils/signed-in.js";
import { TEST_OWNER } from "../../utils/target.js";
import { describe, it, expect, beforeAll, afterAll } from "vitest";
import {
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  type FreshServer,
} from "../../utils/fresh-server.js";

// A server of its own: approving needs the owner signed in, and an instance has one owner.
let server: FreshServer | undefined;
let origin: string;
let cookie: string;
let documents: ClientDocuments | undefined;

const CALLBACK = "http://127.0.0.1:9/callback";
const UNVERIFIED = "Unverified: any app can use this name.";
const BACK_TO_THE_DEVICE = "It sends you back to an app on this device.";
const NOT_REVIEWED =
  "The app’s name comes from this website. Marfa hasn’t reviewed the app.";
const HOST = "website.marked-apps.example";
const DAY_MS = 24 * 60 * 60_000;
const DEVICE_GRANT = "urn:ietf:params:oauth:grant-type:device_code";

beforeAll(async () => {
  server = await bootFreshServer("unverified-apps");
  const discovery = await fetch(
    `${server.apiUrl}/.well-known/oauth-authorization-server`,
  );
  const { issuer } = (await discovery.json()) as { issuer: string };
  origin = new URL(issuer).origin;
  cookie = await signIn(server, origin);
  documents = await serveClientDocuments(server, HOST);
}, 2 * FRESH_SERVER_TIMEOUT_MS);

afterAll(async () => {
  await documents?.close();
  await server?.stop();
}, 2 * FRESH_SERVER_TIMEOUT_MS);

interface Registered {
  clientId: string;
}

async function register(
  name: string,
  grantTypes: string[],
  redirects: string[] = [CALLBACK],
): Promise<Registered> {
  const response = await fetch(`${server!.apiUrl}/oauth/register`, {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify({
      client_name: name,
      application_type: "native",
      redirect_uris: redirects,
      grant_types: grantTypes,
      response_types: grantTypes.includes("authorization_code") ? ["code"] : [],
      token_endpoint_auth_method: "none",
    }),
  });
  expect(response.status).toBe(201);
  const body = (await response.json()) as { client_id: string };
  return { clientId: body.client_id };
}

function authorizeUrl(
  clientId: string,
  scope = "core.note:read",
  redirect = CALLBACK,
): string {
  return `${server!.apiUrl}/oauth/authorize?${new URLSearchParams({
    response_type: "code",
    client_id: clientId,
    redirect_uri: redirect,
    scope,
    state: "unverified-apps",
    code_challenge: "0123456789012345678901234567890123456789012",
    code_challenge_method: "S256",
  }).toString()}`;
}

async function sentTo(response: Response): Promise<URL> {
  const where =
    response.status === 302
      ? response.headers.get("location")
      : ((await response.json()) as { url?: string }).url;
  expect(where, `authorize answered ${String(response.status)}`).toBeTruthy();
  return new URL(where ?? "", server!.apiUrl);
}

async function consentUrl(
  clientId: string,
  scope?: string,
  redirect?: string,
): Promise<URL> {
  const authorize = await fetch(authorizeUrl(clientId, scope, redirect), {
    redirect: "manual",
    headers: { cookie },
  });
  const consent = await sentTo(authorize);
  expect(consent.pathname).toBe("/auth/consent");
  return consent;
}

async function consentPage(
  clientId: string,
  scope?: string,
  redirect?: string,
): Promise<string> {
  const consent = await consentUrl(clientId, scope, redirect);
  const page = await fetch(consent, { headers: { cookie } });
  expect(page.status).toBe(200);
  return page.text();
}

async function signInUrl(clientId: string, redirect?: string): Promise<URL> {
  const authorize = await fetch(authorizeUrl(clientId, undefined, redirect), {
    redirect: "manual",
  });
  const signIn = await sentTo(authorize);
  expect(signIn.pathname).toBe("/auth/sign-in");
  return signIn;
}

async function pageAt(url: URL): Promise<string> {
  const page = await fetch(url);
  expect(page.status).toBe(200);
  return page.text();
}

async function signInPage(
  clientId: string,
  redirect?: string,
): Promise<string> {
  return pageAt(await signInUrl(clientId, redirect));
}

async function sendSignInForm(html: string, password: string): Promise<URL> {
  const answer = await fetch(`${server!.apiUrl}/auth/sign-in`, {
    method: "POST",
    redirect: "manual",
    headers: { "content-type": "application/x-www-form-urlencoded", origin },
    body: new URLSearchParams([
      ...pageFields(html)
        .filter(({ type }) => type === "hidden")
        .map(({ name, value }): [string, string] => [name, value ?? ""]),
      ["username", TEST_OWNER.username],
      ["password", password],
    ]),
  });
  expect(answer.status).toBe(302);
  return new URL(answer.headers.get("location") ?? "", server!.apiUrl);
}

async function deviceApprovalPage(
  app: Registered,
  scope = "core.note:read",
): Promise<string> {
  const code = await fetch(`${server!.apiUrl}/oauth/device-authorization`, {
    method: "POST",
    headers: { "content-type": "application/x-www-form-urlencoded" },
    body: new URLSearchParams({ scope, client_id: app.clientId }),
  });
  expect(code.status).toBe(200);
  const { user_code: userCode } = (await code.json()) as { user_code: string };
  await checkDeviceCode(server!.apiUrl, origin, cookie, userCode);
  const page = await fetch(
    `${server!.apiUrl}/auth/device/consent?user_code=${encodeURIComponent(userCode)}`,
    { headers: { cookie }, redirect: "manual" },
  );
  expect(page.status).toBe(200);
  return page.text();
}

interface Published {
  clientId: string;
  website: string;
  back: string;
}

function placesLines(page: string): string[] {
  return visibleLines(page).filter((line) => line.includes("lets it send you"));
}

function publish(
  from: ClientDocuments,
  name: string,
  others: string[] = [],
  grantTypes: string[] = ["authorization_code"],
): Published {
  const document = (back: string[]) => ({
    client_name: name,
    application_type: "native",
    redirect_uris: back,
    grant_types: grantTypes,
    response_types: grantTypes.includes("authorization_code") ? ["code"] : [],
    token_endpoint_auth_method: "none",
    scope: "core.note:read",
  });
  const clientId = from.publish(document([]));
  const { host: website, origin: own } = new URL(clientId);
  const back = `${own}/callback`;
  from.replace(clientId, document([...others, back]));
  return { clientId, website, back };
}

describe("an app a person approves", () => {
  it("is marked unverified on the consent page, with where the request sends the person", async () => {
    const app = await register("Consent App", ["authorization_code"]);
    const page = await consentPage(app.clientId);
    expect(visibleLines(page)).toContain("Allow Consent App?");
    expect(appMarks(page, "Consent App")).toEqual([
      `${UNVERIFIED} ${BACK_TO_THE_DEVICE}`,
    ]);
  });

  it("is marked unverified on the sign-in page, with where the request sends the person", async () => {
    const app = await register("Sign-In App", ["authorization_code"]);
    const page = await signInPage(app.clientId);
    expect(visibleLines(page)).toContain(
      "Sign-In App wants to connect to your Marfa.",
    );
    expect(appMarks(page, "Sign-In App")).toEqual([
      `${UNVERIFIED} ${BACK_TO_THE_DEVICE}`,
    ]);
  });

  it("is marked unverified on the device approval page, an app its website verifies on the consent page included", async () => {
    const app = await register("Device App", [DEVICE_GRANT]);
    const page = await deviceApprovalPage(app);
    expect(visibleLines(page)).toContain(
      "Device App wants to connect to your Marfa.",
    );
    expect(appMarks(page, "Device App")).toEqual([UNVERIFIED]);

    const published = publish(documents!, "Both Ways App", undefined, [
      "authorization_code",
      DEVICE_GRANT,
    ]);
    const { clientId, website, back } = published;
    expect(
      appMarks(await consentPage(clientId, undefined, back), "Both Ways App"),
    ).toEqual([`Verified website: ${website} ${NOT_REVIEWED}`]);
    expect(
      appMarks(await deviceApprovalPage({ clientId }), "Both Ways App"),
    ).toEqual([UNVERIFIED]);
  });

  it("is verified for its website on the consent page and the sign-in page when its document and every redirect are on that website", async () => {
    const { clientId, website, back } = publish(documents!, "Website App");
    expect(website).toMatch(new RegExp(`^${HOST}:\\d+$`));
    const consent = await consentPage(clientId, undefined, back);
    expect(visibleLines(consent)).toContain("Allow Website App?");
    expect(appMarks(consent, "Website App")).toEqual([
      `Verified website: ${website} ${NOT_REVIEWED}`,
    ]);
    const signInHtml = await signInPage(clientId, back);
    expect(appMarks(signInHtml, "Website App")).toEqual([
      `Verified website: ${website}`,
    ]);
    for (const page of [consent, signInHtml]) {
      expect(page).not.toContain("sends you back");
    }
  });

  it.each([
    ["in a private-use scheme", "com.example.notes:/callback"],
    ["on the loopback", CALLBACK],
    ["on another host", "https://elsewhere.example/callback"],
    ["on another port", `https://${HOST}/callback`],
  ])(
    "is unverified when its document also lists a redirect %s",
    async (_, other) => {
      const { clientId, website, back } = publish(documents!, "Mixed App", [
        other,
      ]);
      const marked = [`${UNVERIFIED} It sends you back to ${website}.`];
      expect(
        appMarks(await consentPage(clientId, undefined, back), "Mixed App"),
      ).toEqual(marked);
      expect(appMarks(await signInPage(clientId, back), "Mixed App")).toEqual(
        marked,
      );
    },
  );

  it("is unverified when it registered itself, though every redirect is on one website", async () => {
    const back = `https://${HOST}/callback`;
    const app = await register(
      "Registered App",
      ["authorization_code"],
      [back],
    );
    const marked = [`${UNVERIFIED} It sends you back to ${HOST}.`];
    expect(
      appMarks(
        await consentPage(app.clientId, undefined, back),
        "Registered App",
      ),
    ).toEqual(marked);
    expect(
      appMarks(await signInPage(app.clientId, back), "Registered App"),
    ).toEqual(marked);
  });

  it("is said to send the person where this request goes, not to a website it also lists", async () => {
    const website = "https://trusted.example/callback";
    const app = await register(
      "Borrowing App",
      ["authorization_code"],
      [website, CALLBACK, "com.example.borrowing:/callback"],
    );
    const marks = async (redirect: string) =>
      appMarks(
        await consentPage(app.clientId, undefined, redirect),
        "Borrowing App",
      );
    // The witness: the same app's request to the website names it.
    expect(await marks(website)).toEqual([
      `${UNVERIFIED} It sends you back to trusted.example.`,
    ]);
    for (const redirect of [CALLBACK, "com.example.borrowing:/callback"]) {
      expect(await marks(redirect)).toEqual([
        `${UNVERIFIED} ${BACK_TO_THE_DEVICE}`,
      ]);
    }
  });

  it("is said to have every other place its approval covers, each once, on the consent page and the device approval page", async () => {
    const website = "https://first.example/callback";
    const app = await register(
      "Many Places App",
      ["authorization_code", DEVICE_GRANT],
      [
        CALLBACK,
        website,
        "https://first.example/other",
        "com.example.places:/callback",
        "https://second.example:8443/callback",
      ],
    );
    expect(placesLines(await consentPage(app.clientId))).toEqual([
      "Allowing it also lets it send you to first.example and second.example:8443.",
    ]);
    expect(
      placesLines(await consentPage(app.clientId, undefined, website)),
    ).toEqual([
      "Allowing it also lets it send you to second.example:8443 and an app on this device.",
    ]);
    expect(placesLines(await deviceApprovalPage(app))).toEqual([
      "Allowing it also lets it send you to first.example, second.example:8443 and an app on this device.",
    ]);

    const hosts = Array.from({ length: 9 }, (_, n) => `site-${n}.example`);
    const full = await register(
      "Ten Places App",
      ["authorization_code"],
      [CALLBACK, ...hosts.map((host) => `https://${host}/callback`)],
    );
    const lines = visibleLines(await consentPage(full.clientId));
    expect(lines.filter((line) => /^site-\d\.example$/.test(line))).toEqual(
      hosts,
    );

    const single = await register("One Place App", ["authorization_code"]);
    expect(placesLines(await consentPage(single.clientId))).toEqual([]);
  });

  it("is said to have no place on the device approval page when it registered itself without the authorization code grant", async () => {
    const website = "https://unreachable.example/callback";
    const places = async (grantTypes: string[]) => {
      const app = await register("Device Places App", grantTypes, [
        website,
        CALLBACK,
      ]);
      return placesLines(await deviceApprovalPage(app));
    };
    // The witness: the same app with the grant.
    expect(await places(["authorization_code", DEVICE_GRANT])).toEqual([
      "Allowing it also lets it send you to unreachable.example and an app on this device.",
    ]);
    expect(await places([DEVICE_GRANT])).toEqual([]);

    // A document can add the grant later, under the same approval.
    const documented = publish(
      documents!,
      "Documented Device App",
      [CALLBACK],
      [DEVICE_GRANT],
    );
    expect(placesLines(await deviceApprovalPage(documented))).toEqual([
      `Its details come from ${HOST}. Allowing it also lets it send you to ${documented.website} and an app on this device.`,
    ]);
  });

  it("cannot write the mark itself, whatever name it picks", async () => {
    const name = `Notes (Verified website: ${HOST})`;
    const app = await register(name, ["authorization_code", DEVICE_GRANT]);
    const marked = `${UNVERIFIED} ${BACK_TO_THE_DEVICE}`;
    const consent = await consentPage(app.clientId);
    expect(visibleLines(consent)).toContain(`Allow ${name}?`);
    expect(appMarks(consent, name)).toEqual([marked]);
    expect(appMarks(await signInPage(app.clientId), name)).toEqual([marked]);
    expect(appMarks(await deviceApprovalPage(app), name)).toEqual([UNVERIFIED]);
  });

  it("is named on the sign-in page, and again after a wrong password, only for the request the person goes on to", async () => {
    const { clientId, website, back } = publish(documents!, "Next App");
    const verified = [`Verified website: ${website}`];
    const signIn = await signInUrl(clientId, back);
    // The witness: the page the instance sent the person to names the app.
    const genuine = await pageAt(signIn);
    expect(appMarks(genuine, "Next App")).toEqual(verified);
    const retried = await sendSignInForm(genuine, "not the password");
    const again = await pageAt(retried);
    expect(retried.searchParams.get("error")).toBe("invalid_credentials");
    expect(appMarks(again, "Next App")).toEqual(verified);
    const landed = await sendSignInForm(again, TEST_OWNER.password);
    expect(landed.pathname).toBe("/oauth/authorize");
    expect(landed.searchParams.get("client_id")).toBe(clientId);
    expect(landed.searchParams.get("redirect_uri")).toBe(back);

    const request = signIn.searchParams.get("return_to") ?? "";
    const other = await register("Other App", ["authorization_code"]);
    const pathOf = (url: URL) => `${url.pathname}${url.search}`;
    const edited = (name: string, value: string) => {
      const url = new URL(request, server!.apiUrl);
      url.searchParams.set(name, value);
      return pathOf(url);
    };
    const otherRequest = pathOf(new URL(authorizeUrl(other.clientId)));
    for (const elsewhere of [
      otherRequest,
      edited("client_id", other.clientId),
      edited("redirect_uri", CALLBACK),
      edited("scope", "core.note:write"),
      edited("state", "another"),
      "/auth/device/check?user_code=ABCD-EFGH",
      `https://elsewhere.example${request}`,
    ]) {
      const swapped = new URL(signIn);
      swapped.searchParams.set("return_to", elsewhere);
      const signed = new URL(request, server!.apiUrl).search;
      const beside = new URL(`/auth/sign-in${signed}`, server!.apiUrl);
      beside.searchParams.set("authorization", signed.slice(1));
      beside.searchParams.set("return_to", elsewhere);
      for (const address of [swapped, beside]) {
        const page = await pageAt(address);
        expect(visibleText(page), elsewhere).not.toContain("Next App");
        expect(appMarks(page, "Next App"), elsewhere).toEqual([]);
        expect(pageField(page, "password"), elsewhere).toBeDefined();
      }
    }

    const swapped = new URL(signIn);
    swapped.searchParams.set("return_to", otherRequest);
    const refused = await sendSignInForm(
      await pageAt(swapped),
      "not the password",
    );
    expect(refused.searchParams.get("error")).toBe("invalid_credentials");
    const redrawn = await pageAt(refused);
    expect(visibleText(redrawn)).not.toContain("Next App");
    expect(pathOf(await sendSignInForm(redrawn, TEST_OWNER.password))).toBe(
      otherRequest,
    );
  });

  it("loses the mark once its document was fetched more than a day ago and its website no longer answers", async () => {
    const site = await serveClientDocuments(
      server!,
      "gone.marked-apps.example",
    );
    const { clientId, website, back } = publish(site, "Gone App");
    const marks = async () => [
      ...appMarks(
        await consentPage(clientId, "core.task:read", back),
        "Gone App",
      ),
      ...appMarks(await signInPage(clientId, back), "Gone App"),
    ];
    try {
      // Approved, because an app with no approval is removed before its document is a day old.
      const asked = await consentUrl(clientId, undefined, back);
      const approved = await approveAsDrawn(server!, origin, cookie, asked);
      expect(approved?.searchParams.get("code")).toBeTruthy();
      expect(await marks()).toEqual([
        `Verified website: ${website} ${NOT_REVIEWED}`,
        `Verified website: ${website}`,
      ]);
    } finally {
      await site.close();
    }
    await server!.advanceClock(DAY_MS - 60 * 60_000);
    cookie = await signIn(server!, origin);
    expect(await marks()).toEqual([
      `Verified website: ${website} ${NOT_REVIEWED}`,
      `Verified website: ${website}`,
    ]);
    await server!.advanceClock(2 * 60 * 60_000);
    cookie = await signIn(server!, origin);
    const marked = `${UNVERIFIED} It sends you back to ${website}.`;
    expect(await marks()).toEqual([marked, marked]);
  });
});

function rowLines(html: string): Map<string, string> {
  const rows = new Map<string, string>();
  for (const { control, text } of readRows(html)) {
    if (control.name === "admin") continue;
    const name = control.label ?? "";
    const after = text.slice(text.lastIndexOf(name) + name.length).trim();
    for (const literal of control.tag === "select"
      ? control.options.map((o) => o.value).filter((v) => v !== "")
      : [control.value])
      rows.set(literal, `${name} | ${after}`);
  }
  return rows;
}

describe("a grant a person reads", () => {
  it("is named in the same words on the consent page and the device approval page, reach included", async () => {
    const registered = await fetch(`${server!.apiUrl}/types`, {
      method: "POST",
      headers: {
        authorization: `Bearer ${server!.workingKey}`,
        "content-type": "application/json",
      },
      body: JSON.stringify({
        id: "user.conformance_recipe",
        label: "Conformance recipe",
        fields: { title: { type: "string" } },
      }),
    });
    expect(registered.status, await registered.clone().text()).toBe(201);
    const scope = "core.note:read core.note:write user.*:read audit.read";
    const browser = await register("Same Words App", ["authorization_code"]);
    const device = await register("Same Words Device", [DEVICE_GRANT]);
    const consentPageHtml = await consentPage(browser.clientId, scope);
    const consent = rowLines(consentPageHtml);
    const approval = rowLines(await deviceApprovalPage(device, scope));
    expect([...consent.keys()].sort()).toEqual(scope.split(" ").sort());
    expect(Object.fromEntries(approval)).toEqual(Object.fromEntries(consent));
    const notes = readControls(consentPageHtml).find(
      (c) => c.tag === "select" && c.label === "Note",
    );
    expect(notes?.options.map((o) => [o.value, o.label])).toEqual([
      ["core.note:write", "Read and Edit"],
      ["core.note:read", "Read Only"],
      ["", "No Access"],
    ]);
    expect(consent.get("user.*:read")).toContain("Conformance recipe");
    expect(consent.get("user.*:read")).toMatch(/later|add/i);
    expect(consent.get("core.note:read")).not.toMatch(/later|today/i);
  });
});
