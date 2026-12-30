//! ASCII XYZ point reader (`.xyz`: `x y z` per line, whitespace/comma separated).
//!
//! The GUI/CLI render a `.xyz` scatter/bathymetry file by binning points into a regular
//! sparse grid mesh (mean z per cell, node z = mean of adjacent cells), so it reuses the
//! existing tiled mesh renderer, picking, statistics and colormaps. The grid resolution is
//! chosen automatically to cap the cell count (default 300k) while preserving the aspect
//! ratio of the data extent.

use std::collections::BTreeMap;
use std::fs::File;
use std::path::Path;

use memmap2::Mmap;

use crate::crs::Crs;
use crate::mesh::{Bbox, Mesh, MeshMetadata};
use crate::types::D3dError;

pub const DEFAULT_XYZ_MAX_CELLS: usize = 300_000;

#[derive(Debug, Clone)]
pub struct XyzStats {
    pub points: usize,
    pub skipped_lines: usize,
    pub occupied_cells: usize,
    pub grid_cols: usize,
    pub grid_rows: usize,
    pub cell_size_x: f64,
    pub cell_size_y: f64,
    pub min_x: f64,
    pub max_x: f64,
    pub min_y: f64,
    pub max_y: f64,
    pub min_z: f64,
    pub max_z: f64,
    pub mean_z: f64,
    pub crs: Crs,
}

#[derive(Debug, Clone)]
pub struct XyzMesh {
    pub mesh: Mesh,
    pub stats: XyzStats,
}

pub fn read_xyz_mesh(path: &Path) -> Result<Mesh, D3dError> {
    read_xyz_with_stats(path, DEFAULT_XYZ_MAX_CELLS).map(|x| x.mesh)
}

pub fn read_xyz_with_stats(path: &Path, max_cells: usize) -> Result<XyzMesh, D3dError> {
    if !path.exists() {
        return Err(D3dError::Corrupt(format!(
            "file not found: {}",
            path.display()
        )));
    }
    let file = File::open(path)?;
    let mmap = unsafe { Mmap::map(&file)? };
    parse_xyz_bytes(&mmap, path, max_cells)
}

fn parse_xyz_line(mut line: &[u8]) -> Option<[f64; 3]> {
    if line.starts_with(&[0xEF, 0xBB, 0xBF]) {
        line = &line[3..];
    }
    let s = std::str::from_utf8(line).ok()?.trim();
    if s.is_empty() || s.starts_with('#') || s.starts_with('%') || s.starts_with("//") {
        return None;
    }
    // Allow trailing comments after the third value.
    let s = s.split(['#', '%']).next().unwrap_or(s);
    let mut vals = [0.0f64; 3];
    let mut n = 0usize;
    for tok in s.split(|c: char| c.is_ascii_whitespace() || c == ',' || c == ';') {
        if tok.is_empty() {
            continue;
        }
        let v: f64 = tok.parse().ok()?;
        if !v.is_finite() {
            return None;
        }
        vals[n] = v;
        n += 1;
        if n == 3 {
            break;
        }
    }
    (n == 3).then_some(vals)
}

pub fn parse_xyz_bytes(bytes: &[u8], path: &Path, max_cells: usize) -> Result<XyzMesh, D3dError> {
    let mut points: Vec<[f64; 3]> = Vec::new();
    let mut skipped_lines = 0usize;
    let (mut min_x, mut max_x) = (f64::INFINITY, f64::NEG_INFINITY);
    let (mut min_y, mut max_y) = (f64::INFINITY, f64::NEG_INFINITY);
    let (mut min_z, mut max_z) = (f64::INFINITY, f64::NEG_INFINITY);
    let mut z_sum = 0.0f64;
    for raw in bytes.split(|&b| b == b'\n') {
        let line = raw.strip_suffix(b"\r").unwrap_or(raw);
        if line.iter().all(|b| b.is_ascii_whitespace()) {
            continue;
        }
        match parse_xyz_line(line) {
            Some([x, y, z]) => {
                min_x = min_x.min(x);
                max_x = max_x.max(x);
                min_y = min_y.min(y);
                max_y = max_y.max(y);
                min_z = min_z.min(z);
                max_z = max_z.max(z);
                z_sum += z;
                points.push([x, y, z]);
            }
            None => {
                // Header lines (x y z), comments and malformed lines are skipped.
                let trimmed = line
                    .iter()
                    .position(|b| !b.is_ascii_whitespace())
                    .map(|i| &line[i..])
                    .unwrap_or(line);
                if !(trimmed.starts_with(b"#")
                    || trimmed.starts_with(b"%")
                    || trimmed.starts_with(b"//")
                    || trimmed.is_empty())
                {
                    skipped_lines += 1;
                }
            }
        }
    }
    if points.is_empty() {
        return Err(D3dError::Corrupt(format!(
            "{}: no valid x y z points found (expected 3 numeric columns per line)",
            path.display()
        )));
    }
    let width = max_x - min_x;
    let height = max_y - min_y;
    if !width.is_finite() || !height.is_finite() || width <= 0.0 || height <= 0.0 {
        return Err(D3dError::Corrupt(format!(
            "{}: XYZ points span zero width or height ({width}, {height})",
            path.display()
        )));
    }
    // Cap the grid to ~300k cells, but keep sparse small point sets readable instead of
    // collapsing every point into an isolated microscopic cell.
    let target_cells = max_cells.max(1).min(points.len().saturating_mul(4).max(1));
    let area = width * height;
    let mut step = (area / target_cells as f64).sqrt();
    if !step.is_finite() || step <= 0.0 {
        step = width.max(height).max(1.0);
    }
    let (nx, ny) = loop {
        let nx = ((width / step).ceil() as usize).max(1);
        let ny = ((height / step).ceil() as usize).max(1);
        if nx.saturating_mul(ny) <= target_cells || step > width.max(height) * 2.0 {
            break (nx, ny);
        }
        step *= 1.05;
    };
    let dx = width / nx as f64;
    let dy = height / ny as f64;
    let n_cells = nx * ny;
    let mut cell_sum = vec![0.0f64; n_cells];
    let mut cell_cnt = vec![0u32; n_cells];
    for &[x, y, z] in &points {
        let ix = (((x - min_x) / dx).floor() as isize).clamp(0, (nx - 1) as isize) as usize;
        let iy = (((y - min_y) / dy).floor() as isize).clamp(0, (ny - 1) as isize) as usize;
        let idx = iy * nx + ix;
        cell_sum[idx] += z;
        cell_cnt[idx] += 1;
    }
    drop(points);

    // Build a compact sparse quad mesh: one quad per occupied grid cell; nodes are grid
    // corners used by at least one occupied cell (node z = mean of adjacent cell means).
    let cols = nx + 1;
    let rows = ny + 1;
    let mut corner_id = vec![u32::MAX; cols * rows];
    let mut node_xy: Vec<[f64; 2]> = Vec::new();
    let mut node_sum: Vec<f64> = Vec::new();
    let mut node_cnt: Vec<u32> = Vec::new();
    let mut face_offsets: Vec<u32> = Vec::with_capacity(n_cells + 1);
    face_offsets.push(0);
    let mut face_nodes: Vec<u32> = Vec::new();
    let mut edge_keys: Vec<u64> = Vec::new();
    let mut occupied = 0usize;
    for iy in 0..ny {
        for ix in 0..nx {
            let idx = iy * nx + ix;
            let cnt = cell_cnt[idx];
            if cnt == 0 {
                continue;
            }
            let cell_z = cell_sum[idx] / cnt as f64;
            let corners = [(ix, iy), (ix + 1, iy), (ix + 1, iy + 1), (ix, iy + 1)];
            let mut ids = [0u32; 4];
            for (k, &(cx, cy)) in corners.iter().enumerate() {
                let cidx = cy * cols + cx;
                let id = if corner_id[cidx] == u32::MAX {
                    let id = node_xy.len() as u32;
                    corner_id[cidx] = id;
                    node_xy.push([min_x + cx as f64 * dx, min_y + cy as f64 * dy]);
                    node_sum.push(0.0);
                    node_cnt.push(0);
                    id
                } else {
                    corner_id[cidx]
                };
                ids[k] = id;
                node_sum[id as usize] += cell_z;
                node_cnt[id as usize] += 1;
            }
            face_nodes.extend_from_slice(&ids);
            face_offsets.push(face_nodes.len() as u32);
            for k in 0..4 {
                let a = ids[k];
                let b = ids[(k + 1) % 4];
                let (lo, hi) = if a < b { (a, b) } else { (b, a) };
                edge_keys.push(((lo as u64) << 32) | hi as u64);
            }
            occupied += 1;
        }
    }
    if occupied == 0 || node_xy.is_empty() {
        return Err(D3dError::Corrupt(format!(
            "{}: XYZ binning produced no cells",
            path.display()
        )));
    }
    let node_z: Vec<f64> = node_sum
        .iter()
        .zip(node_cnt.iter())
        .map(|(s, c)| s / (*c).max(1) as f64)
        .collect();
    edge_keys.sort_unstable();
    edge_keys.dedup();
    let edges: Vec<[u32; 2]> = edge_keys
        .into_iter()
        .map(|k| [(k >> 32) as u32, k as u32])
        .collect();
    let (mut nmin_x, mut nmax_x) = (f64::INFINITY, f64::NEG_INFINITY);
    let (mut nmin_y, mut nmax_y) = (f64::INFINITY, f64::NEG_INFINITY);
    for p in &node_xy {
        nmin_x = nmin_x.min(p[0]);
        nmax_x = nmax_x.max(p[0]);
        nmin_y = nmin_y.min(p[1]);
        nmax_y = nmax_y.max(p[1]);
    }
    let geographic = min_x >= -180.0
        && max_x <= 180.0
        && min_y >= -90.0
        && max_y <= 90.0
        && width > 1e-9
        && height > 1e-9;
    let crs = if geographic {
        Crs::Geographic {
            epsg: Some(4326),
            wkt: None,
        }
    } else {
        Crs::Unknown
    };
    let points_count = cell_cnt.iter().map(|&c| c as usize).sum::<usize>();
    let mut global_attributes = BTreeMap::new();
    global_attributes.insert("xyz_points".into(), points_count.to_string());
    global_attributes.insert("xyz_skipped_lines".into(), skipped_lines.to_string());
    global_attributes.insert("xyz_occupied_cells".into(), occupied.to_string());
    global_attributes.insert("xyz_grid_cols".into(), nx.to_string());
    global_attributes.insert("xyz_grid_rows".into(), ny.to_string());
    global_attributes.insert("xyz_cell_size_x".into(), format!("{dx}"));
    global_attributes.insert("xyz_cell_size_y".into(), format!("{dy}"));
    global_attributes.insert(
        "xyz_crs_detected".into(),
        if geographic {
            "EPSG:4326".into()
        } else {
            "unknown".into()
        },
    );
    let title = path
        .file_name()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| "XYZ".into());
    let metadata = MeshMetadata {
        source: Some(path.display().to_string()),
        title: Some(title),
        conventions: Some("XYZ point cloud -> regular sparse grid mesh (mean z per cell)".into()),
        history: Some(format!(
            "{points_count} points, {skipped_lines} skipped lines, {occupied} cells on {}x{} grid (cell {dx:.6} x {dy:.6})",
            nx, ny
        )),
        container: "XYZ".into(),
        mesh_variable: "mesh2d".into(),
        global_attributes,
    };
    let mean_z = z_sum / points_count.max(1) as f64;
    let stats = XyzStats {
        points: points_count,
        skipped_lines,
        occupied_cells: occupied,
        grid_cols: nx,
        grid_rows: ny,
        cell_size_x: dx,
        cell_size_y: dy,
        min_x,
        max_x,
        min_y,
        max_y,
        min_z,
        max_z,
        mean_z,
        crs: crs.clone(),
    };
    let mesh = Mesh {
        node_xy,
        node_z: Some(node_z),
        node_z_missing: 0,
        face_offsets,
        face_nodes,
        edges,
        bbox: Bbox {
            min_x: nmin_x,
            max_x: nmax_x,
            min_y: nmin_y,
            max_y: nmax_y,
        },
        crs,
        metadata,
        time_axis: None,
    };
    Ok(XyzMesh { mesh, stats })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_xyz_grid_with_comments_header_and_commas() {
        let data = b"x,y,z\n# comment\n0,0,10\n1 0 20\n0;1;30\n1,1,40\n\n";
        let out = parse_xyz_bytes(data, Path::new("demo.xyz"), 1).unwrap();
        assert_eq!(out.stats.points, 4);
        assert_eq!(out.stats.skipped_lines, 1); // header line
        assert_eq!(out.stats.occupied_cells, 1);
        assert_eq!(out.mesh.face_count(), 1);
        assert_eq!(out.mesh.node_count(), 4);
        assert_eq!(out.mesh.edge_count(), 4);
        assert_eq!(out.mesh.crs.epsg(), Some(4326));
        assert_eq!(out.mesh.bbox.min_x, 0.0);
        assert_eq!(out.mesh.bbox.max_y, 1.0);
        let z = out.mesh.node_z.as_ref().unwrap();
        assert!(z.iter().all(|v| (*v - 25.0).abs() < 1e-9));
        assert_eq!(out.stats.min_z, 10.0);
        assert_eq!(out.stats.max_z, 40.0);
    }

    #[test]
    fn sparse_grid_keeps_holes_and_skips_bad_lines() {
        let data = b"0 0 1\n1 0 2\n0 1 3\n1 1 4\n10 10 5\nbad line\n";
        let out = parse_xyz_bytes(data, Path::new("t.xyz"), 100).unwrap();
        assert_eq!(out.stats.points, 5);
        assert_eq!(out.stats.skipped_lines, 1);
        assert!(out.stats.occupied_cells < out.stats.grid_cols * out.stats.grid_rows);
        assert_eq!(
            out.mesh.face_count(),
            out.stats.occupied_cells,
            "one quad face per occupied cell"
        );
        assert!(
            out.mesh
                .node_z
                .as_ref()
                .unwrap()
                .iter()
                .all(|z| z.is_finite())
        );
    }

    #[test]
    fn rejects_empty_or_degenerate_xyz() {
        let err = parse_xyz_bytes(b"# only comments\nno numbers\n", Path::new("x.xyz"), 10);
        assert!(err.is_err());
        let err = parse_xyz_bytes(b"1 2 3\n1 2 4\n", Path::new("line.xyz"), 10);
        assert!(err.is_err());
    }
}
