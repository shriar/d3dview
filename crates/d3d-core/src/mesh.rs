//! Canonical mesh model + dataset inspection metadata.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::crs::Crs;
use crate::netcdf_probe::DimensionMeta;
use crate::types::TimeAxis;

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Bbox {
    pub min_x: f64,
    pub max_x: f64,
    pub min_y: f64,
    pub max_y: f64,
}

impl Bbox {
    pub fn width(&self) -> f64 {
        self.max_x - self.min_x
    }
    pub fn height(&self) -> f64 {
        self.max_y - self.min_y
    }
    pub fn center(&self) -> [f64; 2] {
        [
            (self.min_x + self.max_x) * 0.5,
            (self.min_y + self.max_y) * 0.5,
        ]
    }
}

/// Canonical mesh: f64 node xy, optional node z (NaN = missing), face CSR, edge list.
#[derive(Debug, Clone)]
pub struct Mesh {
    /// Node coordinates [x, y] = [longitude, latitude] for geographic CRS, or metres for projected.
    pub node_xy: Vec<[f64; 2]>,
    /// Node elevation (m); `None` when the source has no z variable. Missing/fill values are NaN.
    pub node_z: Option<Vec<f64>>,
    pub node_z_missing: usize,
    /// CSR face offsets (len = face_count + 1).
    pub face_offsets: Vec<u32>,
    /// Flat face corner node indices (len = face_offsets[last]).
    pub face_nodes: Vec<u32>,
    /// Edge node pairs (derived from faces when the file has no edge connectivity).
    pub edges: Vec<[u32; 2]>,
    pub bbox: Bbox,
    pub crs: Crs,
    pub metadata: MeshMetadata,
    /// Reserved time-axis metadata; `None` for Phase 1 static grids.
    pub time_axis: Option<TimeAxis>,
}

impl Mesh {
    pub fn node_count(&self) -> usize {
        self.node_xy.len()
    }
    pub fn face_count(&self) -> usize {
        self.face_offsets.len().saturating_sub(1)
    }
    pub fn edge_count(&self) -> usize {
        self.edges.len()
    }
    pub fn face(&self, face: usize) -> &[u32] {
        let a = self.face_offsets[face] as usize;
        let b = self.face_offsets[face + 1] as usize;
        &self.face_nodes[a..b]
    }
    pub fn node(&self, node: u32) -> [f64; 2] {
        self.node_xy[node as usize]
    }
    pub fn face_centroid(&self, face: usize) -> [f64; 2] {
        let corners = self.face(face);
        let mut sx = 0.0;
        let mut sy = 0.0;
        for &n in corners {
            let p = self.node_xy[n as usize];
            sx += p[0];
            sy += p[1];
        }
        let inv = 1.0 / corners.len().max(1) as f64;
        [sx * inv, sy * inv]
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MeshMetadata {
    pub source: Option<String>,
    pub title: Option<String>,
    pub conventions: Option<String>,
    pub history: Option<String>,
    pub container: String,
    pub mesh_variable: String,
    pub global_attributes: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VariableClass {
    Data,
    Aux,
    Index,
    GridMapping,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VariableInfo {
    pub name: String,
    pub dtype: String,
    pub dimensions: Vec<String>,
    pub classification: VariableClass,
    pub attributes: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DatasetInfo {
    pub path: String,
    pub container: String,
    pub dimensions: Vec<DimensionMeta>,
    pub variables: Vec<VariableInfo>,
    pub global_attributes: BTreeMap<String, String>,
    pub crs: Crs,
    pub mesh_variable: String,
    pub node_x_variable: String,
    pub node_y_variable: String,
    pub face_nodes_variable: String,
    pub edge_nodes_variable: Option<String>,
    pub node_z_variable: Option<String>,
}

impl DatasetInfo {
    /// Variable names exposed as selectable data fields (hides Index/Aux/GridMapping by default).
    pub fn data_variables(&self) -> Vec<&str> {
        self.variables
            .iter()
            .filter(|v| v.classification == VariableClass::Data)
            .map(|v| v.name.as_str())
            .collect()
    }
}
