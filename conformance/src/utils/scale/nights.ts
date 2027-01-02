/** Newest first, as GitHub lists them. A failed night counts: its figures are the ones a change is judged against. */
export function pickStoredNights(
  listing: unknown,
  currentRunId: string,
): number[] {
  const artifacts = (listing as { artifacts?: unknown } | null)?.artifacts;
  if (!Array.isArray(artifacts)) return [];
  const ids: number[] = [];
  for (const entry of artifacts as Record<string, unknown>[]) {
    const run = entry?.workflow_run as Record<string, unknown> | undefined;
    if (
      typeof entry?.id === "number" &&
      entry.name === "scale-figures" &&
      entry.expired === false &&
      run?.head_branch === "main" &&
      String(run.id) !== currentRunId
    ) {
      ids.push(entry.id);
    }
  }
  return ids;
}
