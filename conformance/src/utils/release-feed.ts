import { createServer, type Server } from "node:http";
import type { AddressInfo } from "node:net";

export interface ReleaseAnswer {
  status: number;
  body?: string;
  headers?: Record<string, string>;
}

/** The body GitHub sends with a refusal for its rate limit. */
const LIMITED = JSON.stringify({
  message:
    "API rate limit exceeded for 203.0.113.9. (But here's the good news: Authenticated requests get a higher rate limit. Check out the documentation for more details.)",
  documentation_url:
    "https://docs.github.com/rest/overview/resources-in-the-rest-api#rate-limiting",
});

/** The headers of GitHub's answers, for a window that ends at `resetsAt`, by GitHub's clock at `now`. */
export function rateLimited(
  now: number,
  resetsAt: number,
  headers: Record<string, string> = {},
): ReleaseAnswer {
  return {
    status: 403,
    body: LIMITED,
    headers: {
      date: new Date(now).toUTCString(),
      "content-type": "application/json; charset=utf-8",
      "x-ratelimit-limit": "60",
      "x-ratelimit-remaining": "0",
      "x-ratelimit-reset": String(Math.floor(resetsAt / 1000)),
      "x-ratelimit-resource": "core",
      "x-ratelimit-used": "60",
      ...headers,
    },
  };
}

/** A stand-in for GitHub's answer about the newest release, which a `release-feed` fault names. */
export class ReleaseFeed {
  asked = 0;
  /** `"silence"` takes the request and never answers it. */
  answer: ReleaseAnswer | "silence" = { status: 404 };

  private constructor(private readonly server: Server) {}

  static async start(): Promise<ReleaseFeed> {
    const server = createServer((_request, response) => {
      feed.asked += 1;
      if (feed.answer === "silence") return;
      const { status, body = "", headers = {} } = feed.answer;
      response.sendDate = false;
      response.writeHead(status, headers);
      response.end(body);
    });
    const feed = new ReleaseFeed(server);
    await new Promise<void>((resolve) =>
      server.listen(0, "127.0.0.1", resolve),
    );
    return feed;
  }

  get port(): number {
    return (this.server.address() as AddressInfo).port;
  }

  get fault(): string {
    return `release-feed=http://127.0.0.1:${String(this.port)}/latest`;
  }

  release(version: string): ReleaseAnswer {
    const at = `http://127.0.0.1:${String(this.port)}/withmarfa/marfa/releases/download/v${version}`;
    return {
      status: 200,
      headers: { "content-type": "application/json; charset=utf-8" },
      body: JSON.stringify({
        tag_name: `v${version}`,
        draft: false,
        prerelease: false,
        published_at: "2026-11-16T09:30:00Z",
        assets: [
          `marfa-${version}-linux-x86_64.tar.gz`,
          `marfa-${version}-darwin-arm64.tar.gz`,
          `marfa-${version}-linux-aarch64.tar.gz`,
          `marfa-${version}-checksums.txt`,
        ].map((name) => ({
          name,
          browser_download_url: `${at}/${name}`,
          size: 10,
        })),
      }),
    };
  }

  async stop(): Promise<void> {
    this.server.closeAllConnections();
    await new Promise((resolve) => this.server.close(resolve));
  }
}

export function releaseAfter(running: string): string {
  const [major, minor, patch] = running.split(".").map(Number);
  return `${String(major)}.${String(minor)}.${String(patch! + 1)}`;
}
