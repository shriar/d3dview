//! ASCII XYZ point reader (`.xyz`: `x y z` per line, whitespace/comma separated).
//!
//! Points are kept raw (no binning/gridding): the renderer draws them as GPU point sprites
//! with z colored through the scalar colormap, and clicking a point reports its value.

use std::fs::File;
use std::path::Path;

use memmap2::Mmap;

use crate::crs::Crs;
use crate::types::D3dError;

#[derive(Debug, Clone)]
pub struct XyzStats {
    pub points: usize,
    pub skipped_lines: usize,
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
pub struct XyzPointCloud {
    /// Raw `[x, y, z]` rows in file order.
    pub points: Vec<[f64; 3]>,
    pub stats: XyzStats,
}

pub fn read_xyz_points(path: &Path) -> Result<XyzPointCloud, D3dError> {
    if !path.exists() {
        return Err(D3dError::Corrupt(format!(
            "file not found: {}",
            path.display()
        )));
    }
    let file = File::open(path)?;
    let mmap = unsafe { Mmap::map(&file)? };
    parse_xyz_bytes(&mmap, path)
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

pub fn parse_xyz_bytes(bytes: &[u8], path: &Path) -> Result<XyzPointCloud, D3dError> {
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
    let geographic = min_x >= -180.0
        && max_x <= 180.0
        && min_y >= -90.0
        && max_y <= 90.0
        && (max_x - min_x) > 1e-12
        && (max_y - min_y) > 1e-12;
    let crs = if geographic {
        Crs::Geographic {
            epsg: Some(4326),
            wkt: None,
        }
    } else {
        Crs::Unknown
    };
    let points_count = points.len();
    let stats = XyzStats {
        points: points_count,
        skipped_lines,
        min_x,
        max_x,
        min_y,
        max_y,
        min_z,
        max_z,
        mean_z: z_sum / points_count.max(1) as f64,
        crs,
    };
    Ok(XyzPointCloud { points, stats })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_xyz_points_with_comments_header_and_commas() {
        let data = b"x,y,z\n# comment\n0,0,10\n1 0 20\n0;1;30\n1,1,40 extra\n\n";
        let out = parse_xyz_bytes(data, Path::new("demo.xyz")).unwrap();
        assert_eq!(out.stats.points, 4);
        assert_eq!(out.stats.skipped_lines, 1); // header line
        assert_eq!(out.points.len(), 4);
        assert_eq!(out.points[0], [0.0, 0.0, 10.0]);
        assert_eq!(out.points[3], [1.0, 1.0, 40.0]);
        assert_eq!(out.stats.crs.epsg(), Some(4326));
        assert_eq!(out.stats.min_x, 0.0);
        assert_eq!(out.stats.max_y, 1.0);
        assert_eq!(out.stats.min_z, 10.0);
        assert_eq!(out.stats.max_z, 40.0);
        assert!((out.stats.mean_z - 25.0).abs() < 1e-9);
    }

    #[test]
    fn keeps_irregular_points_and_skips_bad_lines() {
        let data = b"0 0 1\n10 10 5\nbad line\n2 3 NaN\n3 4 7\n";
        let out = parse_xyz_bytes(data, Path::new("t.xyz")).unwrap();
        assert_eq!(out.stats.points, 3);
        assert_eq!(out.stats.skipped_lines, 2);
        assert_eq!(
            out.points,
            vec![[0.0, 0.0, 1.0], [10.0, 10.0, 5.0], [3.0, 4.0, 7.0]]
        );
    }

    #[test]
    fn rejects_empty_xyz() {
        let err = parse_xyz_bytes(b"# only comments\nno numbers\n", Path::new("x.xyz"));
        assert!(err.is_err());
    }
}
