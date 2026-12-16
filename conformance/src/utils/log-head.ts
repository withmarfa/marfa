import { expect } from "vitest";

const WHOLE_NUMBER = /^\d+$/;

/** The `details` a `POST /edges` refusal carries, with the `log_head` of `edges/create-refused-log-head`. */
export function refusedCreate(
  details: Record<string, unknown>,
): Record<string, unknown> {
  return { ...details, log_head: expect.stringMatching(WHOLE_NUMBER) };
}

/** The `details` of a server's `POST /edges` refusal without its `log_head`, which must be a whole-number string. */
export function withoutLogHead(details: unknown): unknown {
  expect(details, "the refusal carries no details").toBeTypeOf("object");
  const { log_head: logHead, ...rest } = details as Record<string, unknown>;
  expect(logHead, "the refusal names no log head").toEqual(
    expect.stringMatching(WHOLE_NUMBER),
  );
  return rest;
}
