//! `d3d-cli` — headless, agent-friendly CLI (M4c / task121).
//! Zero GUI dependencies: `cargo tree -p d3d-cli` must stay free of egui/eframe/winit/rfd.

mod mcp;

use std::collections::HashMap;
use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::process::ExitCode as ProcExitCode;
use std::sync::Arc;
use std::time::{Duration, Instant};

use clap::{Parser, Subcommand};
use d3d_core::encoder::{AnimFormat, Encoder, EncoderOptions};
use d3d_core::geo::{ScalarLocation, derive_scalars, quantile_stats_slice};
use d3d_core::logging;
use d3d_core::mapfile::{
    compute_global_range, inspect_map_file, list_time_variables_raw, read_file_time_axis,
    read_map_time_slice,
};
use d3d_core::mesh::{Mesh, VariableClass};
use d3d_core::netcdf_probe::probe_netcdf;
use d3d_core::query::{MeshQueryIndex, NodeQuery};
use d3d_core::stations::{
    inspect_station_file, read_global_series, read_station_series, read_station_static_values,
};
use d3d_core::types::{
    D3dError, ExitCode, LayerKind, LayerSpec, OverlayConfig, Quality, SCHEMA_VERSION, Stretch,
    StyleSpec, Workspace,
};
use d3d_core::ugrid::{inspect_dataset, read_node_bbox, read_ugrid, read_variable_f64};
use d3d_core::{CancelToken, ReadOptions};
use d3d_render::{
    AdapterOptions, Camera2D, Colormap, DEFAULT_TARGET_FACES, GpuContext, LayerDrawOptions,
    QualityGovernor, ScalarRenderOptions, SceneLayerDraw, SceneRenderer, TileAabb, build_tiles,
    describe_adapters, write_png,
};
use serde_json::{Value, json};

#[derive(Parser, Debug)]
#[command(
    name = "d3d-cli",
    version,
    about = "Headless Delft3D grid viewer CLI (agents, CI, scripting)"
)]
struct Cli {
    /// Emit one JSON object on stdout (logs/progress go to stderr/file)
    #[arg(long, global = true)]
    json: bool,
    /// Suppress non-error stderr output
    #[arg(long, global = true)]
    quiet: bool,
    /// GPU backend: auto|vulkan|gl|dx12|cpu (comma-separated lists allowed)
    #[arg(long, global = true)]
    backend: Option<String>,
    /// Adapter name substring or numeric index
    #[arg(long, global = true)]
    adapter: Option<String>,
    /// Timeout in seconds (exit code 8 on timeout/cancel)
    #[arg(long, global = true)]
    timeout: Option<u64>,
    /// Omit the non-deterministic `timing` object from inspect output
    #[arg(long, global = true)]
    no_timing: bool,
    /// Print the machine-readable command/schema description and exit
    #[arg(long, global = true)]
    describe: bool,
    #[command(subcommand)]
    command: Option<Commands>,
}

#[derive(Subcommand, Debug)]
enum Commands {
    /// List available GPU adapters (headless; no display/surface needed)
    Adapters,
    /// Report versions, adapters, optional ffmpeg and log/config paths
    SelfCheck,
    /// Probe raw NetCDF metadata (NETCDF3 + NETCDF4)
    Probe {
        file: PathBuf,
        #[arg(long)]
        all_vars: bool,
    },
    /// Inspect a UGRID NetCDF grid: classification, counts, CRS, bbox, fill values, time axis
    Inspect {
        file: PathBuf,
        /// Include Aux/Index/GridMapping variables in the variable list
        #[arg(long)]
        all_vars: bool,
    },
    /// Statistics for z / area / edge_length / a scalar column
    Stats {
        file: PathBuf,
        #[arg(long, default_value = "z")]
        var: String,
        #[arg(long)]
        percentiles: bool,
    },
    /// Mesh validation report (isolated nodes, degenerate faces, NaN z, unknown CRS)
    Validate {
        file: PathBuf,
        /// Exit with code 7 when any validation issue is found
        #[arg(long)]
        strict: bool,
    },
    /// CPU spatial queries: point → face, face/node lookup, nearest node, batch points
    Query {
        file: PathBuf,
        #[arg(long, allow_hyphen_values = true)]
        lon: Option<f64>,
        #[arg(long, allow_hyphen_values = true)]
        lat: Option<f64>,
        #[arg(long)]
        face: Option<usize>,
        #[arg(long)]
        node: Option<usize>,
        /// Points as JSON array, CSV file, or `lon,lat;lon,lat`
        #[arg(long)]
        points: Option<String>,
    },
    /// Time axis (CF timestamps) and time-varying variables of a map/his NetCDF file
    Times { file: PathBuf },
    /// Inspect a D-Flow FM station history file (`FlowFM_his.nc`): stations, coords, variables
    Stations { file: PathBuf },
    /// Read a station/global time series (or static station value) from a history file
    Series {
        file: PathBuf,
        /// Station index (0-based) or name/id (required for per-station variables)
        #[arg(long)]
        station: Option<String>,
        /// Variable name (`waterlevel`, `bedlevel`, global balance, ...)
        #[arg(long)]
        var: String,
        /// Optional inclusive timestep range `a:b` (indices or ISO-8601 UTC timestamps)
        #[arg(long)]
        time_range: Option<String>,
    },
    /// Render a deterministic 2D map animation to MP4/WebM/GIF or a PNG sequence (headless)
    Animate {
        /// Time-varying *_map.nc file or .d3dv.json workspace
        input: PathBuf,
        /// Output file (.mp4/.webm/.gif) or directory (PNG sequence)
        #[arg(short, long)]
        out: PathBuf,
        #[arg(long)]
        width: Option<u32>,
        #[arg(long)]
        height: Option<u32>,
        #[arg(long)]
        fps: Option<u32>,
        /// mp4|webm|gif|png (default: inferred from --out extension)
        #[arg(long)]
        format: Option<String>,
        /// CRF quality for MP4/WebM (default 23)
        #[arg(long)]
        crf: Option<u8>,
        /// Inclusive timestep range `a:b` (indices or ISO UTC timestamps)
        #[arg(long)]
        time_range: Option<String>,
        /// Step every Nth timestep (default 1)
        #[arg(long)]
        stride: Option<usize>,
        /// Map-file variable name (default: mesh2d_s1 or first time-varying variable)
        #[arg(long)]
        var: Option<String>,
        #[arg(long)]
        colormap: Option<String>,
        #[arg(long)]
        reverse: bool,
        #[arg(long, allow_hyphen_values = true)]
        range: Option<String>,
        #[arg(long)]
        auto_percentile: Option<String>,
        #[arg(long)]
        stretch: Option<String>,
        #[arg(long)]
        colorbar: bool,
        #[arg(long)]
        scale_bar: bool,
        #[arg(long)]
        graticule: bool,
        /// Optional title burned into overlays (default: variable / file name)
        #[arg(long)]
        title: Option<String>,
        /// Suppress the per-frame CF timestamp badge
        #[arg(long)]
        no_timestamp: bool,
        #[arg(long)]
        edges: Option<String>,
        #[arg(long)]
        nodes: Option<String>,
        #[arg(long)]
        quality: Option<String>,
        #[arg(long)]
        layers: Option<String>,
        /// Emit one JSON progress line per frame to stderr
        #[arg(long)]
        progress_jsonl: bool,
        /// Explicit ffmpeg path (default: PATH)
        #[arg(long)]
        ffmpeg: Option<PathBuf>,
    },
    /// Render a grid or workspace to PNG (deterministic, headless)
    Render {
        /// Grid NetCDF file or .d3dv.json workspace
        input: PathBuf,
        #[arg(short, long)]
        out: PathBuf,
        #[arg(long)]
        width: Option<u32>,
        #[arg(long)]
        height: Option<u32>,
        /// Bounding box x0,y0,x1,y1 in mesh CRS coordinates
        #[arg(long, allow_hyphen_values = true)]
        bbox: Option<String>,
        #[arg(long)]
        fit: bool,
        #[arg(long)]
        layers: Option<String>,
        #[arg(long)]
        colormap: Option<String>,
        #[arg(long)]
        reverse: bool,
        #[arg(long, allow_hyphen_values = true)]
        range: Option<String>,
        #[arg(long)]
        auto_percentile: Option<String>,
        #[arg(long)]
        stretch: Option<String>,
        #[arg(long)]
        colorbar: bool,
        #[arg(long)]
        scale_bar: bool,
        #[arg(long)]
        graticule: bool,
        #[arg(long)]
        edges: Option<String>,
        #[arg(long)]
        nodes: Option<String>,
        #[arg(long)]
        theme: Option<String>,
        #[arg(long)]
        quality: Option<String>,
        /// Time selector for *_map.nc: 0-based index or ISO-8601 UTC timestamp
        #[arg(long)]
        time: Option<String>,
        /// Map-file variable name for time slices (default: mesh2d_s1 or first time-varying var)
        #[arg(long)]
        var: Option<String>,
        #[arg(long)]
        save_workspace: Option<PathBuf>,
    },
    /// Build/inspect .d3dv.json workspaces that the GUI can open
    Workspace {
        #[command(subcommand)]
        cmd: WorkspaceCmd,
    },
    /// Run many operations while loading each file only once (JSON script or `-` stdin)
    Batch { script: String },
    /// Run as a Model Context Protocol (MCP) stdio server for agents
    Mcp,
    /// Print the machine-readable command description
    Describe,
}

#[derive(Subcommand, Debug)]
enum WorkspaceCmd {
    /// Create an empty workspace file
    Create {
        path: PathBuf,
        #[arg(long)]
        force: bool,
    },
    /// Append a layer (mesh_fill, mesh_edges, mesh_nodes, polyline)
    AddLayer {
        workspace: PathBuf,
        #[arg(long)]
        id: String,
        #[arg(long, default_value = "")]
        name: String,
        #[arg(long)]
        source: String,
        #[arg(long, default_value = "mesh_fill")]
        kind: String,
        #[arg(long)]
        scalar: Option<String>,
        /// Line/marker color `#RRGGBB` (polyline/boundary layers default to a distinct palette color)
        #[arg(long)]
        color: Option<String>,
        /// Add the layer hidden (visible=false)
        #[arg(long)]
        hidden: bool,
    },
    /// Edit a layer's style (all fields optional)
    SetStyle {
        workspace: PathBuf,
        #[arg(long)]
        id: String,
        #[arg(long)]
        colormap: Option<String>,
        #[arg(long, allow_hyphen_values = true)]
        range_min: Option<f64>,
        #[arg(long, allow_hyphen_values = true)]
        range_max: Option<f64>,
        #[arg(long)]
        stretch: Option<String>,
        #[arg(long)]
        reverse: Option<bool>,
        #[arg(long)]
        opacity: Option<f32>,
        #[arg(long)]
        edge_width: Option<f32>,
        #[arg(long)]
        point_size: Option<f32>,
        #[arg(long)]
        clip: Option<bool>,
        #[arg(long)]
        show_nan_swatch: Option<bool>,
        #[arg(long)]
        scalar: Option<String>,
        /// Line/marker color `#RRGGBB` (or `none` to clear the explicit color)
        #[arg(long)]
        color: Option<String>,
    },
    /// Remove a layer by id
    RemoveLayer {
        workspace: PathBuf,
        #[arg(long)]
        id: String,
    },
    /// List layers
    List { workspace: PathBuf },
    /// Validate workspace structure
    Validate { workspace: PathBuf },
    /// Workspace summary + layer source existence
    Inspect { workspace: PathBuf },
}

enum Outcome {
    Ok(Value),
    Fail { value: Value, code: ExitCode },
}

fn find_in_path(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path) {
        let cand = dir.join(name);
        if is_executable(&cand) {
            return Some(cand);
        }
    }
    None
}

fn is_executable(path: &Path) -> bool {
    let Ok(meta) = path.metadata() else {
        return false;
    };
    if !meta.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
}

fn print_json(v: &Value) {
    use std::io::Write as _;
    let line = serde_json::to_string(v).unwrap_or_else(|_| "{}".into());
    // Closed stdout (e.g. `d3d-cli ... | head`) must exit cleanly, not panic.
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out, "{line}");
}

fn error_json(err: &str, code: ExitCode) -> Value {
    json!({
        "schema_version": SCHEMA_VERSION,
        "ok": false,
        "error": { "code": code.as_i32(), "kind": format!("{code:?}"), "message": err }
    })
}

fn adapter_opts(cli: &Cli) -> AdapterOptions {
    AdapterOptions {
        backend: cli.backend.clone(),
        adapter: cli.adapter.clone(),
        prefer_cpu: cli
            .backend
            .as_deref()
            .is_some_and(|b| b.eq_ignore_ascii_case("cpu") || b.eq_ignore_ascii_case("software")),
    }
}

fn read_opts(cli: &Cli) -> ReadOptions {
    let token = CancelToken::new();
    if let Some(secs) = cli.timeout {
        if secs == 0 {
            token.cancel();
        } else {
            let t = token.clone();
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_secs(secs));
                t.cancel();
            });
        }
    }
    ReadOptions::new().with_cancel(token)
}

fn cmd_adapters(cli: &Cli) -> Result<Value, D3dError> {
    let opts = adapter_opts(cli);
    let adapters = describe_adapters(&opts).map_err(|e| match e {
        d3d_render::RenderError::NoAdapter(m) => D3dError::NoAdapter(m),
        other => D3dError::Other(other.to_string()),
    })?;
    Ok(json!({
        "schema_version": SCHEMA_VERSION,
        "ok": true,
        "command": "adapters",
        "adapters": adapters,
    }))
}

fn cmd_self_check(cli: &Cli) -> Result<Value, D3dError> {
    let opts = adapter_opts(cli);
    let adapters = describe_adapters(&opts).unwrap_or_default();
    let selected = match GpuContext::new(&opts) {
        Ok(ctx) => {
            json!({ "name": ctx.report.name, "backend": ctx.report.backend, "device_type": ctx.report.device_type })
        }
        Err(_) => Value::Null,
    };
    let ffmpeg = find_in_path("ffmpeg").map(|p| p.display().to_string());
    Ok(json!({
        "schema_version": SCHEMA_VERSION,
        "ok": true,
        "command": "self-check",
        "version": env!("CARGO_PKG_VERSION"),
        "adapters": adapters,
        "selected_adapter": selected,
        "ffmpeg": ffmpeg,
        "netcdf_c_linked": true,
        "log_dir": logging::log_dir().display().to_string(),
        "config_dir": logging::config_dir().display().to_string(),
        "backends": { "requested": cli.backend, "adapter_hint": cli.adapter },
        "timeout_secs": cli.timeout,
        "renderer": "d3d-render wgpu (headless)",
    }))
}

fn is_xyz_path(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("xyz"))
}

fn read_mesh_path(cli: &Cli, path: &Path) -> Result<Mesh, D3dError> {
    if is_xyz_path(path) {
        return Err(D3dError::UnsupportedFormat(
            "XYZ files are raw point clouds (no UGRID mesh); use inspect/stats/query/render".into(),
        ));
    }
    read_ugrid(path, &read_opts(cli))
}

fn xyz_inspect_json(file: &Path, no_timing: bool) -> Result<Value, D3dError> {
    let t0 = Instant::now();
    let cloud = d3d_core::xyz::read_xyz_points(file)?;
    let s = &cloud.stats;
    let units_x = if s.crs.is_geographic() {
        "degrees_east"
    } else {
        ""
    };
    let units_y = if s.crs.is_geographic() {
        "degrees_north"
    } else {
        ""
    };
    let vars = json!([
        {"name": "x", "dtype": "Float(F64)", "dimensions": ["points"], "classification": "data", "attributes": {"units": units_x}},
        {"name": "y", "dtype": "Float(F64)", "dimensions": ["points"], "classification": "data", "attributes": {"units": units_y}},
        {"name": "z", "dtype": "Float(F64)", "dimensions": ["points"], "classification": "data", "attributes": {"units": "m"}}
    ]);
    let mut out = json!({
        "schema_version": SCHEMA_VERSION,
        "ok": true,
        "command": "inspect",
        "file": file.display().to_string(),
        "container": "XYZ",
        "geometry": "points",
        "counts": {"points": s.points},
        "crs": s.crs,
        "bbox": {"min_x": s.min_x, "max_x": s.max_x, "min_y": s.min_y, "max_y": s.max_y},
        "bbox_order": ["min_x", "max_x", "min_y", "max_y"],
        "fill_values": {},
        "time_axis": null,
        "mesh_variable": null,
        "data_variables": ["x", "y", "z"],
        "hidden_variables": {"aux": 0, "index": 0, "grid_mapping": 0},
        "variables": vars,
        "xyz": {
            "points": s.points,
            "skipped_lines": s.skipped_lines,
            "min_z": s.min_z,
            "max_z": s.max_z,
            "mean_z": s.mean_z
        }
    });
    if !no_timing {
        out["timing"] = json!({"load_ms": t0.elapsed().as_secs_f64() * 1000.0});
    }
    Ok(out)
}

fn cmd_probe(_cli: &Cli, file: &Path, all_vars: bool) -> Result<Value, D3dError> {
    if is_xyz_path(file) {
        let cloud = d3d_core::xyz::read_xyz_points(file)?;
        let s = &cloud.stats;
        let units_x = if s.crs.is_geographic() {
            "degrees_east"
        } else {
            ""
        };
        let units_y = if s.crs.is_geographic() {
            "degrees_north"
        } else {
            ""
        };
        return Ok(json!({
            "schema_version": SCHEMA_VERSION,
            "ok": true,
            "command": "probe",
            "metadata": {
                "path": file.display().to_string(),
                "container": "XYZ",
                "geometry": "points",
                "dimensions": [
                    {"name": "points", "len": s.points}
                ],
                "variables": [
                    {"name": "x", "dtype": "Float(F64)", "dimensions": ["points"], "attributes": {"units": units_x}},
                    {"name": "y", "dtype": "Float(F64)", "dimensions": ["points"], "attributes": {"units": units_y}},
                    {"name": "z", "dtype": "Float(F64)", "dimensions": ["points"], "attributes": {"units": "m"}}
                ],
                "attributes": {
                    "points": s.points,
                    "skipped_lines": s.skipped_lines,
                    "min_x": s.min_x, "max_x": s.max_x,
                    "min_y": s.min_y, "max_y": s.max_y,
                    "min_z": s.min_z, "max_z": s.max_z, "mean_z": s.mean_z,
                    "crs": s.crs
                }
            }
        }));
    }
    let meta = probe_netcdf(file)?;
    let mut val = serde_json::to_value(&meta).map_err(|e| D3dError::Other(e.to_string()))?;
    if !all_vars && let Some(vars) = val.get_mut("variables").and_then(|v| v.as_array_mut()) {
        vars.retain(|v| {
            v.get("name").and_then(|n| n.as_str()).is_some_and(|n| {
                n.contains("mesh2d") || n.starts_with("time") || n.contains("crs") || n == "wgs84"
            })
        });
    }
    Ok(json!({
        "schema_version": SCHEMA_VERSION,
        "ok": true,
        "command": "probe",
        "metadata": val,
    }))
}

fn dim_len(info: &d3d_core::DatasetInfo, name: &str) -> Option<usize> {
    info.dimensions
        .iter()
        .find(|d| d.name == name)
        .map(|d| d.len)
}

fn var_dim0(info: &d3d_core::DatasetInfo, var: &str) -> Option<usize> {
    let v = info.variables.iter().find(|v| v.name == var)?;
    let d0 = v.dimensions.first()?;
    dim_len(info, d0)
}

fn parse_fill_value(attrs: &std::collections::BTreeMap<String, String>) -> Option<Value> {
    let raw = attrs.get("_FillValue")?;
    if let Ok(i) = raw.trim().parse::<i64>() {
        Some(json!(i))
    } else if let Ok(f) = raw.trim().parse::<f64>() {
        if f.is_nan() {
            Some(Value::String("NaN".into()))
        } else {
            Some(json!(f))
        }
    } else {
        Some(Value::String(raw.clone()))
    }
}

fn cmd_inspect(cli: &Cli, file: &Path, all_vars: bool) -> Result<Value, D3dError> {
    if is_xyz_path(file) {
        return xyz_inspect_json(file, cli.no_timing);
    }
    let t0 = Instant::now();
    let info = inspect_dataset(file)?;
    let (node_count, bbox) = read_node_bbox(file)?;
    let face_count = var_dim0(&info, &info.face_nodes_variable);
    let edge_count = info
        .edge_nodes_variable
        .as_deref()
        .and_then(|v| var_dim0(&info, v));
    let load_ms = t0.elapsed().as_secs_f64() * 1000.0;

    let mut hidden = serde_json::Map::new();
    for (cls, label) in [
        (VariableClass::Aux, "aux"),
        (VariableClass::Index, "index"),
        (VariableClass::GridMapping, "grid_mapping"),
    ] {
        let n = info
            .variables
            .iter()
            .filter(|v| v.classification == cls)
            .count();
        hidden.insert(label.to_string(), json!(n));
    }
    let mut vars: Vec<Value> = Vec::new();
    for v in &info.variables {
        if !all_vars && v.classification != VariableClass::Data {
            continue;
        }
        vars.push(serde_json::to_value(v).map_err(|e| D3dError::Other(e.to_string()))?);
    }
    let mut fill_values = serde_json::Map::new();
    for v in &info.variables {
        if let Some(f) = parse_fill_value(&v.attributes) {
            fill_values.insert(v.name.clone(), f);
        }
    }
    let time_axis = info.variables.iter().find(|v| v.name == "time").map(|v| {
        json!({
            "variable": "time",
            "units": v.attributes.get("units"),
            "calendar": v.attributes.get("calendar"),
            "length": v.dimensions.first().and_then(|d| dim_len(&info, d)),
        })
    });
    let mut out = json!({
        "schema_version": SCHEMA_VERSION,
        "ok": true,
        "command": "inspect",
        "file": file.display().to_string(),
        "container": info.container,
        "counts": { "nodes": node_count, "faces": face_count, "edges": edge_count },
        "crs": info.crs,
        "bbox": bbox,
        "bbox_order": ["min_x", "max_x", "min_y", "max_y"],
        "fill_values": Value::Object(fill_values),
        "time_axis": time_axis,
        "mesh_variable": info.mesh_variable,
        "node_x_variable": info.node_x_variable,
        "node_y_variable": info.node_y_variable,
        "face_nodes_variable": info.face_nodes_variable,
        "edge_nodes_variable": info.edge_nodes_variable,
        "node_z_variable": info.node_z_variable,
        "data_variables": info.data_variables(),
        "hidden_variables": Value::Object(hidden),
        "variables": vars,
    });
    if !cli.no_timing {
        out["timing"] = json!({ "load_ms": load_ms });
    }
    Ok(out)
}

fn stats_json(
    file: &Path,
    var: &str,
    location: &str,
    values: &[f64],
    missing: usize,
    cli: &Cli,
    extra: Option<(&str, String)>,
) -> Value {
    let s = quantile_stats_slice(values);
    let mut out = json!({
        "schema_version": SCHEMA_VERSION,
        "ok": true,
        "command": "stats",
        "file": file.display().to_string(),
        "var": var,
        "location": location,
        "count": s.count,
        "missing": missing,
        "min": s.min,
        "p5": s.p5,
        "mean": s.mean,
        "median": s.median,
        "p90": s.p90,
        "p95": s.p95,
        "max": s.max,
    });
    if !cli.no_timing
        && let Some((k, v)) = extra
    {
        out[k] = Value::String(v);
    }
    out
}

fn stats_from_mesh(cli: &Cli, mesh: &Mesh, file: &Path, var: &str) -> Result<Value, D3dError> {
    match var {
        "z" => {
            let z = mesh.node_z.as_ref().ok_or_else(|| {
                D3dError::UnsupportedFormat("grid has no node z variable (`z` unavailable)".into())
            })?;
            let finite: Vec<f64> = z.iter().copied().filter(|v| v.is_finite()).collect();
            Ok(stats_json(
                file,
                "z",
                "node",
                &finite,
                mesh.node_z_missing,
                cli,
                None,
            ))
        }
        "area" | "face_area" => {
            let d = derive_scalars(mesh, None)?;
            Ok(stats_json(
                file,
                "area",
                "face",
                &d.face_area.values,
                0,
                cli,
                None,
            ))
        }
        "edge_length" => {
            let d = derive_scalars(mesh, None)?;
            Ok(stats_json(
                file,
                "edge_length",
                "edge",
                &d.edge_length.values,
                0,
                cli,
                None,
            ))
        }
        other => {
            let vals = read_variable_f64(file, other)?;
            let location = if vals.len() == mesh.node_count() {
                "node"
            } else if vals.len() == mesh.face_count() {
                "face"
            } else if vals.len() == mesh.edge_count() {
                "edge"
            } else {
                return Err(D3dError::UnsupportedFormat(format!(
                    "scalar column `{other}` length {} matches no node/face/edge count",
                    vals.len()
                )));
            };
            let missing = vals.iter().filter(|v| !v.is_finite()).count();
            let finite: Vec<f64> = vals.into_iter().filter(|v| v.is_finite()).collect();
            Ok(stats_json(
                file, other, location, &finite, missing, cli, None,
            ))
        }
    }
}

fn stats_from_xyz(
    cli: &Cli,
    cloud: &d3d_core::xyz::XyzPointCloud,
    file: &Path,
    var: &str,
) -> Result<Value, D3dError> {
    let (label, col) = match var {
        "z" => ("z", 2usize),
        "x" => ("x", 0usize),
        "y" => ("y", 1usize),
        other => {
            return Err(D3dError::UnsupportedFormat(format!(
                "XYZ point cloud has no mesh/derived variable `{other}` (use x|y|z)"
            )));
        }
    };
    let mut finite = Vec::with_capacity(cloud.points.len());
    let mut missing = 0usize;
    for p in &cloud.points {
        let v = p[col];
        if v.is_finite() {
            finite.push(v);
        } else {
            missing += 1;
        }
    }
    Ok(stats_json(
        file, label, "point", &finite, missing, cli, None,
    ))
}

fn cmd_stats(cli: &Cli, file: &Path, var: &str) -> Result<Value, D3dError> {
    // area/edge_length need mesh anyway; reading the mesh once is simplest and uniform.
    let t0 = Instant::now();
    if is_xyz_path(file) {
        let cloud = d3d_core::xyz::read_xyz_points(file)?;
        let mut out = stats_from_xyz(cli, &cloud, file, var)?;
        if !cli.no_timing {
            out["timing"] = json!({ "load_ms": t0.elapsed().as_secs_f64() * 1000.0 });
        }
        return Ok(out);
    }
    let mesh = read_mesh_path(cli, file)?;
    let mut out = stats_from_mesh(cli, &mesh, file, var)?;
    if !cli.no_timing {
        out["timing"] = json!({ "load_ms": t0.elapsed().as_secs_f64() * 1000.0 });
    }
    Ok(out)
}

fn validate_report(mesh: &Mesh, file: &Path) -> Value {
    let n_nodes = mesh.node_count();
    let mut used = vec![false; n_nodes];
    for &n in &mesh.face_nodes {
        if let Some(u) = used.get_mut(n as usize) {
            *u = true;
        }
    }
    let isolated_nodes = used.iter().filter(|u| !**u).count();

    let mut degenerate_faces = 0usize;
    for f in 0..mesh.face_count() {
        let corners = mesh.face(f);
        let mut bad = corners.len() < 3;
        for i in 0..corners.len() {
            if corners[i] == corners[(i + 1) % corners.len()] {
                bad = true;
            }
        }
        if !bad {
            // planar zero-area check
            let mut sum = 0.0;
            for i in 0..corners.len() {
                let a = mesh.node_xy[corners[i] as usize];
                let b = mesh.node_xy[corners[(i + 1) % corners.len()] as usize];
                sum += a[0] * b[1] - b[0] * a[1];
            }
            if (sum * 0.5).abs() < 1e-18 {
                bad = true;
            }
        }
        if bad {
            degenerate_faces += 1;
        }
    }
    let mut self_loops = 0usize;
    for &[a, b] in &mesh.edges {
        if a == b {
            self_loops += 1;
        }
    }
    let mut issues: Vec<Value> = Vec::new();
    let mut push = |kind: &str, severity: &str, count: usize, message: &str| {
        if count > 0 {
            issues.push(
                json!({ "kind": kind, "severity": severity, "count": count, "message": message }),
            );
        }
    };
    push(
        "isolated_nodes",
        "warning",
        isolated_nodes,
        "nodes not referenced by any face",
    );
    push(
        "degenerate_faces",
        "error",
        degenerate_faces,
        "faces with duplicate corners or zero planar area",
    );
    push(
        "missing_node_z",
        "warning",
        mesh.node_z_missing,
        "node z values that are NaN/fill",
    );
    if matches!(mesh.crs, d3d_core::Crs::Unknown) {
        push(
            "unknown_crs",
            "warning",
            1,
            "CRS could not be determined from attributes/units",
        );
    }
    push(
        "edge_self_loops",
        "error",
        self_loops,
        "edges connecting a node to itself",
    );
    if mesh.face_count() == 0 {
        push("no_faces", "error", 1, "mesh has no faces");
    }
    let valid = issues.is_empty();
    json!({
        "file": file.display().to_string(),
        "valid": valid,
        "counts": { "nodes": n_nodes, "faces": mesh.face_count(), "edges": mesh.edge_count() },
        "issues": issues,
        "summary": {
            "isolated_nodes": isolated_nodes,
            "degenerate_faces": degenerate_faces,
            "missing_node_z": mesh.node_z_missing,
            "edge_self_loops": self_loops,
            "crs": mesh.crs,
        }
    })
}

fn validate_xyz_report(cloud: &d3d_core::xyz::XyzPointCloud, file: &Path) -> Value {
    let s = &cloud.stats;
    let mut issues: Vec<Value> = Vec::new();
    if matches!(s.crs, d3d_core::Crs::Unknown) {
        issues.push(json!({
            "kind": "unknown_crs",
            "severity": "warning",
            "count": 1,
            "message": "CRS could not be determined (coordinates outside lon/lat range)"
        }));
    }
    json!({
        "file": file.display().to_string(),
        "container": "XYZ",
        "geometry": "points",
        "valid": issues.is_empty(),
        "counts": { "points": s.points },
        "issues": issues,
        "summary": {
            "points": s.points,
            "skipped_lines": s.skipped_lines,
            "crs": s.crs,
            "min_z": s.min_z,
            "max_z": s.max_z,
        }
    })
}

fn cmd_validate(cli: &Cli, file: &Path, strict: bool) -> Result<Outcome, D3dError> {
    let report = if is_xyz_path(file) {
        let cloud = d3d_core::xyz::read_xyz_points(file)?;
        validate_xyz_report(&cloud, file)
    } else {
        let mesh = read_mesh_path(cli, file)?;
        validate_report(&mesh, file)
    };
    let valid = report["valid"].as_bool().unwrap_or(false);
    if strict && !valid {
        let value = json!({
            "schema_version": SCHEMA_VERSION,
            "ok": false,
            "command": "validate",
            "error": { "code": ExitCode::ValidationFailed.as_i32(), "kind": "ValidationFailed", "message": "validation issues found (strict mode)" },
            "report": report,
        });
        return Ok(Outcome::Fail {
            value,
            code: ExitCode::ValidationFailed,
        });
    }
    Ok(Outcome::Ok(json!({
        "schema_version": SCHEMA_VERSION,
        "ok": true,
        "command": "validate",
        "strict": strict,
        "report": report,
    })))
}

fn parse_points(arg: &str) -> Result<Vec<(f64, f64)>, D3dError> {
    let trimmed = arg.trim();
    let text: String;
    let content: &str = if trimmed.starts_with('[') {
        trimmed
    } else if Path::new(trimmed).exists() {
        text = std::fs::read_to_string(trimmed)
            .map_err(|e| D3dError::BadArgs(format!("cannot read points file: {e}")))?;
        text.trim()
    } else {
        // inline "lon,lat;lon,lat"
        let mut pts = Vec::new();
        for pair in trimmed.split(';').filter(|s| !s.trim().is_empty()) {
            let t: Vec<&str> = pair.split(',').collect();
            if t.len() != 2 {
                return Err(D3dError::BadArgs(format!("invalid point `{pair}`")));
            }
            let x: f64 = t[0]
                .trim()
                .parse()
                .map_err(|_| D3dError::BadArgs(format!("invalid lon `{}`", t[0])))?;
            let y: f64 = t[1]
                .trim()
                .parse()
                .map_err(|_| D3dError::BadArgs(format!("invalid lat `{}`", t[1])))?;
            pts.push((x, y));
        }
        return Ok(pts);
    };
    if content.starts_with('[') {
        let vals: Vec<Value> = serde_json::from_str(content)
            .map_err(|e| D3dError::BadArgs(format!("invalid points JSON: {e}")))?;
        let mut pts = Vec::new();
        for v in vals {
            match v {
                Value::Array(a) if a.len() >= 2 => {
                    let x = a[0]
                        .as_f64()
                        .ok_or_else(|| D3dError::BadArgs("point x not a number".into()))?;
                    let y = a[1]
                        .as_f64()
                        .ok_or_else(|| D3dError::BadArgs("point y not a number".into()))?;
                    pts.push((x, y));
                }
                Value::Object(o) => {
                    let x = o
                        .get("lon")
                        .or_else(|| o.get("x"))
                        .and_then(|v| v.as_f64())
                        .ok_or_else(|| D3dError::BadArgs("point object needs lon/x".into()))?;
                    let y = o
                        .get("lat")
                        .or_else(|| o.get("y"))
                        .and_then(|v| v.as_f64())
                        .ok_or_else(|| D3dError::BadArgs("point object needs lat/y".into()))?;
                    pts.push((x, y));
                }
                _ => return Err(D3dError::BadArgs("bad point entry".into())),
            }
        }
        Ok(pts)
    } else {
        // CSV: lon,lat per line (optional header line)
        let mut pts = Vec::new();
        for (i, line) in content.lines().enumerate() {
            let l = line.trim();
            if l.is_empty() || l.starts_with('#') {
                continue;
            }
            let parts: Vec<&str> = l
                .split([',', ' ', '\t', ';'])
                .filter(|s| !s.is_empty())
                .collect();
            if parts.len() < 2 {
                continue;
            }
            match (parts[0].parse::<f64>(), parts[1].parse::<f64>()) {
                (Ok(x), Ok(y)) => pts.push((x, y)),
                _ if i == 0 => continue, // header row
                _ => {
                    return Err(D3dError::BadArgs(format!("invalid CSV point line: `{l}`")));
                }
            }
        }
        Ok(pts)
    }
}

fn point_result(mesh: &Mesh, index: &MeshQueryIndex, x: f64, y: f64) -> Value {
    let face = index.face_at(mesh, x, y);
    let face_info = face.map(|f| index.face_info(mesh, f));
    let nearest = index.nearest_node(mesh, x, y);
    let nearest_info = nearest.map(|(n, dist)| {
        let nq: NodeQuery = index.node_info(mesh, n);
        json!({ "node_id": nq.node_id, "distance": dist, "z": nq.z, "x": nq.x, "y": nq.y })
    });
    json!({
        "x": x,
        "y": y,
        "hit": face_info.is_some(),
        "face": face_info,
        "nearest_node": nearest_info,
    })
}

#[allow(clippy::too_many_arguments)]
fn execute_query(
    mesh: &Mesh,
    index: &MeshQueryIndex,
    lon: Option<f64>,
    lat: Option<f64>,
    face: Option<usize>,
    node: Option<usize>,
    points: Option<&str>,
) -> Result<Value, D3dError> {
    if let Some(pts_arg) = points {
        let pts = parse_points(pts_arg)?;
        let results: Vec<Value> = pts
            .iter()
            .map(|&(x, y)| {
                let mut v = point_result(mesh, index, x, y);
                v["input"] = json!([x, y]);
                v
            })
            .collect();
        return Ok(json!({ "mode": "points", "count": results.len(), "results": results }));
    }
    match (lon, lat, face, node) {
        (Some(x), Some(y), None, None) => {
            Ok(json!({ "mode": "point", "result": point_result(mesh, index, x, y) }))
        }
        (None, None, Some(f), None) => {
            if f >= mesh.face_count() {
                return Err(D3dError::Validation(format!(
                    "face {f} out of range (0..{})",
                    mesh.face_count()
                )));
            }
            Ok(json!({ "mode": "face", "face": index.face_info(mesh, f) }))
        }
        (None, None, None, Some(n)) => {
            if n >= mesh.node_count() {
                return Err(D3dError::Validation(format!(
                    "node {n} out of range (0..{})",
                    mesh.node_count()
                )));
            }
            Ok(json!({ "mode": "node", "node": index.node_info(mesh, n) }))
        }
        _ => Err(D3dError::BadArgs(
            "query needs exactly one of: --lon X --lat Y | --face ID | --node ID | --points ..."
                .into(),
        )),
    }
}

fn xyz_nearest(points: &[[f64; 3]], x: f64, y: f64) -> Option<(usize, f64)> {
    let mut best: Option<(usize, f64)> = None;
    for (i, p) in points.iter().enumerate() {
        if !p[0].is_finite() || !p[1].is_finite() {
            continue;
        }
        let d2 = (p[0] - x).powi(2) + (p[1] - y).powi(2);
        if best.is_none_or(|(_, bd)| d2 < bd) {
            best = Some((i, d2));
        }
    }
    best.map(|(i, d2)| (i, d2.sqrt()))
}

fn xyz_point_result(points: &[[f64; 3]], x: f64, y: f64) -> Value {
    let nearest = xyz_nearest(points, x, y).and_then(|(i, d)| {
        let p = points.get(i)?;
        Some(json!({
            "index": i,
            "x": p[0],
            "y": p[1],
            "z": p[2],
            "distance": d,
        }))
    });
    json!({
        "x": x,
        "y": y,
        "hit": nearest.is_some(),
        "nearest_point": nearest,
    })
}

fn execute_xyz_query(
    cloud: &d3d_core::xyz::XyzPointCloud,
    lon: Option<f64>,
    lat: Option<f64>,
    face: Option<usize>,
    node: Option<usize>,
    points: Option<&str>,
) -> Result<Value, D3dError> {
    if face.is_some() || node.is_some() {
        return Err(D3dError::UnsupportedFormat(
            "XYZ point cloud has no faces/nodes; query with --lon/--lat or --points".into(),
        ));
    }
    let pts = &cloud.points;
    if let Some(pts_arg) = points {
        let queries = parse_points(pts_arg)?;
        let results: Vec<Value> = queries
            .iter()
            .map(|&(x, y)| {
                let mut v = xyz_point_result(pts, x, y);
                v["input"] = json!([x, y]);
                v
            })
            .collect();
        return Ok(json!({
            "mode": "points",
            "count": results.len(),
            "results": results,
        }));
    }
    match (lon, lat) {
        (Some(x), Some(y)) => Ok(json!({
            "mode": "point",
            "result": xyz_point_result(pts, x, y),
        })),
        _ => Err(D3dError::BadArgs(
            "query needs exactly one of: --lon X --lat Y | --points ... (XYZ point cloud)".into(),
        )),
    }
}

fn cmd_query(
    cli: &Cli,
    file: &Path,
    lon: Option<f64>,
    lat: Option<f64>,
    face: Option<usize>,
    node: Option<usize>,
    points: Option<&str>,
) -> Result<Value, D3dError> {
    if is_xyz_path(file) {
        let cloud = d3d_core::xyz::read_xyz_points(file)?;
        let body = execute_xyz_query(&cloud, lon, lat, face, node, points)?;
        let mut out = json!({
            "schema_version": SCHEMA_VERSION,
            "ok": true,
            "command": "query",
            "file": file.display().to_string(),
            "container": "XYZ",
            "crs": cloud.stats.crs,
        });
        if let Value::Object(m) = body {
            for (k, v) in m {
                out[k] = v;
            }
        }
        return Ok(out);
    }
    let mesh = read_mesh_path(cli, file)?;
    let index = MeshQueryIndex::build(&mesh);
    let body = execute_query(&mesh, &index, lon, lat, face, node, points)?;
    let mut out = json!({
        "schema_version": SCHEMA_VERSION,
        "ok": true,
        "command": "query",
        "file": file.display().to_string(),
        "crs": mesh.crs,
    });
    if let Value::Object(m) = body {
        for (k, v) in m {
            out[k] = v;
        }
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// Workspace commands (.d3dv.json shared schema from d3d-core)
// ---------------------------------------------------------------------------

fn workspace_read(path: &Path) -> Result<Workspace, D3dError> {
    if !path.exists() {
        return Err(D3dError::Corrupt(format!(
            "workspace file not found: {}",
            path.display()
        )));
    }
    let text = std::fs::read_to_string(path)?;
    let ws: Workspace = serde_json::from_str(&text)
        .map_err(|e| D3dError::Corrupt(format!("corrupt workspace JSON: {e}")))?;
    if ws.schema_version != SCHEMA_VERSION {
        return Err(D3dError::Corrupt(format!(
            "unsupported workspace schema_version {} (expected {SCHEMA_VERSION})",
            ws.schema_version
        )));
    }
    Ok(ws)
}

fn workspace_write(path: &Path, ws: &Workspace) -> Result<(), D3dError> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)?;
    }
    let text = serde_json::to_string_pretty(ws).map_err(|e| D3dError::Other(e.to_string()))?;
    let tmp = path.with_file_name(format!(
        ".{}.tmp-{}",
        path.file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("workspace"),
        std::process::id()
    ));
    {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(text.as_bytes())?;
        f.write_all(b"\n")?;
        f.sync_all()?;
    }
    std::fs::rename(&tmp, path)?;
    Ok(())
}

fn parse_kind(s: &str) -> Result<LayerKind, D3dError> {
    match s {
        "mesh_fill" | "meshfill" => Ok(LayerKind::MeshFill),
        "mesh_edges" | "meshedges" => Ok(LayerKind::MeshEdges),
        "mesh_nodes" | "meshnodes" => Ok(LayerKind::MeshNodes),
        "polyline" | "pli" => Ok(LayerKind::Polyline),
        "stations" | "station" => Ok(LayerKind::Stations),
        "points" | "point" | "point_cloud" | "scatter" => Ok(LayerKind::Points),
        other => Err(D3dError::BadArgs(format!(
            "unknown layer kind `{other}` (mesh_fill|mesh_edges|mesh_nodes|polyline|stations|points)"
        ))),
    }
}

fn parse_stretch(s: &str) -> Result<Stretch, D3dError> {
    match s {
        "linear" => Ok(Stretch::Linear),
        "symlog" => Ok(Stretch::Symlog),
        "power" => Ok(Stretch::Power),
        other => Err(D3dError::BadArgs(format!(
            "unknown stretch `{other}` (linear|symlog|power)"
        ))),
    }
}

fn parse_color_flag(s: &str) -> Result<Option<String>, D3dError> {
    if s.is_empty() || s.eq_ignore_ascii_case("none") || s.eq_ignore_ascii_case("default") {
        return Ok(None);
    }
    d3d_core::color::normalize_hex_color(s)
        .map(Some)
        .ok_or_else(|| {
            D3dError::BadArgs(format!(
                "invalid color `{s}` (expected hex #RRGGBB or `none`)"
            ))
        })
}

fn cmd_workspace(_cli: &Cli, cmd: &WorkspaceCmd) -> Result<Value, D3dError> {
    match cmd {
        WorkspaceCmd::Create { path, force } => {
            if path.exists() && !*force {
                return Err(D3dError::Other(format!(
                    "workspace already exists: {} (use --force to overwrite)",
                    path.display()
                )));
            }
            let ws = Workspace::default();
            workspace_write(path, &ws)?;
            Ok(json!({
                "schema_version": SCHEMA_VERSION, "ok": true, "command": "workspace create",
                "workspace": path.display().to_string(), "layers": 0,
            }))
        }
        WorkspaceCmd::AddLayer {
            workspace,
            id,
            name,
            source,
            kind,
            scalar,
            color,
            hidden,
        } => {
            let mut ws = workspace_read(workspace)?;
            if ws.layers.iter().any(|l| &l.id == id) {
                return Err(D3dError::Validation(format!(
                    "layer id `{id}` already exists"
                )));
            }
            let source_is_xyz = Path::new(source)
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("xyz"));
            let kind = if source_is_xyz && kind == "mesh_fill" {
                LayerKind::Points
            } else {
                parse_kind(kind)?
            };
            let mut style = d3d_core::types::StyleSpec {
                opacity: 1.0,
                ..Default::default()
            };
            if kind == LayerKind::Points {
                style.point_size = 2.5;
                if style.colormap.is_empty() {
                    style.colormap = "bathymetry".into();
                }
            }
            if let Some(raw) = color {
                style.color = parse_color_flag(raw)?;
            }
            if kind == LayerKind::Polyline && style.color.is_none() {
                style.color = Some(d3d_core::color::next_polyline_color(&ws));
            }
            let scalar = if kind == LayerKind::Points && scalar.is_none() {
                Some("z".into())
            } else {
                scalar.clone()
            };
            let layer = LayerSpec {
                id: id.clone(),
                name: if name.is_empty() {
                    id.clone()
                } else {
                    name.clone()
                },
                source: source.clone(),
                kind,
                visible: !hidden,
                style,
                scalar,
                time_axis: None,
            };
            let value = serde_json::to_value(&layer).map_err(|e| D3dError::Other(e.to_string()))?;
            ws.layers.push(layer);
            workspace_write(workspace, &ws)?;
            Ok(json!({
                "schema_version": SCHEMA_VERSION, "ok": true, "command": "workspace add-layer",
                "workspace": workspace.display().to_string(), "layer": value,
            }))
        }
        WorkspaceCmd::SetStyle {
            workspace,
            id,
            colormap,
            range_min,
            range_max,
            stretch,
            reverse,
            opacity,
            edge_width,
            point_size,
            clip,
            show_nan_swatch,
            scalar,
            color,
        } => {
            let mut ws = workspace_read(workspace)?;
            let layer = ws
                .layers
                .iter_mut()
                .find(|l| &l.id == id)
                .ok_or_else(|| D3dError::Validation(format!("layer id `{id}` not found")))?;
            if let Some(v) = colormap {
                layer.style.colormap = v.clone();
            }
            if let Some(v) = range_min {
                layer.style.range_min = Some(*v);
            }
            if let Some(v) = range_max {
                layer.style.range_max = Some(*v);
            }
            if let Some(v) = stretch {
                layer.style.stretch = parse_stretch(v)?;
            }
            if let Some(v) = reverse {
                layer.style.reverse = *v;
            }
            if let Some(v) = opacity {
                layer.style.opacity = *v;
            }
            if let Some(v) = edge_width {
                layer.style.edge_width = *v;
            }
            if let Some(v) = point_size {
                layer.style.point_size = *v;
            }
            if let Some(v) = clip {
                layer.style.clip = *v;
            }
            if let Some(v) = show_nan_swatch {
                layer.style.show_nan_swatch = *v;
            }
            if let Some(v) = scalar {
                layer.scalar = Some(v.clone());
            }
            if let Some(v) = color {
                layer.style.color = parse_color_flag(v)?;
            }
            let value =
                serde_json::to_value(&*layer).map_err(|e| D3dError::Other(e.to_string()))?;
            workspace_write(workspace, &ws)?;
            Ok(json!({
                "schema_version": SCHEMA_VERSION, "ok": true, "command": "workspace set-style",
                "workspace": workspace.display().to_string(), "layer": value,
            }))
        }
        WorkspaceCmd::RemoveLayer { workspace, id } => {
            let mut ws = workspace_read(workspace)?;
            let before = ws.layers.len();
            ws.layers.retain(|l| &l.id != id);
            if ws.layers.len() == before {
                return Err(D3dError::Validation(format!("layer id `{id}` not found")));
            }
            workspace_write(workspace, &ws)?;
            Ok(json!({
                "schema_version": SCHEMA_VERSION, "ok": true, "command": "workspace remove-layer",
                "workspace": workspace.display().to_string(), "removed": id, "remaining": ws.layers.len(),
            }))
        }
        WorkspaceCmd::List { workspace } => {
            let ws = workspace_read(workspace)?;
            Ok(json!({
                "schema_version": SCHEMA_VERSION, "ok": true, "command": "workspace list",
                "workspace": workspace.display().to_string(),
                "layers": serde_json::to_value(&ws.layers).map_err(|e| D3dError::Other(e.to_string()))?,
            }))
        }
        WorkspaceCmd::Validate { workspace } => {
            let mut issues: Vec<Value> = Vec::new();
            let ws = match workspace_read(workspace) {
                Ok(ws) => ws,
                Err(e) => {
                    return Ok(json!({
                        "schema_version": SCHEMA_VERSION, "ok": true, "command": "workspace validate",
                        "workspace": workspace.display().to_string(), "valid": false,
                        "issues": [ { "kind": "corrupt_or_missing", "message": e.to_string() } ],
                    }));
                }
            };
            let mut ids = std::collections::HashSet::new();
            for l in &ws.layers {
                if !ids.insert(l.id.clone()) {
                    issues.push(json!({ "kind": "duplicate_id", "layer": l.id }));
                }
                if l.id.trim().is_empty() {
                    issues.push(json!({ "kind": "empty_id" }));
                }
                if l.source.trim().is_empty() {
                    issues.push(json!({ "kind": "empty_source", "layer": l.id }));
                } else {
                    let src = Path::new(&l.source);
                    let rel = workspace
                        .parent()
                        .map(|p| p.join(src))
                        .unwrap_or_else(|| src.to_path_buf());
                    if !src.exists() && !rel.exists() {
                        issues.push(
                            json!({ "kind": "missing_source", "layer": l.id, "source": l.source }),
                        );
                    }
                }
                if l.style.opacity < 0.0 || l.style.opacity > 1.0 {
                    issues.push(json!({ "kind": "opacity_out_of_range", "layer": l.id }));
                }
            }
            Ok(json!({
                "schema_version": SCHEMA_VERSION, "ok": true, "command": "workspace validate",
                "workspace": workspace.display().to_string(),
                "valid": issues.is_empty(),
                "schema_version_ok": ws.schema_version == SCHEMA_VERSION,
                "layer_count": ws.layers.len(),
                "issues": issues,
            }))
        }
        WorkspaceCmd::Inspect { workspace } => {
            let ws = workspace_read(workspace)?;
            let layers: Vec<Value> = ws
                .layers
                .iter()
                .map(|l| {
                    let src = Path::new(&l.source);
                    let rel = workspace
                        .parent()
                        .map(|p| p.join(src))
                        .unwrap_or_else(|| src.to_path_buf());
                    json!({
                        "id": l.id, "name": l.name, "source": l.source, "kind": l.kind,
                        "visible": l.visible, "scalar": l.scalar,
                        "source_exists": src.exists() || rel.exists(),
                    })
                })
                .collect();
            Ok(json!({
                "schema_version": SCHEMA_VERSION, "ok": true, "command": "workspace inspect",
                "workspace": workspace.display().to_string(),
                "schema_version_value": ws.schema_version,
                "layer_count": ws.layers.len(),
                "layers": layers,
                "view": ws.view,
                "overlays": ws.overlays,
            }))
        }
    }
}

// ---------------------------------------------------------------------------
// Batch: load each file once, run many operations
// ---------------------------------------------------------------------------

struct Cache {
    meshes: HashMap<PathBuf, Arc<Mesh>>,
    indices: HashMap<PathBuf, Arc<MeshQueryIndex>>,
    infos: HashMap<PathBuf, d3d_core::DatasetInfo>,
}

impl Cache {
    fn new() -> Self {
        Self {
            meshes: HashMap::new(),
            indices: HashMap::new(),
            infos: HashMap::new(),
        }
    }
    fn info(&mut self, path: &Path) -> Result<&d3d_core::DatasetInfo, D3dError> {
        let key = path.to_path_buf();
        if !self.infos.contains_key(&key) {
            let info = inspect_dataset(path)?;
            self.infos.insert(key.clone(), info);
        }
        Ok(self.infos.get(&key).unwrap())
    }
    fn mesh(&mut self, path: &Path, cli: &Cli) -> Result<Arc<Mesh>, D3dError> {
        let key = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        if let Some(m) = self.meshes.get(&key) {
            return Ok(m.clone());
        }
        let mesh = Arc::new(read_mesh_path(cli, path)?);
        let index = Arc::new(MeshQueryIndex::build(&mesh));
        self.indices.insert(key.clone(), index);
        self.meshes.insert(key.clone(), mesh.clone());
        Ok(mesh)
    }
    fn index(
        &mut self,
        path: &Path,
        cli: &Cli,
    ) -> Result<(Arc<Mesh>, Arc<MeshQueryIndex>), D3dError> {
        let mesh = self.mesh(path, cli)?;
        let key = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        let idx = self
            .indices
            .get(&key)
            .cloned()
            .ok_or_else(|| D3dError::Other("spatial index missing after load".into()))?;
        Ok((mesh, idx))
    }
}

fn batch_inspect(
    cache: &mut Cache,
    cli: &Cli,
    file: &Path,
    all_vars: bool,
) -> Result<Value, D3dError> {
    if is_xyz_path(file) {
        let mut v = xyz_inspect_json(file, cli.no_timing)?;
        v["op"] = json!("inspect");
        return Ok(v);
    }
    let t0 = Instant::now();
    let info = cache.info(file)?.clone();
    let (node_count, bbox) = read_node_bbox(file)?;
    let face_count = var_dim0(&info, &info.face_nodes_variable);
    let edge_count = info
        .edge_nodes_variable
        .as_deref()
        .and_then(|v| var_dim0(&info, v));
    let mut vars: Vec<Value> = Vec::new();
    for v in &info.variables {
        if !all_vars && v.classification != VariableClass::Data {
            continue;
        }
        vars.push(serde_json::to_value(v).map_err(|e| D3dError::Other(e.to_string()))?);
    }
    let mut out = json!({
        "op": "inspect",
        "ok": true,
        "file": file.display().to_string(),
        "container": info.container,
        "counts": { "nodes": node_count, "faces": face_count, "edges": edge_count },
        "crs": info.crs,
        "bbox": bbox,
        "data_variables": info.data_variables(),
        "variables": vars,
    });
    if !cli.no_timing {
        out["timing"] = json!({ "load_ms": t0.elapsed().as_secs_f64() * 1000.0 });
    }
    Ok(out)
}

fn cmd_batch(cli: &Cli, script: &str) -> Result<Value, D3dError> {
    let text = if script == "-" {
        let mut s = String::new();
        std::io::stdin()
            .read_to_string(&mut s)
            .map_err(|e| D3dError::BadArgs(format!("cannot read stdin: {e}")))?;
        s
    } else {
        std::fs::read_to_string(script)
            .map_err(|e| D3dError::Corrupt(format!("cannot read batch script `{script}`: {e}")))?
    };
    let parsed: Value = serde_json::from_str(&text)
        .map_err(|e| D3dError::BadArgs(format!("invalid batch JSON: {e}")))?;
    let ops = if let Some(arr) = parsed.as_array() {
        arr.clone()
    } else if let Some(arr) = parsed.get("ops").and_then(|v| v.as_array()) {
        arr.clone()
    } else {
        return Err(D3dError::BadArgs(
            "batch script must be a JSON array of ops or {\"ops\":[...]}".into(),
        ));
    };
    let mut cache = Cache::new();
    let mut results = Vec::with_capacity(ops.len());
    for (i, op) in ops.iter().enumerate() {
        let kind = op
            .get("op")
            .and_then(|v| v.as_str())
            .ok_or_else(|| D3dError::BadArgs(format!("batch op #{i} missing `op`")))?;
        let file_opt = op
            .get("file")
            .or_else(|| op.get("input"))
            .and_then(|v| v.as_str())
            .map(PathBuf::from);
        if kind != "render" && file_opt.is_none() {
            return Err(D3dError::BadArgs(format!("batch op #{i} missing `file`")));
        }
        if !cli.quiet {
            let shown = file_opt
                .as_ref()
                .map(|f| f.display().to_string())
                .unwrap_or_default();
            eprintln!("batch: [{}/{}] {} {}", i + 1, ops.len(), kind, shown);
        }
        let file = file_opt.unwrap_or_default();
        let value = match kind {
            "inspect" => {
                let all_vars = op
                    .get("all_vars")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                batch_inspect(&mut cache, cli, &file, all_vars)?
            }
            "stats" => {
                let var = op.get("var").and_then(|v| v.as_str()).unwrap_or("z");
                let mut v = if is_xyz_path(&file) {
                    let cloud = d3d_core::xyz::read_xyz_points(&file)?;
                    stats_from_xyz(cli, &cloud, &file, var)?
                } else {
                    let mesh = cache.mesh(&file, cli)?;
                    stats_from_mesh(cli, &mesh, &file, var)?
                };
                v["op"] = json!("stats");
                v
            }
            "validate" => {
                let mut report = if is_xyz_path(&file) {
                    let cloud = d3d_core::xyz::read_xyz_points(&file)?;
                    validate_xyz_report(&cloud, &file)
                } else {
                    let mesh = cache.mesh(&file, cli)?;
                    validate_report(&mesh, &file)
                };
                report["op"] = json!("validate");
                report["ok"] = json!(true);
                report
            }
            "query" => {
                if is_xyz_path(&file) {
                    let cloud = d3d_core::xyz::read_xyz_points(&file)?;
                    let body = execute_xyz_query(
                        &cloud,
                        op.get("lon").and_then(|v| v.as_f64()),
                        op.get("lat").and_then(|v| v.as_f64()),
                        op.get("face").and_then(|v| v.as_u64()).map(|v| v as usize),
                        op.get("node").and_then(|v| v.as_u64()).map(|v| v as usize),
                        op.get("points").and_then(|v| v.as_str()),
                    )?;
                    let mut v = json!({ "op": "query", "ok": true, "file": file.display().to_string(), "container": "XYZ", "crs": cloud.stats.crs });
                    if let Value::Object(m) = body {
                        for (k, val) in m {
                            v[k] = val;
                        }
                    }
                    v
                } else {
                    let (mesh, index) = cache.index(&file, cli)?;
                    let body = execute_query(
                        &mesh,
                        &index,
                        op.get("lon").and_then(|v| v.as_f64()),
                        op.get("lat").and_then(|v| v.as_f64()),
                        op.get("face").and_then(|v| v.as_u64()).map(|v| v as usize),
                        op.get("node").and_then(|v| v.as_u64()).map(|v| v as usize),
                        op.get("points").and_then(|v| v.as_str()),
                    )?;
                    let mut v = json!({ "op": "query", "ok": true, "file": file.display().to_string(), "crs": mesh.crs });
                    if let Value::Object(m) = body {
                        for (k, val) in m {
                            v[k] = val;
                        }
                    }
                    v
                }
            }
            "render" => {
                let spec = render_spec_from_json(op)?;
                let mut v = render_spec_execute(cli, &spec)?;
                v["op"] = json!("render");
                v
            }
            other => {
                return Err(D3dError::BadArgs(format!(
                    "batch op #{i}: unknown op `{other}`"
                )));
            }
        };
        results.push(value);
    }
    Ok(Value::Array(results))
}

fn map_render_err(e: d3d_render::RenderError) -> D3dError {
    match e {
        d3d_render::RenderError::NoAdapter(m) => D3dError::NoAdapter(m),
        d3d_render::RenderError::Io(io) => D3dError::Io(io),
        other => D3dError::Other(other.to_string()),
    }
}

fn parse_quality(s: &str) -> Result<Quality, D3dError> {
    match s.to_ascii_lowercase().as_str() {
        "auto" => Ok(Quality::Auto),
        "high" => Ok(Quality::High),
        "balanced" => Ok(Quality::Balanced),
        "fast" => Ok(Quality::Fast),
        other => Err(D3dError::BadArgs(format!(
            "unknown quality `{other}` (auto|high|balanced|fast)"
        ))),
    }
}

fn parse_on_off(s: &str, what: &str) -> Result<String, D3dError> {
    let v = s.to_ascii_lowercase();
    match v.as_str() {
        "auto" | "on" | "off" => Ok(v),
        other => Err(D3dError::BadArgs(format!(
            "unknown {what} mode `{other}` (auto|on|off)"
        ))),
    }
}

fn fnv1a64_hex(data: &[u8]) -> String {
    let mut h: u64 = 0xcbf29ce484222325;
    for &b in data {
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    format!("{h:016x}")
}

#[derive(Default)]
struct RenderSpec {
    input: PathBuf,
    out: PathBuf,
    width: Option<u32>,
    height: Option<u32>,
    bbox: Option<String>,
    layers: Option<String>,
    colormap: Option<String>,
    reverse: bool,
    range: Option<String>,
    auto_percentile: Option<String>,
    stretch: Option<String>,
    colorbar: bool,
    scale_bar: bool,
    graticule: bool,
    edges: Option<String>,
    nodes: Option<String>,
    theme: Option<String>,
    quality: Option<String>,
    time: Option<String>,
    var: Option<String>,
    save_workspace: Option<PathBuf>,
}

fn render_spec_from_cmd(cli: &Cli) -> Option<RenderSpec> {
    if let Some(Commands::Render {
        input,
        out,
        width,
        height,
        bbox,
        fit: _,
        layers,
        colormap,
        reverse,
        range,
        auto_percentile,
        stretch,
        colorbar,
        scale_bar,
        graticule,
        edges,
        nodes,
        theme,
        quality,
        time,
        var,
        save_workspace,
    }) = cli.command.as_ref()
    {
        Some(RenderSpec {
            input: input.clone(),
            out: out.clone(),
            width: *width,
            height: *height,
            bbox: bbox.clone(),
            layers: layers.clone(),
            colormap: colormap.clone(),
            reverse: *reverse,
            range: range.clone(),
            auto_percentile: auto_percentile.clone(),
            stretch: stretch.clone(),
            colorbar: *colorbar,
            scale_bar: *scale_bar,
            graticule: *graticule,
            edges: edges.clone(),
            nodes: nodes.clone(),
            theme: theme.clone(),
            quality: quality.clone(),
            time: time.clone(),
            var: var.clone(),
            save_workspace: save_workspace.clone(),
        })
    } else {
        None
    }
}

fn render_spec_from_json(v: &Value) -> Result<RenderSpec, D3dError> {
    let input = v
        .get("input")
        .or_else(|| v.get("file"))
        .and_then(|x| x.as_str())
        .map(PathBuf::from)
        .ok_or_else(|| D3dError::BadArgs("batch render op missing `input`/`file`".into()))?;
    let out = v
        .get("out")
        .and_then(|x| x.as_str())
        .map(PathBuf::from)
        .ok_or_else(|| D3dError::BadArgs("batch render op missing `out`".into()))?;
    Ok(RenderSpec {
        input,
        out,
        width: v.get("width").and_then(|x| x.as_u64()).map(|x| x as u32),
        height: v.get("height").and_then(|x| x.as_u64()).map(|x| x as u32),
        bbox: v.get("bbox").and_then(|x| x.as_str()).map(String::from),
        layers: v.get("layers").and_then(|x| x.as_str()).map(String::from),
        colormap: v.get("colormap").and_then(|x| x.as_str()).map(String::from),
        reverse: v.get("reverse").and_then(|x| x.as_bool()).unwrap_or(false),
        range: v.get("range").and_then(|x| x.as_str()).map(String::from),
        auto_percentile: v
            .get("auto_percentile")
            .and_then(|x| x.as_str())
            .map(String::from),
        stretch: v.get("stretch").and_then(|x| x.as_str()).map(String::from),
        colorbar: v.get("colorbar").and_then(|x| x.as_bool()).unwrap_or(false),
        scale_bar: v
            .get("scale_bar")
            .and_then(|x| x.as_bool())
            .unwrap_or(false),
        graticule: v
            .get("graticule")
            .and_then(|x| x.as_bool())
            .unwrap_or(false),
        edges: v.get("edges").and_then(|x| x.as_str()).map(String::from),
        nodes: v.get("nodes").and_then(|x| x.as_str()).map(String::from),
        theme: v.get("theme").and_then(|x| x.as_str()).map(String::from),
        quality: v.get("quality").and_then(|x| x.as_str()).map(String::from),
        time: v.get("time").and_then(|x| x.as_str()).map(String::from),
        var: v.get("var").and_then(|x| x.as_str()).map(String::from),
        save_workspace: v
            .get("save_workspace")
            .and_then(|x| x.as_str())
            .map(PathBuf::from),
    })
}

fn resolve_workspace_source(ws_path: &Path, source: &str) -> PathBuf {
    let p = PathBuf::from(source);
    if p.is_absolute() || p.exists() {
        p
    } else if let Some(parent) = ws_path.parent() {
        parent.join(source)
    } else {
        p
    }
}

fn render_spec_execute(cli: &Cli, spec: &RenderSpec) -> Result<Value, D3dError> {
    if let Some(edges) = &spec.edges {
        parse_on_off(edges, "edges")?;
    }
    if let Some(nodes) = &spec.nodes {
        parse_on_off(nodes, "nodes")?;
    }
    let quality_mode = parse_quality(spec.quality.as_deref().unwrap_or("auto"))?;
    let t0 = Instant::now();

    let is_workspace = spec
        .input
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("json"));
    if !is_workspace && is_xyz_path(&spec.input) {
        return render_xyz_points(cli, spec, None, None, &spec.input);
    }
    if is_workspace {
        let ws = workspace_read(&spec.input)?;
        let wanted: Option<Vec<String>> = spec
            .layers
            .as_ref()
            .map(|s| s.split(',').map(|v| v.trim().to_string()).collect());
        let candidate = ws.layers.iter().rev().find(|l| {
            l.visible
                && !l.source.is_empty()
                && matches!(
                    l.kind,
                    LayerKind::MeshFill
                        | LayerKind::MeshEdges
                        | LayerKind::MeshNodes
                        | LayerKind::Points
                )
                && wanted
                    .as_ref()
                    .is_none_or(|ids| ids.iter().any(|id| id == &l.id))
        });
        if let Some(layer) = candidate
            && layer.kind == LayerKind::Points
        {
            let src = resolve_workspace_source(&spec.input, &layer.source);
            return render_xyz_points(cli, spec, Some(layer), Some(&ws), &src);
        }
    }
    let (mesh, layer, base_src): (Mesh, Option<LayerSpec>, PathBuf) = if is_workspace {
        let ws = workspace_read(&spec.input)?;
        let wanted: Option<Vec<String>> = spec
            .layers
            .as_ref()
            .map(|s| s.split(',').map(|v| v.trim().to_string()).collect());
        // Topmost visible mesh layer (index order = z-order, last is topmost). Polyline
        // overlay layers are skipped for the base mesh render.
        let layer = ws
            .layers
            .iter()
            .rev()
            .find(|l| {
                l.visible
                    && !l.source.is_empty()
                    && matches!(
                        l.kind,
                        LayerKind::MeshFill | LayerKind::MeshEdges | LayerKind::MeshNodes
                    )
                    && wanted
                        .as_ref()
                        .is_none_or(|ids| ids.iter().any(|id| id == &l.id))
            })
            .cloned()
            .ok_or_else(|| {
                D3dError::Validation(
                    "workspace has no matching visible mesh layer with a source".into(),
                )
            })?;
        let src = resolve_workspace_source(&spec.input, &layer.source);
        let mesh = read_mesh_path(cli, &src)?;
        (mesh, Some(layer), src)
    } else {
        (read_mesh_path(cli, &spec.input)?, None, spec.input.clone())
    };
    let _ = &layer;

    let opts = adapter_opts(cli);
    let ctx = GpuContext::new(&opts).map_err(map_render_err)?;
    let mut renderer = SceneRenderer::new(&ctx.device);
    let cpu = build_tiles(&mesh, DEFAULT_TARGET_FACES);
    let mut gpu = renderer.create_mesh_resource(&ctx.device, &ctx.queue, cpu);
    gpu.upload_all(&renderer, &ctx.device, &ctx.queue);

    let (w, h) = (spec.width.unwrap_or(1280), spec.height.unwrap_or(800));
    if !(1..=16384).contains(&w) || !(1..=16384).contains(&h) {
        return Err(D3dError::BadArgs(format!(
            "render dimensions must be 1..=16384 (got {w}x{h})"
        )));
    }
    let bounds: TileAabb = if let Some(bb) = &spec.bbox {
        let nums: Vec<f64> = bb
            .split(',')
            .map(|t| t.trim().parse::<f64>())
            .collect::<Result<Vec<_>, _>>()
            .map_err(|_| D3dError::BadArgs("--bbox needs 4 numbers x0,y0,x1,y1".into()))?;
        if nums.len() != 4 {
            return Err(D3dError::BadArgs(
                "--bbox needs 4 numbers x0,y0,x1,y1".into(),
            ));
        }
        let (a, b) = if mesh.crs.is_geographic() {
            let a = d3d_core::geo::web_mercator_xy(nums[0], nums[1]);
            let b = d3d_core::geo::web_mercator_xy(nums[2], nums[3]);
            (a, b)
        } else {
            ([nums[0], nums[1]], [nums[2], nums[3]])
        };
        TileAabb {
            min_x: a[0].min(b[0]),
            max_x: a[0].max(b[0]),
            min_y: a[1].min(b[1]),
            max_y: a[1].max(b[1]),
        }
    } else {
        gpu.bounds
    };
    let camera = Camera2D::fit_bounds(bounds, w as f64, h as f64, 0.04);
    let decision = QualityGovernor::default().decide(quality_mode);
    let mut lo = LayerDrawOptions::default();
    if let Some(mode) = &spec.edges {
        match mode.as_str() {
            "off" => lo.draw_edges = false,
            "on" => {
                lo.draw_edges = true;
                lo.force_edges = true;
            }
            _ => {}
        }
    }
    if let Some(mode) = &spec.nodes {
        match mode.as_str() {
            "off" => lo.draw_nodes = false,
            "on" => {
                lo.draw_nodes = true;
                lo.force_nodes = true;
            }
            _ => {}
        }
    }
    let mut overlays = OverlayConfig {
        colorbar: spec.colorbar,
        scale_bar: spec.scale_bar,
        graticule: spec.graticule,
        title: None,
        timestamp: None,
        nan_swatch: false,
    };
    if is_workspace && let Ok(ws) = workspace_read(&spec.input) {
        overlays.colorbar |= ws.overlays.colorbar;
        overlays.scale_bar |= ws.overlays.scale_bar;
        overlays.graticule |= ws.overlays.graticule;
        if overlays.title.is_none() {
            overlays.title = ws.overlays.title.clone();
        }
        if overlays.timestamp.is_none() {
            overlays.timestamp = ws.overlays.timestamp.clone();
        }
    }
    let clear = wgpu::Color {
        r: 0.045,
        g: 0.055,
        b: 0.075,
        a: 1.0,
    };

    // ---- scalar style resolution (M3) ----
    let ws_style = layer.as_ref().map(|l| &l.style);
    let colormap_name = spec
        .colormap
        .clone()
        .or_else(|| {
            ws_style
                .map(|s| s.colormap.clone())
                .filter(|s| !s.is_empty())
        })
        .unwrap_or_else(|| "bathymetry".into());
    let flat = matches!(
        colormap_name.to_ascii_lowercase().as_str(),
        "flat" | "none" | "off"
    );
    let layer_kind = layer.as_ref().map(|l| l.kind);
    let scalar_choice = layer
        .as_ref()
        .and_then(|l| l.scalar.clone())
        .unwrap_or_else(|| match layer_kind {
            Some(LayerKind::MeshEdges) => "edge_length".into(),
            _ => "z".into(),
        });
    // ---- Phase 2: CF time-axis / map-file slice selection ----
    let map_summary = if base_src
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("nc"))
    {
        inspect_map_file(&base_src).ok()
    } else {
        None
    };
    let mut time_meta: Option<Value> = None;
    let mut time_locked_range: Option<(f64, f64)> = None;
    let mut time_scalar: Option<(ScalarLocation, String, String, Vec<f32>)> = None;
    let ws_scalar_time = layer
        .as_ref()
        .and_then(|l| l.scalar.as_deref())
        .filter(|v| {
            map_summary
                .as_ref()
                .and_then(|m| m.variable(v))
                .is_some_and(|vi| vi.is_time_varying)
        })
        .map(String::from);
    if let Some(axis) = map_summary.as_ref().and_then(|m| m.time.as_ref()) {
        let explicit = spec.time.is_some() || spec.var.is_some() || ws_scalar_time.is_some();
        let auto_map = !is_workspace && !explicit;
        let default_var = map_summary.as_ref().and_then(|m| {
            let tv: Vec<&str> = m.time_variable_names();
            if tv.is_empty() {
                return None;
            }
            tv.iter()
                .copied()
                .find(|n| *n == "mesh2d_s1")
                .or_else(|| {
                    m.variables
                        .iter()
                        .find(|v| v.is_time_varying && v.location == "face")
                        .map(|v| v.name.as_str())
                })
                .or_else(|| tv.first().copied())
        });
        if explicit || auto_map {
            let ti = axis.resolve_selector(spec.time.as_deref().unwrap_or("0"))?;
            let var_opt = spec
                .var
                .clone()
                .or(ws_scalar_time)
                .or_else(|| default_var.map(String::from));
            if let Some(var_name) = var_opt {
                let info = map_summary
                    .as_ref()
                    .and_then(|m| m.variable(&var_name))
                    .ok_or_else(|| {
                        D3dError::BadArgs(format!(
                            "variable `{var_name}` not found in map file (use `d3d-cli times` to list)"
                        ))
                    })?;
                if !info.is_time_varying {
                    if spec.time.is_some() || spec.var.is_some() {
                        return Err(D3dError::BadArgs(format!(
                            "variable `{var_name}` is static (no time dimension)"
                        )));
                    }
                } else if !flat {
                    let values = read_map_time_slice(&base_src, &var_name, ti)?;
                    let loc = info.scalar_location().ok_or_else(|| {
                        D3dError::UnsupportedFormat(format!(
                            "variable `{var_name}` has unsupported location `{}`",
                            info.location
                        ))
                    })?;
                    let mut locked_json = Value::Null;
                    if spec.range.is_none()
                        && spec.auto_percentile.is_none()
                        && ws_style.and_then(|s| s.range_min).is_none()
                        && let Ok((lo, hi, samples)) =
                            compute_global_range(&base_src, &var_name, None, 2.0, 98.0)
                    {
                        time_locked_range = Some((lo, hi));
                        locked_json = json!({
                            "range_min": lo,
                            "range_max": hi,
                            "sample_steps": samples,
                            "percentiles": [2.0, 98.0]
                        });
                    }
                    time_meta = Some(json!({
                        "index": ti,
                        "iso": axis.iso_utc(ti),
                        "variable": var_name,
                        "location": info.location,
                        "units": info.units,
                        "count": axis.len(),
                        "locked_range": locked_json,
                    }));
                    time_scalar = Some((loc, var_name.clone(), info.units.clone(), values));
                }
            } else if explicit {
                return Err(D3dError::Validation(
                    "map file has no time-varying variables (mesh2d_s1/node/edge)".into(),
                ));
            }
        }
    } else if spec.time.is_some() || spec.var.is_some() {
        let what = if spec.var.is_some() && spec.time.is_none() {
            "`--var` requires a *_map.nc file with a CF time axis"
        } else {
            "time slicing (`--time`) requires a *_map.nc file with a CF time axis"
        };
        return Err(D3dError::UnsupportedFormat(what.into()));
    }

    let mut scalar_data: Option<(ScalarLocation, String, String, Vec<f32>)> = time_scalar;
    if scalar_data.is_none() && !flat {
        match scalar_choice.as_str() {
            "z" | "node_z" | "bathymetry" | "" => {
                if let Some(zs) = &mesh.node_z {
                    let values: Vec<f32> = zs.iter().map(|&v| v as f32).collect();
                    if values.iter().any(|v| v.is_finite()) {
                        scalar_data = Some((ScalarLocation::Node, "z".into(), "m".into(), values));
                    }
                }
            }
            "area" | "face_area" => {
                let d = derive_scalars(&mesh, None)?;
                let values: Vec<f32> = d.face_area.values.iter().map(|&v| v as f32).collect();
                scalar_data = Some((ScalarLocation::Face, "area".into(), "m2".into(), values));
            }
            "edge_length" => {
                let d = derive_scalars(&mesh, None)?;
                let values: Vec<f32> = d.edge_length.values.iter().map(|&v| v as f32).collect();
                scalar_data = Some((
                    ScalarLocation::Edge,
                    "edge_length".into(),
                    "m".into(),
                    values,
                ));
            }
            other => {
                return Err(D3dError::BadArgs(format!(
                    "unknown scalar `{other}` for render (z|area|edge_length|flat)"
                )));
            }
        }
    }

    let (mut range_min, mut range_max) = if let Some(r) = &spec.range {
        let parts: Vec<f64> = r
            .split(',')
            .map(|t| t.trim().parse::<f64>())
            .collect::<Result<Vec<_>, _>>()
            .map_err(|_| D3dError::BadArgs("--range needs two numbers min,max".into()))?;
        if parts.len() != 2 {
            return Err(D3dError::BadArgs(
                "--range needs two numbers min,max".into(),
            ));
        }
        (Some(parts[0]), Some(parts[1]))
    } else {
        (
            ws_style.and_then(|s| s.range_min),
            ws_style.and_then(|s| s.range_max),
        )
    };
    if let (None, None, Some((lo, hi))) = (range_min, range_max, time_locked_range) {
        range_min = Some(lo);
        range_max = Some(hi);
    }
    let auto_percentile = if let Some(ap) = &spec.auto_percentile {
        let parts: Vec<f64> = ap
            .split(',')
            .map(|t| t.trim().parse::<f64>())
            .collect::<Result<Vec<_>, _>>()
            .map_err(|_| D3dError::BadArgs("--auto-percentile needs two numbers lo,hi".into()))?;
        if parts.len() != 2 {
            return Err(D3dError::BadArgs(
                "--auto-percentile needs two numbers lo,hi".into(),
            ));
        }
        Some((parts[0], parts[1]))
    } else {
        None
    };
    let stretch = match &spec.stretch {
        Some(s) => parse_stretch(s)?,
        None => ws_style.map(|s| s.stretch).unwrap_or_default(),
    };
    let reverse = spec.reverse || ws_style.is_some_and(|s| s.reverse);
    let opacity = ws_style
        .map(|s| s.opacity)
        .filter(|v| *v > 0.0 && *v <= 1.0)
        .unwrap_or(1.0);

    let mut resolved_scalar: Option<Value> = None;
    let (rgba, stats) = if let (Some((domain, name, units, values)), Some(cmap)) = (
        scalar_data,
        if flat {
            None
        } else {
            Colormap::parse(&colormap_name)
        },
    ) {
        let node_time_slice = time_meta.is_some() && domain == ScalarLocation::Node;
        let scalar_opts = ScalarRenderOptions {
            domain,
            name: name.clone(),
            units: units.clone(),
            values: values.clone(),
            colormap: cmap,
            reverse,
            stretch,
            range_min,
            range_max,
            auto_percentile,
            clip: ws_style.is_none_or(|s| s.clip),
            show_nan_swatch: ws_style.is_none_or(|s| s.show_nan_swatch),
            nan_color: [0.33, 0.37, 0.41],
            opacity,
            draw_edges: lo.draw_edges || matches!(layer_kind, Some(LayerKind::MeshEdges)),
            force_edges: lo.force_edges,
        };
        overlays.nan_swatch = ws_style.is_none_or(|s| s.show_nan_swatch);
        let (rgba, stats, style) = if node_time_slice {
            // Time-varying node slices must not use the static preview raster.
            let style = scalar_opts.resolve_style();
            gpu.write_scalar_slice(&ctx.queue, ScalarLocation::Node, &values);
            let draw_opts = LayerDrawOptions {
                draw_fill: true,
                draw_edges: lo.draw_edges,
                force_edges: lo.force_edges,
                use_preview: false,
                scalar: style.clone(),
                ..Default::default()
            };
            let (rgba, stats) = renderer
                .render_to_image(
                    &ctx.device,
                    &ctx.queue,
                    &gpu,
                    &camera,
                    &draw_opts,
                    decision,
                    &overlays,
                    (w, h),
                    clear,
                )
                .map_err(map_render_err)?;
            (rgba, stats, style)
        } else {
            renderer
                .render_to_image_with_style(
                    &ctx.device,
                    &ctx.queue,
                    &mut gpu,
                    &camera,
                    &scalar_opts,
                    decision,
                    &overlays,
                    (w, h),
                    clear,
                )
                .map_err(map_render_err)?
        };
        resolved_scalar = Some(json!({
            "active": style.active,
            "domain": style.domain,
            "name": style.name,
            "units": style.units,
            "colormap": style.colormap.id(),
            "reverse": style.reverse,
            "stretch": style.stretch,
            "range_min": style.range_min,
            "range_max": style.range_max,
        }));
        (rgba, stats)
    } else {
        if !flat
            && !colormap_name.eq_ignore_ascii_case("bathymetry")
            && Colormap::parse(&colormap_name).is_none()
        {
            return Err(D3dError::BadArgs(format!(
                "unknown colormap `{colormap_name}` (bathymetry|viridis|turbo|inferno|grayscale|flat)"
            )));
        }
        // No valid scalar (e.g. all-fill z or `--colormap flat`): a colorbar would have
        // no meaning, so suppress it for the flat-fill fallback.
        overlays.colorbar = false;
        let (rgba, stats) = renderer
            .render_to_image(
                &ctx.device,
                &ctx.queue,
                &gpu,
                &camera,
                &lo,
                decision,
                &overlays,
                (w, h),
                clear,
            )
            .map_err(map_render_err)?;
        (rgba, stats)
    };
    let png = write_png(w, h, &rgba).map_err(map_render_err)?;
    if let Some(parent) = spec.out.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(&spec.out, &png)?;
    let load_ms = t0.elapsed().as_secs_f64() * 1000.0;

    if let Some(ws_path) = &spec.save_workspace {
        let ws = Workspace {
            overlays: overlays.clone(),
            layers: vec![LayerSpec {
                id: "grid".into(),
                name: spec
                    .input
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("grid")
                    .to_string(),
                source: spec.input.display().to_string(),
                kind: LayerKind::MeshFill,
                visible: true,
                style: StyleSpec {
                    opacity: 1.0,
                    ..Default::default()
                },
                scalar: Some("z".into()),
                time_axis: None,
            }],
            ..Default::default()
        };
        workspace_write(ws_path, &ws)?;
    }

    let mut out = json!({
        "schema_version": SCHEMA_VERSION,
        "ok": true,
        "command": "render",
        "input": spec.input.display().to_string(),
        "out": spec.out.display().to_string(),
        "width": w,
        "height": h,
        "png_bytes": png.len(),
        "pixel_hash": fnv1a64_hex(&rgba),
        "pixel_hash_kind": "fnv1a64",
        "adapter": { "name": ctx.report.name, "backend": ctx.report.backend, "device_type": ctx.report.device_type },
        "stats": {
            "visible_tiles": stats.visible_tiles,
            "total_tiles": stats.total_tiles,
            "uploaded_tiles": stats.uploaded_tiles,
            "triangles_submitted": stats.triangles_submitted,
            "lines_submitted": stats.lines_submitted,
            "used_preview": stats.used_preview,
            "drew_edges": stats.drew_edges,
            "drew_nodes": stats.drew_nodes,
            "sample_count": stats.sample_count,
            "gpu_bytes": stats.gpu_bytes,
            "edges_lod_hidden": stats.edges_lod_hidden,
            "geom_uploads_since_style": stats.geom_uploads_since_style,
        },
        "style": {
            "colormap": spec.colormap,
            "range": spec.range,
            "auto_percentile": spec.auto_percentile,
            "stretch": spec.stretch,
            "theme": spec.theme,
            "layers": spec.layers,
        },
        "scalar": resolved_scalar,
        "time": time_meta,
    });
    if !cli.no_timing {
        out["timing"] = json!({ "load_ms": load_ms });
    }
    Ok(out)
}

fn render_xyz_points(
    cli: &Cli,
    spec: &RenderSpec,
    layer: Option<&LayerSpec>,
    ws: Option<&Workspace>,
    src: &Path,
) -> Result<Value, D3dError> {
    let t0 = Instant::now();
    if spec.time.is_some() {
        return Err(D3dError::UnsupportedFormat(
            "time slicing (`--time`) requires a *_map.nc file with a CF time axis".into(),
        ));
    }
    if let Some(var) = &spec.var
        && !matches!(var.as_str(), "z" | "node_z" | "bathymetry" | "")
    {
        return Err(D3dError::UnsupportedFormat(format!(
            "XYZ point cloud has only scalar `z` (got `--var {var}`)"
        )));
    }
    let quality_mode = parse_quality(spec.quality.as_deref().unwrap_or("auto"))?;
    let cloud = d3d_core::xyz::read_xyz_points(src)?;
    let is_geo = cloud.stats.crs.is_geographic();
    let (w, h) = (spec.width.unwrap_or(1280), spec.height.unwrap_or(800));
    if !(1..=16384).contains(&w) || !(1..=16384).contains(&h) {
        return Err(D3dError::BadArgs(format!(
            "render dimensions must be 1..=16384 (got {w}x{h})"
        )));
    }
    let ws_style = layer.map(|l| &l.style);
    let colormap_name = spec
        .colormap
        .clone()
        .or_else(|| {
            ws_style
                .map(|s| s.colormap.clone())
                .filter(|s| !s.is_empty())
        })
        .unwrap_or_else(|| "bathymetry".into());
    if matches!(
        colormap_name.to_ascii_lowercase().as_str(),
        "flat" | "none" | "off"
    ) {
        return Err(D3dError::BadArgs(
            "flat colormap is not supported for XYZ point clouds (points are colored by z)".into(),
        ));
    }
    let cmap = Colormap::parse(&colormap_name).ok_or_else(|| {
        D3dError::BadArgs(format!(
            "unknown colormap `{colormap_name}` (bathymetry|viridis|turbo|inferno|grayscale)"
        ))
    })?;
    let range = if let Some(r) = &spec.range {
        let parts: Vec<f64> = r
            .split(',')
            .map(|t| t.trim().parse::<f64>())
            .collect::<Result<Vec<_>, _>>()
            .map_err(|_| D3dError::BadArgs("--range needs two numbers min,max".into()))?;
        if parts.len() != 2 {
            return Err(D3dError::BadArgs(
                "--range needs two numbers min,max".into(),
            ));
        }
        (Some(parts[0]), Some(parts[1]))
    } else {
        (
            ws_style.and_then(|s| s.range_min),
            ws_style.and_then(|s| s.range_max),
        )
    };
    let auto_percentile = if let Some(ap) = &spec.auto_percentile {
        let parts: Vec<f64> = ap
            .split(',')
            .map(|t| t.trim().parse::<f64>())
            .collect::<Result<Vec<_>, _>>()
            .map_err(|_| D3dError::BadArgs("--auto-percentile needs two numbers lo,hi".into()))?;
        if parts.len() != 2 {
            return Err(D3dError::BadArgs(
                "--auto-percentile needs two numbers lo,hi".into(),
            ));
        }
        Some((parts[0], parts[1]))
    } else {
        None
    };
    let stretch = match &spec.stretch {
        Some(s) => parse_stretch(s)?,
        None => ws_style.map(|s| s.stretch).unwrap_or_default(),
    };
    let reverse = spec.reverse || ws_style.is_some_and(|s| s.reverse);
    let opacity = ws_style
        .map(|s| s.opacity)
        .filter(|v| *v > 0.0 && *v <= 1.0)
        .unwrap_or(1.0);
    let point_size = ws_style
        .map(|s| s.point_size)
        .filter(|v| *v > 0.0)
        .unwrap_or(2.5)
        .clamp(1.0, 16.0);
    let zvals: Vec<f32> = cloud.points.iter().map(|p| p[2] as f32).collect();
    let scalar_opts = ScalarRenderOptions {
        domain: ScalarLocation::Node,
        name: "z".into(),
        units: "m".into(),
        values: zvals,
        colormap: cmap,
        reverse,
        stretch,
        range_min: range.0,
        range_max: range.1,
        auto_percentile,
        clip: ws_style.is_none_or(|s| s.clip),
        show_nan_swatch: ws_style.is_none_or(|s| s.show_nan_swatch),
        nan_color: [0.33, 0.37, 0.41],
        opacity,
        draw_edges: false,
        force_edges: false,
    };
    let style = scalar_opts.resolve_style();

    let opts = adapter_opts(cli);
    let ctx = GpuContext::new(&opts).map_err(map_render_err)?;
    let mut renderer = SceneRenderer::new(&ctx.device);
    let points = renderer.create_point_cloud_resource(&ctx.device, &cloud.points, is_geo);
    let uniforms = renderer.create_layer_uniforms(&ctx.device);
    let bounds: TileAabb = if let Some(bb) = &spec.bbox {
        let nums: Vec<f64> = bb
            .split(',')
            .map(|t| t.trim().parse::<f64>())
            .collect::<Result<Vec<_>, _>>()
            .map_err(|_| D3dError::BadArgs("--bbox needs 4 numbers x0,y0,x1,y1".into()))?;
        if nums.len() != 4 {
            return Err(D3dError::BadArgs(
                "--bbox needs 4 numbers x0,y0,x1,y1".into(),
            ));
        }
        let (a, b) = if is_geo {
            let a = d3d_core::geo::web_mercator_xy(nums[0], nums[1]);
            let b = d3d_core::geo::web_mercator_xy(nums[2], nums[3]);
            (a, b)
        } else {
            ([nums[0], nums[1]], [nums[2], nums[3]])
        };
        TileAabb {
            min_x: a[0].min(b[0]),
            max_x: a[0].max(b[0]),
            min_y: a[1].min(b[1]),
            max_y: a[1].max(b[1]),
        }
    } else {
        points.bounds
    };
    let camera = Camera2D::fit_bounds(bounds, w as f64, h as f64, 0.04);
    let decision = QualityGovernor::default().decide(quality_mode);
    let mut overlays = OverlayConfig {
        colorbar: spec.colorbar,
        scale_bar: spec.scale_bar,
        graticule: spec.graticule,
        title: None,
        timestamp: None,
        nan_swatch: style.show_nan_swatch,
    };
    if let Some(ws) = ws {
        overlays.colorbar |= ws.overlays.colorbar;
        overlays.scale_bar |= ws.overlays.scale_bar;
        overlays.graticule |= ws.overlays.graticule;
        if let Some(t) = &ws.overlays.title {
            overlays.title = Some(t.clone());
        }
        if let Some(t) = &ws.overlays.timestamp {
            overlays.timestamp = Some(t.clone());
        }
    }
    let clear = wgpu::Color {
        r: 0.045,
        g: 0.055,
        b: 0.075,
        a: 1.0,
    };
    let draw = SceneLayerDraw::Points {
        points: &points,
        uniforms: &uniforms,
        style: &style,
        point_size,
    };
    let (rgba, mut stats) = renderer
        .render_layers_to_image(
            &ctx.device,
            &ctx.queue,
            &[draw],
            &camera,
            decision,
            &overlays,
            Some(&style),
            (w, h),
            clear,
        )
        .map_err(map_render_err)?;
    stats.gpu_bytes = points.gpu_bytes;
    let png = write_png(w, h, &rgba).map_err(map_render_err)?;
    if let Some(parent) = spec.out.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(&spec.out, &png)?;
    let load_ms = t0.elapsed().as_secs_f64() * 1000.0;

    if let Some(ws_path) = &spec.save_workspace {
        let ws = Workspace {
            overlays: overlays.clone(),
            layers: vec![LayerSpec {
                id: "points".into(),
                name: spec
                    .input
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("points")
                    .to_string(),
                source: spec.input.display().to_string(),
                kind: LayerKind::Points,
                visible: true,
                style: ws_style
                    .cloned()
                    .unwrap_or_else(|| d3d_core::types::StyleSpec {
                        colormap: colormap_name.clone(),
                        point_size,
                        opacity,
                        ..Default::default()
                    }),
                scalar: Some("z".into()),
                time_axis: None,
            }],
            ..Default::default()
        };
        workspace_write(ws_path, &ws)?;
    }

    let mut out = json!({
        "schema_version": SCHEMA_VERSION,
        "ok": true,
        "command": "render",
        "input": spec.input.display().to_string(),
        "out": spec.out.display().to_string(),
        "width": w,
        "height": h,
        "png_bytes": png.len(),
        "pixel_hash": fnv1a64_hex(&rgba),
        "pixel_hash_kind": "fnv1a64",
        "geometry": "points",
        "points": cloud.stats.points,
        "adapter": { "name": ctx.report.name, "backend": ctx.report.backend, "device_type": ctx.report.device_type },
        "stats": {
            "visible_tiles": stats.visible_tiles,
            "total_tiles": stats.total_tiles,
            "uploaded_tiles": stats.uploaded_tiles,
            "triangles_submitted": stats.triangles_submitted,
            "lines_submitted": stats.lines_submitted,
            "points_submitted": stats.points_submitted,
            "used_preview": stats.used_preview,
            "drew_edges": stats.drew_edges,
            "drew_nodes": stats.drew_nodes,
            "sample_count": stats.sample_count,
            "gpu_bytes": stats.gpu_bytes,
            "edges_lod_hidden": stats.edges_lod_hidden,
            "geom_uploads_since_style": stats.geom_uploads_since_style,
        },
        "style": {
            "colormap": spec.colormap,
            "range": spec.range,
            "auto_percentile": spec.auto_percentile,
            "stretch": spec.stretch,
            "theme": spec.theme,
            "layers": spec.layers,
        },
        "scalar": {
            "active": style.active,
            "domain": style.domain,
            "name": style.name,
            "units": style.units,
            "colormap": style.colormap.id(),
            "reverse": style.reverse,
            "stretch": style.stretch,
            "range_min": style.range_min,
            "range_max": style.range_max,
        },
        "time": Value::Null,
    });
    if !cli.no_timing {
        out["timing"] = json!({ "load_ms": load_ms });
    }
    Ok(out)
}

fn time_axis_json(axis: &d3d_core::time::TimeAxis) -> Value {
    let iso = axis.iso_all();
    let bnds_iso: Option<Vec<[String; 2]>> = axis.bnds_secs.as_ref().map(|b| {
        let cal = axis.calendar_kind();
        b.iter()
            .map(|p| {
                [
                    d3d_core::time::format_calendar_secs(p[0], cal),
                    d3d_core::time::format_calendar_secs(p[1], cal),
                ]
            })
            .collect()
    });
    let range = axis.range_secs();
    json!({
        "units": axis.units,
        "calendar": axis.calendar,
        "count": axis.len(),
        "seconds": axis.values_secs,
        "iso": iso,
        "start_iso": iso.first(),
        "end_iso": iso.last(),
        "range_seconds": range.map(|(a, b)| vec![a, b]),
        "range_iso": match (iso.first(), iso.last()) {
            (Some(a), Some(b)) => json!([a, b]),
            _ => Value::Null,
        },
        "bnds_seconds": axis.bnds_secs,
        "bnds_iso": bnds_iso,
    })
}

fn cmd_times(file: &Path) -> Result<Value, D3dError> {
    if !file.exists() {
        return Err(D3dError::Corrupt(format!(
            "file not found: {}",
            file.display()
        )));
    }
    if is_xyz_path(file) {
        return Ok(json!({
            "schema_version": SCHEMA_VERSION,
            "ok": true,
            "command": "times",
            "file": file.display().to_string(),
            "container": "XYZ",
            "geometry": "points",
            "mesh_variable": null,
            "time": null,
            "time_variables": [],
            "variables": [
                {"name": "z", "location": "point", "units": "m", "is_time_varying": false}
            ],
            "note": "XYZ point file is static (no CF time axis)"
        }));
    }
    match inspect_map_file(file) {
        Ok(m) => {
            let time = m.time.as_ref().map(time_axis_json);
            let vars: Vec<Value> = m
                .variables
                .iter()
                .map(|v| {
                    json!({
                        "name": v.name,
                        "location": v.location,
                        "units": v.units,
                        "long_name": v.long_name,
                        "standard_name": v.standard_name,
                        "dims": v.dims,
                        "is_time_varying": v.is_time_varying,
                        "length": v.length,
                    })
                })
                .collect();
            Ok(json!({
                "schema_version": SCHEMA_VERSION,
                "ok": true,
                "command": "times",
                "file": file.display().to_string(),
                "container": m.container,
                "mesh_variable": m.mesh_variable,
                "crs": m.crs,
                "bbox": m.bbox,
                "counts": { "nodes": m.node_count, "faces": m.face_count, "edges": m.edge_count },
                "time": time,
                "time_variables": m.time_variable_names(),
                "variables": vars,
            }))
        }
        Err(D3dError::MissingMeshTopology(_)) => {
            // Non-grid CF file (e.g. *_his.nc station output): expose the time axis + raw vars.
            let axis = read_file_time_axis(file)?;
            let names = list_time_variables_raw(file)?;
            let vars: Vec<Value> = names
                .iter()
                .map(|n| json!({ "name": n, "location": "station", "is_time_varying": true }))
                .collect();
            Ok(json!({
                "schema_version": SCHEMA_VERSION,
                "ok": true,
                "command": "times",
                "file": file.display().to_string(),
                "mesh_variable": null,
                "time": time_axis_json(&axis),
                "time_variables": names,
                "variables": vars,
                "note": "no UGRID mesh topology (station/history file); time axis parsed only",
            }))
        }
        Err(e) => Err(e),
    }
}

fn cmd_stations(file: &Path) -> Result<Value, D3dError> {
    let s = inspect_station_file(file)?;
    Ok(json!({
        "schema_version": SCHEMA_VERSION,
        "ok": true,
        "command": "stations",
        "file": s.path,
        "container": s.container,
        "crs": s.crs,
        "time": s.time.as_ref().map(time_axis_json),
        "stations": s.stations,
        "station_variables": s.station_variables,
        "static_variables": s.static_variables,
        "global_variables": s.global_variables,
    }))
}

fn cmd_series(
    file: &Path,
    station_sel: Option<&str>,
    var_name: &str,
    time_range: Option<&str>,
) -> Result<Value, D3dError> {
    let summary = inspect_station_file(file)?;
    let info = summary.station_var(var_name).cloned().ok_or_else(|| {
        D3dError::Validation(format!("variable `{var_name}` not found in station file"))
    })?;
    let is_station_time = summary.station_variables.iter().any(|v| v.name == var_name);
    let is_static = summary.static_variables.iter().any(|v| v.name == var_name);
    let is_global = summary.global_variables.iter().any(|v| v.name == var_name);

    let station = match station_sel {
        Some(sel) => Some(summary.station(sel).cloned().ok_or_else(|| {
            D3dError::Validation(format!("station `{sel}` not found in history file"))
        })?),
        None => None,
    };

    if is_static {
        let vals = read_station_static_values(file, var_name)?;
        let value: Value = station
            .as_ref()
            .and_then(|st| vals.get(st.index).copied())
            .map(|v| if v.is_finite() { json!(v) } else { Value::Null })
            .unwrap_or(Value::Null);
        let values_json: Value = if station.is_some() {
            Value::Null
        } else {
            json!(vals)
        };
        let station_json: Option<Value> = station.as_ref().map(|st| json!(st));
        return Ok(json!({
            "schema_version": SCHEMA_VERSION,
            "ok": true,
            "command": "series",
            "file": summary.path,
            "station": station_json,
            "var": info,
            "kind": "static",
            "value": value,
            "values": values_json,
            "time": null,
            "time_range": null,
        }));
    }

    let (values, kind) = if is_global {
        if station.is_some() {
            return Err(D3dError::BadArgs(format!(
                "variable `{var_name}` is model-wide (no station dimension); omit --station"
            )));
        }
        (read_global_series(file, var_name)?, "global")
    } else if is_station_time {
        let st = station.as_ref().ok_or_else(|| {
            D3dError::BadArgs(format!(
                "variable `{var_name}` is per-station; pass --station <index|name>"
            ))
        })?;
        (read_station_series(file, var_name, st.index)?, "station")
    } else {
        unreachable!("inspect checked membership in one of the three groups")
    };
    let axis = summary
        .time
        .as_ref()
        .ok_or_else(|| D3dError::UnsupportedFormat("station file has no CF time axis".into()))?;
    if values.len() != axis.len() {
        return Err(D3dError::Corrupt(format!(
            "series length {} does not match time axis length {}",
            values.len(),
            axis.len()
        )));
    }
    let (start, end) = match time_range {
        Some(r) => resolve_time_range(r, axis)?,
        None => (0, axis.len().saturating_sub(1)),
    };
    let end = end.min(axis.len().saturating_sub(1));
    let vals: Vec<Value> = values[start..=end]
        .iter()
        .map(|v| if v.is_finite() { json!(v) } else { Value::Null })
        .collect();
    let finite: Vec<f64> = values[start..=end]
        .iter()
        .copied()
        .filter(|v| v.is_finite())
        .collect();
    let stats = if finite.is_empty() {
        json!({ "count": vals.len(), "finite": 0, "min": null, "max": null, "mean": null })
    } else {
        let min = finite.iter().copied().fold(f64::INFINITY, f64::min);
        let max = finite.iter().copied().fold(f64::NEG_INFINITY, f64::max);
        let mean = finite.iter().sum::<f64>() / finite.len() as f64;
        json!({ "count": vals.len(), "finite": finite.len(), "min": min, "max": max, "mean": mean })
    };
    let iso = axis
        .iso_utc(start)
        .into_iter()
        .chain(axis.iso_utc(end))
        .collect::<Vec<_>>();
    Ok(json!({
        "schema_version": SCHEMA_VERSION,
        "ok": true,
        "command": "series",
        "file": summary.path,
        "kind": kind,
        "station": station,
        "var": info,
        "times_iso": axis.iso_all()[start..=end],
        "times_seconds": &axis.values_secs[start..=end],
        "values": vals,
        "stats": stats,
        "time_range": {
            "start_index": start,
            "end_index": end,
            "start_iso": iso.first().cloned(),
            "end_iso": iso.get(1).cloned(),
        },
    }))
}

/// Parses an inclusive `--time-range a:b` where endpoints may be 0-based indices or ISO-8601
/// UTC timestamps (which themselves contain `:`). Empty endpoints mean start/end.
fn resolve_time_range(
    raw: &str,
    axis: &d3d_core::time::TimeAxis,
) -> Result<(usize, usize), D3dError> {
    let r = raw.trim();
    let nt = axis.len();
    if nt == 0 {
        return Err(D3dError::BadArgs("time axis is empty".into()));
    }
    let resolve = |tok: &str, is_start: bool| -> Option<usize> {
        let t = tok.trim();
        if t.is_empty() {
            return Some(if is_start { 0 } else { nt - 1 });
        }
        axis.resolve_selector(t).ok()
    };
    // Support `a..b` / `a,b` as unambiguous aliases, then any `:` split where both sides resolve.
    let mut candidates: Vec<&str> = Vec::new();
    if r.contains("..") {
        candidates.push("..");
    }
    if r.contains(',') {
        candidates.push(",");
    }
    candidates.push(":");
    for sep in candidates {
        for (idx, _) in r.match_indices(sep) {
            let left = &r[..idx];
            let right = &r[idx + sep.len()..];
            if let (Some(a), Some(b)) = (resolve(left, true), resolve(right, false)) {
                if a > b {
                    return Err(D3dError::BadArgs(format!(
                        "--time-range start {a} is after end {b}"
                    )));
                }
                return Ok((a, b));
            }
        }
    }
    Err(D3dError::BadArgs(format!(
        "--time-range `{raw}` is invalid (use `start:end` with 0-based indices or ISO-8601 UTC timestamps)"
    )))
}

#[allow(clippy::too_many_arguments)]
fn cmd_animate(cli: &Cli) -> Result<Value, D3dError> {
    let Some(Commands::Animate {
        input,
        out,
        width,
        height,
        fps,
        format,
        crf,
        time_range,
        stride,
        var,
        colormap,
        reverse,
        range,
        auto_percentile,
        stretch,
        colorbar,
        scale_bar,
        graticule,
        title,
        no_timestamp,
        edges,
        nodes,
        quality,
        layers,
        progress_jsonl,
        ffmpeg,
    }) = cli.command.as_ref()
    else {
        return Err(D3dError::BadArgs("internal: animate args missing".into()));
    };
    let (w, h) = (width.unwrap_or(1280), height.unwrap_or(800));
    if !(1..=16384).contains(&w) || !(1..=16384).contains(&h) {
        return Err(D3dError::BadArgs(format!(
            "animate dimensions must be 1..=16384 (got {w}x{h})"
        )));
    }
    let fps = fps.unwrap_or(10);
    if fps == 0 {
        return Err(D3dError::BadArgs("--fps must be > 0".into()));
    }
    let crf = crf.unwrap_or(23).min(51);
    let stride = stride.unwrap_or(1).max(1);
    if let Some(e) = edges {
        parse_on_off(e, "edges")?;
    }
    if let Some(n) = nodes {
        parse_on_off(n, "nodes")?;
    }
    let quality_mode = parse_quality(quality.as_deref().unwrap_or("auto"))?;

    let is_workspace = input
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("json"));
    let (mesh, layer, base_src): (Mesh, Option<LayerSpec>, PathBuf) = if is_workspace {
        let ws = workspace_read(input)?;
        let wanted: Option<Vec<String>> = layers
            .as_ref()
            .map(|s| s.split(',').map(|v| v.trim().to_string()).collect());
        let layer = ws
            .layers
            .iter()
            .rev()
            .find(|l| {
                l.visible
                    && !l.source.is_empty()
                    && matches!(
                        l.kind,
                        LayerKind::MeshFill
                            | LayerKind::MeshEdges
                            | LayerKind::MeshNodes
                            | LayerKind::Points
                    )
                    && wanted
                        .as_ref()
                        .is_none_or(|ids| ids.iter().any(|id| id == &l.id))
            })
            .cloned()
            .ok_or_else(|| {
                D3dError::Validation(
                    "workspace has no matching visible mesh layer with a source".into(),
                )
            })?;
        if layer.kind == LayerKind::Points {
            return Err(D3dError::UnsupportedFormat(
                "animate requires a time-varying *_map.nc file with a CF time axis; XYZ point clouds are static".into(),
            ));
        }
        let src = resolve_workspace_source(input, &layer.source);
        let mesh = read_mesh_path(cli, &src)?;
        (mesh, Some(layer), src)
    } else {
        (read_mesh_path(cli, input)?, None, input.clone())
    };
    if is_xyz_path(&base_src) {
        return Err(D3dError::UnsupportedFormat(
            "animate requires a time-varying *_map.nc file with a CF time axis; XYZ point clouds are static"
                .into(),
        ));
    }

    let map = inspect_map_file(&base_src)?;
    let axis = map.time.as_ref().ok_or_else(|| {
        D3dError::UnsupportedFormat(
            "animate requires a time-varying *_map.nc file with a CF time axis".into(),
        )
    })?;
    let nt = axis.len();
    if nt == 0 {
        return Err(D3dError::BadArgs("time axis is empty".into()));
    }
    let (t0, t1) = match time_range {
        Some(r) => resolve_time_range(r, axis)?,
        None => (0, nt - 1),
    };
    let indices: Vec<usize> = (t0..=t1).step_by(stride).collect();
    if indices.is_empty() {
        return Err(D3dError::BadArgs("empty time range".into()));
    }

    let ws_style = layer.as_ref().map(|l| &l.style);
    let ws_scalar_time = layer
        .as_ref()
        .and_then(|l| l.scalar.as_deref())
        .filter(|v| map.variable(v).is_some_and(|vi| vi.is_time_varying))
        .map(String::from);
    let default_var = map
        .time_variable_names()
        .iter()
        .copied()
        .find(|n| *n == "mesh2d_s1")
        .or_else(|| {
            map.variables
                .iter()
                .find(|v| v.is_time_varying && v.location == "face")
                .map(|v| v.name.as_str())
        })
        .or_else(|| map.time_variable_names().first().copied())
        .map(String::from);
    let var_name = var
        .clone()
        .or(ws_scalar_time)
        .or(default_var)
        .ok_or_else(|| D3dError::Validation("map file has no time-varying variables".into()))?;
    let info = map.variable(&var_name).ok_or_else(|| {
        D3dError::BadArgs(format!(
            "variable `{var_name}` not found in map file (use `d3d-cli times`)"
        ))
    })?;
    if !info.is_time_varying {
        return Err(D3dError::BadArgs(format!(
            "variable `{var_name}` is static (no time dimension)"
        )));
    }
    let domain = info.scalar_location().ok_or_else(|| {
        D3dError::UnsupportedFormat(format!(
            "variable `{var_name}` has unsupported location `{}`",
            info.location
        ))
    })?;

    let colormap_name = colormap
        .clone()
        .or_else(|| {
            ws_style
                .map(|s| s.colormap.clone())
                .filter(|s| !s.is_empty())
        })
        .unwrap_or_else(|| "bathymetry".into());
    let cmap = Colormap::parse(&colormap_name).ok_or_else(|| {
        D3dError::BadArgs(format!(
            "unknown colormap `{colormap_name}` (bathymetry|viridis|turbo|inferno|grayscale)"
        ))
    })?;
    let stretch = match stretch {
        Some(s) => parse_stretch(s)?,
        None => ws_style.map(|s| s.stretch).unwrap_or_default(),
    };
    let reverse = *reverse || ws_style.is_some_and(|s| s.reverse);
    let opacity = ws_style
        .map(|s| s.opacity)
        .filter(|v| *v > 0.0 && *v <= 1.0)
        .unwrap_or(1.0);
    let explicit_range = if let Some(r) = range {
        let parts: Vec<f64> = r
            .split(',')
            .map(|t| t.trim().parse::<f64>())
            .collect::<Result<Vec<_>, _>>()
            .map_err(|_| D3dError::BadArgs("--range needs two numbers min,max".into()))?;
        if parts.len() != 2 {
            return Err(D3dError::BadArgs(
                "--range needs two numbers min,max".into(),
            ));
        }
        Some((parts[0], parts[1]))
    } else {
        match (
            ws_style.and_then(|s| s.range_min),
            ws_style.and_then(|s| s.range_max),
        ) {
            (Some(a), Some(b)) => Some((a, b)),
            _ => None,
        }
    };
    let auto_pct: Option<(f64, f64)> = if let Some(ap) = auto_percentile {
        let parts: Vec<f64> = ap
            .split(',')
            .map(|t| t.trim().parse::<f64>())
            .collect::<Result<Vec<_>, _>>()
            .map_err(|_| D3dError::BadArgs("--auto-percentile needs two numbers lo,hi".into()))?;
        if parts.len() != 2 {
            return Err(D3dError::BadArgs(
                "--auto-percentile needs two numbers lo,hi".into(),
            ));
        }
        Some((parts[0], parts[1]))
    } else {
        None
    };
    // Locked global p2-p98 range by default so colours never flicker across frames.
    let mut locked_range = explicit_range;
    let mut locked_range_samples = 0usize;
    let per_frame_range = explicit_range.is_none() && auto_pct.is_some();
    if locked_range.is_none()
        && !per_frame_range
        && let Ok((lo, hi, samples)) = compute_global_range(&base_src, &var_name, None, 2.0, 98.0)
    {
        locked_range = Some((lo, hi));
        locked_range_samples = samples;
    }

    // Output format resolution.
    let fmt = match format.as_deref().map(|s| s.to_ascii_lowercase()) {
        Some(s) => match s.as_str() {
            "mp4" => AnimFormat::Mp4,
            "webm" => AnimFormat::Webm,
            "gif" => AnimFormat::Gif,
            "png" | "png_sequence" | "png-sequence" | "sequence" => AnimFormat::PngSequence,
            other => {
                return Err(D3dError::BadArgs(format!(
                    "unknown animate format `{other}` (mp4|webm|gif|png)"
                )));
            }
        },
        None => match out
            .extension()
            .and_then(|e| e.to_str())
            .map(|s| s.to_ascii_lowercase())
            .as_deref()
        {
            Some("mp4") => AnimFormat::Mp4,
            Some("webm") => AnimFormat::Webm,
            Some("gif") => AnimFormat::Gif,
            _ => AnimFormat::PngSequence,
        },
    };
    let start_encoder = |f: AnimFormat, path: PathBuf| {
        Encoder::start(EncoderOptions {
            format: f,
            width: w,
            height: h,
            fps,
            quality: crf,
            out_path: path,
            ffmpeg_path: ffmpeg.clone(),
        })
    };
    let mut out_used = out.clone();
    let mut used_fallback = false;
    let mut encoder = match start_encoder(fmt, out.clone()) {
        Ok(e) => e,
        Err(D3dError::UnsupportedFormat(msg)) if fmt.requires_ffmpeg() => {
            used_fallback = true;
            let dir = if out.extension().is_some() {
                out.with_extension("frames")
            } else {
                out.clone()
            };
            out_used = dir.clone();
            if !cli.quiet {
                eprintln!(
                    "animate: {msg}; falling back to PNG sequence {}",
                    dir.display()
                );
            }
            start_encoder(AnimFormat::PngSequence, dir)?
        }
        Err(e) => return Err(e),
    };

    // GPU setup once (geometry uploaded once; slices only update scalar buffers).
    let opts = adapter_opts(cli);
    let ctx = GpuContext::new(&opts).map_err(map_render_err)?;
    let mut renderer = SceneRenderer::new(&ctx.device);
    let cpu = build_tiles(&mesh, DEFAULT_TARGET_FACES);
    let mut gpu = renderer.create_mesh_resource(&ctx.device, &ctx.queue, cpu);
    gpu.upload_all(&renderer, &ctx.device, &ctx.queue);
    let camera = Camera2D::fit_bounds(gpu.bounds, w as f64, h as f64, 0.04);
    let decision = QualityGovernor::default().decide(quality_mode);
    let mut lo_draw = LayerDrawOptions::default();
    if let Some(mode) = edges {
        match mode.as_str() {
            "off" => lo_draw.draw_edges = false,
            "on" => {
                lo_draw.draw_edges = true;
                lo_draw.force_edges = true;
            }
            _ => {}
        }
    }
    if let Some(mode) = nodes {
        match mode.as_str() {
            "off" => lo_draw.draw_nodes = false,
            "on" => {
                lo_draw.draw_nodes = true;
                lo_draw.force_nodes = true;
            }
            _ => {}
        }
    }
    let mut ws_overlays: Option<OverlayConfig> = None;
    if is_workspace && let Ok(ws) = workspace_read(input) {
        ws_overlays = Some(ws.overlays);
    }
    let title_text = title
        .clone()
        .or_else(|| {
            ws_overlays
                .as_ref()
                .and_then(|o| o.title.clone())
                .filter(|s| !s.is_empty())
        })
        .or_else(|| {
            let stem = input.file_name().and_then(|n| n.to_str()).unwrap_or("map");
            Some(format!("{var_name} — {stem}"))
        });
    let overlays_base = OverlayConfig {
        colorbar: *colorbar || ws_overlays.as_ref().is_some_and(|o| o.colorbar),
        scale_bar: *scale_bar || ws_overlays.as_ref().is_some_and(|o| o.scale_bar),
        graticule: *graticule || ws_overlays.as_ref().is_some_and(|o| o.graticule),
        title: title_text,
        timestamp: None,
        nan_swatch: ws_style.is_none_or(|s| s.show_nan_swatch),
    };
    let clear = wgpu::Color {
        r: 0.045,
        g: 0.055,
        b: 0.075,
        a: 1.0,
    };
    let total = indices.len();
    let start_time = Instant::now();
    let mut first_iso: Option<String> = None;
    let mut last_iso: Option<String> = None;
    for (fi, &ti) in indices.iter().enumerate() {
        if let Some(secs) = cli.timeout
            && (secs == 0 || start_time.elapsed().as_secs() >= secs)
        {
            encoder.cancel();
            return Err(D3dError::Timeout("animation cancelled by --timeout".into()));
        }
        let values = read_map_time_slice(&base_src, &var_name, ti)?;
        let (rmin, rmax) = if per_frame_range {
            (None, None)
        } else {
            match locked_range {
                Some((a, b)) => (Some(a), Some(b)),
                None => (None, None),
            }
        };
        let scalar_opts = ScalarRenderOptions {
            domain,
            name: var_name.clone(),
            units: info.units.clone(),
            values: values.clone(),
            colormap: cmap,
            reverse,
            stretch,
            range_min: rmin,
            range_max: rmax,
            auto_percentile: if per_frame_range { auto_pct } else { None },
            clip: ws_style.is_none_or(|s| s.clip),
            show_nan_swatch: ws_style.is_none_or(|s| s.show_nan_swatch),
            nan_color: [0.33, 0.37, 0.41],
            opacity,
            draw_edges: lo_draw.draw_edges || domain == ScalarLocation::Edge,
            force_edges: lo_draw.force_edges,
        };
        let iso = axis.iso_utc(ti).unwrap_or_default();
        if first_iso.is_none() {
            first_iso = Some(iso.clone());
        }
        last_iso = Some(iso.clone());
        let mut overlays = overlays_base.clone();
        if !no_timestamp {
            overlays.timestamp = Some(format!("{iso}  ·  {var_name}"));
        }
        // Colorbar needs a title/name; renderer draws from ScalarStyle (name + units).
        let rgba = if domain == ScalarLocation::Node {
            // Node time slices must never use the static preview raster.
            let style = scalar_opts.resolve_style();
            gpu.write_scalar_slice(&ctx.queue, ScalarLocation::Node, &values);
            let draw_opts = LayerDrawOptions {
                draw_fill: true,
                draw_edges: lo_draw.draw_edges,
                force_edges: lo_draw.force_edges,
                use_preview: false,
                scalar: style,
                ..Default::default()
            };
            let (rgba, _stats) = renderer
                .render_to_image(
                    &ctx.device,
                    &ctx.queue,
                    &gpu,
                    &camera,
                    &draw_opts,
                    decision,
                    &overlays,
                    (w, h),
                    clear,
                )
                .map_err(map_render_err)?;
            rgba
        } else {
            let (rgba, _stats, _style) = renderer
                .render_to_image_with_style(
                    &ctx.device,
                    &ctx.queue,
                    &mut gpu,
                    &camera,
                    &scalar_opts,
                    decision,
                    &overlays,
                    (w, h),
                    clear,
                )
                .map_err(map_render_err)?;
            rgba
        };
        encoder.push_frame(&rgba)?;
        let elapsed = start_time.elapsed().as_secs_f64();
        if *progress_jsonl {
            let eta = if fi + 1 < total {
                elapsed / (fi + 1) as f64 * (total - fi - 1) as f64
            } else {
                0.0
            };
            eprintln!(
                "{}",
                json!({
                    "type": "progress",
                    "frame": fi + 1,
                    "total": total,
                    "time_index": ti,
                    "iso": iso,
                    "elapsed_s": elapsed,
                    "eta_s": eta,
                })
            );
        } else if !cli.quiet && (fi == 0 || (fi + 1) % 10 == 0 || fi + 1 == total) {
            eprintln!("animate: {}/{} t={ti} {iso}", fi + 1, total);
        }
    }
    let report = encoder.finish()?;
    let elapsed_ms = start_time.elapsed().as_secs_f64() * 1000.0;
    Ok(json!({
        "schema_version": SCHEMA_VERSION,
        "ok": true,
        "command": "animate",
        "input": input.display().to_string(),
        "out": out_used.display().to_string(),
        "out_requested": out.display().to_string(),
        "format": report.format,
        "width": w,
        "height": h,
        "fps": fps,
        "crf": crf,
        "frames": report.frames,
        "duration_s": report.duration_s,
        "bytes": report.bytes,
        "hash": report.hash,
        "hash_kind": "fnv1a64_rgba_frames",
        "used_fallback": used_fallback || report.used_fallback,
        "variable": var_name,
        "location": info.location,
        "units": info.units,
        "time_indices": indices,
        "time_count": nt,
        "first_iso": first_iso,
        "last_iso": last_iso,
        "locked_range": locked_range.map(|(a, b)| json!({"range_min": a, "range_max": b, "sample_steps": locked_range_samples})),
        "per_frame_range": per_frame_range,
        "colormap": colormap_name,
        "stretch": stretch,
        "reverse": reverse,
        "scale_bar": overlays_base.scale_bar,
        "graticule": overlays_base.graticule,
        "adapter": { "name": ctx.report.name, "backend": ctx.report.backend, "device_type": ctx.report.device_type },
        "elapsed_ms": elapsed_ms,
    }))
}

fn cmd_render(cli: &Cli) -> Result<Value, D3dError> {
    let spec = render_spec_from_cmd(cli)
        .ok_or_else(|| D3dError::BadArgs("internal: render spec missing".into()))?;
    render_spec_execute(cli, &spec)
}

fn describe_value() -> Value {
    json!({
        "schema_version": SCHEMA_VERSION,
        "ok": true,
        "command": "describe",
        "name": "d3d-cli",
        "version": env!("CARGO_PKG_VERSION"),
        "global_flags": ["--json", "--quiet", "--backend", "--adapter", "--timeout", "--no-timing", "--describe"],
        "exit_codes": {
            "0": "ok", "1": "IO/runtime", "2": "bad args",
            "3": "missing mesh topology/unsupported format", "4": "CRS mismatch",
            "5": "missing file/corrupt workspace", "6": "no suitable adapter/GPU",
            "7": "validation failed", "8": "timeout/cancelled"
        },
        "contract": {
            "stdout": "single JSON object with --json; logs/progress only stderr/file",
            "input_formats": "UGRID NetCDF (*_net.nc/*_map.nc/*_his.nc, NETCDF3/4), ASCII XYZ point clouds (*.xyz, raw scatter points colored by z; no mesh/grid), .d3dv.json workspaces",
            "workspace_schema_version": SCHEMA_VERSION,
            "workspace_file": ".d3dv.json (shared d3d-core serde schema; atomic writes)",
            "batch_script": "JSON array of {op,file,...} or {\"ops\":[...]}; ops: inspect|stats|validate|query|render; files loaded once",
            "points_input": "JSON array [[lon,lat],...] | CSV file | lon,lat;lon,lat",
            "index_base": "face/node ids are 0-based",
        },
        "commands": {
            "inspect": {"args": ["file", "--all-vars"], "output": "classification, counts, crs, bbox, fill_values, time_axis, data_variables, timing.load_ms"},
            "times": {"args": ["file"], "output": "time{units,calendar,count,seconds,iso,bnds_iso,range_iso,range_seconds} + variables[{name,location,units,long_name,is_time_varying,length}]"},
            "stations": {"args": ["file"], "output": "stations[{index,name,id,x,y}], crs, time, station_variables[], static_variables[], global_variables[]"},
            "series": {"args": ["file", "--station idx|name", "--var name", "--time-range a:b"], "output": "kind(station|global|static), station, var, times_iso, times_seconds, values (null for fill/NaN), stats, time_range"},
            "stats": {"args": ["file", "--var z|x|y|area|edge_length|<column>", "--percentiles"], "output": "count, missing, min, p5, mean, median, p90, p95, max"},
            "validate": {"args": ["file", "--strict"], "output": "report.valid, report.issues; --strict exits 7 when invalid"},
            "query": {"args": ["file", "--lon X --lat Y | --face ID | --node ID | --points ..."], "output": "mesh: hit, face{face_id,nodes,centroid,z,area_m2}, nearest_node; XYZ: hit, nearest_point{index,x,y,z,distance}; CPU only (no GPU)"},
            "render": {"args": ["input", "-o out.png", "--width/--height", "--bbox|--fit", "--colormap", "--range|--auto-percentile", "--stretch", "--colorbar", "--scale-bar", "--graticule", "--edges", "--nodes", "--theme", "--quality", "--time idx|iso", "--var name", "--save-workspace"], "output": "png + pixel hash + scalar/time metadata (XYZ point clouds render raw z-colored points)"},
            "workspace": {"subcommands": ["create", "add-layer", "set-style", "remove-layer", "list", "validate", "inspect"], "kinds": ["mesh_fill", "mesh_edges", "mesh_nodes", "polyline", "stations", "points"], "stretches": ["linear", "symlog", "power"], "color": "optional hex `#RRGGBB` for polyline/boundary layer style (`--color`, `none` clears; defaults follow a distinct palette)", "points": "`.xyz` sources default to kind points (scalar z, --point-size for sprite size)"},
            "animate": {"args": ["input", "-o out.mp4|webm|gif|dir/", "--width/--height", "--fps", "--format mp4|webm|gif|png|png_sequence|png-sequence|sequence", "--crf", "--time-range a:b (indices or ISO UTC; also a..b)", "--stride N", "--var", "--colormap", "--reverse", "--range", "--auto-percentile", "--stretch", "--colorbar", "--scale-bar", "--graticule", "--title", "--no-timestamp", "--edges auto|on|off", "--nodes auto|on|off", "--quality", "--layers id1,id2", "--progress-jsonl", "--ffmpeg path"], "output": "deterministic animation; final JSON output/frames/duration/hash/bytes; PNG sequence fallback when ffmpeg missing"},
            "batch": {"args": ["script.json|-"], "output": "JSON array of per-op results; each file loaded once"},
            "adapters": {"output": "list of wgpu adapters (device_type Cpu = software fallback)"},
            "self-check": {"output": "version, adapters, selected adapter, ffmpeg, netcdf_c_linked, log/config paths"},
            "probe": {"args": ["file", "--all-vars"], "output": "raw netCDF dims/vars/attrs + container"},
            "mcp": {
                "args": [],
                "transport": "stdio, newline-delimited JSON-RPC 2.0; legacy MCP initialize handshake (2024-11-05..2025-11-25; server/discover returns -32601 so auto clients fall back)",
                "output": "MCP server exposing d3dview tools, resources and prompts to AI agents (logs/progress never touch stdout)",
                "tools": mcp::TOOL_NAMES,
                "resources": mcp::RESOURCE_URIS,
                "prompts": mcp::PROMPT_NAMES,
            },
        }
    })
}

fn dispatch(cli: &Cli) -> Result<Outcome, D3dError> {
    if cli.describe || cli.command.is_none() {
        return Ok(Outcome::Ok(describe_value()));
    }
    match cli.command.as_ref().unwrap() {
        Commands::Adapters => cmd_adapters(cli).map(Outcome::Ok),
        Commands::SelfCheck => cmd_self_check(cli).map(Outcome::Ok),
        Commands::Probe { file, all_vars } => cmd_probe(cli, file, *all_vars).map(Outcome::Ok),
        Commands::Inspect { file, all_vars } => cmd_inspect(cli, file, *all_vars).map(Outcome::Ok),
        Commands::Stats { file, var, .. } => cmd_stats(cli, file, var).map(Outcome::Ok),
        Commands::Validate { file, strict } => cmd_validate(cli, file, *strict),
        Commands::Query {
            file,
            lon,
            lat,
            face,
            node,
            points,
        } => cmd_query(cli, file, *lon, *lat, *face, *node, points.as_deref()).map(Outcome::Ok),
        Commands::Times { file } => cmd_times(file).map(Outcome::Ok),
        Commands::Stations { file } => cmd_stations(file).map(Outcome::Ok),
        Commands::Series {
            file,
            station,
            var,
            time_range,
        } => cmd_series(file, station.as_deref(), var, time_range.as_deref()).map(Outcome::Ok),
        Commands::Animate { .. } => cmd_animate(cli).map(Outcome::Ok),
        Commands::Render { .. } => cmd_render(cli).map(Outcome::Ok),
        Commands::Workspace { cmd } => cmd_workspace(cli, cmd).map(Outcome::Ok),
        Commands::Batch { script } => cmd_batch(cli, script).map(Outcome::Ok),
        Commands::Mcp => Err(D3dError::BadArgs(
            "mcp runs as a stdio server; invoke `d3d-cli mcp` directly".into(),
        )),
        Commands::Describe => Ok(Outcome::Ok(describe_value())),
    }
}

fn print_plain(cli: &Cli, value: &Value) {
    if cli.json {
        print_json(value);
    } else {
        use std::io::Write as _;
        let text = serde_json::to_string_pretty(value).unwrap_or_default();
        let mut out = std::io::stdout().lock();
        let _ = writeln!(out, "{text}");
    }
}

fn main() -> ProcExitCode {
    let _guard = logging::init_logging("d3d-cli");
    logging::install_panic_hook("d3d-cli");
    let want_json = std::env::args_os().any(|a| a == std::ffi::OsStr::new("--json"));
    let cli = match Cli::try_parse() {
        Ok(c) => c,
        Err(e)
            if matches!(
                e.kind(),
                clap::error::ErrorKind::DisplayHelp | clap::error::ErrorKind::DisplayVersion
            ) =>
        {
            let _ = e.print();
            return ProcExitCode::from(ExitCode::Ok.as_i32() as u8);
        }
        Err(e) => {
            if want_json {
                print_json(&error_json(&e.to_string(), ExitCode::BadArgs));
            } else {
                let _ = e.print();
            }
            return ProcExitCode::from(ExitCode::BadArgs.as_i32() as u8);
        }
    };
    if !cli.describe && matches!(cli.command.as_ref(), Some(Commands::Mcp)) {
        return mcp::serve();
    }
    match dispatch(&cli) {
        Ok(Outcome::Ok(v)) => {
            print_plain(&cli, &v);
            ProcExitCode::from(ExitCode::Ok.as_i32() as u8)
        }
        Ok(Outcome::Fail { value, code }) => {
            print_plain(&cli, &value);
            ProcExitCode::from(code.as_i32() as u8)
        }
        Err(err) => {
            let code = err.exit_code();
            if cli.json {
                print_json(&error_json(&err.to_string(), code));
            } else if !cli.quiet {
                eprintln!("error: {err}");
            }
            ProcExitCode::from(code.as_i32() as u8)
        }
    }
}
