import { describe, expect, it } from "vitest";
import { pickStoredNights } from "./nights.js";

const artifact = (
  id: number,
  run: Record<string, unknown> = {},
  overrides: Record<string, unknown> = {},
) => ({
  id,
  name: "scale-figures",
  expired: false,
  workflow_run: { id: id * 10, head_branch: "main", ...run },
  ...overrides,
});

describe("choosing the stored nights", () => {
  it("takes the nights of main, without this run, another branch or an expired one", () => {
    const listing = {
      artifacts: [
        artifact(5),
        artifact(4),
        artifact(3, { head_branch: "ci/x" }),
        artifact(2, {}, { expired: true }),
        artifact(1),
      ],
    };
    expect(pickStoredNights(listing, "50")).toEqual([4, 1]);
  });

  it("is empty when the listing is not shaped like one", () => {
    expect(pickStoredNights({ artifacts: [{ id: 1 }, null] }, "1")).toEqual([]);
    expect(pickStoredNights({}, "1")).toEqual([]);
    expect(pickStoredNights(null, "1")).toEqual([]);
  });
});
