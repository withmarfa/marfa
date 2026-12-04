// Holds the binding in its own process: an engine call that blocks its thread would stop the scripted server answering if they shared one.
import { createRequire } from "node:module";

const modulePath = process.env.MARFA_DEVICE_MODULE;
if (modulePath === undefined || modulePath === "") {
  throw new Error("MARFA_DEVICE_MODULE is unset");
}
const binding = createRequire(import.meta.url)(modulePath);
binding.testHooks?.observe(true);

const cores = new Map();
let folders;
let reentryProbe;
const stops = new Map();
const subscriptions = new Map();
// Cores a fixture opened to see whether it could, kept so they are not collected while the fixture still reads what they hold.
const probes = [];
const sleeper = new Int32Array(new SharedArrayBuffer(4));

function tryOpen(message) {
  try {
    const opened = binding.MarfaCore.open(
      message.path,
      message.url,
      message.key,
    );
    probes.push(opened);
    return { opened: true, handle: opened.heldHandle() };
  } catch (thrown) {
    return { opened: false, error: describe(thrown) };
  }
}

function describe(thrown) {
  if (thrown === null || thrown === undefined) return null;
  if (!(thrown instanceof Error)) return { message: String(thrown) };
  const fields = {};
  for (const name of Object.getOwnPropertyNames(thrown)) {
    if (name !== "stack") fields[name] = thrown[name];
  }
  return { ...fields, name: thrown.name, message: thrown.message };
}

function core(handle) {
  const found = cores.get(handle);
  if (found === undefined) throw new Error(`no core is open as ${handle}`);
  return found;
}

function argument(value) {
  if (value !== null && typeof value === "object" && "$stop" in value) {
    const stop = stops.get(value.$stop);
    if (stop === undefined) throw new Error(`no stop named ${value.$stop}`);
    return stop;
  }
  return value;
}

function debugOnly(name) {
  const controls = binding[name];
  if (controls === undefined) {
    throw new Error(
      `${name} is absent: MARFA_DEVICE_MODULE is not a debug build (build it without --release)`,
    );
  }
  return controls;
}

function subscribe(message) {
  const { handle, name, kind, toldUnreachable, slowMs, throwAt, openOnEnd } =
    message;
  let told = 0;
  const onChange = (change) => {
    const number = told++;
    process.send({ event: "change", name, change });
    if (slowMs !== undefined && slowMs !== null) {
      Atomics.wait(sleeper, 0, 0, slowMs);
    }
    if (throwAt === number) throw new Error("the listener faulted");
  };
  const onEnd = (error) => {
    // Before anything else: the store must be free by now.
    const opened =
      openOnEnd === undefined || openOnEnd === null
        ? undefined
        : tryOpen(openOnEnd);
    subscriptions.delete(name);
    process.send({ event: "end", name, error: describe(error), opened });
  };
  subscriptions.set(
    name,
    core(handle)[kind](onChange, onEnd, toldUnreachable ?? undefined),
  );
}

async function handle(message) {
  switch (message.op) {
    case "open": {
      const { MarfaCore } = binding;
      folders = new binding.Folders(message.url, message.key);
      cores.set(
        message.handle,
        message.reader === true
          ? MarfaCore.openReader(message.path)
          : MarfaCore.open(message.path, message.url, message.key),
      );
      return null;
    }
    case "call": {
      const target = core(message.handle);
      if (typeof target[message.method] !== "function") {
        throw new Error(`a core has no ${message.method}`);
      }
      return await target[message.method](...message.args.map(argument));
    }
    case "folder-call":
      return await folders[message.method](...message.args.map(argument));
    case "folder-watch": {
      const { name, dir } = message;
      subscriptions.set(
        name,
        folders.watch(
          dir,
          (change) => process.send({ event: "folder-change", name, change }),
          (error) => {
            subscriptions.delete(name);
            process.send({ event: "end", name, error: describe(error) });
          },
        ),
      );
      return null;
    }
    case "stop": {
      if (message.action === "new") {
        stops.set(message.name, new binding.Stop());
      } else {
        stops.get(message.name)?.raise();
      }
      return null;
    }
    case "subscribe":
      subscribe(message);
      return null;
    case "unsubscribe":
      subscriptions.get(message.name)?.stop();
      return null;
    case "forget": {
      cores.delete(message.handle);
      // A collected object lets go in a later turn, so collect, wait and
      // collect again.
      for (let round = 0; round < 5; round += 1) {
        globalThis.gc?.();
        await new Promise((resolve) => setImmediate(resolve));
      }
      return null;
    }
    case "try-open":
      return tryOpen(message);
    case "replace-refused":
      cores.set(
        message.handle,
        binding.MarfaCore.replaceRefused(
          message.path,
          message.url,
          message.key,
        ),
      );
      return null;
    case "read-unsent":
      return binding.MarfaCore.readUnsent(message.path);
    case "remove-store":
      binding.MarfaCore.removeStore(message.path, message.confirmation);
      return null;
    case "remove-store-all":
      binding.MarfaCore.removeStoreLosingAll(message.path);
      return null;
    case "reentry":
      if (message.action === "start") {
        reentryProbe = debugOnly("testHooks").probeReentry(
          core(message.handle),
        );
        return null;
      }
      if (message.action === "stop") {
        reentryProbe?.stop();
        return null;
      }
      return reentryProbe.answers();
    case "change-folder":
      debugOnly("testHooks").changeFolder(
        core(message.handle),
        message.item,
        message.changes,
        message.version,
      );
      return null;
    case "hook":
      return debugOnly("testHooks")[message.name](message.point, message.arg);
    case "clock":
      return debugOnly("testClock")[message.name](message.arg);
    case "fault":
      debugOnly("testHooks");
      if (message.fault === null) delete process.env.MARFA_TEST_FAULT;
      else process.env.MARFA_TEST_FAULT = message.fault;
      return null;
    case "exit":
      setImmediate(() => process.exit(0));
      return null;
    default:
      throw new Error(`no operation ${String(message.op)}`);
  }
}

process.on("message", (message) => {
  handle(message).then(
    (value) => process.send({ id: message.id, ok: true, value: value ?? null }),
    (error) =>
      process.send({ id: message.id, ok: false, error: describe(error) }),
  );
});
process.on("disconnect", () => process.exit(0));
