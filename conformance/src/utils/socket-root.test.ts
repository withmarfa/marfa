import {
  chmodSync,
  mkdirSync,
  realpathSync,
  statSync,
  symlinkSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { describe, expect, it } from "vitest";
import { socketRoot } from "./socket-root.js";
import { tempFolder } from "./temp-folder.js";

function parent(): string {
  return tempFolder("marfa-root-test-");
}

describe("the folder that holds sockets", () => {
  it("is made closed to group and others, and is the same folder every time", () => {
    const where = parent();
    const root = socketRoot({ parent: where, uid: process.getuid?.() });
    expect(root).toBe(join(where, `marfa-${String(process.getuid?.())}`));
    expect(statSync(root).mode & 0o777).toBe(0o700);
    expect(socketRoot({ parent: where, uid: process.getuid?.() })).toBe(root);
  });

  it("is short enough for a socket however long the temporary folder is", () => {
    expect(socketRoot().length).toBeLessThan(40);
  });

  it("is resolved through a link in its parent", () => {
    const where = parent();
    const real = join(where, "real");
    mkdirSync(real);
    symlinkSync(real, join(where, "link"));
    const root = socketRoot({
      parent: join(where, "link"),
      uid: process.getuid?.(),
    });
    expect(root.startsWith(real)).toBe(true);
  });

  it("refuses a symbolic link, naming it", () => {
    const where = parent();
    const uid = process.getuid?.();
    const elsewhere = join(where, "elsewhere");
    mkdirSync(elsewhere, { mode: 0o700 });
    const link = join(where, `marfa-${String(uid)}`);
    symlinkSync(elsewhere, link);
    expect(() => socketRoot({ parent: where, uid })).toThrow(link);
  });

  it("refuses a folder open to group or others, naming it, and leaves its mode alone", () => {
    const where = parent();
    const uid = process.getuid?.();
    const open = join(where, `marfa-${String(uid)}`);
    mkdirSync(open);
    chmodSync(open, 0o750);
    expect(() => socketRoot({ parent: where, uid })).toThrow(open);
    expect(statSync(open).mode & 0o777).toBe(0o750);
  });

  it("refuses a folder another user owns, naming it", () => {
    const where = parent();
    const other = (process.getuid?.() ?? 0) + 1;
    expect(() => socketRoot({ parent: where, uid: other })).toThrow(
      join(where, `marfa-${String(other)}`),
    );
  });

  it("refuses a file in its place", () => {
    const where = parent();
    const uid = process.getuid?.();
    const file = join(where, `marfa-${String(uid)}`);
    writeFileSync(file, "");
    expect(() => socketRoot({ parent: where, uid })).toThrow(file);
  });

  it("is the temporary folder where the platform has no user ids", () => {
    expect(socketRoot({ uid: undefined })).toBe(realpathSync(tmpdir()));
  });
});
