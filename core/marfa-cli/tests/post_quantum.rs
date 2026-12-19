#[allow(dead_code)]
#[path = "support/quiet.rs"]
mod quiet;

use marfa_tls::testing::Listener;

#[test]
fn every_connection_the_binary_makes_offers_post_quantum_key_exchange_first() {
    let nowhere =
        std::env::temp_dir().join(format!("marfa-tls-no-keychain-{}", std::process::id()));
    for (variable, args) in [
        ("MARFA_API_URL", &["--json", "whoami"][..]),
        ("MARFA_DOCS_URL", &["--json", "docs", "search", "files"][..]),
    ] {
        let listener = Listener::start();
        let output = quiet::marfa()
            .env_remove("MARFA_API_URL")
            .env_remove("MARFA_DOCS_URL")
            .env_remove("MARFA_PROFILE")
            .env("MARFA_KEYCHAIN", &nowhere)
            .env("MARFA_API_KEY", "marfa_k1_key")
            .env(variable, format!("https://{}", listener.address()))
            .args(args)
            .output()
            .unwrap();
        assert!(!output.status.success(), "{variable}: {output:?}");
        listener.offered().assert_post_quantum_first();
    }
}
