//! Multi-file GIS workspace manager (`task114` / `task119`):
//! - Canonical-path source deduplication (`Mesh` + `.pli`)
//! - Shared `d3d_core::Workspace` metadata-only undo/redo snapshots (zero Mesh/GPU clones)
//! - Workspace CRS check: supported mismatches (EPSG:4326/3857/UTM) are reprojected by the
//!   loader; unsupported CRS pairs are refused with a clear message.
//! - Atomic `.d3dv.json` load/save with missing-source detection (`Locate…`)

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use d3d_core::geo::{ScalarLocation, edge_lengths, face_areas, web_mercator_xy};
use d3d_core::mapfile::MapFileSummary;
use d3d_core::pli::PliFile;
use d3d_core::query::MeshQueryIndex;
use d3d_core::stations::StationFileSummary;
use d3d_core::stats::MeshStats;
use d3d_core::{
    Crs, D3dError, DatasetInfo, LayerKind, LayerSpec, Mesh, SCHEMA_VERSION, StyleSpec, TimeAxis,
    Workspace,
};
use d3d_render::{Colormap, TileAabb, smart_default_range};

pub const MAX_UNDO_DEPTH: usize = 64;

#[allow(clippy::large_enum_variant)]
#[derive(Clone)]
pub enum SourceData {
    Mesh {
        mesh: Box<Mesh>,
        info: Box<Option<DatasetInfo>>,
        map_summary: Box<Option<MapFileSummary>>,
        node_z_f32: Option<Vec<f32>>,
        face_area_f32: Option<Vec<f32>>,
        edge_len_f32: Option<Vec<f32>>,
        stats: Box<Option<MeshStats>>,
        query: Option<std::sync::Arc<MeshQueryIndex>>,
    },
    Polyline {
        #[allow(dead_code)]
        pli: PliFile,
        #[allow(dead_code)]
        is_geographic: bool,
    },
    Overlay {
        #[allow(dead_code)]
        polylines: Vec<Vec<[f64; 2]>>,
        #[allow(dead_code)]
        points: Vec<[f64; 2]>,
        #[allow(dead_code)]
        is_geographic: bool,
        #[allow(dead_code)]
        kind_tag: &'static str,
    },
    /// D-Flow FM station history source (`*_his.nc`): metadata/variables + station points in
    /// workspace coordinates (for rendering, hit-testing and bounds).
    Stations {
        summary: Box<StationFileSummary>,
        points: Vec<[f64; 2]>,
        is_geographic: bool,
    },
    /// ASCII XYZ point cloud (`.xyz`): raw points in display coords (Web Mercator when
    /// geographic, otherwise native) + z values; rendered as GPU point sprites.
    Points {
        points: Vec<[f64; 3]>,
        stats: d3d_core::xyz::XyzStats,
        is_geographic: bool,
        bounds: TileAabb,
    },
}

pub struct SourceEntry {
    #[allow(dead_code)]
    pub canonical_key: String,
    #[allow(dead_code)]
    pub path: PathBuf,
    pub display_name: String,
    #[allow(dead_code)]
    pub crs: Crs,
    pub load_ms: f64,
    pub data: SourceData,
}

impl SourceEntry {
    /// CPU-side world bounds (camera space: Web Mercator for geographic sources, native
    /// coordinates for projected grids). Works even when the GPU mesh was LRU-evicted, so
    /// "Zoom to layer" is reliable for hidden / polyline / derived / evicted layers.
    pub fn world_bounds(&self) -> Option<TileAabb> {
        match &self.data {
            SourceData::Mesh { mesh, .. } => {
                let b = &mesh.bbox;
                if !b.min_x.is_finite()
                    || !b.max_x.is_finite()
                    || !b.min_y.is_finite()
                    || !b.max_y.is_finite()
                {
                    return None;
                }
                let (a, c) = if mesh.crs.is_geographic() {
                    (
                        web_mercator_xy(b.min_x.clamp(-180.0, 180.0), b.min_y.clamp(-85.0, 85.0)),
                        web_mercator_xy(b.max_x.clamp(-180.0, 180.0), b.max_y.clamp(-85.0, 85.0)),
                    )
                } else {
                    ([b.min_x, b.min_y], [b.max_x, b.max_y])
                };
                let out = TileAabb {
                    min_x: a[0].min(c[0]),
                    max_x: a[0].max(c[0]),
                    min_y: a[1].min(c[1]),
                    max_y: a[1].max(c[1]),
                };
                out.is_valid().then_some(out)
            }
            SourceData::Polyline {
                pli, is_geographic, ..
            } => {
                let mut out = TileAabb::empty();
                for block in &pli.polylines {
                    for p in &block.points {
                        if !p[0].is_finite() || !p[1].is_finite() {
                            continue;
                        }
                        let [x, y] = if *is_geographic {
                            web_mercator_xy(p[0].clamp(-180.0, 180.0), p[1].clamp(-85.0, 85.0))
                        } else {
                            [p[0], p[1]]
                        };
                        out = out.union(TileAabb {
                            min_x: x,
                            max_x: x,
                            min_y: y,
                            max_y: y,
                        });
                    }
                }
                out.is_valid().then_some(out)
            }
            SourceData::Overlay {
                polylines,
                points,
                is_geographic,
                ..
            } => {
                let mut out = TileAabb::empty();
                let mut inc = |p: [f64; 2]| {
                    if !p[0].is_finite() || !p[1].is_finite() {
                        return;
                    }
                    let [x, y] = if *is_geographic {
                        web_mercator_xy(p[0].clamp(-180.0, 180.0), p[1].clamp(-85.0, 85.0))
                    } else {
                        p
                    };
                    out = out.union(TileAabb {
                        min_x: x,
                        max_x: x,
                        min_y: y,
                        max_y: y,
                    });
                };
                for line in polylines {
                    for &p in line {
                        inc(p);
                    }
                }
                for &p in points {
                    inc(p);
                }
                out.is_valid().then_some(out)
            }
            SourceData::Points { bounds, .. } => bounds.is_valid().then_some(*bounds),
            SourceData::Stations {
                points,
                is_geographic,
                ..
            } => {
                let mut out = TileAabb::empty();
                for &p in points {
                    if !p[0].is_finite() || !p[1].is_finite() {
                        continue;
                    }
                    let [x, y] = if *is_geographic {
                        web_mercator_xy(p[0].clamp(-180.0, 180.0), p[1].clamp(-85.0, 85.0))
                    } else {
                        p
                    };
                    out = out.union(TileAabb {
                        min_x: x,
                        max_x: x,
                        min_y: y,
                        max_y: y,
                    });
                }
                out.is_valid().then_some(out)
            }
        }
    }

    pub fn scalar_f32(&mut self, name: &str) -> Option<(ScalarLocation, Vec<f32>, &'static str)> {
        if let SourceData::Points { points, .. } = &self.data {
            return match name {
                "z" => Some((
                    ScalarLocation::Node,
                    points.iter().map(|p| p[2] as f32).collect(),
                    "m",
                )),
                _ => None,
            };
        }
        let SourceData::Mesh {
            mesh,
            node_z_f32,
            face_area_f32,
            edge_len_f32,
            ..
        } = &mut self.data
        else {
            return None;
        };
        match name {
            "z" | "mesh2d_node_z" => {
                let vals = node_z_f32.clone()?;
                Some((ScalarLocation::Node, vals, "m"))
            }
            "area" | "face_area" => {
                if face_area_f32.is_none()
                    && let Ok(v) = face_areas(mesh, None)
                {
                    *face_area_f32 = Some(v.into_iter().map(|x| x as f32).collect());
                }
                Some((ScalarLocation::Face, face_area_f32.clone()?, "m2"))
            }
            "edge_length" | "length" => {
                if edge_len_f32.is_none()
                    && let Ok(v) = edge_lengths(mesh, None)
                {
                    *edge_len_f32 = Some(v.into_iter().map(|x| x as f32).collect());
                }
                Some((ScalarLocation::Edge, edge_len_f32.clone()?, "m"))
            }
            _ => None,
        }
    }
}

pub fn canonical_key(path: &Path) -> String {
    std::fs::canonicalize(path)
        .unwrap_or_else(|_| path.to_path_buf())
        .display()
        .to_string()
}

pub fn check_crs_compatible(workspace_crs: Option<&Crs>, incoming: &Crs) -> Result<(), String> {
    let Some(ws_crs) = workspace_crs else {
        return Ok(());
    };
    if matches!(ws_crs, Crs::Unknown) || matches!(incoming, Crs::Unknown) {
        return Ok(());
    }
    let same_kind = ws_crs.is_geographic() == incoming.is_geographic();
    let same_epsg = match (ws_crs.epsg(), incoming.epsg()) {
        (Some(a), Some(b)) => a == b,
        _ => true,
    };
    if (same_kind && same_epsg) || d3d_core::transform::can_transform(incoming, ws_crs) {
        Ok(())
    } else {
        Err(format!(
            "CRS mismatch: workspace uses {}, but file uses {}. Built-in reprojection supports EPSG:4326, 3857 and UTM 326xx/327xx.",
            ws_crs.label(),
            incoming.label()
        ))
    }
}

pub struct WorkspaceState {
    pub workspace: Workspace,
    pub sources: HashMap<String, SourceEntry>,
    pub active_layer_id: Option<String>,
    pub workspace_crs: Option<Crs>,
    pub workspace_path: Option<PathBuf>,
    pub collapsed_groups: HashMap<String, bool>,
    pub show_all_vars: bool,
    pub missing_sources: Vec<String>,
    undo_stack: Vec<Workspace>,
    redo_stack: Vec<Workspace>,
    next_layer_seq: u64,
}

impl Default for WorkspaceState {
    fn default() -> Self {
        Self {
            workspace: Workspace::default(),
            sources: HashMap::new(),
            active_layer_id: None,
            workspace_crs: None,
            workspace_path: None,
            collapsed_groups: HashMap::new(),
            show_all_vars: false,
            missing_sources: Vec::new(),
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            next_layer_seq: 1,
        }
    }
}

impl WorkspaceState {
    /// Captures a **metadata-only** undo snapshot (`Workspace::clone` — no Mesh/GPU buffers).
    pub fn snapshot(&mut self) {
        self.undo_stack.push(self.workspace.clone());
        if self.undo_stack.len() > MAX_UNDO_DEPTH {
            self.undo_stack.remove(0);
        }
        self.redo_stack.clear();
    }

    pub fn undo(&mut self) -> bool {
        let Some(prev) = self.undo_stack.pop() else {
            return false;
        };
        self.redo_stack.push(self.workspace.clone());
        self.workspace = prev;
        if let Some(active) = &self.active_layer_id
            && self.workspace.layer(active).is_none()
        {
            self.active_layer_id = self.workspace.layers.last().map(|l| l.id.clone());
        }
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(next) = self.redo_stack.pop() else {
            return false;
        };
        self.undo_stack.push(self.workspace.clone());
        self.workspace = next;
        true
    }

    pub fn can_undo(&self) -> bool {
        !self.undo_stack.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo_stack.is_empty()
    }

    pub fn next_layer_id(&mut self, prefix: &str) -> String {
        loop {
            let id = format!("{prefix}-{}", self.next_layer_seq);
            self.next_layer_seq += 1;
            if self.workspace.layer(&id).is_none() {
                return id;
            }
        }
    }

    /// Next unused palette color for a new polyline/boundary layer.
    pub fn next_polyline_color(&self) -> String {
        d3d_core::color::next_polyline_color(&self.workspace)
    }

    pub fn active_layer(&self) -> Option<&LayerSpec> {
        let id = self.active_layer_id.as_deref()?;
        self.workspace.layer(id)
    }

    pub fn active_layer_mut(&mut self) -> Option<&mut LayerSpec> {
        let id = self.active_layer_id.clone()?;
        self.workspace.layer_mut(&id)
    }

    /// Creates a default `MeshFill` (bathymetry `z` p2–p98 if present) layer for a loaded source.
    /// Reuses a range precomputed on the loader thread when available so the UI thread never
    /// sorts the full 1M-node z array (keeps UI blocks < 16 ms on load).
    pub fn add_default_mesh_layer_with_range(
        &mut self,
        source_key: &str,
        precomputed_range: Option<(f64, f64)>,
    ) -> Option<String> {
        let (display, has_z, smart_range) = {
            let entry = self.sources.get(source_key)?;
            let SourceData::Mesh { node_z_f32, .. } = &entry.data else {
                return None;
            };
            let has_valid_z = node_z_f32
                .as_deref()
                .is_some_and(|vals| vals.iter().any(|v| v.is_finite()));
            let range = if has_valid_z {
                node_z_f32.as_deref().map(|vals| {
                    precomputed_range
                        .unwrap_or_else(|| smart_default_range(vals, Colormap::Bathymetry))
                })
            } else {
                None
            };
            (entry.display_name.clone(), has_valid_z, range)
        };
        self.snapshot();
        let id = self.next_layer_id("mesh");
        let (scalar, name, colormap, rmin, rmax) = if has_z {
            let (lo, hi) = smart_range.unwrap_or((-10.0, 2.0));
            (
                Some("z".to_string()),
                format!("{display} — z"),
                "bathymetry".to_string(),
                Some(lo),
                Some(hi),
            )
        } else {
            (
                None,
                format!("{display} — grid fill + edges"),
                String::new(),
                None,
                None,
            )
        };
        let layer = LayerSpec {
            id: id.clone(),
            name,
            source: source_key.to_string(),
            kind: LayerKind::MeshFill,
            visible: true,
            style: StyleSpec {
                colormap,
                range_min: rmin,
                range_max: rmax,
                opacity: 1.0,
                edge_width: 1.0,
                point_size: 2.0,
                ..Default::default()
            },
            scalar,
            time_axis: None,
        };
        let _ = self.workspace.add_layer(layer);
        self.active_layer_id = Some(id.clone());
        Some(id)
    }

    pub fn add_default_points_layer_with_range(
        &mut self,
        source_key: &str,
        precomputed_range: Option<(f64, f64)>,
    ) -> Option<String> {
        let (display, range) = {
            let entry = self.sources.get(source_key)?;
            let SourceData::Points { stats, .. } = &entry.data else {
                return None;
            };
            let zr = (stats.min_z.is_finite() && stats.max_z.is_finite())
                .then(|| precomputed_range.unwrap_or((stats.min_z, stats.max_z)));
            (entry.display_name.clone(), zr)
        };
        self.snapshot();
        let id = self.next_layer_id("pts");
        let (rmin, rmax) = range
            .map(|(a, b)| (Some(a), Some(b)))
            .unwrap_or((None, None));
        let layer = LayerSpec {
            id: id.clone(),
            name: format!("{display} — points (z)"),
            source: source_key.to_string(),
            kind: LayerKind::Points,
            visible: true,
            style: StyleSpec {
                colormap: "bathymetry".into(),
                range_min: rmin,
                range_max: rmax,
                opacity: 1.0,
                edge_width: 1.0,
                point_size: 2.5,
                ..Default::default()
            },
            scalar: Some("z".into()),
            time_axis: None,
        };
        let _ = self.workspace.add_layer(layer);
        self.active_layer_id = Some(id.clone());
        Some(id)
    }

    pub fn add_polyline_layer(&mut self, source_key: &str) -> Option<String> {
        let display = self.sources.get(source_key)?.display_name.clone();
        self.snapshot();
        let id = self.next_layer_id("pli");
        let color = self.next_polyline_color();
        let layer = LayerSpec {
            id: id.clone(),
            name: format!("{display} (boundary)"),
            source: source_key.to_string(),
            kind: LayerKind::Polyline,
            visible: true,
            style: StyleSpec {
                opacity: 0.95,
                edge_width: 1.5,
                color: Some(color),
                ..Default::default()
            },
            scalar: None,
            time_axis: None,
        };
        let _ = self.workspace.add_layer(layer);
        self.active_layer_id = Some(id.clone());
        Some(id)
    }

    /// Drag-and-drop layer reorder: places `dragged_id` immediately above (`above=true`, higher
    /// z-order / later list index) or below (`above=false`) `target_id`. No-op when equal.
    pub fn move_layer_relative(
        &mut self,
        dragged_id: &str,
        target_id: &str,
        above: bool,
    ) -> Result<(), D3dError> {
        if dragged_id == target_id {
            return Ok(());
        }
        let layers = &mut self.workspace.layers;
        let from = layers
            .iter()
            .position(|l| l.id == dragged_id)
            .ok_or_else(|| D3dError::Validation(format!("layer id `{dragged_id}` not found")))?;
        if !layers.iter().any(|l| l.id == target_id) {
            return Err(D3dError::Validation(format!(
                "layer id `{target_id}` not found"
            )));
        }
        let layer = layers.remove(from);
        let target_pos = layers
            .iter()
            .position(|l| l.id == target_id)
            .expect("target checked above");
        let insert = if above { target_pos + 1 } else { target_pos };
        layers.insert(insert, layer);
        Ok(())
    }

    /// Adds a scalar-free grid geometry layer: `flat` (flat fill + edges), `edges` (grid lines
    /// only) or `nodes` (mesh nodes). Lets users inspect the mesh itself, not only a scalar field.
    pub fn add_grid_layer(&mut self, source_key: &str, mode: &str) -> Option<String> {
        let display = self.sources.get(source_key)?.display_name.clone();
        self.snapshot();
        let id = self.next_layer_id("grid");
        let (kind, label) = match mode {
            "flat" => (LayerKind::MeshFill, "grid fill + edges"),
            "edges" => (LayerKind::MeshEdges, "grid edges"),
            "nodes" => (LayerKind::MeshNodes, "grid nodes"),
            _ => return None,
        };
        let layer = LayerSpec {
            id: id.clone(),
            name: format!("{display} — {label}"),
            source: source_key.to_string(),
            kind,
            visible: true,
            style: StyleSpec {
                opacity: 1.0,
                edge_width: 1.0,
                point_size: 3.0,
                ..Default::default()
            },
            scalar: None,
            time_axis: None,
        };
        let _ = self.workspace.add_layer(layer);
        self.active_layer_id = Some(id.clone());
        Some(id)
    }

    pub fn add_overlay_layer(&mut self, source_key: &str, label: &str) -> Option<String> {
        let display = self.sources.get(source_key)?.display_name.clone();
        self.snapshot();
        let id = self.next_layer_id("ovl");
        let color = self.next_polyline_color();
        let layer = LayerSpec {
            id: id.clone(),
            name: format!("{display} ({label})"),
            source: source_key.to_string(),
            kind: LayerKind::Polyline,
            visible: true,
            style: StyleSpec {
                opacity: 0.95,
                edge_width: 1.5,
                point_size: 3.0,
                color: Some(color),
                ..Default::default()
            },
            scalar: None,
            time_axis: None,
        };
        let _ = self.workspace.add_layer(layer);
        self.active_layer_id = Some(id.clone());
        Some(id)
    }

    pub fn add_station_layer(&mut self, source_key: &str) -> Option<String> {
        let display = self.sources.get(source_key)?.display_name.clone();
        self.snapshot();
        let id = self.next_layer_id("stn");
        let layer = LayerSpec {
            id: id.clone(),
            name: format!("{display} — stations"),
            source: source_key.to_string(),
            kind: LayerKind::Stations,
            visible: true,
            style: StyleSpec {
                opacity: 1.0,
                edge_width: 1.0,
                point_size: 5.0,
                ..Default::default()
            },
            scalar: None,
            time_axis: None,
        };
        let _ = self.workspace.add_layer(layer);
        self.active_layer_id = Some(id.clone());
        Some(id)
    }

    /// Removes a loaded file/source from the app: drops all workspace layers referencing it,
    /// removes the source entry, clears undo/redo snapshots (which could otherwise resurrect
    /// dangling layers) and resets workspace CRS when no sources remain. **Never touches the
    /// file on disk.** Returns the removed layer ids, or `None` if nothing referenced the key.
    pub fn unload_source(&mut self, source_key: &str) -> Option<Vec<String>> {
        let had_source = self.sources.contains_key(source_key);
        let removed: Vec<String> = self
            .workspace
            .layers
            .iter()
            .filter(|l| l.source == source_key)
            .map(|l| l.id.clone())
            .collect();
        let had_missing = self.missing_sources.iter().any(|s| s == source_key);
        if !had_source && removed.is_empty() && !had_missing {
            return None;
        }
        self.workspace.layers.retain(|l| l.source != source_key);
        self.sources.remove(source_key);
        self.missing_sources.retain(|s| s != source_key);
        if let Some(active) = &self.active_layer_id
            && self.workspace.layer(active).is_none()
        {
            self.active_layer_id = self.workspace.layers.last().map(|l| l.id.clone());
        }
        if self.sources.is_empty() {
            self.workspace_crs = None;
        }
        self.undo_stack.clear();
        self.redo_stack.clear();
        Some(removed)
    }

    pub fn add_time_layer(
        &mut self,
        source_key: &str,
        var_name: &str,
        location: ScalarLocation,
        range: Option<(f64, f64)>,
    ) -> Option<String> {
        let (display, time_meta) = {
            let entry = self.sources.get(source_key)?;
            let SourceData::Mesh { map_summary, .. } = &entry.data else {
                return None;
            };
            let ta = map_summary
                .as_ref()
                .as_ref()
                .and_then(|s| s.time.as_ref())
                .map(|t| TimeAxis {
                    values: t.values_secs.clone(),
                    units: t.units.clone(),
                    calendar: t.calendar.clone(),
                });
            (entry.display_name.clone(), ta)
        };
        let (kind, cm) = match location {
            ScalarLocation::Node => (LayerKind::MeshFill, "bathymetry"),
            ScalarLocation::Face => (LayerKind::MeshFill, "viridis"),
            ScalarLocation::Edge => (LayerKind::MeshEdges, "turbo"),
        };
        let (rmin, rmax) = range
            .map(|(a, b)| (Some(a), Some(b)))
            .unwrap_or((None, None));
        self.snapshot();
        let id = self.next_layer_id("time");
        let layer = LayerSpec {
            id: id.clone(),
            name: format!("{display} — {var_name}"),
            source: source_key.to_string(),
            kind,
            visible: true,
            style: StyleSpec {
                colormap: cm.to_string(),
                range_min: rmin,
                range_max: rmax,
                opacity: 1.0,
                edge_width: 1.2,
                point_size: 2.5,
                ..Default::default()
            },
            scalar: Some(var_name.to_string()),
            time_axis: time_meta,
        };
        let _ = self.workspace.add_layer(layer);
        self.active_layer_id = Some(id.clone());
        Some(id)
    }

    pub fn add_derived_layer(&mut self, source_key: &str, scalar_name: &str) -> Option<String> {
        let (kind, cm, label) = match scalar_name {
            "z" | "mesh2d_node_z" => (LayerKind::MeshFill, "bathymetry", "z (node)"),
            "area" => (LayerKind::MeshFill, "viridis", "area (face)"),
            "edge_length" => (LayerKind::MeshEdges, "turbo", "edge_length (edge)"),
            _ => return None,
        };
        let range = self
            .sources
            .get_mut(source_key)?
            .scalar_f32(scalar_name)
            .map(|(_, vals, _)| {
                smart_default_range(&vals, Colormap::parse(cm).unwrap_or_default())
            });
        let display = self.sources.get(source_key)?.display_name.clone();
        self.snapshot();
        let id = self.next_layer_id("lyr");
        let (rmin, rmax) = range
            .map(|(a, b)| (Some(a), Some(b)))
            .unwrap_or((None, None));
        let layer = LayerSpec {
            id: id.clone(),
            name: format!("{display} — {label}"),
            source: source_key.to_string(),
            kind,
            visible: true,
            style: StyleSpec {
                colormap: cm.to_string(),
                range_min: rmin,
                range_max: rmax,
                opacity: 1.0,
                edge_width: 1.2,
                point_size: 2.5,
                ..Default::default()
            },
            scalar: Some(scalar_name.to_string()),
            time_axis: None,
        };
        let _ = self.workspace.add_layer(layer);
        self.active_layer_id = Some(id.clone());
        Some(id)
    }

    pub fn duplicate_layer(&mut self, layer_id: &str) -> Option<String> {
        let mut copy = self.workspace.layer(layer_id)?.clone();
        self.snapshot();
        let new_id = self.next_layer_id("dup");
        copy.id = new_id.clone();
        copy.name = format!("{} (copy)", copy.name);
        if copy.kind == LayerKind::Polyline {
            copy.style.color = Some(self.next_polyline_color());
        }
        let _ = self.workspace.add_layer(copy);
        self.active_layer_id = Some(new_id.clone());
        Some(new_id)
    }

    /// Groups layer ids by canonical source path in display order (top-down in UI).
    pub fn file_groups(&self) -> Vec<(String, Vec<String>)> {
        let mut order: Vec<String> = Vec::new();
        let mut map: HashMap<String, Vec<String>> = HashMap::new();
        for l in self.workspace.layers.iter().rev() {
            if !map.contains_key(&l.source) {
                order.push(l.source.clone());
            }
            map.entry(l.source.clone()).or_default().push(l.id.clone());
        }
        // Keep loaded sources visible as (empty) file groups even when all their layers were
        // removed individually, so the file can still be unloaded via its group header.
        let mut orphan_sources: Vec<String> = self
            .sources
            .keys()
            .filter(|k| !map.contains_key(*k))
            .cloned()
            .collect();
        orphan_sources.sort();
        for src in orphan_sources {
            order.push(src.clone());
            map.entry(src).or_default();
        }
        order
            .into_iter()
            .map(|src| {
                let ids = map.remove(&src).unwrap_or_default();
                (src, ids)
            })
            .collect()
    }

    /// Saves workspace atomically using the exact shared `d3d_core::Workspace` schema.
    pub fn save_workspace(&self, path: &Path) -> Result<(), String> {
        let mut ws = self.workspace.clone();
        ws.schema_version = SCHEMA_VERSION;
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let tmp = path.with_extension("d3dv.json.tmp");
        let text = serde_json::to_string_pretty(&ws).map_err(|e| e.to_string())?;
        std::fs::write(&tmp, text.as_bytes()).map_err(|e| e.to_string())?;
        std::fs::rename(&tmp, path).map_err(|e| e.to_string())?;
        Ok(())
    }

    /// Loads & validates `.d3dv.json` (shared schema with `d3d-cli workspace`).
    /// Returns `(workspace, missing_source_paths)`.
    pub fn read_workspace_file(path: &Path) -> Result<(Workspace, Vec<String>), String> {
        let text = std::fs::read_to_string(path).map_err(|e| format!("read error: {e}"))?;
        let ws: Workspace =
            serde_json::from_str(&text).map_err(|e| format!("corrupt workspace JSON: {e}"))?;
        let issues = ws.validate();
        if !issues.is_empty() {
            let msg = issues
                .iter()
                .map(|i| format!("{}: {}", i.kind, i.message))
                .collect::<Vec<_>>()
                .join("; ");
            return Err(format!("invalid workspace: {msg}"));
        }
        let mut missing = Vec::new();
        for l in &ws.layers {
            let p = resolve_source_path(path, &l.source);
            if !p.exists() && !missing.contains(&l.source) {
                missing.push(l.source.clone());
            }
        }
        Ok((ws, missing))
    }

    /// Relinks a missing source path across all layers referencing `old_source`.
    pub fn relink_source(&mut self, old_source: &str, new_path: &Path) {
        let new_key = canonical_key(new_path);
        self.snapshot();
        for l in &mut self.workspace.layers {
            if l.source == old_source {
                l.source = new_key.clone();
            }
        }
        self.missing_sources.retain(|s| s != old_source);
    }
}

pub fn resolve_source_path(workspace_path: &Path, source: &str) -> PathBuf {
    let p = PathBuf::from(source);
    if p.is_absolute() {
        p
    } else if let Some(parent) = workspace_path.parent() {
        parent.join(p)
    } else {
        p
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn tmp_ws_path(tag: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!("d3d-ws-test-{tag}-{nanos}.d3dv.json"))
    }

    #[test]
    fn crs_compatibility_allows_supported_transforms_and_refuses_unknown() {
        let wgs = Crs::Geographic {
            epsg: Some(4326),
            wkt: None,
        };
        let utm = Crs::Projected {
            epsg: Some(32646),
            units: "m".into(),
        };
        let other = Crs::Projected {
            epsg: Some(2154),
            units: "m".into(),
        };
        assert!(check_crs_compatible(Some(&wgs), &wgs).is_ok());
        // WGS84 <-> UTM 46N is supported by built-in reprojection
        assert!(check_crs_compatible(Some(&wgs), &utm).is_ok());
        assert!(check_crs_compatible(Some(&utm), &wgs).is_ok());
        // Unsupported projected CRS is still refused clearly
        assert!(check_crs_compatible(Some(&wgs), &other).is_err());
        assert!(check_crs_compatible(None, &utm).is_ok());
    }

    #[test]
    fn drag_reorder_relative_positions() {
        let mut st = WorkspaceState::default();
        for id in ["a", "b", "c"] {
            st.workspace
                .add_layer(LayerSpec {
                    id: id.into(),
                    name: id.into(),
                    source: "g.nc".into(),
                    kind: LayerKind::MeshFill,
                    visible: true,
                    style: StyleSpec::default(),
                    scalar: None,
                    time_axis: None,
                })
                .unwrap();
        }
        // initial z-order bottom->top: a, b, c (display: c, b, a)
        // drag a above c (top) -> b, c, a
        st.move_layer_relative("a", "c", true).unwrap();
        let ids = |st: &WorkspaceState| -> Vec<String> {
            st.workspace.layers.iter().map(|l| l.id.clone()).collect()
        };
        assert_eq!(ids(&st), vec!["b", "c", "a"]);
        // drag a below b -> a, b, c
        st.move_layer_relative("a", "b", false).unwrap();
        assert_eq!(ids(&st), vec!["a", "b", "c"]);
        // drag a above b -> b, a, c (display c, a, b)
        st.move_layer_relative("a", "b", true).unwrap();
        assert_eq!(ids(&st), vec!["b", "a", "c"]);
        // self drop is a no-op; unknown ids error
        st.move_layer_relative("a", "a", true).unwrap();
        assert_eq!(ids(&st), vec!["b", "a", "c"]);
        assert!(st.move_layer_relative("nope", "a", true).is_err());
        assert!(st.move_layer_relative("a", "nope", true).is_err());
        assert_eq!(ids(&st), vec!["b", "a", "c"]);
    }

    #[test]
    fn metadata_undo_redo_is_independent() {
        let mut st = WorkspaceState::default();
        st.snapshot();
        st.workspace
            .add_layer(LayerSpec {
                id: "l1".into(),
                name: "Layer 1".into(),
                source: "a.nc".into(),
                kind: LayerKind::MeshFill,
                visible: true,
                style: StyleSpec {
                    opacity: 1.0,
                    ..Default::default()
                },
                scalar: Some("z".into()),
                time_axis: None,
            })
            .unwrap();
        assert_eq!(st.workspace.layers.len(), 1);
        assert!(st.undo());
        assert!(st.workspace.layers.is_empty());
        assert!(st.redo());
        assert_eq!(st.workspace.layers.len(), 1);
    }

    #[test]
    fn workspace_round_trips_cli_schema_and_detects_missing() {
        let p = tmp_ws_path("rt");
        let mut st = WorkspaceState::default();
        st.workspace
            .add_layer(LayerSpec {
                id: "bathy".into(),
                name: "Bathymetry".into(),
                source: "/definitely/missing/grid_net.nc".into(),
                kind: LayerKind::MeshFill,
                visible: true,
                style: StyleSpec {
                    colormap: "bathymetry".into(),
                    opacity: 1.0,
                    ..Default::default()
                },
                scalar: Some("z".into()),
                time_axis: None,
            })
            .unwrap();
        st.save_workspace(&p).unwrap();
        let (loaded, missing) = WorkspaceState::read_workspace_file(&p).unwrap();
        assert_eq!(loaded.schema_version, SCHEMA_VERSION);
        assert_eq!(loaded.layers[0].id, "bathy");
        assert_eq!(loaded.layers[0].scalar.as_deref(), Some("z"));
        assert_eq!(missing.len(), 1);
        let _ = std::fs::remove_file(&p);
    }

    #[test]
    fn source_world_bounds_work_for_mesh_and_evicted_polyline() {
        use d3d_core::crs::Crs;
        use d3d_core::mesh::{Bbox, MeshMetadata};
        use d3d_core::pli::{PliFile, Polyline};
        use std::collections::BTreeMap;

        let mesh = Mesh {
            node_xy: vec![[89.0, 20.0], [91.0, 20.0], [91.0, 22.0], [89.0, 22.0]],
            node_z: None,
            node_z_missing: 0,
            face_offsets: vec![0, 4],
            face_nodes: vec![0, 1, 2, 3],
            edges: vec![[0, 1], [1, 2], [2, 3], [3, 0]],
            bbox: Bbox {
                min_x: 89.0,
                max_x: 91.0,
                min_y: 20.0,
                max_y: 22.0,
            },
            crs: Crs::Geographic {
                epsg: Some(4326),
                wkt: None,
            },
            metadata: MeshMetadata {
                source: None,
                title: None,
                conventions: None,
                history: None,
                container: "test".into(),
                mesh_variable: "mesh2d".into(),
                global_attributes: BTreeMap::new(),
            },
            time_axis: None,
        };
        let entry = SourceEntry {
            canonical_key: "k".into(),
            path: PathBuf::from("grid.nc"),
            display_name: "grid.nc".into(),
            crs: mesh.crs.clone(),
            load_ms: 1.0,
            data: SourceData::Mesh {
                mesh: Box::new(mesh),
                info: Box::new(None),
                map_summary: Box::new(None),
                node_z_f32: None,
                face_area_f32: None,
                edge_len_f32: None,
                stats: Box::new(None),
                query: None,
            },
        };
        let b = entry.world_bounds().expect("mesh bounds");
        let e = web_mercator_xy(89.0, 20.0);
        let f = web_mercator_xy(91.0, 22.0);
        assert!((b.min_x - e[0].min(f[0])).abs() < 1e-6);
        assert!((b.max_y - e[1].max(f[1])).abs() < 1e-6);
        assert!(b.is_valid());

        let pli = PliFile {
            polylines: vec![Polyline {
                name: "bnd".into(),
                columns: 2,
                points: vec![[90.0, 21.0, 0.0], [90.5, 21.5, 0.0]],
            }],
        };
        let entry_p = SourceEntry {
            canonical_key: "p".into(),
            path: PathBuf::from("bnd.pli"),
            display_name: "bnd.pli".into(),
            crs: mesh_crs_unused(),
            load_ms: 1.0,
            data: SourceData::Polyline {
                pli,
                is_geographic: true,
            },
        };
        let pb = entry_p.world_bounds().expect("polyline bounds");
        assert!(pb.is_valid());
        assert!(pb.max_x > pb.min_x);
    }

    #[test]
    fn unload_source_removes_layers_and_keeps_disk_file() {
        let dir = std::env::temp_dir().join(format!(
            "d3d-unload-test-{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let disk_file = dir.join("flow_his.nc");
        std::fs::write(&disk_file, b"not deleted").unwrap();
        let key_a = disk_file.display().to_string();
        let key_b = "other_source.nc".to_string();
        let mut st = WorkspaceState::default();
        for (id, name, src) in [
            ("a1", "a1", key_a.as_str()),
            ("b1", "b1", key_b.as_str()),
            ("a2", "a2", key_a.as_str()),
        ] {
            st.workspace
                .add_layer(LayerSpec {
                    id: id.into(),
                    name: name.into(),
                    source: src.into(),
                    kind: LayerKind::MeshFill,
                    visible: true,
                    style: StyleSpec::default(),
                    scalar: None,
                    time_axis: None,
                })
                .unwrap();
        }
        st.active_layer_id = Some("a2".into());
        st.snapshot();
        assert!(st.can_undo());
        let removed = st.unload_source(&key_a).expect("source existed");
        assert_eq!(removed, vec!["a1".to_string(), "a2".to_string()]);
        let remaining: Vec<String> = st.workspace.layers.iter().map(|l| l.id.clone()).collect();
        assert_eq!(remaining, vec!["b1".to_string()]);
        assert_eq!(st.active_layer_id.as_deref(), Some("b1"));
        assert!(!st.can_undo() && !st.can_redo());
        assert!(st.unload_source(&key_a).is_none());
        assert!(disk_file.exists());
        assert_eq!(std::fs::read(&disk_file).unwrap(), b"not deleted");
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn mesh_crs_unused() -> Crs {
        Crs::Geographic {
            epsg: Some(4326),
            wkt: None,
        }
    }
}
