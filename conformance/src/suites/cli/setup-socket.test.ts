import { chmodSync, mkdirSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
import type { Server } from "node:http";
import { join } from "node:path";
import { afterEach, beforeAll, describe, expect, it } from "vitest";
import { Cli, requireBinary } from "./harness.js";
import { tempFolder } from "../../utils/temp-folder.js";

// Each home is a folder of its own holding what `marfa server install` writes, with a stand-in server on the private socket that records what it is asked.

const TICKET = "http://localhost/setup#handoff=fixture";
const listening: Server[] = [];
let contract = "";

beforeAll(async () => {
  const current = await fetch(`${process.env.MARFA_API_URL}/`);
  contract = current.headers.get("x-marfa-contract") ?? "";
  expect(contract).not.toBe("");
});

afterEach(async () => {
  for (const server of listening.splice(0)) {
    await new Promise((done) => server.close(done));
  }
});

class Home {
  readonly root = tempFolder("msh-", { short: true });
  readonly asked: string[] = [];

  install(
    name: string,
    runtime = ["MARFA_RUNTIME=native", "MARFA_SERVICE=systemd-user"],
  ): string {
    const control = join(this.root, name, "data", "control");
    mkdirSync(control, { recursive: true, mode: 0o700 });
    writeFileSync(
      join(this.root, name, ".env"),
      [
        `MARFA_NAME=${name}`,
        "MARFA_PORT=1",
        "MARFA_ACCESS=local",
        ...runtime,
        "",
      ].join("\n"),
    );
    return join(control, "marfa.sock");
  }

  service(name: string): void {
    const units = join(this.root, ".config", "systemd", "user");
    mkdirSync(units, { recursive: true });
    writeFileSync(
      join(units, `marfa-${name}.service`),
      `ExecStart="marfa" "server" "run" "--dir" "${join(this.root, name)}"\n`,
    );
  }

  async serve(socket: string): Promise<Server> {
    const server = createServer((request, response) => {
      this.asked.push(`${request.method} ${request.url}`);
      request.resume();
      response.writeHead(200, {
        "content-type": "application/json",
        "x-marfa-contract": contract,
      });
      response.end(
        JSON.stringify(
          request.url?.endsWith("/ticket")
            ? { url: TICKET, expires_at: "2030-01-01T00:00:00.000Z" }
            : request.url?.endsWith("/code")
              ? { code: "AAAAA-BBBBB-CCCCC-DDDDD-EEEEE" }
              : { claimed: false },
        ),
      );
    });
    await new Promise<void>((done) => server.listen(socket, done));
    chmodSync(socket, 0o600);
    listening.push(server);
    return server;
  }

  cli(env: NodeJS.ProcessEnv = {}): Cli {
    return new Cli(requireBinary(), "", undefined).withEnv({
      HOME: this.root,
      MARFA_AUTOSTART_ROOT: this.root,
      ...env,
    });
  }
}

const COMMANDS = [
  ["setup", "status"],
  ["setup", "code"],
  ["setup", "open", "--no-browser"],
];

describe("the setup commands with no socket named", () => {
  it("asks the one Marfa on this machine for its status, a new code and a link, with no socket named", async () => {
    for (const name of ["marfa-server", "work"]) {
      const home = new Home();
      await home.serve(home.install(name));
      if (name === "work") home.service(name);
      expect(await home.cli().json(COMMANDS[0]!)).toEqual({ claimed: false });
      expect(await home.cli().json(COMMANDS[1]!)).toMatchObject({
        code: expect.any(String),
      });
      expect(await home.cli().json(COMMANDS[2]!)).toMatchObject({
        url: TICKET,
      });
      expect(home.asked).toEqual([
        "GET /_control/setup/status",
        "POST /_control/setup/code",
        "POST /_control/setup/ticket",
      ]);
    }
  });

  it("names each Marfa on this machine where there are two, and asks neither", async () => {
    const home = new Home();
    const sockets = [home.install("marfa-server"), home.install("work")];
    home.service("work");
    for (const socket of sockets) await home.serve(socket);
    for (const command of COMMANDS) {
      const { code, envelope } = await home.cli().refused(command);
      expect(code).toBe(2);
      expect(envelope.error.code).toBe("usage");
      for (const socket of sockets) {
        expect(envelope.error.message).toContain(`--socket ${socket}`);
      }
    }
    expect(home.asked).toEqual([]);
  });

  it("says what to pass where no Marfa is on this machine", async () => {
    const { code, envelope } = await new Home().cli().refused(COMMANDS[1]!);
    expect(code).toBe(2);
    expect(envelope.error.code).toBe("usage");
    expect(envelope.error.message).toContain(
      "<folder>/data/control/marfa.sock",
    );
    expect(envelope.error.message).toContain("/data/control/marfa.sock");
    expect(envelope.error.message).toContain("container");
  });

  it("gives the command to run inside the container of an install in Docker", async () => {
    const home = new Home();
    home.install("marfa-server", [
      "MARFA_RUNTIME=docker",
      "MARFA_RELEASE=0.0.1",
    ]);
    const { code, envelope } = await home.cli().refused(COMMANDS[1]!);
    expect(code).toBe(2);
    expect(envelope.error.code).toBe("usage");
    expect(envelope.error.message).toMatch(
      /docker exec -it marfa-server marfa .*setup code/,
    );
  });

  it("says that a Marfa whose socket no server answers on isn't running", async () => {
    const home = new Home();
    home.install("marfa-server");
    for (const command of COMMANDS) {
      const { code, envelope } = await home.cli().refused(command);
      expect(code).toBe(3);
      expect(envelope.error.message).toContain("isn't running");
    }
  });

  it("asks no Marfa here when the command names a server another way", async () => {
    const home = new Home();
    await home.serve(home.install("marfa-server"));
    const elsewhere = "https://marfa.example.com";
    for (const [args, env] of [
      [["--url", elsewhere], {}],
      [["--key", "k"], {}],
      [["--profile", "work"], {}],
      [[], { MARFA_API_URL: elsewhere }],
      [[], { MARFA_API_KEY: "k" }],
      [[], { MARFA_PROFILE: "work" }],
    ] as [string[], NodeJS.ProcessEnv][]) {
      const refused = await home.cli(env).refused([...args, ...COMMANDS[1]!]);
      expect(refused.code, JSON.stringify([args, env])).toBe(2);
      expect(refused.envelope.error.code).toBe("usage");
    }
    expect(home.asked).toEqual([]);
    // The witness: the same Marfa is asked when nothing names another.
    await home.cli().json(COMMANDS[1]!);
    expect(home.asked).toHaveLength(1);
  });

  it("recovers no password without a socket, and gives the command that names it", async () => {
    const home = new Home();
    const socket = home.install("marfa-server");
    await home.serve(socket);
    const { code, envelope } = await home
      .cli()
      .refused(["owner", "recover", "--stdin"], {
        stdin: JSON.stringify({ password: "a-new-password-of-its-own" }),
      });
    expect(code).toBe(2);
    expect(envelope.error.message).toContain(
      `marfa --socket ${socket} --json owner recover --stdin`,
    );
    expect(home.asked).toEqual([]);
  });
});
