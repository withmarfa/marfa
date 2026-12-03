const SESSION_COOKIE = /(?:^|,\s*)([\w.-]*session(?:_token)?=[^;]+)/;

export function sessionCookieOf(response: Response): string | undefined {
  return SESSION_COOKIE.exec(response.headers.get("set-cookie") ?? "")?.[1];
}

export async function postSignInForm(
  baseUrl: string,
  origin: string,
  credentials: { username: string; password: string },
  headers: Record<string, string> = {},
  send: (url: string, init: RequestInit) => Promise<Response> = fetch,
): Promise<Response> {
  return send(`${baseUrl}/auth/sign-in`, {
    method: "POST",
    redirect: "manual",
    headers: {
      "content-type": "application/x-www-form-urlencoded",
      origin,
      ...headers,
    },
    body: new URLSearchParams(credentials),
  });
}

export interface SignInAnswer {
  status: number;
  location: string;
  error: string | undefined;
  wait: number | undefined;
}

export function signInAnswerOf(response: Response): SignInAnswer {
  const location = response.headers.get("location") ?? "";
  const query = new URL(location, "http://sign-in.invalid").searchParams;
  const wait = query.get("retry_after_seconds");
  return {
    status: response.status,
    location,
    error: query.get("error") ?? undefined,
    wait: wait === null ? undefined : Number(wait),
  };
}

export function signInOutcome(response: Response): string {
  const answer = signInAnswerOf(response);
  if (answer.status !== 302) return String(answer.status);
  return answer.error ?? "signed_in";
}

export async function signInOwnerWithPassword(
  baseUrl: string,
  origin: string,
  credentials: { username: string; password: string },
  headers: Record<string, string> = {},
): Promise<string> {
  const response = await postSignInForm(baseUrl, origin, credentials, headers);
  await response.body?.cancel();
  const location = response.headers.get("location") ?? "";
  if (response.status !== 302 && response.status !== 303)
    throw new Error(`Owner sign-in answered ${String(response.status)}`);
  if (/[?&]error=/.test(location))
    throw new Error(`Owner sign-in was refused: ${location}`);
  const cookie = sessionCookieOf(response);
  if (!cookie) throw new Error("Owner sign-in set no session cookie");
  return cookie;
}

export async function authenticateOwner(
  baseUrl: string,
  cookie: string | undefined,
  credentials: { username: string; password: string },
): Promise<string> {
  if (cookie) {
    const current = await fetch(`${baseUrl}/owner/passkeys`, {
      headers: { cookie },
    });
    await current.body?.cancel();
    if (current.ok) return cookie;
    if (current.status !== 401)
      throw new Error(`Owner session check answered ${current.status}`);
  }
  return signInOwnerWithPassword(baseUrl, new URL(baseUrl).origin, credentials);
}
