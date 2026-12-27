//! Full mesh statistics used by the CLI stats command and the GUI Statistics panel.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::crs::Crs;
use crate::geo::{QuantileStats, derive_scalars, quantile_stats_slice};
use crate::mesh::{Bbox, Mesh};
use crate::progress::CancelToken;
use crate::types::D3dError;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MeshStats {
    pub node_count: usize,
    pub face_count: usize,
    pub edge_count: usize,
    /// Face corner-count histogram (3 = triangles, 4 = quads, …).
    pub face_size_histogram: BTreeMap<usize, usize>,
    pub z: Option<QuantileStats>,
    pub z_missing: usize,
    pub edge_length: QuantileStats,
    pub face_area: QuantileStats,
    pub total_face_area_m2: f64,
    pub crs: Crs,
    pub bbox: Bbox,
}

/// Computes all derived geometry statistics in parallel (`rayon` via `derive_scalars`).
pub fn compute_mesh_stats(
    mesh: &Mesh,
    cancel: Option<&CancelToken>,
) -> Result<MeshStats, D3dError> {
    let mut hist: BTreeMap<usize, usize> = BTreeMap::new();
    for f in 0..mesh.face_count() {
        *hist.entry(mesh.face(f).len()).or_default() += 1;
    }
    let z = mesh.node_z.as_ref().map(|zs| {
        let finite: Vec<f64> = zs.iter().copied().filter(|v| v.is_finite()).collect();
        quantile_stats_slice(&finite)
    });
    let derived = derive_scalars(mesh, cancel)?;
    let edge_length = quantile_stats_slice(&derived.edge_length.values);
    let face_area = quantile_stats_slice(&derived.face_area.values);
    let total_face_area_m2 = derived
        .face_area
        .values
        .iter()
        .copied()
        .filter(|v| v.is_finite())
        .sum();
    Ok(MeshStats {
        node_count: mesh.node_count(),
        face_count: mesh.face_count(),
        edge_count: mesh.edge_count(),
        face_size_histogram: hist,
        z,
        z_missing: mesh.node_z_missing,
        edge_length,
        face_area,
        total_face_area_m2,
        crs: mesh.crs.clone(),
        bbox: mesh.bbox,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::crs::Crs;
    use crate::mesh::MeshMetadata;
    use std::collections::BTreeMap;

    fn square_mesh() -> Mesh {
        Mesh {
            node_xy: vec![[0.0, 0.0], [100.0, 0.0], [100.0, 100.0], [0.0, 100.0]],
            node_z: Some(vec![1.0, f64::NAN, -2.0, 3.0]),
            node_z_missing: 1,
            face_offsets: vec![0, 4],
            face_nodes: vec![0, 1, 2, 3],
            edges: vec![[0, 1], [1, 2], [2, 3], [3, 0]],
            bbox: Bbox {
                min_x: 0.0,
                max_x: 100.0,
                min_y: 0.0,
                max_y: 100.0,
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
    fn computes_counts_histogram_and_scalars() {
        let m = square_mesh();
        let s = compute_mesh_stats(&m, None).unwrap();
        assert_eq!(s.node_count, 4);
        assert_eq!(s.face_count, 1);
        assert_eq!(s.edge_count, 4);
        assert_eq!(s.face_size_histogram.get(&4), Some(&1));
        let z = s.z.unwrap();
        assert_eq!(z.count, 3);
        assert!((z.median - 1.0).abs() < 1e-12);
        assert_eq!(s.z_missing, 1);
        assert!((s.total_face_area_m2 - 10_000.0).abs() < 1e-6);
        assert!((s.edge_length.median - 100.0).abs() < 1e-6);
        assert!(matches!(s.crs, Crs::Projected { .. }));
    }

    #[test]
    fn cancellation_propagates() {
        let m = square_mesh();
        let t = CancelToken::new();
        t.cancel();
        assert!(matches!(
            compute_mesh_stats(&m, Some(&t)),
            Err(D3dError::Timeout(_))
        ));
    }
}
