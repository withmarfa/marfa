import { execFileSync } from "node:child_process";
import { randomUUID } from "node:crypto";
import { join } from "node:path";
import { removeTempFolder, tempFolder } from "./temp-folder.js";

/**
 * Named anything but `login`, because macOS adds a keychain file of that name to the person's search list when it is made.
 * `MARFA_AUTOSTART_ROOT` names a folder that is never made, so `login` or `keys keep` finds no folder-watch agent.
 */
export default function makeKeychain(): () => void {
  // A switch set in the person's shell would turn the run's own keychain off under every test that names it.
  delete process.env.MARFA_NO_KEYCHAIN;
  const folder = tempFolder("marfa-conformance-keychain-");
  const remove = () => {
    removeTempFolder(folder);
  };
  process.env[AUTOSTART] = join(folder, "no-autostart");
  if (process.platform !== "darwin") {
    process.env[PATH] = join(folder, "none");
    return remove;
  }
  const path = join(folder, "run.keychain-db");
  const password = randomUUID();
  execFileSync("security", ["create-keychain", "-p", password, path]);
  process.env[PATH] = path;
  process.env[PASSWORD] = password;
  return remove;
}

const PATH = "MARFA_CONFORMANCE_KEYCHAIN";
const PASSWORD = "MARFA_CONFORMANCE_KEYCHAIN_PASSWORD";
const AUTOSTART = "MARFA_CONFORMANCE_AUTOSTART_ROOT";

const ownPasswords = new Map<string, string>();

let unlockedAt = 0;

/** A key in the environment is used before any kept sign-in and cannot be renewed, so the shell's server, key and profile are set to `undefined`, which a spawn leaves out. */
export function keychainEnv(): NodeJS.ProcessEnv {
  const kept = keychainFiles();
  return {
    MARFA_API_KEY: undefined,
    MARFA_API_URL: undefined,
    MARFA_PROFILE: undefined,
    ...kept,
  };
}

/** Removes a sign-in a fixture put in the run's keychain and the entries the binary wrote beside it, `current` included: left behind, `current` names this server for every later file that names none. */
export function forgetKeptSignIn(origin: string): void {
  const keychain = process.env[PATH];
  if (keychain === undefined) return;
  for (const account of [origin, `client:${origin}`, "current"]) {
    try {
      execFileSync(
        "security",
        ["delete-generic-password", "-s", "marfa", "-a", account, keychain],
        { stdio: "ignore" },
      );
    } catch {
      // A renewal the server refused has already let the token go.
    }
  }
}

/** Adds what the binary would keep for `account` to the run's keychain or one from `ownKeychain`. It is unlocked every time, since a `securityd` that restarted has locked it and would ask a person for its password. */
export function keepInKeychain(
  path: string,
  account: string,
  kept: Record<string, unknown>,
): void {
  const password =
    ownPasswords.get(path) ??
    (path === process.env[PATH] ? process.env[PASSWORD] : undefined);
  if (password === undefined) {
    throw new Error(`${path} is not a keychain this run made`);
  }
  execFileSync("security", ["unlock-keychain", "-p", password, path]);
  execFileSync("security", [
    "add-generic-password",
    "-A",
    "-s",
    "marfa",
    "-a",
    account,
    "-w",
    JSON.stringify(kept),
    path,
  ]);
}

export function emptyKeychain(): string {
  return ownKeychain("marfa-conformance-empty-keychain-").path;
}

export function ownKeychain(prefix = "marfa-conformance-own-keychain-"): {
  path: string;
  remove: () => void;
  lock: () => void;
} {
  const folder = tempFolder(prefix);
  if (process.platform !== "darwin") {
    return {
      path: join(folder, "none"),
      remove: () => {
        removeTempFolder(folder);
      },
      lock: () => {},
    };
  }
  const path = join(folder, "credentials.keychain-db");
  const password = randomUUID();
  execFileSync("security", ["create-keychain", "-p", password, path]);
  ownPasswords.set(path, password);
  execFileSync("security", ["unlock-keychain", "-p", password, path]);
  // Automatic locking would require a dialog the binary must refuse.
  execFileSync("security", ["set-keychain-settings", path]);
  return {
    path,
    remove: () => {
      try {
        execFileSync("security", ["delete-keychain", path]);
      } finally {
        removeTempFolder(folder);
      }
    },
    lock: () => {
      execFileSync("security", ["lock-keychain", path]);
    },
  };
}

function keychainFiles(): {
  MARFA_KEYCHAIN: string;
  MARFA_AUTOSTART_ROOT: string;
} {
  const path = process.env[PATH];
  if (path === undefined) {
    throw new Error(
      `${PATH} is unset: the project running this has no global setup making the run's keychain`,
    );
  }
  const MARFA_AUTOSTART_ROOT = process.env[AUTOSTART];
  if (MARFA_AUTOSTART_ROOT === undefined) {
    throw new Error(
      `${AUTOSTART} is unset: the project running this has no global setup making the run's keychain`,
    );
  }
  if (process.platform !== "darwin") {
    return { MARFA_KEYCHAIN: path, MARFA_AUTOSTART_ROOT };
  }
  const password = process.env[PASSWORD];
  if (password === undefined) {
    throw new Error(
      `${PASSWORD} is unset: the project running this has no global setup making the run's keychain`,
    );
  }
  // Unlocked again after a minute, so it never locks itself under a run: a locked keychain the binary may not ask about would fail the run.
  if (Date.now() - unlockedAt > 60_000) {
    execFileSync("security", ["unlock-keychain", "-p", password, path]);
    unlockedAt = Date.now();
  }
  return { MARFA_KEYCHAIN: path, MARFA_AUTOSTART_ROOT };
}
