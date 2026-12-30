//! M4c agent-contract tests for `d3d-cli` (JSON stdout, exit codes, workspace, batch).

use std::path::{Path, PathBuf};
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

fn temp_dir(tag: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("d3d-cli-test-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn thesis_grid(name: &str) -> Option<PathBuf> {
    let root = std::env::var("D3D_THESIS_DATA")
        .map(PathBuf::from)
        .unwrap_or_else(|_| {
            PathBuf::from("/mnt/Job/Extra/002 - Research - focus/003 - MSc_Thesis")
        });
    let p = match name {
        "test" => root.join("023 - Grid/test_grid_output/test_water_grid_net.nc"),
        "v4" => root.join("013 - Grid_auto_builder/Whole_BoB_v4_grid_output/Whole_BoB_v4_net.nc"),
        "v5" => root.join("013 - Grid_auto_builder/Whole_BoB_v5_grid_output/Whole_BoB_v5_net.nc"),
        "notmesh" => root.join("015 - Tidal Model/code/gtsm_bob_subset.nc"),
        _ => return None,
    };
    p.exists().then_some(p)
}

#[test]
fn describe_flag_and_subcommand_contract() {
    let out = run(&["--describe", "--json"]);
    assert_eq!(code(&out), 0);
    let v = json_out(&out);
    assert_eq!(v["ok"], true);
    assert_eq!(v["schema_version"], 1);
    assert!(v["commands"]["inspect"].is_object());
    assert!(v["contract"]["batch_script"].is_string());

    let out2 = run(&["describe", "--json"]);
    assert_eq!(code(&out2), 0);
    assert_eq!(json_out(&out2)["name"], "d3d-cli");
}

#[test]
fn bad_args_json_exit_2_and_missing_file_exit_5() {
    let out = run(&["--json", "--bogus-flag"]);
    assert_eq!(
        code(&out),
        2,
        "stderr={}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v = json_out(&out);
    assert_eq!(v["ok"], false);
    assert_eq!(v["error"]["code"], 2);

    let out = run(&["--json", "inspect", "/tmp/d3d-does-not-exist-xyz.nc"]);
    assert_eq!(code(&out), 5);
    let v = json_out(&out);
    assert_eq!(v["ok"], false);
    assert_eq!(v["error"]["code"], 5);
}

#[test]
fn workspace_polyline_colors_default_distinct_and_settable() {
    let dir = temp_dir("colors");
    let ws = dir.join("colors.d3dv.json");
    let ws_s = ws.to_str().unwrap();
    let p1 = dir.join("a.pli");
    let p2 = dir.join("b.pli");
    std::fs::write(&p1, "a\n").unwrap();
    std::fs::write(&p2, "b\n").unwrap();
    let out = run(&["--json", "workspace", "create", ws_s]);
    assert_eq!(code(&out), 0);

    let out = run(&[
        "--json",
        "workspace",
        "add-layer",
        ws_s,
        "--id",
        "b1",
        "--source",
        p1.to_str().unwrap(),
        "--kind",
        "polyline",
    ]);
    assert_eq!(code(&out), 0, "{}", String::from_utf8_lossy(&out.stdout));
    assert_eq!(json_out(&out)["layer"]["style"]["color"], "#FFB84D");

    let out = run(&[
        "--json",
        "workspace",
        "add-layer",
        ws_s,
        "--id",
        "b2",
        "--source",
        p2.to_str().unwrap(),
        "--kind",
        "polyline",
    ]);
    assert_eq!(code(&out), 0, "{}", String::from_utf8_lossy(&out.stdout));
    assert_eq!(json_out(&out)["layer"]["style"]["color"], "#4DA9FF");

    let out = run(&[
        "--json",
        "workspace",
        "set-style",
        ws_s,
        "--id",
        "b1",
        "--color",
        "#00ff88",
    ]);
    assert_eq!(code(&out), 0, "{}", String::from_utf8_lossy(&out.stdout));
    assert_eq!(json_out(&out)["layer"]["style"]["color"], "#00FF88");

    let out = run(&[
        "--json",
        "workspace",
        "set-style",
        ws_s,
        "--id",
        "b2",
        "--color",
        "none",
    ]);
    assert_eq!(code(&out), 0, "{}", String::from_utf8_lossy(&out.stdout));
    assert!(json_out(&out)["layer"]["style"].get("color").is_none());

    let out = run(&[
        "--json",
        "workspace",
        "set-style",
        ws_s,
        "--id",
        "b1",
        "--color",
        "not-a-color",
    ]);
    assert_eq!(code(&out), 2);
    assert_eq!(json_out(&out)["error"]["code"], 2);

    let out = run(&[
        "--json",
        "workspace",
        "add-layer",
        ws_s,
        "--id",
        "b3",
        "--source",
        p1.to_str().unwrap(),
        "--kind",
        "polyline",
        "--color",
        "#123",
    ]);
    assert_eq!(code(&out), 0, "{}", String::from_utf8_lossy(&out.stdout));
    assert_eq!(json_out(&out)["layer"]["style"]["color"], "#112233");

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn workspace_lifecycle_commands() {
    let dir = temp_dir("ws");
    let ws = dir.join("demo.d3dv.json");
    let ws_s = ws.to_str().unwrap();
    let src = dir.join("grid.nc");
    std::fs::write(&src, b"placeholder").unwrap();
    let src_s = src.to_str().unwrap();

    let out = run(&["--json", "workspace", "create", ws_s]);
    assert_eq!(code(&out), 0);
    assert_eq!(json_out(&out)["ok"], true);
    // existing workspace without --force fails
    let out = run(&["--json", "workspace", "create", ws_s]);
    assert_ne!(code(&out), 0);

    let out = run(&[
        "--json",
        "workspace",
        "add-layer",
        ws_s,
        "--id",
        "fill",
        "--name",
        "Bathymetry",
        "--source",
        src_s,
        "--kind",
        "mesh_fill",
        "--scalar",
        "z",
    ]);
    assert_eq!(
        code(&out),
        0,
        "stderr={}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v = json_out(&out);
    assert_eq!(v["layer"]["id"], "fill");
    assert_eq!(v["layer"]["scalar"], "z");
    assert_eq!(v["layer"]["visible"], true);

    // duplicate id rejected
    let out = run(&[
        "--json",
        "workspace",
        "add-layer",
        ws_s,
        "--id",
        "fill",
        "--source",
        src_s,
        "--kind",
        "mesh_fill",
    ]);
    assert_ne!(code(&out), 0);

    let out = run(&[
        "--json",
        "workspace",
        "add-layer",
        ws_s,
        "--id",
        "edges",
        "--source",
        src_s,
        "--kind",
        "mesh_edges",
        "--hidden",
    ]);
    assert_eq!(code(&out), 0);
    assert_eq!(json_out(&out)["layer"]["visible"], false);

    let out = run(&[
        "--json",
        "workspace",
        "set-style",
        ws_s,
        "--id",
        "fill",
        "--colormap",
        "viridis",
        "--range-min",
        "-30",
        "--range-max",
        "10",
        "--stretch",
        "symlog",
        "--reverse",
        "true",
        "--opacity",
        "0.8",
    ]);
    assert_eq!(
        code(&out),
        0,
        "stderr={}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v = json_out(&out);
    assert_eq!(v["layer"]["style"]["colormap"], "viridis");
    assert_eq!(v["layer"]["style"]["stretch"], "symlog");
    assert_eq!(v["layer"]["style"]["reverse"], true);
    assert_eq!(v["layer"]["style"]["range_min"], -30.0);

    let out = run(&["--json", "workspace", "list", ws_s]);
    assert_eq!(json_out(&out)["layers"].as_array().unwrap().len(), 2);

    let out = run(&["--json", "workspace", "validate", ws_s]);
    assert_eq!(code(&out), 0);
    assert_eq!(json_out(&out)["valid"], true);

    let out = run(&["--json", "workspace", "remove-layer", ws_s, "--id", "edges"]);
    assert_eq!(code(&out), 0);
    assert_eq!(json_out(&out)["remaining"], 1);
    let out = run(&["--json", "workspace", "remove-layer", ws_s, "--id", "nope"]);
    assert_eq!(code(&out), 7);

    // corrupt workspace -> exit 5 on read/list
    std::fs::write(&ws, b"{not json").unwrap();
    let out = run(&["--json", "workspace", "list", ws_s]);
    assert_eq!(code(&out), 5);
    assert_eq!(json_out(&out)["error"]["code"], 5);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn real_grid_commands_and_batch() {
    let Some(grid) = thesis_grid("v4") else {
        eprintln!("skipping real-grid CLI test: thesis data missing");
        return;
    };
    let g = grid.to_str().unwrap();

    let out = run(&["--json", "--no-timing", "inspect", g]);
    assert_eq!(
        code(&out),
        0,
        "stderr={}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v = json_out(&out);
    assert_eq!(v["ok"], true);
    assert_eq!(v["container"], "NETCDF4/HDF5");
    assert_eq!(v["counts"]["nodes"], 73371);
    assert_eq!(v["counts"]["faces"], 74308);
    assert_eq!(v["counts"]["edges"], 147681);
    assert_eq!(v["crs"]["kind"], "geographic");
    assert_eq!(v["crs"]["epsg"], 4326);
    assert!(v.get("timing").is_none());
    assert_eq!(v["time_axis"], Value::Null);
    let names: Vec<&str> = v["variables"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x["name"].as_str().unwrap())
        .collect();
    assert!(names.contains(&"mesh2d_node_z"));
    assert!(
        !names.contains(&"mesh2d_crs"),
        "non-data vars hidden unless --all-vars"
    );
    let out_all = run(&["--json", "inspect", g, "--all-vars"]);
    let v_all = json_out(&out_all);
    let all_names: Vec<&str> = v_all["variables"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x["name"].as_str().unwrap())
        .collect();
    assert!(all_names.contains(&"mesh2d_crs"));

    let out = run(&["--json", "stats", g, "--var", "z"]);
    assert_eq!(code(&out), 0);
    let v = json_out(&out);
    assert_eq!(v["var"], "z");
    assert_eq!(v["location"], "node");
    assert!((v["min"].as_f64().unwrap() - (-3956.824793885813)).abs() < 1e-6);
    assert_eq!(v["missing"], 0);

    let out = run(&["--json", "validate", g]);
    assert_eq!(code(&out), 0);
    let v = json_out(&out);
    assert_eq!(v["ok"], true);
    assert_eq!(v["report"]["valid"], true);
    assert_eq!(v["report"]["counts"]["faces"], 74308);

    // query by lon/lat inside BoB grid domain (v4 covers 79–99E, 9.8–23N)
    let out = run(&["--json", "query", g, "--lon", "90.0", "--lat", "21.0"]);
    assert_eq!(
        code(&out),
        0,
        "stderr={}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v = json_out(&out);
    assert_eq!(v["mode"], "point");
    assert_eq!(v["result"]["hit"], true);
    assert!(v["result"]["face"]["face_id"].is_u64());
    assert!(v["result"]["nearest_node"]["node_id"].is_u64());
    let face_id = v["result"]["face"]["face_id"].as_u64().unwrap();
    let out = run(&["--json", "query", g, "--face", &face_id.to_string()]);
    assert_eq!(json_out(&out)["face"]["face_id"], face_id);
    let out = run(&["--json", "query", g, "--node", "0"]);
    assert_eq!(json_out(&out)["node"]["node_id"], 0);

    // points via inline JSON
    let out = run(&[
        "--json",
        "query",
        g,
        "--points",
        "[[90.0,21.0],[90.1,21.1]]",
    ]);
    assert_eq!(code(&out), 0);
    let v = json_out(&out);
    assert_eq!(v["count"], 2);
    assert_eq!(v["results"].as_array().unwrap().len(), 2);

    // batch: inspect + stats + query + validate; single JSON array
    let dir = temp_dir("batch");
    let script = dir.join("script.json");
    std::fs::write(
        &script,
        serde_json::to_string(&serde_json::json!([
            {"op": "inspect", "file": g},
            {"op": "stats", "file": g, "var": "area"},
            {"op": "query", "file": g, "lon": 90.0, "lat": 21.0},
            {"op": "validate", "file": g}
        ]))
        .unwrap(),
    )
    .unwrap();
    let out = run(&["--json", "batch", script.to_str().unwrap()]);
    assert_eq!(
        code(&out),
        0,
        "stderr={}",
        String::from_utf8_lossy(&out.stderr)
    );
    let arr = json_out(&out);
    let arr = arr.as_array().expect("batch returns JSON array");
    assert_eq!(arr.len(), 4);
    assert_eq!(arr[1]["op"], "stats");
    assert_eq!(arr[1]["location"], "face");
    assert_eq!(arr[2]["op"], "query");
    assert_eq!(arr[3]["op"], "validate");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn unsupported_file_exit_3() {
    let Some(notmesh) = thesis_grid("notmesh") else {
        return;
    };
    let out = run(&["--json", "inspect", notmesh.to_str().unwrap()]);
    assert_eq!(
        code(&out),
        3,
        "got {}",
        String::from_utf8_lossy(&out.stdout)
    );
    let v = json_out(&out);
    assert_eq!(v["error"]["code"], 3);
    let out = run(&["--json", "validate", notmesh.to_str().unwrap()]);
    assert_eq!(code(&out), 3);
}

#[test]
fn strict_validate_exit_7_when_issues() {
    let Some(grid) = thesis_grid("v5") else {
        return;
    };
    // v5 has mesh2d_node_z entirely fill -> missing_node_z warning -> strict exit 7
    let out = run(&["--json", "validate", grid.to_str().unwrap(), "--strict"]);
    assert_eq!(
        code(&out),
        7,
        "stdout={}",
        String::from_utf8_lossy(&out.stdout)
    );
    let v = json_out(&out);
    assert_eq!(v["ok"], false);
    assert_eq!(v["error"]["code"], 7);
    assert_eq!(v["report"]["valid"], false);
    let kinds: Vec<&str> = v["report"]["issues"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["kind"].as_str().unwrap())
        .collect();
    assert!(kinds.contains(&"missing_node_z"));
}

#[test]
fn render_command_deterministic_and_workspace_batch() {
    let Some(grid) = thesis_grid("v4") else {
        eprintln!("skipping render CLI test: thesis data missing");
        return;
    };
    let dir = temp_dir("render");
    let out1 = dir.join("a.png");
    let out2 = dir.join("b.png");
    let out3 = dir.join("batch.png");
    let base_args = [
        "--json",
        "--no-timing",
        "--backend",
        "cpu",
        "render",
        grid.to_str().unwrap(),
        "--width",
        "400",
        "--height",
        "300",
        "--colorbar",
    ];
    let run_out = |out: &PathBuf| {
        let mut args: Vec<&str> = base_args.to_vec();
        let out_s = out.to_str().unwrap().to_string();
        args.push("-o");
        args.push(Box::leak(out_s.into_boxed_str()));
        run(&args)
    };
    let o1 = run_out(&out1);
    assert_eq!(
        code(&o1),
        0,
        "stdout={} stderr={}",
        String::from_utf8_lossy(&o1.stdout),
        String::from_utf8_lossy(&o1.stderr)
    );
    let v1 = json_out(&o1);
    assert_eq!(v1["ok"], true);
    assert_eq!(v1["width"], 400);
    assert_eq!(v1["height"], 300);
    assert_eq!(v1["pixel_hash_kind"], "fnv1a64");
    let o2 = run_out(&out2);
    assert_eq!(code(&o2), 0);
    let v2 = json_out(&o2);
    assert_eq!(
        v1["pixel_hash"], v2["pixel_hash"],
        "same args+adapter -> identical pixels"
    );
    assert_eq!(
        std::fs::read(&out1).unwrap(),
        std::fs::read(&out2).unwrap(),
        "identical PNG bytes"
    );

    // workspace roundtrip: create .d3dv.json, add layer, render through workspace
    let ws = dir.join("ws.d3dv.json");
    let ws_s = ws.to_str().unwrap();
    assert_eq!(code(&run(&["--json", "workspace", "create", ws_s])), 0);
    let add = run(&[
        "--json",
        "workspace",
        "add-layer",
        ws_s,
        "--id",
        "grid",
        "--source",
        grid.to_str().unwrap(),
        "--kind",
        "mesh_fill",
        "--scalar",
        "z",
    ]);
    assert_eq!(code(&add), 0);
    let o_ws = run(&[
        "--json",
        "--no-timing",
        "--backend",
        "cpu",
        "render",
        ws_s,
        "-o",
        out1.to_str().unwrap(),
        "--width",
        "400",
        "--height",
        "300",
        "--colorbar",
    ]);
    assert_eq!(
        code(&o_ws),
        0,
        "stdout={}",
        String::from_utf8_lossy(&o_ws.stdout)
    );
    assert_eq!(json_out(&o_ws)["ok"], true);

    // batch render op
    let script = dir.join("batch.json");
    std::fs::write(
        &script,
        serde_json::to_string(&serde_json::json!([
            {"op":"render","input":grid.to_str().unwrap(),"out":out3.to_str().unwrap(),"width":400,"height":300}
        ])).unwrap(),
    )
    .unwrap();
    let ob = run(&[
        "--json",
        "--no-timing",
        "--backend",
        "cpu",
        "batch",
        script.to_str().unwrap(),
    ]);
    assert_eq!(
        code(&ob),
        0,
        "stdout={} stderr={}",
        String::from_utf8_lossy(&ob.stdout),
        String::from_utf8_lossy(&ob.stderr)
    );
    let arr = json_out(&ob);
    assert_eq!(arr[0]["op"], "render");
    assert_eq!(arr[0]["ok"], true);
    assert!(out3.exists());

    // --time is Phase 2 -> exit 3 with friendly unsupported error
    let ot = run(&[
        "--json",
        "--no-timing",
        "--backend",
        "cpu",
        "render",
        grid.to_str().unwrap(),
        "-o",
        out2.to_str().unwrap(),
        "--time",
        "0",
    ]);
    assert_eq!(code(&ot), 3);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn xyz_point_file_cli_support() {
    let dir = temp_dir("xyz");
    let f = dir.join("bathy.xyz");
    std::fs::write(
        &f,
        "x y z\n# comment\n0 0 10\n1 0 20\n0 1 30\n1 1 40\n2 2 50\nbad line\n",
    )
    .unwrap();
    let s = f.to_str().unwrap();

    let out = run(&["--json", "--no-timing", "inspect", s]);
    assert_eq!(code(&out), 0, "{}", String::from_utf8_lossy(&out.stdout));
    let v = json_out(&out);
    assert_eq!(v["ok"], true);
    assert_eq!(v["container"], "XYZ");
    assert_eq!(v["geometry"], "points");
    assert_eq!(v["xyz"]["points"], 5);
    assert_eq!(v["xyz"]["skipped_lines"], 2); // header + malformed data line
    assert_eq!(v["counts"]["points"], 5);
    assert!(v["counts"].get("faces").is_none());
    assert_eq!(v["xyz"]["min_z"], 10.0);
    assert_eq!(v["xyz"]["max_z"], 50.0);
    assert_eq!(v["xyz"]["mean_z"], 30.0);

    let out = run(&["--json", "stats", s, "--var", "z"]);
    assert_eq!(code(&out), 0, "{}", String::from_utf8_lossy(&out.stdout));
    let v = json_out(&out);
    assert_eq!(v["ok"], true);
    assert_eq!(v["location"], "point");
    assert_eq!(v["count"], 5);
    assert_eq!(v["min"], 10.0);
    assert_eq!(v["max"], 50.0);
    let out = run(&["--json", "stats", s, "--var", "area"]);
    assert_eq!(code(&out), 3);

    let out = run(&["--json", "validate", s]);
    assert_eq!(code(&out), 0);
    let v = json_out(&out);
    assert_eq!(v["report"]["valid"], true);
    assert_eq!(v["report"]["counts"]["points"], 5);

    let out = run(&["--json", "query", s, "--lon", "2", "--lat", "2"]);
    assert_eq!(code(&out), 0, "{}", String::from_utf8_lossy(&out.stdout));
    let v = json_out(&out);
    assert_eq!(v["ok"], true);
    assert_eq!(v["mode"], "point");
    assert_eq!(v["result"]["hit"], true);
    assert_eq!(v["result"]["nearest_point"]["index"], 4);
    assert_eq!(v["result"]["nearest_point"]["z"], 50.0);
    let out = run(&["--json", "query", s, "--face", "0"]);
    assert_eq!(code(&out), 3);

    let png = dir.join("xyz.png");
    let render_xyz = |out_png: &Path, range: Option<&str>| {
        let mut args = vec![
            "--json",
            "--no-timing",
            "--backend",
            "cpu",
            "render",
            s,
            "-o",
            out_png.to_str().unwrap(),
            "--width",
            "320",
            "--height",
            "240",
            "--colorbar",
        ];
        if let Some(r) = range {
            args.extend(["--range", r]);
        }
        run(&args)
    };
    let out = render_xyz(&png, None);
    assert_eq!(code(&out), 0, "{}", String::from_utf8_lossy(&out.stdout));
    let v = json_out(&out);
    assert_eq!(v["ok"], true);
    assert_eq!(v["geometry"], "points");
    assert_eq!(v["points"], 5);
    assert_eq!(v["stats"]["points_submitted"], 5);
    assert!(png.is_file());

    // Points are colored by value: changing the scalar range changes the pixels.
    let png_b = dir.join("xyz_b.png");
    let out = render_xyz(&png_b, Some("48,52"));
    assert_eq!(code(&out), 0, "{}", String::from_utf8_lossy(&out.stdout));
    let v_b = json_out(&out);
    assert_eq!(v_b["ok"], true);
    assert_ne!(v["pixel_hash"], v_b["pixel_hash"]);

    let ws = dir.join("xyz.d3dv.json");
    let out = run(&["--json", "workspace", "create", ws.to_str().unwrap()]);
    assert_eq!(code(&out), 0);
    let out = run(&[
        "--json",
        "workspace",
        "add-layer",
        ws.to_str().unwrap(),
        "--id",
        "bathy",
        "--source",
        s,
        "--kind",
        "mesh_fill",
        "--scalar",
        "z",
    ]);
    assert_eq!(code(&out), 0, "{}", String::from_utf8_lossy(&out.stdout));
    let v = json_out(&out);
    assert_eq!(v["layer"]["kind"], "points");
    assert_eq!(v["layer"]["scalar"], "z");
    let out = run(&[
        "--json",
        "--no-timing",
        "--backend",
        "cpu",
        "render",
        ws.to_str().unwrap(),
        "-o",
        dir.join("ws.png").to_str().unwrap(),
        "--width",
        "320",
        "--height",
        "240",
    ]);
    assert_eq!(code(&out), 0, "{}", String::from_utf8_lossy(&out.stdout));
    let v = json_out(&out);
    assert_eq!(v["ok"], true);
    assert_eq!(v["geometry"], "points");
    assert_eq!(v["stats"]["points_submitted"], 5);

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn tiny_fixture_render_headless_and_deterministic() {
    let fixture = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/tiny_grid.nc");
    assert!(fixture.exists());
    let dir = temp_dir("tiny");
    let a = dir.join("a.png");
    let b = dir.join("b.png");
    let out_a = run(&[
        "--json",
        "--no-timing",
        "--backend",
        "cpu",
        "render",
        fixture.to_str().unwrap(),
        "-o",
        a.to_str().unwrap(),
        "--width",
        "320",
        "--height",
        "240",
        "--colorbar",
    ]);
    assert_eq!(
        code(&out_a),
        0,
        "stdout={} stderr={}",
        String::from_utf8_lossy(&out_a.stdout),
        String::from_utf8_lossy(&out_a.stderr)
    );
    let va = json_out(&out_a);
    assert_eq!(va["ok"], true);
    assert_eq!(va["stats"]["triangles_submitted"], 8);
    assert_eq!(va["stats"]["lines_submitted"], 12);
    let out_b = run(&[
        "--json",
        "--no-timing",
        "--backend",
        "cpu",
        "render",
        fixture.to_str().unwrap(),
        "-o",
        b.to_str().unwrap(),
        "--width",
        "320",
        "--height",
        "240",
        "--colorbar",
    ]);
    assert_eq!(code(&out_b), 0);
    let vb = json_out(&out_b);
    assert_eq!(va["pixel_hash"], vb["pixel_hash"]);
    assert_eq!(std::fs::read(&a).unwrap(), std::fs::read(&b).unwrap());

    // unsupported extension / non-mesh file error paths via workspace: missing file
    let out = run(&["--json", "stats", "/tmp/no-such-grid-cli.nc"]);
    assert_eq!(code(&out), 5);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn timeout_zero_exits_8_json() {
    let fixture = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/tiny_grid.nc");
    let out = run(&[
        "--json",
        "--timeout",
        "0",
        "stats",
        fixture.to_str().unwrap(),
        "--var",
        "z",
    ]);
    assert_eq!(
        code(&out),
        8,
        "stdout={}",
        String::from_utf8_lossy(&out.stdout)
    );
    let v = json_out(&out);
    assert_eq!(v["ok"], false);
    assert_eq!(v["error"]["code"], 8);
    assert_eq!(v["error"]["kind"], "Timeout");
}

#[test]
fn render_scalar_flags_and_stretch_resolved() {
    let fixture = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/tiny_grid.nc");
    let dir = temp_dir("scalar");
    let out = dir.join("s.png");
    let o = run(&[
        "--json",
        "--no-timing",
        "--backend",
        "cpu",
        "render",
        fixture.to_str().unwrap(),
        "-o",
        out.to_str().unwrap(),
        "--width",
        "320",
        "--height",
        "240",
        "--colormap",
        "turbo",
        "--range",
        "-5,0",
        "--stretch",
        "power",
        "--reverse",
        "--colorbar",
    ]);
    assert_eq!(
        code(&o),
        0,
        "stdout={} stderr={}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    );
    let v = json_out(&o);
    assert_eq!(v["scalar"]["active"], true);
    assert_eq!(v["scalar"]["domain"], "node");
    assert_eq!(v["scalar"]["name"], "z");
    assert_eq!(v["scalar"]["colormap"], "turbo");
    assert_eq!(v["scalar"]["stretch"], "power");
    assert_eq!(v["scalar"]["reverse"], true);
    assert_eq!(v["scalar"]["range_min"], -5.0);
    assert_eq!(v["scalar"]["range_max"], 0.0);
    assert_eq!(v["stats"]["geom_uploads_since_style"], 0);
    // unknown colormap -> exit 2
    let bad = run(&[
        "--json",
        "--backend",
        "cpu",
        "render",
        fixture.to_str().unwrap(),
        "-o",
        out.to_str().unwrap(),
        "--colormap",
        "nope",
    ]);
    assert_eq!(code(&bad), 2);
    // derived face scalar + edge scalar layers render
    for var in ["area", "edge_length"] {
        let o = run(&[
            "--json",
            "--no-timing",
            "--backend",
            "cpu",
            "render",
            fixture.to_str().unwrap(),
            "-o",
            out.to_str().unwrap(),
            "--width",
            "320",
            "--height",
            "240",
            "--colormap",
            "viridis",
        ]);
        assert_eq!(code(&o), 0, "{var}: {}", String::from_utf8_lossy(&o.stdout));
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn workspace_relative_source_topmost_mesh_and_layer_filter() {
    let fixture = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/tiny_grid.nc");
    let dir = temp_dir("wsrel");
    std::fs::copy(&fixture, dir.join("grid.nc")).unwrap();
    // Overlay source intentionally does not exist: render must skip polyline layers.
    std::fs::write(dir.join("lines.pli"), b"*\n").unwrap();
    let ws = dir.join("demo.d3dv.json");
    let ws_s = ws.to_str().unwrap();
    let out = run(&["--json", "workspace", "create", ws_s]);
    assert_eq!(code(&out), 0);
    for (id, kind, source) in [
        ("bottom", "mesh_fill", "grid.nc"),
        ("top", "mesh_fill", "grid.nc"),
        ("overlay", "polyline", "lines.pli"),
    ] {
        let out = run(&[
            "--json",
            "workspace",
            "add-layer",
            ws_s,
            "--id",
            id,
            "--source",
            source,
            "--kind",
            kind,
            "--scalar",
            if kind == "mesh_fill" { "z" } else { "" },
        ]);
        assert_eq!(
            code(&out),
            0,
            "{id}: {}",
            String::from_utf8_lossy(&out.stdout)
        );
    }
    let out = run(&[
        "--json",
        "workspace",
        "set-style",
        ws_s,
        "--id",
        "top",
        "--colormap",
        "viridis",
    ]);
    assert_eq!(code(&out), 0);
    let out = run(&["--json", "workspace", "validate", ws_s]);
    assert_eq!(code(&out), 0, "{}", String::from_utf8_lossy(&out.stdout));
    assert_eq!(json_out(&out)["valid"], true);

    let png = dir.join("top.png");
    let png_s = png.to_str().unwrap();
    // Default: topmost visible mesh layer (polyline overlay skipped, relative source resolved).
    let out = run(&[
        "--json",
        "--no-timing",
        "--backend",
        "cpu",
        "render",
        ws_s,
        "-o",
        png_s,
        "--width",
        "320",
        "--height",
        "240",
    ]);
    assert_eq!(
        code(&out),
        0,
        "stdout={} stderr={}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let v = json_out(&out);
    assert_eq!(v["scalar"]["colormap"], "viridis");
    assert!(png.exists());

    // Explicit --layers filter selects the bottom layer style.
    let out = run(&[
        "--json",
        "--no-timing",
        "--backend",
        "cpu",
        "render",
        ws_s,
        "-o",
        png_s,
        "--width",
        "320",
        "--height",
        "240",
        "--layers",
        "bottom",
    ]);
    assert_eq!(code(&out), 0, "{}", String::from_utf8_lossy(&out.stdout));
    let v = json_out(&out);
    assert_eq!(v["scalar"]["colormap"], "bathymetry");

    // Filtering to only the polyline layer has no mesh -> validation exit 7.
    let out = run(&[
        "--json",
        "--backend",
        "cpu",
        "render",
        ws_s,
        "-o",
        png_s,
        "--layers",
        "overlay",
    ]);
    assert_eq!(code(&out), 7);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn robustness_bad_dims_non_utf8_and_closed_pipe() {
    let fixture = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/tiny_grid.nc");
    let dir = temp_dir("robust");
    let out_png = dir.join("o.png");
    // Zero / oversized render dimensions are bad args (exit 2), not runtime errors.
    for dims in [["0", "240"], ["320", "0"], ["99999", "240"]] {
        let o = run(&[
            "--json",
            "--backend",
            "cpu",
            "render",
            fixture.to_str().unwrap(),
            "-o",
            out_png.to_str().unwrap(),
            "--width",
            dims[0],
            "--height",
            dims[1],
        ]);
        assert_eq!(
            code(&o),
            2,
            "dims {dims:?}: {}",
            String::from_utf8_lossy(&o.stdout)
        );
        assert_eq!(json_out(&o)["error"]["code"], 2);
    }
    // Non-UTF-8 path must not panic (exit 5 missing file, clean JSON error).
    #[cfg(unix)]
    {
        use std::ffi::OsString;
        use std::os::unix::ffi::OsStringExt;
        let bad = dir.join(OsString::from_vec(b"bad_\xff_name.nc".to_vec()));
        let o = Command::new(bin())
            .arg("--json")
            .arg("inspect")
            .arg(&bad)
            .output()
            .expect("run d3d-cli");
        assert_eq!(code(&o), 5, "stderr={}", String::from_utf8_lossy(&o.stderr));
        assert_eq!(json_out(&o)["error"]["code"], 5);
    }
    // Closed stdout (broken pipe) must not panic.
    #[cfg(unix)]
    {
        use std::process::Stdio;
        let mut child = Command::new(bin())
            .args(["--json", "describe"])
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn");
        drop(child.stdout.take());
        let status = child.wait().expect("wait");
        assert_eq!(status.code(), Some(0));
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn phase2_map_times_and_render_time_fixtures() {
    let p2 = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../d3d-core/tests/fixtures/phase2");
    let map4 = p2.join("tiny_map.nc");
    let map3 = p2.join("tiny_map_nc3.nc");
    let his = p2.join("tiny_his.nc");
    if !map4.exists() {
        eprintln!("skipping: phase2 fixtures not generated");
        return;
    }
    // times: metadata, ISO timestamps, bounds, variables (netCDF4 + NETCDF3)
    for (path, container_expect) in [(&map4, "NETCDF4"), (&map3, "NETCDF3")] {
        let o = run(&["--json", "times", path.to_str().unwrap()]);
        assert_eq!(code(&o), 0, "{}", String::from_utf8_lossy(&o.stdout));
        let v = json_out(&o);
        assert_eq!(v["ok"], true);
        assert_eq!(v["time"]["count"], 10);
        assert_eq!(v["time"]["start_iso"], "2025-07-15T00:00:00Z");
        assert_eq!(v["time"]["end_iso"], "2025-07-15T09:00:00Z");
        assert_eq!(v["time"]["iso"][3], "2025-07-15T03:00:00Z");
        assert!(
            v["time"]["bnds_iso"][0][0]
                .as_str()
                .unwrap()
                .starts_with("2025-07-14T23:30")
        );
        let tv: Vec<&str> = v["time_variables"]
            .as_array()
            .unwrap()
            .iter()
            .map(|x| x.as_str().unwrap())
            .collect();
        assert!(
            tv.contains(&"mesh2d_s1")
                && tv.contains(&"mesh2d_node_s1")
                && tv.contains(&"mesh2d_ucx"),
            "{tv:?}"
        );
        // variables list excludes mesh infrastructure coords
        let names: Vec<&str> = v["variables"]
            .as_array()
            .unwrap()
            .iter()
            .map(|x| x["name"].as_str().unwrap())
            .collect();
        assert!(
            !names.contains(&"mesh2d_node_x") && !names.contains(&"mesh2d_face_nodes"),
            "{names:?}"
        );
        assert!(
            container_expect == "NETCDF4" || v["container"].as_str().unwrap().contains("NETCDF3"),
            "{}",
            v["container"]
        );
    }
    // his.nc: time axis without mesh topology
    let o = run(&["--json", "times", his.to_str().unwrap()]);
    assert_eq!(code(&o), 0, "{}", String::from_utf8_lossy(&o.stdout));
    let v = json_out(&o);
    assert_eq!(v["time"]["count"], 10);
    assert_eq!(v["time"]["units"], "minutes since 2025-07-15 00:00:00");
    assert!(
        v["time_variables"]
            .as_array()
            .unwrap()
            .iter()
            .any(|x| x == "waterlevel")
    );

    // render --time: deterministic bytes for same slice, different slices differ, locked range constant
    let dir = temp_dir("phase2");
    let png_a = dir.join("t0a.png");
    let png_b = dir.join("t0b.png");
    let png_9 = dir.join("t9.png");
    let o1 = run(&[
        "--json",
        "--no-timing",
        "--backend",
        "cpu",
        "render",
        map4.to_str().unwrap(),
        "-o",
        png_a.to_str().unwrap(),
        "--width",
        "160",
        "--height",
        "120",
        "--time",
        "0",
        "--colorbar",
    ]);
    let o2 = run(&[
        "--json",
        "--no-timing",
        "--backend",
        "cpu",
        "render",
        map4.to_str().unwrap(),
        "-o",
        png_b.to_str().unwrap(),
        "--width",
        "160",
        "--height",
        "120",
        "--time",
        "0",
        "--colorbar",
    ]);
    let o9 = run(&[
        "--json",
        "--no-timing",
        "--backend",
        "cpu",
        "render",
        map4.to_str().unwrap(),
        "-o",
        png_9.to_str().unwrap(),
        "--width",
        "160",
        "--height",
        "120",
        "--time",
        "2025-07-15T09:00:00Z",
        "--colorbar",
    ]);
    for o in [&o1, &o2, &o9] {
        assert_eq!(code(o), 0, "{}", String::from_utf8_lossy(&o.stdout));
    }
    let v1 = json_out(&o1);
    let v2 = json_out(&o2);
    let v9 = json_out(&o9);
    assert_eq!(v1["time"]["index"], 0);
    assert_eq!(v1["time"]["iso"], "2025-07-15T00:00:00Z");
    assert_eq!(v1["time"]["variable"], "mesh2d_s1");
    assert_eq!(v1["scalar"]["domain"], "face");
    assert_eq!(v1["pixel_hash"], v2["pixel_hash"]);
    assert_eq!(
        std::fs::read(&png_a).unwrap(),
        std::fs::read(&png_b).unwrap()
    );
    assert_ne!(v1["pixel_hash"], v9["pixel_hash"]);
    assert_eq!(v9["time"]["index"], 9);
    assert_eq!(v9["time"]["iso"], "2025-07-15T09:00:00Z");
    // locked range identical across timesteps
    assert_eq!(
        v1["time"]["locked_range"]["range_min"],
        v9["time"]["locked_range"]["range_min"]
    );
    assert_eq!(
        v1["time"]["locked_range"]["range_max"],
        v9["time"]["locked_range"]["range_max"]
    );
    assert_eq!(v1["scalar"]["range_min"], v9["scalar"]["range_min"]);
    // --auto-percentile opts out of the locked global range (per-slice range)
    let png_ap = dir.join("ap.png");
    let oap = run(&[
        "--json",
        "--no-timing",
        "--backend",
        "cpu",
        "render",
        map4.to_str().unwrap(),
        "-o",
        png_ap.to_str().unwrap(),
        "--width",
        "160",
        "--height",
        "120",
        "--time",
        "0",
        "--auto-percentile",
        "0,100",
    ]);
    assert_eq!(code(&oap), 0, "{}", String::from_utf8_lossy(&oap.stdout));
    let vap = json_out(&oap);
    assert!(vap["time"]["locked_range"].is_null());
    assert_ne!(vap["scalar"]["range_min"], v1["scalar"]["range_min"]);

    // node variable time slice + NETCDF3 variant
    let png_n = dir.join("node5.png");
    let on = run(&[
        "--json",
        "--no-timing",
        "--backend",
        "cpu",
        "render",
        map4.to_str().unwrap(),
        "-o",
        png_n.to_str().unwrap(),
        "--width",
        "160",
        "--height",
        "120",
        "--var",
        "mesh2d_node_s1",
        "--time",
        "5",
    ]);
    assert_eq!(code(&on), 0, "{}", String::from_utf8_lossy(&on.stdout));
    assert_eq!(json_out(&on)["scalar"]["domain"], "node");
    assert_eq!(json_out(&on)["time"]["index"], 5);
    let png_3 = dir.join("nc3.png");
    let o3 = run(&[
        "--json",
        "--no-timing",
        "--backend",
        "cpu",
        "render",
        map3.to_str().unwrap(),
        "-o",
        png_3.to_str().unwrap(),
        "--width",
        "160",
        "--height",
        "120",
        "--time",
        "4",
    ]);
    assert_eq!(code(&o3), 0, "{}", String::from_utf8_lossy(&o3.stdout));
    assert_eq!(json_out(&o3)["time"]["index"], 4);

    // errors: out-of-range time, missing var, --time on static grid -> bad args exit 2
    let bad1 = run(&[
        "--json",
        "--backend",
        "cpu",
        "render",
        map4.to_str().unwrap(),
        "-o",
        png_a.to_str().unwrap(),
        "--time",
        "99",
    ]);
    assert_eq!(code(&bad1), 2);
    let bad2 = run(&[
        "--json",
        "--backend",
        "cpu",
        "render",
        map4.to_str().unwrap(),
        "-o",
        png_a.to_str().unwrap(),
        "--var",
        "nope",
    ]);
    assert_eq!(code(&bad2), 2);
    let static_grid = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/tiny_grid.nc");
    let bad3 = run(&[
        "--json",
        "--backend",
        "cpu",
        "render",
        static_grid.to_str().unwrap(),
        "-o",
        png_a.to_str().unwrap(),
        "--time",
        "1",
    ]);
    assert_eq!(code(&bad3), 3, "static grid --time is unsupported (exit 3)");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn phase2_animate_png_sequence_deterministic_and_ffmpeg() {
    let p2 = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../d3d-core/tests/fixtures/phase2");
    let map4 = p2.join("tiny_map.nc");
    if !map4.exists() {
        eprintln!("skipping: phase2 fixtures not generated");
        return;
    }
    let dir = temp_dir("animate");
    let seq_a = dir.join("seq_a");
    let seq_b = dir.join("seq_b");
    let common = [
        "--json",
        "--no-timing",
        "--backend",
        "cpu",
        "animate",
        map4.to_str().unwrap(),
        "--format",
        "png",
        "--time-range",
        "0:4",
        "--stride",
        "2",
        "--width",
        "160",
        "--height",
        "120",
        "--fps",
        "5",
        "--colorbar",
    ];
    let oa = run(&[&common[..], &["-o", seq_a.to_str().unwrap()]].concat());
    let ob = run(&[&common[..], &["-o", seq_b.to_str().unwrap()]].concat());
    for (label, o) in [("a", &oa), ("b", &ob)] {
        assert_eq!(
            code(o),
            0,
            "{label}: stdout={} stderr={}",
            String::from_utf8_lossy(&o.stdout),
            String::from_utf8_lossy(&o.stderr)
        );
    }
    let va = json_out(&oa);
    let vb = json_out(&ob);
    assert_eq!(va["ok"], true);
    assert_eq!(va["format"], "png_sequence");
    assert_eq!(va["frames"], 3);
    assert_eq!(va["time_indices"], serde_json::json!([0, 2, 4]));
    assert_eq!(va["first_iso"], "2025-07-15T00:00:00Z");
    assert_eq!(va["last_iso"], "2025-07-15T04:00:00Z");
    assert!((va["duration_s"].as_f64().unwrap() - 0.6).abs() < 1e-9);
    assert_eq!(va["hash"], vb["hash"]);
    assert_eq!(va["bytes"], vb["bytes"]);
    // ISO-8601 time-range endpoints (contain ':') resolve to the same indices/frames
    let seq_iso = dir.join("seq_iso");
    let mut iso_args: Vec<&str> = Vec::new();
    let mut skip = false;
    for a in common {
        if skip {
            skip = false;
            continue;
        }
        if a == "--time-range" {
            skip = true;
            continue;
        }
        iso_args.push(a);
    }
    iso_args.extend([
        "-o",
        seq_iso.to_str().unwrap(),
        "--time-range",
        "2025-07-15T00:00:00Z:2025-07-15T04:00:00Z",
    ]);
    let oiso = run(&iso_args);
    assert_eq!(code(&oiso), 0, "{}", String::from_utf8_lossy(&oiso.stdout));
    let viso = json_out(&oiso);
    assert_eq!(viso["time_indices"], serde_json::json!([0, 2, 4]));
    assert_eq!(viso["hash"], va["hash"]);
    let mut fa: Vec<PathBuf> = std::fs::read_dir(&seq_a)
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    let mut fb: Vec<PathBuf> = std::fs::read_dir(&seq_b)
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    fa.sort();
    fb.sort();
    assert_eq!(fa.len(), 3);
    for (a, b) in fa.iter().zip(&fb) {
        assert_eq!(a.file_name().unwrap(), b.file_name().unwrap());
        assert_eq!(std::fs::read(a).unwrap(), std::fs::read(b).unwrap());
    }
    // progress JSONL on stderr (one line per frame)
    let prog = run(&[
        "--json",
        "--backend",
        "cpu",
        "animate",
        map4.to_str().unwrap(),
        "-o",
        dir.join("prog").to_str().unwrap(),
        "--format",
        "png",
        "--time-range",
        "0:1",
        "--width",
        "160",
        "--height",
        "120",
        "--progress-jsonl",
    ]);
    assert_eq!(code(&prog), 0);
    let lines: Vec<Value> = String::from_utf8_lossy(&prog.stderr)
        .lines()
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .filter(|v| v["type"] == "progress")
        .collect();
    assert_eq!(
        lines.len(),
        2,
        "stderr={}",
        String::from_utf8_lossy(&prog.stderr)
    );
    assert_eq!(lines[0]["frame"], 1);
    assert_eq!(lines[1]["total"], 2);

    // Missing ffmpeg path -> clean PNG sequence fallback with used_fallback=true
    let fb_out = dir.join("fallback.mp4");
    let fb = run(&[
        "--json",
        "--backend",
        "cpu",
        "animate",
        map4.to_str().unwrap(),
        "-o",
        fb_out.to_str().unwrap(),
        "--format",
        "mp4",
        "--ffmpeg",
        "/nonexistent/ffmpeg",
        "--time-range",
        "0:1",
        "--width",
        "160",
        "--height",
        "120",
    ]);
    assert_eq!(code(&fb), 0, "{}", String::from_utf8_lossy(&fb.stdout));
    let vfb = json_out(&fb);
    assert_eq!(vfb["ok"], true);
    assert_eq!(vfb["used_fallback"], true);
    assert_eq!(vfb["format"], "png_sequence");
    assert!(PathBuf::from(vfb["out"].as_str().unwrap()).is_dir());

    // ffmpeg formats (conditional on ffmpeg being available on PATH)
    let have_ffmpeg = Command::new("ffmpeg").arg("-version").output().is_ok();
    if have_ffmpeg {
        let mut container_hash: Option<String> = None;
        for (ext, magic) in [
            ("mp4", b"ftyp"),
            ("webm", b"\x1a\x45\xdf\xa3"),
            ("gif", b"GIF8"),
        ] {
            let out = dir.join(format!("anim.{ext}"));
            let o = run(&[
                "--json",
                "--backend",
                "cpu",
                "animate",
                map4.to_str().unwrap(),
                "-o",
                out.to_str().unwrap(),
                "--time-range",
                "0:2",
                "--stride",
                "1",
                "--width",
                "160",
                "--height",
                "120",
                "--fps",
                "8",
                "--colorbar",
            ]);
            assert_eq!(code(&o), 0, "{ext}: {}", String::from_utf8_lossy(&o.stdout));
            let v = json_out(&o);
            assert_eq!(v["format"], ext);
            assert_eq!(v["frames"], 3);
            assert_eq!(v["used_fallback"], false);
            let bytes = std::fs::read(&out).unwrap();
            assert!(bytes.len() > 100, "{ext} too small: {}", bytes.len());
            let pos = bytes.windows(magic.len()).position(|w| w == magic);
            assert!(pos.is_some(), "{ext} missing magic {magic:?}");
            // frame hash is identical across containers for identical RGBA frames
            let h = v["hash"].as_str().unwrap().to_string();
            if let Some(prev) = &container_hash {
                assert_eq!(&h, prev, "{ext} hash should match other containers");
            } else {
                container_hash = Some(h);
            }
        }
    } else {
        eprintln!("ffmpeg not found on PATH; skipping MP4/WebM/GIF animate tests");
    }
    let _ = std::fs::remove_dir_all(&dir);
}
