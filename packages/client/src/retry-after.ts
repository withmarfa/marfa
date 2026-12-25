export function retryAfter(response: Response): number | undefined {
  const header = response.headers.get("Retry-After")?.trim();
  const asked = header ? Number(header) : Number.NaN;
  return Number.isFinite(asked) && asked >= 0 ? asked : undefined;
}
