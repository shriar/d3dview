//! `d3dview` — Delft3D grid viewer desktop shell (M0.5 / `task110`).

mod app;
mod canvas;
mod icons;
mod layout;
mod panels;
mod theme;
mod ui_state;

use std::sync::Arc;

use d3d_core::logging;
use eframe::{egui, egui_wgpu};

fn main() {
    let _guard = logging::init_logging("d3dview");
    logging::install_panic_hook("d3dview");

    let mut wgpu_options = egui_wgpu::WgpuConfiguration {
        surface: egui_wgpu::SurfaceConfig {
            present_mode: wgpu::PresentMode::AutoVsync,
            desired_maximum_frame_latency: Some(1),
        },
        ..Default::default()
    };
    if let Ok(hint) = std::env::var("D3D_ADAPTER")
        && let egui_wgpu::WgpuSetup::CreateNew(mut create_new) = wgpu_options.wgpu_setup
    {
        create_new.native_adapter_selector = Some(Arc::new(move |adapters, surface| {
            d3d_render::adapter::pick_adapter_from(adapters, Some(&hint), false, surface)
        }));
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
        Box::new(|cc| app::D3dApp::new(cc).map(|a| Box::new(a) as Box<dyn eframe::App>)),
    );
    if let Err(e) = result {
        eprintln!("d3dview failed: {e}");
        std::process::exit(1);
    }
}
