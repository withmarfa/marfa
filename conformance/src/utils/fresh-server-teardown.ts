import { afterAll } from "vitest";
import { FRESH_SERVER_TIMEOUT_MS, stopFreshServers } from "./fresh-server.js";

afterAll(stopFreshServers, 2 * FRESH_SERVER_TIMEOUT_MS);
