//! `.ldb` land-boundary and GeoJSON overlay parsers (Phase 2, task124).
//!
//! Both formats are normalized into a small, GUI/CLI-friendly [`OverlayFile`]:
//! - `.ldb`: Delft3D land-boundary blocks (`name`, `<count> <ncols>`, coordinate lines)
//!   with CRLF/LF line endings, whitespace or comma separators, and `*`/`#` comment
//!   lines ignored anywhere. Blocks are emitted as [`OverlayKind::Polyline`].
//! - GeoJSON: FeatureCollection / Feature / GeometryCollection / bare geometry with
//!   Point, MultiPoint, LineString, MultiLineString, Polygon, MultiPolygon. Polygon
//!   outer rings are closed (first point repeated); holes become extra `name[hole]`
//!   Polygon features; Multi* parts become separate features.
//!
//! Coordinates are kept in source coordinates (lon/lat for `.ldb` and standard
//! GeoJSON); `crs_geographic` defaults to `true`. `bbox_src` is
//! `[min_x, min_y, max_x, max_y]` over all parsed points.

use std::collections::BTreeMap;
use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::types::D3dError;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OverlayKind {
    Polyline,
    Polygon,
    Point,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct OverlayPoint {
    pub x: f64,
    pub y: f64,
    pub z: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OverlayFeature {
    pub name: String,
    pub kind: OverlayKind,
    /// Polyline vertices or polygon ring vertices (outer rings are closed: last == first).
    /// Point features carry one point (or all points for a grouped MultiPoint).
    pub points: Vec<OverlayPoint>,
    /// Stringified scalar feature properties (objects/arrays/null skipped; strings capped).
    pub properties: BTreeMap<String, String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OverlayFile {
    /// `"ldb"` or `"geojson"`.
    pub source_format: String,
    pub features: Vec<OverlayFeature>,
    /// Source coordinates are geographic lon/lat (default for `.ldb` and GeoJSON).
    pub crs_geographic: bool,
    /// `[min_x, min_y, max_x, max_y]` over all points, or `None` when empty.
    pub bbox_src: Option<[f64; 4]>,
}

// ---------------------------------------------------------------------------
// .ldb parser
// ---------------------------------------------------------------------------

fn split_tokens(line: &str) -> Vec<&str> {
    line.split(|c: char| c == ',' || c.is_whitespace())
        .filter(|s| !s.is_empty())
        .collect()
}

fn parse_ldb_f64(tok: &str, origin: &str, block: &str, point: usize) -> Result<f64, D3dError> {
    tok.parse::<f64>().map_err(|_| {
        D3dError::Corrupt(format!(
            "{origin}: block `{block}` point {point} has invalid number `{tok}`"
        ))
    })
}

/// Parses a Delft3D `.ldb` land-boundary file from bytes (UTF-8 required).
pub fn parse_ldb_bytes(bytes: &[u8], origin: &str) -> Result<OverlayFile, D3dError> {
    let text = std::str::from_utf8(bytes)
        .map_err(|e| D3dError::Corrupt(format!("{origin}: invalid UTF-8: {e}")))?;
    let lines: Vec<&str> = text
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('*') && !l.starts_with('#'))
        .collect();

    let mut features: Vec<OverlayFeature> = Vec::new();
    let mut i = 0usize;
    while i < lines.len() {
        let name = lines[i].to_string();
        i += 1;
        if i >= lines.len() {
            return Err(D3dError::Corrupt(format!(
                "{origin}: block `{name}` is missing its header line"
            )));
        }
        let header = split_tokens(lines[i]);
        if header.len() != 2 {
            return Err(D3dError::Corrupt(format!(
                "{origin}: block `{name}` has invalid header `{}`",
                lines[i]
            )));
        }
        let count: usize = header[0].parse().map_err(|_| {
            D3dError::Corrupt(format!(
                "{origin}: block `{name}` has invalid point count `{}`",
                header[0]
            ))
        })?;
        let ncols: usize = header[1].parse().map_err(|_| {
            D3dError::Corrupt(format!(
                "{origin}: block `{name}` has invalid column count `{}`",
                header[1]
            ))
        })?;
        if !(2..=4).contains(&ncols) {
            return Err(D3dError::UnsupportedFormat(format!(
                "{origin}: block `{name}` has unsupported {ncols} columns (expected 2..=4)"
            )));
        }
        i += 1;

        let end = i.checked_add(count).ok_or_else(|| {
            D3dError::Corrupt(format!(
                "{origin}: block `{name}` point count {count} overflows"
            ))
        })?;
        if end > lines.len() {
            return Err(D3dError::Corrupt(format!(
                "{origin}: block `{name}` declares {count} points but file ends early"
            )));
        }
        let mut points = Vec::with_capacity(count);
        for (p, line) in lines[i..end].iter().enumerate() {
            let toks = split_tokens(line);
            if toks.len() < 2 {
                return Err(D3dError::Corrupt(format!(
                    "{origin}: block `{name}` point {p} has {} columns, expected at least 2",
                    toks.len()
                )));
            }
            let x = parse_ldb_f64(toks[0], origin, &name, p)?;
            let y = parse_ldb_f64(toks[1], origin, &name, p)?;
            let z = if toks.len() >= 3 {
                Some(parse_ldb_f64(toks[2], origin, &name, p)?)
            } else {
                None
            };
            if !x.is_finite() || !y.is_finite() || z.is_some_and(|v| !v.is_finite()) {
                return Err(D3dError::Corrupt(format!(
                    "{origin}: block `{name}` point {p} has a non-finite coordinate"
                )));
            }
            points.push(OverlayPoint { x, y, z });
        }
        i = end;
        features.push(OverlayFeature {
            name,
            kind: OverlayKind::Polyline,
            points,
            properties: BTreeMap::new(),
        });
    }

    let bbox_src = bbox_from_features(&features);
    Ok(OverlayFile {
        source_format: "ldb".to_string(),
        features,
        crs_geographic: true,
        bbox_src,
    })
}

/// Reads a `.ldb` land-boundary file from disk.
pub fn read_ldb(path: &Path) -> Result<OverlayFile, D3dError> {
    if !path.exists() {
        return Err(D3dError::Corrupt(format!(
            "file not found: {}",
            path.display()
        )));
    }
    let bytes = std::fs::read(path)?;
    parse_ldb_bytes(&bytes, &path.display().to_string())
}

// ---------------------------------------------------------------------------
// GeoJSON parser
// ---------------------------------------------------------------------------

const MAX_PROP_CHARS: usize = 200;

fn truncate_prop(s: String) -> String {
    if s.chars().count() <= MAX_PROP_CHARS {
        return s;
    }
    let mut out: String = s.chars().take(MAX_PROP_CHARS.saturating_sub(1)).collect();
    out.push('…');
    out
}

fn scalar_to_string(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(if *b { "true" } else { "false" }.to_string()),
        _ => None,
    }
}

fn stringify_properties(value: Option<&Value>) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    let Some(obj) = value.and_then(Value::as_object) else {
        return out;
    };
    for (k, v) in obj {
        let Some(s) = scalar_to_string(v) else {
            continue; // nested objects/arrays and null are skipped to keep tooltips short
        };
        out.insert(k.clone(), truncate_prop(s));
    }
    out
}

struct GeoJsonParser<'a> {
    origin: &'a str,
    fallback_index: usize,
}

impl<'a> GeoJsonParser<'a> {
    fn err(&self, msg: impl AsRef<str>) -> D3dError {
        D3dError::Corrupt(format!("{}: {}", self.origin, msg.as_ref()))
    }

    fn next_fallback_name(&mut self) -> String {
        let i = self.fallback_index;
        self.fallback_index += 1;
        format!("feature {i}")
    }

    fn parse_feature(
        &mut self,
        value: &Value,
        features: &mut Vec<OverlayFeature>,
    ) -> Result<(), D3dError> {
        let obj = value
            .as_object()
            .ok_or_else(|| self.err("Feature must be a JSON object"))?;
        if obj.get("type").and_then(Value::as_str) != Some("Feature") {
            return Err(self.err("FeatureCollection entry must have type `Feature`"));
        }
        let properties = stringify_properties(obj.get("properties"));
        let name = if let Some(n) = properties.get("name").filter(|s| !s.is_empty()) {
            n.clone()
        } else if let Some(id) = obj.get("id").and_then(scalar_to_string) {
            id
        } else {
            self.next_fallback_name()
        };
        let geometry = match obj.get("geometry") {
            Some(g) if !g.is_null() => g,
            _ => return Ok(()), // null/missing geometry: valid GeoJSON feature, nothing to draw
        };
        self.parse_geometry(geometry, &name, properties, features)
    }

    fn parse_geometry(
        &mut self,
        value: &Value,
        name: &str,
        properties: BTreeMap<String, String>,
        features: &mut Vec<OverlayFeature>,
    ) -> Result<(), D3dError> {
        let obj = value
            .as_object()
            .ok_or_else(|| self.err(format!("geometry `{name}` must be a JSON object")))?;
        let gtype = obj
            .get("type")
            .and_then(Value::as_str)
            .ok_or_else(|| self.err(format!("geometry `{name}` is missing `type`")))?;
        match gtype {
            "Point" => {
                let coords = obj
                    .get("coordinates")
                    .ok_or_else(|| self.err(format!("Point `{name}` is missing `coordinates`")))?;
                let p = self.parse_position(coords, name)?;
                features.push(OverlayFeature {
                    name: name.to_string(),
                    kind: OverlayKind::Point,
                    points: vec![p],
                    properties,
                });
            }
            "MultiPoint" => {
                let coords = obj
                    .get("coordinates")
                    .and_then(Value::as_array)
                    .ok_or_else(|| {
                        self.err(format!("MultiPoint `{name}` coordinates must be an array"))
                    })?;
                let mut points = Vec::with_capacity(coords.len());
                for c in coords {
                    points.push(self.parse_position(c, name)?);
                }
                if !points.is_empty() {
                    features.push(OverlayFeature {
                        name: name.to_string(),
                        kind: OverlayKind::Point,
                        points,
                        properties,
                    });
                }
            }
            "LineString" => {
                let coords = obj.get("coordinates").ok_or_else(|| {
                    self.err(format!("LineString `{name}` is missing `coordinates`"))
                })?;
                let points = self.parse_line(coords, name)?;
                features.push(OverlayFeature {
                    name: name.to_string(),
                    kind: OverlayKind::Polyline,
                    points,
                    properties,
                });
            }
            "MultiLineString" => {
                let lines = obj
                    .get("coordinates")
                    .and_then(Value::as_array)
                    .ok_or_else(|| {
                        self.err(format!(
                            "MultiLineString `{name}` coordinates must be an array"
                        ))
                    })?;
                for (j, line) in lines.iter().enumerate() {
                    let points = self.parse_line(line, name)?;
                    let line_name = if j == 0 {
                        name.to_string()
                    } else {
                        format!("{name}[line {}]", j + 1)
                    };
                    features.push(OverlayFeature {
                        name: line_name,
                        kind: OverlayKind::Polyline,
                        points,
                        properties: properties.clone(),
                    });
                }
            }
            "Polygon" => {
                let rings = obj
                    .get("coordinates")
                    .and_then(Value::as_array)
                    .ok_or_else(|| {
                        self.err(format!("Polygon `{name}` coordinates must be an array"))
                    })?;
                self.push_polygon(name, rings, properties, features)?;
            }
            "MultiPolygon" => {
                let polygons = obj
                    .get("coordinates")
                    .and_then(Value::as_array)
                    .ok_or_else(|| {
                        self.err(format!(
                            "MultiPolygon `{name}` coordinates must be an array"
                        ))
                    })?;
                for (j, poly) in polygons.iter().enumerate() {
                    let rings = poly.as_array().ok_or_else(|| {
                        self.err(format!(
                            "MultiPolygon `{name}` polygon {j} must be an array of rings"
                        ))
                    })?;
                    let poly_name = if j == 0 {
                        name.to_string()
                    } else {
                        format!("{name}[polygon {}]", j + 1)
                    };
                    self.push_polygon(&poly_name, rings, properties.clone(), features)?;
                }
            }
            "GeometryCollection" => {
                let geoms = obj
                    .get("geometries")
                    .and_then(Value::as_array)
                    .ok_or_else(|| {
                        self.err(format!(
                            "GeometryCollection `{name}` must have a `geometries` array"
                        ))
                    })?;
                let total = geoms.len();
                for (i, g) in geoms.iter().enumerate() {
                    if g.is_null() {
                        continue;
                    }
                    let child_name = if total == 1 {
                        name.to_string()
                    } else {
                        format!("{name}[{}]", i + 1)
                    };
                    self.parse_geometry(g, &child_name, properties.clone(), features)?;
                }
            }
            other => {
                return Err(self.err(format!("unsupported GeoJSON geometry type `{other}`")));
            }
        }
        Ok(())
    }

    fn parse_position(&self, value: &Value, name: &str) -> Result<OverlayPoint, D3dError> {
        let arr = value
            .as_array()
            .ok_or_else(|| self.err(format!("geometry `{name}` position must be an array")))?;
        if arr.len() < 2 {
            return Err(self.err(format!(
                "geometry `{name}` position needs at least 2 coordinates"
            )));
        }
        let x = arr[0]
            .as_f64()
            .ok_or_else(|| self.err(format!("geometry `{name}` x coordinate is not a number")))?;
        let y = arr[1]
            .as_f64()
            .ok_or_else(|| self.err(format!("geometry `{name}` y coordinate is not a number")))?;
        let z = if arr.len() >= 3 {
            Some(arr[2].as_f64().ok_or_else(|| {
                self.err(format!("geometry `{name}` z coordinate is not a number"))
            })?)
        } else {
            None
        };
        if !x.is_finite() || !y.is_finite() || z.is_some_and(|v| !v.is_finite()) {
            return Err(self.err(format!("geometry `{name}` has a non-finite coordinate")));
        }
        Ok(OverlayPoint { x, y, z })
    }

    fn parse_line(&self, value: &Value, name: &str) -> Result<Vec<OverlayPoint>, D3dError> {
        let arr = value
            .as_array()
            .ok_or_else(|| self.err(format!("LineString `{name}` coordinates must be an array")))?;
        if arr.len() < 2 {
            return Err(self.err(format!("LineString `{name}` needs at least 2 positions")));
        }
        let mut points = Vec::with_capacity(arr.len());
        for c in arr {
            points.push(self.parse_position(c, name)?);
        }
        Ok(points)
    }

    fn parse_ring(&self, value: &Value, name: &str) -> Result<Vec<OverlayPoint>, D3dError> {
        let arr = value
            .as_array()
            .ok_or_else(|| self.err(format!("Polygon `{name}` ring must be an array")))?;
        if arr.len() < 3 {
            return Err(self.err(format!("Polygon `{name}` ring needs at least 3 positions")));
        }
        let mut points = Vec::with_capacity(arr.len() + 1);
        for c in arr {
            points.push(self.parse_position(c, name)?);
        }
        let first = points[0];
        if let Some(last) = points.last()
            && *last != first
        {
            points.push(first);
        }
        Ok(points)
    }

    fn push_polygon(
        &self,
        name: &str,
        rings: &[Value],
        properties: BTreeMap<String, String>,
        features: &mut Vec<OverlayFeature>,
    ) -> Result<(), D3dError> {
        if rings.is_empty() {
            return Err(self.err(format!("Polygon `{name}` has no rings")));
        }
        let outer = self.parse_ring(&rings[0], name)?;
        features.push(OverlayFeature {
            name: name.to_string(),
            kind: OverlayKind::Polygon,
            points: outer,
            properties: properties.clone(),
        });
        for hole in rings.iter().skip(1) {
            let points = self.parse_ring(hole, name)?;
            features.push(OverlayFeature {
                name: format!("{name}[hole]"),
                kind: OverlayKind::Polygon,
                points,
                properties: properties.clone(),
            });
        }
        Ok(())
    }
}

fn bbox_from_features(features: &[OverlayFeature]) -> Option<[f64; 4]> {
    let mut min_x = f64::INFINITY;
    let mut min_y = f64::INFINITY;
    let mut max_x = f64::NEG_INFINITY;
    let mut max_y = f64::NEG_INFINITY;
    let mut found = false;
    for f in features {
        for p in &f.points {
            if !p.x.is_finite() || !p.y.is_finite() {
                continue;
            }
            found = true;
            min_x = min_x.min(p.x);
            min_y = min_y.min(p.y);
            max_x = max_x.max(p.x);
            max_y = max_y.max(p.y);
        }
    }
    found.then_some([min_x, min_y, max_x, max_y])
}

/// Parses a GeoJSON document (FeatureCollection, Feature, GeometryCollection or bare geometry).
pub fn parse_geojson_str(text: &str, origin: &str) -> Result<OverlayFile, D3dError> {
    let value: Value = serde_json::from_str(text)
        .map_err(|e| D3dError::Corrupt(format!("{origin}: invalid GeoJSON: {e}")))?;
    let root = value
        .as_object()
        .ok_or_else(|| D3dError::Corrupt(format!("{origin}: GeoJSON root must be an object")))?;
    let mut parser = GeoJsonParser {
        origin,
        fallback_index: 0,
    };
    let mut features: Vec<OverlayFeature> = Vec::new();
    match root.get("type").and_then(Value::as_str) {
        Some("FeatureCollection") => {
            let arr = root
                .get("features")
                .and_then(Value::as_array)
                .ok_or_else(|| parser.err("FeatureCollection is missing its `features` array"))?;
            for f in arr {
                parser.parse_feature(f, &mut features)?;
            }
        }
        Some("Feature") => parser.parse_feature(&value, &mut features)?,
        Some(
            gtype @ ("Point" | "MultiPoint" | "LineString" | "MultiLineString" | "Polygon"
            | "MultiPolygon" | "GeometryCollection"),
        ) => {
            let _ = gtype;
            let name = root
                .get("name")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .unwrap_or_else(|| parser.next_fallback_name());
            parser.parse_geometry(&value, &name, BTreeMap::new(), &mut features)?;
        }
        Some(other) => {
            return Err(parser.err(format!("unsupported GeoJSON root type `{other}`")));
        }
        None => return Err(parser.err("GeoJSON object is missing `type`")),
    }
    let bbox_src = bbox_from_features(&features);
    Ok(OverlayFile {
        source_format: "geojson".to_string(),
        features,
        crs_geographic: true,
        bbox_src,
    })
}

/// Reads a GeoJSON file from disk (UTF-8).
pub fn read_geojson(path: &Path) -> Result<OverlayFile, D3dError> {
    if !path.exists() {
        return Err(D3dError::Corrupt(format!(
            "file not found: {}",
            path.display()
        )));
    }
    let bytes = std::fs::read(path)?;
    let text = std::str::from_utf8(&bytes)
        .map_err(|e| D3dError::Corrupt(format!("{}: invalid UTF-8: {e}", path.display())))?;
    parse_geojson_str(text, &path.display().to_string())
}

/// Reads an overlay file, dispatching by extension (`.ldb`, `.geojson`, `.json`).
pub fn read_overlay(path: &Path) -> Result<OverlayFile, D3dError> {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase());
    match ext.as_deref() {
        Some("ldb") => read_ldb(path),
        Some("geojson") | Some("json") => read_geojson(path),
        _ => Err(D3dError::UnsupportedFormat(format!(
            "unsupported overlay extension for {} (expected .ldb, .geojson or .json)",
            path.display()
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;
    use std::time::Instant;

    fn thesis_path(rel: &str) -> Option<PathBuf> {
        let root = std::env::var_os("D3D_THESIS_DATA")
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                PathBuf::from("/mnt/Job/Extra/002 - Research - focus/003 - MSc_Thesis")
            });
        let p = root.join(rel);
        p.exists().then_some(p)
    }

    fn total_points(file: &OverlayFile) -> usize {
        file.features.iter().map(|f| f.points.len()).sum()
    }

    #[test]
    fn ldb_crlf_comma_comments_and_column_variants() {
        let data = b"* header comment\r\n# second comment\r\n\r\nline one\r\n 3,3\r\n1.0,2.0,9.5\r\n* interleaved\r\n3.0 4.0 8.5\r\n5,6,7\r\n\r\nblock2\r\n2 4\r\n7 8 9 100\r\n10 11 12 200\r\n";
        let f = parse_ldb_bytes(data, "test").unwrap();
        assert_eq!(f.source_format, "ldb");
        assert!(f.crs_geographic);
        assert_eq!(f.features.len(), 2);
        assert_eq!(f.features[0].name, "line one");
        assert_eq!(f.features[0].kind, OverlayKind::Polyline);
        assert_eq!(f.features[0].points.len(), 3);
        assert_eq!(
            f.features[0].points[0],
            OverlayPoint {
                x: 1.0,
                y: 2.0,
                z: Some(9.5)
            }
        );
        assert_eq!(
            f.features[0].points[2],
            OverlayPoint {
                x: 5.0,
                y: 6.0,
                z: Some(7.0)
            }
        );
        assert_eq!(f.features[1].name, "block2");
        assert_eq!(f.features[1].points.len(), 2);
        // 4th column is accepted but ignored; first three are x/y/z
        assert_eq!(
            f.features[1].points[1],
            OverlayPoint {
                x: 10.0,
                y: 11.0,
                z: Some(12.0)
            }
        );
        assert_eq!(f.bbox_src, Some([1.0, 2.0, 10.0, 11.0]));
    }

    #[test]
    fn ldb_two_columns_has_no_z_and_comments_only_is_empty() {
        let f = parse_ldb_bytes(b"b\n2 2\n1 2\n3 4\n", "t").unwrap();
        assert_eq!(f.features[0].points[0].z, None);
        assert_eq!(f.features[0].points[1].y, 4.0);
        let empty = parse_ldb_bytes(b"* only comments\n\n# here\n", "t").unwrap();
        assert!(empty.features.is_empty());
        assert_eq!(empty.bbox_src, None);
    }

    #[test]
    fn ldb_rejects_malformed_without_panics_or_oom() {
        // Huge count must be rejected by checked_add/bounds before allocation.
        let huge = b"bad\n18446744073709551615 2\n1 2\n";
        let t = Instant::now();
        let err = parse_ldb_bytes(huge, "huge").unwrap_err();
        assert!(matches!(err, D3dError::Corrupt(_)), "{err}");
        assert!(t.elapsed().as_secs() < 1);

        // Count larger than remaining lines.
        assert!(matches!(
            parse_ldb_bytes(b"b\n999999999 2\n1 2\n", "t"),
            Err(D3dError::Corrupt(_))
        ));
        // Truncated block.
        assert!(matches!(
            parse_ldb_bytes(b"b\n3 2\n1 2\n3 4\n", "t"),
            Err(D3dError::Corrupt(_))
        ));
        // Invalid UTF-8.
        assert!(matches!(
            parse_ldb_bytes(b"b\n2 2\n1 2\n3 \xff\n", "t"),
            Err(D3dError::Corrupt(_))
        ));
        // Unsupported column count.
        assert!(matches!(
            parse_ldb_bytes(b"b\n1 5\n1 2 3 4 5\n", "t"),
            Err(D3dError::UnsupportedFormat(_))
        ));
        // Bad header / missing header / bad numbers.
        assert!(parse_ldb_bytes(b"b\n", "t").is_err());
        assert!(parse_ldb_bytes(b"b\nnot a header\n", "t").is_err());
        assert!(parse_ldb_bytes(b"b\n1 2\nx y\n", "t").is_err());
        assert!(parse_ldb_bytes(b"b\n1 2\n1\n", "t").is_err());
        assert!(parse_ldb_bytes(b"b\n1 2\nNaN 1\n", "t").is_err());
    }

    #[test]
    fn geojson_all_geometry_types_properties_and_ring_closing() {
        let text = r#"{
          "type": "FeatureCollection",
          "features": [
            {"type":"Feature","properties":{"name":"poly","n":1,"ok":true,"nested":{"x":1},"arr":[1,2],"null":null},
             "geometry":{"type":"Polygon","coordinates":[
               [[0,0],[10,0],[10,10],[0,10]],
               [[2,2],[4,2],[4,4]]
             ]}},
            {"type":"Feature","properties":{"name":"line"},
             "geometry":{"type":"LineString","coordinates":[[0,0,5],[1,1,6]]}},
            {"type":"Feature","properties":{"name":"mls"},
             "geometry":{"type":"MultiLineString","coordinates":[[[0,0],[1,1]],[[2,2],[3,3]]]}},
            {"type":"Feature","properties":{"name":"pt","river":"Padma"},
             "geometry":{"type":"Point","coordinates":[1,2]}},
            {"type":"Feature","properties":{"name":"mpt"},
             "geometry":{"type":"MultiPoint","coordinates":[[1,2],[3,4,7]]}},
            {"type":"Feature","properties":{"name":"mpoly"},
             "geometry":{"type":"MultiPolygon","coordinates":[
               [[[0,0],[2,0],[2,2],[0,2]]],
               [[[5,5],[6,5],[6,6],[5,6]]]
             ]}},
            {"type":"Feature","properties":{"name":"gc"},
             "geometry":{"type":"GeometryCollection","geometries":[
               {"type":"Point","coordinates":[9,9]},
               {"type":"LineString","coordinates":[[8,8],[9,9]]}
             ]}}
          ]
        }"#;
        let f = parse_geojson_str(text, "test").unwrap();
        assert_eq!(f.source_format, "geojson");
        assert!(f.crs_geographic);
        let names: Vec<&str> = f.features.iter().map(|x| x.name.as_str()).collect();
        assert!(names.contains(&"poly"));
        assert!(names.contains(&"poly[hole]"));
        assert!(names.contains(&"line"));
        assert!(names.contains(&"pt"));
        assert!(names.contains(&"mpt"));
        let poly = f.features.iter().find(|x| x.name == "poly").unwrap();
        assert_eq!(poly.kind, OverlayKind::Polygon);
        assert_eq!(poly.points.len(), 5);
        assert_eq!(poly.points[0], *poly.points.last().unwrap());
        assert_eq!(poly.properties.get("n").map(String::as_str), Some("1"));
        assert_eq!(poly.properties.get("ok").map(String::as_str), Some("true"));
        assert!(!poly.properties.contains_key("nested"));
        assert!(!poly.properties.contains_key("arr"));
        assert!(!poly.properties.contains_key("null"));
        let hole = f.features.iter().find(|x| x.name == "poly[hole]").unwrap();
        assert_eq!(hole.kind, OverlayKind::Polygon);
        assert_eq!(hole.points.len(), 4);
        assert_eq!(hole.points[0], *hole.points.last().unwrap());
        let line = f.features.iter().find(|x| x.name == "line").unwrap();
        assert_eq!(line.kind, OverlayKind::Polyline);
        assert_eq!(line.points[1].z, Some(6.0));
        assert_eq!(
            f.features
                .iter()
                .filter(|x| x.name.starts_with("mls"))
                .count(),
            2
        );
        let pt = f.features.iter().find(|x| x.name == "pt").unwrap();
        assert_eq!(pt.kind, OverlayKind::Point);
        assert_eq!(pt.points.len(), 1);
        assert_eq!(
            pt.properties.get("river").map(String::as_str),
            Some("Padma")
        );
        let mpt = f.features.iter().find(|x| x.name == "mpt").unwrap();
        assert_eq!(mpt.kind, OverlayKind::Point);
        assert_eq!(mpt.points.len(), 2);
        assert_eq!(mpt.points[1].z, Some(7.0));
        assert_eq!(
            f.features
                .iter()
                .filter(|x| x.name.starts_with("mpoly"))
                .count(),
            2
        );
        assert_eq!(
            f.features
                .iter()
                .filter(|x| x.name.starts_with("gc"))
                .count(),
            2
        );
        let bb = f.bbox_src.unwrap();
        assert_eq!(bb[0], 0.0);
        assert_eq!(bb[1], 0.0);
        assert_eq!(bb[2], 10.0);
        assert_eq!(bb[3], 10.0);
    }

    #[test]
    fn geojson_bare_geometry_feature_and_malformed() {
        let pt = parse_geojson_str(r#"{"type":"Point","coordinates":[5,6,7]}"#, "t").unwrap();
        assert_eq!(pt.features.len(), 1);
        assert_eq!(pt.features[0].kind, OverlayKind::Point);
        assert_eq!(pt.features[0].points[0].z, Some(7.0));

        let feature = parse_geojson_str(
            r#"{"type":"Feature","properties":{"name":"p"},"geometry":{"type":"LineString","coordinates":[[0,0],[1,1]]}}"#,
            "t",
        )
        .unwrap();
        assert_eq!(feature.features.len(), 1);
        assert_eq!(feature.features[0].name, "p");
        assert_eq!(feature.features[0].kind, OverlayKind::Polyline);

        for bad in [
            "not json",
            "[]",
            "42",
            r#"{"type":"Nope"}"#,
            r#"{"type":"Point","coordinates":[1]}"#,
            r#"{"type":"Point","coordinates":"oops"}"#,
            r#"{"type":"FeatureCollection","features":[{"type":"Point","coordinates":[1,2]}]}"#,
            r#"{"type":"Feature","geometry":{"type":"LineString","coordinates":[[0,0]]}}"#,
            r#"{"type":"Polygon","coordinates":[]}"#,
        ] {
            let err = parse_geojson_str(bad, "bad").unwrap_err();
            assert!(matches!(err, D3dError::Corrupt(_)), "input={bad} err={err}");
        }
    }

    #[test]
    fn ldb_real_files_parse_and_report_counts() {
        let Some(bob) = thesis_path("000 - Data/BoB_Model_domain.ldb") else {
            eprintln!("skipping ldb real-file tests: thesis data missing");
            return;
        };
        let f = read_ldb(&bob).unwrap();
        assert_eq!(f.features.len(), 1);
        assert_eq!(f.features[0].name, "LandBoundary01");
        assert_eq!(f.features[0].points.len(), 39);

        let shore = thesis_path("000 - Data/shoreline/shoreline .ldb").unwrap();
        let t = Instant::now();
        let fs = read_ldb(&shore).unwrap();
        let shore_ms = t.elapsed().as_secs_f64() * 1000.0;
        assert!(
            fs.features.len() >= 100,
            "shoreline blocks {}",
            fs.features.len()
        );
        assert!(total_points(&fs) > 90_000);
        eprintln!(
            "shoreline.ldb: {} blocks, {} points in {:.1} ms",
            fs.features.len(),
            total_points(&fs),
            shore_ms
        );

        let hot = thesis_path("000 - Data/Rivers_HDX/HOTOSM/hotosm_waterways_river.ldb").unwrap();
        let t = Instant::now();
        let fh = read_ldb(&hot).unwrap();
        let hot_ms = t.elapsed().as_secs_f64() * 1000.0;
        assert!(fh.features.len() > 1000);
        assert!(total_points(&fh) > 100_000);
        eprintln!(
            "hotosm_waterways_river.ldb: {} blocks, {} points in {:.1} ms",
            fh.features.len(),
            total_points(&fh),
            hot_ms
        );

        let overlay = read_overlay(&bob).unwrap();
        assert_eq!(overlay.source_format, "ldb");
    }

    #[test]
    fn geojson_real_files_parse_and_report_counts() {
        let Some(whole) = thesis_path("013 - Grid_auto_builder/whole_BoB.geojson") else {
            eprintln!("skipping geojson real-file tests: thesis data missing");
            return;
        };
        let fw = read_geojson(&whole).unwrap();
        assert_eq!(fw.features.len(), 1);
        assert_eq!(fw.features[0].kind, OverlayKind::Polygon);
        assert!(fw.features[0].points.len() >= 4);

        if let Some(domain) = thesis_path("000 - Data/BoB_Model_domain.geojson") {
            let fd = read_geojson(&domain).unwrap();
            assert_eq!(fd.features.len(), 1);
            assert_eq!(fd.features[0].kind, OverlayKind::Polygon);
        }

        let lines = thesis_path("014 - Update Bathymetry/cross_sections_lines.geojson").unwrap();
        let t = Instant::now();
        let fl = read_geojson(&lines).unwrap();
        let lines_ms = t.elapsed().as_secs_f64() * 1000.0;
        assert_eq!(fl.features.len(), 95);
        assert!(fl.features.iter().all(|f| f.kind == OverlayKind::Polyline));
        assert!(fl.features[0].points[0].z.is_some());
        eprintln!(
            "cross_sections_lines.geojson: {} features in {:.1} ms",
            fl.features.len(),
            lines_ms
        );

        let points = thesis_path("014 - Update Bathymetry/cross_sections_points.geojson").unwrap();
        let t = Instant::now();
        let fp = read_geojson(&points).unwrap();
        let points_ms = t.elapsed().as_secs_f64() * 1000.0;
        assert_eq!(fp.features.len(), 34_037);
        assert!(fp.features.iter().all(|f| f.kind == OverlayKind::Point));
        assert!(fp.features.iter().all(|f| f.points.len() == 1));
        assert!(fp.features[0].properties.contains_key("station_id"));
        assert!(
            points_ms < 2000.0,
            "cross_sections_points parse took {points_ms:.1} ms"
        );
        eprintln!(
            "cross_sections_points.geojson: {} features in {:.1} ms",
            fp.features.len(),
            points_ms
        );

        let overlay = read_overlay(&whole).unwrap();
        assert_eq!(overlay.source_format, "geojson");
        assert!(matches!(
            read_overlay(Path::new("nope.txt")),
            Err(D3dError::UnsupportedFormat(_))
        ));
    }
}
