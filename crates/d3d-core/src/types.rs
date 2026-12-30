//! Shared, GUI-free, wgpu-free data types used by the GUI and the headless CLI.

use serde::{Deserialize, Serialize};
use thiserror::Error;

pub const SCHEMA_VERSION: u32 = 1;

/// Process exit codes shared by CLI and library errors (M4c agent contract).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(i32)]
pub enum ExitCode {
    Ok = 0,
    Runtime = 1,
    BadArgs = 2,
    UnsupportedFormat = 3,
    CrsMismatch = 4,
    MissingOrCorrupt = 5,
    NoAdapter = 6,
    ValidationFailed = 7,
    Timeout = 8,
}

impl ExitCode {
    pub fn as_i32(self) -> i32 {
        self as i32
    }
}

#[derive(Debug, Error)]
pub enum D3dError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("netCDF error: {0}")]
    Netcdf(String),
    #[error("missing mesh topology or unsupported format: {0}")]
    UnsupportedFormat(String),
    #[error("missing mesh topology: {0}")]
    MissingMeshTopology(String),
    #[error("unknown CRS: {0}")]
    CrsUnknown(String),
    #[error("bad arguments: {0}")]
    BadArgs(String),
    #[error("corrupt file: {0}")]
    Corrupt(String),
    #[error("CRS mismatch: {0}")]
    CrsMismatch(String),
    #[error("validation failed: {0}")]
    Validation(String),
    #[error("no suitable GPU adapter: {0}")]
    NoAdapter(String),
    #[error("timeout/cancelled: {0}")]
    Timeout(String),
    #[error("{0}")]
    Other(String),
}

impl D3dError {
    pub fn exit_code(&self) -> ExitCode {
        match self {
            D3dError::BadArgs(_) => ExitCode::BadArgs,
            D3dError::Io(_) | D3dError::Other(_) => ExitCode::Runtime,
            D3dError::Netcdf(_) => ExitCode::MissingOrCorrupt,
            D3dError::UnsupportedFormat(_)
            | D3dError::MissingMeshTopology(_)
            | D3dError::CrsUnknown(_) => ExitCode::UnsupportedFormat,
            D3dError::Corrupt(_) => ExitCode::MissingOrCorrupt,
            D3dError::CrsMismatch(_) => ExitCode::CrsMismatch,
            D3dError::Validation(_) => ExitCode::ValidationFailed,
            D3dError::NoAdapter(_) => ExitCode::NoAdapter,
            D3dError::Timeout(_) => ExitCode::Timeout,
        }
    }
}

impl From<netcdf::Error> for D3dError {
    fn from(e: netcdf::Error) -> Self {
        D3dError::Netcdf(e.to_string())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Stretch {
    #[default]
    Linear,
    Symlog,
    Power,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Quality {
    #[default]
    Auto,
    High,
    Balanced,
    Fast,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum LayerKind {
    #[default]
    MeshFill,
    MeshEdges,
    MeshNodes,
    Polyline,
    /// Station point layer for `*_his.nc` history files (no UGRID mesh).
    Stations,
    /// Scatter/point cloud layer for `.xyz` ASCII point files (no mesh/grid).
    Points,
}

fn default_true() -> bool {
    true
}

fn default_opacity() -> f32 {
    1.0
}

fn default_edge_width() -> f32 {
    1.0
}

fn default_point_size() -> f32 {
    2.0
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StyleSpec {
    #[serde(default)]
    pub colormap: String,
    #[serde(default)]
    pub range_min: Option<f64>,
    #[serde(default)]
    pub range_max: Option<f64>,
    #[serde(default)]
    pub stretch: Stretch,
    #[serde(default)]
    pub reverse: bool,
    #[serde(default = "default_opacity")]
    pub opacity: f32,
    #[serde(default = "default_edge_width")]
    pub edge_width: f32,
    #[serde(default = "default_point_size")]
    pub point_size: f32,
    /// Optional line/marker color as hex `#RRGGBB` (used by boundary / polyline layers).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    /// Clip out-of-range scalar values to the colormap ends (default true).
    #[serde(default = "default_true")]
    pub clip: bool,
    /// Show the NaN/missing-value swatch in the colorbar (default true).
    #[serde(default = "default_true")]
    pub show_nan_swatch: bool,
}

impl Default for StyleSpec {
    fn default() -> Self {
        Self {
            colormap: String::new(),
            range_min: None,
            range_max: None,
            stretch: Stretch::default(),
            reverse: false,
            opacity: 1.0,
            edge_width: 1.0,
            point_size: 2.0,
            color: None,
            clip: true,
            show_nan_swatch: true,
        }
    }
}

/// Reserved time-axis metadata (raw CF `units` / `calendar`); always `None` for Phase 1 static grids.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct TimeAxis {
    #[serde(default)]
    pub values: Vec<f64>,
    #[serde(default)]
    pub units: String,
    #[serde(default)]
    pub calendar: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LayerSpec {
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub source: String,
    #[serde(default)]
    pub kind: LayerKind,
    #[serde(default = "default_true")]
    pub visible: bool,
    #[serde(default)]
    pub style: StyleSpec,
    /// Optional scalar variable / derived name (`z`, `area`, `edge_length`, or a column name).
    #[serde(default)]
    pub scalar: Option<String>,
    /// `#[serde(default)]` keeps older/newer `.d3dv.json` files forward compatible.
    #[serde(default)]
    pub time_axis: Option<TimeAxis>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct ViewState {
    pub center_x: f64,
    pub center_y: f64,
    pub pixels_per_meter: f64,
}

impl Default for ViewState {
    fn default() -> Self {
        Self {
            center_x: 0.0,
            center_y: 0.0,
            pixels_per_meter: 1.0,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct OverlayConfig {
    #[serde(default)]
    pub colorbar: bool,
    #[serde(default)]
    pub scale_bar: bool,
    #[serde(default)]
    pub graticule: bool,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub timestamp: Option<String>,
    #[serde(default)]
    pub nan_swatch: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RenderRequest {
    #[serde(default)]
    pub layers: Vec<LayerSpec>,
    #[serde(default)]
    pub view: ViewState,
    pub width: u32,
    pub height: u32,
    #[serde(default)]
    pub quality: Quality,
    #[serde(default)]
    pub overlays: OverlayConfig,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Workspace {
    #[serde(default = "default_schema_version")]
    pub schema_version: u32,
    #[serde(default)]
    pub layers: Vec<LayerSpec>,
    #[serde(default)]
    pub view: ViewState,
    #[serde(default)]
    pub overlays: OverlayConfig,
}

fn default_schema_version() -> u32 {
    SCHEMA_VERSION
}

impl Default for Workspace {
    fn default() -> Self {
        Self {
            schema_version: SCHEMA_VERSION,
            layers: Vec::new(),
            view: ViewState::default(),
            overlays: OverlayConfig::default(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layer_time_axis_is_serde_default_optional() {
        let json = r#"{
            "id": "l1",
            "name": "Bathymetry",
            "source": "grid.nc",
            "kind": "mesh_fill",
            "visible": true
        }"#;
        let layer: LayerSpec = serde_json::from_str(json).expect("layer without time_axis parses");
        assert!(layer.time_axis.is_none());
    }

    #[test]
    fn style_spec_defaults_are_visible_and_serde_friendly() {
        let d = StyleSpec::default();
        assert_eq!(d.opacity, 1.0);
        assert_eq!(d.edge_width, 1.0);
        assert_eq!(d.point_size, 2.0);
        assert!(d.clip);
        assert!(d.show_nan_swatch);
        // Layer JSON with a partial / missing style must stay fully visible.
        let layer: LayerSpec = serde_json::from_str(r#"{"id":"l1","source":"grid.nc"}"#)
            .expect("layer without style parses");
        assert_eq!(layer.style.opacity, 1.0);
        assert!(layer.style.clip);
        let layer2: LayerSpec = serde_json::from_str(
            r#"{"id":"l2","source":"grid.nc","style":{"colormap":"viridis"}}"#,
        )
        .expect("partial style parses");
        assert_eq!(layer2.style.opacity, 1.0);
        assert_eq!(layer2.style.edge_width, 1.0);
        assert!(layer2.style.show_nan_swatch);
    }

    #[test]
    fn stations_layer_kind_roundtrips() {
        let layer: LayerSpec =
            serde_json::from_str(r#"{"id":"s1","source":"FlowFM_his.nc","kind":"stations"}"#)
                .expect("stations layer parses");
        assert_eq!(layer.kind, LayerKind::Stations);
        let json = serde_json::to_string(&layer).unwrap();
        assert!(json.contains("\"kind\":\"stations\""));
    }

    #[test]
    fn points_layer_kind_roundtrips() {
        let layer: LayerSpec =
            serde_json::from_str(r#"{"id":"p1","source":"bathy.xyz","kind":"points"}"#)
                .expect("points layer parses");
        assert_eq!(layer.kind, LayerKind::Points);
        let json = serde_json::to_string(&layer).unwrap();
        assert!(json.contains("\"kind\":\"points\""));
    }

    #[test]
    fn workspace_schema_version_defaults() {
        let ws: Workspace = serde_json::from_str("{}").expect("empty workspace parses");
        assert_eq!(ws.schema_version, SCHEMA_VERSION);
        assert!(ws.layers.is_empty());
    }

    #[test]
    fn error_exit_codes_match_contract() {
        assert_eq!(
            D3dError::UnsupportedFormat("x".into()).exit_code(),
            ExitCode::UnsupportedFormat
        );
        assert_eq!(
            D3dError::NoAdapter("x".into()).exit_code(),
            ExitCode::NoAdapter
        );
        assert_eq!(D3dError::Timeout("x".into()).exit_code(), ExitCode::Timeout);
    }
}
