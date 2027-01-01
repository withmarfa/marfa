import { spawnSync } from "node:child_process";
import { existsSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import {
  joinRunList,
  leaveRunList,
  removeTempFolders,
  tempFolder,
  unlockAndRemove,
} from "./temp-folder.js";
import {
  sweepRunFolders,
  sweepSocketRoot,
  sweepStaleImages,
} from "./stale-folders.js";

export default function listRunFolders(): () => void {
  // Before the folders: a folder removed with its image attached leaves the disk behind.
  sweepStaleImages();
  sweepRunFolders();
  sweepSocketRoot();
  joinRunList(() => {
    const made = join(tempFolder("marfa-run-list-"), "folders");
    writeFileSync(made, "");
    return made;
  });
  let left = false;
  return () => {
    if (left) return;
    left = true;
    const last = leaveRunList();
    if (last === undefined) return;
    const listed = readFileSync(last, "utf8").split("\n").filter(Boolean);
    const problems: string[] = [];
    for (const folder of listed.filter((one) => existsSync(one))) {
      problems.push(`left behind: ${folder}`);
      unlockAndRemove(folder);
    }
    if (process.platform === "darwin") {
      const attached = spawnSync("hdiutil", ["info"], { encoding: "utf8" })
        .stdout.split("\n")
        .filter(
          (line) =>
            line.startsWith("image-path") &&
            listed.some((folder) => line.includes(folder)),
        );
      for (const line of attached) problems.push(`still attached: ${line}`);
    }
    try {
      removeTempFolders();
    } catch (error) {
      problems.push(String(error));
    }
    if (problems.length > 0) {
      throw new Error(
        `the run left what it made behind:\n${problems.join("\n")}`,
      );
    }
  };
}
