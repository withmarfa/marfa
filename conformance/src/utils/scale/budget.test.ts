import { describe, expect, it } from "vitest";
import { measureWithin } from "./budget.js";

const budget = { ms: 30_000, warmUp: 3, samples: 90 };

function requestsOf(ms: number, refused = false) {
  let clock = 0;
  let asked = 0;
  return {
    ask: () => {
      clock += ms;
      asked++;
      return Promise.resolve(refused ? null : ms);
    },
    now: () => clock,
    asked: () => asked,
  };
}

describe("measureWithin", () => {
  it("takes every sample, and leaves out the warm-up, when the requests are quick", async () => {
    const quick = requestsOf(10);
    const measured = await measureWithin(budget, quick.ask, quick.now);
    expect(measured.times).toHaveLength(90);
    expect(measured.note).toBeNull();
    expect(quick.asked()).toBe(93);
  });

  it("stops when the budget is spent, warm-up included, and says so", async () => {
    const slow = requestsOf(2_000);
    const measured = await measureWithin(budget, slow.ask, slow.now);
    expect(measured.times).toHaveLength(12);
    expect(measured.note).toMatch(/12 of 90 times.*30 s/);
  });

  it("takes one sample even when the warm-up spent the budget", async () => {
    const slowest = requestsOf(40_000);
    const measured = await measureWithin(budget, slowest.ask, slowest.now);
    expect(measured.times).toEqual([40_000]);
    expect(slowest.asked()).toBe(2);
  });

  it("counts a refused request and keeps no time of it", async () => {
    const refused = requestsOf(20_000, true);
    const measured = await measureWithin(budget, refused.ask, refused.now);
    expect(measured.times).toEqual([]);
    expect(measured.errors).toBe(1);
  });
});
