//! `d3d-cli` — headless, agent-friendly CLI skeleton (M0).
//! No GUI dependencies: `cargo tree -p d3d-cli` must stay free of egui/eframe/winit/rfd.

use std::path::{Path, PathBuf};
use std::process::ExitCode as ProcExitCode;

use clap::{Parser, Subcommand};
use d3d_core::logging;
use d3d_core::netcdf_probe::probe_netcdf;
use d3d_core::{D3dError, ExitCode, SCHEMA_VERSION};
use d3d_render::{AdapterOptions, GpuContext, describe_adapters};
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
    /// GPU backend: auto|vulkan|gl|dx12|cpu
    #[arg(long, global = true)]
    backend: Option<String>,
    /// Adapter name substring or index
    #[arg(long, global = true)]
    adapter: Option<String>,
    /// Timeout in seconds (reserved; exit code 8 on timeout)
    #[arg(long, global = true)]
    timeout: Option<u64>,
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand, Debug)]
enum Commands {
    /// List available GPU adapters (headless; no display/surface needed)
    Adapters,
    /// Report versions, adapters, optional ffmpeg and log/config paths
    SelfCheck,
    /// Probe a NetCDF file (netCDF3 or netCDF4/HDF5) metadata
    Probe {
        file: PathBuf,
        #[arg(long)]
        all_vars: bool,
    },
    /// Print the machine-readable command description
    Describe,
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

fn print_json(v: &Value) {
    println!(
        "{}",
        serde_json::to_string(v).unwrap_or_else(|_| "{}".into())
    );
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
        "backends": {
            "requested": cli.backend,
            "adapter_hint": cli.adapter,
        },
        "timeout_secs": cli.timeout,
    }))
}

fn cmd_probe(_cli: &Cli, file: &Path, all_vars: bool) -> Result<Value, D3dError> {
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

fn run(cli: &Cli) -> Result<Value, D3dError> {
    match &cli.command {
        Commands::Adapters => cmd_adapters(cli),
        Commands::SelfCheck => cmd_self_check(cli),
        Commands::Probe { file, all_vars } => cmd_probe(cli, file, *all_vars),
        Commands::Describe => Ok(json!({
            "schema_version": SCHEMA_VERSION,
            "ok": true,
            "command": "describe",
            "name": "d3d-cli",
            "version": env!("CARGO_PKG_VERSION"),
            "global_flags": ["--json", "--quiet", "--backend", "--adapter", "--timeout"],
            "exit_codes": {
                "0": "ok", "1": "IO/runtime", "2": "bad args",
                "3": "missing mesh topology/unsupported format", "4": "CRS mismatch",
                "5": "missing file/corrupt workspace", "6": "no suitable adapter/GPU",
                "7": "validation failed", "8": "timeout/cancelled"
            },
            "commands_m0": ["adapters", "self-check", "probe", "describe"],
            "reserved_phase1_commands": ["inspect", "stats", "validate", "query", "render", "workspace", "batch"],
            "reserved_phase2_commands": ["times", "render --time", "animate"]
        })),
    }
}

fn main() -> ProcExitCode {
    let _guard = logging::init_logging("d3d-cli");
    logging::install_panic_hook("d3d-cli");
    let want_json = std::env::args().any(|a| a == "--json");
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
    match run(&cli) {
        Ok(value) => {
            if cli.json {
                print_json(&value);
            } else {
                match &cli.command {
                    Commands::Adapters => {
                        if let Some(arr) = value.get("adapters").and_then(|v| v.as_array()) {
                            if arr.is_empty() {
                                println!("no adapters found");
                            }
                            for a in arr {
                                println!(
                                    "{} [{} / {}] driver={} {}",
                                    a["name"].as_str().unwrap_or("?"),
                                    a["backend"].as_str().unwrap_or("?"),
                                    a["device_type"].as_str().unwrap_or("?"),
                                    a["driver"].as_str().unwrap_or("?"),
                                    a["driver_info"].as_str().unwrap_or("")
                                );
                            }
                        }
                    }
                    _ => println!(
                        "{}",
                        serde_json::to_string_pretty(&value).unwrap_or_default()
                    ),
                }
            }
            ProcExitCode::from(ExitCode::Ok.as_i32() as u8)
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
