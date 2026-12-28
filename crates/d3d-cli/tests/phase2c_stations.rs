//! Phase 2c CLI contracts: `stations` / `series` for D-Flow FM `*_his.nc` history files.

use std::path::PathBuf;
use std::process::{Command, Output};

use serde_json::Value;

fn bin() -> &'static str {
    env!("CARGO_BIN_EXE_d3d-cli")
}

fn run(args: &[&str]) -> Output {
    Command::new(bin())
        .args(args)
        .output()
        .expect("run d3d-cli")
}

fn json_out(out: &Output) -> Value {
    serde_json::from_slice(&out.stdout).unwrap_or_else(|e| {
        panic!(
            "stdout is not one JSON object: {e}\nstdout={}\nstderr={}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        )
    })
}

fn code(out: &Output) -> i32 {
    out.status.code().unwrap_or(-1)
}

fn fixture(rel: &str) -> String {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join(rel)
        .display()
        .to_string()
}

#[test]
fn stations_and_series_fixture_contract() {
    let his = fixture("../d3d-core/tests/fixtures/phase2/tiny_stations.nc");
    let out = run(&["--json", "--no-timing", "stations", &his]);
    assert_eq!(
        code(&out),
        0,
        "stderr={}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v = json_out(&out);
    assert_eq!(v["ok"], true);
    assert_eq!(v["command"], "stations");
    assert_eq!(v["stations"].as_array().unwrap().len(), 3);
    assert_eq!(v["stations"][0]["name"], "alpha");
    assert_eq!(v["stations"][1]["name"], "bravo");
    assert_eq!(v["stations"][2]["name"], "charlie");
    assert!((v["stations"][0]["x"].as_f64().unwrap() - 90.0).abs() < 1e-9);
    assert_eq!(v["time"]["count"], 5);
    assert!(
        v["station_variables"]
            .as_array()
            .unwrap()
            .iter()
            .any(|x| x["name"] == "waterlevel")
    );
    assert!(
        v["static_variables"]
            .as_array()
            .unwrap()
            .iter()
            .any(|x| x["name"] == "bedlevel")
    );
    assert!(
        v["global_variables"]
            .as_array()
            .unwrap()
            .iter()
            .any(|x| x["name"] == "water_balance_total_volume")
    );

    let out = run(&[
        "--json",
        "--no-timing",
        "series",
        &his,
        "--station",
        "bravo",
        "--var",
        "waterlevel",
        "--time-range",
        "0:2",
    ]);
    assert_eq!(
        code(&out),
        0,
        "stderr={}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v = json_out(&out);
    assert_eq!(v["kind"], "station");
    assert_eq!(v["station"]["name"], "bravo");
    assert_eq!(v["times_iso"].as_array().unwrap().len(), 3);
    assert_eq!(v["times_iso"][0], "2025-07-15T00:00:00Z");
    assert_eq!(v["times_iso"][2], "2025-07-15T00:20:00Z");
    let vals = v["values"].as_array().unwrap();
    assert_eq!(vals.len(), 3);
    assert!((vals[0].as_f64().unwrap() - 1.1).abs() < 1e-5);
    assert!(
        vals[2].is_null(),
        "fill value must decode to null: {vals:?}"
    );
    assert_eq!(v["time_range"]["start_index"], 0);
    assert_eq!(v["time_range"]["end_index"], 2);
    assert_eq!(v["stats"]["finite"], 2);

    // Static per-station value.
    let out = run(&[
        "--json",
        "--no-timing",
        "series",
        &his,
        "--station",
        "2",
        "--var",
        "bedlevel",
    ]);
    assert_eq!(code(&out), 0);
    let v = json_out(&out);
    assert_eq!(v["kind"], "static");
    assert!((v["value"].as_f64().unwrap() + 4.0).abs() < 1e-5);

    // Model-wide time series (no station).
    let out = run(&[
        "--json",
        "--no-timing",
        "series",
        &his,
        "--var",
        "water_balance_total_volume",
    ]);
    assert_eq!(code(&out), 0);
    let v = json_out(&out);
    assert_eq!(v["kind"], "global");
    assert_eq!(v["values"].as_array().unwrap().len(), 5);
    assert!(v["station"].is_null());

    // Invalid usages and non-station files have clear exit codes.
    let out = run(&["--json", "series", &his, "--var", "waterlevel"]);
    assert_eq!(
        code(&out),
        2,
        "per-station series without --station is bad args"
    );
    let out = run(&[
        "--json",
        "series",
        &his,
        "--station",
        "nope",
        "--var",
        "waterlevel",
    ]);
    assert_eq!(code(&out), 7);
    let out = run(&["--json", "series", &his, "--station", "0", "--var", "nope"]);
    assert_eq!(code(&out), 7);
    let grid = fixture("tests/fixtures/tiny_grid.nc");
    let out = run(&["--json", "stations", &grid]);
    assert_eq!(code(&out), 3);
    let out = run(&["--json", "stations", "/tmp/does-not-exist-d3d-his.nc"]);
    assert_eq!(code(&out), 5);
}

#[test]
fn real_his_file_019_if_present() {
    let root = std::env::var("D3D_THESIS_DATA")
        .map(PathBuf::from)
        .unwrap_or_else(|_| {
            PathBuf::from("/mnt/Job/Extra/002 - Research - focus/003 - MSc_Thesis")
        });
    let his = root.join(
        "019 - Integrated Model - Grid cut out/runs/019-coupled-7d/dflowfm/output/FlowFM_his.nc",
    );
    if !his.exists() {
        return;
    }
    let s = his.display().to_string();
    let out = run(&["--json", "--no-timing", "stations", &s]);
    assert_eq!(code(&out), 0);
    let v = json_out(&out);
    assert_eq!(v["stations"].as_array().unwrap().len(), 5);
    assert_eq!(v["stations"][0]["name"], "chittagong");
    assert_eq!(v["time"]["count"], 12);
    assert_eq!(v["station_variables"].as_array().unwrap().len(), 18);

    let out = run(&[
        "--json",
        "--no-timing",
        "series",
        &s,
        "--station",
        "sagarhooghli",
        "--var",
        "waterlevel",
        "--time-range",
        "2:5",
    ]);
    assert_eq!(code(&out), 0);
    let v = json_out(&out);
    assert_eq!(v["values"].as_array().unwrap().len(), 4);
    assert_eq!(v["station"]["name"], "sagarhooghli");
    assert_eq!(v["times_iso"][0], "2025-07-15T00:20:00Z");
}
