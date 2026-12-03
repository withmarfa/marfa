import { percentile } from "../timing.js";

export type Unit =
  "ms" | "s" | "MB" | "ratio" | "per_s" | "count" | "cpu_s_per_min";

export interface Figure {
  name: string;
  unit: Unit;
  value: number;
  p50: number | null;
  p95: number | null;
  samples: number | null;
  errors: number;
  ceiling: number | null;
  issue: number | null;
  passed: boolean;
  note: string | null;
}

export interface Fragment {
  step: string;
  figures: Figure[];
  items: number | null;
}

interface CeilingEntry {
  ceiling: number | null;
  issue: number | null;
  relative?: true;
}

export const RSS_MARGIN_AFTER_BULK_MB = 100;

const recorded: CeilingEntry = { ceiling: null, issue: null };

export const CEILINGS: Record<string, CeilingEntry> = {
  get_item: { ceiling: 50, issue: null },
  list_50: { ceiling: 50, issue: null },
  search_common: { ceiling: 200, issue: null },
  search_rare: recorded,
  list_notes_by_title: { ceiling: 50, issue: 2725 },
  list_tasks_by_due: recorded,

  read_get_during_atomic_bulk: { ceiling: 100, issue: 2606 },
  read_health_during_atomic_bulk: { ceiling: 100, issue: 2606 },
  read_get_during_best_effort_bulk: { ceiling: 100, issue: 2606 },
  read_health_during_best_effort_bulk: { ceiling: 100, issue: 2606 },
  read_get_during_edge_bulk: { ceiling: 100, issue: 2606 },
  read_health_during_edge_bulk: { ceiling: 100, issue: 2606 },
  bulk_page_5000_per_entry: recorded,
  bulk_page_100_per_entry: recorded,
  bulk_page_ratio: { ceiling: 1.25, issue: 2606 },

  rss_at_rest: { ceiling: 300, issue: 2609 },
  rss_at_rest_with_store: { ceiling: 300, issue: 2609 },
  rss_after_bulk_1min: { ceiling: 300, issue: 2609 },
  rss_after_bulk_10s: { ceiling: null, issue: 2609, relative: true },
  rss_growth_after_bulk: { ceiling: 100, issue: 2609 },
  rss_peak: recorded,

  parent_of_write: { ceiling: 50, issue: 2607 },

  archive_export: { ceiling: 300, issue: 2612 },
  archive_export_first_byte: recorded,

  folder_scan: { ceiling: 60, issue: 2610 },
  folder_first_sync: { ceiling: 400, issue: null },
  folder_hydrate: recorded,
  folder_push: recorded,
  folder_notes_synced: recorded,

  folder_edit_to_server: { ceiling: 2000, issue: 2611 },
  folder_edit_cpu: recorded,
  folder_watch_cpu: { ceiling: 1, issue: 2608 },
  folder_watch_rss: recorded,

  device_hydrate: { ceiling: 100, issue: null },
  device_copy_size: recorded,
  device_follow_change: { ceiling: 1000, issue: null },

  server_restart: { ceiling: 2000, issue: null },
  server_restart_first: recorded,

  seed_rate: recorded,
  seed_errors: { ceiling: 0, issue: null },
  items_target: recorded,
  items_seeded: recorded,
  parent_of_edges: recorded,
  about_edges: recorded,

  tables_write_rate: recorded,
  tables_write_page: recorded,
  tables_rows_written: recorded,
  tables_read_item_during_write: { ceiling: 10, issue: 2836 },
  tables_read_row_page_during_write: { ceiling: 10, issue: 2836 },
  tables_read_row_during_write: { ceiling: 10, issue: 2836 },
  tables_read_tables_during_write: { ceiling: 10, issue: 2836 },
  tables_stream_lag_during_write: { ceiling: 10, issue: 2836 },
  tables_stream_live: recorded,
  tables_page_by_id: { ceiling: 20, issue: 2836 },
  tables_page_by_updated_at: { ceiling: 20, issue: 2836 },
  tables_page_by_order: { ceiling: 20, issue: 2838 },
  tables_page_by_column: recorded,
  tables_page_filtered: recorded,
  tables_total_100k: { ceiling: 50, issue: 2836 },
  tables_total_100k_by_column: recorded,
  tables_total_100k_by_id: recorded,
  tables_total_all: recorded,
  tables_undo_insert_batch: recorded,
  tables_undo_patch_batch: recorded,
  tables_patch_batch: recorded,
  tables_export: { ceiling: 30, issue: 2836 },
  tables_export_size: recorded,
  tables_restore: { ceiling: 30, issue: 2836 },
  tables_rows_restored: recorded,
  tables_purge_request: recorded,
  tables_purge_cleanup: recorded,
  tables_read_item_during_purge: { ceiling: 10, issue: 2836 },
  tables_read_row_page_during_purge: { ceiling: 10, issue: 2836 },
  tables_rss_after_write: recorded,
  tables_db_size: recorded,

  conversation_messages_written: recorded,
  conversation_activity_advances: recorded,
  conversation_fill_rate: recorded,
  conversation_append: { ceiling: 10, issue: 2838 },
  conversation_latest_50: { ceiling: 10, issue: 2838 },
  conversation_page_by_sent_at: recorded,
  conversations_list_by_activity: { ceiling: 50, issue: 2838 },
  conversation_export: recorded,
  conversation_export_size: recorded,
  conversation_restore: recorded,
  conversation_messages_restored: recorded,
  conversation_latest_50_after_restore: { ceiling: 10, issue: 2838 },
  conversation_rss: recorded,
  conversation_db_size: recorded,

  db_size: recorded,
  wal_size: recorded,
  rows_items: recorded,
};

export const KNOWN_OVER: Readonly<Record<string, number>> = {};

export const SEED_RATE_REFERENCE = 248;

export const SLOW_RUNNER_FACTOR = 1.25;

/** How far past its ceiling, beyond the runner's own slowness, a figure may be and still be put down to the runner; a noisy host hits the tail hardest. */
export const NOT_JUDGED_MARGIN = 2;

/** A regression in bulk writes lowers `seed_rate` too, so it can excuse the time figures up to their bound. */
export function runnerFactor(figures: readonly Figure[]): number | null {
  const reading = (name: string) => {
    const value = figures.find((figure) => figure.name === name)?.value;
    return typeof value === "number" && Number.isFinite(value) ? value : null;
  };
  const rate = reading("seed_rate");
  const seeded = reading("items_seeded");
  const target = reading("items_target");
  const errors = reading("seed_errors");
  if (rate === null || seeded === null || target === null || errors === null) {
    return null;
  }
  if (rate <= 0 || seeded < target || errors > 0) return null;
  return SEED_RATE_REFERENCE / rate;
}

export function isSlowRunner(factor: number | null): factor is number {
  return factor !== null && factor > SLOW_RUNNER_FACTOR;
}

const TIME_UNITS: readonly Unit[] = ["ms", "s", "cpu_s_per_min"];

export function overTimeCeilingAlone(figure: Figure): boolean {
  return (
    TIME_UNITS.includes(figure.unit) &&
    figure.ceiling !== null &&
    figure.errors === 0 &&
    Number.isFinite(figure.value) &&
    figure.value > figure.ceiling &&
    (figure.samples === null || figure.samples >= MIN_SAMPLES)
  );
}

export function explainedBySlowRunner(
  figure: Figure,
  figures: readonly Figure[],
): boolean {
  const factor = runnerFactor(figures);
  if (!isSlowRunner(factor) || !overTimeCeilingAlone(figure)) return false;
  return (
    figure.value <= (figure.ceiling as number) * factor * NOT_JUDGED_MARGIN
  );
}

function entryFor(name: string): CeilingEntry {
  const entry = CEILINGS[name];
  if (entry === undefined) {
    throw new Error(`no figure called "${name}" is in the ceilings table`);
  }
  return entry;
}

function judged(value: number, entry: CeilingEntry, errors: number): boolean {
  if (!Number.isFinite(value) || errors > 0) return false;
  return entry.ceiling === null || value <= entry.ceiling;
}

export interface FigureOptions {
  note?: string;
  errors?: number;
  ceiling?: number;
}

function entryWith(name: string, options: FigureOptions): CeilingEntry {
  const entry = entryFor(name);
  if (entry.relative === true) {
    if (options.ceiling === undefined) {
      throw new Error(
        `the figure "${name}" needs the ceiling its step works out`,
      );
    }
    return { ...entry, ceiling: options.ceiling };
  }
  if (options.ceiling !== undefined) {
    throw new Error(
      `the figure "${name}" has a ceiling in the table; none may be passed`,
    );
  }
  return entry;
}

export function scalar(
  name: string,
  unit: Unit,
  value: number,
  options: FigureOptions = {},
): Figure {
  const entry = entryWith(name, options);
  const errors = options.errors ?? 0;
  return {
    name,
    unit,
    value,
    p50: null,
    p95: null,
    samples: null,
    errors,
    ceiling: entry.ceiling,
    issue: entry.issue,
    passed: judged(value, entry, errors),
    note: options.note ?? null,
  };
}

/** A p95 of fewer samples is close to the slowest request, so it neither shows a drift nor earns a pass. */
export const MIN_SAMPLES = 20;

export function distribution(
  name: string,
  unit: Unit,
  samples: number[],
  options: FigureOptions = {},
): Figure {
  const entry = entryWith(name, options);
  const errors = options.errors ?? 0;
  if (samples.length === 0) {
    return {
      ...scalar(name, unit, Number.NaN, options),
      value: 0,
      samples: 0,
      passed: false,
      note: options.note ?? "no samples were measured",
    };
  }
  const sorted = [...samples].sort((a, b) => a - b);
  const p95 = percentile(sorted, 95);
  const tooFew = entry.ceiling !== null && sorted.length < MIN_SAMPLES;
  const note = [
    options.note,
    tooFew
      ? `${sorted.length} samples; a figure with a ceiling needs at least ${MIN_SAMPLES}`
      : undefined,
  ]
    .filter((part): part is string => part !== undefined)
    .join("; ");
  return {
    name,
    unit,
    value: p95,
    p50: percentile(sorted, 50),
    p95,
    samples: sorted.length,
    errors,
    ceiling: entry.ceiling,
    issue: entry.issue,
    passed: !tooFew && judged(p95, entry, errors),
    note: note === "" ? null : note,
  };
}

export function fragmentOf(
  step: string,
  figures: Figure[],
  learned: { items?: number } = {},
): Fragment {
  return { step, figures, items: learned.items ?? null };
}
