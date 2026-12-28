//! Reader for D-Flow FM station history files (`*_his.nc`, CF station time series).
//!
//! Handles files without UGRID mesh topology: station point coordinates/names, the CF time
//! axis, station time-series variables (`(time, station)`), static per-station fields (e.g.
//! `bedlevel`) and model-wide time series (`(time)` only, e.g. water balances).

use std::collections::BTreeMap;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::crs::Crs;
use crate::mapfile::read_file_time_axis;
use crate::netcdf_probe::{attribute_to_string, container_kind};
use crate::time::TimeAxis;
use crate::types::D3dError;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct StationInfo {
    pub index: usize,
    pub name: String,
    pub id: String,
    pub x: f64,
    pub y: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct StationVarInfo {
    pub name: String,
    pub long_name: String,
    pub units: String,
    pub standard_name: String,
    pub dims: Vec<String>,
    /// Number of stations (or 0 for model-wide time-only variables).
    pub station_count: usize,
    /// Number of timesteps (or 1 for static station fields).
    pub time_count: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StationFileSummary {
    pub path: String,
    pub container: String,
    pub crs: Crs,
    pub stations: Vec<StationInfo>,
    pub time: Option<TimeAxis>,
    /// Time-varying per-station variables (`(time, station)`).
    pub station_variables: Vec<StationVarInfo>,
    /// Static per-station fields (e.g. `bedlevel`).
    pub static_variables: Vec<StationVarInfo>,
    /// Model-wide time series with no station dimension (e.g. water balances).
    pub global_variables: Vec<StationVarInfo>,
}

impl StationFileSummary {
    pub fn station(&self, selector: &str) -> Option<&StationInfo> {
        let s = selector.trim();
        if let Ok(idx) = s.parse::<usize>()
            && let Some(st) = self.stations.get(idx)
        {
            return Some(st);
        }
        let low = s.to_ascii_lowercase();
        self.stations
            .iter()
            .find(|st| st.name.eq_ignore_ascii_case(s) || st.name.to_ascii_lowercase() == low)
            .or_else(|| {
                self.stations
                    .iter()
                    .find(|st| st.id.eq_ignore_ascii_case(s) || st.id.to_ascii_lowercase() == low)
            })
    }

    pub fn station_var(&self, name: &str) -> Option<&StationVarInfo> {
        self.station_variables
            .iter()
            .chain(self.static_variables.iter())
            .chain(self.global_variables.iter())
            .find(|v| v.name == name)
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

fn read_var_f64(var: &netcdf::Variable<'_>) -> Result<Vec<f64>, D3dError> {
    Ok(var.get_values::<f64, _>(..)?)
}

fn decode_char_name(raw: &[u8], width: usize) -> String {
    let end = width.min(raw.len());
    let bytes = &raw[..end];
    let cut = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
    String::from_utf8_lossy(&bytes[..cut]).trim().to_string()
}

fn read_names(file: &netcdf::File, name: &str, n: usize) -> Vec<String> {
    let Some(v) = file.variable(name) else {
        return Vec::new();
    };
    let dims: Vec<usize> = v.dimensions().iter().map(|d| d.len()).collect();
    let Ok(raw) = v.get_raw_values(..) else {
        return Vec::new();
    };
    let width = if dims.len() >= 2 { dims[1] } else { 1 };
    if dims.first().copied().unwrap_or(0) == n && width > 0 && raw.len() >= n * width {
        (0..n)
            .map(|i| decode_char_name(&raw[i * width..(i + 1) * width], width))
            .collect()
    } else {
        Vec::new()
    }
}

fn detect_crs(file: &netcdf::File, x_var: &netcdf::Variable<'_>) -> Crs {
    // Prefer an explicit grid-mapping variable with EPSG / CRS attrs.
    for v in file.variables() {
        let attrs = var_attrs(&v);
        let epsg = attr_f64(&attrs, "epsg").map(|e| e as u32).or_else(|| {
            attrs
                .get("EPSG_code")
                .and_then(|s| s.trim().trim_start_matches("EPSG:").parse::<u32>().ok())
        });
        let gm = attrs
            .get("grid_mapping_name")
            .map(String::as_str)
            .unwrap_or("");
        if let Some(code) = epsg {
            if code == 4326 || gm.contains("longitude") || gm.contains("latitude") {
                return Crs::Geographic {
                    epsg: Some(4326),
                    wkt: attrs.get("crs_wkt").cloned(),
                };
            }
            return Crs::Projected {
                epsg: Some(code),
                units: "m".into(),
            };
        }
    }
    let xa = var_attrs(x_var);
    let units = xa.get("units").map(String::as_str).unwrap_or("");
    let sn = xa.get("standard_name").map(String::as_str).unwrap_or("");
    if sn == "longitude"
        || units.eq_ignore_ascii_case("degrees_east")
        || units.eq_ignore_ascii_case("degree_east")
    {
        return Crs::Geographic {
            epsg: Some(4326),
            wkt: None,
        };
    }
    Crs::Unknown
}

/// Inspects a D-Flow FM station history file (`*_his.nc`).
pub fn inspect_station_file(path: &Path) -> Result<StationFileSummary, D3dError> {
    if !path.exists() {
        return Err(D3dError::Corrupt(format!(
            "file not found: {}",
            path.display()
        )));
    }
    let file = netcdf::open(path)?;
    let dims: Vec<(String, usize)> = file.dimensions().map(|d| (d.name(), d.len())).collect();
    let station_dim = dims
        .iter()
        .find(|(n, _)| n.eq_ignore_ascii_case("station") || n.eq_ignore_ascii_case("stations"))
        .map(|(n, len)| (n.clone(), *len))
        .ok_or_else(|| {
            D3dError::UnsupportedFormat(
                "not a station history file: no `station`/`stations` dimension found".into(),
            )
        })?;
    let (sd_name, n_stations) = station_dim;
    if n_stations == 0 {
        return Err(D3dError::Corrupt(
            "station dimension has zero length".into(),
        ));
    }
    let time_len = dims
        .iter()
        .find(|(n, _)| n.eq_ignore_ascii_case("time"))
        .map(|(_, len)| *len)
        .unwrap_or(0);

    let names = {
        let n = read_names(&file, "station_name", n_stations);
        if n.is_empty() {
            read_names(&file, "station_id", n_stations)
        } else {
            n
        }
    };
    let ids = read_names(&file, "station_id", n_stations);

    // Coordinates: prefer station_x/y_coordinate (lon/lat), fallback to station_geom_node_coord.
    let (x_var_name, y_var_name) = if file.variable("station_x_coordinate").is_some()
        && file.variable("station_y_coordinate").is_some()
    {
        ("station_x_coordinate", "station_y_coordinate")
    } else if file.variable("station_geom_node_coordx").is_some()
        && file.variable("station_geom_node_coordy").is_some()
    {
        ("station_geom_node_coordx", "station_geom_node_coordy")
    } else {
        return Err(D3dError::UnsupportedFormat(
            "station file has no station coordinates (`station_x_coordinate`/`station_y_coordinate` or `station_geom_node_coordx/y`)"
                .into(),
        ));
    };
    let xv = file
        .variable(x_var_name)
        .ok_or_else(|| D3dError::Corrupt("missing station x variable".into()))?;
    let yv = file
        .variable(y_var_name)
        .ok_or_else(|| D3dError::Corrupt("missing station y variable".into()))?;
    let x_raw = read_var_f64(&xv)?;
    let y_raw = read_var_f64(&yv)?;
    let x_fill = var_fill(&var_attrs(&xv));
    let y_fill = var_fill(&var_attrs(&yv));
    if x_raw.len() < n_stations || y_raw.len() < n_stations {
        return Err(D3dError::Corrupt(format!(
            "station coordinates have {} / {} values for {} stations",
            x_raw.len(),
            y_raw.len(),
            n_stations
        )));
    }
    // Geometry node coords can have a different dimension size (one per station typically);
    // fall back to per-station geometry offset when lengths differ.
    let mut stations = Vec::with_capacity(n_stations);
    for i in 0..n_stations {
        let name = names
            .get(i)
            .cloned()
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| format!("station_{i}"));
        let id = ids.get(i).cloned().unwrap_or_else(|| name.clone());
        stations.push(StationInfo {
            index: i,
            name,
            id,
            x: sanitize(x_raw[i], x_fill),
            y: sanitize(y_raw[i], y_fill),
        });
    }
    let crs = detect_crs(&file, &xv);
    let time = if time_len > 0 {
        read_file_time_axis(path).ok()
    } else {
        None
    };

    let mut station_variables = Vec::new();
    let mut static_variables = Vec::new();
    let mut global_variables = Vec::new();
    for v in file.variables() {
        let name = v.name();
        let dn: Vec<String> = v.dimensions().iter().map(|d| d.name()).collect();
        let has_station = dn.iter().any(|d| d.eq_ignore_ascii_case(&sd_name));
        let has_time = dn.iter().any(|d| d.eq_ignore_ascii_case("time"));
        let attrs = var_attrs(&v);
        let is_char = matches!(v.vartype(), netcdf::types::NcVariableType::Char)
            || attrs.contains_key("cf_role");
        if is_char {
            continue;
        }
        // Exclude coordinate/identifier/geometry variables.
        if matches!(
            name.as_str(),
            "station_x_coordinate"
                | "station_y_coordinate"
                | "station_geom_node_coordx"
                | "station_geom_node_coordy"
                | "station_geom_node_count"
                | "station_name"
                | "station_id"
                | "time"
                | "time_bnds"
                | "time_bds"
                | "timestep"
        ) || name.starts_with("station_geom")
        {
            continue;
        }
        let units = attrs.get("units").cloned().unwrap_or_default();
        let long_name = attrs
            .get("long_name")
            .cloned()
            .filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| name.clone());
        let standard_name = attrs.get("standard_name").cloned().unwrap_or_default();
        let info = StationVarInfo {
            name: name.clone(),
            long_name,
            units,
            standard_name,
            dims: dn.clone(),
            station_count: if has_station { n_stations } else { 0 },
            time_count: if has_time { time_len } else { 1 },
        };
        if has_station && has_time {
            station_variables.push(info);
        } else if has_station {
            static_variables.push(info);
        } else if has_time {
            global_variables.push(info);
        }
    }
    station_variables.sort_by(|a, b| a.name.cmp(&b.name));
    static_variables.sort_by(|a, b| a.name.cmp(&b.name));
    global_variables.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(StationFileSummary {
        path: path.display().to_string(),
        container: container_kind(path),
        crs,
        stations,
        time,
        station_variables,
        static_variables,
        global_variables,
    })
}

/// Reads the full time series of a station time-varying variable at one station index.
/// Fill/missing values become NaN.
pub fn read_station_series(
    path: &Path,
    var_name: &str,
    station_index: usize,
) -> Result<Vec<f64>, D3dError> {
    if !path.exists() {
        return Err(D3dError::Corrupt(format!(
            "file not found: {}",
            path.display()
        )));
    }
    let file = netcdf::open(path)?;
    let var = file.variable(var_name).ok_or_else(|| {
        D3dError::Validation(format!(
            "variable `{var_name}` not found in {}",
            path.display()
        ))
    })?;
    let attrs = var_attrs(&var);
    let fill = var_fill(&attrs);
    let dn: Vec<String> = var.dimensions().iter().map(|d| d.name()).collect();
    let dims: Vec<usize> = var.dimensions().iter().map(|d| d.len()).collect();
    let sd = dn
        .iter()
        .position(|d| d.eq_ignore_ascii_case("station") || d.eq_ignore_ascii_case("stations"))
        .ok_or_else(|| {
            D3dError::UnsupportedFormat(format!(
                "variable `{var_name}` has no station dimension (use `series` on a (time, station) variable)"
            ))
        })?;
    let td = dn
        .iter()
        .position(|d| d.eq_ignore_ascii_case("time"))
        .ok_or_else(|| {
            D3dError::UnsupportedFormat(format!(
                "variable `{var_name}` is static (no time dimension)"
            ))
        })?;
    if dims.len() != 2 {
        return Err(D3dError::UnsupportedFormat(format!(
            "variable `{var_name}` has {} dimensions (expected (time, station))",
            dims.len()
        )));
    }
    if station_index >= dims[sd] {
        return Err(D3dError::Validation(format!(
            "station index {station_index} out of range (0..{})",
            dims[sd]
        )));
    }
    let mut start = vec![0usize; dims.len()];
    let mut count = dims.clone();
    start[sd] = station_index;
    count[sd] = 1;
    let raw = var.get_values::<f64, _>((start, count))?;
    // Single remaining dimension is time; order follows its own dimension order.
    let _ = td;
    Ok(raw.into_iter().map(|v| sanitize(v, fill)).collect())
}

/// Reads all per-station values of a static station variable (e.g. `bedlevel`).
pub fn read_station_static_values(path: &Path, var_name: &str) -> Result<Vec<f64>, D3dError> {
    if !path.exists() {
        return Err(D3dError::Corrupt(format!(
            "file not found: {}",
            path.display()
        )));
    }
    let file = netcdf::open(path)?;
    let var = file.variable(var_name).ok_or_else(|| {
        D3dError::Validation(format!(
            "variable `{var_name}` not found in {}",
            path.display()
        ))
    })?;
    let attrs = var_attrs(&var);
    let fill = var_fill(&attrs);
    let dn: Vec<String> = var.dimensions().iter().map(|d| d.name()).collect();
    let is_station = dn
        .iter()
        .any(|d| d.eq_ignore_ascii_case("station") || d.eq_ignore_ascii_case("stations"));
    if !is_station || dn.iter().any(|d| d.eq_ignore_ascii_case("time")) {
        return Err(D3dError::UnsupportedFormat(format!(
            "variable `{var_name}` is not a static per-station variable"
        )));
    }
    Ok(read_var_f64(&var)?
        .into_iter()
        .map(|v| sanitize(v, fill))
        .collect())
}

/// Reads a model-wide time-only variable (no station dimension), e.g. water balance series.
pub fn read_global_series(path: &Path, var_name: &str) -> Result<Vec<f64>, D3dError> {
    if !path.exists() {
        return Err(D3dError::Corrupt(format!(
            "file not found: {}",
            path.display()
        )));
    }
    let file = netcdf::open(path)?;
    let var = file.variable(var_name).ok_or_else(|| {
        D3dError::Validation(format!(
            "variable `{var_name}` not found in {}",
            path.display()
        ))
    })?;
    let attrs = var_attrs(&var);
    let fill = var_fill(&attrs);
    let dn: Vec<String> = var.dimensions().iter().map(|d| d.name()).collect();
    if dn
        .iter()
        .any(|d| d.eq_ignore_ascii_case("station") || d.eq_ignore_ascii_case("stations"))
        || !dn.iter().any(|d| d.eq_ignore_ascii_case("time"))
    {
        return Err(D3dError::UnsupportedFormat(format!(
            "variable `{var_name}` is not a model-wide time series"
        )));
    }
    // Accept 1-D (time) or (time, ...) only if single spatial size 1; simplest 1-D.
    if var.dimensions().len() != 1 {
        return Err(D3dError::UnsupportedFormat(format!(
            "variable `{var_name}` has {} dimensions (expected 1-D time only)",
            var.dimensions().len()
        )));
    }
    Ok(read_var_f64(&var)?
        .into_iter()
        .map(|v| sanitize(v, fill))
        .collect())
}

/// True if the file looks like a station history file (has a `station` dimension).
pub fn is_station_file(path: &Path) -> bool {
    netcdf::open(path)
        .ok()
        .and_then(|f| {
            f.dimensions()
                .find(|d| {
                    d.name().eq_ignore_ascii_case("station")
                        || d.name().eq_ignore_ascii_case("stations")
                })
                .map(|_| ())
        })
        .is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(name: &str) -> std::path::PathBuf {
        std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/phase2")
            .join(name)
    }

    fn real_019() -> Option<std::path::PathBuf> {
        let root = std::env::var("D3D_THESIS_DATA")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|_| {
                std::path::PathBuf::from("/mnt/Job/Extra/002 - Research - focus/003 - MSc_Thesis")
            });
        let p = root.join(
            "019 - Integrated Model - Grid cut out/runs/019-coupled-7d/dflowfm/output/FlowFM_his.nc",
        );
        p.exists().then_some(p)
    }

    #[test]
    fn synthetic_station_fixture_parses_series_and_global() {
        let p = fixture("tiny_stations.nc");
        if !p.exists() {
            eprintln!("skipping: run scripts/make_phase2_fixtures.py");
            return;
        }
        let s = inspect_station_file(&p).unwrap();
        assert_eq!(s.stations.len(), 3);
        assert_eq!(s.stations[0].name, "alpha");
        assert_eq!(s.stations[1].name, "bravo");
        assert_eq!(s.stations[2].name, "charlie");
        assert!((s.stations[0].x - 90.0).abs() < 1e-9);
        assert!((s.stations[0].y - 22.0).abs() < 1e-9);
        assert!(matches!(s.crs, Crs::Geographic { .. }));
        let t = s.time.as_ref().unwrap();
        assert_eq!(t.len(), 5);
        assert_eq!(s.station_var("waterlevel").unwrap().station_count, 3);
        assert!(s.station_variables.iter().any(|v| v.name == "waterlevel"));
        assert!(s.station_variables.iter().any(|v| v.name == "velocity"));
        assert!(s.static_variables.iter().any(|v| v.name == "bedlevel"));
        assert!(
            s.global_variables
                .iter()
                .any(|v| v.name == "water_balance_total_volume")
        );
        let series = read_station_series(&p, "waterlevel", 1).unwrap();
        assert_eq!(series.len(), 5);
        assert!((series[0] - 1.1).abs() < 1e-6, "{series:?}");
        assert!(series[4] > series[0]);
        assert!(
            series.iter().any(|v| v.is_nan()),
            "dry/fill value should be NaN: {series:?}"
        );
        let static_vals = read_station_static_values(&p, "bedlevel").unwrap();
        assert_eq!(static_vals.len(), 3);
        assert!((static_vals[2] + 4.0).abs() < 1e-6);
        let glob = read_global_series(&p, "water_balance_total_volume").unwrap();
        assert_eq!(glob.len(), 5);
        assert!(glob.iter().all(|v| v.is_finite()));
        assert!(s.station("bravo").is_some());
        assert_eq!(s.station("1").unwrap().name, "bravo");
        assert!(read_station_series(&p, "waterlevel", 9).is_err());
        assert!(read_station_series(&p, "bedlevel", 0).is_err());
    }

    #[test]
    fn real_station_his_file_019_and_016() {
        let Some(p) = real_019() else {
            eprintln!("skipping real his.nc test (data not present)");
            return;
        };
        let s = inspect_station_file(&p).unwrap();
        assert_eq!(s.stations.len(), 5, "019 his.nc stations");
        assert_eq!(s.stations[0].name, "chittagong");
        assert!((s.stations[0].x - 91.747).abs() < 1e-6);
        assert!((s.stations[0].y - 22.2691).abs() < 1e-6);
        assert_eq!(s.time.as_ref().unwrap().len(), 12);
        assert_eq!(
            s.time.as_ref().unwrap().iso_utc(0).unwrap(),
            "2025-07-15T00:00:00Z"
        );
        assert_eq!(
            s.time.as_ref().unwrap().iso_utc(11).unwrap(),
            "2025-07-15T01:50:00Z"
        );
        assert_eq!(
            s.station_variables.len(),
            18,
            "{:?}",
            s.station_variables
                .iter()
                .map(|v| &v.name)
                .collect::<Vec<_>>()
        );
        assert!(s.static_variables.iter().any(|v| v.name == "bedlevel"));
        assert!(
            s.global_variables.len() >= 35,
            "global vars {}",
            s.global_variables.len()
        );
        let wl = read_station_series(&p, "waterlevel", 0).unwrap();
        assert_eq!(wl.len(), 12);
        assert!(wl.iter().any(|v| v.is_finite()));
        let bl = read_station_static_values(&p, "bedlevel").unwrap();
        assert_eq!(bl.len(), 5);
        let vol = read_global_series(&p, "water_balance_total_volume").unwrap();
        assert_eq!(vol.len(), 12);
        // 145-step variant (same station layout)
        let root = std::env::var("D3D_THESIS_DATA")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|_| {
                std::path::PathBuf::from("/mnt/Job/Extra/002 - Research - focus/003 - MSc_Thesis")
            });
        let p2 = root
            .join("016 - Tidal Model - grid changed/runs/smoke-24h-control/output/FlowFM_his.nc");
        if p2.exists() {
            let s2 = inspect_station_file(&p2).unwrap();
            assert_eq!(s2.stations.len(), 5);
            assert_eq!(s2.time.as_ref().unwrap().len(), 145);
            let series = read_station_series(&p2, "waterlevel", 0).unwrap();
            assert_eq!(series.len(), 145);
        }
        // Static UGRID grid is not a station file
        let grid = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/phase1_grid.nc");
        if grid.exists() {
            assert!(!is_station_file(&grid));
        }
    }
}
