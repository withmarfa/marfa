import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";
import { runPageScript } from "../../utils/page-script.js";

const SCRIPT = readFileSync(
  join(
    dirname(fileURLToPath(import.meta.url)),
    "../../../../core/marfa-server/src/http/pages/assets/page.js",
  ),
  "utf8",
);

const answering = (status: number) => async () =>
  new Response(JSON.stringify({}), { status });

async function openedWith(search: string, status: number) {
  const requests: string[] = [];
  const run = runPageScript(
    SCRIPT,
    { pathname: "/setup", search, hash: "#handoff=ticket" },
    async (path) => {
      requests.push(path);
      return answering(status)();
    },
  );
  await run.settled();
  return { run, requests };
}

describe("the setup page script after a handoff", () => {
  it("loads setup again with the query string the page was opened with, encoded as it came", async () => {
    const search =
      "?return_to=%2Foauth%2Fauthorize%3Fclient_id%3Dan-app%26state%3Dkept%2520state";
    const { run, requests } = await openedWith(search, 200);
    expect(requests).toEqual(["/setup/exchange"]);
    expect(run.rewritten).toEqual([`/setup${search}`]);
    expect(run.replaced).toEqual([`/setup${search}`]);
  });

  it("does the same where setup was already claimed", async () => {
    const { run } = await openedWith("?return_to=%2Fa", 409);
    expect(run.replaced).toEqual(["/setup?return_to=%2Fa"]);
  });

  it("loads plain setup for a link with no query string", async () => {
    const { run } = await openedWith("", 200);
    expect(run.replaced).toEqual(["/setup"]);
  });

  it("leaves the page where it is when the exchange is refused", async () => {
    const { run } = await openedWith("?return_to=%2Fa", 401);
    expect(run.replaced).toEqual([]);
  });

  it("does nothing on a page with no ticket in its address", async () => {
    const requests: string[] = [];
    const run = runPageScript(
      SCRIPT,
      { pathname: "/setup", search: "?return_to=%2Fa", hash: "" },
      async (path) => {
        requests.push(path);
        return answering(200)();
      },
    );
    await run.settled();
    expect(requests).toEqual([]);
    expect(run.replaced).toEqual([]);
  });
});
