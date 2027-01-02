import { existsSync, mkdirSync, rmSync } from "node:fs";
import { join } from "node:path";
import { Computer, type Target } from "./host-support.js";

// The host's program once its install has run. It reports and installs the bridge as `marfa-connector-host` does, and refuses with the code and the words in "refuses bridge".
const HOST = `#!/bin/sh
root="$HOME/host"; app="$HOME/the bridge.app"
case "$1" in
  status)
    held='"linked":false,"id":null,"name":null,"origin":null,"running":false,"files":"'$root'"'
    [ ! -f "$root/status.json" ] || held=$(sed 's/^{//; s/}$//' "$root/status.json")
    bridge=null
    service="\\"$(cat "$HOME/service" 2>/dev/null || echo off)\\""; [ ! -f "$HOME/old bridge" ] || service=null
    [ ! -d "$app" ] || bridge='{"version":"0.0.8","path":"'$app'","signed_by_withmarfa":true,"service":'$service',"running":true,"newest":null,"update_error":null}'
    if [ -f "$HOME/old host" ]; then echo "{$held}"; else echo "{$held,\\"bridge\\":$bridge}"; fi ;;
  bridge)
    echo "host $*" >> "$HOME/log"
    [ ! -f "$HOME/refuses bridge" ] || { cut -d' ' -f2- "$HOME/refuses bridge" >&2; exit "$(cut -d' ' -f1 "$HOME/refuses bridge")"; }
    mkdir -p "$app/Contents/MacOS"; cp "$HOME/bridge" "$app/Contents/MacOS/apple-bridge"; rm -f "$HOME/old bridge"
    echo '{"release":"0.0.8","newest":"0.0.8","updated":true}' ;;
  *) exit 2 ;;
esac
`;

// The bridge, as `apple-bridge` 0.0.8 answers. "answers/<permission>" holds what the person answers to its request, and without one nobody does within its 2 minutes, or within a second where "waits a second" is there.
const BRIDGE = `#!/bin/sh
on=$(cat "$HOME/service" 2>/dev/null || echo off)
[ "$1" = status ] || echo "$*" >> "$HOME/log"
plugin() {
  at=$(cat "$HOME/approved/$1" 2>/dev/null) && is='"approved":true,"approvedAt":"'$at'"' || is='"approved":false'
  printf '{"name":"%s","app":"%s",%s,"readNeeds":[%s],"changeNeeds":[%s]}' "$1" "$2" "$is" "$3" "$4"
}
case "$1" in
  status)
    held=
    for name in full-disk-access reminders notes-shortcut notes; do
      state=unknown; [ "$on" != on ] || state=$(cat "$HOME/permissions/$name")
      held="$held\${held:+,}{\\"name\\":\\"$name\\",\\"state\\":\\"$state\\",\\"allowURL\\":\\"x-apple.systempreferences:com.apple.preference.security?$name\\"}"
    done
    running=false; [ "$on" != on ] || running=true
    printf '{"service":"%s","running":%s,"permissions":[%s],"plugins":[%s,%s],"problems":[]}\\n' "$on" "$running" "$held" \\
      "$(plugin apple-reminders Reminders '"full-disk-access"' '"reminders"')" \\
      "$(plugin apple-notes Notes '"full-disk-access"' '"notes-shortcut","notes"')" ;;
  service)
    [ "$on" != turnedOffInLoginItems ] || { echo "apple-bridge: the bridge is turned off in System Settings > General > Login Items. Turn it on there." >&2; exit 5; }
    echo on > "$HOME/service" ;;
  approve)
    mkdir -p "$HOME/approved"; date -u +%Y-%m-%dT%H:%M:%SZ > "$HOME/approved/$2"
    key="mab1_$(od -An -N20 -tx1 /dev/urandom | tr -d ' \\n')"
    echo "$key" >> "$HOME/keys"; echo "$key"; echo "Approved $2." >&2
    [ ! -f "$HOME/cuts off" ] || mv "$SOCKET" "$SOCKET.gone" ;;
  allow)
    [ "$on" = on ] || { echo "apple-bridge: the bridge isn't running." >&2; exit 1; }
    [ ! -f "$HOME/starts again" ] || { rm "$HOME/starts again"; echo "apple-bridge: the bridge isn't running." >&2; exit 1; }
    echo "The bridge asks for $2. Answer on the screen." >&2
    if [ "$2" != full-disk-access ]; then
      if [ ! -f "$HOME/answers/$2" ]; then
        [ -f "$HOME/waits a second" ] || exec sleep 120
        sleep 1; echo "apple-bridge: the bridge didn't answer within 2 minutes." >&2; echo "gave up $2" >> "$HOME/log"; exit 1
      fi
      cp "$HOME/answers/$2" "$HOME/permissions/$2"
    fi
    echo "$2: $(cat "$HOME/permissions/$2")" ;;
  *) exit 2 ;;
esac
`;

/** A Mac that has neither a connector host nor the Apple bridge, and whose owner gave no permission. */
export class Mac extends Computer {
  constructor(
    target: Target,
    private readonly version = "27.0",
  ) {
    super(target);
    this.write("program", HOST, 0o755);
    this.write("bridge", BRIDGE, 0o755);
    for (const folder of ["permissions", "answers"])
      mkdirSync(join(this.home, folder));
    this.write("permissions/full-disk-access", "denied");
    for (const name of ["reminders", "notes-shortcut", "notes"])
      this.write(`permissions/${name}`, "notAsked");
  }

  override env(): NodeJS.ProcessEnv {
    return { ...super.env(), MARFA_TEST_MACOS_VERSION: this.version };
  }

  grant(...permissions: string[]): void {
    for (const name of permissions)
      this.write(`permissions/${name}`, "granted");
  }

  /** What the command had the host and the bridge do, their reports left out. */
  get log(): string[] {
    return this.has("log") ? this.read("log").trim().split("\n") : [];
  }

  /** Each key the bridge has made, oldest first. */
  get keys(): string[] {
    return this.has("keys") ? this.read("keys").trim().split("\n") : [];
  }

  /** Everything the computer holds but what the fixture put there. */
  get made(): string[] {
    return ["host", ".local", "the bridge.app", "log", "keys"].filter((name) =>
      existsSync(join(this.home, name)),
    );
  }

  remove(name: string): void {
    rmSync(join(this.home, name));
  }
}
