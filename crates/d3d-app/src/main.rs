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

use d3d_core::{Quality, logging};
use eframe::{egui, egui_wgpu};

const ICON_PNG: &[u8] = include_bytes!("../../../assets/d3dview-128.png");

fn main() {
    let mut files: Vec<PathBuf> = Vec::new();
    let mut cli_quality: Option<Quality> = None;
    let mut cli_backend: Option<(wgpu::Backends, bool)> = None;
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
        if text.starts_with('-') {
            bad_args(&format!("unknown option `{text}`"));
        }
        files.push(PathBuf::from(arg));
    }

    let process_start = std::time::Instant::now();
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

    let win_size = std::env::var("D3D_BENCH_SIZE")
        .ok()
        .and_then(|s| {
            let (w, h) = s.split_once('x').or_else(|| s.split_once('X'))?;
            let w: f32 = w.trim().parse().ok()?;
            let h: f32 = h.trim().parse().ok()?;
            (w >= 320.0 && h >= 240.0).then_some([w, h])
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
            app::D3dApp::new(cc, files, cli_quality, process_start)
                .map(|a| Box::new(a) as Box<dyn eframe::App>)
        }),
    );
    if let Err(e) = result {
        eprintln!("d3dview failed: {e}");
        std::process::exit(1);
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
      --quality <MODE>    Initial quality mode: auto|high|balanced|fast [default: auto]
      --backend <LIST>    GPU backend(s): auto|vulkan|gl|dx12|cpu (comma-separated) [default: auto]
  -h, --help              Print this help and exit
  -V, --version           Print version and exit

Environment:
  D3D_ADAPTER    Adapter name substring or numeric index

Examples:
  d3dview
  d3dview path/to/grid_net.nc
  d3dview --quality fast --backend cpu model.d3dv.json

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
