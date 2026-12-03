import { controlRequest } from "./control-request.js";

export interface FaultTarget {
  setFault(spec: string): Promise<void>;
  clearFault(name?: string): Promise<void>;
}

export function faultsOn(socket: string): FaultTarget {
  return {
    async setFault(spec) {
      const at = spec.indexOf("=");
      const answer = await controlRequest(socket, "/_control/test/faults", {
        method: "PUT",
        body: {
          name: at < 0 ? spec : spec.slice(0, at),
          arg: at < 0 ? null : spec.slice(at + 1),
        },
      });
      if (answer.status !== 200) {
        throw new Error(`fault ${spec} refused: ${JSON.stringify(answer)}`);
      }
    },
    async clearFault(name) {
      const query =
        name === undefined ? "" : `?name=${encodeURIComponent(name)}`;
      await controlRequest(socket, `/_control/test/faults${query}`, {
        method: "DELETE",
      });
    },
  };
}

export function loseBlobs(
  target: FaultTarget,
  hashes: readonly string[],
): Promise<void> {
  return target.setFault(`lose:blob=${hashes.join(",")}`);
}

export function damageBlobs(
  target: FaultTarget,
  hashes: readonly string[],
): Promise<void> {
  return target.setFault(`damage:blob=${hashes.join(",")}`);
}

export function unreadBlobs(
  target: FaultTarget,
  hashes: readonly string[],
): Promise<void> {
  return target.setFault(`damage:blob-unreadable=${hashes.join(",")}`);
}

export interface StoreHolding {
  id: string;
  kind: "disk" | "folder" | "s3";
  holds: boolean;
  intact: boolean;
}

export interface StoreInspection {
  stores: StoreHolding[];
  spool: { name: string; size: number }[];
}

export async function inspectStores(
  socket: string,
  hash?: string,
): Promise<StoreInspection> {
  const query = hash === undefined ? "" : `?hash=${encodeURIComponent(hash)}`;
  const answer = await controlRequest(
    socket,
    `/_control/test/blob-stores${query}`,
  );
  if (answer.status !== 200) {
    throw new Error(`blob-stores refused: ${JSON.stringify(answer)}`);
  }
  return answer.body as unknown as StoreInspection;
}

export async function diskHolds(
  socket: string,
  hash: string,
): Promise<boolean> {
  const disk = (await inspectStores(socket, hash)).stores.find(
    (store) => store.kind === "disk",
  );
  return disk?.holds === true;
}

export async function diskIntact(
  socket: string,
  hash: string,
): Promise<boolean> {
  const disk = (await inspectStores(socket, hash)).stores.find(
    (store) => store.kind === "disk",
  );
  return disk?.holds === true && disk.intact;
}

export async function spooled(socket: string): Promise<string[]> {
  return (await inspectStores(socket)).spool.map((file) => file.name);
}

export async function spooledBytes(socket: string): Promise<number> {
  return (await inspectStores(socket)).spool.reduce(
    (total, file) => total + file.size,
    0,
  );
}
