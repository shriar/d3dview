pub mod logging;
pub mod netcdf_probe;
pub mod spike_grid;
pub mod types;

pub use types::*;

/// Inter font bytes embedded once and shared by `d3d-render` (overlay/glyph atlas)
/// and `d3d-app` (egui font definitions).
pub const INTER_REGULAR: &[u8] = include_bytes!("../assets/fonts/Inter-Regular.ttf");
