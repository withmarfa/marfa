import { Window } from "happy-dom";

export interface ScriptedPage {
  window: Window;
  document: Window["document"];
  settled(): Promise<void>;
}

// A mouse has a fine pointer; a phone's touch screen does not.
export interface Pointer {
  fine: boolean;
}

export function openPageWithScript(
  html: string,
  script: string,
  request: (path: string, init: RequestInit) => Promise<Response>,
  pointer: Pointer = { fine: true },
  url = "http://localhost/auth/owner/passkeys",
): ScriptedPage {
  const window = new Window({ url });
  const open: Promise<unknown>[] = [];
  window.document.write(html);
  Object.assign(window, {
    matchMedia: (query: string) => ({
      matches: query.includes("pointer: fine") && pointer.fine,
    }),
    scrollTo() {},
    fetch: (path: string, init: RequestInit) => {
      const answer = request(path, init);
      open.push(
        answer
          .then((response) => response.clone().arrayBuffer())
          .catch(() => undefined),
      );
      return answer;
    },
  });
  window.eval(script);
  return {
    window,
    document: window.document,
    async settled() {
      for (let turn = 0; turn < 5; turn++) {
        await Promise.all(open);
        await new Promise((resolve) => setImmediate(resolve));
      }
    },
  };
}
