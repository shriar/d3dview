//! Delft3D `.pli` polyline reader (multiple blocks, CRLF/LF tolerant, 2–3 columns).

use std::path::Path;

use memmap2::Mmap;
use serde::{Deserialize, Serialize};

use crate::types::D3dError;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Polyline {
    pub name: String,
    /// Number of coordinate columns in the source (2 = x y, 3 = x y z/val).
    pub columns: usize,
    /// Points as [x, y, z]; z = 0.0 when the source has only 2 columns.
    pub points: Vec<[f64; 3]>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PliFile {
    pub polylines: Vec<Polyline>,
}

fn parse_f64(tok: &str, ctx: &str) -> Result<f64, D3dError> {
    tok.parse::<f64>()
        .map_err(|_| D3dError::Corrupt(format!("invalid number `{tok}` in {ctx}")))
}

/// Parses a Delft3D `.pli` file (mmap + tolerant ASCII parser).
pub fn read_pli(path: &Path) -> Result<PliFile, D3dError> {
    let file = std::fs::File::open(path)?;
    let mmap = unsafe { Mmap::map(&file)? };
    parse_pli_bytes(&mmap, &path.display().to_string())
}

pub fn parse_pli_bytes(bytes: &[u8], origin: &str) -> Result<PliFile, D3dError> {
    let text = std::str::from_utf8(bytes)
        .map_err(|e| D3dError::Corrupt(format!("{origin}: invalid UTF-8: {e}")))?;
    let lines: Vec<&str> = text
        .lines()
        .map(|l| l.trim())
        .filter(|l| !l.is_empty() && !l.starts_with('*') && !l.starts_with('#'))
        .collect();
    let mut polylines = Vec::new();
    let mut i = 0usize;
    while i < lines.len() {
        let name = lines[i].to_string();
        i += 1;
        if i >= lines.len() {
            return Err(D3dError::Corrupt(format!(
                "{origin}: polyline `{name}` is missing its header line"
            )));
        }
        let header: Vec<&str> = lines[i].split_whitespace().collect();
        if header.len() < 2 {
            return Err(D3dError::Corrupt(format!(
                "{origin}: polyline `{name}` has invalid header `{}`",
                lines[i]
            )));
        }
        let n: usize = header[0].parse().map_err(|_| {
            D3dError::Corrupt(format!("{origin}: invalid point count in `{name}` header"))
        })?;
        let ncols: usize = header[1].parse().map_err(|_| {
            D3dError::Corrupt(format!("{origin}: invalid column count in `{name}` header"))
        })?;
        if !(2..=3).contains(&ncols) {
            return Err(D3dError::UnsupportedFormat(format!(
                "{origin}: polyline `{name}` has unsupported {ncols} columns (expected 2 or 3)"
            )));
        }
        i += 1;
        // Reject absurd/huge point counts before allocating; unchecked `i + n` could
        // overflow on file-controlled input (e.g. count = u64::MAX).
        if i.checked_add(n).is_none_or(|end| end > lines.len()) {
            return Err(D3dError::Corrupt(format!(
                "{origin}: polyline `{name}` declares {n} points but file ends early"
            )));
        }
        let mut points = Vec::with_capacity(n);
        for p in 0..n {
            let toks: Vec<&str> = lines[i + p].split_whitespace().collect();
            if toks.len() < ncols {
                return Err(D3dError::Corrupt(format!(
                    "{origin}: polyline `{name}` point {p} has {} columns, expected {ncols}",
                    toks.len()
                )));
            }
            let x = parse_f64(toks[0], &format!("{origin}:{name}:{p}"))?;
            let y = parse_f64(toks[1], &format!("{origin}:{name}:{p}"))?;
            let z = if ncols == 3 {
                parse_f64(toks[2], &format!("{origin}:{name}:{p}"))?
            } else {
                0.0
            };
            points.push([x, y, z]);
        }
        i += n;
        polylines.push(Polyline {
            name,
            columns: ncols,
            points,
        });
    }
    Ok(PliFile { polylines })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_multiblock_crlf_and_comments() {
        let data = b"bnd1\r\n3 2\r\n1.0 2.0\r\n* comment line\r\n3.0 4.0\r\n5.0 6.0\r\n\r\nbnd2  \r\n2 3\r\n7 8 9\r\n10 11 12\r\n";
        let pli = parse_pli_bytes(data, "test").unwrap();
        assert_eq!(pli.polylines.len(), 2);
        assert_eq!(pli.polylines[0].name, "bnd1");
        assert_eq!(pli.polylines[0].columns, 2);
        assert_eq!(
            pli.polylines[0].points,
            vec![[1.0, 2.0, 0.0], [3.0, 4.0, 0.0], [5.0, 6.0, 0.0]]
        );
        assert_eq!(pli.polylines[1].name, "bnd2");
        assert_eq!(pli.polylines[1].columns, 3);
        assert_eq!(pli.polylines[1].points[1], [10.0, 11.0, 12.0]);
    }

    #[test]
    fn rejects_truncated_block() {
        let data = b"bnd1\n3 2\n1 2\n3 4\n";
        assert!(matches!(
            parse_pli_bytes(data, "test"),
            Err(D3dError::Corrupt(_))
        ));
    }

    #[test]
    fn rejects_bad_header() {
        let data = b"bnd1\nnot a header\n";
        assert!(parse_pli_bytes(data, "test").is_err());
    }

    #[test]
    fn rejects_overflowing_point_count() {
        let data = b"bnd1\n18446744073709551615 2\n1 2\n";
        let err = parse_pli_bytes(data, "test").unwrap_err();
        assert!(matches!(err, D3dError::Corrupt(_)), "{err}");
        let data2 = b"bnd1\n999999999999999999 2\n1 2\n";
        assert!(matches!(
            parse_pli_bytes(data2, "test"),
            Err(D3dError::Corrupt(_))
        ));
    }
}
