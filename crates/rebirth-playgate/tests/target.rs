#[test]
fn distinct_feature_target_does_not_enable_public_run() {
    let manifest = include_str!("../../../apps/larp/Cargo.toml");
    assert!(manifest.contains(r#"required-features = ["rebirth-playtest"]"#));
    let cli = include_str!("../../../apps/larp/src/main.rs");
    assert!(cli.contains(r#"env!("CARGO_BIN_NAME") == "vodka-playtest""#));
    let allowed = cli
        .split("fn foundation_allows(&self) -> bool {")
        .nth(1)
        .unwrap()
        .split("fn starts_title(")
        .next()
        .unwrap();
    assert!(
        !allowed.contains("Run") && !allowed.contains("Prepare") && !allowed.contains("playtest")
    );
}

#[test]
fn host_network_state_is_not_a_playtest_gate() {
    let windows_gate = include_str!("../src/win.rs");
    assert!(!windows_gate.contains("GetIfTable2("));
    assert!(!windows_gate.contains("offline: bool"));
    assert!(!windows_gate.contains("no_network()?"));
}
