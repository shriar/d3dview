//! M0 perf-spike loader: reads the raw topology of a UGRID grid (enough for the naive
//! single-buffer GPU benchmark; the production reader arrives in task111/M1).

use std::path::Path;

use crate::types::D3dError;

#[derive(Debug, Clone)]
pub struct SpikeMesh {
    /// Local metric positions relative to the bbox centre (f32), same order as node ids.
    pub node_positions: Vec<[f32; 2]>,
    /// Triangle list indices (3 per triangle; quads split into 2 triangles).
    pub triangle_indices: Vec<u32>,
    /// Line list indices from `mesh2d_edge_nodes` (2 per edge).
    pub edge_indices: Vec<u32>,
    pub node_count: usize,
    pub face_count: usize,
    pub edge_count: usize,
    pub min_x: f64,
    pub max_x: f64,
    pub min_y: f64,
    pub max_y: f64,
}

fn start_index(file: &netcdf::File, var_name: &str) -> i64 {
    file.variable(var_name)
        .and_then(|v| v.attribute_value("start_index"))
        .and_then(|r| r.ok())
        .and_then(|v| v.try_into().ok())
        .unwrap_or(0)
}

fn read_f64s(file: &netcdf::File, name: &str) -> Result<Vec<f64>, D3dError> {
    let var = file
        .variable(name)
        .ok_or_else(|| D3dError::UnsupportedFormat(format!("missing variable `{name}`")))?;
    Ok(var.get_values::<f64, _>(..)?)
}

pub fn load_spike_mesh(path: &Path) -> Result<SpikeMesh, D3dError> {
    let file = netcdf::open(path)?;
    let x = read_f64s(&file, "mesh2d_node_x")?;
    let y = read_f64s(&file, "mesh2d_node_y")?;
    if x.len() != y.len() || x.is_empty() {
        return Err(D3dError::Corrupt("invalid node coordinate arrays".into()));
    }
    let node_count = x.len();
    let (mut min_x, mut max_x, mut min_y, mut max_y) = (
        f64::INFINITY,
        f64::NEG_INFINITY,
        f64::INFINITY,
        f64::NEG_INFINITY,
    );
    for i in 0..node_count {
        min_x = min_x.min(x[i]);
        max_x = max_x.max(x[i]);
        min_y = min_y.min(y[i]);
        max_y = max_y.max(y[i]);
    }
    let mid_lat = (min_y + max_y) * 0.5;
    let cx = (min_x + max_x) * 0.5;
    let cy = (min_y + max_y) * 0.5;
    let m_per_deg_lat = 110_540.0;
    let m_per_deg_lon = 111_320.0 * (mid_lat.to_radians().cos());
    let node_positions: Vec<[f32; 2]> = (0..node_count)
        .map(|i| {
            [
                ((x[i] - cx) * m_per_deg_lon) as f32,
                ((y[i] - cy) * m_per_deg_lat) as f32,
            ]
        })
        .collect();

    // faces
    let face_var = file
        .variable("mesh2d_face_nodes")
        .ok_or_else(|| D3dError::UnsupportedFormat("missing mesh2d_face_nodes".into()))?;
    let n_max = face_var.dimensions().get(1).map(|d| d.len()).unwrap_or(0);
    let face_vals: Vec<f64> = face_var.get_values::<f64, _>(..)?;
    let face_start = start_index(&file, "mesh2d_face_nodes");
    let face_count = face_vals.len().checked_div(n_max).unwrap_or(0);
    let mut triangle_indices = Vec::with_capacity(face_count * 6);
    for f in 0..face_count {
        let mut corners: Vec<u32> = Vec::with_capacity(4);
        for k in 0..n_max {
            let raw = face_vals[f * n_max + k];
            if !raw.is_finite() {
                continue;
            }
            let idx = raw as i64 - face_start;
            if idx >= 0 && (idx as usize) < node_count {
                corners.push(idx as u32);
            }
        }
        if corners.len() >= 3 {
            triangle_indices.extend_from_slice(&[corners[0], corners[1], corners[2]]);
        }
        if corners.len() == 4 {
            triangle_indices.extend_from_slice(&[corners[0], corners[2], corners[3]]);
        }
    }

    // edges (if absent in a file, empty list is fine for the spike)
    let mut edge_indices = Vec::new();
    let mut edge_count = 0usize;
    if let Some(edge_var) = file.variable("mesh2d_edge_nodes") {
        let e_vals: Vec<f64> = edge_var.get_values::<f64, _>(..)?;
        let e_start = start_index(&file, "mesh2d_edge_nodes");
        edge_count = e_vals.len() / 2;
        edge_indices.reserve(edge_count * 2);
        for e in 0..edge_count {
            let a = e_vals[e * 2];
            let b = e_vals[e * 2 + 1];
            if a.is_finite() && b.is_finite() {
                let ia = a as i64 - e_start;
                let ib = b as i64 - e_start;
                if ia >= 0 && ib >= 0 && (ia as usize) < node_count && (ib as usize) < node_count {
                    edge_indices.push(ia as u32);
                    edge_indices.push(ib as u32);
                }
            }
        }
    }

    Ok(SpikeMesh {
        node_positions,
        triangle_indices,
        edge_indices,
        node_count,
        face_count,
        edge_count,
        min_x,
        max_x,
        min_y,
        max_y,
    })
}
