import { request, type IncomingMessage } from "node:http";
import { pollUntil } from "./wait.js";

export interface Frame {
  id?: string;
  event: string;
  bytes: number;
}

const END = "\n\n";
const SHORT = 4096;

/** A stream whose frames are counted and not kept, so that many can hold large ones, and which can stop reading. */
export class StreamTap {
  readonly frames: Frame[] = [];
  /** The text of the last frame short enough to be a marker. */
  marker = "";
  pings = 0;
  ended = false;
  private parts: Buffer[] = [];
  private held = 0;

  private constructor(
    private readonly answer: IncomingMessage,
    private readonly stopsAt: number,
  ) {
    answer.on("data", (part: Buffer) => this.took(part));
    const end = () => (this.ended = true);
    answer.once("end", end);
    answer.once("close", end);
    answer.once("error", end);
  }

  /** With `stopsAt`, it stops reading once it has that much of a frame that is not whole. */
  static open(
    apiUrl: string,
    key: string,
    after?: string,
    stopsAt = Infinity,
  ): Promise<StreamTap> {
    return new Promise((resolve, reject) => {
      const headers = {
        authorization: `Bearer ${key}`,
        ...(after === undefined ? {} : { "last-event-id": after }),
      };
      const asked = request(
        `${apiUrl}/events`,
        { agent: false, headers },
        (answer) => {
          if (answer.statusCode === 200) {
            return resolve(new StreamTap(answer, stopsAt));
          }
          answer.resume();
          reject(new Error(`the stream answered ${String(answer.statusCode)}`));
        },
      );
      asked.once("error", reject);
      asked.end();
    });
  }

  private took(part: Buffer): void {
    this.parts.push(part);
    this.held += part.length;
    const last = part.subarray(-1).toString("latin1") === "\n";
    if (!last && !part.includes(END)) {
      if (this.held > this.stopsAt) this.answer.pause();
      return;
    }
    let text = Buffer.concat(this.parts);
    for (let end = text.indexOf(END); end >= 0; end = text.indexOf(END)) {
      this.framed(text.subarray(0, end + END.length));
      text = text.subarray(end + END.length);
    }
    this.parts = text.length > 0 ? [Buffer.from(text)] : [];
    this.held = text.length;
  }

  private framed(frame: Buffer): void {
    const head = frame.subarray(0, SHORT).toString("utf8");
    if (head.startsWith(":")) {
      this.pings += 1;
      return;
    }
    const id = /^id: (\d+)$/m.exec(head)?.[1];
    const event = /^event: (.*)$/m.exec(head)?.[1] ?? "";
    this.frames.push({ ...(id && { id }), event, bytes: frame.length });
    if (id === undefined) this.marker = head;
  }

  ids(): string[] {
    return this.frames.flatMap((frame) => frame.id ?? []);
  }

  /** How much has arrived of a frame that is not whole. */
  begun(): number {
    return this.held;
  }

  until(
    what: string,
    done: (tap: StreamTap) => boolean,
    signal: AbortSignal,
  ): Promise<true> {
    return pollUntil(
      () => `${what}; the stream has sent ${JSON.stringify(this.frames)}`,
      () => {
        const met = done(this);
        if (!met && this.ended) {
          throw new Error(`the stream ended before ${what}: ${this.marker}`);
        }
        return Promise.resolve(met || undefined);
      },
      signal,
      20,
    );
  }

  stopped(): boolean {
    return this.answer.isPaused();
  }

  close(): void {
    this.answer.destroy();
  }
}
