// Only canonical integers: `1.0` and `01` would both read as 1.
export function contractVersionOf(infoVersion: string): number {
  if (!/^(0|[1-9][0-9]*)$/.test(infoVersion)) {
    throw new Error(
      `openapi.json's info.version is "${infoVersion}", not a contract version`,
    );
  }
  return Number(infoVersion);
}
