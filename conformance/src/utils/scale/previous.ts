/** A failed night counts: its figures are the ones a change is judged against, and a run that fails every night would otherwise never have a previous one. */
export function pickPreviousRuns(
  listing: unknown,
  currentRunId: string,
): number[] {
  const runs = (listing as { workflow_runs?: unknown } | null)?.workflow_runs;
  if (!Array.isArray(runs)) return [];
  const ids: number[] = [];
  for (const entry of runs as Record<string, unknown>[]) {
    if (
      typeof entry?.id === "number" &&
      entry.status === "completed" &&
      entry.head_branch === "main" &&
      String(entry.id) !== currentRunId
    ) {
      ids.push(entry.id);
    }
  }
  return ids;
}

export function pickLiveArtifact(listing: unknown): number | null {
  const artifacts = (listing as { artifacts?: unknown } | null)?.artifacts;
  if (!Array.isArray(artifacts)) return null;
  for (const entry of artifacts as Record<string, unknown>[]) {
    if (
      entry?.name === "scale-figures" &&
      entry.expired === false &&
      typeof entry.id === "number"
    ) {
      return entry.id;
    }
  }
  return null;
}
