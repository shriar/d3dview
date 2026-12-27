//! `d3dview` — Delft3D grid viewer desktop app (`task110`–`task119`).

mod app;
mod canvas;
mod icons;
mod layout;
mod panels;
mod theme;
mod ui_state;
mod workspace_mgr;

use std::path::PathBuf;
use std::sync::Arc;

use d3d_core::{Quality, logging};
use eframe::{egui, egui_wgpu};

fn main() {
    let _guard = logging::init_logging("d3dview");
    logging::install_panic_hook("d3dview");

    let mut files = Vec::new();
    let mut cli_quality: Option<Quality> = None;
    let mut cli_backend: Option<String> = None;
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        match a.as_str() {
            "--quality" => {
                if let Some(q) = args.next() {
                    cli_quality = match q.to_ascii_lowercase().as_str() {
                        "auto" => Some(Quality::Auto),
                        "high" => Some(Quality::High),
                        "balanced" => Some(Quality::Balanced),
                        "fast" => Some(Quality::Fast),
                        _ => None,
                    };
                }
            }
            "--backend" => {
                cli_backend = args.next();
            }
            other if !other.starts_with('-') => files.push(PathBuf::from(other)),
            _ => {}
        }
    }

    let mut wgpu_options = egui_wgpu::WgpuConfiguration {
        surface: egui_wgpu::SurfaceConfig {
            present_mode: wgpu::PresentMode::AutoVsync,
            desired_maximum_frame_latency: Some(1),
        },
        ..Default::default()
    };
    if let egui_wgpu::WgpuSetup::CreateNew(mut create_new) = wgpu_options.wgpu_setup {
        if let Some(b) = cli_backend
            && let Ok((backends, _)) = d3d_render::adapter::parse_backend(Some(&b))
        {
            create_new.instance_descriptor.backends = backends;
        }
        if let Ok(hint) = std::env::var("D3D_ADAPTER") {
            create_new.native_adapter_selector = Some(Arc::new(move |adapters, surface| {
                d3d_render::adapter::pick_adapter_from(adapters, Some(&hint), false, surface)
            }));
        }
        wgpu_options.wgpu_setup = egui_wgpu::WgpuSetup::CreateNew(create_new);
    }

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1280.0, 800.0])
            .with_min_inner_size([720.0, 480.0])
            .with_title("d3dview"),
        renderer: eframe::Renderer::Wgpu,
        wgpu_options,
        ..Default::default()
    };
    let result = eframe::run_native(
        "d3dview",
        options,
        Box::new(move |cc| {
            app::D3dApp::new(cc, files, cli_quality).map(|a| Box::new(a) as Box<dyn eframe::App>)
        }),
    );
    if let Err(e) = result {
        eprintln!("d3dview failed: {e}");
        std::process::exit(1);
    }
}
