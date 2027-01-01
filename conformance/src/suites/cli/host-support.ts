import {
  chmodSync,
  existsSync,
  mkdirSync,
  readFileSync,
  writeFileSync,
} from "node:fs";
import { createServer, type Server } from "node:http";
import type { AddressInfo } from "node:net";
import { join } from "node:path";
import { recordedProof } from "../../utils/release-proof.js";
import { tempFolder } from "../../utils/temp-folder.js";
import { Cli, requireBinary } from "./harness.js";

/** Who the computer's `marfa` talks to, and the release it installs from. */
export interface Target {
  apiUrl: string;
  controlSocket: string;
  key: string;
  mirror: Mirror;
}

export const TAG = "v0.0.70";
export const PROOF = "attestation.sigstore.json";
export const SCRIPT = "install-host.sh";
export const SUMS = "checksums.txt";
export const released = (name: string): Buffer =>
  readFileSync(join(import.meta.dirname, "fixtures/plugins-v0.0.70", name));
export const GENUINE = {
  [SUMS]: released(SUMS),
  [SCRIPT]: released(SCRIPT),
  [PROOF]: recordedProof("plugins-0.0.70-attestation.sigstore.json"),
};

/** A file's bytes, a status, or "cut" for a connection dropped part way through the body. */
export type Answer = Buffer | number | "cut";

export interface Mirror {
  files: Record<string, Answer>;
  url: string;
  listening: Server;
}

export async function startMirror(): Promise<Mirror> {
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
export class Computer {
  readonly home = tempFolder("marfa-host-install-");
  readonly opened = join(this.home, "opened");
  private readonly tools = join(this.home, "tools");

  constructor(private readonly target: Target) {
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
      API: this.target.apiUrl,
      SOCKET: this.target.controlSocket,
      MARFA_PLUGINS_URL: this.target.mirror.url,
      MARFA_TEST_HOST_SCRIPT: join(this.home, "install.sh"),
      MARFA_TEST_HOST_REPORT_MS: "4000",
    };
  }

  onSocket(): Cli {
    return new Cli(requireBinary(), this.target.apiUrl, undefined)
      .viaSocket(this.target.controlSocket)
      .withEnv(this.env());
  }

  withKey(): Cli {
    return new Cli(
      requireBinary(),
      this.target.apiUrl,
      this.target.key,
    ).withEnv(this.env());
  }
}
