//! Attribute-driven UGRID NetCDF reader (netCDF3 + netCDF4/HDF5) for D-Flow FM grids.

use std::collections::{BTreeMap, HashSet};
use std::path::Path;

use crate::crs::{Crs, crs_from_attributes};
use crate::mesh::{Bbox, DatasetInfo, Mesh, MeshMetadata, VariableClass, VariableInfo};
use crate::netcdf_probe::{DimensionMeta, attribute_to_string, container_kind};
use crate::progress::ReadOptions;
use crate::types::D3dError;

fn var_attrs(var: &netcdf::Variable<'_>) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    for a in var.attributes() {
        if let Ok(v) = a.value() {
            out.insert(a.name().to_string(), attribute_to_string(&v));
        }
    }
    out
}

fn file_attrs(file: &netcdf::File) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    for a in file.attributes() {
        if let Ok(v) = a.value() {
            out.insert(a.name().to_string(), attribute_to_string(&v));
        }
    }
    out
}

fn attr_f64(attrs: &BTreeMap<String, String>, key: &str) -> Option<f64> {
    attrs.get(key).and_then(|s| s.trim().parse::<f64>().ok())
}

fn attr_i64(attrs: &BTreeMap<String, String>, key: &str) -> Option<i64> {
    attrs.get(key).and_then(|s| s.trim().parse::<i64>().ok())
}

fn is_fill(raw: f64, fill: Option<f64>) -> bool {
    fill.is_some_and(|f| raw == f)
}

struct Discovery {
    mesh_variable: String,
    node_x: String,
    node_y: String,
    node_z: Option<String>,
    face_nodes: String,
    edge_nodes: Option<String>,
    crs: Crs,
}

fn grid_mapping_name_from_var(var: &netcdf::Variable<'_>) -> Option<String> {
    let attrs = var_attrs(var);
    attrs
        .get("grid_mapping")
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .or_else(|| {
            if attrs.contains_key("crs_wkt")
                || attrs.contains_key("grid_mapping_name")
                || attrs.contains_key("epsg")
                || attrs.contains_key("EPSG_code")
                || attrs.contains_key("spatial_ref")
            {
                Some(var.name())
            } else {
                None
            }
        })
}

fn discover(file: &netcdf::File) -> Result<Discovery, D3dError> {
    // 1. Find the mesh topology variable by cf_role, fallback to `mesh2d`.
    let mut mesh_variable = String::new();
    let mut mesh_attrs = BTreeMap::new();
    if let Some(v) = file
        .variables()
        .find(|v| var_attrs(v).get("cf_role").map(String::as_str) == Some("mesh_topology"))
    {
        mesh_variable = v.name();
        mesh_attrs = var_attrs(&v);
    } else if let Some(v) = file.variable("mesh2d") {
        mesh_variable = v.name();
        mesh_attrs = var_attrs(&v);
    }
    if mesh_variable.is_empty() {
        return Err(D3dError::MissingMeshTopology(
            "no variable with cf_role=mesh_topology (and no `mesh2d` variable)".into(),
        ));
    }
    let prefix = mesh_variable.clone();

    // 2. Node coordinate variable names.
    let mut node_x: Option<String> = None;
    let mut node_y: Option<String> = None;
    if let Some(nc) = mesh_attrs.get("node_coordinates") {
        let names: Vec<&str> = nc.split_whitespace().collect();
        if names.len() >= 2 {
            node_x = Some(names[0].to_string());
            node_y = Some(names[1].to_string());
        }
    }
    if node_x.is_none() || node_y.is_none() {
        for v in file.variables() {
            let a = var_attrs(&v);
            let sn = a.get("standard_name").map(String::as_str).unwrap_or("");
            if node_x.is_none() && sn == "longitude" {
                node_x = Some(v.name());
            } else if node_y.is_none() && sn == "latitude" {
                node_y = Some(v.name());
            }
        }
    }
    let node_x = node_x.unwrap_or_else(|| format!("{prefix}_node_x"));
    let node_y = node_y.unwrap_or_else(|| format!("{prefix}_node_y"));
    if file.variable(&node_x).is_none() || file.variable(&node_y).is_none() {
        return Err(D3dError::MissingMeshTopology(format!(
            "node coordinate variables `{node_x}`/`{node_y}` not found"
        )));
    }

    // 3. Face / edge connectivity.
    let face_nodes = mesh_attrs
        .get("face_node_connectivity")
        .cloned()
        .unwrap_or_else(|| format!("{prefix}_face_nodes"));
    if file.variable(&face_nodes).is_none() {
        return Err(D3dError::MissingMeshTopology(format!(
            "face_node_connectivity variable `{face_nodes}` not found"
        )));
    }
    let edge_nodes = mesh_attrs
        .get("edge_node_connectivity")
        .cloned()
        .filter(|name| file.variable(name).is_some())
        .or_else(|| {
            let candidate = format!("{prefix}_edge_nodes");
            if file.variable(&candidate).is_some() {
                Some(candidate)
            } else {
                None
            }
        });

    // 4. Optional node z.
    let mut node_z = {
        let candidate = format!("{prefix}_node_z");
        if file.variable(&candidate).is_some() {
            Some(candidate)
        } else {
            None
        }
    };
    if node_z.is_none() {
        for v in file.variables() {
            let a = var_attrs(&v);
            let sn = a.get("standard_name").map(String::as_str).unwrap_or("");
            if (sn == "altitude" && v.name().contains("node"))
                || (v.name().ends_with("_node_z") && v.dimensions().len() == 1)
            {
                node_z = Some(v.name());
                break;
            }
        }
    }

    // 5. CRS: referenced grid-mapping variable attributes + node units fallback.
    let mut gm_attrs = BTreeMap::new();
    let mut gm_name: Option<String> = None;
    for name in [
        Some(&node_x),
        Some(&node_y),
        Some(&face_nodes),
        edge_nodes.as_ref(),
        node_z.as_ref(),
    ]
    .into_iter()
    .flatten()
    {
        if let Some(v) = file.variable(name)
            && let Some(gm) = grid_mapping_name_from_var(&v)
        {
            gm_name = Some(gm);
            break;
        }
    }
    if gm_name.is_none() {
        for v in file.variables() {
            let name = v.name();
            if name == mesh_variable {
                continue;
            }
            let a = var_attrs(&v);
            if a.contains_key("crs_wkt")
                || a.contains_key("grid_mapping_name")
                || a.contains_key("epsg")
                || a.contains_key("EPSG_code")
                || a.contains_key("spatial_ref")
            {
                gm_name = Some(name);
                break;
            }
        }
    }
    if let Some(gm) = &gm_name {
        let gm_first = gm.split([':', ' ', ',']).next().unwrap_or(gm);
        if let Some(v) = file.variable(gm_first) {
            gm_attrs = var_attrs(&v);
        }
    }
    let x_attrs = file
        .variable(&node_x)
        .map(|v| var_attrs(&v))
        .unwrap_or_default();
    let y_attrs = file
        .variable(&node_y)
        .map(|v| var_attrs(&v))
        .unwrap_or_default();
    let crs = crs_from_attributes(
        &gm_attrs,
        x_attrs.get("units").map(String::as_str),
        y_attrs.get("units").map(String::as_str),
        x_attrs.get("standard_name").map(String::as_str),
        y_attrs.get("standard_name").map(String::as_str),
    );

    Ok(Discovery {
        mesh_variable,
        node_x,
        node_y,
        node_z,
        face_nodes,
        edge_nodes,
        crs,
    })
}

struct VarData {
    values: Vec<f64>,
    dims: Vec<usize>,
    attrs: BTreeMap<String, String>,
}

fn read_var_f64(file: &netcdf::File, name: &str) -> Result<VarData, D3dError> {
    let var = file
        .variable(name)
        .ok_or_else(|| D3dError::MissingMeshTopology(format!("variable `{name}` not found")))?;
    let dims: Vec<usize> = var.dimensions().iter().map(|d| d.len()).collect();
    let attrs = var_attrs(&var);
    let values: Vec<f64> = var.get_values::<f64, _>(..)?;
    Ok(VarData {
        values,
        dims,
        attrs,
    })
}

fn derive_edges(face_offsets: &[u32], face_nodes: &[u32]) -> Vec<[u32; 2]> {
    let mut seen: HashSet<u64> = HashSet::new();
    let mut edges = Vec::new();
    for f in 0..face_offsets.len().saturating_sub(1) {
        let a = face_offsets[f] as usize;
        let b = face_offsets[f + 1] as usize;
        let corners = &face_nodes[a..b];
        let m = corners.len();
        for i in 0..m {
            let n0 = corners[i];
            let n1 = corners[(i + 1) % m];
            if n0 == n1 {
                continue;
            }
            let (lo, hi) = if n0 < n1 { (n0, n1) } else { (n1, n0) };
            let key = ((lo as u64) << 32) | hi as u64;
            if seen.insert(key) {
                edges.push([lo, hi]);
            }
        }
    }
    edges
}

/// Reads a UGRID grid into the canonical `Mesh` model. Selective reads only:
/// topology, node x/y/z, attributes. Aux/bounds arrays are never read here.
pub fn read_ugrid(path: &Path, opts: &ReadOptions) -> Result<Mesh, D3dError> {
    opts.check_cancel()?;
    opts.emit("open", 0.0);
    if !path.exists() {
        return Err(D3dError::Corrupt(format!(
            "file not found: {}",
            path.display()
        )));
    }
    let container = container_kind(path);
    let file = netcdf::open(path)?;
    opts.check_cancel()?;
    opts.emit("discover", 0.03);
    let d = discover(&file)?;

    // --- nodes ---
    opts.check_cancel()?;
    opts.emit("nodes", 0.08);
    let nx = read_var_f64(&file, &d.node_x)?;
    let ny = read_var_f64(&file, &d.node_y)?;
    if nx.values.len() != ny.values.len() || nx.values.is_empty() {
        return Err(D3dError::Corrupt(
            "node x/y coordinate arrays differ in length or are empty".into(),
        ));
    }
    if nx.dims.len() != 1 || ny.dims.len() != 1 {
        return Err(D3dError::UnsupportedFormat(
            "node coordinate variables must be 1-D".into(),
        ));
    }
    let node_count = nx.values.len();
    let fill_x = attr_f64(&nx.attrs, "_FillValue");
    let fill_y = attr_f64(&ny.attrs, "_FillValue");
    let mut node_xy = Vec::with_capacity(node_count);
    let (mut min_x, mut max_x, mut min_y, mut max_y) = (
        f64::INFINITY,
        f64::NEG_INFINITY,
        f64::INFINITY,
        f64::NEG_INFINITY,
    );
    for i in 0..node_count {
        let x = nx.values[i];
        let y = ny.values[i];
        if !x.is_finite() || !y.is_finite() || is_fill(x, fill_x) || is_fill(y, fill_y) {
            return Err(D3dError::Corrupt(format!(
                "node {i} has a missing/invalid coordinate ({x}, {y})"
            )));
        }
        min_x = min_x.min(x);
        max_x = max_x.max(x);
        min_y = min_y.min(y);
        max_y = max_y.max(y);
        node_xy.push([x, y]);
    }
    let bbox = Bbox {
        min_x,
        max_x,
        min_y,
        max_y,
    };

    // --- node z (optional) ---
    opts.check_cancel()?;
    let mut node_z = None;
    let mut node_z_missing = 0usize;
    if let Some(zname) = &d.node_z {
        opts.emit("node_z", 0.12);
        let zv = read_var_f64(&file, zname)?;
        if zv.values.len() != node_count {
            return Err(D3dError::Corrupt(format!(
                "node z variable `{zname}` has {} values for {node_count} nodes",
                zv.values.len()
            )));
        }
        let fill_z = attr_f64(&zv.attrs, "_FillValue");
        let mut values = Vec::with_capacity(node_count);
        for raw in zv.values {
            if !raw.is_finite() || is_fill(raw, fill_z) {
                node_z_missing += 1;
                values.push(f64::NAN);
            } else {
                values.push(raw);
            }
        }
        node_z = Some(values);
    }

    // --- faces (CSR) ---
    opts.check_cancel()?;
    opts.emit("faces", 0.15);
    let fv = read_var_f64(&file, &d.face_nodes)?;
    if fv.dims.len() != 2 {
        return Err(D3dError::UnsupportedFormat(format!(
            "face_node_connectivity must be 2-D, got dims {:?}",
            fv.dims
        )));
    }
    let (n_faces, n_max) = (fv.dims[0], fv.dims[1]);
    if n_faces == 0 || n_max == 0 || fv.values.len() != n_faces * n_max {
        return Err(D3dError::Corrupt(
            "face_node_connectivity has inconsistent shape".into(),
        ));
    }
    let f_start = attr_i64(&fv.attrs, "start_index").unwrap_or(0);
    let f_fill = attr_f64(&fv.attrs, "_FillValue");
    let mut face_offsets: Vec<u32> = Vec::with_capacity(n_faces + 1);
    let mut face_nodes: Vec<u32> = Vec::with_capacity(n_faces * 4);
    face_offsets.push(0);
    for f in 0..n_faces {
        opts.check_periodic(f, 16_384)?;
        if f.is_multiple_of(100_000) {
            let frac = 0.15 + 0.40 * (f as f32 / n_faces as f32);
            opts.emit("faces", frac);
        }
        let row = &fv.values[f * n_max..(f + 1) * n_max];
        let mut corners: Vec<u32> = Vec::with_capacity(n_max.min(8));
        for &raw in row {
            if !raw.is_finite() || is_fill(raw, f_fill) {
                continue;
            }
            if raw.fract() != 0.0 {
                return Err(D3dError::Corrupt(format!(
                    "face {f} has non-integer node index {raw}"
                )));
            }
            let idx = raw as i64 - f_start;
            if idx < 0 || idx as usize >= node_count {
                // Out-of-range indices are treated as missing (UGRID ragged padding).
                continue;
            }
            corners.push(idx as u32);
        }
        if corners.len() < 3 {
            return Err(D3dError::Corrupt(format!(
                "face {f} has fewer than 3 valid corner nodes"
            )));
        }
        face_nodes.extend_from_slice(&corners);
        face_offsets.push(face_nodes.len() as u32);
    }
    opts.emit("faces", 0.55);

    // --- edges ---
    opts.check_cancel()?;
    opts.emit("edges", 0.58);
    let edges: Vec<[u32; 2]> = if let Some(ename) = &d.edge_nodes {
        let ev = read_var_f64(&file, ename)?;
        if ev.dims.len() != 2 || ev.dims[1] != 2 || ev.values.len() != ev.dims[0] * 2 {
            return Err(D3dError::Corrupt(format!(
                "edge_node_connectivity `{ename}` must be (nEdges, 2)"
            )));
        }
        let e_start = attr_i64(&ev.attrs, "start_index").unwrap_or(0);
        let e_fill = attr_f64(&ev.attrs, "_FillValue");
        let n_edges = ev.dims[0];
        let mut out = Vec::with_capacity(n_edges);
        for e in 0..n_edges {
            opts.check_periodic(e, 16_384)?;
            if e.is_multiple_of(200_000) {
                let frac = 0.58 + 0.17 * (e as f32 / n_edges.max(1) as f32);
                opts.emit("edges", frac);
            }
            let a = ev.values[e * 2];
            let b = ev.values[e * 2 + 1];
            if !a.is_finite() || !b.is_finite() || is_fill(a, e_fill) || is_fill(b, e_fill) {
                continue; // missing edge row
            }
            if a.fract() != 0.0 || b.fract() != 0.0 {
                return Err(D3dError::Corrupt(format!(
                    "edge {e} has non-integer node index ({a}, {b})"
                )));
            }
            let ia = a as i64 - e_start;
            let ib = b as i64 - e_start;
            if ia < 0 || ib < 0 || ia as usize >= node_count || ib as usize >= node_count {
                return Err(D3dError::Corrupt(format!(
                    "edge {e} references an out-of-range node ({ia}, {ib})"
                )));
            }
            if ia == ib {
                return Err(D3dError::Corrupt(format!(
                    "edge {e} connects node {ia} to itself"
                )));
            }
            out.push([ia as u32, ib as u32]);
        }
        out
    } else {
        opts.emit("edges", 0.70);
        derive_edges(&face_offsets, &face_nodes)
    };

    // --- metadata / attributes ---
    opts.check_cancel()?;
    opts.emit("attributes", 0.80);
    let globals = file_attrs(&file);
    let metadata = MeshMetadata {
        source: globals.get("source").cloned(),
        title: globals.get("title").cloned(),
        conventions: globals.get("Conventions").cloned(),
        history: globals.get("history").cloned(),
        container,
        mesh_variable: d.mesh_variable.clone(),
        global_attributes: globals,
    };
    opts.emit("done", 1.0);
    Ok(Mesh {
        node_xy,
        node_z,
        node_z_missing,
        face_offsets,
        face_nodes,
        edges,
        bbox,
        crs: d.crs,
        metadata,
        time_axis: None,
    })
}

/// Metadata-only reader (no data arrays read) with UGRID variable classification.
pub fn inspect_dataset(path: &Path) -> Result<DatasetInfo, D3dError> {
    if !path.exists() {
        return Err(D3dError::Corrupt(format!(
            "file not found: {}",
            path.display()
        )));
    }
    let container = container_kind(path);
    let file = netcdf::open(path)?;
    let d = discover(&file)?;
    let globals = file_attrs(&file);
    let dim_names: HashSet<String> = file.dimensions().map(|d| d.name()).collect();
    let dimensions: Vec<DimensionMeta> = file
        .dimensions()
        .map(|dim| DimensionMeta {
            name: dim.name(),
            len: dim.len(),
        })
        .collect();

    // Variables referenced as grid mapping (plus any CRS-attribute variables).
    let mut grid_mapping_names: HashSet<String> = HashSet::new();
    for name in [&d.node_x, &d.node_y, &d.face_nodes, &d.mesh_variable] {
        if let Some(v) = file.variable(name)
            && let Some(gm) = grid_mapping_name_from_var(&v)
        {
            grid_mapping_names.insert(gm.split([':', ' ', ',']).next().unwrap_or(&gm).to_string());
        }
    }

    let mut variables = Vec::new();
    for v in file.variables() {
        let name = v.name();
        let attrs = var_attrs(&v);
        let dims: Vec<String> = v.dimensions().iter().map(|dim| dim.name()).collect();
        let dtype = format!("{:?}", v.vartype());
        let looks_like_crs = attrs.contains_key("crs_wkt")
            || attrs.contains_key("grid_mapping_name")
            || attrs.contains_key("epsg")
            || attrs.contains_key("EPSG_code")
            || attrs.contains_key("spatial_ref");
        let classification = if grid_mapping_names.contains(&name) || looks_like_crs {
            VariableClass::GridMapping
        } else if name.ends_with("_bnd")
            || ["_edge_faces", "_face_x", "_face_y", "_edge_x", "_edge_y"]
                .iter()
                .any(|suffix| name.ends_with(suffix))
        {
            VariableClass::Aux
        } else if name == d.mesh_variable
            || (dim_names.contains(&name) && !attrs.contains_key("cf_role"))
        {
            VariableClass::Index
        } else {
            VariableClass::Data
        };
        variables.push(VariableInfo {
            name,
            dtype,
            dimensions: dims,
            classification,
            attributes: attrs,
        });
    }
    Ok(DatasetInfo {
        path: path.display().to_string(),
        container,
        dimensions,
        variables,
        global_attributes: globals,
        crs: d.crs,
        mesh_variable: d.mesh_variable,
        node_x_variable: d.node_x,
        node_y_variable: d.node_y,
        face_nodes_variable: d.face_nodes,
        edge_nodes_variable: d.edge_nodes,
        node_z_variable: d.node_z,
    })
}

/// Reads an arbitrary numeric variable as f64, converting fill/non-finite values to NaN.
pub fn read_variable_f64(path: &Path, name: &str) -> Result<Vec<f64>, D3dError> {
    if !path.exists() {
        return Err(D3dError::Corrupt(format!(
            "file not found: {}",
            path.display()
        )));
    }
    let file = netcdf::open(path)?;
    let v = read_var_f64(&file, name)?;
    if v.dims.len() > 1 {
        return Err(D3dError::UnsupportedFormat(format!(
            "variable `{name}` is not a 1-D scalar column (dims {:?})",
            v.dims
        )));
    }
    let fill = attr_f64(&v.attrs, "_FillValue");
    Ok(v.values
        .into_iter()
        .map(|raw| {
            if raw.is_finite() && !is_fill(raw, fill) {
                raw
            } else {
                f64::NAN
            }
        })
        .collect())
}

/// Metadata-only discovery of node counts + bbox (reads only node x/y arrays).
pub fn read_node_bbox(path: &Path) -> Result<(usize, Bbox), D3dError> {
    if !path.exists() {
        return Err(D3dError::Corrupt(format!(
            "file not found: {}",
            path.display()
        )));
    }
    let file = netcdf::open(path)?;
    let d = discover(&file)?;
    let nx = read_var_f64(&file, &d.node_x)?;
    let ny = read_var_f64(&file, &d.node_y)?;
    if nx.values.len() != ny.values.len() || nx.values.is_empty() {
        return Err(D3dError::Corrupt("node coordinates invalid".into()));
    }
    let (mut min_x, mut max_x, mut min_y, mut max_y) = (
        f64::INFINITY,
        f64::NEG_INFINITY,
        f64::INFINITY,
        f64::NEG_INFINITY,
    );
    for i in 0..nx.values.len() {
        let (x, y) = (nx.values[i], ny.values[i]);
        if !x.is_finite() || !y.is_finite() {
            return Err(D3dError::Corrupt(format!(
                "node {i} has non-finite coordinate"
            )));
        }
        min_x = min_x.min(x);
        max_x = max_x.max(x);
        min_y = min_y.min(y);
        max_y = max_y.max(y);
    }
    Ok((
        nx.values.len(),
        Bbox {
            min_x,
            max_x,
            min_y,
            max_y,
        },
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn derived_edges_deduplicates_and_skips_self_loops() {
        // two triangles sharing edge 1-2 plus one degenerate repeated corner
        let offsets = vec![0, 3, 6, 9];
        let nodes = vec![0, 1, 2, 1, 3, 2, 0, 0, 1];
        let edges = derive_edges(&offsets, &nodes);
        let mut pairs: Vec<[u32; 2]> = edges.clone();
        pairs.sort();
        // triangle 1: (0,1),(1,2),(2,0); triangle 2: (1,3),(3,2),(2,1 duplicate); degenerate: (0,1 dup),(1,0 dup)
        assert_eq!(pairs, vec![[0, 1], [0, 2], [1, 2], [1, 3], [2, 3]]);
    }
}
