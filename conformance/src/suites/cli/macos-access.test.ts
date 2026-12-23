import { execFile } from "node:child_process";
import { existsSync, mkdirSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { describe, expect, it } from "vitest";
import {
  bootFreshServer,
  FRESH_SERVER_TIMEOUT_MS,
} from "../../utils/fresh-server.js";
import { macOSAnswers } from "../../utils/macos-answers.js";
import { ON_MACOS } from "../../utils/platform.js";
import { supervised, type Supervised } from "../../utils/supervised-install.js";
import { tempFolder } from "../../utils/temp-folder.js";
import { pollUntil } from "../../utils/wait.js";
import { Cli, requireBinary } from "./harness.js";

// The server reads what macOS answers from a file, and the CLI's wait of two minutes is shortened (`TARGET-INTERFACE.md`).

const ASKING =
  /The backup folder .* has not opened\. macOS may be asking whether Marfa can use it: .*Allow/;
const REFUSED =
  /macOS does not let Marfa use the backup folder .*System Settings/;
const WAITING = "Waiting up to two minutes";

async function withAnswers<T>(
  label: string,
  body: (
    cli: Cli,
    folder: () => string,
    answer: (state: string, root?: string) => void,
  ) => Promise<T>,
): Promise<T> {
  const answers = join(tempFolder("marfa-cli-macos-answers-"), "answers");
  macOSAnswers(answers);
  const server = await bootFreshServer(label, {
    MARFA_OBJECT_STORE_BUCKET: "",
    MARFA_BACKUP_INTERVAL_SECONDS: "0",
    MARFA_TEST_MACOS_ACCESS: answers,
  });
  try {
    const cli = new Cli(
      requireBinary(),
      server.apiUrl,
      undefined,
      server.controlSocket,
    );
    // macOS may be asking only about a folder the server has not listed, so each state takes one.
    const folder = () => tempFolder("marfa-cli-macos-");
    return await body(cli, folder, (state, root) =>
      macOSAnswers(answers, root === undefined ? "" : `${state} ${root}`),
    );
  } finally {
    await server.stop();
  }
}

const backupPath = async (cli: Cli) =>
  (await cli.json<{ backup_path: string | null }>(["config", "get"]))
    .backup_path;

describe("setting a backup folder macOS keeps from the server", () => {
  it(
    "says so at once, saves the setting and ends with 0 where there is no terminal",
    async () => {
      await withAnswers("cli-macos-set", async (cli, folder, answer) => {
        // The witness: with nothing asked or refused, the same command says nothing.
        const quiet = await cli.run(["config", "set", "backup_path", folder()]);
        expect(quiet.code, quiet.stderr).toBe(0);
        expect(quiet.stderr).not.toContain("macOS");

        for (const [state, words] of [
          ["asking", ASKING],
          ["refused", REFUSED],
        ] as const) {
          const root = folder();
          answer(state, root);
          const set = await cli.run(["config", "set", "backup_path", root]);
          expect(set.code, set.stderr).toBe(0);
          expect(set.stdout).toContain("set backup_path");
          expect(set.stderr).toMatch(words);
          expect(set.stderr).toContain(root);
          expect(set.stderr).not.toContain(WAITING);
          expect(await backupPath(cli)).toBe(root);
        }
      });
    },
    FRESH_SERVER_TIMEOUT_MS,
  );

  it(
    "waits at a terminal and says how the wait ended, or that macOS may still be asking when the time or a person ends it",
    async () => {
      await withAnswers("cli-macos-wait", async (cli, folder, answer) => {
        const set = async (
          onText: { when: string; run: (root: string) => void },
          reply: { when: string; send: string } = { when: "[y/N]", send: "" },
          waitMs = "60000",
        ) => {
          const root = folder();
          answer("asking", root);
          const ran = await cli
            .withEnv({ MARFA_TEST_MACOS_ANSWER_MS: waitMs })
            .runAtTerminal(["config", "set", "backup_path", root], reply.send, {
              prompt: reply.when,
              onText: (text) => {
                if (text.includes(onText.when)) onText.run(root);
              },
            });
          expect(ran.code, ran.stdout).toBe(0);
          expect(ran.stdout).toMatch(ASKING);
          expect(ran.stdout).toContain(WAITING);
          expect(await backupPath(cli)).toBe(root);
          return ran.stdout;
        };
        const nothing = { when: WAITING, run: () => {} };

        expect(
          await set({ when: WAITING, run: (root) => answer("allowed", root) }),
        ).toContain("Marfa now uses the backup folder.");
        expect(
          await set({ when: WAITING, run: (root) => answer("refused", root) }),
        ).toMatch(REFUSED);
        expect(await set(nothing, undefined, "1000")).toContain(
          "macOS may still be asking about the backup folder.",
        );
        const began = Date.now();
        expect(
          await set(nothing, { when: "press Control-C", send: "\u0003" }),
        ).toContain("macOS may still be asking about the backup folder.");
        expect(Date.now() - began, "Control-C ended the wait").toBeLessThan(
          30_000,
        );
      });
    },
    FRESH_SERVER_TIMEOUT_MS,
  );
});

function server(
  install: Supervised,
  args: string[],
): Promise<{ code: unknown; stdout: string; stderr: string }> {
  return new Promise((done) => {
    execFile(
      join(install.programs, "marfa"),
      ["server", ...args, "--dir", install.dir],
      {
        env: {
          PATH: "/usr/bin:/bin:/usr/sbin:/sbin",
          HOME: install.home,
          MARFA_AUTOSTART_ROOT: install.home,
          MARFA_NO_KEYCHAIN: "1",
        },
      },
      (error, stdout, stderr) =>
        done({ code: error?.code ?? 0, stdout, stderr }),
    );
  });
}

describe("a native install whose backup folder macOS keeps from the server", () => {
  it(
    "is said by server install, start, restart and upgrade, which end with 0",
    ON_MACOS,
    async ({ signal }) => {
      const held = tempFolder("marfa-install-macos-");
      const answers = join(held, "answers");
      const root = join(held, "backups");
      mkdirSync(root);
      macOSAnswers(answers);
      const install = await supervised({
        settings: {
          MARFA_BACKUP_PATH: root,
          MARFA_BACKUP_INTERVAL_SECONDS: "31536000",
          MARFA_TEST_MACOS_ACCESS: answers,
        },
      });
      const port = new URL(install.apiUrl).port;
      const commands = [
        [
          "install",
          "--access",
          "local",
          "--port",
          port,
          "--no-autostart",
          "--yes",
        ],
        ["start"],
        ["restart"],
        ["upgrade"],
      ];
      let running = install.service;
      const started = join(install.home, "started");
      // The stand-in for launchctl only notes a stop and a start, so launchd's part is played here.
      const ended = async (command: string[]) => {
        const run = server(install, command);
        if (command[0] === "restart") {
          await pollUntil(
            "the stop",
            async () => (existsSync(started) ? undefined : true),
            signal,
          );
          running.signal("SIGTERM");
          await running.exited;
          await pollUntil(
            "the start",
            async () => (existsSync(started) ? true : undefined),
            signal,
          );
          running = install.run();
        }
        return run;
      };
      // The witness: with nothing asked, none of them speaks of macOS.
      for (const command of commands) {
        const quiet = await ended(command);
        expect(quiet.code, quiet.stderr).toBe(0);
        expect(quiet.stderr).not.toContain("macOS");
      }

      running.signal("SIGTERM");
      await running.exited;
      macOSAnswers(answers, `asking ${root}`);
      running = install.run();
      await install.healthy();
      for (const command of commands) {
        const said = await ended(command);
        expect(said.code, said.stderr).toBe(0);
        expect(said.stderr, command[0]).toMatch(ASKING);
        expect(said.stderr).not.toContain(WAITING);
      }
    },
  );
});

describe("this machine's folders in attention", () => {
  it(
    "names the folders macOS keeps from the watch that runs here, apart from what the server answered",
    async () => {
      const server = await bootFreshServer("cli-macos-attention", {});
      try {
        const registry = join(tempFolder("marfa-cli-macos-watch-"), "folders");
        const cli = new Cli(
          requireBinary(),
          server.apiUrl,
          undefined,
          server.controlSocket,
          { MARFA_FOLDER_REGISTRY: join(registry, "folders.json") },
        );
        mkdirSync(registry);
        const answered = await cli.json<{ data: unknown[] }>(["attention"]);
        expect(answered).toHaveProperty("this_machine", []);

        const folder = (dir: string, reason: string | null) => ({
          dir,
          folder: null,
          watching: reason === null,
          reason,
        });
        const write = (heartbeat: Date) =>
          writeFileSync(
            join(registry, "folder-watch.json"),
            JSON.stringify({
              version: 1,
              processes: [
                {
                  pid: 1,
                  heartbeat_at: heartbeat.toISOString(),
                  heartbeat_interval_seconds: 30,
                  ended_at: null,
                  folders: [
                    folder("/Volumes/Disk/Asked", "macos_asking"),
                    folder("/Volumes/Disk/Refused", "macos_refused"),
                    folder("/Volumes/Disk/Watched", null),
                    folder("/Volumes/Disk/Away", "missing"),
                  ],
                },
              ],
            }),
          );
        write(new Date());
        const read = await cli.json<{
          data: unknown[];
          this_machine: Array<Record<string, string>>;
        }>(["attention"]);
        expect(read.data).toEqual(answered.data);
        expect(read.this_machine).toEqual([
          {
            dir: "/Volumes/Disk/Asked",
            reason: "macos_asking",
            title: "macOS may be asking about access to a folder",
            description: expect.stringMatching(/Disk\/Asked.* on this Mac/),
          },
          {
            dir: "/Volumes/Disk/Refused",
            reason: "macos_refused",
            title: "macOS does not let Marfa use a folder",
            description: expect.stringMatching(
              /^macOS .*On this Mac, open Sys/,
            ),
          },
        ]);
        const { stdout } = await cli.run(["attention"]);
        expect(stdout).toMatch(
          /on this machine, from its folder watch:[^]*Asked[^]*Refused/,
        );

        // A watch that stopped writing its record no longer says what macOS does.
        write(new Date(Date.now() - 3_600_000));
        expect(await cli.json(["attention"])).toHaveProperty(
          "this_machine",
          [],
        );
      } finally {
        await server.stop();
      }
    },
    FRESH_SERVER_TIMEOUT_MS,
  );
});
