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
  "from before `folders add` to the end of `folders push`: add, hydrate, scan and push and the gaps between them";

export function firstSyncMs(beforeAdd: number, afterPush: number): number {
  return afterPush - beforeAdd;
}
