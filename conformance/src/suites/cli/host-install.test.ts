import {
  chmodSync,
  existsSync,
  mkdirSync,
  readFileSync,
  renameSync,
  rmSync,
  symlinkSync,
  writeFileSync,
} from "node:fs";
import { createServer, type Server } from "node:http";
import type { AddressInfo } from "node:net";
import { hostname } from "node:os";
import { join } from "node:path";
import { setTimeout as sleep } from "node:timers/promises";
import {
  afterAll,
  afterEach,
  beforeAll,
  beforeEach,
  describe,
  expect,
  it,
} from "vitest";
import { MarfaClient } from "../../client/api.js";
import { signInOwnerWithPassword } from "../../client/owner-session.js";
import { asDrawn } from "../../utils/approval-form.js";
import { checkDeviceCode } from "../../utils/device-check.js";
import {
  approvedApp,
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
  type FreshServer,
} from "../../utils/fresh-server.js";
import { keepInKeychain, ownKeychain } from "../../utils/keychain.js";
import { ON_MACOS } from "../../utils/platform.js";
import {
  proofsTooNewToCheck,
  recordedProof,
} from "../../utils/release-proof.js";
import { TEST_OWNER } from "../../utils/target.js";
import { tempFolder } from "../../utils/temp-folder.js";
import { pollUntil } from "../../utils/wait.js";
import { Cli, once, releaseHeld, requireBinary } from "./harness.js";

// A server of its own: hosts are the instance's, and one test moves its clock.
let server: FreshServer;
let owner: MarfaClient;
let mirror: Mirror;
let key: string;

const TAG = "v0.0.70";
const PROOF = "attestation.sigstore.json";
const SCRIPT = "install-host.sh";
const SUMS = "checksums.txt";
const released = (name: string): Buffer =>
  readFileSync(join(import.meta.dirname, "fixtures/plugins-v0.0.70", name));
const GENUINE = {
  [SUMS]: released(SUMS),
  [SCRIPT]: released(SCRIPT),
  [PROOF]: recordedProof("plugins-0.0.70-attestation.sigstore.json"),
};

/** A file's bytes, a status, or "cut" for a connection dropped part way through the body. */
type Answer = Buffer | number | "cut";

interface Mirror {
  files: Record<string, Answer>;
  url: string;
  listening: Server;
}

async function startMirror(): Promise<Mirror> {
  const served: Mirror = {
    files: {},
    url: "",
    listening: createServer((request, response) => {
      const name = (request.url ?? "").split("/").at(-1)!;
      if ((request.url ?? "").startsWith("/latest/")) {
        response
          .writeHead(302, { location: `/releases/download/${TAG}/${name}` })
          .end();
        return;
      }
      const answer = served.files[name] ?? 404;
      if (typeof answer === "number") response.writeHead(answer).end();
      else if (answer === "cut") {
        response.writeHead(200, { "content-length": "5000" });
        response.write("#", () => response.destroy());
      } else response.writeHead(200).end(answer);
    }),
  };
  await new Promise<void>((resolve) =>
    served.listening.listen(0, "127.0.0.1", resolve),
  );
  const { port } = served.listening.address() as AddressInfo;
  served.url = `http://127.0.0.1:${String(port)}/latest`;
  return served;
}

// The program an install leaves behind. It answers as `marfa-connector-host` does, from the files its install wrote.
const PROGRAM = `#!/bin/sh
root="$HOME/host"
case "$1" in
  status) if [ -f "$root/status.json" ]; then cat "$root/status.json"; else echo '{"linked":false,"id":null,"name":null,"origin":null,"running":false}'; fi ;;
  uninstall) [ ! -f "$root/keeps" ] || { echo "Stop the running host first." >&2; exit 1; }; rm -rf "$root" "$0" ;;
  *) exit 2 ;;
esac
`;

// Redeems the link it is given, and asks as the host does unless "silent" is there. It refuses a linked folder as the release's script does.
const INSTALL = `#!/bin/sh
set -eu
link=$1; shift
mkdir -p "$HOME/host" "$HOME/.local/bin"
case " $* " in *" --replace "*) ;; *) [ ! -f "$HOME/host/host.key" ] || { echo "marfa-connector-host: This host is already linked. To replace it, run: curl | sh -s -- '<link>' --replace" >&2; exit 73; } ;; esac
printf '%s\\n' "$MARFA_CONNECTOR_HOST_VERSION" "$MARFA_CONNECTOR_HOST_CHECKSUMS_SHA256" "$*" > "$HOME/host/given"
printf '%s' "$link" > "$HOME/link"
case " $* " in *" --no-service "*) echo '{"service":"none"}' > "$HOME/host/service.json" ;; esac
[ ! -f "$HOME/hold" ] || { : > "$HOME/holding"; while [ -f "$HOME/hold" ]; do sleep 0.1; done; }
[ ! -f "$HOME/sever" ] || { mv "$SOCKET" "$SOCKET.gone"; exit 1; }
[ ! -f "$HOME/refuse" ] || { echo "marfa-connector-host: No room for $link, or \${link#*#}." >&2; exit 1; }
answer=$(curl -fsS -H 'content-type: application/json' -d "{\\"code\\":\\"\${link#*#}\\"}" "$API/connector-hosts/redeem")
id=$(printf '%s' "$answer" | sed 's/.*"host":{[^}]*"id":"\\([^"]*\\)".*/\\1/')
key=$(printf '%s' "$answer" | sed 's/.*"key":"\\([^"]*\\)".*/\\1/')
running=true; [ ! -f "$HOME/silent" ] || running=false
printf '{"linked":true,"id":"%s","name":"Kept","origin":"%s","running":%s,"files":"%s","service":{"file":"%s","label":"so.marfa.connector-host"}}' "$id" "\${link%%/connect*}" "$running" "$HOME/host" "$HOME/a service file" > "$HOME/host/status.json"
printf '%s\\n' "$key" > "$HOME/host/host.key"
cp "$HOME/program" "$HOME/.local/bin/marfa-connector-host"
echo "placed the program"
[ -f "$HOME/silent" ] || curl -fsS -H "authorization: Bearer $key" "$API/connector-hosts/self" >/dev/null
[ ! -f "$HOME/away" ] || mv "$SOCKET" "$SOCKET.gone"
`;

/** One computer: a home of its own, a service manager that answers, and an opener that notes what it is handed. */
class Computer {
  readonly home = tempFolder("marfa-host-install-");
  readonly opened = join(this.home, "opened");
  private readonly tools = join(this.home, "tools");

  constructor() {
    mkdirSync(this.tools);
    for (const manager of ["launchctl", "systemctl"]) this.tool(manager, "");
    for (const opener of ["open", "xdg-open"])
      this.tool(opener, `printf '%s' "$1" > '${this.opened}'`);
    this.write("program", PROGRAM, 0o755);
    this.write("install.sh", INSTALL);
  }

  tool(name: string, script: string): void {
    const file = join(this.tools, name);
    writeFileSync(file, `#!/bin/sh\n${script}\n`);
    chmodSync(file, 0o755);
  }

  write(name: string, text = "", mode = 0o644): void {
    writeFileSync(join(this.home, name), text, { mode });
  }

  has(name: string): boolean {
    return existsSync(join(this.home, name));
  }

  read(name: string): string {
    return readFileSync(join(this.home, name), "utf8");
  }

  get installed(): boolean {
    return this.has(".local/bin/marfa-connector-host");
  }

  env(): NodeJS.ProcessEnv {
    return {
      HOME: this.home,
      XDG_CONFIG_HOME: undefined,
      PATH: `${this.tools}:/usr/bin:/bin:/usr/sbin:/sbin`,
      DISPLAY: ":0",
      API: server.apiUrl,
      SOCKET: server.controlSocket,
      MARFA_PLUGINS_URL: mirror.url,
      MARFA_TEST_HOST_SCRIPT: join(this.home, "install.sh"),
      MARFA_TEST_HOST_REPORT_MS: "4000",
    };
  }

  onSocket(): Cli {
    return new Cli(requireBinary(), server.apiUrl, undefined)
      .viaSocket(server.controlSocket)
      .withEnv(this.env());
  }

  withKey(): Cli {
    return new Cli(requireBinary(), server.apiUrl, key).withEnv(this.env());
  }
}

interface Answered {
  outcome: string;
  host: { id: string; name: string; last_seen_at: string | null };
  release: string | null;
  running: boolean;
  replaced: { id: string } | null;
}

async function hosts(): Promise<{ id: string; name: string }[]> {
  return (await owner.listConnectorHosts()).data.data as {
    id: string;
    name: string;
  }[];
}

const INSTALLING = ["hosts", "install", "Studio"];

/** Links the host to another computer, as an owner does to move it. */
async function moveAway(id: string): Promise<void> {
  const fresh = await owner.linkConnectorHost(id);
  const redeemed = await owner.redeemConnectorLink({
    code: fresh.data.code,
  });
  expect(redeemed.status, JSON.stringify(redeemed.error)).toBe(201);
}

beforeAll(async () => {
  server = await bootFreshServer("cli-host-install");
  owner = new MarfaClient({
    baseUrl: server.apiUrl,
    controlSocket: server.controlSocket,
  });
  const made = await owner.createKey({
    label: "cli host install",
    source: "cli-host-install-hosts",
    permissions: ["connectors.manage"],
  });
  expect(made.status, JSON.stringify(made.error)).toBe(201);
  key = made.data.key!;
  mirror = await startMirror();
}, FRESH_SERVER_TIMEOUT_MS);

afterAll(async () => {
  mirror?.listening.close();
  await server?.stop();
}, FRESH_SERVER_TIMEOUT_MS);

beforeEach(() => {
  mirror.files = { ...GENUINE };
});

afterEach(async () => {
  releaseHeld();
  for (const host of await hosts()) await owner.removeConnectorHost(host.id);
});

describe("marfa hosts install", () => {
  it("makes the host, runs the release's installer with its link and waits until Marfa hears from it, printing no link", async () => {
    const here = new Computer();
    const ran = await here.onSocket().run(["--json", ...INSTALLING]);
    expect(ran.code, ran.stderr).toBe(0);
    const answer = JSON.parse(ran.stdout) as Answered;
    expect(answer).toMatchObject({
      outcome: "installed",
      host: { name: "Studio" },
      release: "0.0.70",
      running: true,
      replaced: null,
    });
    expect(answer.host.last_seen_at).not.toBeNull();
    expect(await hosts()).toMatchObject([{ id: answer.host.id }]);
    const [version, sums, args] = here.read("host/given").split("\n");
    expect(version).toBe("0.0.70");
    expect(sums).toMatch(/^[0-9a-f]{64}$/);
    expect(args).toBe("");
    const link = here.read("link");
    expect(link).toContain("/connect#");
    for (const said of [ran.stdout, ran.stderr]) {
      expect(said).not.toContain(link.split("#")[1]);
    }
  });

  it("names the host after this computer when it is given no name", async () => {
    const here = new Computer();
    const ran = await here.onSocket().run(["hosts", "install"]);
    expect(ran.code, ran.stderr).toBe(0);
    expect((await hosts())[0]!.name).toBe(hostname().split(".")[0]);
  });

  it("names the host this computer already has and changes nothing, with a key too", async () => {
    const here = new Computer();
    const first = await here.onSocket().json<Answered>(INSTALLING);
    mirror.files = {};
    const again = await here.withKey().json<Answered>(["hosts", "install"]);
    expect(again).toMatchObject({
      outcome: "unchanged",
      host: { id: first.host.id, name: "Studio" },
    });
    expect(await hosts()).toHaveLength(1);
  });

  it("refuses a computer linked to another Marfa or to a host its Marfa forgot until --replace is given", async () => {
    const here = new Computer();
    const first = await here.onSocket().json<Answered>(INSTALLING);
    await owner.removeConnectorHost(first.host.id);
    const forgotten = await here.onSocket().refused(INSTALLING);
    expect(forgotten.code).toBe(1);
    expect(forgotten.envelope.error.code).toBe("connector_host");
    expect(forgotten.envelope.error.message).toContain("no longer has");
    expect(forgotten.envelope.error.message).toContain("--replace");

    const held = here.read("host/status.json");
    const elsewhere = held.replace(
      /"origin":"[^"]*"/,
      '"origin":"https://marfa.example"',
    );
    here.write("host/status.json", elsewhere);
    const other = await here.onSocket().refused(INSTALLING);
    expect(other.code).toBe(1);
    expect(other.envelope.error.message).toContain("https://marfa.example");
    expect(other.envelope.error.message).toContain("another Marfa");
    expect(here.read("host/status.json")).toBe(elsewhere);
    expect(await hosts()).toHaveLength(0);

    const replaced = await here
      .onSocket()
      .json<Answered>([...INSTALLING, "--replace"]);
    expect(replaced.outcome).toBe("installed");
    expect(here.read("host/given").split("\n")[2]).toBe("--replace");
  });

  it("says that another computer has the host once it moved, and names the host --replace replaces only while this computer has it", async () => {
    const here = new Computer();
    const first = await here.onSocket().json<Answered>(INSTALLING);
    await moveAway(first.host.id);
    const held = here.read("host/status.json");
    const refused = await here.onSocket().refused(INSTALLING);
    expect(refused.code).toBe(1);
    expect(refused.envelope.error.code).toBe("connector_host");
    expect(refused.envelope.error.message).toContain("another computer");
    expect(refused.envelope.error.message).toContain("--replace");
    expect(here.read("host/status.json")).toBe(held);
    expect(await hosts()).toHaveLength(1);

    const second = await here
      .onSocket()
      .json<Answered>([...INSTALLING, "--replace"]);
    expect(second.replaced).toBeNull();
    const third = await here
      .onSocket()
      .json<Answered>([...INSTALLING, "--replace"]);
    expect(third.replaced).toMatchObject({ id: second.host.id });
    expect(await hosts()).toHaveLength(3);
  });

  it("says that it cannot tell whether the link here works, and changes nothing", async () => {
    const here = new Computer();
    await here.onSocket().json(INSTALLING);
    const held = here.read("host/status.json");
    const unreached = held.replace(
      /"origin":"[^"]*"/,
      '"origin":"http://127.0.0.1:9"',
    );
    const key = here.read("host/host.key");
    for (const [status, kept] of [
      [unreached, key],
      [held, ""],
    ] as const) {
      here.write("host/status.json", status);
      here.write("host/host.key", kept);
      for (const args of [
        INSTALLING,
        ["hosts", "remove", "Studio", "--uninstall"],
      ]) {
        const refused = await here.onSocket().refused(args);
        expect(refused.code).not.toBe(0);
        expect(refused.envelope.error.message).toContain("isn't known");
        expect(refused.envelope.error.message).not.toContain(key.trim());
      }
      expect(await hosts()).toHaveLength(1);
      expect(here.installed).toBe(true);
    }
  });

  it("says that the program here isn't running, with its log and how to start it, and leaves one under the person's own supervisor to them", async () => {
    const here = new Computer();
    here.write("silent");
    await here.onSocket().refused(INSTALLING);
    const [kept] = await hosts();
    const refused = await here.onSocket().refused(INSTALLING);
    expect(refused.code).toBe(1);
    expect(refused.envelope).toMatchObject({ running: false });
    expect(refused.envelope.error.code).toBe("connector_host");
    const { message } = refused.envelope.error;
    expect(message).toContain(kept!.id);
    expect(message).toContain("its program isn't running");
    expect(message).toContain("marfa-connector-host logs");
    expect(message).toContain(
      process.platform === "darwin"
        ? `launchctl bootstrap gui/$(id -u) '${here.home}/a service file'`
        : "systemctl --user start so.marfa.connector-host",
    );
    expect(await hosts()).toMatchObject([{ id: kept!.id }]);
    const said = await here.onSocket().run(INSTALLING);
    expect(said.stderr).toContain(
      "\nTo see its log, run: marfa-connector-host logs\nTo start it, run: ",
    );

    // With no service file to start, the program's own command is what is left.
    const held = here.read("host/status.json");
    here.write(
      "host/status.json",
      held.replace(/"service":\{[^}]*\}/, '"service":null'),
    );
    const bare = await here.onSocket().refused(INSTALLING);
    expect(bare.envelope.error.message).toContain(
      "To start it, run: marfa-connector-host run",
    );

    // The witness: the same computer with its program running.
    here.write(
      "host/status.json",
      held.replace('"running":false', '"running":true'),
    );
    expect(await here.onSocket().json<Answered>(INSTALLING)).toMatchObject({
      outcome: "unchanged",
      running: true,
    });

    const own = new Computer();
    own.write("silent");
    await own.onSocket().json([...INSTALLING, "--no-service"]);
    expect(await own.onSocket().json<Answered>(INSTALLING)).toMatchObject({
      outcome: "unchanged",
      running: false,
    });
    const plain = await own.onSocket().run(INSTALLING);
    expect(plain.code, plain.stderr).toBe(0);
    expect(plain.stdout).toContain("isn't running");
    expect(plain.stdout).toContain("marfa-connector-host run");
  });

  it("sends the host's key to no other Marfa that answers at the link's address", async () => {
    const here = new Computer();
    await here.onSocket().json(INSTALLING);
    const hostKey = here.read("host/host.key").trim();
    // This Marfa behind an address of its own, or, once `other` is set, a Marfa with another instance ID that does not know the key.
    let other = false;
    const sent: string[] = [];
    const between = createServer((request, response) => {
      const { authorization } = request.headers;
      if (authorization !== undefined) sent.push(authorization);
      void (async () => {
        const answered = await fetch(new URL(request.url!, server.apiUrl), {
          headers:
            authorization === undefined
              ? {}
              : { authorization: other ? "Bearer unknown" : authorization },
        });
        let body = await answered.text();
        if (other && request.url === "/")
          body = JSON.stringify({
            ...(JSON.parse(body) as object),
            instance_id: "another",
          });
        const headers = new Headers(answered.headers);
        for (const name of [
          "content-length",
          "content-encoding",
          "transfer-encoding",
        ])
          headers.delete(name);
        response
          .writeHead(answered.status, Object.fromEntries(headers))
          .end(body);
      })();
    });
    await new Promise<void>((resolve) =>
      between.listen(0, "127.0.0.1", resolve),
    );
    try {
      const { port } = between.address() as AddressInfo;
      const address = `http://127.0.0.1:${String(port)}`;
      here.write(
        "host/status.json",
        here
          .read("host/status.json")
          .replace(/"origin":"[^"]*"/, `"origin":"${address}"`),
      );
      // The witness: the Marfa that holds the host is sent the key.
      await here.onSocket().json(INSTALLING);
      expect(sent).toEqual([`Bearer ${hostKey}`]);

      sent.length = 0;
      other = true;
      const refused = await here.onSocket().refused(INSTALLING);
      expect(refused.envelope.error.message).toContain(
        `another Marfa answers at ${address}`,
      );
      expect(refused.envelope.error.message).not.toContain("moved");
      expect(sent).toEqual([]);
    } finally {
      between.close();
    }
  });

  it("says that no computer has the host once its key is revoked, and changes nothing", async () => {
    const here = new Computer();
    const first = await here.onSocket().json<Answered>(INSTALLING);
    const held = here.read("host/status.json");
    const listed = (await owner.listKeys()).data.data as {
      id: string;
      source: string;
    }[];
    const key = listed.find(
      (one) => one.source === `connector-host:${first.host.id}`,
    )!;
    expect((await owner.revokeKey(key.id)).status).toBe(200);
    const refused = await here.onSocket().refused(INSTALLING);
    expect(refused.code).toBe(1);
    expect(refused.envelope.error.code).toBe("connector_host");
    expect(refused.envelope.error.message).toContain(
      "no computer has the host",
    );
    expect(refused.envelope.error.message).toContain("--replace");
    expect(here.read("host/status.json")).toBe(held);
    expect(await hosts()).toHaveLength(1);
  });

  it("passes --replace on where the program's command is missing, and names it when the installer finds a link", async () => {
    const here = new Computer();
    const first = await here.onSocket().json<Answered>(INSTALLING);
    rmSync(join(here.home, ".local"), { recursive: true });
    const refused = await here.onSocket().refused(INSTALLING);
    expect(refused.code).toBe(1);
    expect(refused.envelope.error.message).toContain(
      "this computer already holds a connector host's link. To replace it, run this command again with --replace, which deletes every connector's key and code on this computer.",
    );
    expect(refused.envelope.error.message).not.toContain("curl");
    expect(await hosts()).toMatchObject([{ id: first.host.id }]);

    await here.onSocket().json([...INSTALLING, "--replace"]);
    expect(here.read("host/given").split("\n")[2]).toBe("--replace");
  });

  it("makes no host and runs nothing when the release cannot be read or its proof does not hold", async () => {
    const here = new Computer();
    const changed = (name: keyof typeof GENUINE): Record<string, Answer> => ({
      ...GENUINE,
      [name]: Buffer.concat([GENUINE[name]!, Buffer.from("\n")]),
    });
    const [, , tooNew] = proofsTooNewToCheck(GENUINE[PROOF]!)[0]!;
    const cases: [string, Record<string, Answer>, string, number, string][] = [
      ["no release", {}, "plugins_unreachable", 3, SUMS],
      [
        "a script cut short",
        { ...GENUINE, [SCRIPT]: "cut" },
        "plugins_unreachable",
        3,
        SCRIPT,
      ],
      ["another script", changed(SCRIPT), "plugins_unproven", 1, SCRIPT],
      ["other checksums", changed(SUMS), "plugins_unproven", 1, SUMS],
      ["no proof", { ...GENUINE, [PROOF]: 404 }, "plugins_unproven", 1, PROOF],
      [
        "a proof too new to check",
        { ...GENUINE, [PROOF]: tooNew },
        "plugins_unproven",
        1,
        "Update this `marfa`",
      ],
    ];
    for (const [what, files, code, exit, said] of cases) {
      mirror.files = files;
      const refused = await here.onSocket().refused(INSTALLING);
      expect(refused.envelope.error.code, what).toBe(code);
      expect(refused.code, what).toBe(exit);
      expect(refused.envelope.error.message, what).toContain(said);
      expect(await hosts(), what).toHaveLength(0);
      expect(here.has("host"), what).toBe(false);
    }
    // The witness: the genuine release installs on the same computer.
    mirror.files = { ...GENUINE };
    await here.onSocket().json(INSTALLING);
    expect(await hosts()).toHaveLength(1);
  });

  it("removes the host it made when the installer fails, giving the installer's reason with no link", async () => {
    const here = new Computer();
    here.write("refuse");
    const failed = await here.onSocket().refused(INSTALLING);
    expect(failed.code).toBe(1);
    expect(failed.envelope.error.code).toBe("connector_host");
    const { message } = failed.envelope.error;
    expect(message).toContain("No room for <link>, or <code>.");
    expect(message).toContain('"Studio" was removed from Marfa');
    expect(message).not.toContain(here.read("link").split("#")[1]);
    expect(await hosts()).toHaveLength(0);
  });

  it("keeps the host and its program once the installer succeeded, whatever it cannot learn after that", async (context) => {
    const unheard = new Computer();
    unheard.write("silent");
    const quiet = await unheard.onSocket().refused(INSTALLING);
    expect(quiet.code).toBe(1);
    expect(quiet.envelope.error.code).toBe("connector_host");
    expect(quiet.envelope.error.message).toContain("has not heard from it");
    expect(quiet.envelope.error.message).toContain("marfa-connector-host logs");
    expect(unheard.installed).toBe(true);

    const stopped = new Computer();
    stopped.write("silent");
    const waiting = stopped.onSocket().hold(INSTALLING);
    let said = "";
    waiting.stderr!.on("data", (text: Buffer) => (said += text.toString()));
    // The command repeats what the script printed once the script has succeeded, just before it waits.
    await pollUntil(
      "the installer to end",
      () => (said.includes("placed the program") ? true : undefined),
      context.signal,
    );
    waiting.kill("SIGINT");
    await once(waiting, "close");
    expect(waiting.signalCode).toBe("SIGINT");
    expect(said).toContain("marfa-connector-host logs");
    expect(stopped.installed).toBe(true);
    expect(await hosts()).toHaveLength(2);

    // A host left on the list of interrupted set-ups would be removed here.
    await stopped.onSocket().refused([...INSTALLING, "--replace"]);
    expect(await hosts()).toHaveLength(3);
  });

  it("asks again after a failed read of the host, and keeps the host when every read fails", async (context) => {
    const back = () =>
      renameSync(`${server.controlSocket}.gone`, server.controlSocket);
    const gone = () =>
      existsSync(`${server.controlSocket}.gone`) ? true : undefined;
    try {
      for (const args of [INSTALLING, [...INSTALLING, "--no-service"]]) {
        const here = new Computer();
        here.write("away");
        const [answer] = await Promise.all([
          here.onSocket().json<Answered>(args),
          pollUntil("the socket to go", gone, context.signal)
            .then(() => sleep(1500))
            .then(back),
        ]);
        expect(answer.outcome).toBe("installed");
      }
      const before = await hosts();
      const here = new Computer();
      here.write("away");
      const failed = await here
        .onSocket()
        .refused([...INSTALLING, "--no-service"]);
      back();
      expect(failed.code).toBe(1);
      expect(failed.envelope.error.code).toBe("connector_host");
      expect(failed.envelope.error.message).toContain(
        "marfa-connector-host run",
      );
      expect(here.installed).toBe(true);
      expect(await hosts()).toHaveLength(before.length + 1);
    } finally {
      if (gone()) back();
    }
  });

  it("names the command that removes the host when Marfa cannot be reached to remove it", async () => {
    const here = new Computer();
    here.write("sever");
    try {
      const failed = await here.onSocket().refused(INSTALLING);
      expect(failed.envelope.error.code).toBe("connector_host");
      renameSync(`${server.controlSocket}.gone`, server.controlSocket);
      const [left] = await hosts();
      expect(failed.envelope.error.message).toContain(
        `marfa --socket ${server.controlSocket} hosts remove ${left!.id}`,
      );
    } finally {
      if (existsSync(`${server.controlSocket}.gone`))
        renameSync(`${server.controlSocket}.gone`, server.controlSocket);
    }
  });

  it("refuses a second set-up at once, and removes the host a stopped or killed one made", async (context) => {
    const here = new Computer();
    const hold = async () => {
      here.write("hold");
      const held = here.onSocket().hold(INSTALLING);
      await pollUntil(
        "the installer to run",
        () => (here.has("holding") ? true : undefined),
        context.signal,
      );
      return held;
    };
    const stopped = await hold();
    const second = await here.onSocket().refused(INSTALLING);
    expect(second.code).toBe(1);
    expect(second.envelope.error.message).toContain("another `marfa`");
    expect(await hosts()).toHaveLength(1);
    stopped.kill("SIGINT");
    await once(stopped, "close");
    expect(stopped.signalCode).toBe("SIGINT");
    expect(await hosts()).toHaveLength(0);

    rmSync(join(here.home, "holding"));
    const killed = await hold();
    killed.kill("SIGKILL");
    await once(killed, "close");
    const [left] = await hosts();
    expect(left).toBeDefined();
    rmSync(join(here.home, "hold"));
    await sleep(500);
    rmSync(join(here.home, "host"), { recursive: true, force: true });
    rmSync(join(here.home, ".local"), { recursive: true, force: true });
    const answer = await here.onSocket().json<Answered>(INSTALLING);
    expect(await hosts()).toMatchObject([{ id: answer.host.id }]);
    expect(answer.host.id).not.toBe(left!.id);
  });

  it("names what is missing where no service can run the host, and installs none with --no-service", async () => {
    const here = new Computer();
    here.tool("launchctl", "exit 112");
    here.tool("systemctl", "exit 1");
    const refused = await here.onSocket().refused(INSTALLING);
    expect(refused.code).toBe(1);
    expect(refused.envelope.error.code).toBe("connector_host");
    expect(refused.envelope.error.message).toContain("--no-service");
    expect(await hosts()).toHaveLength(0);

    here.write("silent");
    const answer = await here
      .onSocket()
      .json<Answered>([...INSTALLING, "--no-service"]);
    expect(answer).toMatchObject({ outcome: "installed", running: false });
    expect(here.read("host/given").split("\n")[2]).toBe("--no-service");
  });

  it("tells a key which commands the owner runs on this computer, and makes nothing", async () => {
    const here = new Computer();
    const refused = await here.withKey().refused(INSTALLING);
    expect(refused.code).toBe(1);
    expect(refused.envelope.error.server?.code).toBe("app_sign_in_required");
    const { message } = refused.envelope.error;
    expect(message).toContain(
      `marfa --url ${server.apiUrl} login --fresh-sign-in`,
    );
    expect(message).toContain(
      `marfa --url ${server.apiUrl} --json hosts install Studio`,
    );
    expect(message).not.toContain(key);
    expect(here.has("opened")).toBe(false);
    expect(await hosts()).toHaveLength(0);
    expect(here.installed).toBe(false);
  });
});

describe("marfa hosts remove", () => {
  it("removes this computer's program too with --uninstall, and says under --json whether it did", async () => {
    const here = new Computer();
    await here.onSocket().json(INSTALLING);
    const other = await owner.createConnectorHost("Elsewhere");
    const refused = await here
      .onSocket()
      .refused(["hosts", "remove", "Elsewhere", "--uninstall"]);
    expect(refused.envelope.error.code).toBe("invalid");
    expect((await owner.getConnectorHost(other.data.host.id)).status).toBe(200);

    const kept = await here
      .onSocket()
      .json<{ program_removed: boolean }>(["hosts", "remove", "Studio"]);
    expect(kept.program_removed).toBe(false);
    expect(here.installed).toBe(true);

    await here.onSocket().json([...INSTALLING, "--replace"]);
    const removed = await here
      .onSocket()
      .json<{ program_removed: boolean }>([
        "hosts",
        "remove",
        "Studio",
        "--uninstall",
      ]);
    expect(removed.program_removed).toBe(true);
    expect(here.installed).toBe(false);
  });

  it("asks at a terminal before it removes this computer's program, and for no other host", async () => {
    const here = new Computer();
    for (const [answer, installed] of [
      ["n", true],
      ["y", false],
    ] as const) {
      await here.onSocket().json([...INSTALLING, "--replace"]);
      const ran = await here
        .onSocket()
        .runAtTerminal(["hosts", "remove", "Studio"], answer);
      expect(ran.code, ran.stdout).toBe(0);
      expect(ran.stdout).toContain("Remove its program and files too?");
      expect(here.installed).toBe(installed);
      expect(await hosts()).toHaveLength(0);
    }
    await owner.createConnectorHost("Elsewhere");
    const other = await here
      .onSocket()
      .runAtTerminal(["hosts", "remove", "Elsewhere"], "n");
    expect(other.code, other.stdout).toBe(0);
    expect(other.stdout).not.toContain("[y/N]");
  });

  it("refuses --uninstall once the host moved to another computer, and asks nothing at a terminal", async () => {
    const here = new Computer();
    const made = await here.onSocket().json<Answered>(INSTALLING);
    await moveAway(made.host.id);
    const refused = await here
      .onSocket()
      .refused(["hosts", "remove", "Studio", "--uninstall"]);
    expect(refused.envelope.error.code).toBe("invalid");
    expect(refused.envelope.error.message).toContain("another computer");
    expect(refused.envelope.error.message).toContain(
      "marfa-connector-host uninstall",
    );
    expect(here.installed).toBe(true);
    expect((await owner.getConnectorHost(made.host.id)).data.linked).toBe(true);

    const removed = await here
      .onSocket()
      .runAtTerminal(["hosts", "remove", "Studio"], "y");
    expect(removed.code, removed.stdout).toBe(0);
    expect(removed.stdout).not.toContain("[y/N]");
    expect(removed.stdout).toContain("another computer");
    expect(here.installed).toBe(true);
    expect(await hosts()).toHaveLength(0);
  });

  it("says the program is still here when it cannot be removed", async () => {
    const here = new Computer();
    await here.onSocket().json(INSTALLING);
    here.write("host/keeps");
    const failed = await here
      .onSocket()
      .refused(["hosts", "remove", "Studio", "--uninstall"]);
    expect(failed.code).toBe(1);
    expect(failed.envelope.error.message).toContain("Stop the running host");
    expect(failed.envelope.error.message).toContain(
      "marfa-connector-host uninstall --yes",
    );
    expect(await hosts()).toHaveLength(0);
  });
});

// Last: the clock it moves ends the links and sign-ins made before.
describe("an owner who signed in too long ago", ON_MACOS, () => {
  let keychain: ReturnType<typeof ownKeychain>;
  let origin: string;

  const signedIn = (here: Computer): Cli =>
    new Cli(requireBinary(), origin, undefined).withEnv({
      ...here.env(),
      MARFA_KEYCHAIN: keychain.path,
    });

  /** Answers the page the opener was handed as the owner would in the browser. */
  async function decide(
    here: Computer,
    decision: "approve" | "deny",
    signal: AbortSignal,
  ): Promise<void> {
    const page = await pollUntil(
      "the browser to open",
      () => (here.has("opened") ? here.read("opened") : undefined),
      signal,
    );
    const code = new URL(page).searchParams.get("user_code")!;
    const cookie = await signInOwnerWithPassword(origin, origin, TEST_OWNER);
    await checkDeviceCode(origin, origin, cookie, code);
    const consent = `${origin}/auth/device/consent`;
    const drawn = await fetch(`${consent}?user_code=${code}`, {
      headers: { cookie },
    });
    const answered = await fetch(consent, {
      method: "POST",
      headers: {
        cookie,
        origin,
        "content-type": "application/x-www-form-urlencoded",
      },
      body: new URLSearchParams([
        ["user_code", code],
        ["decision", decision],
        ...(decision === "approve" ? asDrawn(await drawn.text()) : []),
      ]),
    });
    expect(answered.status).toBe(200);
  }

  beforeAll(async () => {
    origin = new URL(server.apiUrl).origin;
    keychain = ownKeychain();
    const app = await approvedApp(server, [
      "connectors.manage",
      "offline_access",
    ]);
    await server.advanceClock(16 * 60_000);
    keepInKeychain(keychain.path, origin, {
      kind: "token",
      access_token: app.token,
      refresh_token: app.refreshToken,
      expires_at: null,
      client_id: app.clientId,
      scope: "connectors.manage offline_access",
      token_endpoint: `${origin}/oauth/token`,
      revocation_endpoint: null,
    });
  }, FRESH_SERVER_TIMEOUT_MS);

  afterAll(() => keychain?.remove());

  it("opens no browser with --json or where none can open, naming the commands to run", async () => {
    const here = new Computer();
    const refused = await signedIn(here).refused(INSTALLING);
    expect(refused.code).toBe(5);
    expect(refused.envelope.error.server?.code).toBe(
      "insufficient_user_authentication",
    );
    expect(refused.envelope.error.message).toContain("login --fresh-sign-in");
    const tools = join(here.home, "no-opener");
    mkdirSync(tools);
    symlinkSync("/usr/bin/curl", join(tools, "curl"));
    symlinkSync(join(here.home, "tools/launchctl"), join(tools, "launchctl"));
    const none = await signedIn(here)
      .withEnv({ PATH: `${tools}:/bin` })
      .run(INSTALLING);
    expect(none.code).toBe(5);
    expect(none.stderr).toContain("login --fresh-sign-in");
    expect(here.has("opened")).toBe(false);
    expect(await hosts()).toHaveLength(0);
  });

  it("makes nothing when the owner refuses in the browser, and carries on once they confirm", async (context) => {
    const refusing = new Computer();
    const [refused] = await Promise.all([
      signedIn(refusing).run(INSTALLING),
      decide(refusing, "deny", context.signal),
    ]);
    expect(refused.code).not.toBe(0);
    expect(refused.stderr).toContain("Nothing was changed.");
    expect(await hosts()).toHaveLength(0);
    expect(refusing.has("host")).toBe(false);

    const here = new Computer();
    const [ran] = await Promise.all([
      signedIn(here).run(INSTALLING),
      decide(here, "approve", context.signal),
    ]);
    expect(ran.code, ran.stderr).toBe(0);
    expect(ran.stdout).toContain("set up the host Studio");
    expect(await hosts()).toHaveLength(1);
  });
});
