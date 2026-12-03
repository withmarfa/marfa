//! The only way a CLI test starts `marfa`: a test that fails on purpose would report to wherever a developer's `OTEL_EXPORTER_OTLP_*` points, and the binary must not ask the person's service manager to restart the folder watch. `quiet_binary.rs` fails any test file that starts the binary another way.

use std::process::Command;

fn is_telemetry(name: &str) -> bool {
    name.starts_with("OTEL_") || name.starts_with("MARFA_OTEL_")
}

pub fn quiet(mut command: Command) -> Command {
    let inherited = std::env::vars_os().map(|(name, _)| name);
    let set = command
        .get_envs()
        .map(|(name, _)| name.to_os_string())
        .collect::<Vec<_>>();
    for name in inherited.chain(set) {
        if name.to_str().is_some_and(is_telemetry) {
            command.env_remove(name);
        }
    }
    command.env("OTEL_SDK_DISABLED", "true");
    // A folder named here is never made, so a kept credential finds no agent.
    command.env(
        "MARFA_AUTOSTART_ROOT",
        std::env::temp_dir().join(format!("marfa-no-autostart-{}", std::process::id())),
    );
    command
}

pub fn marfa() -> Command {
    quiet(Command::new(env!("CARGO_BIN_EXE_marfa")))
}
