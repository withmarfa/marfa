//! Settings only the environment sets; a value is never shown, since some are secrets.

use super::Environment;

/// One setting read when the process starts.
#[derive(Debug)]
pub struct Declared {
    pub name: &'static str,
    pub description: &'static str,
    /// It is a secret, or can hold one.
    pub secret: bool,
    /// Only a server started for tests reads it.
    pub test_hook: bool,
}

const fn plain(name: &'static str, description: &'static str) -> Declared {
    Declared {
        name,
        description,
        secret: false,
        test_hook: false,
    }
}

const fn secret(name: &'static str, description: &'static str) -> Declared {
    Declared {
        name,
        description,
        secret: true,
        test_hook: false,
    }
}

const fn hook(name: &'static str, description: &'static str) -> Declared {
    Declared {
        name,
        description,
        secret: false,
        test_hook: true,
    }
}

pub const DECLARED: &[Declared] = &[
    plain("MARFA_PORT", "The port the server listens on."),
    plain("MARFA_LISTEN_HOST", "The address the server listens on."),
    plain(
        "MARFA_TRUSTED_PROXY_CIDRS",
        "The proxies in front of the server whose forwarded addresses it trusts.",
    ),
    plain(
        "MARFA_TRUSTED_PROXY_HEADER",
        "The header an edge in front of the server puts the caller's address in, believed only from the ranges MARFA_TRUSTED_PROXY_CIDRS names.",
    ),
    plain("MARFA_DATABASE_PATH", "Where the database is."),
    plain(
        "MARFA_MAX_CONNECTIONS",
        "The most connections the public listener holds open at once.",
    ),
    plain(
        "MARFA_MAX_CONNECTIONS_PER_ADDRESS",
        "The most connections the public listener holds open for one caller address.",
    ),
    plain("MARFA_BLOB_PATH", "Where the server keeps files."),
    plain(
        "MARFA_ENRICHMENT_TESSDATA_DIR",
        "A folder of `<language>.traineddata` files that OCR reads beside the models the server carries, and in place of one of the same language. The server only reads it, and it may be missing.",
    ),
    plain(
        "MARFA_CONTROL_SOCKET",
        "Where the private socket for the person running the server is.",
    ),
    plain(
        "MARFA_CONTROL_ONLY",
        "Starts the private socket alone, for recovery.",
    ),
    plain(
        "MARFA_CLAIM_ADDRESS",
        "The sign-in address an instance with no owner stores as it starts.",
    ),
    plain(
        "MARFA_OWNER_RECOVERY",
        "Prints a one-time owner recovery code at each start of an instance with an owner.",
    ),
    plain(
        "MARFA_CLOUD_URL",
        "Where Marfa Cloud is; the server sends to it only for a link the owner starts.",
    ),
    plain(
        "MARFA_CLOUDFLARED",
        "The tunnel connector the server runs while the instance is linked to Marfa Cloud, as an absolute path. Without it, the server runs the connector beside its own executable.",
    ),
    secret("MARFA_KEY_SALT", "Secret that keys are stored under."),
    secret("MARFA_AUTH_SECRET", "Secret that sign-in is signed with."),
    hook("MARFA_TEST_HOOKS", "Turns the test hooks on."),
    hook(
        "MARFA_TEST_CLOCK_OFFSET_MS",
        "Moves the server's clock, in milliseconds.",
    ),
    hook(
        "MARFA_TEST_CONTRACT_VERSION",
        "Sets the contract version the server reports.",
    ),
    hook(
        "MARFA_TEST_RELEASE",
        "Sets the release the server names in place of the build's, such as 1.4.0, judges a plugin's `marfa` and a newer update by, and settles an update by.",
    ),
    hook(
        "MARFA_TEST_TUNING",
        "Shortens timings and batches the server otherwise fixes, as comma-separated name=value pairs.",
    ),
    hook(
        "MARFA_TEST_NO_LOCKS",
        "A folder under which every file and folder the server locks, except an update's lock beside the programs, answers as on a file system that takes no locks.",
    ),
    hook(
        "MARFA_TEST_NETWORK_SHARE",
        "A folder the server treats, with everything under it, as on a network file system.",
    ),
];

/// One declared setting and whether the environment sets it.
#[derive(Debug)]
pub struct Listed {
    pub declared: &'static Declared,
    pub set: bool,
}

/// The settings to list: every declared one, test hooks only when they are on.
pub fn listed(environment: &Environment, hooks_on: bool) -> Vec<Listed> {
    DECLARED
        .iter()
        .filter(|declared| hooks_on || !declared.test_hook)
        .map(|declared| Listed {
            declared,
            set: environment.get(declared.name).is_some(),
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_is_listed_once_and_describes_itself() {
        for (index, declared) in DECLARED.iter().enumerate() {
            assert!(!declared.description.is_empty(), "{}", declared.name);
            assert!(
                DECLARED[index + 1..]
                    .iter()
                    .all(|other| other.name != declared.name),
                "{}",
                declared.name
            );
        }
    }

    #[test]
    fn the_contract_tables_exactly_the_names_declared() {
        let spec = include_str!("../../../../conformance/spec/instance.md");
        let section = spec
            .split("\n## Start-only settings\n")
            .nth(1)
            .and_then(|rest| rest.split("\n## ").next())
            .expect("instance.md holds the section");
        let tabled: Vec<&str> = section
            .lines()
            .filter_map(|line| line.strip_prefix("| `"))
            .filter_map(|rest| rest.split('`').next())
            .collect();
        let held: Vec<&str> = DECLARED.iter().map(|declared| declared.name).collect();
        for name in &held {
            assert!(tabled.contains(name), "{name} is not tabled");
        }
        for (index, name) in tabled.iter().enumerate() {
            assert!(held.contains(name), "{name} is tabled and not declared");
            assert!(
                !tabled[index + 1..].contains(name),
                "{name} is tabled twice"
            );
        }
        let stored = spec
            .split("\n## Stored settings\n")
            .nth(1)
            .and_then(|rest| rest.split("\n## ").next())
            .expect("instance.md holds the section");
        for name in &held {
            assert!(
                !stored.contains(&format!("| `{name}` ")),
                "{name} is tabled as stored"
            );
        }
    }

    #[test]
    fn test_hooks_are_listed_only_when_they_are_on() {
        let environment = Environment::from_pairs(&[("MARFA_PORT", "8600")]);
        let off = listed(&environment, false);
        assert!(off.iter().all(|entry| !entry.declared.test_hook));
        assert!(
            off.iter()
                .any(|entry| entry.declared.name == "MARFA_PORT" && entry.set)
        );
        assert!(listed(&environment, true).len() > off.len());
    }
}
