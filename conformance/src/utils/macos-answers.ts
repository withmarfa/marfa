import { renameSync, writeFileSync } from "node:fs";

/** Writes what macOS answers about access, for `MARFA_TEST_MACOS_ACCESS` or the `macos-access` fault: `asking <folder>`, `refused <folder>`, or nothing where it allows every folder. */
export function macOSAnswers(file: string, line = ""): void {
  // One step: a reader that met a file cut short on its way to another answer would take the folder as allowed.
  writeFileSync(`${file}.next`, line === "" ? "" : `${line}\n`);
  renameSync(`${file}.next`, file);
}
