export function postDeviceCheck(
  base: string,
  origin: string,
  cookie: string,
  userCode: string,
  headers: Record<string, string> = {},
): Promise<Response> {
  return fetch(`${base}/auth/device/check`, {
    method: "POST",
    redirect: "manual",
    headers: {
      cookie,
      origin,
      "content-type": "application/x-www-form-urlencoded",
      ...headers,
    },
    body: new URLSearchParams({ user_code: userCode }),
  });
}

export async function checkDeviceCode(
  base: string,
  origin: string,
  cookie: string,
  userCode: string,
  headers: Record<string, string> = {},
): Promise<void> {
  const checked = await postDeviceCheck(
    base,
    origin,
    cookie,
    userCode,
    headers,
  );
  const sent = checked.headers.get("location") ?? "";
  if (
    checked.status !== 302 ||
    new URL(sent, base).pathname !== "/auth/device/consent"
  ) {
    throw new Error(
      `the check of the device code was refused: ${String(checked.status)} ${sent}`,
    );
  }
}
