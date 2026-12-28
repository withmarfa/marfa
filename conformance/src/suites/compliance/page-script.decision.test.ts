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

const CONFIRMING = `<main><h1>Passkeys</h1>
<ul><li data-passkey-row="a1" data-name="Phone" data-more-label="L more for {name}"><span class="name"><bdi>Phone</bdi></span>
<button type="button" class="more" popovertarget="more-a1" aria-label="L more for Phone" hidden data-js>More</button>
<div id="more-a1" class="menu" popover role="menu" aria-label="L more for Phone"><button type="button" role="menuitem" data-menu-action="remove-passkey" data-confirm-title="L remove {name}?" data-confirm-lede="L lede" data-confirm-password-lede="L password lede" data-confirm-button="L remove">Remove</button>
<button type="button" role="menuitem" data-menu-action="rename-passkey">Rename</button>
<button type="button" role="menuitem" data-menu-action="open-thing">Open</button></div></li></ul></main>
<dialog id="rename-dialog"><form method="dialog"><h2>Rename</h2><p id="rename-note" data-note data-hint=""></p><input id="rename-passkey" class="in"><button type="button" data-dialog-cancel>Cancel</button><button type="submit">Rename</button></form></dialog>
<dialog id="confirm-dialog"><form method="dialog"><h2>Confirm</h2><p id="confirm-text" class="lede">Default lede</p><p id="confirm-problem" data-confirm-problem></p>
<div data-confirm-fields><p class="hint" id="confirm-note" data-note data-hint=""></p><input id="confirm-password" class="in" type="password"></div>
<button type="button" data-dialog-cancel>Cancel</button><button type="submit" data-confirm-submit>Confirm</button></form></dialog>
<script type="application/json" id="page-words">${JSON.stringify(WORDS)}</script>`;

// happy-dom has no popover methods, so a menu opens and closes by an attribute.
const POPOVER = `Object.assign(HTMLElement.prototype, {
  showPopover() { this.setAttribute("data-shown", ""); },
  hidePopover() { this.removeAttribute("data-shown"); },
});`;

const withMenus = (
  html: string,
  request: Parameters<typeof openPageWithScript>[2],
) => openPageWithScript(html, POPOVER + SCRIPT, request);

describe("the page script's row menu", () => {
  it("closes on any item and passes its action to the page, so a new kind of row needs no change to the menu", async () => {
    const page = withMenus(CONFIRMING, async () => answer(200));
    const menu = page.document.getElementById("more-a1") as unknown as {
      showPopover(): void;
      hasAttribute(name: string): boolean;
    };
    menu.showPopover();
    expect(menu.hasAttribute("data-shown")).toBe(true);
    const seen: unknown[] = [];
    page.document.addEventListener("menu-action", (event) => {
      const { action, row } = (
        event as unknown as {
          detail: { action: string; row: { dataset: { passkeyRow: string } } };
        }
      ).detail;
      seen.push([action, row.dataset.passkeyRow]);
    });
    (
      page.document.querySelector(
        '[data-menu-action="open-thing"]',
      ) as unknown as HTMLElement
    ).click();
    expect(seen).toEqual([["open-thing", "a1"]]);
    expect(menu.hasAttribute("data-shown")).toBe(false);
  });

  it("takes the words of removing a passkey from the page, with the name set apart", async () => {
    const page = withMenus(CONFIRMING, async () => answer(200));
    (
      page.document.querySelector(
        '[data-menu-action="remove-passkey"]',
      ) as unknown as HTMLElement
    ).click();
    await page.settled();
    const dialog = page.document.getElementById("confirm-dialog")!;
    expect(dialog.querySelector("h2")!.textContent).toBe("L remove Phone?");
    expect(dialog.querySelector("h2 bdi")!.textContent).toBe("Phone");
    expect(dialog.querySelector("#confirm-text")!.textContent).toBe("L lede");
    expect(dialog.querySelector("[data-confirm-submit]")!.textContent).toBe(
      "L remove",
    );
  });

  it("names a renamed row's controls from the page's own words", async () => {
    const page = withMenus(CONFIRMING, async () => answer(200));
    (
      page.document.querySelector(
        '[data-menu-action="rename-passkey"]',
      ) as unknown as HTMLElement
    ).click();
    const field = page.document.getElementById(
      "rename-passkey",
    ) as unknown as HTMLInputElement;
    field.value = "Laptop";
    page.document
      .getElementById("rename-dialog")!
      .querySelector("form")!
      .dispatchEvent(new page.window.Event("submit", { cancelable: true }));
    await page.settled();
    expect(
      page.document.querySelector(".more")!.getAttribute("aria-label"),
    ).toBe("L more for Laptop");
    expect(
      page.document.getElementById("more-a1")!.getAttribute("aria-label"),
    ).toBe("L more for Laptop");
  });
});

describe("the page script's words, in the confirm dialog's lockout", () => {
  async function confirmWith(reply: () => Response) {
    const page = withMenus(CONFIRMING, async (path) =>
      path.startsWith("/owner/passkeys/")
        ? new Response(
            JSON.stringify({ error: { details: { needs: "recent_sign_in" } } }),
            { status: 403, headers: { "content-type": "application/json" } },
          )
        : reply(),
    );
    (
      page.document.querySelector(
        '[data-menu-action="remove-passkey"]',
      ) as unknown as HTMLElement
    ).click();
    const form = page.document.querySelector("#confirm-dialog form")!;
    const submit = () =>
      form.dispatchEvent(new page.window.Event("submit", { cancelable: true }));
    submit();
    await page.settled();
    (
      page.document.getElementById(
        "confirm-password",
      ) as unknown as HTMLInputElement
    ).value = "a password";
    submit();
    await page.settled();
    return page.document.getElementById("confirm-note")!.textContent;
  }

  it("says to try again later when the server gives no wait", async () => {
    expect(await confirmWith(() => answer(429))).toBe(WORDS.tooManyLater);
  });

  it("says the wait the server gives, in minutes", async () => {
    expect(await confirmWith(() => answer(429, { "retry-after": "61" }))).toBe(
      "W many, in W 2 more.",
    );
  });
});

const FORM_ERROR = `<main><h1>Passkeys</h1><form id="f" method="post" action="/auth/x" data-change><p class="err" role="alert" data-form-error></p><button type="submit">Go</button></form></main>
<script type="application/json" id="page-words">${JSON.stringify(WORDS)}</script>`;

describe("the page script's problem line after a form is sent", () => {
  it("empties the line when the form is sent, so a second identical failure is announced again", async () => {
    const failed = () =>
      new Response(JSON.stringify({ error: { message: "Same problem." } }), {
        status: 400,
        headers: { "content-type": "application/json" },
      });
    const page = openPageWithScript(FORM_ERROR, SCRIPT, async () => failed());
    const line = page.document.querySelector("[data-form-error]")!;
    const send = () =>
      page.document
        .getElementById("f")!
        .dispatchEvent(new page.window.Event("submit", { cancelable: true }));
    send();
    expect(line.textContent).toBe("");
    await page.settled();
    expect(line.textContent).toBe("Same problem.");
    send();
    expect(line.textContent).toBe("");
    await page.settled();
    expect(line.textContent).toBe("Same problem.");
  });
});

const SIGN_IN = `<main><form><input type="hidden" name="return_to" value="/auth/owner/passkeys"><input type="hidden" name="prompt" value="login"></form>
<button type="button" data-passkey="sign-in" hidden>Use Passkey</button></main>`;

// The script looks for these as it runs, and happy-dom offers no passkeys.
const PASSKEY_BROWSER = `Object.defineProperty(window, "isSecureContext", { value: true });
window.PublicKeyCredential = function () {};
`;

describe("the page script's way back to sign-in after a refused passkey", () => {
  it("keeps the page asking for a sign-in where it was asked for again", async () => {
    const page = openPageWithScript(
      SIGN_IN,
      PASSKEY_BROWSER + SCRIPT,
      async () => answer(401),
    );
    const sent: string[] = [];
    page.window.location.assign = (to: string) => void sent.push(to);
    (
      page.document.querySelector("[data-passkey]") as unknown as HTMLElement
    ).click();
    await page.settled();
    expect(sent).toEqual([
      "/auth/sign-in?error=passkey&return_to=%2Fauth%2Fowner%2Fpasskeys&prompt=login",
    ]);
  });
});
