import { join } from "node:path";
import { removeTempFolder, tempFolder } from "./temp-folder.js";

export default function makeRegistry(): () => void {
  const folder = tempFolder("marfa-conformance-registry-");
  process.env.MARFA_FOLDER_REGISTRY = join(folder, "folders.json");
  return () => {
    removeTempFolder(folder);
  };
}
