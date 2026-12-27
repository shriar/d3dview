//! M1 reader parity + synthetic format-variant tests.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Instant;

use d3d_core::geo::{derive_scalars, edge_lengths, face_areas, quantile_stats_slice};
use d3d_core::mesh::VariableClass;
use d3d_core::pli::read_pli;
use d3d_core::ugrid::{inspect_dataset, read_ugrid};
use d3d_core::{Crs, D3dError, ReadOptions};
use serde_json::Value;

fn fixtures_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures")
}

fn thesis_dir() -> Option<PathBuf> {
    if let Ok(p) = std::env::var("D3D_THESIS_DATA") {
        let p = PathBuf::from(p);
        return p.exists().then_some(p);
    }
    let p = PathBuf::from("/mnt/Job/Extra/002 - Research - focus/003 - MSc_Thesis");
    p.exists().then_some(p)
}

fn grid_paths() -> Option<[(&'static str, PathBuf); 3]> {
    let t = thesis_dir()?;
    Some([
        (
            "test_water",
            t.join("023 - Grid/test_grid_output/test_water_grid_net.nc"),
        ),
        (
            "whole_bob_v4",
            t.join("013 - Grid_auto_builder/Whole_BoB_v4_grid_output/Whole_BoB_v4_net.nc"),
        ),
        (
            "whole_bob_v5",
            t.join("013 - Grid_auto_builder/Whole_BoB_v5_grid_output/Whole_BoB_v5_net.nc"),
        ),
    ])
}

fn rel_close(a: f64, b: f64, tol: f64) -> bool {
    if a == b {
        return true;
    }
    (a - b).abs() <= tol * a.abs().max(b.abs()).max(1e-30)
}

fn check_common(key: &str, _path: &Path, fixture: &Value, mesh: &d3d_core::Mesh) {
    assert_eq!(
        mesh.node_count() as u64,
        fixture["n_nodes"].as_u64().unwrap(),
        "{key} nodes"
    );
    assert_eq!(
        mesh.face_count() as u64,
        fixture["n_faces"].as_u64().unwrap(),
        "{key} faces"
    );
    assert_eq!(
        mesh.edge_count() as u64,
        fixture["n_edges"].as_u64().unwrap(),
        "{key} edges"
    );

    let mut hist: BTreeMap<String, u64> = BTreeMap::new();
    for f in 0..mesh.face_count() {
        let n = mesh.face(f).len();
        *hist.entry(n.to_string()).or_default() += 1;
    }
    let expected_hist: BTreeMap<String, u64> = fixture["face_size_histogram"]
        .as_object()
        .unwrap()
        .iter()
        .map(|(k, v)| (k.clone(), v.as_u64().unwrap()))
        .collect();
    assert_eq!(hist, expected_hist, "{key} face size histogram");

    // CRS
    let expected_epsg = fixture["crs_epsg"].as_u64().map(|v| v as u32);
    assert!(
        matches!(mesh.crs, Crs::Geographic { .. }),
        "{key} crs geographic"
    );
    assert_eq!(mesh.crs.epsg(), expected_epsg, "{key} epsg");

    // z
    let zfx = &fixture["z"];
    if zfx.is_null() {
        assert!(mesh.node_z.is_none(), "{key} expected no z variable");
    } else {
        let valid_expected = zfx["valid"].as_u64().unwrap() as usize;
        let missing_expected = zfx["missing"].as_u64().unwrap() as usize;
        let z = mesh.node_z.as_ref().expect("z present");
        assert_eq!(z.len(), mesh.node_count());
        assert_eq!(
            mesh.node_z_missing, missing_expected,
            "{key} z missing count"
        );
        if valid_expected == 0 {
            assert!(z.iter().all(|v| v.is_nan()), "{key} z should be all NaN");
        } else {
            let finite: Vec<f64> = z.iter().copied().filter(|v| v.is_finite()).collect();
            assert_eq!(finite.len(), valid_expected, "{key} z valid count");
            let stats = quantile_stats_slice(&finite);
            assert!(
                rel_close(stats.min, zfx["min"].as_f64().unwrap(), 1e-9),
                "{key} z min"
            );
            assert!(
                rel_close(stats.max, zfx["max"].as_f64().unwrap(), 1e-9),
                "{key} z max"
            );
            assert!(
                rel_close(stats.mean, zfx["mean"].as_f64().unwrap(), 1e-9),
                "{key} z mean"
            );
            assert!(
                rel_close(stats.median, zfx["median"].as_f64().unwrap(), 1e-9),
                "{key} z median"
            );
        }
    }
}

#[test]
fn real_grids_parity_vs_xarray_pyproj_fixtures() {
    let Some(grids) = grid_paths() else {
        eprintln!("skipping real-grid parity: thesis data directory not present (CI)");
        return;
    };
    let fixtures = fixtures_dir();
    for (key, path) in grids {
        assert!(path.exists(), "missing grid {}", path.display());
        let fixture: Value = serde_json::from_str(
            &std::fs::read_to_string(fixtures.join(format!("{key}.json"))).unwrap(),
        )
        .unwrap();
        let mesh = read_ugrid(&path, &ReadOptions::default()).expect("read grid");
        check_common(key, &path, &fixture, &mesh);

        // inspect_dataset classification + names
        let info = inspect_dataset(&path).expect("inspect");
        assert_eq!(
            info.container,
            fixture["container"].as_str().unwrap(),
            "{key} container"
        );
        assert_eq!(info.node_x_variable, fixture["node_x"].as_str().unwrap());
        assert_eq!(info.node_y_variable, fixture["node_y"].as_str().unwrap());
        assert_eq!(
            info.face_nodes_variable,
            fixture["face_nodes"].as_str().unwrap()
        );
        assert_eq!(
            info.edge_nodes_variable.as_deref(),
            fixture["edge_nodes"].as_str()
        );
        assert_eq!(info.node_z_variable.as_deref(), fixture["node_z"].as_str());
        let classes: BTreeMap<String, VariableClass> = info
            .variables
            .iter()
            .map(|v| (v.name.clone(), v.classification))
            .collect();
        let expected_classes = fixture["variable_class"].as_object().unwrap();
        assert_eq!(
            classes.len(),
            expected_classes.len(),
            "{key} variable count"
        );
        for (name, expected) in expected_classes {
            let got = classes
                .get(name)
                .unwrap_or_else(|| panic!("{key} missing var {name}"));
            let exp = match expected.as_str().unwrap() {
                "data" => VariableClass::Data,
                "aux" => VariableClass::Aux,
                "index" => VariableClass::Index,
                "grid_mapping" => VariableClass::GridMapping,
                other => panic!("unknown class {other}"),
            };
            assert_eq!(*got, exp, "{key} class of {name}");
        }

        // Full geodesic metrics for the two smaller grids in default tests; the 1M-face grid
        // metrics are verified in `real_grids_heavy_metrics` (run with --ignored locally).
        if key != "test_water" {
            let derived = derive_scalars(&mesh, None).expect("derive scalars");
            assert_eq!(
                derived.edge_length.location,
                d3d_core::geo::ScalarLocation::Edge
            );
            assert_eq!(
                derived.face_area.location,
                d3d_core::geo::ScalarLocation::Face
            );
            let es = quantile_stats_slice(&derived.edge_length.values);
            let efx = &fixture["edge_length"];
            assert!(
                rel_close(es.min, efx["min"].as_f64().unwrap(), 1e-6),
                "{key} e min"
            );
            assert!(
                rel_close(es.mean, efx["mean"].as_f64().unwrap(), 1e-6),
                "{key} e mean"
            );
            assert!(
                rel_close(es.median, efx["median"].as_f64().unwrap(), 1e-6),
                "{key} e median"
            );
            assert!(
                rel_close(es.p95, efx["p95"].as_f64().unwrap(), 1e-6),
                "{key} e p95"
            );
            assert!(
                rel_close(es.max, efx["max"].as_f64().unwrap(), 1e-6),
                "{key} e max"
            );
            let fa = quantile_stats_slice(&derived.face_area.values);
            let afx = &fixture["face_area"];
            let sum: f64 = derived.face_area.values.iter().sum();
            assert!(
                rel_close(sum, afx["sum"].as_f64().unwrap(), 1e-6),
                "{key} area sum"
            );
            assert!(
                rel_close(fa.min, afx["min"].as_f64().unwrap(), 1e-6),
                "{key} area min"
            );
            assert!(
                rel_close(fa.median, afx["median"].as_f64().unwrap(), 1e-6),
                "{key} area med"
            );
            assert!(
                rel_close(fa.max, afx["max"].as_f64().unwrap(), 1e-6),
                "{key} area max"
            );
        }
    }
}

#[test]
#[ignore = "heavy: full geodesic metrics on the 1M-cell grid (run with --ignored --release)"]
fn real_grids_heavy_metrics() {
    let Some(grids) = grid_paths() else {
        eprintln!("skipping heavy metrics: thesis data absent");
        return;
    };
    let fixture: Value = serde_json::from_str(
        &std::fs::read_to_string(fixtures_dir().join("test_water.json")).unwrap(),
    )
    .unwrap();
    let path = &grids[0].1;
    let mesh = read_ugrid(path, &ReadOptions::default()).unwrap();
    let t0 = Instant::now();
    let lens = edge_lengths(&mesh, None).unwrap();
    let e_secs = t0.elapsed().as_secs_f64();
    let t1 = Instant::now();
    let areas = face_areas(&mesh, None).unwrap();
    let a_secs = t1.elapsed().as_secs_f64();
    eprintln!("heavy metrics: edges {e_secs:.2}s, faces {a_secs:.2}s");
    let es = quantile_stats_slice(&lens);
    let efx = &fixture["edge_length"];
    for (got, key) in [
        (es.min, "min"),
        (es.mean, "mean"),
        (es.median, "median"),
        (es.p95, "p95"),
        (es.max, "max"),
    ] {
        assert!(
            rel_close(got, efx[key].as_f64().unwrap(), 1e-6),
            "edge {key}: {got}"
        );
    }
    let afx = &fixture["face_area"];
    let sum: f64 = areas.iter().sum();
    assert!(
        rel_close(sum, afx["sum"].as_f64().unwrap(), 1e-6),
        "area sum {sum}"
    );
    let fa = quantile_stats_slice(&areas);
    assert!(rel_close(fa.median, afx["median"].as_f64().unwrap(), 1e-6));
}

#[test]
fn metadata_only_read_is_fast() {
    let Some(grids) = grid_paths() else {
        return;
    };
    let path = &grids[0].1; // 99 MB NETCDF4 grid
    let _ = inspect_dataset(path).expect("warm inspect");
    let t0 = Instant::now();
    let info = inspect_dataset(path).expect("inspect");
    let ms = t0.elapsed().as_secs_f64() * 1000.0;
    eprintln!(
        "inspect_dataset 99MB grid: {ms:.2} ms, vars={}",
        info.variables.len()
    );
    assert!(
        ms < 50.0,
        "metadata-only inspect took {ms:.2} ms (>= 50 ms)"
    );
}

#[test]
fn pli_fixtures_multiblock_and_crlf() {
    let dir = fixtures_dir();
    let v4 = read_pli(&dir.join("whole_bob_v4.pli")).expect("v4 pli");
    assert_eq!(v4.polylines.len(), 1);
    assert_eq!(v4.polylines[0].name, "Whole_BoB_v4_bnd1");
    assert_eq!(v4.polylines[0].points.len(), 617);
    assert_eq!(v4.polylines[0].columns, 2);

    let v5 = read_pli(&dir.join("whole_bob_v5.pli")).expect("v5 pli");
    assert_eq!(v5.polylines.len(), 2);
    assert_eq!(v5.polylines[0].name, "Whole_BoB_v5_bnd1");
    assert_eq!(v5.polylines[0].points.len(), 439);
    assert_eq!(v5.polylines[1].name, "Whole_BoB_v5_bnd2");
    assert_eq!(v5.polylines[1].points.len(), 56);
    assert_eq!(
        v5.polylines.iter().map(|p| p.points.len()).sum::<usize>(),
        495
    );
    // CRLF fixture copy verified by checking raw bytes.
    let raw = std::fs::read(dir.join("whole_bob_v5.pli")).unwrap();
    assert!(raw.windows(2).any(|w| w == b"\r\n"));
}

// ---------------------------------------------------------------------------
// Synthetic NetCDF fixtures (generated in Rust via libnetcdf, no Python needed)
// ---------------------------------------------------------------------------

struct TempDir(PathBuf);
impl TempDir {
    fn new(tag: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("d3d-m1-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }
    fn file(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
}
impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn add_string_attr(var: &mut netcdf::VariableMut<'_>, name: &str, value: &str) {
    var.put_attribute(name, value).unwrap();
}

#[test]
fn synthetic_netcdf3_zero_based_float_connectivity_nan_fill_missing_edges_z()
-> Result<(), Box<dyn std::error::Error>> {
    let tmp = TempDir::new("nc3");
    let path = tmp.file("zero_based.nc");
    // Phase 1: define dims/vars/attributes while in define mode.
    {
        let mut f = netcdf::create_with(&path, netcdf::Options::empty())?;
        f.add_dimension("nmesh2d_node", 5)?;
        f.add_dimension("nmesh2d_face", 2)?;
        f.add_dimension("max_nmesh2d_face_nodes", 4)?;
        {
            let mut v = f.add_variable::<f64>("mesh2d_node_x", &["nmesh2d_node"])?;
            add_string_attr(&mut v, "standard_name", "longitude");
            add_string_attr(&mut v, "units", "degrees_east");
        }
        {
            let mut v = f.add_variable::<f64>("mesh2d_node_y", &["nmesh2d_node"])?;
            add_string_attr(&mut v, "standard_name", "latitude");
            add_string_attr(&mut v, "units", "degrees_north");
        }
        {
            let mut v = f.add_variable::<f64>(
                "mesh2d_face_nodes",
                &["nmesh2d_face", "max_nmesh2d_face_nodes"],
            )?;
            add_string_attr(&mut v, "cf_role", "face_node_connectivity");
            v.put_attribute("start_index", 0i32)?;
            v.put_attribute("_FillValue", f64::NAN)?;
        }
        {
            let mut m = f.add_variable::<i32>("mesh2d", &[])?;
            add_string_attr(&mut m, "cf_role", "mesh_topology");
            add_string_attr(&mut m, "node_coordinates", "mesh2d_node_x mesh2d_node_y");
            add_string_attr(&mut m, "face_node_connectivity", "mesh2d_face_nodes");
        }
        f.close()?;
    }
    // Phase 2: write data (data mode).
    {
        let mut f = netcdf::append(&path)?;
        f.variable_mut("mesh2d_node_x")
            .unwrap()
            .put_values(&[0.0, 1.0, 1.0, 0.0, 2.0], ..)?;
        f.variable_mut("mesh2d_node_y")
            .unwrap()
            .put_values(&[0.0, 0.0, 1.0, 1.0, 0.0], ..)?;
        // float64 connectivity, 0-based, NaN padding in the triangle row (mixed tri + quad)
        f.variable_mut("mesh2d_face_nodes")
            .unwrap()
            .put_values(&[0.0, 1.0, 2.0, 3.0, 1.0, 4.0, 2.0, f64::NAN], ..)?;
        f.close()?;
    }
    let mesh = read_ugrid(&path, &ReadOptions::default())?;
    assert_eq!(mesh.node_count(), 5);
    assert_eq!(mesh.face_count(), 2);
    assert_eq!(mesh.face(0).len(), 4);
    assert_eq!(mesh.face(1), &[1, 4, 2]);
    assert!(mesh.node_z.is_none());
    assert_eq!(mesh.edge_count(), 6); // derived: quad 4 + triangle 2 new edges
    assert!(mesh.crs.is_geographic());
    assert!(mesh.time_axis.is_none());
    // progress events + metadata classification
    let events = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let ev2 = events.clone();
    let opts = ReadOptions::new().with_progress(move |ev| ev2.lock().unwrap().push(ev.stage));
    let _m = read_ugrid(&path, &opts)?;
    let stages = events.lock().unwrap().clone();
    assert!(stages.iter().any(|s| s == "faces"), "stages: {stages:?}");
    assert!(stages.iter().any(|s| s == "edges"), "stages: {stages:?}");
    assert_eq!(stages.last().map(String::as_str), Some("done"));
    Ok(())
}

#[test]
fn synthetic_netcdf4_start1_fill_999_mixed_with_z_and_edges()
-> Result<(), Box<dyn std::error::Error>> {
    let tmp = TempDir::new("nc4");
    let path = tmp.file("start1.nc");
    {
        let mut f = netcdf::create_with(&path, netcdf::Options::NETCDF4)?;
        f.add_dimension("nmesh2d_node", 4)?;
        f.add_dimension("nmesh2d_face", 1)?;
        f.add_dimension("max_nmesh2d_face_nodes", 4)?;
        f.add_dimension("nmesh2d_edge", 5)?;
        f.add_dimension("Two", 2)?;
        {
            let mut v = f.add_variable::<f64>("mesh2d_node_x", &["nmesh2d_node"])?;
            add_string_attr(&mut v, "standard_name", "longitude");
        }
        {
            let mut v = f.add_variable::<f64>("mesh2d_node_y", &["nmesh2d_node"])?;
            add_string_attr(&mut v, "standard_name", "latitude");
        }
        {
            let mut v = f.add_variable::<f64>("mesh2d_node_z", &["nmesh2d_node"])?;
            v.put_attribute("_FillValue", 1e20f64)?;
            add_string_attr(&mut v, "units", "m");
        }
        {
            let mut v = f.add_variable::<i32>(
                "mesh2d_face_nodes",
                &["nmesh2d_face", "max_nmesh2d_face_nodes"],
            )?;
            add_string_attr(&mut v, "cf_role", "face_node_connectivity");
            v.put_attribute("start_index", 1i32)?;
            v.put_attribute("_FillValue", -999i32)?;
        }
        {
            let mut v = f.add_variable::<i32>("mesh2d_edge_nodes", &["nmesh2d_edge", "Two"])?;
            add_string_attr(&mut v, "cf_role", "edge_node_connectivity");
            v.put_attribute("start_index", 1i32)?;
            v.put_attribute("_FillValue", -999i32)?;
        }
        {
            let mut c = f.add_variable::<i32>("mesh2d_crs", &[])?;
            c.put_attribute("epsg", 4326i32)?;
            add_string_attr(&mut c, "grid_mapping_name", "latitude_longitude");
        }
        {
            let mut m = f.add_variable::<i32>("mesh2d", &[])?;
            add_string_attr(&mut m, "cf_role", "mesh_topology");
            add_string_attr(&mut m, "node_coordinates", "mesh2d_node_x mesh2d_node_y");
            add_string_attr(&mut m, "face_node_connectivity", "mesh2d_face_nodes");
            add_string_attr(&mut m, "edge_node_connectivity", "mesh2d_edge_nodes");
        }
        f.close()?;
    }
    {
        let mut f = netcdf::append(&path)?;
        f.variable_mut("mesh2d_node_x")
            .unwrap()
            .put_values(&[89.0, 89.01, 89.01, 89.0], ..)?;
        f.variable_mut("mesh2d_node_y")
            .unwrap()
            .put_values(&[22.0, 22.0, 22.01, 22.01], ..)?;
        f.variable_mut("mesh2d_node_z")
            .unwrap()
            .put_values(&[1.5, 1e20, -2.0, f64::NAN], ..)?;
        f.variable_mut("mesh2d_face_nodes")
            .unwrap()
            .put_values(&[1, 2, 3, 4], ..)?;
        // row 5 is a fill pair that must be skipped
        f.variable_mut("mesh2d_edge_nodes")
            .unwrap()
            .put_values(&[1, 2, 2, 3, 3, 4, 4, 1, -999, -999], ..)?;
        f.close()?;
    }
    let mesh = read_ugrid(&path, &ReadOptions::default())?;
    assert_eq!(mesh.face_count(), 1);
    assert_eq!(mesh.face(0), &[0, 1, 2, 3]);
    assert_eq!(mesh.edge_count(), 4, "fill edge pair skipped");
    let z = mesh.node_z.as_ref().unwrap();
    assert_eq!(z[0], 1.5);
    assert!(z[1].is_nan(), "1e20 fill -> NaN");
    assert_eq!(z[2], -2.0);
    assert!(z[3].is_nan(), "NaN missing stays NaN");
    assert_eq!(mesh.node_z_missing, 2);
    assert_eq!(mesh.crs.epsg(), Some(4326));
    assert!(matches!(mesh.crs, Crs::Geographic { .. }));
    let info = inspect_dataset(&path)?;
    let find = |n: &str| {
        info.variables
            .iter()
            .find(|v| v.name == n)
            .unwrap()
            .classification
    };
    assert_eq!(find("mesh2d"), VariableClass::Index);
    assert_eq!(find("mesh2d_crs"), VariableClass::GridMapping);
    assert_eq!(find("mesh2d_face_nodes"), VariableClass::Data);
    assert_eq!(find("mesh2d_node_z"), VariableClass::Data);
    assert_eq!(info.data_variables().len(), 5);
    Ok(())
}

#[test]
fn synthetic_missing_topology_returns_typed_error() -> Result<(), Box<dyn std::error::Error>> {
    let tmp = TempDir::new("notmesh");
    let path = tmp.file("not_a_grid.nc");
    {
        let mut f = netcdf::create_with(&path, netcdf::Options::NETCDF4)?;
        f.add_dimension("x", 3)?;
        {
            let mut v = f.add_variable::<f64>("something", &["x"])?;
            v.put_values(&[1.0, 2.0, 3.0], ..)?;
        }
        f.close()?;
    }
    let err = read_ugrid(&path, &ReadOptions::default()).unwrap_err();
    assert!(
        matches!(err, D3dError::MissingMeshTopology(_)),
        "got {err:?}"
    );
    assert_eq!(err.exit_code(), d3d_core::ExitCode::UnsupportedFormat);
    assert!(matches!(
        inspect_dataset(&path),
        Err(D3dError::MissingMeshTopology(_))
    ));
    Ok(())
}

#[test]
fn synthetic_corrupt_face_returns_error() -> Result<(), Box<dyn std::error::Error>> {
    let tmp = TempDir::new("corrupt");
    let path = tmp.file("corrupt_face.nc");
    {
        let mut f = netcdf::create_with(&path, netcdf::Options::empty())?;
        f.add_dimension("mesh2d_nNodes", 3)?;
        f.add_dimension("mesh2d_nFaces", 1)?;
        f.add_dimension("mesh2d_nMax_face_nodes", 4)?;
        {
            let _v = f.add_variable::<f64>("mesh2d_node_x", &["mesh2d_nNodes"])?;
        }
        {
            let _v = f.add_variable::<f64>("mesh2d_node_y", &["mesh2d_nNodes"])?;
        }
        {
            let mut v = f.add_variable::<i32>(
                "mesh2d_face_nodes",
                &["mesh2d_nFaces", "mesh2d_nMax_face_nodes"],
            )?;
            add_string_attr(&mut v, "cf_role", "face_node_connectivity");
            v.put_attribute("start_index", 1i32)?;
        }
        {
            let mut m = f.add_variable::<i32>("mesh2d", &[])?;
            add_string_attr(&mut m, "cf_role", "mesh_topology");
            add_string_attr(&mut m, "node_coordinates", "mesh2d_node_x mesh2d_node_y");
            add_string_attr(&mut m, "face_node_connectivity", "mesh2d_face_nodes");
        }
        f.close()?;
    }
    {
        let mut f = netcdf::append(&path)?;
        f.variable_mut("mesh2d_node_x")
            .unwrap()
            .put_values(&[0.0, 1.0, 1.0], ..)?;
        f.variable_mut("mesh2d_node_y")
            .unwrap()
            .put_values(&[0.0, 0.0, 1.0], ..)?;
        // only two valid corners after the out-of-range index is dropped
        f.variable_mut("mesh2d_face_nodes")
            .unwrap()
            .put_values(&[1, 2, 9999, -1], ..)?;
        f.close()?;
    }
    let err = read_ugrid(&path, &ReadOptions::default()).unwrap_err();
    assert!(matches!(err, D3dError::Corrupt(_)), "got {err:?}");
    assert_eq!(err.exit_code(), d3d_core::ExitCode::MissingOrCorrupt);
    Ok(())
}

#[test]
fn cancellation_is_immediate() {
    let Some(grids) = grid_paths() else {
        return;
    };
    let token = d3d_core::CancelToken::new();
    token.cancel();
    let opts = ReadOptions::new().with_cancel(token);
    let t0 = Instant::now();
    let err = read_ugrid(&grids[1].1, &opts).unwrap_err();
    assert!(matches!(err, D3dError::Timeout(_)), "got {err:?}");
    assert!(
        t0.elapsed().as_secs_f64() < 0.1,
        "cancel took {:?}",
        t0.elapsed()
    );
}
