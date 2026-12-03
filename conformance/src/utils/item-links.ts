import { expect } from "vitest";

export async function instanceIdOf(
  apiUrl: string,
  apiKey: string,
): Promise<string> {
  const response = await fetch(apiUrl, {
    headers: { authorization: `Bearer ${apiKey}` },
  });
  const body = (await response.json()) as { instance_id?: string };
  expect(response.status, JSON.stringify(body)).toBe(200);
  expect(typeof body.instance_id).toBe("string");
  return body.instance_id as string;
}

export function unsetSignInOrigin(apiUrl: string): string {
  const port = new URL(apiUrl).port;
  return port === "" || port === "80"
    ? "http://localhost"
    : `http://localhost:${port}`;
}

export function itemLinks(
  origin: string,
  instance: string,
  id: string,
): { web_url: string; app_url: string } {
  return {
    web_url: `${origin}/i/${id}`,
    app_url: `marfa://${instance}/${id}`,
  };
}
