import { runInNewContext } from "node:vm";

/** What the page script asked of the browser, which a test reads after the script settled. */
export interface ScriptRun {
  /** Each address the script replaced the page with. */
  replaced: string[];
  /** Each address the script put in the history in place of the one opened. */
  rewritten: string[];
  /** Resolves once the script has no request left open. */
  settled(): Promise<void>;
}

export interface OpenedPage {
  pathname: string;
  search: string;
  hash: string;
}

/**
 * The script of a setup or sign-in page as the server inlines it, so a test runs what a browser runs.
 */
export function scriptOf(html: string): string {
  const found =
    /<script\b(?![^>]*\btype="application\/json")[^>]*>([\s\S]*?)<\/script>/i.exec(
      html,
    );
  if (found?.[1] === undefined) throw new Error("the page carries no script");
  return found[1];
}

/**
 * Runs a page's script as a browser opening `opened` would, with a page that holds none of the elements the script looks for and the `fetch` the caller gives for the script's own requests. It reaches the browser only through `location`, `history`, `fetch` and a document with nothing in it.
 */
export function runPageScript(
  script: string,
  opened: OpenedPage,
  request: (path: string, init: RequestInit) => Promise<Response>,
): ScriptRun {
  const replaced: string[] = [];
  const rewritten: string[] = [];
  const open: Promise<unknown>[] = [];
  const none = () => [];
  const nothing = () => null;
  const document = {
    documentElement: { classList: { add() {} } },
    querySelectorAll: none,
    querySelector: nothing,
    getElementById: nothing,
    addEventListener() {},
    activeElement: null,
  };
  const context = {
    document,
    location: {
      ...opened,
      hostname: "localhost",
      replace: (to: string) => replaced.push(to),
      assign: (to: string) => replaced.push(to),
    },
    history: {
      replaceState: (_state: unknown, _title: string, to: string) =>
        rewritten.push(to),
    },
    fetch: (path: string, init: RequestInit) => {
      const answer = request(path, init);
      // The script reads the body after the headers: count that read as open too.
      open.push(
        answer
          .then((response) => response.clone().arrayBuffer())
          .catch(() => undefined),
      );
      return answer;
    },
    HTMLElement: class {},
    HTMLInputElement: class {},
    window: { isSecureContext: false },
    matchMedia: () => ({ matches: false }),
    URLSearchParams,
    addEventListener() {},
  };
  runInNewContext(script, context);
  return {
    replaced,
    rewritten,
    async settled() {
      // The script chains a few promises after its request: wait until none is new.
      for (let turn = 0; turn < 5; turn++) {
        await Promise.all(open);
        await new Promise((resolve) => setImmediate(resolve));
      }
    },
  };
}
