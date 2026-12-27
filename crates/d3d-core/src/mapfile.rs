//! Attribute-driven reader for D-Flow FM time-varying map files (`*_map.nc`) and time-axis
//! extraction for any CF NetCDF file (including `*_his.nc`).
//!
//! Handles NETCDF3_CLASSIC + NETCDF4/HDF5 via the shared `netcdf` reader; data variables are
//! discovered via CF `location` (`face`/`node`/`edge`) or mesh dimension names, CF `time`
//! (`units`/`calendar`) is parsed by [`crate::time`], and `_FillValue`/`missing_value` are
//! converted to `NaN` in the returned f32 slices.

use std::collections::BTreeMap;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::geo::ScalarLocation;
use crate::netcdf_probe::{attribute_to_string, container_kind};
use crate::time::{TimeAxis, parse_cf_time};
use crate::types::D3dError;
use crate::ugrid::inspect_dataset;

/// Metadata for one data variable in a map file.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct MapVarInfo {
    pub name: String,
    pub location: String,
    pub units: String,
    pub long_name: String,
    pub standard_name: String,
    pub dims: Vec<String>,
    /// True when the variable has a `time` dimension (animated slice variable).
    pub is_time_varying: bool,
    /// Number of elements along the spatial dimension (faces/nodes/edges for mesh vars).
    pub length: usize,
    /// Index of the `time` dimension in `dims`, when time-varying.
    pub time_dim: Option<usize>,
}

impl MapVarInfo {
    pub fn scalar_location(&self) -> Option<ScalarLocation> {
        match self.location.as_str() {
            "face" => Some(ScalarLocation::Face),
            "node" => Some(ScalarLocation::Node),
            "edge" => Some(ScalarLocation::Edge),
            _ => None,
        }
    }
}

/// Summary returned by [`inspect_map_file`].
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MapFileSummary {
    pub path: String,
    pub container: String,
    pub mesh_variable: String,
    pub crs: crate::Crs,
    pub bbox: Option<crate::Bbox>,
    pub node_count: Option<usize>,
    pub face_count: Option<usize>,
    pub edge_count: Option<usize>,
    /// Parsed CF time axis (None for static grids).
    pub time: Option<TimeAxis>,
    /// Data variables (time-varying + static, excluding Aux/Index/GridMapping).
    pub variables: Vec<MapVarInfo>,
}

impl MapFileSummary {
    pub fn time_variable_names(&self) -> Vec<&str> {
        self.variables
            .iter()
            .filter(|v| v.is_time_varying)
            .map(|v| v.name.as_str())
            .collect()
    }

    pub fn variable(&self, name: &str) -> Option<&MapVarInfo> {
        self.variables.iter().find(|v| v.name == name)
    }
}

fn var_attrs(var: &netcdf::Variable<'_>) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    for a in var.attributes() {
        if let Ok(v) = a.value() {
            out.insert(a.name().to_string(), attribute_to_string(&v));
        }
    }
    out
}

fn attr_f64(attrs: &BTreeMap<String, String>, key: &str) -> Option<f64> {
    attrs.get(key).and_then(|s| {
        s.split_whitespace()
            .next()
            .and_then(|t| t.parse::<f64>().ok())
    })
}

fn var_fill(attrs: &BTreeMap<String, String>) -> Option<f64> {
    attr_f64(attrs, "_FillValue").or_else(|| attr_f64(attrs, "missing_value"))
}

fn sanitize(raw: f64, fill: Option<f64>) -> f64 {
    if !raw.is_finite() || fill.is_some_and(|f| raw == f) || raw.abs() >= 1.0e30 {
        f64::NAN
    } else {
        raw
    }
}

fn find_time_var(file: &netcdf::File) -> Option<String> {
    if let Some(v) = file.variable("time") {
        let attrs = var_attrs(&v);
        if attrs
            .get("units")
            .is_some_and(|u| u.to_ascii_lowercase().contains(" since "))
        {
            return Some(v.name());
        }
    }
    for v in file.variables() {
        let attrs = var_attrs(&v);
        if attrs.get("standard_name").map(String::as_str) == Some("time")
            && attrs
                .get("units")
                .is_some_and(|u| u.to_ascii_lowercase().contains(" since "))
        {
            return Some(v.name());
        }
        if attrs
            .get("axis")
            .is_some_and(|a| a.trim().eq_ignore_ascii_case("t"))
            && attrs
                .get("units")
                .is_some_and(|u| u.to_ascii_lowercase().contains(" since "))
        {
            return Some(v.name());
        }
    }
    None
}

fn read_full_f64(var: &netcdf::Variable<'_>) -> Result<Vec<f64>, D3dError> {
    Ok(var.get_values::<f64, _>(..)?)
}

/// Reads the time axis from any NetCDF file with a CF `time` variable (mesh not required,
/// so `*_his.nc` station files work too).
pub fn read_file_time_axis(path: &Path) -> Result<TimeAxis, D3dError> {
    if !path.exists() {
        return Err(D3dError::Corrupt(format!(
            "file not found: {}",
            path.display()
        )));
    }
    let file = netcdf::open(path)?;
    let Some(tname) = find_time_var(&file) else {
        return Err(D3dError::UnsupportedFormat(
            "no CF time variable (`time` with `units = \"<unit> since <date>\"`) found".into(),
        ));
    };
    let tvar = file
        .variable(&tname)
        .ok_or_else(|| D3dError::Corrupt("time variable vanished".into()))?;
    let attrs = var_attrs(&tvar);
    let units = attrs
        .get("units")
        .cloned()
        .ok_or_else(|| D3dError::Corrupt("time variable has no `units` attribute".into()))?;
    let calendar = attrs.get("calendar").map(String::as_str);
    let raw = read_full_f64(&tvar)?;
    let mut axis = parse_cf_time(&units, calendar, &raw)?;

    // Optional CF bounds (`time_bnds` or time@bounds).
    let bnds_name = attrs
        .get("bounds")
        .map(|s| s.trim().to_string())
        .filter(|s| file.variable(s).is_some())
        .or_else(|| file.variable("time_bnds").map(|_| "time_bnds".to_string()));
    if let Some(bname) = bnds_name
        && let Some(bvar) = file.variable(&bname)
    {
        let bdims: Vec<usize> = bvar.dimensions().iter().map(|d| d.len()).collect();
        let raw_b = read_full_f64(&bvar)?;
        if let Ok(flat_axis) = parse_cf_time(&units, calendar, &raw_b) {
            let nb = raw_b.len();
            let nt = axis.len();
            if nb == nt * 2 {
                // Determine layout: either [time, nv=2] or [nv=2, time].
                let mut pairs = Vec::with_capacity(nt);
                let time_first = match bdims.as_slice() {
                    [a, b] if *a == nt && *b == 2 => true,
                    [a, b] if *a == 2 && *b == nt => false,
                    _ => true,
                };
                for i in 0..nt {
                    let (lo, hi) = if time_first {
                        (
                            flat_axis.values_secs[i * 2],
                            flat_axis.values_secs[i * 2 + 1],
                        )
                    } else {
                        (flat_axis.values_secs[i], flat_axis.values_secs[nt + i])
                    };
                    pairs.push([lo.min(hi), lo.max(hi)]);
                }
                axis.bnds_secs = Some(pairs);
            }
        }
    }
    Ok(axis)
}

fn infer_location(name: &str, attrs: &BTreeMap<String, String>, dim_names: &[String]) -> String {
    if let Some(loc) = attrs.get("location") {
        let l = loc.to_ascii_lowercase();
        if l.contains("face") || l.contains("flowelem") || l.contains("cell") {
            return "face".into();
        }
        if l.contains("node") {
            return "node".into();
        }
        if l.contains("edge") || l.contains("link") {
            return "edge".into();
        }
    }
    let n = name.to_ascii_lowercase();
    if n.contains("_s1") || n.contains("_ucx") || n.contains("_ucy") || n.contains("_bl") {
        return "face".into();
    }
    for d in dim_names {
        let dl = d.to_ascii_lowercase();
        if dl.contains("face") || dl.contains("flowelem") || dl.contains("nfaces") {
            return "face".into();
        }
        if dl.contains("edge") || dl.contains("nedge") || dl.contains("nlink") {
            return "edge".into();
        }
        if dl.contains("node") || dl.contains("nnode") {
            return "node".into();
        }
    }
    "unknown".into()
}

/// Inspects a map (or static) UGRID NetCDF file: mesh metadata + CF time axis + data variables.
pub fn inspect_map_file(path: &Path) -> Result<MapFileSummary, D3dError> {
    let info = inspect_dataset(path)?;
    let file = netcdf::open(path)?;
    let time = if find_time_var(&file).is_some() {
        read_file_time_axis(path).ok()
    } else {
        None
    };
    let time_axis_len = time.as_ref().map(|t| t.len());
    let mut variables = Vec::new();
    // Skip mesh infrastructure variables that inspect_dataset leaves as Data.
    let infra: std::collections::HashSet<&str> = [
        Some(info.mesh_variable.as_str()),
        Some(info.node_x_variable.as_str()),
        Some(info.node_y_variable.as_str()),
        Some(info.face_nodes_variable.as_str()),
        info.edge_nodes_variable.as_deref(),
    ]
    .into_iter()
    .flatten()
    .collect();
    for v in &info.variables {
        if v.classification != crate::VariableClass::Data || infra.contains(v.name.as_str()) {
            continue;
        }
        let dims = &v.dimensions;
        let Some(time_dim) = dims.iter().position(|d| d.eq_ignore_ascii_case("time")) else {
            // Keep static data variables that look like mesh fields (e.g. mesh2d_flowelem_bl).
            let loc = infer_location(&v.name, &v.attributes, dims);
            if loc == "unknown" {
                continue;
            }
            let length = match loc.as_str() {
                "face" => info_dim_len(&file, &v.name, 0),
                _ => info_dim_len(&file, &v.name, 0),
            };
            variables.push(MapVarInfo {
                name: v.name.clone(),
                location: loc,
                units: v.attributes.get("units").cloned().unwrap_or_default(),
                long_name: v
                    .attributes
                    .get("long_name")
                    .or_else(|| v.attributes.get("standard_name"))
                    .cloned()
                    .unwrap_or_default(),
                standard_name: v
                    .attributes
                    .get("standard_name")
                    .cloned()
                    .unwrap_or_default(),
                dims: dims.clone(),
                is_time_varying: false,
                length,
                time_dim: None,
            });
            continue;
        };
        // Time dimension must be the first dimension (FM convention) or 1-D time coordinate
        // variables are not data.
        let loc = infer_location(&v.name, &v.attributes, dims);
        if loc == "unknown" {
            continue;
        }
        let spatial_dim = if dims.len() >= 2 {
            if time_dim == 0 { 1 } else { 0 }
        } else {
            // 1-D variable on time only (e.g. scalar station) — skip for map mesh vars.
            continue;
        };
        let _ = time_axis_len;
        let var = file.variable(&v.name);
        let length = var
            .as_ref()
            .and_then(|vv| vv.dimensions().get(spatial_dim).map(|d| d.len()))
            .unwrap_or(0);
        variables.push(MapVarInfo {
            name: v.name.clone(),
            location: loc,
            units: v.attributes.get("units").cloned().unwrap_or_default(),
            long_name: v
                .attributes
                .get("long_name")
                .or_else(|| v.attributes.get("standard_name"))
                .cloned()
                .unwrap_or_default(),
            standard_name: v
                .attributes
                .get("standard_name")
                .cloned()
                .unwrap_or_default(),
            dims: dims.clone(),
            is_time_varying: true,
            length,
            time_dim: Some(time_dim),
        });
    }
    // Sort: time-varying first, preferring the primary face water-level variable
    // (`mesh2d_s1`), then face/node/edge, then by name. GUI/CLI default selection matches.
    fn var_rank(v: &MapVarInfo) -> u8 {
        if v.name == "mesh2d_s1" {
            0
        } else {
            match v.location.as_str() {
                "face" => 1,
                "node" => 2,
                "edge" => 3,
                _ => 4,
            }
        }
    }
    variables.sort_by(|a, b| {
        b.is_time_varying
            .cmp(&a.is_time_varying)
            .then_with(|| var_rank(a).cmp(&var_rank(b)))
            .then_with(|| a.name.cmp(&b.name))
    });
    // Counts + bbox (metadata-only node coords).
    let bbox = crate::ugrid::read_node_bbox(path).ok().map(|(_, b)| b);
    let node_count = info
        .dimensions
        .iter()
        .find(|d| d.name.to_ascii_lowercase().contains("node"))
        .map(|d| d.len);
    let face_count = info
        .dimensions
        .iter()
        .find(|d| d.name.to_ascii_lowercase().contains("face"))
        .map(|d| d.len);
    let edge_count = info
        .dimensions
        .iter()
        .find(|d| d.name.to_ascii_lowercase().contains("edge"))
        .map(|d| d.len);
    Ok(MapFileSummary {
        path: path.display().to_string(),
        container: info.container.clone(),
        mesh_variable: info.mesh_variable.clone(),
        crs: info.crs.clone(),
        bbox,
        node_count,
        face_count,
        edge_count,
        time,
        variables,
    })
}

fn info_dim_len(file: &netcdf::File, var_name: &str, dim_idx: usize) -> usize {
    file.variable(var_name)
        .and_then(|v| v.dimensions().get(dim_idx).map(|d| d.len()))
        .unwrap_or(0)
}

/// Lists variables referencing a `time` dimension in any CF file (used for `his.nc` station
/// files without UGRID mesh topology).
pub fn list_time_variables_raw(path: &Path) -> Result<Vec<String>, D3dError> {
    let file = netcdf::open(path)?;
    let mut out = Vec::new();
    for v in file.variables() {
        if v.dimensions()
            .iter()
            .any(|d| d.name().eq_ignore_ascii_case("time"))
        {
            // Skip coordinate/bounds variables.
            let attrs = var_attrs(&v);
            if attrs
                .get("axis")
                .is_some_and(|a| a.eq_ignore_ascii_case("t"))
            {
                continue;
            }
            let name_l = v.name().to_ascii_lowercase();
            if name_l.ends_with("_bnds")
                || name_l.ends_with("_bounds")
                || matches!(
                    name_l.as_str(),
                    "time" | "time_bnds" | "time_bds" | "time_bounds" | "timestep"
                )
                || attrs
                    .get("standard_name")
                    .is_some_and(|s| s.eq_ignore_ascii_case("time"))
            {
                continue;
            }
            out.push(v.name());
        }
    }
    out.sort();
    Ok(out)
}

fn open_var<'a>(
    file: &'a netcdf::File,
    path: &Path,
    name: &str,
) -> Result<netcdf::Variable<'a>, D3dError> {
    file.variable(name).ok_or_else(|| {
        D3dError::Validation(format!("variable `{name}` not found in {}", path.display()))
    })
}

/// Reads one time slice of `name` as f32 values (fill/missing -> NaN). For static variables the
/// same values are returned regardless of `time_index`.
pub fn read_map_time_slice(
    path: &Path,
    name: &str,
    time_index: usize,
) -> Result<Vec<f32>, D3dError> {
    if !path.exists() {
        return Err(D3dError::Corrupt(format!(
            "file not found: {}",
            path.display()
        )));
    }
    let file = netcdf::open(path)?;
    let var = open_var(&file, path, name)?;
    let attrs = var_attrs(&var);
    let fill = var_fill(&attrs);
    let dims: Vec<usize> = var.dimensions().iter().map(|d| d.len()).collect();
    let dim_names: Vec<String> = var.dimensions().iter().map(|d| d.name()).collect();
    let time_dim = dim_names
        .iter()
        .position(|d| d.eq_ignore_ascii_case("time"));
    let raw: Vec<f64> = match time_dim {
        None => read_full_f64(&var)?,
        Some(td) => {
            if td >= dims.len() {
                return Err(D3dError::Corrupt(format!(
                    "variable `{name}` has invalid time dimension"
                )));
            }
            let nt = dims[td];
            if time_index >= nt {
                return Err(D3dError::Validation(format!(
                    "time index {time_index} out of range for `{name}` (0..{nt})"
                )));
            }
            let mut start = vec![0usize; dims.len()];
            let mut count = dims.clone();
            start[td] = time_index;
            count[td] = 1;
            var.get_values::<f64, _>((start, count))?
        }
    };
    Ok(raw.into_iter().map(|v| sanitize(v, fill) as f32).collect())
}

/// Reads the full time series at spatial index `index` for variable `name`.
/// Returns NaN for fill/missing values at individual timesteps. Static variables return a
/// single-element vector.
pub fn read_map_var_series(path: &Path, name: &str, index: usize) -> Result<Vec<f64>, D3dError> {
    if !path.exists() {
        return Err(D3dError::Corrupt(format!(
            "file not found: {}",
            path.display()
        )));
    }
    let file = netcdf::open(path)?;
    let var = open_var(&file, path, name)?;
    let attrs = var_attrs(&var);
    let fill = var_fill(&attrs);
    let dims: Vec<usize> = var.dimensions().iter().map(|d| d.len()).collect();
    let dim_names: Vec<String> = var.dimensions().iter().map(|d| d.name()).collect();
    let Some(td) = dim_names
        .iter()
        .position(|d| d.eq_ignore_ascii_case("time"))
    else {
        let vals = read_full_f64(&var)?;
        let v = vals
            .get(index)
            .copied()
            .ok_or_else(|| D3dError::Validation(format!("index {index} out of range")))?;
        return Ok(vec![sanitize(v, fill)]);
    };
    let nt = dims[td];
    let spatial_dims: Vec<usize> = (0..dims.len()).filter(|&i| i != td).collect();
    if spatial_dims.len() != 1 {
        return Err(D3dError::UnsupportedFormat(format!(
            "variable `{name}` has {} spatial dimensions (expected 1)",
            spatial_dims.len()
        )));
    }
    let sd = spatial_dims[0];
    let nspatial = dims[sd];
    if index >= nspatial {
        return Err(D3dError::Validation(format!(
            "index {index} out of range for `{name}` (0..{nspatial})"
        )));
    }
    // Read the full variable (map files are small per var; simple and robust for any dim order).
    let all = read_full_f64(&var)?;
    let mut out = Vec::with_capacity(nt);
    if td == 0 {
        // layout [time, spatial] (or [time, spatial, ...] unsupported above)
        for t in 0..nt {
            let i = t * nspatial + index;
            out.push(sanitize(*all.get(i).unwrap_or(&f64::NAN), fill));
        }
    } else {
        // layout [spatial, time]
        for t in 0..nt {
            let i = index * nt + t;
            out.push(sanitize(*all.get(i).unwrap_or(&f64::NAN), fill));
        }
    }
    Ok(out)
}

/// Computes a locked global p2–p98 range (or custom percentiles) across sampled timesteps so
/// colours never flicker during playback. `sample_indices = None` samples up to 16 evenly spaced
/// steps; per-slice values are stride-subsampled to cap work at ~300k values per step.
pub fn compute_global_range(
    path: &Path,
    name: &str,
    sample_indices: Option<&[usize]>,
    lo_pct: f64,
    hi_pct: f64,
) -> Result<(f64, f64, usize), D3dError> {
    let axis = read_file_time_axis(path).ok();
    let nt = axis.as_ref().map(|a| a.len()).unwrap_or(1);
    let indices: Vec<usize> = match sample_indices {
        Some(v) if !v.is_empty() => v.iter().copied().filter(|&i| i < nt).collect(),
        _ => {
            if nt <= 16 {
                (0..nt).collect()
            } else {
                (0..16).map(|k| (k * (nt - 1)) / 15).collect::<Vec<_>>()
            }
        }
    };
    let mut vals: Vec<f32> = Vec::new();
    let mut samples = 0usize;
    for &t in &indices {
        let slice = read_map_time_slice(path, name, t)?;
        let stride = (slice.len() / 200_000).max(1);
        for v in slice.iter().step_by(stride) {
            if v.is_finite() {
                vals.push(*v);
            }
        }
        if !slice.is_empty() {
            samples += 1;
        }
    }
    if vals.is_empty() {
        return Err(D3dError::Validation(format!(
            "variable `{name}` has no finite values in sampled timesteps"
        )));
    }
    vals.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let pick = |p: f64| -> f64 {
        let p = (p / 100.0).clamp(0.0, 1.0);
        let pos = (vals.len() - 1) as f64 * p;
        let i0 = pos.floor() as usize;
        let i1 = pos.ceil() as usize;
        let w = pos - i0 as f64;
        vals[i0] as f64 * (1.0 - w) + vals[i1.min(vals.len() - 1)] as f64 * w
    };
    let mut lo = pick(lo_pct);
    let mut hi = pick(hi_pct);
    if (hi - lo).abs() < 1e-9 {
        lo = vals[0] as f64;
        hi = *vals.last().unwrap() as f64;
        if (hi - lo).abs() < 1e-9 {
            hi = lo + 1.0;
        }
    }
    Ok((lo, hi, samples))
}

/// Convenience wrapper: metadata container string for a file (may be NETCDF3/NETCDF4).
pub fn map_container(path: &Path) -> String {
    container_kind(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(name: &str) -> std::path::PathBuf {
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/phase2")
            .join(name)
    }

    #[test]
    fn synthetic_map_fixture_metadata_time_and_slices() {
        let p = fixture("tiny_map.nc");
        if !p.exists() {
            eprintln!(
                "skipping: run scripts/make_phase2_fixtures.py to create {}",
                p.display()
            );
            return;
        }
        let m = inspect_map_file(&p).unwrap();
        let t = m.time.as_ref().expect("time axis");
        assert_eq!(t.len(), 10);
        assert_eq!(m.face_count, Some(4));
        assert_eq!(m.node_count, Some(9));
        let names: Vec<&str> = m.time_variable_names();
        assert!(names.contains(&"mesh2d_s1"), "{names:?}");
        assert!(names.contains(&"mesh2d_ucx"), "{names:?}");
        assert!(names.contains(&"mesh2d_node_s1"), "{names:?}");
        let info = m.variable("mesh2d_s1").unwrap();
        assert_eq!(info.location, "face");
        assert_eq!(info.length, 4);
        assert!(info.is_time_varying);
        let s0 = read_map_time_slice(&p, "mesh2d_s1", 0).unwrap();
        assert_eq!(s0.len(), 4);
        assert!(s0[0].is_finite());
        // Synthetic fixture has one dry face (NaN) at step 0 and rising water level.
        assert!(s0.iter().any(|v| v.is_nan()));
        let s9 = read_map_time_slice(&p, "mesh2d_s1", 9).unwrap();
        let f0 = s0[0];
        let f9 = s9[0];
        assert!(f9 > f0, "water level should rise: {f0} -> {f9}");
        let series = read_map_var_series(&p, "mesh2d_s1", 0).unwrap();
        assert_eq!(series.len(), 10);
        assert!(series[9] > series[0]);
        let (lo, hi, samples) = compute_global_range(&p, "mesh2d_s1", None, 2.0, 98.0).unwrap();
        assert!(samples == 10);
        assert!(lo.is_finite() && hi.is_finite() && hi > lo, "{lo}..{hi}");
        assert!(read_map_time_slice(&p, "mesh2d_s1", 10).is_err());
        // Node + edge variables
        let node_s = read_map_time_slice(&p, "mesh2d_node_s1", 3).unwrap();
        assert_eq!(node_s.len(), 9);
        let ucx = read_map_time_slice(&p, "mesh2d_ucx", 2).unwrap();
        assert_eq!(ucx.len(), 12);
    }

    #[test]
    fn his_fixture_time_axis_without_mesh() {
        let p = fixture("tiny_his.nc");
        if !p.exists() {
            eprintln!(
                "skipping: run scripts/make_phase2_fixtures.py to create {}",
                p.display()
            );
            return;
        }
        let ax = read_file_time_axis(&p).unwrap();
        assert_eq!(ax.len(), 10);
        assert_eq!(ax.iso_utc(0).unwrap(), "2025-07-15T00:00:00Z");
        assert_eq!(ax.iso_utc(2).unwrap(), "2025-07-15T01:00:00Z");
        let vars = list_time_variables_raw(&p).unwrap();
        assert!(vars.contains(&"waterlevel".to_string()), "{vars:?}");
        assert!(matches!(
            inspect_map_file(&p),
            Err(D3dError::MissingMeshTopology(_))
        ));
    }

    #[test]
    fn netcdf3_variant_map_fixture() {
        let p = fixture("tiny_map_nc3.nc");
        if !p.exists() {
            eprintln!(
                "skipping: run scripts/make_phase2_fixtures.py to create {}",
                p.display()
            );
            return;
        }
        let m = inspect_map_file(&p).unwrap();
        assert_eq!(m.time.as_ref().unwrap().len(), 10);
        let s = read_map_time_slice(&p, "mesh2d_s1", 4).unwrap();
        assert_eq!(s.len(), 4);
        assert!(s.iter().any(|v| v.is_finite()));
    }
}
