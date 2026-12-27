use std::process::Command;

#[test]
fn describe_json_contract_without_display() {
    let out = Command::new(env!("CARGO_BIN_EXE_d3d-cli"))
        .args(["describe", "--json"])
        .env_remove("DISPLAY")
        .env_remove("WAYLAND_DISPLAY")
        .output()
        .expect("run d3d-cli");
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v: serde_json::Value =
        serde_json::from_slice(&out.stdout).expect("stdout is one JSON object");
    assert_eq!(v["ok"], true);
    assert_eq!(v["schema_version"], 1);
    assert_eq!(v["name"], "d3d-cli");
}

#[test]
fn help_works() {
    let out = Command::new(env!("CARGO_BIN_EXE_d3d-cli"))
        .arg("--help")
        .output()
        .expect("run d3d-cli --help");
    assert!(out.status.success());
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(text.contains("adapters"));
    assert!(text.contains("self-check"));
}
