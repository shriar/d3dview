//! CPU-only spatial queries: face-at-point (uniform grid of face bboxes) and nearest node
//! (expanding ring search on a node grid). Zero GPU required.

use serde::{Deserialize, Serialize};

use crate::geo::face_area;
use crate::mesh::Mesh;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FaceQuery {
    pub face_id: u32,
    pub nodes: Vec<u32>,
    pub node_count: usize,
    /// Mean of corner coordinates (mesh CRS units: lon/lat or metres).
    pub centroid: [f64; 2],
    /// Mean of finite corner z values (None when the mesh has no z / all corners missing).
    pub z: Option<f64>,
    pub area_m2: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NodeQuery {
    pub node_id: u32,
    pub x: f64,
    pub y: f64,
    pub z: Option<f64>,
}

pub struct MeshQueryIndex {
    nx: usize,
    ny: usize,
    min_x: f64,
    min_y: f64,
    cell_w: f64,
    cell_h: f64,
    face_cells: Vec<Vec<u32>>,
    node_cells: Vec<Vec<u32>>,
}

fn clamp_idx(v: isize, n: usize) -> usize {
    v.clamp(0, n as isize - 1) as usize
}

impl MeshQueryIndex {
    pub fn build(mesh: &Mesh) -> Self {
        let res = ((mesh.face_count().max(mesh.node_count()) as f64)
            .sqrt()
            .ceil() as usize)
            .clamp(1, 512);
        let nx = res;
        let ny = res;
        let b = mesh.bbox;
        let cell_w = ((b.max_x - b.min_x) / nx as f64)
            .abs()
            .max(f64::MIN_POSITIVE);
        let cell_h = ((b.max_y - b.min_y) / ny as f64)
            .abs()
            .max(f64::MIN_POSITIVE);
        let mut face_cells = vec![Vec::new(); nx * ny];
        for f in 0..mesh.face_count() {
            let corners = mesh.face(f);
            let (mut fx0, mut fx1, mut fy0, mut fy1) = (
                f64::INFINITY,
                f64::NEG_INFINITY,
                f64::INFINITY,
                f64::NEG_INFINITY,
            );
            for &n in corners {
                let p = mesh.node_xy[n as usize];
                fx0 = fx0.min(p[0]);
                fx1 = fx1.max(p[0]);
                fy0 = fy0.min(p[1]);
                fy1 = fy1.max(p[1]);
            }
            let cx0 = clamp_idx(((fx0 - b.min_x) / cell_w).floor() as isize, nx);
            let cx1 = clamp_idx(((fx1 - b.min_x) / cell_w).floor() as isize, nx);
            let cy0 = clamp_idx(((fy0 - b.min_y) / cell_h).floor() as isize, ny);
            let cy1 = clamp_idx(((fy1 - b.min_y) / cell_h).floor() as isize, ny);
            for cy in cy0..=cy1 {
                for cx in cx0..=cx1 {
                    face_cells[cy * nx + cx].push(f as u32);
                }
            }
        }
        let mut node_cells = vec![Vec::new(); nx * ny];
        for (i, p) in mesh.node_xy.iter().enumerate() {
            let cx = clamp_idx(((p[0] - b.min_x) / cell_w).floor() as isize, nx);
            let cy = clamp_idx(((p[1] - b.min_y) / cell_h).floor() as isize, ny);
            node_cells[cy * nx + cx].push(i as u32);
        }
        Self {
            nx,
            ny,
            min_x: b.min_x,
            min_y: b.min_y,
            cell_w,
            cell_h,
            face_cells,
            node_cells,
        }
    }

    fn cell(&self, x: f64, y: f64) -> (usize, usize) {
        (
            clamp_idx(((x - self.min_x) / self.cell_w).floor() as isize, self.nx),
            clamp_idx(((y - self.min_y) / self.cell_h).floor() as isize, self.ny),
        )
    }

    pub fn face_info(&self, mesh: &Mesh, face: usize) -> FaceQuery {
        let corners = mesh.face(face);
        let mut sx = 0.0;
        let mut sy = 0.0;
        let mut zsum = 0.0;
        let mut zcount = 0usize;
        for &n in corners {
            let p = mesh.node_xy[n as usize];
            sx += p[0];
            sy += p[1];
            if let Some(zs) = &mesh.node_z {
                let z = zs[n as usize];
                if z.is_finite() {
                    zsum += z;
                    zcount += 1;
                }
            }
        }
        let inv = 1.0 / corners.len().max(1) as f64;
        FaceQuery {
            face_id: face as u32,
            nodes: corners.to_vec(),
            node_count: corners.len(),
            centroid: [sx * inv, sy * inv],
            z: (zcount > 0).then(|| zsum / zcount as f64),
            area_m2: face_area(mesh, face),
        }
    }

    pub fn node_info(&self, mesh: &Mesh, node: usize) -> NodeQuery {
        let p = mesh.node_xy[node];
        let z = mesh
            .node_z
            .as_ref()
            .map(|zs| zs[node])
            .filter(|z| z.is_finite());
        NodeQuery {
            node_id: node as u32,
            x: p[0],
            y: p[1],
            z,
        }
    }

    /// Finds a face containing `(x, y)` in mesh CRS coordinates (lon/lat for geographic).
    pub fn face_at(&self, mesh: &Mesh, x: f64, y: f64) -> Option<usize> {
        let (cx, cy) = self.cell(x, y);
        let candidates = &self.face_cells[cy * self.nx + cx];
        for &f in candidates {
            let corners = mesh.face(f as usize);
            let mut inside = false;
            let m = corners.len();
            for i in 0..m {
                let a = mesh.node_xy[corners[i] as usize];
                let b = mesh.node_xy[corners[(i + 1) % m] as usize];
                // boundary check
                let cross = (b[0] - a[0]) * (y - a[1]) - (b[1] - a[1]) * (x - a[0]);
                if cross.abs() <= 1e-14 * (1.0 + (b[0] - a[0]).abs() + (b[1] - a[1]).abs())
                    && x >= a[0].min(b[0]) - 1e-12
                    && x <= a[0].max(b[0]) + 1e-12
                    && y >= a[1].min(b[1]) - 1e-12
                    && y <= a[1].max(b[1]) + 1e-12
                {
                    return Some(f as usize);
                }
                if (a[1] > y) != (b[1] > y) {
                    let xint = a[0] + (y - a[1]) * (b[0] - a[0]) / (b[1] - a[1]);
                    if x < xint {
                        inside = !inside;
                    }
                }
            }
            if inside {
                return Some(f as usize);
            }
        }
        None
    }

    /// Nearest node by Euclidean distance in mesh CRS coordinates (ring search).
    pub fn nearest_node(&self, mesh: &Mesh, x: f64, y: f64) -> Option<(usize, f64)> {
        let (cx0, cy0) = self.cell(x, y);
        let min_dim = self.cell_w.min(self.cell_h);
        let mut best: Option<(usize, f64)> = None;
        let max_r = self.nx.max(self.ny);
        for r in 0..=max_r {
            let r_i = r as isize;
            let x_lo = cx0 as isize - r_i;
            let x_hi = cx0 as isize + r_i;
            let y_lo = cy0 as isize - r_i;
            let y_hi = cy0 as isize + r_i;
            let mut visit = |cx: isize, cy: isize| {
                if cx < 0 || cy < 0 || cx >= self.nx as isize || cy >= self.ny as isize {
                    return;
                }
                for &n in &self.node_cells[cy as usize * self.nx + cx as usize] {
                    let p = mesh.node_xy[n as usize];
                    let d2 = (p[0] - x).powi(2) + (p[1] - y).powi(2);
                    if best.is_none_or(|(_, bd)| d2 < bd * bd) {
                        best = Some((n as usize, d2.sqrt()));
                    }
                }
            };
            if r == 0 {
                visit(cx0 as isize, cy0 as isize);
            } else {
                for cx in x_lo..=x_hi {
                    visit(cx, y_lo);
                    visit(cx, y_hi);
                }
                for cy in (y_lo + 1)..y_hi {
                    visit(x_lo, cy);
                    visit(x_hi, cy);
                }
            }
            // Any node in ring r+1 or beyond is at least r*min_dim away.
            if let Some((_, bd)) = best
                && bd <= r as f64 * min_dim
            {
                break;
            }
        }
        best
    }
}

/// Finds the face containing `(x, y)` and returns its info.
pub fn query_face_at(mesh: &Mesh, index: &MeshQueryIndex, x: f64, y: f64) -> Option<FaceQuery> {
    index.face_at(mesh, x, y).map(|f| index.face_info(mesh, f))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::crs::Crs;
    use crate::mesh::{Bbox, MeshMetadata};
    use std::collections::BTreeMap;

    fn square_mesh() -> Mesh {
        // two unit squares sharing an edge; nodes 0..6
        let node_xy = vec![
            [0.0, 0.0],
            [1.0, 0.0],
            [2.0, 0.0],
            [0.0, 1.0],
            [1.0, 1.0],
            [2.0, 1.0],
        ];
        Mesh {
            node_xy,
            node_z: Some(vec![0.0, 1.0, f64::NAN, 2.0, 3.0, 4.0]),
            node_z_missing: 1,
            face_offsets: vec![0, 4, 8],
            face_nodes: vec![0, 1, 4, 3, 1, 2, 5, 4],
            edges: vec![[0, 1], [1, 2], [2, 5], [5, 4], [4, 3], [3, 0], [1, 4]],
            bbox: Bbox {
                min_x: 0.0,
                max_x: 2.0,
                min_y: 0.0,
                max_y: 1.0,
            },
            crs: Crs::Projected {
                epsg: None,
                units: "m".into(),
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
        }
    }

    #[test]
    fn face_at_point_and_boundary() {
        let m = square_mesh();
        let idx = MeshQueryIndex::build(&m);
        assert_eq!(idx.face_at(&m, 0.25, 0.25), Some(0));
        assert_eq!(idx.face_at(&m, 1.75, 0.75), Some(1));
        assert_eq!(idx.face_at(&m, 1.0, 0.5), Some(0)); // shared boundary
        assert_eq!(idx.face_at(&m, 2.5, 0.5), None);
        assert_eq!(idx.face_at(&m, 0.5, -0.1), None);
        let f = query_face_at(&m, &idx, 0.25, 0.25).unwrap();
        assert_eq!(f.face_id, 0);
        assert_eq!(f.nodes, vec![0, 1, 4, 3]);
        assert_eq!(f.area_m2, 1.0);
        // z mean of corners: 0,1,3,2 = 1.5
        assert!((f.z.unwrap() - 1.5).abs() < 1e-12);
    }

    #[test]
    fn nearest_node() {
        let m = square_mesh();
        let idx = MeshQueryIndex::build(&m);
        let (n, d) = idx.nearest_node(&m, 1.1, 0.9).unwrap();
        assert_eq!(n, 4);
        assert!(d < 0.2);
        let (n, _) = idx.nearest_node(&m, -0.2, -0.2).unwrap();
        assert_eq!(n, 0);
        let nq = idx.node_info(&m, 2);
        assert_eq!(nq.z, None); // NaN -> None
        assert_eq!(idx.node_info(&m, 4).z, Some(3.0));
    }
}
