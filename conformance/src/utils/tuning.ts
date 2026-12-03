export const TUNING_SETTING = "MARFA_TEST_TUNING";

export const NEVER_MS = "31536000000";

export const POLL_CEILING_MS = "3600000";

export function tuning(...pairs: string[]): Record<string, string> {
  return { [TUNING_SETTING]: pairs.join(",") };
}

export const QUIET_TUNING: readonly string[] = [
  `housekeeping_poll_ms=${POLL_CEILING_MS}`,
  `housekeeping_wake_ms=${NEVER_MS}`,
  `interval.audit-cleanup=${NEVER_MS}`,
  `interval.trash-purge=${NEVER_MS}`,
  `interval.event-log-cleanup=${NEVER_MS}`,
  `interval.inbound-delivery-cleanup=${NEVER_MS}`,
  `interval.version-thinning=${NEVER_MS}`,
  `interval.feed-expiry=${NEVER_MS}`,
  `interval.credential-cleanup=${NEVER_MS}`,
  `interval.enrichment-sweep=${NEVER_MS}`,
];

export function mergedTuning(...texts: (string | undefined)[]): string {
  return texts.filter((text) => text).join(",");
}
