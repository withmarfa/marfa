import { measureWithin } from "../../src/utils/scale/budget.js";
import {
  distribution,
  type Figure,
  type Unit,
} from "../../src/utils/scale/figures.js";
import { RARE_WORD, scaleItem } from "../../src/utils/scale/generator.js";
import {
  api,
  ok,
  readSample,
  Recorder,
  log,
  sleep,
  targetItems,
} from "./context.js";

const ADDRESSES_PER_ASK = 20;

// Saved addresses as a browser would send them, with a `www.` alias and a tracking tag, beside as many no item holds.
function addressAsks(): string[][] {
  const saved: string[] = [];
  for (let n = 1; n <= targetItems() && saved.length < 400; n += 97) {
    const item = scaleItem(n);
    if (item.type === "core.bookmark") saved.push(String(item.properties?.url));
  }
  const sent = (url: string) =>
    `${url.replace("://", "://www.")}?utm_source=scale`;
  const half = ADDRESSES_PER_ASK / 2;
  const asks: string[][] = [];
  for (let at = 0; at + half <= saved.length; at += half) {
    const kept = saved.slice(at, at + half);
    asks.push([
      ...kept.map(sent),
      ...kept.map((url) => sent(`${url}-unsaved`)),
    ]);
  }
  return asks;
}

const WARM_UP = 20;

const KEYS_READY_MS = 120_000;

async function timed(
  name: string,
  unit: Unit,
  samples: number,
  path: (i: number) => string,
  readyUnder?: number,
  body?: (i: number) => object,
): Promise<Figure> {
  const ask = (i: number) =>
    body === undefined ? api("GET", path(i)) : api("POST", path(i), body(i));
  for (let i = 0; i < WARM_UP; i++) await ask(i);
  const gaveUp = performance.now() + KEYS_READY_MS;
  while (readyUnder !== undefined && performance.now() < gaveUp) {
    const answer = await ask(0);
    if (ok(answer) && answer.ms < readyUnder) break;
    await sleep(500);
  }
  const times: number[] = [];
  let errors = 0;
  for (let i = 0; i < samples; i++) {
    const answer = await ask(i);
    if (!ok(answer)) {
      errors++;
      if (errors === 1)
        log(`${name}: ${answer.status} ${answer.text.slice(0, 200)}`);
      continue;
    }
    times.push(answer.ms);
  }
  return distribution(name, unit, times, { errors });
}

const BENEATH_BUDGET = { ms: 30_000, warmUp: 3, samples: 90 };

/** What a synced folder whose query has `beneath` asks: a page, the count and a one-row check. */
async function listBeneath(collection: string | null): Promise<Figure> {
  const name = "list_beneath";
  if (collection === null) {
    return distribution(name, "ms", [], {
      errors: 1,
      note: "the seed did not make the largest collection",
    });
  }
  const query = `tier=all&state=active&beneath=${collection}`;
  const paths = [
    `/items?${query}&limit=50`,
    `/items/stats?by=type&${query}`,
    `/items?${query}&include=metadata&limit=1`,
  ];
  const { times, errors, note } = await measureWithin(
    BENEATH_BUDGET,
    async (i) => {
      const answer = await api("GET", paths[i % paths.length] as string);
      if (ok(answer)) return answer.ms;
      log(`${name}: ${answer.status} ${answer.text.slice(0, 200)}`);
      return null;
    },
  );
  return distribution(name, "ms", times, {
    errors,
    ...(note === null ? {} : { note }),
  });
}

export async function reads(): Promise<void> {
  const recorder = new Recorder("reads");
  const { ids, largestCollection } = readSample();
  const lists = [
    "/items?limit=50",
    "/items?limit=50&type=core.note",
    "/items?limit=50&type=core.task",
  ];
  recorder.add(
    await timed(
      "get_item",
      "ms",
      300,
      (i) => `/items/${ids[(i * 7) % ids.length]}`,
    ),
  );
  recorder.add(
    await timed("list_50", "ms", 150, (i) => lists[i % lists.length] as string),
  );
  recorder.add(
    await timed("search_common", "ms", 100, () => "/search?q=garden&limit=20"),
  );
  recorder.add(
    await timed(
      "search_rare",
      "ms",
      100,
      () => `/search?q=${RARE_WORD}&limit=20`,
    ),
  );
  recorder.add(
    await timed(
      "list_notes_by_title",
      "ms",
      100,
      () =>
        `/items?limit=50&type=core.note&sort=${encodeURIComponent("properties.title")}`,
      50,
    ),
  );
  recorder.add(
    await timed(
      "list_tasks_by_due",
      "ms",
      100,
      () =>
        `/items?limit=50&type=core.task&sort=${encodeURIComponent("properties.due_at")}`,
      50,
    ),
  );
  const asks = addressAsks();
  recorder.add(
    await timed(
      "find_by_address",
      "ms",
      100,
      () => "/items/addresses",
      undefined,
      (i) => ({ addresses: asks[i % asks.length] }),
    ),
  );
  recorder.add(await listBeneath(largestCollection));
  recorder.finish();
}
