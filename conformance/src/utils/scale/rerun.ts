import { overTimeCeilingAlone, type Figure, type Fragment } from "./figures.js";

/** Only a step whose every miss is a time ceiling missed alone is run again: a figure with errors, or over a memory or size ceiling, is judged on its first run. */
export function worthRunningAgain(fragment: Fragment): boolean {
  const missed = fragment.figures.filter((figure) => !figure.passed);
  return missed.length > 0 && missed.every(overTimeCeilingAlone);
}

function joined(...parts: (string | null)[]): string | null {
  const kept = parts.filter((part): part is string => part !== null);
  return kept.length === 0 ? null : kept.join("; ");
}

/** A figure that missed its time ceiling takes its second run's reading; every other figure keeps its first run's. A figure fails only when both runs missed. */
export function settleRerun(first: Fragment, second: Fragment): Fragment {
  const again = new Map(second.figures.map((figure) => [figure.name, figure]));
  const figures = first.figures.map((figure): Figure => {
    const rerun = again.get(figure.name);
    if (rerun === undefined || !overTimeCeilingAlone(figure)) return figure;
    return {
      ...rerun,
      firstRun: figure.value,
      note: joined(rerun.note, "rerun after the first run missed its ceiling"),
    };
  });
  return { ...first, figures, items: first.items ?? second.items };
}
