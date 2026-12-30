//! `d3d-render`: window-free, egui-free wgpu renderer + renderer-owned overlay text.
//!
//! This crate must never depend on egui/eframe/winit/rfd/wayland/x11 (CI `cargo tree` guard).
//! It is used by the GUI (`d3d-app`) and the headless CLI (`d3d-cli`) so both produce
//! pixel-identical output.

pub mod adapter;
pub mod camera;
pub mod colormap;
pub mod perf;
pub mod pick;
pub mod quality;
pub mod renderer;
pub mod target;
pub mod text;
pub mod tiles;

pub use adapter::{
    AdapterOptions, AdapterReport, GpuContext, adapter_report, describe_adapters, list_adapters,
    parse_backend, select_adapter,
};
pub use camera::{Camera2D, CameraAnimator, dynamic_utm_label, inverse_web_mercator};
pub use colormap::{
    Colormap, LUT_SIZE, build_lut_rgba, colorbar_ticks, format_tick, normalize_scalar,
    percentile_range, sample_lut, smart_default_range, symmetric_range,
};
pub use perf::{PerfResult, run_perf_spike};
pub use pick::{
    AsyncPickResult, FacePicker, PICK_FORMAT, PICK_SENTINEL_LAYER, PickHit, PickSubmit,
};
pub use quality::{QualityDecision, QualityGovernor};
pub use renderer::{
    FrameStats, LayerDrawOptions, LayerGpuUniforms, MeshGpuResource, PointCloudGpuResource,
    PolylineGpuResource, ReadbackRing, ScalarRenderOptions, ScalarStyle, SceneLayerDraw,
    SceneRenderer, colorize_preview_cpu,
};
pub use target::{
    OffscreenTarget, TARGET_FORMAT, readback_rgba, render_only, render_to_png, render_to_rgba,
    write_png,
};
pub use text::{TextRenderer, load_inter_font, rasterize_text};
pub use tiles::{
    DEFAULT_TARGET_FACES, MeshCpuTiles, PreviewRaster, TileAabb, TileBvh, TileData, build_tiles,
    build_tiles_with_options,
};

use thiserror::Error;

#[derive(Debug, Error)]
pub enum RenderError {
    #[error("no suitable GPU adapter: {0}")]
    NoAdapter(String),
    #[error("wgpu request failed: {0}")]
    Request(String),
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("PNG encode error: {0}")]
    Png(String),
    #[error("render error: {0}")]
    Other(String),
}
