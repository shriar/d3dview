//! Projection helpers (Web Mercator display), geodesic metrics (WGS84 via geographiclib-rs),
//! derived scalar arrays with explicit location tags, and quantile statistics.

use geographiclib_rs::{Geodesic, InverseGeodesic, PolygonArea, Winding};
use rayon::prelude::*;
use serde::{Deserialize, Serialize};

use crate::mesh::Mesh;
use crate::progress::CancelToken;
use crate::types::D3dError;

pub const WGS84_A: f64 = 6_378_137.0;
pub const WEB_MERCATOR_MAX_LAT: f64 = 85.051_128_78;

/// Web Mercator (metres, f64) for display coordinates — conformal, preserves shapes.
pub fn web_mercator_xy(lon_deg: f64, lat_deg: f64) -> [f64; 2] {
    let lon = lon_deg.to_radians();
    let lat = lat_deg
        .clamp(-WEB_MERCATOR_MAX_LAT, WEB_MERCATOR_MAX_LAT)
        .to_radians();
    let x = WGS84_A * lon;
    let y = WGS84_A * ((std::f64::consts::FRAC_PI_4 + lat * 0.5).tan()).ln();
    [x, y]
}

/// Display positions for rendering: Web Mercator for geographic CRS, identity otherwise.
pub fn display_xy(mesh: &Mesh) -> Vec<[f64; 2]> {
    if mesh.crs.is_geographic() {
        mesh.node_xy
            .iter()
            .map(|p| web_mercator_xy(p[0], p[1]))
            .collect()
    } else {
        mesh.node_xy.clone()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScalarLocation {
    Node,
    Face,
    Edge,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScalarArray {
    pub name: String,
    pub units: String,
    pub location: ScalarLocation,
    pub values: Vec<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DerivedScalars {
    pub face_area: ScalarArray,
    pub edge_length: ScalarArray,
}

fn cancelled(cancel: Option<&CancelToken>) -> bool {
    cancel.is_some_and(|c| c.is_cancelled())
}

fn face_area_inner(geodesic: &Geodesic, geographic: bool, mesh: &Mesh, corners: &[u32]) -> f64 {
    if geographic {
        let mut pa = PolygonArea::new(geodesic, Winding::CounterClockwise);
        for &node in corners {
            let p = mesh.node_xy[node as usize];
            // geographiclib takes (lat, lon)
            pa.add_point(p[1], p[0]);
        }
        let (_perimeter, area, _num) = pa.compute(false);
        area.abs()
    } else {
        let mut sum = 0.0;
        for i in 0..corners.len() {
            let a = mesh.node_xy[corners[i] as usize];
            let b = mesh.node_xy[corners[(i + 1) % corners.len()] as usize];
            sum += a[0] * b[1] - b[0] * a[1];
        }
        (sum * 0.5).abs()
    }
}

/// Area of one face in m² (geodesic WGS84 when geographic, planar otherwise).
pub fn face_area(mesh: &Mesh, face: usize) -> f64 {
    let geodesic = Geodesic::wgs84();
    face_area_inner(&geodesic, mesh.crs.is_geographic(), mesh, mesh.face(face))
}

fn edge_length_inner(geodesic: &Geodesic, geographic: bool, pa: [f64; 2], pb: [f64; 2]) -> f64 {
    if geographic {
        geodesic.inverse(pa[1], pa[0], pb[1], pb[0])
    } else {
        ((pb[0] - pa[0]).powi(2) + (pb[1] - pa[1]).powi(2)).sqrt()
    }
}

/// Length of the edge between two nodes in metres.
pub fn edge_length_between(mesh: &Mesh, a: u32, b: u32) -> f64 {
    let geodesic = Geodesic::wgs84();
    edge_length_inner(
        &geodesic,
        mesh.crs.is_geographic(),
        mesh.node_xy[a as usize],
        mesh.node_xy[b as usize],
    )
}

/// Geodesic (WGS84) or planar polygon area per face, in square metres.
pub fn face_areas(mesh: &Mesh, cancel: Option<&CancelToken>) -> Result<Vec<f64>, D3dError> {
    let n = mesh.face_count();
    let geographic = mesh.crs.is_geographic();
    let geodesic = Geodesic::wgs84();
    (0..n)
        .into_par_iter()
        .map(|f| {
            if cancelled(cancel) {
                return Err(D3dError::Timeout("face area cancelled".into()));
            }
            Ok(face_area_inner(&geodesic, geographic, mesh, mesh.face(f)))
        })
        .collect()
}

/// Geodesic (WGS84) or planar edge length in metres.
pub fn edge_lengths(mesh: &Mesh, cancel: Option<&CancelToken>) -> Result<Vec<f64>, D3dError> {
    let geographic = mesh.crs.is_geographic();
    let geodesic = Geodesic::wgs84();
    mesh.edges
        .par_iter()
        .map(|&[a, b]| {
            if cancelled(cancel) {
                return Err(D3dError::Timeout("edge length cancelled".into()));
            }
            Ok(edge_length_inner(
                &geodesic,
                geographic,
                mesh.node_xy[a as usize],
                mesh.node_xy[b as usize],
            ))
        })
        .collect()
}

/// Derived scalar arrays with explicit location tags: face area + edge length.
pub fn derive_scalars(
    mesh: &Mesh,
    cancel: Option<&CancelToken>,
) -> Result<DerivedScalars, D3dError> {
    let face_area = face_areas(mesh, cancel)?;
    let edge_length = edge_lengths(mesh, cancel)?;
    Ok(DerivedScalars {
        face_area: ScalarArray {
            name: "area".to_string(),
            units: "m2".to_string(),
            location: ScalarLocation::Face,
            values: face_area,
        },
        edge_length: ScalarArray {
            name: "edge_length".to_string(),
            units: "m".to_string(),
            location: ScalarLocation::Edge,
            values: edge_length,
        },
    })
}

/// Node z as a scalar array (NaN for missing).
pub fn node_z_scalar(mesh: &Mesh) -> Option<ScalarArray> {
    mesh.node_z.as_ref().map(|z| ScalarArray {
        name: "z".to_string(),
        units: "m".to_string(),
        location: ScalarLocation::Node,
        values: z.clone(),
    })
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct QuantileStats {
    pub count: usize,
    pub min: f64,
    pub p5: f64,
    pub median: f64,
    pub p90: f64,
    pub p95: f64,
    pub max: f64,
    pub mean: f64,
}

impl Default for QuantileStats {
    fn default() -> Self {
        Self {
            count: 0,
            min: f64::NAN,
            p5: f64::NAN,
            median: f64::NAN,
            p90: f64::NAN,
            p95: f64::NAN,
            max: f64::NAN,
            mean: f64::NAN,
        }
    }
}

fn sorted_percentile(sorted: &[f64], p: f64) -> f64 {
    if sorted.is_empty() {
        return f64::NAN;
    }
    // Linear interpolation between order statistics (same convention as numpy.percentile default).
    let pos = (sorted.len() - 1) as f64 * p;
    let lo = pos.floor() as usize;
    let hi = pos.ceil() as usize;
    let w = pos - lo as f64;
    sorted[lo] * (1.0 - w) + sorted[hi.min(sorted.len() - 1)] * w
}

/// Quantile statistics over finite values only (nan/inf ignored). Per-tile helper:
/// call with a tile's edge slice to get min/median/p90 (and more) in O(n log n).
pub fn quantile_stats_slice(values: &[f64]) -> QuantileStats {
    let mut finite: Vec<f64> = values.iter().copied().filter(|v| v.is_finite()).collect();
    if finite.is_empty() {
        return QuantileStats::default();
    }
    finite.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let mean = finite.iter().sum::<f64>() / finite.len() as f64;
    QuantileStats {
        count: finite.len(),
        min: finite[0],
        p5: sorted_percentile(&finite, 0.05),
        median: sorted_percentile(&finite, 0.50),
        p90: sorted_percentile(&finite, 0.90),
        p95: sorted_percentile(&finite, 0.95),
        max: *finite.last().unwrap_or(&f64::NAN),
        mean,
    }
}

pub fn quantile_stats(values: impl IntoIterator<Item = f64>) -> QuantileStats {
    let v: Vec<f64> = values.into_iter().collect();
    quantile_stats_slice(&v)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::crs::Crs;
    use crate::mesh::{Bbox, MeshMetadata};
    use std::collections::BTreeMap;

    fn tiny_mesh(geographic: bool) -> Mesh {
        let node_xy = if geographic {
            vec![[0.0, 0.0], [0.001, 0.0], [0.001, 0.001], [0.0, 0.001]]
        } else {
            vec![[0.0, 0.0], [100.0, 0.0], [100.0, 100.0], [0.0, 100.0]]
        };
        let crs = if geographic {
            Crs::Geographic {
                epsg: Some(4326),
                wkt: None,
            }
        } else {
            Crs::Projected {
                epsg: None,
                units: "m".into(),
            }
        };
        Mesh {
            node_xy,
            node_z: Some(vec![1.0, f64::NAN, -2.0, 3.0]),
            node_z_missing: 1,
            face_offsets: vec![0, 4],
            face_nodes: vec![0, 1, 2, 3],
            edges: vec![[0, 1], [1, 2], [2, 3], [3, 0]],
            bbox: Bbox {
                min_x: 0.0,
                max_x: 0.001,
                min_y: 0.0,
                max_y: 0.001,
            },
            crs,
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
    fn web_mercator_origin_and_symmetry() {
        let o = web_mercator_xy(0.0, 0.0);
        assert!(o[0].abs() < 1e-9 && o[1].abs() < 1e-6, "origin={o:?}");
        let p = web_mercator_xy(1.0, 0.0);
        assert!((p[0] - WGS84_A * 1.0_f64.to_radians()).abs() < 1e-6);
        assert!(web_mercator_xy(0.0, 45.0)[1] > 0.0);
        assert!(web_mercator_xy(0.0, -45.0)[1] < 0.0);
    }

    #[test]
    fn planar_metrics() {
        let m = tiny_mesh(false);
        let areas = face_areas(&m, None).unwrap();
        assert!((areas[0] - 10_000.0).abs() < 1e-6);
        let lens = edge_lengths(&m, None).unwrap();
        assert!(lens.iter().all(|l| (l - 100.0).abs() < 1e-6));
    }

    #[test]
    fn geodesic_metrics_are_plausible() {
        let m = tiny_mesh(true);
        let areas = face_areas(&m, None).unwrap();
        // ~111m x ~111m at equator
        assert!(
            areas[0] > 11_000.0 && areas[0] < 12_500.0,
            "area={}",
            areas[0]
        );
        let lens = edge_lengths(&m, None).unwrap();
        assert!(lens[0] > 100.0 && lens[0] < 120.0);
    }

    #[test]
    fn quantile_stats_ignore_nan() {
        let s = quantile_stats_slice(&[f64::NAN, 1.0, 2.0, 3.0, 4.0, 100.0]);
        assert_eq!(s.count, 5);
        assert_eq!(s.min, 1.0);
        assert_eq!(s.median, 3.0);
        assert_eq!(s.max, 100.0);
        assert_eq!(quantile_stats_slice(&[f64::NAN]).count, 0);
    }

    #[test]
    fn cancellation_errors() {
        let m = tiny_mesh(false);
        let token = CancelToken::new();
        token.cancel();
        assert!(matches!(
            face_areas(&m, Some(&token)),
            Err(D3dError::Timeout(_))
        ));
        assert!(matches!(
            edge_lengths(&m, Some(&token)),
            Err(D3dError::Timeout(_))
        ));
    }
}
