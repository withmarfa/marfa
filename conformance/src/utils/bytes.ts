// Not `toEqual`: Vitest 5.1.2 compares typed arrays per byte, and an 8 MiB Buffer against a Uint8Array exhausts a 2 GiB heap and aborts the worker.
export function byteDifference(
  actual: Uint8Array,
  expected: Uint8Array,
): string | null {
  if (Buffer.compare(actual, expected) === 0) return null;
  const shared = Math.min(actual.length, expected.length);
  let offset = 0;
  while (offset < shared && actual[offset] === expected[offset]) offset++;
  return `${String(actual.length)} bytes where ${String(expected.length)} were expected, the first difference at offset ${String(offset)}`;
}
