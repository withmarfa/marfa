export const EDIT_POLL_LIMIT = 50;

/** `updated_after` is not used: the server orders by it, ascending, and refuses it beside a sort. */
export function editPollPath(source: string): string {
  const query = new URLSearchParams({
    source,
    sort: "updated_at",
    direction: "desc",
    limit: String(EDIT_POLL_LIMIT),
  });
  return `/items?${query.toString()}`;
}

export const FIRST_SYNC_COVERS =
  "from before `folders add` to the end of `folders push`: add, hydrate, scan and push and the gaps between them, with the rate limiter on at its defaults";

/** Counts the request records in a stretch of the server's log, passing over its log lines, which have no `method`. */
export function requestsIn(log: Buffer): number {
  return log
    .toString("utf8")
    .split("\n")
    .filter((line) => line.startsWith("{"))
    .filter(
      (line) =>
        typeof (JSON.parse(line) as { method?: unknown }).method === "string",
    ).length;
}

/** The waits a folder command said it made for the rate limiter. */
export function waitsIn(stderr: string): number {
  return [
    ...stderr.matchAll(/^the server is limiting requests; waiting \d+s$/gm),
  ].length;
}

export function firstSyncMs(beforeAdd: number, afterPush: number): number {
  return afterPush - beforeAdd;
}
