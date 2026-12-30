#![cfg_attr(
    all(not(debug_assertions), target_os = "windows"),
    windows_subsystem = "windows"
)]

//! `d3dview` — Delft3D grid viewer desktop app (`task110`–`task119`).

mod about;
mod app;
mod canvas;
mod export_dialog;
mod export_worker;
mod icons;
mod layout;
mod mdu;
mod panels;
mod plot_window;
mod series;
mod station_ui;
mod theme;
mod time_bar;
mod time_state;
mod ui_state;
mod workspace_mgr;

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use d3d_core::{Quality, logging};
use eframe::{egui, egui_wgpu};
use serde_json::json;

const ICON_PNG: &[u8] = include_bytes!("../../../assets/d3dview-128.png");

fn main() {
    let mut files: Vec<PathBuf> = Vec::new();
    let mut cli_quality: Option<Quality> = None;
    let mut cli_backend: Option<(wgpu::Backends, bool)> = None;
    let mut screenshot: Option<PathBuf> = None;
    let mut screenshot_delay: Option<f32> = None;
    let mut screenshot_timeout: Option<f32> = None;
    let mut window_size_arg: Option<(f32, f32)> = None;
    let mut args = std::env::args_os().skip(1);
    while let Some(arg) = args.next() {
        let Some(text) = arg.to_str() else {
            // Non-UTF-8 positional paths are passed through untouched (Linux).
            files.push(PathBuf::from(arg));
            continue;
        };
        if text == "-h" || text == "--help" {
            print_usage();
            return;
        }
        if text == "-V" || text == "--version" {
            println!("d3dview {}", about::APP_VERSION);
            return;
        }
        if text == "--quality" {
            let Some(v) = args.next() else {
                bad_args("--quality requires a value (auto|high|balanced|fast)");
            };
            cli_quality = Some(parse_quality_arg(&v.to_string_lossy()));
            continue;
        }
        if let Some(v) = text.strip_prefix("--quality=") {
            cli_quality = Some(parse_quality_arg(v));
            continue;
        }
        if text == "--backend" {
            let Some(v) = args.next() else {
                bad_args("--backend requires a value (auto|vulkan|gl|dx12|cpu)");
            };
            cli_backend = Some(parse_backend_arg(&v.to_string_lossy()));
            continue;
        }
        if let Some(v) = text.strip_prefix("--backend=") {
            cli_backend = Some(parse_backend_arg(v));
            continue;
        }
        if text == "--screenshot" {
            let Some(v) = args.next() else {
                bad_args("--screenshot requires an output PNG path");
            };
            if v.is_empty() {
                bad_args("--screenshot requires a non-empty output path");
            }
            screenshot = Some(PathBuf::from(v));
            continue;
        }
        if let Some(v) = text.strip_prefix("--screenshot=") {
            if v.is_empty() {
                bad_args("--screenshot requires a non-empty output path");
            }
            screenshot = Some(PathBuf::from(v));
            continue;
        }
        if text == "--screenshot-delay" {
            let Some(v) = args.next() else {
                bad_args("--screenshot-delay requires a number of seconds");
            };
            screenshot_delay = Some(parse_delay_arg("--screenshot-delay", &v.to_string_lossy()));
            continue;
        }
        if let Some(v) = text.strip_prefix("--screenshot-delay=") {
            screenshot_delay = Some(parse_delay_arg("--screenshot-delay", v));
            continue;
        }
        if text == "--screenshot-timeout" {
            let Some(v) = args.next() else {
                bad_args("--screenshot-timeout requires a number of seconds");
            };
            screenshot_timeout = Some(parse_timeout_arg(
                "--screenshot-timeout",
                &v.to_string_lossy(),
            ));
            continue;
        }
        if let Some(v) = text.strip_prefix("--screenshot-timeout=") {
            screenshot_timeout = Some(parse_timeout_arg("--screenshot-timeout", v));
            continue;
        }
        if text == "--window-size" {
            let Some(v) = args.next() else {
                bad_args("--window-size requires WxH (e.g. 1280x800)");
            };
            window_size_arg = Some(parse_window_size_arg(&v.to_string_lossy()));
            continue;
        }
        if let Some(v) = text.strip_prefix("--window-size=") {
            window_size_arg = Some(parse_window_size_arg(v));
            continue;
        }
        if text.starts_with('-') {
            bad_args(&format!("unknown option `{text}`"));
        }
        files.push(PathBuf::from(arg));
    }
    if screenshot.is_none() && screenshot_delay.is_some() {
        bad_args("--screenshot-delay requires --screenshot <PNG>");
    }
    if screenshot.is_none() && screenshot_timeout.is_some() {
        bad_args("--screenshot-timeout requires --screenshot <PNG>");
    }
    let screenshot_mode = screenshot.is_some();
    let screenshot_delay_s = screenshot_delay.unwrap_or(0.75);
    let screenshot_timeout_s = screenshot_timeout.unwrap_or(60.0);
    let screenshot_path_text = screenshot
        .as_ref()
        .map(|p| p.display().to_string())
        .unwrap_or_default();
    let screenshot_file_names: Vec<String> =
        files.iter().map(|p| p.display().to_string()).collect();
    let screenshot_options = screenshot.map(|path| app::ScreenshotOptions {
        path,
        delay: Duration::from_secs_f32(screenshot_delay_s),
        timeout: Duration::from_secs_f32(screenshot_timeout_s),
    });
    let screenshot_outcome = app::ScreenshotOutcome::default();
    let screenshot_outcome_for_app = screenshot_outcome.clone();

    let process_start = Instant::now();
    let _guard = logging::init_logging("d3dview");
    logging::install_panic_hook("d3dview");

    let bench_mode = std::env::var("D3D_BENCH_FRAMES").is_ok();
    let present_mode = if bench_mode {
        wgpu::PresentMode::AutoNoVsync
    } else {
        wgpu::PresentMode::AutoVsync
    };
    let mut wgpu_options = egui_wgpu::WgpuConfiguration {
        surface: egui_wgpu::SurfaceConfig {
            present_mode,
            desired_maximum_frame_latency: Some(1),
        },
        ..Default::default()
    };
    if let egui_wgpu::WgpuSetup::CreateNew(mut create_new) = wgpu_options.wgpu_setup {
        let mut prefer_cpu = false;
        if let Some((backends, cpu)) = cli_backend {
            create_new.instance_descriptor.backends = backends;
            prefer_cpu = cpu;
        }
        let hint = std::env::var("D3D_ADAPTER").ok();
        if prefer_cpu || hint.is_some() {
            create_new.native_adapter_selector = Some(Arc::new(move |adapters, surface| {
                d3d_render::adapter::pick_adapter_from(
                    adapters,
                    hint.as_deref(),
                    prefer_cpu,
                    surface,
                )
            }));
        }
        wgpu_options.wgpu_setup = egui_wgpu::WgpuSetup::CreateNew(create_new);
    }

    let win_size = window_size_arg
        .map(|(w, h)| [w, h])
        .or_else(|| {
            std::env::var("D3D_BENCH_SIZE")
                .ok()
                .and_then(|s| parse_window_size(&s))
                .map(|(w, h)| [w, h])
        })
        .unwrap_or([1280.0, 800.0]);

    let initial_title = files
        .first()
        .and_then(|p| p.file_name())
        .map(|n| n.to_string_lossy().into_owned());
    let mut viewport = egui::ViewportBuilder::default()
        .with_inner_size(win_size)
        .with_min_inner_size([720.0, 480.0])
        .with_title(about::window_title(initial_title.as_deref()));
    if let Some(icon) = load_window_icon() {
        viewport = viewport.with_icon(Arc::new(icon));
    }

    let options = eframe::NativeOptions {
        viewport,
        renderer: eframe::Renderer::Wgpu,
        wgpu_options,
        ..Default::default()
    };
    let result = eframe::run_native(
        "d3dview",
        options,
        Box::new(move |cc| {
            app::D3dApp::new(
                cc,
                files,
                cli_quality,
                process_start,
                screenshot_options,
                screenshot_outcome_for_app,
            )
            .map(|a| Box::new(a) as Box<dyn eframe::App>)
        }),
    );
    if let Err(e) = result {
        if screenshot_mode {
            print_screenshot_error(&format!("failed to launch d3dview: {e}"), 1);
        }
        eprintln!("d3dview failed: {e}");
        std::process::exit(1);
    }
    if screenshot_mode {
        match screenshot_outcome.take() {
            Some(Ok(info)) => {
                let value = json!({
                    "schema_version": 1,
                    "ok": true,
                    "command": "screenshot",
                    "out": screenshot_path_text,
                    "width": info.width,
                    "height": info.height,
                    "png_bytes": info.png_bytes,
                    "pixel_hash": info.pixel_hash,
                    "pixel_hash_kind": "fnv1a64",
                    "adapter": {
                        "name": info.adapter_name,
                        "backend": info.adapter_backend,
                        "device_type": info.adapter_device_type,
                    },
                    "files": screenshot_file_names,
                    "delay_s": screenshot_delay_s,
                });
                println!("{value}");
                std::process::exit(0);
            }
            Some(Err(msg)) => print_screenshot_error(&msg, 1),
            None => print_screenshot_error(
                "screenshot was not captured (window closed before capture)",
                1,
            ),
        }
    }
}

fn print_screenshot_error(msg: &str, code: u8) -> ! {
    let value = json!({
        "schema_version": 1,
        "ok": false,
        "error": {"code": code, "kind": "ScreenshotFailed", "message": msg},
    });
    println!("{value}");
    std::process::exit(i32::from(code));
}

fn parse_window_size(s: &str) -> Option<(f32, f32)> {
    let (w, h) = s.split_once('x').or_else(|| s.split_once('X'))?;
    let w: f32 = w.trim().parse().ok()?;
    let h: f32 = h.trim().parse().ok()?;
    (w.is_finite() && h.is_finite() && w >= 320.0 && h >= 240.0).then_some((w, h))
}

fn parse_window_size_arg(s: &str) -> (f32, f32) {
    parse_window_size(s).unwrap_or_else(|| {
        bad_args(&format!(
            "invalid --window-size `{s}` (expected WxH with W>=320, H>=240, e.g. 1280x800)"
        ))
    })
}

fn parse_delay_arg(flag: &str, raw: &str) -> f32 {
    match raw.trim().parse::<f32>() {
        Ok(v) if v.is_finite() && v >= 0.0 => v,
        _ => bad_args(&format!(
            "invalid {flag} value `{raw}` (expected seconds >= 0)"
        )),
    }
}

fn parse_timeout_arg(flag: &str, raw: &str) -> f32 {
    match raw.trim().parse::<f32>() {
        Ok(v) if v.is_finite() && v > 0.0 => v,
        _ => bad_args(&format!(
            "invalid {flag} value `{raw}` (expected seconds > 0)"
        )),
    }
}

fn print_usage() {
    println!(
        "\
d3dview — Fast Delft3D UGRID / D-Flow FM grid & map viewer (Phase 2)

Usage: d3dview [OPTIONS] [FILE]...

Arguments:
  [FILE]...    Grids (*_net.nc), maps (*_map.nc), station histories (*_his.nc),
               overlays (.pli/.ldb/.geojson), .mdu/model folders, or workspaces (.d3dv.json)

Options:
      --quality <MODE>            Initial quality mode: auto|high|balanced|fast [default: auto]
      --backend <LIST>            GPU backend(s): auto|vulkan|gl|dx12|cpu (comma-separated) [default: auto]
      --screenshot <PNG>          Scripted full-window screenshot: wait for load/render,
                                  write PNG, print JSON summary and exit (needs a display)
      --screenshot-delay <SECS>   Settle delay after ready before capture [default: 0.75]
      --screenshot-timeout <SECS> Max wait for load/render/capture [default: 60]
      --window-size <WxH>         Initial window inner size [default: 1280x800]
  -h, --help                      Print this help and exit
  -V, --version                   Print version and exit

Environment:
  D3D_ADAPTER      Adapter name substring or numeric index
  D3D_BENCH_SIZE   Fallback initial window size WxH (overridden by --window-size)

Examples:
  d3dview
  d3dview path/to/grid_net.nc
  d3dview --quality fast --backend cpu model.d3dv.json
  d3dview --screenshot shot.png --window-size 1280x800 path/to/grid_net.nc

Exit codes:
  0  success
  1  launch/runtime failure (e.g. no usable GPU adapter)
  2  bad command-line arguments
  (file/parse errors are shown as in-app dialogs, not exit codes)
"
    );
}

fn bad_args(msg: &str) -> ! {
    eprintln!("d3dview: {msg}");
    eprintln!("Try 'd3dview --help' for usage.");
    std::process::exit(2);
}

fn parse_quality_arg(raw: &str) -> Quality {
    match raw.to_ascii_lowercase().as_str() {
        "auto" => Quality::Auto,
        "high" => Quality::High,
        "balanced" => Quality::Balanced,
        "fast" => Quality::Fast,
        _ => bad_args(&format!(
            "invalid --quality value `{raw}` (expected auto|high|balanced|fast)"
        )),
    }
}

fn parse_backend_arg(raw: &str) -> (wgpu::Backends, bool) {
    match d3d_render::adapter::parse_backend(Some(raw)) {
        Ok(parsed) => parsed,
        Err(_) => bad_args(&format!(
            "invalid --backend value `{raw}` (expected auto|vulkan|gl|dx12|cpu, comma-separated allowed)"
        )),
    }
}

fn load_window_icon() -> Option<egui::IconData> {
    let mut decoder = png::Decoder::new(std::io::Cursor::new(ICON_PNG));
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = decoder.read_info().ok()?;
    let mut buf = vec![0u8; reader.output_buffer_size()];
    let info = reader.next_frame(&mut buf).ok()?;
    let bytes = &buf[..info.buffer_size()];
    let rgba: Vec<u8> = match info.color_type {
        png::ColorType::Rgba => bytes.to_vec(),
        png::ColorType::Rgb => bytes
            .as_chunks::<3>()
            .0
            .iter()
            .flat_map(|p| [p[0], p[1], p[2], 255])
            .collect(),
        png::ColorType::GrayscaleAlpha => bytes
            .as_chunks::<2>()
            .0
            .iter()
            .flat_map(|p| [p[0], p[0], p[0], p[1]])
            .collect(),
        png::ColorType::Grayscale => bytes.iter().flat_map(|&g| [g, g, g, 255]).collect(),
        _ => return None,
    };
    let expected = (info.width as usize)
        .checked_mul(info.height as usize)?
        .checked_mul(4)?;
    if info.width == 0 || info.height == 0 || rgba.len() != expected {
        return None;
    }
    Some(egui::IconData {
        rgba,
        width: info.width,
        height: info.height,
    })
}
