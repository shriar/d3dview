pub mod color;
pub mod crs;
pub mod encoder;
pub mod geo;
pub mod logging;
pub mod mapfile;
pub mod mesh;
pub mod netcdf_probe;
pub mod overlay;
pub mod pli;
pub mod progress;
pub mod query;
pub mod spike_grid;
pub mod stations;
pub mod stats;
pub mod time;
pub mod transform;
pub mod types;
pub mod ugrid;
pub mod workspace;
pub mod xyz;

pub use crs::Crs;
pub use mesh::{Bbox, DatasetInfo, Mesh, MeshMetadata, VariableClass, VariableInfo};
pub use progress::{CancelToken, ProgressCallback, ProgressEvent, ReadOptions};
pub use types::*;

/// Inter font bytes embedded once and shared by `d3d-render` (overlay/glyph atlas)
/// and `d3d-app` (egui font definitions).
pub const INTER_REGULAR: &[u8] = include_bytes!("../assets/fonts/Inter-Regular.ttf");
