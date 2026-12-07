import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import { describe, expect, it } from "vitest";
import { openPageWithScript } from "../../utils/page-dom.js";

const SCRIPT = readFileSync(
  join(
    dirname(fileURLToPath(import.meta.url)),
    "../../../../core/marfa-server/src/http/pages/assets/page.js",
  ),
  "utf8",
);

// Words no page says, so a message on the page can only have come from the words block.
const WORDS = {
  somethingWentWrong: "W wrong",
  enterPassword: "W enter password",
  enterCurrentPassword: "W enter current",
  enterPasskeyName: "W enter name",
  passwordNotRight: "W not right",
  passwordTooShort: "W too short",
  passwordsDiffer: "W differ",
  deviceHasPasskey: "W has passkey",
  tooManyIn: "W many, in {wait}.",
  tooManyInOrPasskey: "W many, in {wait}, or key.",
  tooManyLater: "W many, later.",
  tooManyLaterOrPasskey: "W many, later, or key.",
  oneMinute: "W one",
  manyMinutes: "W {minutes} more",
};

const CHANGE_PASSWORD = `<main class="col"><div class="head"><h1>Passkeys and password</h1></div>
<button type="button" class="btn small" data-change-password data-js>Change…</button>
<dialog id="change-dialog"><form method="post" action="/auth/owner/password" novalidate data-handled><h2>Change your password</h2>
<div class="fields"><div><div class="group"><div class="field"><input id="current-password" class="in" type="password" name="current_password" placeholder=" "><label for="current-password">Current password</label></div></div>
<div class="under"><p class="hint" id="current-note" aria-live="polite" data-note data-hint=""></p></div></div>
<div><div class="group"><div class="field"><input id="new-password" class="in" type="password" name="new_password" placeholder=" "><label for="new-password">New password</label></div>
<div class="field"><input id="new-password-again" class="in" type="password" name="confirm_password" placeholder=" "><label for="new-password-again">Confirm new password</label></div></div>
<div class="under"><p class="hint" id="new-note" aria-live="polite" data-note data-hint="At least 8 characters.">At least 8 characters.</p></div></div></div>
<div class="actions"><button type="button" class="btn" data-dialog-cancel hidden data-js>Cancel</button><button type="submit" class="btn primary">Change Password</button></div></form></dialog></main>
<script type="application/json" id="page-words">${JSON.stringify(WORDS)}</script>`;

const answer = (status: number, headers: Record<string, string> = {}) =>
  new Response(JSON.stringify({ error: { details: {} } }), {
    status,
    headers: { "content-type": "application/json", ...headers },
  });

async function changePassword(
  values: { current: string; next: string; again: string },
  reply: () => Response,
) {
  const page = openPageWithScript(CHANGE_PASSWORD, SCRIPT, async () => reply());
  const { document, window } = page;
  const field = (id: string) =>
    document.getElementById(id) as unknown as HTMLInputElement;
  (
    document.querySelector("[data-change-password]") as unknown as HTMLElement
  ).click();
  field("current-password").value = values.current;
  field("new-password").value = values.next;
  field("new-password-again").value = values.again;
  document
    .getElementById("change-dialog")!
    .querySelector("form")!
    .dispatchEvent(new window.Event("submit", { cancelable: true }));
  await page.settled();
  return {
    new: document.getElementById("new-note")!,
    current: document.getElementById("current-note")!,
  };
}

const typed = {
  current: "old password",
  next: "a new password",
  again: "a new password",
};

describe("the page script's words, in the change password dialog", () => {
  it("says to try again later when the server gives no wait", async () => {
    const note = (await changePassword(typed, () => answer(429))).new;
    expect(note.textContent).toBe(WORDS.tooManyLater);
  });

  it("says the wait the server gives, in minutes", async () => {
    const wait = (seconds: string) =>
      changePassword(typed, () => answer(429, { "retry-after": seconds }));
    expect((await wait("60")).new.textContent).toBe("W many, in W one.");
    expect((await wait("61")).new.textContent).toBe("W many, in W 2 more.");
  });

  it("says a wait it cannot read as none", async () => {
    const note = (
      await changePassword(typed, () =>
        answer(429, { "retry-after": "Wed, 21 Oct 2026 07:28:00 GMT" }),
      )
    ).new;
    expect(note.textContent).toBe(WORDS.tooManyLater);
  });

  it("takes every other problem from the page's words", async () => {
    const first = await changePassword({ ...typed, current: "" }, () =>
      answer(200),
    );
    expect(first.current.textContent).toBe(WORDS.enterCurrentPassword);
    const short = await changePassword(
      { current: "x", next: "short", again: "short" },
      () => answer(200),
    );
    expect(short.new.textContent).toBe(WORDS.passwordTooShort);
    const differ = await changePassword(
      { ...typed, again: "another one" },
      () => answer(200),
    );
    expect(differ.new.textContent).toBe(WORDS.passwordsDiffer);
    const failed = await changePassword(typed, () => answer(500));
    expect(failed.new.textContent).toBe(WORDS.somethingWentWrong);
  });
});

const CHANGING = `<main><h1>Sign in</h1><form id="f" method="post" action="/auth/x" data-change data-page><input class="in" name="a"><button type="submit">Go</button></form></main>
<script type="application/json" id="page-words">${JSON.stringify(WORDS)}</script>`;

async function sendForm(reply: string, fine: boolean) {
  const page = openPageWithScript(
    CHANGING,
    SCRIPT,
    async () =>
      new Response(reply, {
        status: 400,
        headers: { "content-type": "text/html" },
      }),
    { fine },
  );
  page.document
    .getElementById("f")!
    .dispatchEvent(new page.window.Event("submit", { cancelable: true }));
  await page.settled();
  return page.document.activeElement;
}

describe("the page script's focus after a page drawn in place", () => {
  const problem = `<main><h1>Sign in</h1><p class="err" role="alert">That did not work.</p><input class="in" name="a" aria-invalid="true"></main>`;

  it("moves focus to the first problem line, which stops being an alert", async () => {
    for (const fine of [true, false]) {
      const focused = await sendForm(problem, fine);
      expect(focused?.textContent).toBe("That did not work.");
      expect(focused?.getAttribute("role")).toBeNull();
    }
  });

  it("moves focus to the heading when the page shows no problem, and never into an input on a phone", async () => {
    const focused = await sendForm(
      `<main><h1>Done</h1><input class="in" name="a"></main>`,
      false,
    );
    expect(focused?.tagName).toBe("H1");
  });
});

describe("the page script's parts, on a page with a menu that is not a passkey's", () => {
  const menu = `<main><h1>Things</h1>
<ul><li><button type="button" class="more" popovertarget="more-1" hidden data-js>More</button><div id="more-1" class="menu" popover role="menu"><button type="button" role="menuitem" data-thing>Open</button></div></li></ul>
<div class="code"><input id="code" class="in" name="code" maxlength="16"><span class="cells"><span class="cell"></span><span class="cell"></span><span class="cell"></span><span class="cell"></span></span></div></main>`;

  it("still draws the code field, and the menu opens", async () => {
    const page = openPageWithScript(menu, SCRIPT, async () => answer(200));
    const input = page.document.getElementById("code") as unknown as {
      value: string;
      dispatchEvent(event: unknown): boolean;
    };
    input.value = "ab12";
    input.dispatchEvent(new page.window.Event("input"));
    const cells = [...page.document.querySelectorAll(".cell")].map(
      (cell) => cell.textContent,
    );
    expect(cells).toEqual(["A", "B", "1", "2"]);
    const more = page.document.querySelector(".more") as unknown as HTMLElement;
    expect(more.hasAttribute("hidden")).toBe(false);
  });

  it("runs the other parts when one of them fails", async () => {
    const faults: unknown[] = [];
    const page = openPageWithScript(
      `<main><h1>Broken</h1><form id="owner-form"></form>${menu.slice(menu.indexOf('<div class="code"'))}`,
      SCRIPT,
      async () => answer(200),
    );
    page.window.addEventListener("error", (event) => {
      faults.push((event as unknown as { error: unknown }).error);
      event.preventDefault();
    });
    const input = page.document.getElementById("code") as unknown as {
      value: string;
      dispatchEvent(event: unknown): boolean;
    };
    input.value = "ab12";
    input.dispatchEvent(new page.window.Event("input"));
    await new Promise((resolve) => setTimeout(resolve, 10));
    expect(
      [...page.document.querySelectorAll(".cell")].map(
        (cell) => cell.textContent,
      ),
    ).toEqual(["A", "B", "1", "2"]);
    expect(faults).toHaveLength(1);
  });
});
