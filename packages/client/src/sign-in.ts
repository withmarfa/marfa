import type { components, operations } from "./generated/schema.js";
import {
  CONTRACT_HEADER,
  CONTRACT_VERSION,
  ContractMismatchError,
} from "./index.js";
import { retryAfter } from "./retry-after.js";

/** An app's registration (RFC 7591), as it is sent. */
export type AppRegistration = components["schemas"]["OAuthClientRegistration"];

/** What Marfa registered, with the `client_id` it gave the app. */
export type RegisteredApp =
  operations["registerOAuthClient"]["responses"][201]["content"]["application/json"];

/** What the token endpoint answered. It is plain JSON. */
export type Tokens =
  operations["exchangeToken"]["responses"][200]["content"]["application/json"] & {
    /** When the access token expires, in milliseconds since the epoch, counted from before the request was sent. */
    expires_at: number;
  };

export type RefreshedTokens = Tokens & { refresh_token: string };

/**
 * An instance's authorization server metadata (RFC 8414).
 *
 * It is plain JSON. An app that stored it can refresh and revoke without reading it again.
 */
export interface AuthorizationServer {
  /** The instance's sign-in address, an origin with no path. */
  issuer: string;
  authorization_endpoint: string;
  token_endpoint: string;
  registration_endpoint: string;
  revocation_endpoint: string;
  /** The scopes an app can ask for. */
  scopes_supported: string[];
}

export interface SignInOptions {
  /** A `fetch` to use instead of the global one. */
  fetch?: typeof globalThis.fetch;
  /** How long one request may take, its answer read included, before it throws {@link SignInInterruptedError}. Defaults to 60000. */
  timeoutMs?: number;
}

export interface AuthorizationOptions {
  /** The `client_id` Marfa gave the app when it registered. */
  clientId: string;
  /** One of the addresses the app registered. */
  redirectUri: string;
  /** Space-separated scopes. Include `offline_access` for a refresh token. */
  scope: string;
  /** `login` asks for a new sign-in, `consent` asks for approval again, and `none` asks for neither. */
  prompt?: string;
  /** The most seconds since the owner signed in to the browser. `0` asks for a new sign-in. */
  maxAge?: number;
  /** The `state` a platform's own OAuth helper made. Defaults to a random one. */
  state?: string;
  /** The PKCE verifier a platform's own OAuth helper made. Defaults to a random one. */
  codeVerifier?: string;
}

/**
 * An approval under way. Open `url` in the owner's browser.
 *
 * It is plain JSON. Keep it, secret, until the exchange: an app can finish in another process or after a restart.
 */
export interface AuthorizationRequest {
  url: string;
  state: string;
  codeVerifier: string;
  clientId: string;
  redirectUri: string;
}

/**
 * How the owner's browser came back. `url` is the whole address it was sent to, which is checked before the code is used.
 *
 * Give `code` only when the platform's own OAuth helper has already checked the answer: nothing is checked here.
 */
export type AuthorizationAnswer =
  { url: string | URL; code?: never } | { code: string; url?: never };

/** Signs an app in to one instance. No call needs a credential. */
export interface SignIn {
  /** Registers the app with `POST /oauth/register`. */
  register(registration: AppRegistration): Promise<RegisteredApp>;

  /**
   * Whether Marfa still knows the app. Ask before another approval with a stored `clientId`: Marfa's page for an app it doesn't know never comes back to the app.
   *
   * A web page can read the answer only while an approval or the `cors_origins` setting allows its address.
   */
  isRegistered(clientId: string): Promise<boolean>;

  /**
   * Makes the address of Marfa's approval page, with PKCE (S256) and `state`. Sends nothing.
   *
   * Rejects with a `TypeError` for a `codeVerifier` that is not 43 to 128 unreserved characters (RFC 7636).
   */
  authorizationRequest(
    options: AuthorizationOptions,
  ): Promise<AuthorizationRequest>;

  /**
   * Checks the answer to an approval and exchanges its code for tokens. A code works once, and sending it again ends the tokens it gave: if the request fails, ask for approval again.
   *
   * An answer with another `state` or `iss` throws {@link SignInMismatchError}, and an error such as `access_denied` throws {@link SignInRefusedError} with status `0`. Nothing is sent for either.
   */
  exchange(
    request: AuthorizationRequest,
    answer: AuthorizationAnswer,
  ): Promise<Tokens>;

  /**
   * Spends a refresh token for new tokens. Save them before anything uses them.
   *
   * Marfa ends the sign-in when a refresh token is used twice, so each loaded copy of this package sends one once: callers with the same token share the request, and a later caller gets the newest tokens. After a failure the token can be sent again.
   */
  refresh(spend: {
    clientId: string;
    refreshToken: string;
  }): Promise<RefreshedTokens>;

  /**
   * Ends a token with `POST /oauth/revoke`. While the sign-in lasts, a refresh token that hasn't expired ends the app's grant with it, even one that a refresh has replaced; an access token ends alone.
   *
   * Resolves only when Marfa confirmed it, which it also does for a token it doesn't hold.
   */
  revoke(end: { clientId: string; token: string }): Promise<void>;
}

/**
 * Marfa refused a step of the sign-in. Keep the app's tokens unless `code` is `invalid_client`, or is `invalid_grant` from `refresh`: from `exchange`, `invalid_grant` refuses the code.
 *
 * `status` is `0` when the refusal came in the answer at the redirect address, such as `access_denied`.
 */
export class SignInRefusedError extends Error {
  constructor(
    readonly status: number,
    /** The OAuth `error`, or the `code` of Marfa's own error envelope. */
    readonly code: string,
    message: string,
    /** Seconds the server asked the caller to wait, from `Retry-After`. */
    readonly retryAfter?: number,
  ) {
    super(message);
    this.name = "SignInRefusedError";
  }
}

/**
 * A request got no answer, or one that isn't Marfa's, such as a proxy's.
 *
 * What Marfa did is unknown, so keep the tokens and try again later.
 */
export class SignInInterruptedError extends Error {
  constructor(
    /** The network error or other error that stopped the request, where there was one. */
    override readonly cause: unknown,
    /** The HTTP status, where an answer began. */
    readonly status?: number,
  ) {
    super(
      cause === undefined
        ? `The answer (${String(status)}) is not one from Marfa, so what Marfa did is unknown.`
        : `The request got no whole answer${
            cause instanceof Error ? ` (${cause.message})` : ""
          }, so what Marfa did is unknown.`,
    );
    this.name = "SignInInterruptedError";
  }
}

const MISMATCHES = {
  not_authorization_server:
    "The address serves no authorization server metadata a sign-in can use.",
  redirected:
    "The address redirects elsewhere. An http address may answer at its https one.",
  another_issuer:
    "The answer names another issuer than the instance that was asked.",
  another_state: "The answer belongs to another authorization request.",
};

export type SignInMismatchReason = keyof typeof MISMATCHES;

/** What answered isn't what was asked. Nothing more was sent. */
export class SignInMismatchError extends Error {
  constructor(
    readonly reason: SignInMismatchReason,
    /** The issuer the answer named. When the metadata named it, an app can ask the owner and read the metadata there. */
    readonly issuer?: string,
  ) {
    super(MISMATCHES[reason]);
    this.name = "SignInMismatchError";
  }
}

interface Answer {
  response: Response;
  body: Record<string, unknown>;
}

function parsed(text: string): Record<string, unknown> {
  try {
    const body: unknown = JSON.parse(text);
    if (typeof body === "object" && body !== null) return { ...body };
  } catch {
    // Not JSON, so not an answer Marfa gives here.
  }
  return {};
}

async function send(
  options: SignInOptions,
  url: string,
  init?: RequestInit,
): Promise<Answer> {
  const fetcher = options.fetch ?? globalThis.fetch;
  const timeoutMs = options.timeoutMs ?? 60_000;
  const controller = new AbortController();
  let status: number | undefined;
  let timer: ReturnType<typeof setTimeout> | undefined;
  // Raced as well as aborted, since a caller's own `fetch` may ignore the signal.
  const late = new Promise<never>((_, reject) => {
    timer = setTimeout(
      () => {
        const reason = new Error(`it took over ${String(timeoutMs)} ms`);
        reject(reason);
        controller.abort(reason);
      },
      // A timer for longer fires at once.
      Math.min(timeoutMs, 2 ** 31 - 1),
    );
  });
  const answer = async () => {
    const response = await fetcher(
      new Request(url, {
        ...init,
        credentials: "omit",
        redirect: "manual",
        signal: controller.signal,
      }),
    );
    status = response.status;
    return { response, body: parsed(await response.text()) };
  };
  try {
    return await Promise.race([answer(), late]);
  } catch (error) {
    throw new SignInInterruptedError(error, status);
  } finally {
    clearTimeout(timer);
  }
}

// Only a refusal that carries the contract header is Marfa's: a proxy's or a
// portal's says nothing about the tokens.
function failure(
  { response, body }: Answer,
  fromMarfa = response.headers.has(CONTRACT_HEADER),
): SignInRefusedError | SignInInterruptedError {
  const { error } = body;
  const held = (
    typeof error === "string"
      ? { code: error, message: body.error_description }
      : error
  ) as { code?: unknown; message?: unknown } | null | undefined;
  if (response.status < 400 || !fromMarfa || typeof held?.code !== "string") {
    return new SignInInterruptedError(undefined, response.status);
  }
  return new SignInRefusedError(
    response.status,
    held.code,
    typeof held.message === "string"
      ? held.message
      : `The server answered ${String(response.status)}.`,
    retryAfter(response),
  );
}

function originOf(address: string): string | undefined {
  try {
    const { protocol, origin, href } = new URL(address);
    const web = protocol === "http:" || protocol === "https:";
    return web && href === `${origin}/` ? origin : undefined;
  } catch {
    return undefined;
  }
}

function describesSignIn(
  body: Record<string, unknown>,
): body is Record<string, unknown> & AuthorizationServer {
  const { issuer, scopes_supported: scopes } = body;
  const lists = (name: string, value: string) => {
    const list = body[name];
    return Array.isArray(list) && list.includes(value);
  };
  return (
    typeof issuer === "string" &&
    issuer === originOf(issuer) &&
    ["authorization", "token", "registration", "revocation"].every((name) => {
      const endpoint = body[`${name}_endpoint`];
      return typeof endpoint === "string" && endpoint.startsWith(`${issuer}/`);
    }) &&
    lists("response_types_supported", "code") &&
    lists("code_challenge_methods_supported", "S256") &&
    Array.isArray(scopes) &&
    scopes.every((scope) => typeof scope === "string")
  );
}

/**
 * Reads an instance's authorization server metadata. `baseUrl` is an `http` or `https` origin; anything more throws a `TypeError`.
 *
 * Throws {@link SignInMismatchError} for an address that redirects, that serves no such document, or whose document names another `issuer`, and {@link ContractMismatchError} for an instance on another contract. A web page can't read the contract header, so there that check is left to the first API call.
 */
export async function readAuthorizationServer(
  baseUrl: string,
  options: SignInOptions = {},
): Promise<AuthorizationServer> {
  const origin = originOf(baseUrl);
  if (origin === undefined) {
    throw new TypeError(
      "baseUrl is an http or https origin, with no path, query, fragment, user name or password",
    );
  }
  const answer = await send(
    options,
    `${origin}/.well-known/oauth-authorization-server`,
  );
  const { response, body } = answer;
  // A browser hides a redirect it did not follow behind this type and status 0; Node shows its status.
  if (
    response.type === "opaqueredirect" ||
    (response.status >= 300 && response.status < 400)
  ) {
    throw new SignInMismatchError("redirected");
  }
  const served = response.headers.get(CONTRACT_HEADER);
  if (served !== null && served !== String(CONTRACT_VERSION)) {
    throw new ContractMismatchError(served, response.status);
  }
  if (response.status !== 200 && response.status !== 404) throw failure(answer);
  if (!describesSignIn(body)) {
    throw new SignInMismatchError("not_authorization_server");
  }
  // RFC 8414 section 3.3: tokens for one server are never asked for in another's name.
  if (body.issuer !== origin) {
    throw new SignInMismatchError("another_issuer", body.issuer);
  }
  return body;
}

const base64url = (bytes: Uint8Array): string =>
  btoa(String.fromCharCode(...bytes))
    .replaceAll("+", "-")
    .replaceAll("/", "_")
    .replaceAll("=", "");

const random = (): string =>
  base64url(crypto.getRandomValues(new Uint8Array(32)));

// RFC 7636 section 4.1
const CODE_VERIFIER = /^[A-Za-z0-9\-._~]{43,128}$/;

interface Refresh {
  tokens: Promise<RefreshedTokens>;
  // Set once it succeeded.
  given?: RefreshedTokens;
}

// Every `SignIn` shares it: an app may make one for each call. A spent
// token stays, however old, since sending it again ends the sign-in.
// `undefined` marks a token to send again, because its refresh failed or it
// was revoked.
const refreshes = new Map<string, Refresh | undefined>();

/** A sign-in to the instance whose metadata {@link readAuthorizationServer} read. */
export function createSignIn(
  options: SignInOptions & { server: AuthorizationServer },
): SignIn {
  const { server } = options;

  const post = (url: string, form: Record<string, string>) =>
    send(options, url, { method: "POST", body: new URLSearchParams(form) });

  const revokeToken = async (clientId: string, token: string) => {
    const answer = await post(server.revocation_endpoint, {
      token,
      client_id: clientId,
    });
    const { status, headers } = answer.response;
    if (status !== 200 || !headers.has(CONTRACT_HEADER)) throw failure(answer);
  };

  const keyOf = (clientId: string, refreshToken: string) =>
    JSON.stringify([server.token_endpoint, clientId, refreshToken]);

  // The last token a refresh of this one led to, and that refresh's answer.
  const follow = (clientId: string, refreshToken: string) => {
    let newest = refreshToken;
    let given: RefreshedTokens | undefined;
    let held = refreshes.get(keyOf(clientId, newest));
    while (held?.given) {
      given = held.given;
      newest = given.refresh_token;
      held = refreshes.get(keyOf(clientId, newest));
    }
    return { newest, given, underWay: held?.tokens };
  };

  const spend = (clientId: string, refreshToken: string) => {
    const key = keyOf(clientId, refreshToken);
    const renew = async () => {
      try {
        const answered = await tokensFor({
          grant_type: "refresh_token",
          refresh_token: refreshToken,
          client_id: clientId,
        });
        const { refresh_token = refreshToken } = answered;
        own.given = { ...answered, refresh_token };
        // Marfa just gave it, so it is not spent, even where it is the one sent.
        refreshes.delete(keyOf(clientId, refresh_token));
        return own.given;
      } catch (error) {
        refreshes.set(key, undefined);
        throw error;
      }
    };
    const own: Refresh = { tokens: renew() };
    refreshes.set(key, own);
    return own.tokens;
  };

  const tokensFor = async (form: Record<string, string>): Promise<Tokens> => {
    const asked = Date.now();
    const answer = await post(server.token_endpoint, form);
    const { access_token, expires_in } = answer.body;
    if (
      answer.response.status !== 200 ||
      typeof access_token !== "string" ||
      access_token === ""
    ) {
      throw failure(answer);
    }
    const lasts = typeof expires_in === "number" ? expires_in * 1000 : 0;
    return { ...(answer.body as Tokens), expires_at: asked + lasts };
  };

  const codeIn = (address: string | URL, state: string): string => {
    let query: URLSearchParams;
    try {
      query = new URL(address).searchParams;
    } catch {
      // Node's own error carries the address, code included.
      throw new TypeError("answer.url is not a whole address");
    }
    if (query.get("state") !== state) {
      throw new SignInMismatchError("another_state");
    }
    const issuer = query.get("iss");
    if (issuer !== server.issuer) {
      throw new SignInMismatchError("another_issuer", issuer ?? undefined);
    }
    const error = query.get("error");
    const code = query.get("code");
    if (error !== null || !code) {
      throw new SignInRefusedError(
        0,
        error ?? "unknown",
        query.get("error_description") ?? "The answer carries no code.",
      );
    }
    return code;
  };

  return {
    async register(registration) {
      const answer = await send(options, server.registration_endpoint, {
        method: "POST",
        headers: { "Content-Type": "application/json" },
        body: JSON.stringify(registration),
      });
      const { client_id } = answer.body;
      if (answer.response.status === 201 && typeof client_id === "string") {
        return answer.body as RegisteredApp;
      }
      // A web page can't read the contract header here, and a refusal ends nothing.
      throw failure(answer, true);
    },

    async isRegistered(clientId) {
      try {
        // Marfa judges the client before the token, and confirms the end of a token it doesn't hold.
        await revokeToken(clientId, "none");
        return true;
      } catch (error) {
        if (
          error instanceof SignInRefusedError &&
          error.code === "invalid_client"
        ) {
          return false;
        }
        throw error;
      }
    },

    async authorizationRequest({
      clientId,
      redirectUri,
      scope,
      prompt,
      maxAge,
      state = random(),
      codeVerifier = random(),
    }) {
      if (!CODE_VERIFIER.test(codeVerifier)) {
        throw new TypeError(
          "codeVerifier is not 43 to 128 of the characters A-Z, a-z, 0-9, '-', '.', '_' and '~'",
        );
      }
      const challenge = await crypto.subtle.digest(
        "SHA-256",
        new TextEncoder().encode(codeVerifier),
      );
      const url = new URL(server.authorization_endpoint);
      const query = {
        response_type: "code",
        client_id: clientId,
        redirect_uri: redirectUri,
        scope,
        state,
        code_challenge: base64url(new Uint8Array(challenge)),
        code_challenge_method: "S256",
        prompt,
        max_age: maxAge?.toString(),
      };
      for (const [name, value] of Object.entries(query)) {
        if (value !== undefined) url.searchParams.set(name, value);
      }
      return { url: url.href, state, codeVerifier, clientId, redirectUri };
    },

    async exchange(request, answer) {
      return tokensFor({
        grant_type: "authorization_code",
        code:
          answer.url === undefined
            ? answer.code
            : codeIn(answer.url, request.state),
        code_verifier: request.codeVerifier,
        redirect_uri: request.redirectUri,
        client_id: request.clientId,
      });
    },

    async refresh({ clientId, refreshToken }) {
      // Nothing waits between a read of the map and a send, or two callers would both send.
      const { newest, given, underWay } = follow(clientId, refreshToken);
      if (
        given &&
        given.expires_at > Date.now() &&
        !refreshes.has(keyOf(clientId, newest))
      ) {
        return { ...given };
      }
      return { ...(await (underWay ?? spend(clientId, newest))) };
    },

    async revoke({ clientId, token }) {
      await revokeToken(clientId, token);
      refreshes.set(keyOf(clientId, follow(clientId, token).newest), undefined);
    },
  };
}
