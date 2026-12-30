//! Model Context Protocol (MCP) stdio server for `d3d-cli` (task153).
//!
//! Transport: newline-delimited JSON-RPC 2.0 on stdin/stdout (MCP stdio). We implement the
//! classic `initialize` handshake (protocol revisions 2024-11-05 .. 2025-11-25) and return
//! `-32601` for the 2026-07-28 `server/discover` probe so clients that probe automatically
//! fall back to the legacy handshake.
//!
//! Tools wrap the existing CLI contract by invoking the current executable with `--json`
//! (same JSON objects, error codes and exit codes as agents get from the shell). stdout is
//! reserved for protocol messages; logs go to the log file, diagnostics to stderr.

use std::io::{self, BufRead, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode as ProcExitCode, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{Map, Value, json};

const SERVER_NAME: &str = "d3dview";
const PROTOCOL_VERSIONS: [&str; 4] = ["2024-11-05", "2025-03-26", "2025-06-18", "2025-11-25"];
const LATEST_PROTOCOL_VERSION: &str = "2025-11-25";
const MAX_IMAGE_BYTES: u64 = 8 * 1024 * 1024;

const SKILL_MD: &str = include_str!("../../../skills/d3dview/SKILL.md");
const CLI_MD: &str = include_str!("../../../docs/cli.md");

pub const TOOL_NAMES: &[&str] = &[
    "describe",
    "self_check",
    "adapters",
    "inspect",
    "probe",
    "times",
    "stations",
    "series",
    "stats",
    "validate",
    "query",
    "render",
    "screenshot",
    "animate",
    "workspace",
    "batch",
];
pub const RESOURCE_URIS: &[&str] = &[
    "d3dview://docs/skill",
    "d3dview://docs/cli",
    "d3dview://describe",
];
pub const PROMPT_NAMES: &[&str] = &[
    "inspect_grid",
    "extract_series",
    "render_preview",
    "animate_map",
];

const INSTRUCTIONS: &str = "\
d3dview MCP server for headless Delft3D / D-Flow FM UGRID NetCDF grids (*_net.nc), time-varying maps (*_map.nc), station histories (*_his.nc), ASCII XYZ point clouds (*.xyz, raw scatter points colored by z) and .d3dv.json workspaces.
- Use these tools instead of guessing d3d-cli flags; they return the CLI's JSON contract (schema_version, ok, error{code,kind,message} on failure). Tool failures set isError:true and include the CLI error JSON.
- Start with `inspect` (grid/map/point metadata, counts, CRS, bbox, time axis), `times` (map/his time axis and time-varying variables), or `stations` (station-history metadata), then `stats`, `validate`, `query`, `series`, `render`, `animate`, `workspace` or `batch`.
- Face/node ids and time/station indices are 0-based. Time selectors accept a 0-based index or ISO-8601 UTC timestamp; `time_range` is inclusive (`a:b`, empty side = first/last; ISO timestamps with `:` work). `.xyz` files are raw points (no mesh/grid); clicking a point in the GUI shows its value.
- Inputs are read-only. `render` and `animate` write output files and embed the rendered PNG image in the `render` result when small enough; if `out` is omitted `render` writes a temporary PNG and reports its path.
- Rendering needs a GPU adapter; on headless/CI machines pass backend \"cpu\" (requires a Cpu software adapter such as llvmpipe/lavapipe, otherwise the call fails rather than silently using a GPU).
- Read resources `d3dview://docs/skill` (concise recipes) and `d3dview://docs/cli` (full CLI reference), or call `describe` for live flags/exit codes. Prompt workflows: inspect_grid, extract_series, render_preview, animate_map.
- Report input paths, key counts/CRS/time range, output paths and hashes; never claim success when a tool returned isError:true.";

// ---------------------------------------------------------------------------------------------
// Entry point
// ---------------------------------------------------------------------------------------------

pub fn serve() -> ProcExitCode {
    let stdin = io::stdin();
    let mut stdout = io::stdout().lock();
    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let response = handle_line(trimmed);
        if let Some(resp) = response {
            let text = serde_json::to_string(&resp).unwrap_or_else(|_| {
                r#"{"jsonrpc":"2.0","id":null,"error":{"code":-32603,"message":"serialization error"}}"#.into()
            });
            if writeln!(stdout, "{text}").is_err() || stdout.flush().is_err() {
                // Client closed the pipe: exit cleanly.
                return ProcExitCode::from(0);
            }
        }
    }
    ProcExitCode::from(0)
}

fn handle_line(line: &str) -> Option<Value> {
    let msg: Value = match serde_json::from_str(line) {
        Ok(v) => v,
        Err(e) => {
            return Some(error_response(
                Value::Null,
                -32700,
                format!("Parse error: {e}"),
                None,
            ));
        }
    };
    if let Some(arr) = msg.as_array() {
        let mut responses = Vec::new();
        for item in arr {
            if let Some(resp) = handle_message(item) {
                responses.push(resp);
            }
        }
        if responses.is_empty() {
            return None;
        }
        return Some(Value::Array(responses));
    }
    handle_message(&msg)
}

fn handle_message(msg: &Value) -> Option<Value> {
    let Some(obj) = msg.as_object() else {
        return Some(error_response(
            Value::Null,
            -32600,
            "Invalid Request".into(),
            None,
        ));
    };
    let id = obj.get("id").cloned();
    let Some(method) = obj.get("method").and_then(Value::as_str) else {
        // Response or malformed request; only reply when it has an id.
        return id.map(|id| error_response(id, -32600, "Invalid Request".into(), None));
    };
    // Notifications (no id) never get a response.
    let id = id?;
    let params = obj.get("params").cloned().unwrap_or(Value::Null);
    match dispatch_request(method, &params) {
        Ok(result) => Some(json!({"jsonrpc": "2.0", "id": id, "result": result})),
        Err(err) => Some(error_response(id, err.code, err.message, err.data)),
    }
}

#[derive(Debug)]
struct RpcError {
    code: i64,
    message: String,
    data: Option<Value>,
}

impl RpcError {
    fn new(code: i64, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            data: None,
        }
    }
    fn invalid_params(message: impl Into<String>) -> Self {
        Self::new(-32602, message)
    }
    fn method_not_found(method: &str) -> Self {
        Self::new(-32601, format!("Method not found: {method}"))
    }
    fn internal(message: impl Into<String>) -> Self {
        Self::new(-32603, message)
    }
}

fn error_response(id: Value, code: i64, message: String, data: Option<Value>) -> Value {
    let mut err = json!({"code": code, "message": message});
    if let Some(data) = data {
        err["data"] = data;
    }
    json!({"jsonrpc": "2.0", "id": id, "error": err})
}

fn dispatch_request(method: &str, params: &Value) -> Result<Value, RpcError> {
    match method {
        "initialize" => Ok(handle_initialize(params)),
        "ping" => Ok(json!({})),
        "tools/list" => Ok(json!({"tools": tool_definitions()})),
        "tools/call" => handle_tools_call(params),
        "resources/list" => Ok(json!({"resources": resource_definitions()})),
        "resources/templates/list" => Ok(json!({"resourceTemplates": []})),
        "resources/read" => handle_resources_read(params),
        "prompts/list" => Ok(json!({"prompts": prompt_definitions()})),
        "prompts/get" => handle_prompts_get(params),
        // Legacy/optional methods some clients call; harmless acknowledgements.
        "logging/setLevel" => Ok(json!({})),
        "completion/complete" => Ok(json!({
            "completion": {"values": [], "total": 0, "hasMore": false}
        })),
        // 2026-07-28 probe: decline so `auto` clients fall back to initialize.
        "server/discover" => Err(RpcError::new(
            -32601,
            "Method not found: server/discover (legacy initialize handshake supported up to 2025-11-25)",
        )),
        other => Err(RpcError::method_not_found(other)),
    }
}

fn handle_initialize(params: &Value) -> Value {
    let requested = params
        .get("protocolVersion")
        .and_then(Value::as_str)
        .unwrap_or(LATEST_PROTOCOL_VERSION);
    let version = if PROTOCOL_VERSIONS.contains(&requested) {
        requested
    } else {
        LATEST_PROTOCOL_VERSION
    };
    json!({
        "protocolVersion": version,
        "capabilities": {
            "tools": {"listChanged": false},
            "resources": {"subscribe": false, "listChanged": false},
            "prompts": {"listChanged": false},
        },
        "serverInfo": {"name": SERVER_NAME, "version": env!("CARGO_PKG_VERSION")},
        "instructions": INSTRUCTIONS,
    })
}

// ---------------------------------------------------------------------------------------------
// Arguments and CLI bridge
// ---------------------------------------------------------------------------------------------

struct Args<'a> {
    map: &'a Map<String, Value>,
}

impl<'a> Args<'a> {
    fn value(&self, key: &str) -> Option<&'a Value> {
        self.map.get(key).filter(|v| !v.is_null())
    }
    fn str(&self, key: &str) -> Option<String> {
        match self.value(key)? {
            Value::String(s) => Some(s.clone()),
            Value::Number(n) => Some(n.to_string()),
            _ => None,
        }
    }
    fn req_str(&self, key: &str) -> Result<String, String> {
        self.str(key)
            .filter(|s| !s.is_empty())
            .ok_or_else(|| format!("missing required string argument `{key}`"))
    }
    fn bool(&self, key: &str) -> Option<bool> {
        self.value(key).and_then(Value::as_bool)
    }
    fn number(&self, key: &str) -> Option<f64> {
        match self.value(key)? {
            Value::Number(n) => n.as_f64(),
            Value::String(s) => s.parse().ok(),
            _ => None,
        }
    }
    fn u64(&self, key: &str) -> Option<u64> {
        match self.value(key)? {
            Value::Number(n) => n.as_u64(),
            Value::String(s) => s.parse().ok(),
            _ => None,
        }
    }
    fn opt(&self, key: &str, flag: &str, cmd: &mut Vec<String>) {
        if let Some(v) = self.str(key) {
            cmd.push(flag.into());
            cmd.push(v);
        }
    }
    fn opt_eq(&self, key: &str, flag: &str, cmd: &mut Vec<String>) {
        if let Some(v) = self.str(key) {
            cmd.push(format!("{flag}={v}"));
        }
    }
    fn flag(&self, key: &str, flag: &str, cmd: &mut Vec<String>) {
        if self.bool(key) == Some(true) {
            cmd.push(flag.into());
        }
    }
    fn opt_bool_value(&self, key: &str, flag: &str, cmd: &mut Vec<String>) {
        if let Some(b) = self.bool(key) {
            cmd.push(flag.into());
            cmd.push(if b { "true".into() } else { "false".into() });
        }
    }
}

fn global_flags(a: &Args, no_timing: bool) -> Vec<String> {
    let mut g = Vec::new();
    if no_timing {
        g.push("--no-timing".into());
    }
    if let Some(b) = a.str("backend") {
        g.push("--backend".into());
        g.push(b);
    }
    if let Some(ad) = a.str("adapter") {
        g.push("--adapter".into());
        g.push(ad);
    }
    if let Some(t) = a.u64("timeout") {
        g.push("--timeout".into());
        g.push(t.to_string());
    }
    g
}

struct CliRun {
    status: i32,
    stdout: String,
    stderr: String,
}

fn run_cli(args: &[String], stdin: Option<&str>) -> Result<CliRun, String> {
    let exe = std::env::current_exe()
        .map_err(|e| format!("cannot locate d3d-cli executable for MCP tool call: {e}"))?;
    run_exe(&exe, args, stdin)
}

fn run_exe(exe: &Path, args: &[String], stdin: Option<&str>) -> Result<CliRun, String> {
    let mut cmd = Command::new(exe);
    cmd.args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .stdin(if stdin.is_some() {
            Stdio::piped()
        } else {
            Stdio::null()
        });
    let output = if let Some(input) = stdin {
        let mut child = cmd
            .spawn()
            .map_err(|e| format!("failed to start {}: {e}", exe.display()))?;
        let mut child_in = child
            .stdin
            .take()
            .ok_or_else(|| "failed to open child stdin".to_string())?;
        let data = input.to_string();
        let writer = std::thread::spawn(move || {
            let _ = child_in.write_all(data.as_bytes());
            let _ = child_in.write_all(b"\n");
        });
        let out = child
            .wait_with_output()
            .map_err(|e| format!("{} failed: {e}", exe.display()))?;
        let _ = writer.join();
        out
    } else {
        cmd.output()
            .map_err(|e| format!("failed to start {}: {e}", exe.display()))?
    };
    Ok(CliRun {
        status: output.status.code().unwrap_or(-1),
        stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
    })
}

fn find_d3dview_binary() -> Result<PathBuf, String> {
    if let Some(v) = std::env::var_os("D3DVIEW_BIN") {
        let p = PathBuf::from(v);
        if p.is_file() {
            return Ok(p);
        }
        return Err(format!(
            "D3DVIEW_BIN does not exist or is not a file: {}",
            p.display()
        ));
    }
    let names = ["d3dview.exe", "d3dview"];
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        for name in names {
            let p = dir.join(name);
            if p.is_file() {
                return Ok(p);
            }
        }
    }
    if let Some(paths) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&paths) {
            for name in names {
                let p = dir.join(name);
                if p.is_file() {
                    return Ok(p);
                }
            }
        }
    }
    Err(
        "d3dview GUI executable not found next to d3d-cli or on PATH (set D3DVIEW_BIN to its path)"
            .into(),
    )
}

struct ToolOutput {
    text: String,
    image: Option<(String, String)>,
    is_error: bool,
}

impl ToolOutput {
    fn ok(text: String) -> Self {
        Self {
            text,
            image: None,
            is_error: false,
        }
    }
    fn error(kind: &str, code: i64, message: impl Into<String>) -> Self {
        let text = json!({
            "schema_version": 1,
            "ok": false,
            "error": {"code": code, "kind": kind, "message": message.into()},
        })
        .to_string();
        Self {
            text,
            image: None,
            is_error: true,
        }
    }
    fn into_json(self) -> Value {
        let mut content = vec![json!({"type": "text", "text": self.text})];
        if let Some((data, mime)) = self.image {
            content.push(json!({"type": "image", "data": data, "mimeType": mime}));
        }
        json!({"content": content, "isError": self.is_error})
    }
}

fn tool_output_from_cli(run: CliRun) -> ToolOutput {
    if run.status == 0 {
        let text = if run.stdout.trim().is_empty() {
            "{}".into()
        } else {
            run.stdout.trim().to_string()
        };
        return ToolOutput::ok(text);
    }
    let out = run.stdout.trim();
    if !out.is_empty() && serde_json::from_str::<Value>(out).is_ok() {
        return ToolOutput {
            text: out.to_string(),
            image: None,
            is_error: true,
        };
    }
    let mut msg = run.stderr.trim().to_string();
    if msg.is_empty() {
        msg = out.to_string();
    }
    if msg.is_empty() {
        msg = format!("d3d-cli failed with exit code {}", run.status);
    }
    ToolOutput::error("cli_failed", run.status as i64, msg)
}

fn run_cli_tool(global: Vec<String>, cmd: Vec<String>, stdin: Option<String>) -> ToolOutput {
    let mut args = vec!["--json".to_string()];
    args.extend(global);
    args.extend(cmd);
    match run_cli(&args, stdin.as_deref()) {
        Ok(run) => tool_output_from_cli(run),
        Err(e) => ToolOutput::error("internal", 1, e),
    }
}

static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

fn temp_output_path(kind: &str) -> PathBuf {
    let dir = std::env::temp_dir().join("d3dview-mcp");
    let _ = std::fs::create_dir_all(&dir);
    let n = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    dir.join(format!("{kind}-{}-{ms}-{n}.png", std::process::id()))
}

fn attach_png_image(out: &mut ToolOutput, path: &Path, include: bool) {
    if out.is_error || !include {
        return;
    }
    if let Ok(meta) = std::fs::metadata(path)
        && meta.is_file()
        && meta.len() <= MAX_IMAGE_BYTES
        && let Ok(data) = std::fs::read(path)
    {
        out.image = Some((base64_encode(&data), "image/png".into()));
    }
}

fn base64_encode(data: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let b0 = chunk[0];
        let b1 = chunk.get(1).copied();
        let b2 = chunk.get(2).copied();
        out.push(TABLE[(b0 >> 2) as usize] as char);
        out.push(TABLE[(((b0 & 0x03) << 4) | (b1.unwrap_or(0) >> 4)) as usize] as char);
        if let Some(b1) = b1 {
            out.push(TABLE[(((b1 & 0x0f) << 2) | (b2.unwrap_or(0) >> 6)) as usize] as char);
        } else {
            out.push('=');
        }
        if let Some(b2) = b2 {
            out.push(TABLE[(b2 & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

// ---------------------------------------------------------------------------------------------
// Tools
// ---------------------------------------------------------------------------------------------

fn schema(properties: Value, required: &[&str]) -> Value {
    let mut s = json!({
        "type": "object",
        "properties": properties,
        "additionalProperties": false,
    });
    if !required.is_empty() {
        s["required"] = json!(required);
    }
    s
}

fn tool_def(name: &str, description: &str, input_schema: Value, read_only: bool) -> Value {
    json!({
        "name": name,
        "description": description,
        "inputSchema": input_schema,
        "annotations": {
            "readOnlyHint": read_only,
            "destructiveHint": false,
            "openWorldHint": false,
        },
    })
}

fn backend_prop() -> Value {
    json!({
        "type": "string",
        "enum": ["auto", "vulkan", "gl", "dx12", "cpu"],
        "description": "GPU backend; use \"cpu\" for headless/software Vulkan (llvmpipe/lavapipe), exits with an error if no Cpu adapter exists."
    })
}

fn tool_definitions() -> Vec<Value> {
    vec![
        tool_def(
            "describe",
            "Return the d3d-cli machine-readable command/flag/exit-code reference (also lists this MCP server's tools, resources and prompts). Call this if unsure which commands or flags exist.",
            schema(json!({}), &[]),
            true,
        ),
        tool_def(
            "self_check",
            "Report d3dview/d3d-cli version, wgpu adapters, selected adapter, ffmpeg availability, netcdf linkage and log/config paths. Useful before rendering or animating.",
            schema(
                json!({"backend": backend_prop(), "adapter": {"type": "string", "description": "Adapter name substring or numeric index"}}),
                &[],
            ),
            true,
        ),
        tool_def(
            "adapters",
            "List available wgpu adapters (name, backend, device_type, driver); device_type Cpu is the software fallback. CPU-only metadata call.",
            schema(json!({"backend": backend_prop()}), &[]),
            true,
        ),
        tool_def(
            "inspect",
            "Inspect a UGRID NetCDF grid/map, any NetCDF, or an ASCII XYZ point cloud: container, counts, CRS, bbox, fill values, time axis, data variables (XYZ reports raw point count and z stats). Start with this on a new file. CPU-only, read-only.",
            schema(
                json!({
                    "file": {"type": "string", "description": "Path to the NetCDF file (*_net.nc, *_map.nc, *_his.nc, ...) or ASCII XYZ point file (*.xyz)"},
                    "all_vars": {"type": "boolean", "description": "Include Aux/Index/GridMapping variables (default false)"}
                }),
                &["file"],
            ),
            true,
        ),
        tool_def(
            "probe",
            "Return raw NetCDF metadata (container, dimensions, variables, attributes). By default only mesh2d/time/crs/wgs84 variables; use all_vars for everything. CPU-only.",
            schema(
                json!({
                    "file": {"type": "string", "description": "Path to the NetCDF file"},
                    "all_vars": {"type": "boolean", "description": "Show all variables (default false)"}
                }),
                &["file"],
            ),
            true,
        ),
        tool_def(
            "times",
            "List the CF time axis (count, ISO timestamps, bounds, range) and time-varying variables for a *_map.nc, *_his.nc or static NetCDF. CPU-only; use before render/animate/series time selectors.",
            schema(
                json!({
                    "file": {"type": "string", "description": "Path to a map (*_map.nc), history (*_his.nc) or static NetCDF file"}
                }),
                &["file"],
            ),
            true,
        ),
        tool_def(
            "stations",
            "Inspect a D-Flow FM station-history file (*_his.nc): stations (0-based index, id, name, x, y), CRS, time axis and station/static/global variable metadata. CPU-only.",
            schema(
                json!({
                    "file": {"type": "string", "description": "Path to a *_his.nc station-history file"}
                }),
                &["file"],
            ),
            true,
        ),
        tool_def(
            "series",
            "Read a station/global time series or static station value(s) from a *_his.nc history file. Per-station variables need `station`; model-wide variables omit it. Returns values (null for non-finite), times_iso, times_seconds, stats and time_range (static returns kind/value/values). CPU-only.",
            schema(
                json!({
                    "file": {"type": "string", "description": "Path to a *_his.nc station-history file"},
                    "var": {"type": "string", "description": "Variable name (e.g. waterlevel, velocity, bedlevel, water_balance_Gravitational_Input)"},
                    "station": {"type": "string", "description": "Station index (0-based, as text) or station id/name; required for per-station variables, omit for model-wide variables"},
                    "time_range": {"type": "string", "description": "Inclusive timestep range `a:b` using 0-based indices or ISO-8601 UTC timestamps (empty side = first/last; `a..b`/`a,b` aliases accepted)"}
                }),
                &["file", "var"],
            ),
            true,
        ),
        tool_def(
            "stats",
            "Compute count/missing/min/p5/mean/median/p90/p95/max for grid z (node depth), geodesic WGS84 face area, edge_length, a 1-D numeric NetCDF variable, or point-cloud x/y/z. CPU-only.",
            schema(
                json!({
                    "file": {"type": "string", "description": "Path to a UGRID grid/map NetCDF file or ASCII XYZ point file (*.xyz)"},
                    "var": {"type": "string", "description": "z (default), x/y for XYZ, area (or face_area), edge_length, or a numeric variable name"}
                }),
                &["file"],
            ),
            true,
        ),
        tool_def(
            "validate",
            "Validate UGRID mesh health: isolated_nodes, degenerate_faces, missing_node_z, unknown_crs, edge_self_loops, no_faces. Non-strict reports issues with exit 0; strict makes invalid meshes fail with isError:true.",
            schema(
                json!({
                    "file": {"type": "string", "description": "Path to a UGRID grid/map NetCDF file"},
                    "strict": {"type": "boolean", "description": "Fail (isError) when validation issues exist (default false)"}
                }),
                &["file"],
            ),
            true,
        ),
        tool_def(
            "query",
            "CPU spatial query on a UGRID grid or XYZ point cloud: point lon/lat to containing face + nearest node (nearest raw point for XYZ), lookup face/node by 0-based id (mesh only), or many points. Provide exactly one of (lon+lat), face, node, or points.",
            schema(
                json!({
                    "file": {"type": "string", "description": "Path to a UGRID grid/map NetCDF file or ASCII XYZ point file (*.xyz)"},
                    "lon": {"type": "number", "description": "Longitude/CRS x coordinate (with lat)"},
                    "lat": {"type": "number", "description": "Latitude/CRS y coordinate (with lon)"},
                    "face": {"type": "integer", "minimum": 0, "description": "0-based face id to look up"},
                    "node": {"type": "integer", "minimum": 0, "description": "0-based node id to look up"},
                    "points": {"type": "string", "description": "Many points: JSON array [[lon,lat],...], inline 'lon,lat;lon,lat', or a CSV/whitespace file path"}
                }),
                &["file"],
            ),
            true,
        ),
        tool_def(
            "render",
            "Render a deterministic PNG from a static grid, map time slice, ASCII XYZ point cloud (raw points colored by z), or .d3dv.json workspace using the same renderer as the d3dview GUI. Returns the CLI render JSON (out, png_bytes, pixel_hash, style/scalar/time metadata) plus the PNG image content when possible. `out` is optional (a temp path is used and reported). Headless/CI: pass backend \"cpu\". Inputs are read-only.",
            schema(
                json!({
                    "input": {"type": "string", "description": "Path to a grid/map NetCDF file, ASCII XYZ point file (*.xyz), or .d3dv.json workspace"},
                    "out": {"type": "string", "description": "Output PNG path; if omitted a temp PNG path under <tmp>/d3dview-mcp is generated and reported"},
                    "width": {"type": "integer", "minimum": 1, "maximum": 16384, "description": "Width in pixels (default 1280)"},
                    "height": {"type": "integer", "minimum": 1, "maximum": 16384, "description": "Height in pixels (default 800)"},
                    "bbox": {"type": "string", "description": "Bounding box `x0,y0,x1,y1` in mesh CRS coordinates"},
                    "layers": {"type": "string", "description": "Workspace layer ids to consider, comma-separated"},
                    "colormap": {"type": "string", "enum": ["bathymetry", "viridis", "turbo", "inferno", "grayscale", "flat"], "description": "Colormap (default bathymetry; flat disables scalar coloring)"},
                    "reverse": {"type": "boolean", "description": "Reverse colormap"},
                    "range": {"type": "string", "description": "Explicit color range `min,max`"},
                    "auto_percentile": {"type": "string", "description": "Per-slice percentile range `lo,hi` (disables the map's locked global range)"},
                    "stretch": {"type": "string", "enum": ["linear", "symlog", "power"], "description": "Color stretch (default linear)"},
                    "colorbar": {"type": "boolean", "description": "Draw a colorbar"},
                    "scale_bar": {"type": "boolean", "description": "Draw a scale bar"},
                    "graticule": {"type": "boolean", "description": "Draw a graticule"},
                    "edges": {"type": "string", "enum": ["auto", "on", "off"], "description": "Mesh edge visibility (default auto)"},
                    "nodes": {"type": "string", "enum": ["auto", "on", "off"], "description": "Mesh node visibility (default auto)"},
                    "theme": {"type": "string", "description": "Theme name echoed in style.theme (not applied to rendering)"},
                    "quality": {"type": "string", "enum": ["auto", "high", "balanced", "fast"], "description": "Render quality (default auto)"},
                    "time": {"type": "string", "description": "Map time slice: 0-based index or ISO-8601 UTC timestamp (nearest); default timestep 0"},
                    "var": {"type": "string", "description": "Map-file time-varying variable (default mesh2d_s1 or first time-varying var)"},
                    "save_workspace": {"type": "string", "description": "Write a one-layer .d3dv.json workspace after rendering"},
                    "include_image": {"type": "boolean", "description": "Embed the rendered PNG as MCP image content (default true; PNGs over 8 MiB are omitted)"},
                    "backend": backend_prop(),
                    "adapter": {"type": "string", "description": "Adapter name substring or numeric index"},
                    "timeout": {"type": "integer", "minimum": 0, "description": "Timeout/cancel after N seconds (exit 8)"}
                }),
                &["input"],
            ),
            false,
        ),
        tool_def(
            "screenshot",
            "Capture a full-window screenshot of the d3dview GUI (toolbar, panels, status bar and rendered map) as a PNG. Launches d3dview with the given files, waits for load/upload/render + settle delay, writes the PNG and returns the screenshot JSON (out, width, height, png_bytes, pixel_hash, adapter) plus the PNG image content. Needs a desktop display (Wayland/X11); pass backend \"cpu\" if no GPU adapter is available. Screenshot mode hides transient toasts and does not persist layout/recent changes.",
            schema(
                json!({
                    "out": {"type": "string", "description": "Output PNG path; if omitted a temp path under <tmp>/d3dview-mcp is generated and reported"},
                    "inputs": {"type": "array", "items": {"type": "string"}, "description": "Files/folders to open in d3dview: grids (*_net.nc), maps (*_map.nc), histories (*_his.nc), ASCII XYZ point clouds (*.xyz), overlays (.pli/.ldb/.geojson), .mdu/model folders, workspaces (.d3dv.json). Omit to capture the welcome screen."},
                    "width": {"type": "integer", "minimum": 320, "maximum": 16384, "description": "Window inner width in logical pixels (default 1280; values below the 720 minimum may be clamped by the window manager)"},
                    "height": {"type": "integer", "minimum": 240, "maximum": 16384, "description": "Window inner height in logical pixels (default 800; values below the 480 minimum may be clamped)"},
                    "delay": {"type": "number", "minimum": 0, "description": "Settle delay in seconds after load/render is ready before capture (default 0.75)"},
                    "timeout": {"type": "number", "exclusiveMinimum": 0, "description": "Maximum seconds to wait for load/render/capture (default 60)"},
                    "quality": {"type": "string", "enum": ["auto", "high", "balanced", "fast"], "description": "Initial GUI quality mode (default auto)"},
                    "backend": backend_prop(),
                    "include_image": {"type": "boolean", "description": "Embed the screenshot PNG as MCP image content (default true; PNGs over 8 MiB are omitted)"}
                }),
                &[],
            ),
            false,
        ),
        tool_def(
            "animate",
            "Create a deterministic animation (MP4/WebM/GIF or PNG sequence) from a time-varying *_map.nc file or workspace. If ffmpeg or a codec is missing it exits 0 with a PNG sequence fallback (check format/used_fallback/out). Headless/CI: pass backend \"cpu\".",
            schema(
                json!({
                    "input": {"type": "string", "description": "Path to a time-varying *_map.nc file or .d3dv.json workspace"},
                    "out": {"type": "string", "description": "Output file (.mp4/.webm/.gif) or directory for PNG sequence"},
                    "width": {"type": "integer", "minimum": 1, "maximum": 16384, "description": "Width in pixels (default 1280)"},
                    "height": {"type": "integer", "minimum": 1, "maximum": 16384, "description": "Height in pixels (default 800)"},
                    "fps": {"type": "integer", "minimum": 1, "description": "Frames per second (default 10)"},
                    "format": {"type": "string", "enum": ["mp4", "webm", "gif", "png", "png_sequence"], "description": "Output format (default inferred from out extension)"},
                    "crf": {"type": "integer", "minimum": 0, "maximum": 51, "description": "CRF quality for MP4/WebM (default 23)"},
                    "time_range": {"type": "string", "description": "Inclusive timestep range `a:b` (0-based indices or ISO-8601 UTC; timestamps with `:` work; empty side = first/last)"},
                    "stride": {"type": "integer", "minimum": 1, "description": "Step every Nth timestep (default 1)"},
                    "var": {"type": "string", "description": "Map-file variable name (default mesh2d_s1 or first time-varying var)"},
                    "colormap": {"type": "string", "enum": ["bathymetry", "viridis", "turbo", "inferno", "grayscale"], "description": "Colormap (default bathymetry)"},
                    "reverse": {"type": "boolean", "description": "Reverse colormap"},
                    "range": {"type": "string", "description": "Explicit locked color range `min,max`"},
                    "auto_percentile": {"type": "string", "description": "Per-frame percentile range `lo,hi` (disables locked global range)"},
                    "stretch": {"type": "string", "enum": ["linear", "symlog", "power"], "description": "Color stretch (default linear)"},
                    "colorbar": {"type": "boolean", "description": "Draw a colorbar"},
                    "scale_bar": {"type": "boolean", "description": "Draw a scale bar"},
                    "graticule": {"type": "boolean", "description": "Draw a graticule"},
                    "title": {"type": "string", "description": "Optional burned-in overlay title"},
                    "no_timestamp": {"type": "boolean", "description": "Suppress the per-frame timestamp badge"},
                    "edges": {"type": "string", "enum": ["auto", "on", "off"], "description": "Mesh edge visibility (default auto)"},
                    "nodes": {"type": "string", "enum": ["auto", "on", "off"], "description": "Mesh node visibility (default auto)"},
                    "quality": {"type": "string", "enum": ["auto", "high", "balanced", "fast"], "description": "Render quality (default auto)"},
                    "layers": {"type": "string", "description": "Workspace layer ids to consider, comma-separated"},
                    "backend": backend_prop(),
                    "adapter": {"type": "string", "description": "Adapter name substring or numeric index"},
                    "timeout": {"type": "integer", "minimum": 0, "description": "Timeout/cancel after N seconds (exit 8)"}
                }),
                &["input", "out"],
            ),
            false,
        ),
        tool_def(
            "workspace",
            "Create or edit a .d3dv.json workspace shared with the d3dview GUI, or list/validate/inspect it. Actions: create (force?), add_layer (id, source; optional name/kind/scalar/color/hidden; .xyz sources default to kind points with scalar z), set_style (id; optional style fields including `color` hex `#RRGGBB` for boundary/polyline layers and `point_size` for points), remove_layer (id), list, validate, inspect. New polyline layers get distinct default palette colors. `workspace` is the workspace file path.",
            schema(
                json!({
                    "action": {"type": "string", "enum": ["create", "add_layer", "set_style", "remove_layer", "list", "validate", "inspect"], "description": "Workspace operation"},
                    "workspace": {"type": "string", "description": "Path to the .d3dv.json workspace file"},
                    "force": {"type": "boolean", "description": "create: overwrite an existing workspace"},
                    "id": {"type": "string", "description": "Layer id (add_layer/set_style/remove_layer)"},
                    "name": {"type": "string", "description": "Layer display name (add_layer; defaults to id)"},
                    "source": {"type": "string", "description": "Layer source path (add_layer): NetCDF grid/map/history, .xyz point cloud, .pli/.ldb/.geojson"},
                    "kind": {"type": "string", "enum": ["mesh_fill", "mesh_edges", "mesh_nodes", "polyline", "pli", "stations", "station", "points", "point", "point_cloud"], "description": "Layer kind (add_layer; default mesh_fill, auto-detected as points for .xyz sources)"},
                    "scalar": {"type": "string", "description": "Scalar variable/name (add_layer/set_style): z, area, edge_length or map variable"},
                    "color": {"type": "string", "description": "add_layer/set_style: hex color `#RRGGBB` for boundary/polyline layers (or `none` to clear/default)"},
                    "hidden": {"type": "boolean", "description": "add_layer: add layer hidden"},
                    "colormap": {"type": "string", "description": "set_style: colormap"},
                    "range_min": {"type": "number", "description": "set_style: scalar range minimum"},
                    "range_max": {"type": "number", "description": "set_style: scalar range maximum"},
                    "stretch": {"type": "string", "enum": ["linear", "symlog", "power"], "description": "set_style: stretch"},
                    "reverse": {"type": "boolean", "description": "set_style: reverse colormap"},
                    "opacity": {"type": "number", "description": "set_style: layer opacity 0..1"},
                    "edge_width": {"type": "number", "description": "set_style: edge width"},
                    "point_size": {"type": "number", "description": "set_style: point size"},
                    "clip": {"type": "boolean", "description": "set_style: clip scalar to range"},
                    "show_nan_swatch": {"type": "boolean", "description": "set_style: show NaN/missing swatch"},
                    "backend": backend_prop(),
                    "adapter": {"type": "string", "description": "Adapter name substring or numeric index"},
                    "timeout": {"type": "integer", "minimum": 0, "description": "Timeout/cancel after N seconds (exit 8)"}
                }),
                &["action", "workspace"],
            ),
            false,
        ),
        tool_def(
            "batch",
            "Run multiple ops while loading each file only once. Supply `ops` (array of op objects, e.g. [{\"op\":\"inspect\",\"file\":\"grid.nc\"},{\"op\":\"stats\",\"file\":\"grid.nc\",\"var\":\"area\"}]) or `script` (path to a JSON script). Supported ops: inspect, stats, validate, query, render (render accepts string `time`/`var`). Returns a JSON array of per-op results; any failing op aborts with that op's error. `times`/`animate` are not batch ops.",
            schema(
                json!({
                    "ops": {"type": "array", "items": {"type": "object"}, "description": "Batch ops array (each object has `op`, `file`/`input` and op fields)"},
                    "script": {"type": "string", "description": "Path to a JSON batch script ({ops:[...]} or array); alternative to `ops`"},
                    "backend": backend_prop(),
                    "adapter": {"type": "string", "description": "Adapter name substring or numeric index"},
                    "timeout": {"type": "integer", "minimum": 0, "description": "Timeout/cancel after N seconds for mesh ops (exit 8)"}
                }),
                &[],
            ),
            false,
        ),
    ]
}

fn handle_tools_call(params: &Value) -> Result<Value, RpcError> {
    let Some(name) = params.get("name").and_then(Value::as_str) else {
        return Err(RpcError::invalid_params(
            "tools/call requires a string `name`",
        ));
    };
    let empty = Map::new();
    let args = params
        .get("arguments")
        .and_then(Value::as_object)
        .unwrap_or(&empty);
    let a = Args { map: args };
    let result: Result<ToolOutput, String> = match name {
        "describe" => tool_describe(),
        "self_check" => tool_self_check(&a),
        "adapters" => tool_adapters(&a),
        "inspect" => tool_inspect(&a),
        "probe" => tool_probe(&a),
        "times" => tool_times(&a),
        "stations" => tool_stations(&a),
        "series" => tool_series(&a),
        "stats" => tool_stats(&a),
        "validate" => tool_validate(&a),
        "query" => tool_query(&a),
        "render" => tool_render(&a),
        "screenshot" => tool_screenshot(&a),
        "animate" => tool_animate(&a),
        "workspace" => tool_workspace(&a),
        "batch" => tool_batch(&a),
        other => return Err(RpcError::invalid_params(format!("unknown tool: {other}"))),
    };
    let out = match result {
        Ok(out) => out,
        Err(msg) => ToolOutput::error("invalid_arguments", 2, msg),
    };
    Ok(out.into_json())
}

fn tool_describe() -> Result<ToolOutput, String> {
    Ok(run_cli_tool(vec![], vec!["describe".into()], None))
}

fn tool_self_check(a: &Args) -> Result<ToolOutput, String> {
    let mut g = Vec::new();
    if let Some(b) = a.str("backend") {
        g.push("--backend".into());
        g.push(b);
    }
    if let Some(ad) = a.str("adapter") {
        g.push("--adapter".into());
        g.push(ad);
    }
    if let Some(t) = a.u64("timeout") {
        g.push("--timeout".into());
        g.push(t.to_string());
    }
    Ok(run_cli_tool(g, vec!["self-check".into()], None))
}

fn tool_adapters(a: &Args) -> Result<ToolOutput, String> {
    let mut g = Vec::new();
    if let Some(b) = a.str("backend") {
        g.push("--backend".into());
        g.push(b);
    }
    Ok(run_cli_tool(g, vec!["adapters".into()], None))
}

fn tool_inspect(a: &Args) -> Result<ToolOutput, String> {
    let file = a.req_str("file")?;
    let mut cmd = vec!["inspect".into(), file];
    a.flag("all_vars", "--all-vars", &mut cmd);
    Ok(run_cli_tool(global_flags(a, true), cmd, None))
}

fn tool_probe(a: &Args) -> Result<ToolOutput, String> {
    let file = a.req_str("file")?;
    let mut cmd = vec!["probe".into(), file];
    a.flag("all_vars", "--all-vars", &mut cmd);
    Ok(run_cli_tool(global_flags(a, true), cmd, None))
}

fn tool_times(a: &Args) -> Result<ToolOutput, String> {
    let file = a.req_str("file")?;
    Ok(run_cli_tool(
        global_flags(a, false),
        vec!["times".into(), file],
        None,
    ))
}

fn tool_stations(a: &Args) -> Result<ToolOutput, String> {
    let file = a.req_str("file")?;
    Ok(run_cli_tool(
        global_flags(a, false),
        vec!["stations".into(), file],
        None,
    ))
}

fn tool_series(a: &Args) -> Result<ToolOutput, String> {
    let file = a.req_str("file")?;
    let var = a.req_str("var")?;
    let mut cmd = vec!["series".into(), file, "--var".into(), var];
    if let Some(station) = a.str("station")
        && !station.is_empty()
    {
        cmd.push("--station".into());
        cmd.push(station);
    }
    if let Some(tr) = a.str("time_range")
        && !tr.is_empty()
    {
        cmd.push("--time-range".into());
        cmd.push(tr);
    }
    Ok(run_cli_tool(global_flags(a, false), cmd, None))
}

fn tool_stats(a: &Args) -> Result<ToolOutput, String> {
    let file = a.req_str("file")?;
    let var = a.str("var").unwrap_or_else(|| "z".into());
    let cmd = vec!["stats".into(), file, "--var".into(), var];
    Ok(run_cli_tool(global_flags(a, true), cmd, None))
}

fn tool_validate(a: &Args) -> Result<ToolOutput, String> {
    let file = a.req_str("file")?;
    let mut cmd = vec!["validate".into(), file];
    a.flag("strict", "--strict", &mut cmd);
    Ok(run_cli_tool(global_flags(a, false), cmd, None))
}

fn tool_query(a: &Args) -> Result<ToolOutput, String> {
    let file = a.req_str("file")?;
    let mut cmd = vec!["query".into(), file];
    let lon = a.number("lon");
    let lat = a.number("lat");
    if lon.is_some() != lat.is_some() {
        return Err("provide both `lon` and `lat` for a point query".into());
    }
    if let (Some(lon), Some(lat)) = (lon, lat) {
        cmd.push(format!("--lon={lon}"));
        cmd.push(format!("--lat={lat}"));
    }
    if let Some(face) = a.u64("face") {
        cmd.push(format!("--face={face}"));
    }
    if let Some(node) = a.u64("node") {
        cmd.push(format!("--node={node}"));
    }
    if let Some(points) = a.value("points") {
        let text = match points {
            Value::String(s) => s.clone(),
            Value::Array(_) => serde_json::to_string(points).map_err(|e| e.to_string())?,
            _ => return Err("`points` must be a string or a JSON array of [lon,lat]".into()),
        };
        cmd.push("--points".into());
        cmd.push(text);
    }
    Ok(run_cli_tool(global_flags(a, false), cmd, None))
}

fn tool_render(a: &Args) -> Result<ToolOutput, String> {
    let input = a.req_str("input")?;
    let out_path = match a.str("out") {
        Some(s) if !s.is_empty() => s,
        _ => temp_output_path("render").to_string_lossy().into_owned(),
    };
    let mut cmd = vec!["render".into(), input, "-o".into(), out_path.clone()];
    if let Some(w) = a.u64("width") {
        cmd.push("--width".into());
        cmd.push(w.to_string());
    }
    if let Some(h) = a.u64("height") {
        cmd.push("--height".into());
        cmd.push(h.to_string());
    }
    a.opt_eq("bbox", "--bbox", &mut cmd);
    a.opt("layers", "--layers", &mut cmd);
    a.opt("colormap", "--colormap", &mut cmd);
    a.flag("reverse", "--reverse", &mut cmd);
    a.opt_eq("range", "--range", &mut cmd);
    a.opt_eq("auto_percentile", "--auto-percentile", &mut cmd);
    a.opt("stretch", "--stretch", &mut cmd);
    a.flag("colorbar", "--colorbar", &mut cmd);
    a.flag("scale_bar", "--scale-bar", &mut cmd);
    a.flag("graticule", "--graticule", &mut cmd);
    a.opt("edges", "--edges", &mut cmd);
    a.opt("nodes", "--nodes", &mut cmd);
    a.opt("theme", "--theme", &mut cmd);
    a.opt("quality", "--quality", &mut cmd);
    a.opt("time", "--time", &mut cmd);
    a.opt("var", "--var", &mut cmd);
    a.opt("save_workspace", "--save-workspace", &mut cmd);

    let mut args = vec!["--json".to_string()];
    args.extend(global_flags(a, true));
    args.extend(cmd);
    let mut out = match run_cli(&args, None) {
        Ok(run) => tool_output_from_cli(run),
        Err(e) => return Ok(ToolOutput::error("internal", 1, e)),
    };
    attach_png_image(
        &mut out,
        Path::new(&out_path),
        a.bool("include_image") != Some(false),
    );
    Ok(out)
}

fn tool_screenshot(a: &Args) -> Result<ToolOutput, String> {
    let out_path = match a.str("out") {
        Some(s) if !s.is_empty() => s,
        _ => temp_output_path("screenshot")
            .to_string_lossy()
            .into_owned(),
    };
    let mut cmd = vec!["--screenshot".to_string(), out_path.clone()];
    let width = a.u64("width");
    let height = a.u64("height");
    if width.is_some() || height.is_some() {
        let w = width.unwrap_or(1280);
        let h = height.unwrap_or(800);
        cmd.push("--window-size".into());
        cmd.push(format!("{w}x{h}"));
    }
    if let Some(delay) = a.number("delay") {
        if !delay.is_finite() || delay < 0.0 {
            return Err("`delay` must be a finite number of seconds >= 0".into());
        }
        cmd.push("--screenshot-delay".into());
        cmd.push(format!("{delay}"));
    }
    if let Some(timeout) = a.number("timeout") {
        if !timeout.is_finite() || timeout <= 0.0 {
            return Err("`timeout` must be a finite number of seconds > 0".into());
        }
        cmd.push("--screenshot-timeout".into());
        cmd.push(format!("{timeout}"));
    }
    a.opt("quality", "--quality", &mut cmd);
    a.opt("backend", "--backend", &mut cmd);
    if let Some(inputs) = a.value("inputs") {
        match inputs {
            Value::Array(arr) => {
                for item in arr {
                    match item {
                        Value::String(s) if !s.is_empty() => cmd.push(s.clone()),
                        _ => {
                            return Err(
                                "`inputs` must be an array of non-empty path strings".into()
                            );
                        }
                    }
                }
            }
            Value::String(s) if !s.is_empty() => cmd.push(s.clone()),
            _ => return Err("`inputs` must be an array of path strings".into()),
        }
    } else if let Some(input) = a.str("input")
        && !input.is_empty()
    {
        cmd.push(input);
    }
    let exe = match find_d3dview_binary() {
        Ok(e) => e,
        Err(e) => return Ok(ToolOutput::error("d3dview_not_found", 1, e)),
    };
    let mut out = match run_exe(&exe, &cmd, None) {
        Ok(run) => tool_output_from_cli(run),
        Err(e) => return Ok(ToolOutput::error("internal", 1, e)),
    };
    attach_png_image(
        &mut out,
        Path::new(&out_path),
        a.bool("include_image") != Some(false),
    );
    Ok(out)
}

fn tool_animate(a: &Args) -> Result<ToolOutput, String> {
    let input = a.req_str("input")?;
    let out = a.req_str("out")?;
    let mut cmd = vec!["animate".into(), input, "-o".into(), out];
    if let Some(w) = a.u64("width") {
        cmd.push("--width".into());
        cmd.push(w.to_string());
    }
    if let Some(h) = a.u64("height") {
        cmd.push("--height".into());
        cmd.push(h.to_string());
    }
    if let Some(fps) = a.u64("fps") {
        cmd.push("--fps".into());
        cmd.push(fps.to_string());
    }
    a.opt("format", "--format", &mut cmd);
    if let Some(crf) = a.u64("crf") {
        cmd.push("--crf".into());
        cmd.push(crf.to_string());
    }
    a.opt("time_range", "--time-range", &mut cmd);
    if let Some(stride) = a.u64("stride") {
        cmd.push("--stride".into());
        cmd.push(stride.to_string());
    }
    a.opt("var", "--var", &mut cmd);
    a.opt("colormap", "--colormap", &mut cmd);
    a.flag("reverse", "--reverse", &mut cmd);
    a.opt_eq("range", "--range", &mut cmd);
    a.opt_eq("auto_percentile", "--auto-percentile", &mut cmd);
    a.opt("stretch", "--stretch", &mut cmd);
    a.flag("colorbar", "--colorbar", &mut cmd);
    a.flag("scale_bar", "--scale-bar", &mut cmd);
    a.flag("graticule", "--graticule", &mut cmd);
    a.opt("title", "--title", &mut cmd);
    a.flag("no_timestamp", "--no-timestamp", &mut cmd);
    a.opt("edges", "--edges", &mut cmd);
    a.opt("nodes", "--nodes", &mut cmd);
    a.opt("quality", "--quality", &mut cmd);
    a.opt("layers", "--layers", &mut cmd);
    Ok(run_cli_tool(global_flags(a, false), cmd, None))
}

fn tool_workspace(a: &Args) -> Result<ToolOutput, String> {
    let action = a.req_str("action")?;
    let ws = a
        .str("workspace")
        .filter(|s| !s.is_empty())
        .ok_or_else(|| "missing required string argument `workspace`".to_string())?;
    let mut cmd = vec!["workspace".into()];
    match action.as_str() {
        "create" => {
            cmd.push("create".into());
            cmd.push(ws);
            a.flag("force", "--force", &mut cmd);
        }
        "add_layer" | "add-layer" => {
            cmd.push("add-layer".into());
            cmd.push(ws);
            cmd.push("--id".into());
            cmd.push(a.req_str("id")?);
            cmd.push("--source".into());
            cmd.push(a.req_str("source")?);
            if let Some(name) = a.str("name")
                && !name.is_empty()
            {
                cmd.push("--name".into());
                cmd.push(name);
            }
            a.opt("kind", "--kind", &mut cmd);
            a.opt("scalar", "--scalar", &mut cmd);
            a.opt("color", "--color", &mut cmd);
            a.flag("hidden", "--hidden", &mut cmd);
        }
        "set_style" | "set-style" => {
            cmd.push("set-style".into());
            cmd.push(ws);
            cmd.push("--id".into());
            cmd.push(a.req_str("id")?);
            a.opt("colormap", "--colormap", &mut cmd);
            a.opt_eq("range_min", "--range-min", &mut cmd);
            a.opt_eq("range_max", "--range-max", &mut cmd);
            a.opt("stretch", "--stretch", &mut cmd);
            a.opt_bool_value("reverse", "--reverse", &mut cmd);
            a.opt("opacity", "--opacity", &mut cmd);
            a.opt("edge_width", "--edge-width", &mut cmd);
            a.opt("point_size", "--point-size", &mut cmd);
            a.opt_bool_value("clip", "--clip", &mut cmd);
            a.opt_bool_value("show_nan_swatch", "--show-nan-swatch", &mut cmd);
            a.opt("scalar", "--scalar", &mut cmd);
            a.opt("color", "--color", &mut cmd);
        }
        "remove_layer" | "remove-layer" => {
            cmd.push("remove-layer".into());
            cmd.push(ws);
            cmd.push("--id".into());
            cmd.push(a.req_str("id")?);
        }
        "list" | "validate" | "inspect" => {
            cmd.push(action.clone());
            cmd.push(ws);
        }
        other => {
            return Err(format!(
                "unknown workspace action `{other}` (expected create, add_layer, set_style, remove_layer, list, validate, inspect)"
            ));
        }
    }
    Ok(run_cli_tool(global_flags(a, false), cmd, None))
}

fn tool_batch(a: &Args) -> Result<ToolOutput, String> {
    let has_ops = a.value("ops").is_some();
    let has_script = a.str("script").is_some_and(|s| !s.is_empty());
    if has_ops && has_script {
        return Err("provide either `ops` or `script`, not both".into());
    }
    if let Some(ops) = a.value("ops") {
        let arr = ops
            .as_array()
            .ok_or_else(|| "`ops` must be a JSON array of op objects".to_string())?;
        let body = serde_json::to_string(&json!({"ops": arr})).map_err(|e| e.to_string())?;
        Ok(run_cli_tool(
            global_flags(a, false),
            vec!["batch".into(), "-".into()],
            Some(body),
        ))
    } else if has_script {
        let script = a.str("script").unwrap_or_default();
        Ok(run_cli_tool(
            global_flags(a, false),
            vec!["batch".into(), script],
            None,
        ))
    } else {
        Err("provide `ops` (array of op objects) or `script` (path to a JSON script)".into())
    }
}

// ---------------------------------------------------------------------------------------------
// Resources and prompts
// ---------------------------------------------------------------------------------------------

fn resource_definitions() -> Vec<Value> {
    vec![
        json!({
            "uri": "d3dview://docs/skill",
            "name": "d3dview agent skill",
            "description": "Concise d3dview/d3d-cli agent skill: JSON contract, exit codes, workflow recipes, limits and Windows notes.",
            "mimeType": "text/markdown"
        }),
        json!({
            "uri": "d3dview://docs/cli",
            "name": "d3d-cli reference",
            "description": "Full d3d-cli command, flag, output and exit-code reference.",
            "mimeType": "text/markdown"
        }),
        json!({
            "uri": "d3dview://describe",
            "name": "d3d-cli command tree",
            "description": "Live machine-readable d3d-cli description (--describe --json): commands, flags, exit codes and MCP tool/resource/prompt names.",
            "mimeType": "application/json"
        }),
    ]
}

fn handle_resources_read(params: &Value) -> Result<Value, RpcError> {
    let Some(uri) = params.get("uri").and_then(Value::as_str) else {
        return Err(RpcError::invalid_params(
            "resources/read requires a string `uri`",
        ));
    };
    let (mime, text) = match uri {
        "d3dview://docs/skill" => ("text/markdown", SKILL_MD.to_string()),
        "d3dview://docs/cli" => ("text/markdown", CLI_MD.to_string()),
        "d3dview://describe" => {
            let args = vec!["--json".to_string(), "describe".to_string()];
            let run = run_cli(&args, None).map_err(RpcError::internal)?;
            if run.status != 0 {
                return Err(RpcError::internal(format!(
                    "d3d-cli describe failed: {}",
                    run.stderr.trim()
                )));
            }
            ("application/json", run.stdout.trim().to_string())
        }
        _ => {
            return Err(RpcError::new(-32002, format!("Resource not found: {uri}")));
        }
    };
    Ok(json!({
        "contents": [{"uri": uri, "mimeType": mime, "text": text}]
    }))
}

fn prompt_definitions() -> Vec<Value> {
    vec![
        json!({
            "name": "inspect_grid",
            "description": "Inspect a Delft3D/D-Flow FM NetCDF file (grid, map or station history) and summarize structure + mesh validation.",
            "arguments": [
                {"name": "file", "description": "Path to the NetCDF file", "required": true}
            ]
        }),
        json!({
            "name": "extract_series",
            "description": "Inspect a station-history (*_his.nc) file and extract/compare station or model-wide time series.",
            "arguments": [
                {"name": "file", "description": "Path to the *_his.nc station-history file", "required": true},
                {"name": "station", "description": "Station index (0-based) or id/name (optional)", "required": false},
                {"name": "var", "description": "Variable name (optional; omit to list candidates)", "required": false},
                {"name": "time_range", "description": "Inclusive range `a:b` indices or ISO-8601 UTC (optional)", "required": false}
            ]
        }),
        json!({
            "name": "render_preview",
            "description": "Render a deterministic PNG preview of a grid/map/workspace with the d3dview renderer and inspect the image.",
            "arguments": [
                {"name": "input", "description": "Grid/map NetCDF or .d3dv.json path", "required": true},
                {"name": "time", "description": "Map time index or ISO-8601 UTC (optional)", "required": false},
                {"name": "var", "description": "Map variable name (optional)", "required": false},
                {"name": "out", "description": "Output PNG path (optional; temp path if omitted)", "required": false}
            ]
        }),
        json!({
            "name": "animate_map",
            "description": "Create a deterministic animation or PNG sequence from a time-varying map file.",
            "arguments": [
                {"name": "input", "description": "Time-varying *_map.nc or workspace path", "required": true},
                {"name": "var", "description": "Map variable name (optional)", "required": false},
                {"name": "time_range", "description": "Inclusive timestep range `a:b` (optional)", "required": false},
                {"name": "out", "description": "Output file (.mp4/.webm/.gif) or directory (optional; pick a new path)", "required": false}
            ]
        }),
    ]
}

fn prompt_arg(
    args: &Map<String, Value>,
    key: &str,
    required: bool,
) -> Result<Option<String>, RpcError> {
    let value = args
        .get(key)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    if required && value.is_none() {
        return Err(RpcError::invalid_params(format!(
            "prompt argument `{key}` is required"
        )));
    }
    Ok(value)
}

fn handle_prompts_get(params: &Value) -> Result<Value, RpcError> {
    let Some(name) = params.get("name").and_then(Value::as_str) else {
        return Err(RpcError::invalid_params(
            "prompts/get requires a string `name`",
        ));
    };
    let empty = Map::new();
    let args = params
        .get("arguments")
        .and_then(Value::as_object)
        .unwrap_or(&empty);
    let (description, text) = match name {
        "inspect_grid" => {
            let file = prompt_arg(args, "file", true)?.unwrap();
            (
                "Inspect a Delft3D/D-Flow FM NetCDF file and summarize structure + mesh validation.",
                format!(
                    "Use the d3dview MCP tools to inspect `{file}`. Call `inspect` first (and `times` if it is a map, `stations` if it is a station history), then `validate`. Report the container/format, counts (nodes/faces/edges), CRS, bbox, time axis (count + start/end UTC), key data variables, and any validation issues. Do not modify the file. If it is a station history, also summarize stations and available station/static/global variables. Keep the report concise and include the exact paths/tool outputs you relied on."
                ),
            )
        }
        "extract_series" => {
            let file = prompt_arg(args, "file", true)?.unwrap();
            let station = prompt_arg(args, "station", false)?;
            let var = prompt_arg(args, "var", false)?;
            let time_range = prompt_arg(args, "time_range", false)?;
            let mut detail = format!("file `{file}`");
            if let Some(s) = station {
                detail.push_str(&format!(", station `{s}`"));
            }
            if let Some(v) = var {
                detail.push_str(&format!(", variable `{v}`"));
            }
            if let Some(tr) = time_range {
                detail.push_str(&format!(", time range `{tr}`"));
            }
            (
                "Inspect a station-history file and extract station or model-wide time series.",
                format!(
                    "Use the d3dview MCP tools to extract time-series data from {detail}. Call `stations` first to confirm station ids/indices and variable names (station_variables, static_variables, global_variables). Then call `series` for the requested station/variable or model-wide series (omit station for global variables; use `time_range` when given). Summarize units, the selected time range, stats (count/finite/min/max/mean) and notable values or nulls; report the tool JSON facts you used. If a variable/station is ambiguous or missing, list candidates instead of guessing."
                ),
            )
        }
        "render_preview" => {
            let input = prompt_arg(args, "input", true)?.unwrap();
            let time = prompt_arg(args, "time", false)?;
            let var = prompt_arg(args, "var", false)?;
            let out = prompt_arg(args, "out", false)?;
            let mut detail = format!("`{input}`");
            if let Some(t) = time {
                detail.push_str(&format!(" at time `{t}`"));
            }
            if let Some(v) = var {
                detail.push_str(&format!(" using variable `{v}`"));
            }
            if let Some(o) = out {
                detail.push_str(&format!(" to `{o}`"));
            }
            (
                "Render a deterministic PNG preview and inspect the image.",
                format!(
                    "Use the d3dview MCP tools to render a deterministic PNG preview of {detail}. Before rendering, call `inspect` (grid/workspace) or `times` (map) to confirm the input type and choose a valid time/var; use backend \"cpu\" if no GPU is available (or if a previous render failed with no adapter). Call `render` (with colorbar and sensible width/height such as 1280x800) and inspect the returned image content. Report the output path, pixel_hash, adapter, scalar/time metadata and anything visually notable in the map."
                ),
            )
        }
        "animate_map" => {
            let input = prompt_arg(args, "input", true)?.unwrap();
            let var = prompt_arg(args, "var", false)?;
            let time_range = prompt_arg(args, "time_range", false)?;
            let out = prompt_arg(args, "out", false)?;
            let mut detail = format!("`{input}`");
            if let Some(v) = var {
                detail.push_str(&format!(" using variable `{v}`"));
            }
            if let Some(tr) = time_range {
                detail.push_str(&format!(" over time range `{tr}`"));
            }
            if let Some(o) = out {
                detail.push_str(&format!(" to `{o}`"));
            } else {
                detail.push_str(
                    " to a new output path in the workspace (e.g. `d3dview-anim.mp4`, or a directory for PNG frames)",
                );
            }
            (
                "Create a deterministic animation or PNG sequence from a map file.",
                format!(
                    "Use the d3dview MCP tools to create an animation from {detail}. Call `times` first to confirm the time axis and variable; then call `animate` with the requested range/variable (headless: backend \"cpu\"). Remember ffmpeg is optional: if the result reports used_fallback:true / format png_sequence, report the fallback output directory and frames rather than treating it as an error. Summarize format, frames, duration, hash, output path and any fallback."
                ),
            )
        }
        other => {
            return Err(RpcError::invalid_params(format!("unknown prompt: {other}")));
        }
    };
    Ok(json!({
        "description": description,
        "messages": [{"role": "user", "content": {"type": "text", "text": text}}]
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_encodes_standard_cases() {
        assert_eq!(base64_encode(b""), "");
        assert_eq!(base64_encode(b"f"), "Zg==");
        assert_eq!(base64_encode(b"fo"), "Zm8=");
        assert_eq!(base64_encode(b"foo"), "Zm9v");
        assert_eq!(base64_encode(b"foobar"), "Zm9vYmFy");
    }

    #[test]
    fn protocol_version_negotiation_and_discover_rejection() {
        let init = dispatch_request(
            "initialize",
            &json!({"protocolVersion": "2025-06-18", "clientInfo": {"name": "test"}}),
        )
        .unwrap();
        assert_eq!(init["protocolVersion"], "2025-06-18");
        assert_eq!(init["serverInfo"]["name"], "d3dview");
        assert!(init["instructions"].as_str().unwrap().contains("d3dview"));

        let init =
            dispatch_request("initialize", &json!({"protocolVersion": "2099-01-01"})).unwrap();
        assert_eq!(init["protocolVersion"], LATEST_PROTOCOL_VERSION);

        let err = dispatch_request("server/discover", &json!({}))
            .err()
            .unwrap();
        assert_eq!(err.code, -32601);
    }

    #[test]
    fn tool_schemas_are_well_formed() {
        let defs = tool_definitions();
        let names: Vec<&str> = defs.iter().map(|t| t["name"].as_str().unwrap()).collect();
        assert_eq!(names, TOOL_NAMES);
        for t in &defs {
            assert_eq!(t["inputSchema"]["type"], "object");
            assert!(t["inputSchema"]["properties"].is_object());
            assert!(t["description"].as_str().unwrap().len() > 20);
        }
    }
}
