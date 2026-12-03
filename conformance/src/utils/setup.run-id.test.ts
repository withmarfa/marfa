import { describe, it, expect } from "vitest";
import { newRunId } from "./setup.js";

describe("newRunId", () => {
  const SAMPLES = 200;

  it("always begins with a letter, so it can head a dotted segment", () => {
    const offenders = Array.from({ length: SAMPLES }, () => newRunId()).filter(
      (id) => !/^[a-z]/.test(id),
    );
    expect(offenders).toEqual([]);
  });

  it("carries nothing the identifier grammar refuses", () => {
    const offenders = Array.from({ length: SAMPLES }, () => newRunId()).filter(
      (id) => !/^[a-z][a-z0-9-]*[a-z0-9]$/.test(id),
    );
    expect(offenders).toEqual([]);
  });

  it("does not repeat, so two files never collide on a fixture id", () => {
    const ids = new Set(Array.from({ length: SAMPLES }, () => newRunId()));
    expect(ids.size).toBe(SAMPLES);
  });
});
