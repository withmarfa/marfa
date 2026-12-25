import { afterEach, describe, expect, it, vi } from "vitest";
import {
  CONTRACT_HEADER,
  CONTRACT_VERSION,
  ContractMismatchError,
  createClient,
  createSignIn,
  readAuthorizationServer,
  SignInInterruptedError,
  SignInMismatchError,
  SignInRefusedError,
} from "./index.js";

const ISSUER = "https://marfa.example";
const MARFA = { [CONTRACT_HEADER]: String(CONTRACT_VERSION) };

const documentOf = (issuer: string) => ({
  issuer,
  authorization_endpoint: `${issuer}/oauth/authorize`,
  token_endpoint: `${issuer}/oauth/token`,
  registration_endpoint: `${issuer}/oauth/register`,
  revocation_endpoint: `${issuer}/oauth/revoke`,
  scopes_supported: ["core.note:read", "offline_access"],
  response_types_supported: ["code"],
  code_challenge_methods_supported: ["S256"],
});
const DOCUMENT = documentOf(ISSUER);

const answer = (
  body: unknown,
  status = 200,
  headers: Record<string, string> = MARFA,
) =>
  new Response(typeof body === "string" ? body : JSON.stringify(body), {
    status,
    headers,
  });

const tokens = (refresh_token?: string) => ({
  access_token: `marfa_at_for_${String(refresh_token)}`,
  token_type: "Bearer",
  expires_in: 3600,
  scope: "core.note:read offline_access",
  refresh_token,
});

function stubServer(
  reply: (request: Request) => Response | Promise<Response> = () =>
    answer(DOCUMENT),
) {
  const sent: { request: Request; body: string }[] = [];
  const fetch = async (input: string | URL | Request, init?: RequestInit) => {
    const request = new Request(input, init);
    sent.push({ request, body: await request.clone().text() });
    return reply(request);
  };
  return { sent, fetch };
}

const signInAt = (server: { fetch: typeof globalThis.fetch }, timeoutMs = 60) =>
  createSignIn({ server: DOCUMENT, fetch: server.fetch, timeoutMs });

const read = (server: { fetch: typeof globalThis.fetch }) =>
  readAuthorizationServer(ISSUER, { fetch: server.fetch });

const ask = {
  clientId: "c",
  redirectUri: "http://127.0.0.1:4000/callback",
  scope: "core.note:read offline_access",
};

afterEach(() => {
  vi.useRealTimers();
});

describe("reading the metadata", () => {
  it("reads a document with and without the contract header, which a web page cannot see", async () => {
    for (const headers of [MARFA, {}]) {
      const server = stubServer(() => answer(DOCUMENT, 200, headers));
      expect(await read(server)).toEqual(DOCUMENT);
      expect(server.sent[0]?.request.url).toBe(
        `${ISSUER}/.well-known/oauth-authorization-server`,
      );
      expect(server.sent[0]?.request.redirect).toBe("manual");
      expect(server.sent[0]?.request.credentials).toBe("omit");
    }
  });

  it("names the other issuer of a Marfa whose sign-in address is elsewhere", async () => {
    const server = stubServer(() => answer(documentOf("https://home.example")));
    await expect(read(server)).rejects.toMatchObject({
      name: "SignInMismatchError",
      reason: "another_issuer",
      issuer: "https://home.example",
    });
  });

  it.each([
    [
      "an endpoint off the issuer",
      { token_endpoint: "https://marfa.example.evil/oauth/token" },
    ],
    ["no S256", { code_challenge_methods_supported: ["plain"] }],
    ["no code flow", { response_types_supported: ["token"] }],
    ["an issuer that is no origin", documentOf(`${ISSUER}/marfa`)],
    ["no list of scopes", { scopes_supported: "core.note:read" }],
  ])("refuses a document with %s", async (_, change) => {
    const server = stubServer(() => answer({ ...DOCUMENT, ...change }));
    await expect(read(server)).rejects.toMatchObject({
      name: "SignInMismatchError",
      reason: "not_authorization_server",
    });
  });

  it("refuses a page of HTML, and an address with no document", async () => {
    for (const status of [200, 404]) {
      const server = stubServer(() => answer("<html>hello</html>", status, {}));
      await expect(read(server)).rejects.toMatchObject({
        reason: "not_authorization_server",
      });
    }
  });

  it("follows no redirect, shown as a status or hidden as a browser does", async () => {
    const hidden = Object.defineProperties(new Response(null), {
      type: { value: "opaqueredirect" },
      status: { value: 0 },
    });
    const shown = new Response(null, {
      status: 301,
      headers: { Location: `${ISSUER}/` },
    });
    for (const response of [hidden, shown]) {
      await expect(read(stubServer(() => response))).rejects.toMatchObject({
        name: "SignInMismatchError",
        reason: "redirected",
      });
    }
  });

  it("refuses another contract version", async () => {
    const server = stubServer(() =>
      answer(DOCUMENT, 200, {
        [CONTRACT_HEADER]: String(CONTRACT_VERSION + 1),
      }),
    );
    await expect(read(server)).rejects.toBeInstanceOf(ContractMismatchError);
  });

  it("tells a gateway's failure from a refusal by Marfa", async () => {
    await expect(
      read(stubServer(() => answer("<html>bad gateway</html>", 502, {}))),
    ).rejects.toMatchObject({ name: "SignInInterruptedError", status: 502 });
    const limited = answer(
      { error: { code: "rate_limited", message: "Slow down" } },
      429,
      { ...MARFA, "Retry-After": "7" },
    );
    await expect(read(stubServer(() => limited))).rejects.toMatchObject({
      name: "SignInRefusedError",
      status: 429,
      code: "rate_limited",
      message: "Slow down",
      retryAfter: 7,
    });
  });

  it("takes an origin alone, and sends nothing for any other address", async () => {
    const server = stubServer();
    for (const address of [
      `${ISSUER}/marfa`,
      `${ISSUER}/?a=1`,
      `${ISSUER}/#a`,
      "https://user:hunter2@marfa.example",
      "ftp://marfa.example",
      "marfa.example",
    ]) {
      const refused = readAuthorizationServer(address, server);
      await expect(refused).rejects.toBeInstanceOf(TypeError);
      await expect(refused).rejects.not.toThrow("hunter2");
    }
    expect(server.sent).toEqual([]);
    await readAuthorizationServer(`${ISSUER}/`, server);
    expect(server.sent).toHaveLength(1);
  });
});

describe("registering", () => {
  const app = { client_name: "Photo frame", redirect_uris: [ask.redirectUri] };

  it("sends the registration as JSON, with no contract and no credential", async () => {
    const server = stubServer(() => answer({ ...app, client_id: "c" }, 201));
    const registered = await signInAt(server).register(app);
    expect(registered.client_id).toBe("c");
    const [sent] = server.sent;
    expect(sent?.request.url).toBe(DOCUMENT.registration_endpoint);
    expect(sent?.request.headers.get("Content-Type")).toBe("application/json");
    expect(JSON.parse(sent?.body ?? "")).toEqual(app);

    // The witness: the same stub sees both headers on a request that has them.
    await createClient({
      baseUrl: ISSUER,
      credential: "k",
      fetch: server.fetch,
    }).GET("/edge-types");
    const carried = server.sent.map(({ request }) => [
      request.headers.has(CONTRACT_HEADER),
      request.headers.has("Authorization"),
    ]);
    expect(carried).toEqual([
      [false, false],
      [true, true],
    ]);
  });

  it.each([
    [400, { error: "invalid_scope", error_description: "No such" }],
    [413, { error: { code: "request_too_large", message: "Too large" } }],
  ])(
    "reads a %s as a refusal even where a page cannot see the header",
    async (status, body) => {
      const { error } = body;
      await expect(
        signInAt(stubServer(() => answer(body, status, {}))).register(app),
      ).rejects.toMatchObject({
        name: "SignInRefusedError",
        status,
        code: typeof error === "string" ? error : error.code,
      });
    },
  );

  it("reads a page that is no answer to a registration as none", async () => {
    await expect(
      signInAt(stubServer(() => answer("<html>", 201))).register(app),
    ).rejects.toBeInstanceOf(SignInInterruptedError);
  });
});

describe("the authorization request", () => {
  it("makes the S256 challenge of RFC 7636 appendix B from a supplied verifier", async () => {
    const server = stubServer();
    const supplied = {
      state: "platform-state",
      codeVerifier: "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk",
    };
    const request = await signInAt(server).authorizationRequest({
      ...ask,
      ...supplied,
      prompt: "consent",
      maxAge: 0,
    });
    const { url, ...rest } = request;
    expect(rest).toEqual({
      ...supplied,
      clientId: ask.clientId,
      redirectUri: ask.redirectUri,
    });
    expect(url.startsWith(`${DOCUMENT.authorization_endpoint}?`)).toBe(true);
    expect(Object.fromEntries(new URL(url).searchParams)).toEqual({
      response_type: "code",
      client_id: ask.clientId,
      redirect_uri: ask.redirectUri,
      scope: ask.scope,
      state: "platform-state",
      code_challenge: "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM",
      code_challenge_method: "S256",
      prompt: "consent",
      max_age: "0",
    });
    expect(server.sent).toEqual([]);
  });

  it("makes a fresh state and verifier each time", async () => {
    const signIn = signInAt(stubServer());
    const made = await Promise.all([
      signIn.authorizationRequest(ask),
      signIn.authorizationRequest(ask),
    ]);
    const secrets = made.flatMap((r) => [r.state, r.codeVerifier]);
    expect(new Set(secrets).size).toBe(4);
    for (const secret of secrets) expect(secret).toMatch(/^[\w-]{43}$/);
  });

  it("refuses a verifier the server would, without repeating it", async () => {
    const signIn = signInAt(stubServer());
    for (const codeVerifier of [
      "a".repeat(42),
      "a".repeat(129),
      `${"a".repeat(43)}+`,
    ]) {
      const refused = signIn.authorizationRequest({ ...ask, codeVerifier });
      await expect(refused).rejects.toBeInstanceOf(TypeError);
      await expect(refused).rejects.not.toThrow(codeVerifier);
    }
  });
});

describe("exchanging the answer", () => {
  const answered = async (
    query: Record<string, string | undefined>,
    at?: string,
  ) => {
    const server = stubServer(() => answer(tokens("exchanged")));
    const signIn = signInAt(server);
    const request = await signIn.authorizationRequest({
      ...ask,
      redirectUri: at ?? ask.redirectUri,
    });
    const url = new URL(request.redirectUri);
    const given = { state: request.state, iss: ISSUER, ...query };
    for (const [name, value] of Object.entries<string | undefined>(given)) {
      if (value !== undefined) url.searchParams.set(name, value);
    }
    return { server, request, signIn, url };
  };

  it.each([
    ["another state", { state: "other" }, "another_state", undefined],
    ["no iss", { iss: undefined }, "another_issuer", undefined],
    [
      "an error and no iss",
      { error: "access_denied", iss: undefined },
      "another_issuer",
      undefined,
    ],
    [
      "another iss",
      { iss: "https://home.example" },
      "another_issuer",
      "https://home.example",
    ],
  ])(
    "sends nothing for an answer with %s",
    async (_, change, reason, issuer) => {
      const { server, request, signIn, url } = await answered({
        code: "abc",
        ...change,
      });
      const refused = signIn.exchange(request, { url: url.href });
      await expect(refused).rejects.toBeInstanceOf(SignInMismatchError);
      await expect(refused).rejects.toMatchObject({ reason, issuer });
      expect(server.sent).toEqual([]);
    },
  );

  it("reports the owner's denial, and an answer with no code", async () => {
    const denied = await answered({
      error: "access_denied",
      error_description: "The person declined",
    });
    await expect(
      denied.signIn.exchange(denied.request, { url: denied.url }),
    ).rejects.toMatchObject({
      name: "SignInRefusedError",
      status: 0,
      code: "access_denied",
      message: "The person declined",
    });
    const empty = await answered({});
    await expect(
      empty.signIn.exchange(empty.request, { url: empty.url }),
    ).rejects.toBeInstanceOf(SignInRefusedError);
    expect([...denied.server.sent, ...empty.server.sent]).toEqual([]);
  });

  it("sends the code and the verifier as a form, from a loopback or a private-use address", async () => {
    for (const at of [undefined, "com.example.frame:/callback"]) {
      const { server, request, signIn, url } = await answered(
        { code: "a+b/c=" },
        at,
      );
      const got = await signIn.exchange(request, { url });
      expect(got.refresh_token).toBe("exchanged");
      const [sent] = server.sent;
      expect(sent?.request.url).toBe(DOCUMENT.token_endpoint);
      expect(sent?.request.headers.get("Content-Type")).toMatch(
        /^application\/x-www-form-urlencoded/,
      );
      expect(sent?.request.headers.has(CONTRACT_HEADER)).toBe(false);
      expect(sent?.request.headers.has("Authorization")).toBe(false);
      expect(Object.fromEntries(new URLSearchParams(sent?.body))).toEqual({
        grant_type: "authorization_code",
        code: "a+b/c=",
        code_verifier: request.codeVerifier,
        redirect_uri: request.redirectUri,
        client_id: "c",
      });
    }
  });

  it("takes a code the platform already checked", async () => {
    const { server, request, signIn } = await answered({});
    await signIn.exchange(request, { code: "from-platform" });
    expect(server.sent[0]?.body).toContain("code=from-platform");
  });

  it("checks the address even when a code comes with it", async () => {
    const { server, request, signIn, url } = await answered({
      code: "abc",
      state: "another",
    });
    const both = { url, code: "abc" } as unknown as { url: string };
    await expect(signIn.exchange(request, both)).rejects.toMatchObject({
      reason: "another_state",
    });
    expect(server.sent).toEqual([]);
  });

  it("does not repeat an address it cannot read, which holds the code", async () => {
    const { request, signIn } = await answered({});
    const refused = await signIn
      .exchange(request, { url: "/callback?code=s3cret" })
      .catch((error: unknown) => error);
    expect(refused).toBeInstanceOf(TypeError);
    expect(
      JSON.stringify(refused, Object.getOwnPropertyNames(refused)),
    ).not.toContain("s3cret");
  });

  it("counts expires_at from before the request was sent", async () => {
    vi.useFakeTimers({ toFake: ["Date"], now: 1_000_000 });
    const server = stubServer(() => {
      vi.setSystemTime(1_005_000);
      return answer(tokens());
    });
    const signIn = signInAt(server);
    const request = await signIn.authorizationRequest(ask);
    const got = await signIn.exchange(request, { code: "abc" });
    expect(got.expires_at).toBe(1_000_000 + 3_600_000);
  });
});

describe("refreshing", () => {
  // Refreshes are held for the whole process, so each test uses tokens of its own.
  const rotating = () =>
    stubServer((request) =>
      request
        .text()
        .then((form) =>
          answer(
            tokens(`${new URLSearchParams(form).get("refresh_token") ?? ""}+`),
          ),
        ),
    );
  const spend = (refreshToken: string) => ({ clientId: "c", refreshToken });

  it("sends one request for callers at once, across sign-ins, and gives each its own copy", async () => {
    const server = rotating();
    const signIn = signInAt(server);
    const got = await Promise.all([
      signIn.refresh(spend("once")),
      signIn.refresh(spend("once")),
      signInAt(server).refresh(spend("once")),
    ]);
    expect(server.sent).toHaveLength(1);
    expect(
      Object.fromEntries(new URLSearchParams(server.sent[0]?.body)),
    ).toEqual({
      grant_type: "refresh_token",
      refresh_token: "once",
      client_id: "c",
    });
    got[0].refresh_token = "changed";
    expect(got.slice(1).map((t) => t.refresh_token)).toEqual([
      "once+",
      "once+",
    ]);
  });

  it("sends no token twice, and gives a caller with any old one the newest tokens", async () => {
    const server = rotating();
    const signIn = signInAt(server);
    const first = await signIn.refresh(spend("late"));
    expect(await signIn.refresh(spend("late"))).toEqual(first);
    expect(server.sent).toHaveLength(1);
    const second = await signIn.refresh(spend("late+"));
    expect(second.refresh_token).toBe("late++");
    expect(await signIn.refresh(spend("late"))).toEqual(second);
    expect(server.sent).toHaveLength(2);
  });

  it("refreshes the newest token for a late caller once the access token has expired", async () => {
    vi.useFakeTimers({ toFake: ["Date"] });
    const server = rotating();
    const signIn = signInAt(server);
    await signIn.refresh(spend("aged"));
    vi.setSystemTime(Date.now() + 3_600_000);
    const got = await Promise.all([
      signIn.refresh(spend("aged")),
      signIn.refresh(spend("aged+")),
    ]);
    expect(got.map((t) => t.refresh_token)).toEqual(["aged++", "aged++"]);
    expect(server.sent).toHaveLength(2);
  });

  it("asks Marfa again for a late caller once the newest token was refused or revoked", async () => {
    let over = false;
    const server = stubServer(async (request) => {
      const form = new URLSearchParams(await request.text());
      if (form.has("token")) return answer({});
      return over
        ? answer({ error: "invalid_grant" }, 400)
        : answer(tokens(`${form.get("refresh_token") ?? ""}+`));
    });
    const signIn = signInAt(server);
    const ended = { name: "SignInRefusedError", code: "invalid_grant" };

    await signIn.refresh(spend("refused-later"));
    await signIn.refresh(spend("revoked-later"));
    await signIn.refresh(spend("revoked-later+"));
    // Any token of the sign-in ends all of it.
    await signIn.revoke({ clientId: "c", token: "revoked-later" });
    over = true;
    await expect(signIn.refresh(spend("refused-later+"))).rejects.toMatchObject(
      ended,
    );
    await expect(signIn.refresh(spend("refused-later"))).rejects.toMatchObject(
      ended,
    );
    await expect(signIn.refresh(spend("revoked-later+"))).rejects.toMatchObject(
      ended,
    );
    expect(server.sent.map(({ body }) => body).slice(4)).toEqual([
      expect.stringContaining("refresh_token=refused-later%2B&"),
      expect.stringContaining("refresh_token=refused-later%2B&"),
      expect.stringContaining("refresh_token=revoked-later%2B%2B&"),
    ]);
  });

  it("ends when a server hands out a token it already took", async () => {
    const server = stubServer(async (request) => {
      const form = new URLSearchParams(await request.text());
      return answer(tokens(form.get("refresh_token") === "ab" ? "ba" : "ab"));
    });
    const signIn = signInAt(server);
    await signIn.refresh(spend("ab"));
    await signIn.refresh(spend("ba"));
    expect((await signIn.refresh(spend("ba"))).refresh_token).toBe("ab");
  });

  it("keeps two apps and two instances apart", async () => {
    const server = rotating();
    await signInAt(server).refresh(spend("apart"));
    await signInAt(server).refresh({ clientId: "d", refreshToken: "apart" });
    const elsewhere = createSignIn({
      server: documentOf("https://other.example"),
      fetch: server.fetch,
    });
    await elsewhere.refresh(spend("apart"));
    expect(server.sent).toHaveLength(3);
  });

  it("shares a failure, then sends the same token again", async () => {
    let up = false;
    const server = stubServer(() =>
      up
        ? answer(tokens("again+"))
        : Promise.reject(new TypeError("fetch failed")),
    );
    const signIn = signInAt(server);
    const failed = await Promise.allSettled([
      signIn.refresh(spend("again")),
      signIn.refresh(spend("again")),
    ]);
    expect(server.sent).toHaveLength(1);
    for (const one of failed) {
      expect(one).toMatchObject({
        status: "rejected",
        reason: {
          name: "SignInInterruptedError",
          status: undefined,
          cause: { message: "fetch failed" },
        },
      });
    }
    up = true;
    expect((await signIn.refresh(spend("again"))).refresh_token).toBe("again+");
  });

  it("keeps the token sent when the answer names none, and can send it again", async () => {
    const server = stubServer(() => answer(tokens()));
    const signIn = signInAt(server);
    const got = await signIn.refresh(spend("kept"));
    expect(got.refresh_token).toBe("kept");
    await signIn.refresh(spend("kept"));
    expect(server.sent).toHaveLength(2);
  });

  it("reads a refusal only from Marfa", async () => {
    const refusal = { error: "invalid_grant", error_description: "Spent" };
    const marfa = signInAt(stubServer(() => answer(refusal, 400)));
    await expect(marfa.refresh(spend("refused"))).rejects.toMatchObject({
      name: "SignInRefusedError",
      status: 400,
      code: "invalid_grant",
      message: "Spent",
    });
    const proxy = signInAt(stubServer(() => answer(refusal, 400, {})));
    await expect(proxy.refresh(spend("refused"))).rejects.toMatchObject({
      name: "SignInInterruptedError",
      status: 400,
    });
  });

  it("hands on tokens whatever the headers, and reads a 200 without them as no answer", async () => {
    const bare = signInAt(stubServer(() => answer(tokens("bare+"), 200, {})));
    expect((await bare.refresh(spend("bare"))).refresh_token).toBe("bare+");
    const portal = signInAt(stubServer(() => answer("<html>sign in</html>")));
    await expect(portal.refresh(spend("portal"))).rejects.toMatchObject({
      name: "SignInInterruptedError",
      status: 200,
    });
  });

  it.each([
    ["never answers", undefined, () => new Promise<Response>(() => undefined)],
    [
      "never finishes its answer",
      200,
      () => new Response(new ReadableStream(), { headers: MARFA }),
    ],
  ])(
    "ends in time when the server %s, and frees the token",
    async (name, status, reply) => {
      let stuck = true;
      const server = stubServer(() => (stuck ? reply() : answer(tokens("up"))));
      const signIn = signInAt(server, 20);
      const late = signIn.refresh(spend(name));
      await expect(late).rejects.toBeInstanceOf(SignInInterruptedError);
      await expect(late).rejects.toMatchObject({ status });
      expect(server.sent[0]?.request.signal.aborted).toBe(true);
      stuck = false;
      expect((await signIn.refresh(spend(name))).refresh_token).toBe("up");
    },
  );

  it("waits for a slow answer when no limit is asked for", async () => {
    const server = stubServer(async () => {
      await new Promise((resolve) => setTimeout(resolve, 30));
      return answer(tokens("slow+"));
    });
    const signIn = signInAt(server, Number.POSITIVE_INFINITY);
    expect((await signIn.refresh(spend("slow"))).refresh_token).toBe("slow+");
  });
});

describe("revoking", () => {
  const revoke = (reply: () => Response) => {
    const server = stubServer(reply);
    const done = signInAt(server).revoke({ clientId: "c", token: "t" });
    return { server, done };
  };

  it("is confirmed only by a 200 from Marfa", async () => {
    const { server, done } = revoke(() => answer({}));
    await expect(done).resolves.toBeUndefined();
    expect(server.sent[0]?.request.url).toBe(DOCUMENT.revocation_endpoint);
    expect(server.sent[0]?.body).toBe("token=t&client_id=c");
    await expect(revoke(() => answer({}, 200, {})).done).rejects.toMatchObject({
      name: "SignInInterruptedError",
      status: 200,
    });
  });

  it("reports a client the server does not know", async () => {
    await expect(
      revoke(() => answer({ error: "invalid_client" }, 401)).done,
    ).rejects.toMatchObject({
      name: "SignInRefusedError",
      status: 401,
      code: "invalid_client",
    });
  });
});

describe("asking whether an app is registered", () => {
  const known = (reply: () => Response) => {
    const server = stubServer(reply);
    return { server, known: signInAt(server).isRegistered("c") };
  };

  it("takes only Marfa's own answer", async () => {
    const yes = known(() => answer({}));
    await expect(yes.known).resolves.toBe(true);
    expect(yes.server.sent[0]?.request.url).toBe(DOCUMENT.revocation_endpoint);
    const refusal = { error: "invalid_client" };
    await expect(known(() => answer(refusal, 401)).known).resolves.toBe(false);
    await expect(
      known(() => answer(refusal, 401, {})).known,
    ).rejects.toBeInstanceOf(SignInInterruptedError);
  });
});
