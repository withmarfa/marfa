# Marfa's own pages

The pages the server draws itself (sign in, claiming, recovery, allowing an app or a device, passkeys and password, notices) share one stylesheet, `page.css`, and one script, `page.js`. The templates are in `../templates`.

## Parts

Every page is built from the parts below. A page names its parts and adds none of its own styling. The macros are in `../templates/partials/parts.html`; a template that uses them starts with `{% import "partials/parts.html" as parts %}`, and a macro that wraps content ends with `{% endcall %}`.

| Part | Macro | What it is for |
| --- | --- | --- |
| Head | `parts::head(title, lede)` | The page's one `h1` and at most one line under it. |
| Head with markup | `parts::head_with(title, name, after)` | A head whose line holds markup, such as an app's name set apart in a `bdi` for right-to-left text. The caller writes the line. |
| Field | `parts::field(id, label, ...)` | One input with its label inside the box. |
| Joined group | `parts::group(...)` | Fields that answer one question, in one box, with one hint or problem under it. With `live`, the line under the box is one the script fills in; `passkey_link` adds the "Use a passkey" button under it. |
| Code field | `parts::code_field(id, name, label, cells, dash, maxlength, ...)` | One input for a code, with a cell drawn behind it for each character. `cells` is how many (8 by default), `dash` is after which cell the dash sits (4), and `maxlength` is how many characters the input takes, so a typed space or dash is not refused (16). The device page's code is the only user today. The input takes no more letters and digits than it has cells, and a click or a drag chooses a place between the cells. It is named by `aria-label`, not a `label`. Without JavaScript, in forced colors, or when the page returns a value with more letters and digits than the cells hold, the input shows the code itself and changes nothing in it. |
| Shown code | `parts::code_shown(code, said, ...)` | A code in cells to compare with another screen; a screen reader reads `said`. |
| Check | `parts::check(id, name, label, checked)` | A choice the person ticks. Unticked unless `checked` is true. The label is the target. |
| Actions | `parts::actions()` | Buttons at the trailing edge, the main action last. |
| Box of rows | `parts::box_of_rows(symbols)` | A list of rows, each with words and at most one control. `symbols` lines the dividers up with the words of rows that start with an icon. |
| Icon | `parts::icon(name)` | The icon at the start of a row or in a button: `items`, `link`, `person`, `sliders`, `key`, `plus`, `lock` or `more`. |
| Command row | `parts::command_row(words, command)` | A row with a command on its second line, to copy as one command. |
| App mark | `parts::app_mark(mark)` | Whether a website stands behind an app's name: a box of one row right under the head, with an icon, the mark's words and at most one line under them. Every page that names an app has it, in that place. |
| Section | `parts::section(id, title, summary)` | A heading over a box, and the lines after it. No button sits in the heading: adding is the box's last row. With no `title` there is no heading, and `summary` marks the allow page's summary, which hides while its choices are open. |
| Row menu | `parts::menu(id, label)` | A round "…" button and the `popover` it opens, named for its row. The caller writes the items as buttons with `role="menuitem"` and names each one's action in `data-menu-action`. The script moves focus between the items, closes the menu on Tab or on a click of any item, and then sends a bubbling `menu-action` event from the item, with the action's name, the row (the menu's `li`) and the button that opened the menu in `detail`. `page.js` runs the passkeys page's `rename-passkey` and `remove-passkey` from `menuActions`; a new kind of row writes its items and adds its actions there, and the menu code does not change. The words an action shows, such as the remove confirmation's, are `data-` attributes on its item or row, so the script holds no copy. Without JavaScript the menu stays hidden. |
| Pop-up | `parts::pop(id, name, label, ...)` | A choice between levels, as a real `select`, named by `aria-label`. |
| Dialog | `parts::dialog(id, title, ...)` | A window over the page, drawn as a sheet at the bottom on a phone. With `inline`, a browser without JavaScript shows it under the page, so its form still works. |

The rows of the allow page are macros of their own in `../templates/partials/rows.html`: `rows::level` is a row with a pop-up of levels, and `rows::power` is a row of the admin powers with Allow or Don’t Allow.

To add a part, write its macro in `parts.html` and its rules in `page.css`, and add a state that shows it to `preview.rs`. Name the part for what it is, not for a page that uses it.

## Every page

These hold for every page, so a new page gets them by using the parts.

- **No name for the Marfa.** A page never shows the instance's name, and the tab title is the page's own title.
- **The label sits in the box.** The input comes before its label in the markup, `placeholder=" "` lets the stylesheet tell a filled field from an empty one, and the label lifts when the field is focused, filled or autofilled. Under reduced motion it moves without animation. A field has a real `label for`, a group is named by its `legend`, and the code field and a pop-up have no `label` element, so they carry an `aria-label`.
- **A problem replaces the hint.** A group shows one line under its box: its hint, or the problem, never both. A problem line is red text, and the field it names carries `aria-invalid="true"`.
- **Focus.** A page puts the cursor in the first empty field, or the first field with a problem, only when the device has a fine pointer, such as a mouse, and a phone waits for a tap so the keyboard does not cover the page. A page the script draws in place of the last one (the answer to a form) has no load for a screen reader to announce, so focus goes to its first problem line, or else to its `h1`, on a mouse and on a phone alike; it is never put in an input on a phone.
- **Buttons wait while a form sends.** A form's buttons are disabled until the answer arrives, and come back if the browser shows the page again from its cache.
- **A dialog returns focus** to the control that opened it.
- **A problem is announced once.** A line a script fills (`data-note`, `data-form-error`, `data-handoff-working`, `data-late-problem`, `data-password-changed`) stays in the page, empty, and is never hidden, so a screen reader hears its text arrive. A form the script sends empties its problem line before the request, so a failure that repeats is announced again. A page drawn in place moves focus to its first problem line, or else to its heading. A phone never gets focus in an input.
- **Messages are written once, in Rust.** `../messages.rs` holds the problems the script shows, and each page carries them in the `page-words` block, which the script reads. A line a template fills for the script carries its words in its own `data-message`, and a control that starts a use of the shared dialog carries that use's words in `data-confirm-*` attributes. No other Rust file under `http/` repeats a message from `messages.rs`; a test holds that.
- **A fault in one part of the script does not stop the others.** `watchPage` runs each part on its own; a part that throws is reported to the console and the rest still run.
- **Words wrap.** A row's second line and a field's label at rest are never cut off; a row grows. A command stays one command when it wraps.
- **Sizes are in `rem`.** Controls are 2 rem tall, compact ones 1.75 rem, and every control is 2.75 rem (44 px) on a phone (600 px wide or less). A button's words wrap and its row of actions wraps, so large text never runs off the page. On a phone the column fills the width.
- **A palette for light and dark.** Colors are the properties at the top of `page.css`, with one value for each in the dark block. Check the contrast of a new pair in both.
- **States are styled by what they are.** `:focus`, `:disabled`, `:autofill`, `[aria-invalid="true"]`, `[open]` and `[hidden]` are styled by their own selectors. A script adds a class only for a state a selector cannot read: `.js` on the page when the script runs; `.err` or `.hint` on a line, swapped as a problem comes and goes; `.open` on a row under a choice, as the pop-up above it changes; `.danger` or `.primary` on the confirm dialog's button for what it confirms; and on the code field `.at`, `.end` and `.picked` for the cell holding the caret and the cells selected (the input's own caret does not sit where the cells do), and `.plain` for a value the cells cannot hold.
- **A form with a required field is sent with `novalidate`.** The browser's own bubble never shows. A dialog's script, or for a form the browser sends the server's answer, shows the page's own problem line for an empty field. The preview test fails for a form with a required field and no `novalidate`.
- **Reduced motion and forced colors** are handled in the stylesheet: no animation under `prefers-reduced-motion`, and system colors under `forced-colors`.
- **Nothing depends on JavaScript to be readable.** A page without its script shows the same words and fields; the script only adds the checks and passkey steps.

## The allow page

One page, `consent.html`, asks for an app's access and for a device's, so a change to it changes both.

- **A summary, then the choices.** The box at the top says in one line each what the app gets. **Choose…** is a `details` at the start of the actions, and it opens the choices in place: Items, Profile and the admin level, each a real `select` with a label. It is a `details`, not a button, so it works without the script.
- **Allow submits.** Return activates the focused control. Allow is the form's default submit button: it is first in the markup, and the stylesheet's `order` draws it last. The tab order therefore reaches Allow before Don’t Allow, the reverse of how they are drawn.
- **Rows count only under their choice.** The rows under Each Type and Custom count only while the pop-up above them is set to that choice. A page without its script shows every row with a line after them saying so, and a page with its script shows the rows only under that choice. The line under the items says whether types added later are included, by the level chosen with the script and for each level offered without it.
- **A level is a word in title case,** from `src/app/oauth/words.rs`, which also holds the other words of the page. The command line and `GLOSSARY.md` use the same words for the levels, and `ci/access-words.test.ts` holds the three equal.
- **The mark stands apart from the name.** An app picks its own name, so whether that name is verified is said in a row of its own under the head, never in the same run of text. The app's name is in `bdi` so a long or right-to-left name wraps and keeps its place. The words are in `words.rs`, and `src/app/oauth/naming.rs` decides which mark an app gets.
- **An approval names every place it covers.** A line under the summary names the places besides the one in the mark, or a web app’s addresses. More than three are a list, one to a line, so none is lost in running text.
- **Confirm it’s you** is the shared dialog, a sheet at the bottom on a phone. Its password comes first and "Use a passkey" sits under it.

## Preview

The preview draws every page in every state its view can take, on made-up data, through the real page functions. It is built only for tests and is never part of a release.

To write it, run from `core/`:

```sh
MARFA_WRITE_PAGE_PREVIEW=/tmp/marfa-pages cargo nextest run -p marfa-server preview
```

The folder then holds one HTML file for each state and an `index.html` that shows each state at desktop (1280 px) and phone (390 px) width. Open `index.html` in a browser, or open a state's file for the page at full size.

A file is named after its state's slug, such as `sign-in-failed.html`. Without the variable the test still renders every state, which checks that each one renders.

### Screenshots

`preview-screenshots.sh` takes a headless Chrome screenshot of every state at both widths, beside the files:

```sh
core/marfa-server/src/http/pages/assets/preview-screenshots.sh /tmp/marfa-pages light
```

The second argument is `light` (the default) or `dark`. Set `CHROME` to use a browser other than the one the script finds.

### Add a state

Open `preview.rs`, in the folder above this one, and add a `State::new(slug, title, page)` to `states()`:

- `slug` is the file's name, such as `sign-in-failed`. Every file name is unique, and the test fails if one repeats.
- `title` is what the index shows for the state.
- `page` is the result of the page function for a view you build on made-up data.

A state that needs a click, such as a dialog open or a detail opened, takes `.after(&[...])` with preview-only scripts: the generator adds them after the page's own script, in the file only. `OPEN_CONFIRM_DIALOG` and `OPEN_DETAILS` are examples. `.choose_open()` opens the allow page's Choose… in the file, and `PICK` is a helper for picking a level in a row by its title. A state that needs the browser to lack something, such as passkey support, takes `.before(&[...])`, which runs ahead of the page's own script (`NO_PASSKEY_SUPPORT`). `.without_javascript()` writes the page with its script removed, to check what a reader sees with JavaScript off.

A new view gets a state for each thing it can show: its plain page, each problem it can name, and a long or right-to-left name where one is shown.
