import { spawn } from "node:child_process";
import type { ChildProcess } from "node:child_process";
import {
  chmodSync,
  closeSync,
  mkdirSync,
  openSync,
  writeFileSync,
} from "node:fs";
import { join } from "node:path";
import type { TestContext } from "../../client/types.js";
import { keychainEnv } from "../../utils/keychain.js";
import { createTestContext } from "../../utils/setup.js";
import { stopChildAtCleanup } from "../../utils/temp-folder.js";

export function requireBinary(): string {
  const binary = process.env.MARFA_DEVICE_BIN;
  if (binary === undefined || binary === "") {
    throw new Error(
      "MARFA_DEVICE_BIN is unset. Build the binary (`cargo build -p marfa-cli` under core/) and point this at it; the CI job does both.",
    );
  }
  return binary;
}

export interface Outcome {
  code: number;
  stdout: string;
  stderr: string;
}

export interface Refusal {
  error: {
    code: string;
    message: string;
    server: { status: number | null; code: string; details?: unknown } | null;
    local: { code: string; details?: unknown } | null;
    retry_after_seconds: number | null;
  };
  exit: number;
}

// The system's own variables and the run's folder registry, and nothing of the developer's (a `MARFA_DB`, a kept key), so what a scenario passes is all the binary has.
const INHERITED = [
  "PATH",
  "HOME",
  "TMPDIR",
  "LANG",
  "XDG_RUNTIME_DIR",
  "MARFA_FOLDER_REGISTRY",
  "MARFA_TEST_FAULT",
];

/** How an answer reaches the terminal: typed with Return after it, pasted as a terminal pastes, or pasted by one that marks no paste. */
export type Given = "typed" | "pasted" | "pasted unmarked";

export type Step = [waitFor: string, answer: string, how?: Given];

const TERMINAL = `
import json, os, pty, sys
steps, unread, argv = json.loads(sys.argv[1]), sys.argv[2], sys.argv[3:]
pid, fd = pty.fork()
if pid == 0:
    if unread == "unread":
        gone, out = os.pipe()
        os.close(gone)
        os.dup2(out, 1)
    os.execv(argv[0], argv)
seen = screen = b""
def given(text, how="typed"):
    if how == "typed":
        return text + "\\r"
    text = text.replace("\\n", "\\r")
    marks = screen.rfind(b"\\x1b[?2004h") > screen.rfind(b"\\x1b[?2004l")
    return f"\\x1b[200~{text}\\x1b[201~" if how == "pasted" and marks else text
while True:
    try:
        data = os.read(fd, 4096)
    except OSError:
        break
    if not data:
        break
    os.write(1, data)
    seen += data
    screen += data
    while steps and steps[0][0].encode() in seen:
        os.write(fd, given(*steps.pop(0)[1:]).encode())
        seen = b""
_, status = os.waitpid(pid, 0)
sys.exit(os.waitstatus_to_exitcode(status))
`;

/** Makes `folder` a `PATH` whose opener writes what it is handed to `seen` and exits with `status`. */
export function systemOpener(
  folder: string,
  status: number,
): { path: string; seen: string } {
  mkdirSync(folder);
  const seen = join(folder, "seen");
  for (const program of ["open", "xdg-open"]) {
    const file = join(folder, program);
    writeFileSync(
      file,
      `#!/bin/sh\nprintf '%s' "$1" > '${seen}'\nexit ${String(status)}\n`,
    );
    chmodSync(file, 0o700);
  }
  return { path: folder, seen };
}

const held: ChildProcess[] = [];

export class Cli {
  constructor(
    readonly binary: string,
    readonly url: string,
    readonly key: string | undefined,
    readonly socketPath?: string,
    readonly extraEnv: Readonly<NodeJS.ProcessEnv> = {},
  ) {}

  as(key: string | undefined): Cli {
    return new Cli(this.binary, this.url, key, undefined, this.extraEnv);
  }

  at(url: string): Cli {
    return new Cli(this.binary, url, this.key, undefined, this.extraEnv);
  }

  withEnv(extraEnv: NodeJS.ProcessEnv): Cli {
    return new Cli(this.binary, this.url, this.key, this.socketPath, {
      ...this.extraEnv,
      ...extraEnv,
    });
  }

  viaSocket(socketPath: string): Cli {
    return new Cli(this.binary, this.url, undefined, socketPath, this.extraEnv);
  }

  private args(args: string[]): string[] {
    return this.socketPath === undefined
      ? args
      : ["--socket", this.socketPath, ...args];
  }

  private env(): NodeJS.ProcessEnv {
    const env: NodeJS.ProcessEnv = {};
    for (const name of INHERITED) {
      const value = process.env[name];
      if (value !== undefined) env[name] = value;
    }
    if (this.socketPath !== undefined) return { ...env, ...this.extraEnv };
    Object.assign(env, keychainEnv());
    env.MARFA_API_URL = this.url;
    if (this.key !== undefined) env.MARFA_API_KEY = this.key;
    return { ...env, ...this.extraEnv };
  }

  async run(
    args: string[],
    options: {
      stdin?: string;
      /** A file redirected onto standard input. A pipe would not stat as that file. */
      stdinPath?: string;
      undecodable?: { name: string; text: string };
      cwd?: string;
      /** Called with all the standard error so far each time more arrives. */
      onStderr?: (stderr: string) => void;
      /** The reader of standard output goes away once it has read this many lines; `stderr` closes standard error with it. */
      unread?: { after: number; stderr?: boolean };
    } = {},
  ): Promise<Outcome> {
    // A Node environment holds only text, so a value ending in a byte that is not UTF-8
    // is made by the shell the binary starts from.
    const [program, argv] =
      options.undecodable === undefined
        ? [this.binary, this.args(args)]
        : [
            "/bin/sh",
            [
              "-c",
              'export "$1=$(printf \'%s\\377\' "$2")"; shift 2; exec "$@"',
              "sh",
              options.undecodable.name,
              options.undecodable.text,
              this.binary,
              ...this.args(args),
            ],
          ];
    const stdinFd =
      options.stdinPath === undefined
        ? undefined
        : openSync(options.stdinPath, "r");
    return new Promise((resolve, reject) => {
      let child: ChildProcess;
      try {
        child = spawn(program, argv, {
          env: this.env(),
          cwd: options.cwd,
          stdio: [
            stdinFd ?? (options.stdin === undefined ? "ignore" : "pipe"),
            "pipe",
            "pipe",
          ],
        });
      } catch (error) {
        if (stdinFd !== undefined) closeSync(stdinFd);
        reject(error instanceof Error ? error : new Error(String(error)));
        return;
      }
      if (stdinFd !== undefined) closeSync(stdinFd);
      let stdout = "";
      let stderr = "";
      const { unread } = options;
      // Before the binary has printed anything, so where no line is read, none is.
      const leave = () => {
        child.stdout!.destroy();
        if (unread?.stderr === true) child.stderr!.destroy();
      };
      if (unread?.after === 0) leave();
      child.stdout!.on("data", (chunk: Buffer) => {
        stdout += chunk.toString();
        if (unread !== undefined && stdout.split("\n").length > unread.after) {
          leave();
        }
      });
      child.stderr!.on("data", (chunk: Buffer) => {
        stderr += chunk.toString();
        options.onStderr?.(stderr);
      });
      child.on("error", reject);
      child.on("close", (code) => {
        resolve({ code: code ?? -1, stdout, stderr });
      });
      if (options.stdin !== undefined) {
        child.stdin!.end(options.stdin);
      }
    });
  }

  // Throws on a non-zero exit or an empty stdout: a binary that printed nothing is not proven by its exit code. A `204` prints as `null`, so follow it with a read.
  async json<T = unknown>(
    args: string[],
    options: { stdin?: string } = {},
  ): Promise<T> {
    const outcome = await this.run(["--json", ...args], options);
    if (outcome.code !== 0) {
      throw new Error(
        `marfa ${args.join(" ")} exited ${String(outcome.code)}: ${outcome.stderr.trim()}`,
      );
    }
    const text = outcome.stdout.trim();
    if (text === "") {
      throw new Error(`marfa ${args.join(" ")} exited 0 and printed nothing`);
    }
    try {
      return JSON.parse(text) as T;
    } catch {
      throw new Error(
        `marfa ${args.join(" ")} printed something that is not JSON: ${text.slice(0, 300)}`,
      );
    }
  }

  // The envelope is the last line of stderr, after any plain line. A zero exit throws, so a refusal assertion cannot pass on a success.
  async refused(
    args: string[],
    options: { stdin?: string } = {},
  ): Promise<{ code: number; envelope: Refusal }> {
    const outcome = await this.run(["--json", ...args], options);
    if (outcome.code === 0) {
      throw new Error(
        `marfa ${args.join(" ")} succeeded where a refusal was expected: ${outcome.stdout.slice(0, 300)}`,
      );
    }
    const text = outcome.stderr.trim().split("\n").at(-1) ?? "";
    let envelope: Refusal;
    try {
      envelope = JSON.parse(text) as Refusal;
    } catch {
      throw new Error(
        `marfa ${args.join(" ")} exited ${String(outcome.code)} without the JSON envelope: ${text.slice(0, 300)}`,
      );
    }
    return { code: outcome.code, envelope };
  }

  // Under a terminal made by Python's `pty`, which every system the contract runs on carries; stdout holds both streams and stderr is empty.
  async runAtTerminal(
    args: string[],
    answer: string,
    options: {
      /** The text the answer is typed after. */
      prompt?: string;
      /** Each later answer, after the text it waits for. */
      then?: Step[];
      /** Called with all the text so far each time more arrives. */
      onText?: (text: string) => void;
      /** Standard output goes to a pipe nobody reads, and the rest stays at the terminal. */
      unread?: boolean;
    } = {},
  ): Promise<Outcome> {
    return this.atTerminal(
      [this.binary, ...this.args(args)],
      [[options.prompt ?? "[y/N]", answer], ...(options.then ?? [])],
      options,
    );
  }

  // `marfa` is typed at a shell's own prompt, so what it leaves unread reaches that shell.
  async runInShell(args: string[], steps: Step[]): Promise<Outcome> {
    const prompt = "shell-is-ready> ";
    const line = [this.binary, ...this.args(args)]
      .map((word) => `'${word}'`)
      .join(" ");
    return this.atTerminal(
      ["/bin/sh", "-i"],
      [[prompt, line], ...steps, [prompt, "exit"]],
      { env: { PS1: prompt, HISTFILE: "", ENV: undefined } },
    );
  }

  private async atTerminal(
    argv: string[],
    steps: Step[],
    options: {
      onText?: (text: string) => void;
      unread?: boolean;
      env?: NodeJS.ProcessEnv;
    },
  ): Promise<Outcome> {
    const child = spawn(
      "python3",
      [
        "-I",
        "-c",
        TERMINAL,
        JSON.stringify(steps),
        options.unread === true ? "unread" : "read",
        ...argv,
      ],
      {
        env: { ...this.env(), NO_COLOR: "1", TERM: "xterm", ...options.env },
        stdio: ["ignore", "pipe", "pipe"],
      },
    );
    let stdout = "";
    let stderr = "";
    child.stdout.on("data", (chunk: Buffer) => {
      stdout += chunk.toString();
      options.onText?.(stdout);
    });
    child.stderr.on("data", (chunk: Buffer) => {
      stderr += chunk.toString();
    });
    stopChildAtCleanup(child);
    const code = await new Promise<number | null>((resolve, reject) => {
      child.on("error", reject);
      child.on("close", resolve);
    });
    return { code: code ?? -1, stdout, stderr };
  }

  // Killed when the file ends if the scenario did not see it out, so a failing one leaves no binary polling a server that is about to stop.
  hold(args: string[], options: { json?: boolean } = {}): ChildProcess {
    const json = options.json ?? true;
    const child = spawn(
      this.binary,
      this.args(json ? ["--json", ...args] : args),
      {
        env: this.env(),
        stdio: ["ignore", "pipe", "pipe"],
      },
    );
    held.push(child);
    stopChildAtCleanup(child);
    return child;
  }
}

export function releaseHeld(): void {
  for (const child of held.splice(0)) {
    if (child.exitCode === null && child.signalCode === null) child.kill();
  }
}

export interface CliContext {
  ctx: TestContext;
  cli: Cli;
  operator: Cli;
  apiUrl: string;
  apiKey: string;
}

export async function cliContext(file: string): Promise<CliContext> {
  const { ctx, apiUrl, apiKey } = await createTestContext("cli", file);
  const binary = requireBinary();
  const managementKey = process.env.MARFA_MANAGEMENT_KEY;
  if (managementKey === undefined || managementKey === "") {
    throw new Error("MARFA_MANAGEMENT_KEY is unset; `pnpm marfa:up` writes it");
  }
  return {
    ctx,
    cli: new Cli(binary, apiUrl, apiKey),
    operator: new Cli(binary, apiUrl, managementKey),
    apiUrl,
    apiKey,
  };
}

export function unique(prefix: string): string {
  return `${prefix}-${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 8)}`;
}

export interface ItemEnvelope {
  item: {
    id: string;
    type: string;
    state: string;
    tier: string;
    version: number;
    source: string;
    source_id?: string;
    occurred_at: string;
    properties: Record<string, unknown>;
  };
  metadata?: { tags: string[] };
  acknowledged?: boolean;
}

// Answers at once for a child already closed: its close event is not fired again, and a wait would time out.
export async function once(
  process: ChildProcess,
  event: "close" | "exit",
): Promise<number | null> {
  if (process.exitCode !== null || process.signalCode !== null) {
    return process.exitCode;
  }
  return new Promise((resolve) => {
    process.once(event, (code) => resolve(code));
  });
}
