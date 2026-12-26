import { createHash } from "node:crypto";
import { mkdirSync, readFileSync, writeFileSync } from "node:fs";
import {
  createServer,
  type IncomingHttpHeaders,
  type ServerResponse,
} from "node:http";
import type { AddressInfo } from "node:net";
import { dirname, join } from "node:path";
import { afterAll, beforeAll, describe, expect, it } from "vitest";
import {
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  type FreshServer,
} from "../../utils/fresh-server.js";
import {
  proofsTooNewToCheck,
  recordedProof,
} from "../../utils/release-proof.js";
import { tempFolder } from "../../utils/temp-folder.js";
import { Cli, requireBinary } from "./harness.js";

// A server of its own: a release's plugin installs `common.*` types, which no key isolates.
let server: FreshServer;
let cli: Cli;

beforeAll(async () => {
  server = await bootFreshServer("cli-plugins-release");
  cli = new Cli(requireBinary(), server.apiUrl, server.workingKey);
}, 2 * FRESH_SERVER_TIMEOUT_MS);

afterAll(async () => {
  await server?.stop();
}, 2 * FRESH_SERVER_TIMEOUT_MS);

// The files withmarfa/plugins v0.0.42 published, byte for byte, and the proof GitHub recorded for them.
const TAG = "v0.0.42";
const NAME = "notices";
const BUNDLE = `${NAME}.plugin.json`;
const PROOF = "attestation.sigstore.json";
const released = (name: string): Buffer =>
  readFileSync(join(import.meta.dirname, "fixtures/plugins-v0.0.42", name));
const INDEX = released("plugins.json");
const NOTICES = released(BUNDLE);
const PLUGINS_PROOF = recordedProof("plugins-0.0.42-attestation.sigstore.json");
const MARFA_PROOF = recordedProof("marfa-0.0.121-checksums.txt.sigstore.json");
const MARFA_SUMS = recordedProof("marfa-0.0.121-checksums.txt");
const ALTERED = "may have been altered";
const AS_FILE = `marfa plugins install ./${BUNDLE}`;

interface Plugin {
  name: string;
  version: string;
  types: string[];
  fingerprint: string;
}

function sha256(bytes: string | Buffer): string {
  return createHash("sha256").update(bytes).digest("hex");
}

// One byte changed inside a string, so the file is still JSON a server would read.
function changedByOne(bytes: Buffer): Buffer {
  const changed = Buffer.from(bytes);
  const at = changed.indexOf('"description": "') + '"description": "'.length;
  changed[at] = changed[at] === 0x41 ? 0x42 : 0x41;
  return changed;
}

type Answer = Buffer | number | ((response: ServerResponse) => void);

interface Asked {
  path: string;
  headers: IncomingHttpHeaders;
}

interface Mirror {
  /** The address of the latest release's downloads, as GitHub lays them out. */
  latest: string;
  origin: string;
  asked: Asked[];
  files: Record<string, Answer>;
  tag: string;
  /** Where `latest` redirects to, before the tag's path; the mirror itself without it. */
  redirect?: string;
  onLatest?: () => void;
  close(): void;
}

function genuine(): Record<string, Answer> {
  return { "plugins.json": INDEX, [PROOF]: PLUGINS_PROOF, [BUNDLE]: NOTICES };
}

function at(
  tag: string,
  files: Record<string, Answer>,
): Record<string, Answer> {
  return Object.fromEntries(
    Object.entries(files).map(([name, answer]) => [
      `/releases/download/${tag}/${name}`,
      answer,
    ]),
  );
}

// Answers `latest` as github.com does, with a redirect to the same file under the newest tag.
async function mirror(
  files: Record<string, Answer> = at(TAG, genuine()),
  tag = TAG,
): Promise<Mirror> {
  const served: Mirror = {
    latest: "",
    origin: "",
    asked: [],
    files,
    tag,
    close: () => {
      listening.close();
    },
  };
  const listening = createServer((request, response) => {
    const path = request.url ?? "";
    served.asked.push({ path, headers: request.headers });
    const file = /^\/releases\/latest\/download\/(.+)$/.exec(path)?.[1];
    if (file !== undefined) {
      response
        .writeHead(302, {
          location: `${served.redirect ?? ""}/releases/download/${served.tag}/${file}`,
        })
        .end();
      served.onLatest?.();
      return;
    }
    const answer = served.files[path];
    if (answer === undefined) {
      response.writeHead(404).end();
    } else if (typeof answer === "number") {
      response.writeHead(answer).end();
    } else if (typeof answer === "function") {
      answer(response);
    } else {
      response
        .writeHead(200, { "content-type": "application/octet-stream" })
        .end(answer);
    }
  });
  await new Promise<void>((resolve) =>
    listening.listen(0, "127.0.0.1", resolve),
  );
  const { port } = listening.address() as AddressInfo;
  served.origin = `http://127.0.0.1:${String(port)}`;
  served.latest = `${served.origin}/releases/latest/download`;
  return served;
}

function paths(served: Mirror): string[] {
  return served.asked.map((asked) => asked.path);
}

function from(served: Mirror, address = served.latest): Cli {
  return cli.withEnv({ MARFA_PLUGINS_URL: address });
}

async function notInstalled(): Promise<void> {
  const missing = await cli.refused(["plugins", "get", NAME]);
  expect(missing.envelope.error.code).toBe("not_found");
}

// The witness of a refusal: the same mirror with the genuine release at `tag` installs.
async function installsOnceGenuine(served: Mirror, tag = TAG): Promise<void> {
  served.files = at(tag, genuine());
  served.tag = tag;
  const installed = await from(served).json<Plugin>([
    "plugins",
    "install",
    NAME,
  ]);
  expect(installed.fingerprint).toBe(sha256(NOTICES));
  expect((await cli.run(["plugins", "remove", NAME])).code).toBe(0);
}

describe("plugins from a release", () => {
  it("installs a plugin once GitHub's proof holds, reading every file from the release's tag, and sends no credential", async () => {
    const served = await mirror();
    try {
      const installed = await from(served).json<Plugin>([
        "plugins",
        "install",
        NAME,
      ]);
      expect(installed).toMatchObject({ name: NAME, version: "0.0.42" });
      expect(installed.types).toContain("common.notice");
      expect(installed.fingerprint).toBe(sha256(NOTICES));
      expect(paths(served)).toEqual([
        "/releases/latest/download/plugins.json",
        `/releases/download/${TAG}/plugins.json`,
        `/releases/download/${TAG}/${PROOF}`,
        `/releases/download/${TAG}/${BUNDLE}`,
      ]);
      for (const asked of served.asked) {
        expect(asked.headers.authorization).toBeUndefined();
        expect(asked.headers.cookie).toBeUndefined();
      }
      expect((await cli.run(["plugins", "remove", NAME])).code).toBe(0);

      served.asked.length = 0;
      const tagged = await from(
        served,
        `${served.origin}/releases/download/${TAG}`,
      ).json<Plugin>(["plugins", "install", NAME]);
      expect(tagged.fingerprint).toBe(sha256(NOTICES));
      expect(paths(served)).toEqual([
        `/releases/download/${TAG}/plugins.json`,
        `/releases/download/${TAG}/${PROOF}`,
        `/releases/download/${TAG}/${BUNDLE}`,
      ]);
    } finally {
      served.close();
      await cli.run(["plugins", "remove", NAME]);
    }
  });

  it("reads every file from the tag latest led to, though a newer release is published while it installs", async () => {
    const newer = "v0.0.43";
    const served = await mirror({
      ...at(TAG, genuine()),
      ...at(newer, { ...genuine(), [BUNDLE]: changedByOne(NOTICES) }),
    });
    served.onLatest = () => {
      served.tag = newer;
    };
    try {
      const installed = await from(served).json<Plugin>([
        "plugins",
        "install",
        NAME,
      ]);
      expect(installed.fingerprint).toBe(sha256(NOTICES));
      expect(paths(served)).toEqual([
        "/releases/latest/download/plugins.json",
        `/releases/download/${TAG}/plugins.json`,
        `/releases/download/${TAG}/${PROOF}`,
        `/releases/download/${TAG}/${BUNDLE}`,
      ]);
      // The witness: latest now leads to the newer tag, whose files the proof does not cover.
      const after = await from(served).refused(["plugins", "install", NAME]);
      expect(after.envelope.error.code).toBe("plugins_unproven");
      expect(paths(served).slice(4, 6)).toEqual([
        "/releases/latest/download/plugins.json",
        `/releases/download/${newer}/plugins.json`,
      ]);
    } finally {
      served.close();
      await cli.run(["plugins", "remove", NAME]);
    }
  });

  it("refuses a bundle changed by one byte, exiting 1 with plugins_unproven and installing nothing", async () => {
    const served = await mirror(
      at(TAG, { ...genuine(), [BUNDLE]: changedByOne(NOTICES) }),
    );
    try {
      const refused = await from(served).refused(["plugins", "install", NAME]);
      expect(refused.code).toBe(1);
      expect(refused.envelope.error.code).toBe("plugins_unproven");
      expect(refused.envelope.error.message).toContain(
        `does not name this ${BUNDLE}`,
      );
      expect(refused.envelope.error.message).toContain(ALTERED);
      expect(refused.envelope.error.message).not.toContain(AS_FILE);
      await notInstalled();
      await installsOnceGenuine(served);
    } finally {
      served.close();
    }
  });

  it("refuses a plugins.json changed by one byte before it reads the bundle, installing nothing", async () => {
    const served = await mirror(
      at(TAG, { ...genuine(), "plugins.json": changedByOne(INDEX) }),
    );
    try {
      const refused = await from(served).refused(["plugins", "install", NAME]);
      expect(refused.code).toBe(1);
      expect(refused.envelope.error.code).toBe("plugins_unproven");
      expect(refused.envelope.error.message).toContain(
        "plugins.json: GitHub's proof of release 0.0.42's origin does not hold",
      );
      expect(refused.envelope.error.message).toContain(ALTERED);
      expect(refused.envelope.error.message).not.toContain(AS_FILE);
      expect(paths(served)).not.toContain(
        `/releases/download/${TAG}/${BUNDLE}`,
      );
      await notInstalled();
      await installsOnceGenuine(served);
    } finally {
      served.close();
    }
  });

  it("refuses a proof newer than it reads or naming a key it does not know as one it may be too old to check, saying to update marfa and installing nothing", async () => {
    const served = await mirror();
    try {
      for (const [key, why, outdated] of proofsTooNewToCheck(PLUGINS_PROOF)) {
        served.files = at(TAG, { ...genuine(), [PROOF]: outdated });
        const refused = await from(served).refused([
          "plugins",
          "install",
          NAME,
        ]);
        expect(refused.code, key).toBe(1);
        expect(refused.envelope.error.code, key).toBe("plugins_unproven");
        const said = refused.envelope.error.message;
        expect(said, key).toContain(why);
        expect(said).toContain("cannot tell whether the proof");
        expect(said).toContain("Update this `marfa`, then try again");
        expect(said).not.toContain(ALTERED);
        expect(said).not.toContain(AS_FILE);
      }
      expect(paths(served)).not.toContain(
        `/releases/download/${TAG}/${BUNDLE}`,
      );
      await notInstalled();
      await installsOnceGenuine(served);
    } finally {
      served.close();
    }
  });

  it("refuses a proof file larger than 128 KiB, installing nothing", async () => {
    const served = await mirror();
    // Padded with the whitespace JSON allows after a value.
    const padded = (size: number): Buffer =>
      Buffer.concat([
        PLUGINS_PROOF,
        Buffer.alloc(size - PLUGINS_PROOF.length, " "),
      ]);
    try {
      served.files = at(TAG, { ...genuine(), [PROOF]: padded(131_073) });
      const refused = await from(served).refused(["plugins", "install", NAME]);
      expect(refused.code).toBe(1);
      expect(refused.envelope.error.code).toBe("plugins_unproven");
      expect(refused.envelope.error.message).toContain(
        "the file is larger than a proof is",
      );
      expect(paths(served)).not.toContain(
        `/releases/download/${TAG}/${BUNDLE}`,
      );
      await notInstalled();

      // The witness: the same proof one byte smaller installs.
      served.files = at(TAG, { ...genuine(), [PROOF]: padded(131_072) });
      await from(served).json<Plugin>(["plugins", "install", NAME]);
      expect((await cli.run(["plugins", "remove", NAME])).code).toBe(0);
    } finally {
      served.close();
    }
  });

  it("refuses a proof made for another tag or by another repository's release workflow", async () => {
    const served = await mirror(at("v0.0.43", genuine()), "v0.0.43");
    try {
      const retagged = await from(served).refused(["plugins", "install", NAME]);
      expect(retagged.code).toBe(1);
      expect(retagged.envelope.error.code).toBe("plugins_unproven");
      expect(retagged.envelope.error.message).toContain("release 0.0.43");
      expect(retagged.envelope.error.message).toContain(ALTERED);
      expect(retagged.envelope.error.message).not.toContain(AS_FILE);

      served.files = at("v0.0.121", { ...genuine(), [PROOF]: MARFA_PROOF });
      served.tag = "v0.0.121";
      const foreign = await from(served).refused(["plugins", "install", NAME]);
      expect(foreign.code).toBe(1);
      expect(foreign.envelope.error.code).toBe("plugins_unproven");
      expect(foreign.envelope.error.message).toContain("release 0.0.121");
      expect(foreign.envelope.error.message).toContain(ALTERED);
      expect(foreign.envelope.error.message).not.toContain(AS_FILE);

      expect(paths(served).filter((path) => path.endsWith(BUNDLE))).toEqual([]);
      await notInstalled();
      await installsOnceGenuine(served);
    } finally {
      served.close();
    }
  });

  it("refuses a proof that holds for another repository's release, naming the bundle's file as the way to install it", async () => {
    // A fork's release in miniature: GitHub's proof holds for these bytes, and withmarfa/marfa's workflow made them.
    const tag = "v0.0.121";
    const served = await mirror(
      at(tag, {
        ...genuine(),
        "plugins.json": MARFA_SUMS,
        [PROOF]: MARFA_PROOF,
      }),
      tag,
    );
    try {
      const refused = await from(served).refused(["plugins", "install", NAME]);
      expect(refused.code).toBe(1);
      expect(refused.envelope.error.code).toBe("plugins_unproven");
      const said = refused.envelope.error.message;
      expect(said).toContain("GitHub's proof holds");
      expect(said).toContain(
        "https://github.com/withmarfa/marfa made plugins.json",
      );
      expect(said).toContain("only from withmarfa/plugins releases");
      expect(said).toContain(
        `${served.origin}/releases/download/${tag}/${BUNDLE}`,
      );
      expect(said).toContain(AS_FILE);
      expect(said).not.toContain(ALTERED);
      expect(paths(served)).not.toContain(
        `/releases/download/${tag}/${BUNDLE}`,
      );
      await notInstalled();
      await installsOnceGenuine(served);
    } finally {
      served.close();
    }
  });

  it("refuses a proof another repository made for a release on the plugins repository's address as one that may have been altered, naming no other way to install it", async () => {
    // GitHub's proof holds for these bytes, and withmarfa/marfa's workflow made them; the hook makes the mirror's /withmarfa/plugins stand for the plugins repository on github.com.
    const tag = "v0.0.121";
    const home = "/withmarfa/plugins";
    const files = at(tag, {
      ...genuine(),
      "plugins.json": MARFA_SUMS,
      [PROOF]: MARFA_PROOF,
    });
    const served = await mirror(
      Object.fromEntries(
        Object.entries(files).map(([path, answer]) => [
          `${home}${path}`,
          answer,
        ]),
      ),
      tag,
    );
    served.redirect = `${served.origin}${home}`;
    const plugins = {
      MARFA_TEST_PLUGINS_REPOSITORY: `${served.origin}${home}`,
    };
    try {
      for (const address of [
        served.latest,
        `${served.origin}${home}/releases/download/${tag}`,
      ]) {
        const refused = await cli
          .withEnv({ ...plugins, MARFA_PLUGINS_URL: address })
          .refused(["plugins", "install", NAME]);
        expect(refused.code, address).toBe(1);
        expect(refused.envelope.error.code).toBe("plugins_unproven");
        const said = refused.envelope.error.message;
        expect(said, address).toContain("release 0.0.121");
        expect(said, address).toContain(ALTERED);
        expect(said, address).not.toContain(AS_FILE);
      }
      // The witness: the same release where the plugins repository is not says how to install its bundle as a file.
      const elsewhere = await from(served).refused([
        "plugins",
        "install",
        NAME,
      ]);
      expect(elsewhere.envelope.error.code).toBe("plugins_unproven");
      expect(elsewhere.envelope.error.message).toContain(AS_FILE);
      expect(elsewhere.envelope.error.message).not.toContain(ALTERED);

      expect(paths(served).filter((path) => path.endsWith(BUNDLE))).toEqual([]);
      await notInstalled();
      served.redirect = undefined;
      await installsOnceGenuine(served);
    } finally {
      served.close();
    }
  });

  it("refuses a release from v0.0.13 to v0.0.41 that publishes no proof, saying its bundle is not checked and how to install it as a file", async () => {
    const files: Record<string, Answer> = genuine();
    delete files[PROOF];
    const served = await mirror();
    try {
      for (const tag of ["v0.0.13", "v0.0.41"]) {
        served.files = at(tag, files);
        served.tag = tag;
        const refused = await from(served).refused([
          "plugins",
          "install",
          NAME,
        ]);
        expect(refused.code).toBe(1);
        expect(refused.envelope.error.code).toBe("plugins_unproven");
        const said = refused.envelope.error.message;
        expect(said).toContain(PROOF);
        expect(said).toContain("predate proofs");
        expect(said).toContain("unchecked");
        expect(said).toContain(
          `${served.origin}/releases/download/${tag}/${BUNDLE}`,
        );
        expect(said).toContain(AS_FILE);
        expect(said).not.toContain(ALTERED);
        expect(paths(served)).not.toContain(
          `/releases/download/${tag}/${BUNDLE}`,
        );
      }
      await notInstalled();
      await installsOnceGenuine(served);
    } finally {
      served.close();
    }
  });

  it("refuses a release with no proof whose tag is not one of v0.0.13 to v0.0.41 as one that may have been altered, naming no other way to install it", async () => {
    const files: Record<string, Answer> = genuine();
    delete files[PROOF];
    const served = await mirror();
    try {
      for (const tag of [TAG, "v0.0.041", "v0.0.5", "v0.0.12"]) {
        served.files = at(tag, files);
        served.tag = tag;
        const refused = await from(served).refused([
          "plugins",
          "install",
          NAME,
        ]);
        expect(refused.code, tag).toBe(1);
        expect(refused.envelope.error.code).toBe("plugins_unproven");
        const said = refused.envelope.error.message;
        expect(said, tag).toContain(PROOF);
        expect(said, tag).toContain(ALTERED);
        expect(said, tag).not.toContain(AS_FILE);
        expect(paths(served)).not.toContain(
          `/releases/download/${tag}/${BUNDLE}`,
        );
      }
      await notInstalled();
      await installsOnceGenuine(served);
    } finally {
      served.close();
    }
  });

  it("reports a proof it could not download as the release unreachable, not as a proof that does not hold", async () => {
    const cut = (response: ServerResponse) => {
      response.writeHead(200, {
        "content-length": String(PLUGINS_PROOF.length),
      });
      response.write(PLUGINS_PROOF.subarray(0, 100));
      response.destroy();
    };
    const served = await mirror(at(TAG, { ...genuine(), [PROOF]: 503 }));
    try {
      for (const answer of [503, cut]) {
        served.files = at(TAG, { ...genuine(), [PROOF]: answer });
        const refused = await from(served).refused([
          "plugins",
          "install",
          NAME,
        ]);
        expect(refused.code).toBe(3);
        expect(refused.envelope.error.code).toBe("plugins_unreachable");
        expect(refused.envelope.error.message).toContain(PROOF);
        expect(refused.envelope.error.message).not.toContain("does not hold");
      }
      expect(paths(served)).not.toContain(
        `/releases/download/${TAG}/${BUNDLE}`,
      );
      await notInstalled();
      await installsOnceGenuine(served);
    } finally {
      served.close();
    }
  });

  it("refuses a release address that names no tag, exiting 1 with plugins_unproven and installing nothing", async () => {
    const served = await mirror({
      ...at(TAG, genuine()),
      "/files/plugins.json": INDEX,
      [`/files/${PROOF}`]: PLUGINS_PROOF,
      [`/files/${BUNDLE}`]: NOTICES,
    });
    try {
      const refused = await from(served, `${served.origin}/files`).refused([
        "plugins",
        "install",
        NAME,
      ]);
      expect(refused.code).toBe(1);
      expect(refused.envelope.error.code).toBe("plugins_unproven");
      expect(refused.envelope.error.message).toContain("tag");
      expect(paths(served)).toEqual(["/files/plugins.json"]);
      await notInstalled();
      await installsOnceGenuine(served);
    } finally {
      served.close();
    }
  });

  it("installs a name from the release though a folder of that name is beside it, and installs the folder as ./name", async () => {
    // A folder named after a plugin the release lists, holding a plugin of its own.
    const local = "beside";
    const id = "beside.thing";
    const folder = join(tempFolder("marfa-plugin-source-"), NAME);
    mkdirSync(join(folder, "types"), { recursive: true });
    writeFileSync(
      join(folder, "plugin.json"),
      JSON.stringify({
        name: local,
        title: "Terminal plugin",
        description: "A plugin the terminal installs.",
        mark: "lucide:terminal",
        maker: "Marfa",
        marfa: "0.0.1",
      }),
    );
    writeFileSync(
      join(folder, "types", `${id}.json`),
      JSON.stringify({
        id,
        description: "A thing the terminal installs.",
        fields: { title: { type: "string" } },
      }),
    );
    const here = dirname(folder);
    const served = await mirror();
    const release = from(served);
    try {
      const named = await release.run(["--json", "plugins", "install", NAME], {
        cwd: here,
      });
      expect(named.code, named.stderr).toBe(0);
      expect((JSON.parse(named.stdout) as Plugin).fingerprint).toBe(
        sha256(NOTICES),
      );
      expect(named.stderr).toContain(
        `Installing ${NAME} from the release; give the folder here as ./${NAME} to install it.`,
      );

      const asked = served.asked.length;
      const versioned = await release.run(
        ["plugins", "install", NAME, "--version", "3.1.0"],
        { cwd: here },
      );
      expect(versioned.code, versioned.stdout).toBe(2);
      expect(versioned.stderr).toContain(`./${NAME}`);
      expect(served.asked).toHaveLength(asked);

      const fromFolder = await release.run(
        ["--json", "plugins", "install", `./${NAME}`, "--version", "3.1.0"],
        { cwd: here },
      );
      expect(fromFolder.code, fromFolder.stderr).toBe(0);
      expect(JSON.parse(fromFolder.stdout) as Plugin).toMatchObject({
        name: local,
        version: "3.1.0",
        types: [id],
      });
      expect(served.asked).toHaveLength(asked);
      expect((await cli.run(["plugins", "remove", local])).code).toBe(0);

      expect((await cli.run(["plugins", "remove", NAME])).code).toBe(0);
      const beside = tempFolder("marfa-plugin-file-");
      writeFileSync(join(beside, NAME), "not a bundle");
      const overFile = await release.run(["plugins", "install", NAME], {
        cwd: beside,
      });
      expect(overFile.code, overFile.stderr).toBe(0);
      expect(overFile.stderr).toContain(
        `Installing ${NAME} from the release; give the file here as ./${NAME} to install it.`,
      );

      expect((await cli.run(["plugins", "remove", NAME])).code).toBe(0);
      const alone = await release.run(["plugins", "install", NAME], {
        cwd: tempFolder("marfa-plugin-empty-"),
      });
      expect(alone.code, alone.stderr).toBe(0);
      expect(alone.stderr).not.toContain(`./${NAME}`);
    } finally {
      served.close();
      await cli.run(["plugins", "remove", NAME]);
    }
  });

  it("says how to name a local folder when the release lists no plugin of that name", async () => {
    const name = "unlisted";
    const here = tempFolder("marfa-plugin-source-");
    mkdirSync(join(here, name));
    const served = await mirror();
    try {
      const refused = await from(served).run(["plugins", "install", name], {
        cwd: here,
      });
      expect(refused.code, refused.stdout).toBe(3);
      expect(refused.stderr).toContain(`lists no plugin named ${name}`);
      expect(refused.stderr).toContain(`./${name}`);

      const absent = await from(served).run(["plugins", "install", name], {
        cwd: tempFolder("marfa-plugin-empty-"),
      });
      expect(absent.code, absent.stdout).toBe(3);
      expect(absent.stderr).not.toContain(`./${name}`);
    } finally {
      served.close();
    }
  });

  it("refuses a plugins address carrying a user name or password before it fetches, printing and sending neither", async () => {
    const served = await mirror();
    const secret = "hunter2-plugins-secret";
    try {
      const carrying = served.latest.replace(
        "http://",
        `http://reader:${secret}@`,
      );
      const refused = await from(served, carrying).run([
        "--json",
        "plugins",
        "install",
        NAME,
      ]);
      expect(refused.code).not.toBe(0);
      expect(refused.stderr).toContain("user name or password");
      expect(refused.stderr + refused.stdout).not.toContain(secret);
      expect(served.asked).toEqual([]);
      const malformed = await from(
        served,
        `http://reader:${secret}@[not-a-host`,
      ).run(["--json", "plugins", "install", NAME]);
      expect(malformed.code).not.toBe(0);
      expect(malformed.stderr).toContain("MARFA_PLUGINS_URL");
      expect(malformed.stderr + malformed.stdout).not.toContain(secret);
      expect(served.asked).toEqual([]);

      const redirecting = await mirror();
      redirecting.redirect = redirecting.origin.replace(
        "http://",
        `http://reader:${secret}@`,
      );
      const relocated = await from(redirecting).run([
        "--json",
        "plugins",
        "install",
        NAME,
      ]);
      redirecting.close();
      expect(relocated.code).not.toBe(0);
      expect(relocated.stderr).toContain("user name or password");
      expect(relocated.stderr + relocated.stdout).not.toContain(secret);
      expect(paths(redirecting)).toEqual([
        "/releases/latest/download/plugins.json",
      ]);

      // The witness: the same release without the user info installs.
      await installsOnceGenuine(served);
      expect(served.asked).toHaveLength(4);
    } finally {
      served.close();
    }
  });

  it("refuses a plugins address that is not text before it fetches, naming the variable and printing no value", async () => {
    const served = await mirror();
    try {
      const refused = await cli.run(["--json", "plugins", "install", NAME], {
        undecodable: { name: "MARFA_PLUGINS_URL", text: served.latest },
      });
      expect(refused.code).toBe(1);
      expect(refused.stderr).toContain("MARFA_PLUGINS_URL");
      expect(refused.stderr + refused.stdout).not.toContain(served.latest);
      expect(served.asked).toEqual([]);
      // The witness: the same address as text installs, so a request was producible.
      await installsOnceGenuine(served);
      expect(served.asked).toHaveLength(4);
    } finally {
      served.close();
    }
  });
});
