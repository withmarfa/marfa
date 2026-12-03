import type { Refusal } from "./protocol.js";

export function refusedCode(refusal: Refusal): string | null {
  return refusal.server?.code ?? refusal.local;
}

export function refusedDetails(refusal: Refusal): unknown {
  if (refusal.server) return refusal.server.details ?? null;
  const envelope = JSON.parse(refusal.raw) as {
    error?: { local?: { details?: unknown } | null };
  };
  return envelope.error?.local?.details ?? null;
}
