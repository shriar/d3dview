//! Minimal netCDF metadata probe (M0 spike) covering NETCDF3_CLASSIC and NETCDF4/HDF5.

use std::collections::BTreeMap;
use std::io::Read;
use std::path::Path;

use netcdf::AttributeValue;
use serde::{Deserialize, Serialize};

use crate::types::D3dError;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DimensionMeta {
    pub name: String,
    pub len: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VariableMeta {
    pub name: String,
    pub dtype: String,
    pub dimensions: Vec<String>,
    pub attributes: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NetcdfMetadata {
    pub path: String,
    /// Container detected from magic bytes: NETCDF3_CLASSIC / NETCDF3_64BIT_OFFSET / NETCDF3_64BIT_DATA / NETCDF4/HDF5
    pub container: String,
    pub dimensions: Vec<DimensionMeta>,
    pub variables: Vec<VariableMeta>,
    pub attributes: BTreeMap<String, String>,
}

pub fn container_kind(path: &Path) -> String {
    let mut magic = [0u8; 8];
    let Ok(mut f) = std::fs::File::open(path) else {
        return "unknown".into();
    };
    let Ok(n) = f.read(&mut magic) else {
        return "unknown".into();
    };
    if n >= 4 && &magic[..4] == b"CDF\x01" {
        "NETCDF3_CLASSIC".into()
    } else if n >= 4 && &magic[..4] == b"CDF\x02" {
        "NETCDF3_64BIT_OFFSET".into()
    } else if n >= 4 && &magic[..4] == b"CDF\x05" {
        "NETCDF3_64BIT_DATA".into()
    } else if n >= 4 && &magic[..4] == b"\x89HDF" {
        "NETCDF4/HDF5".into()
    } else if n >= 4 && &magic[..3] == b"CDF" {
        "NETCDF3".into()
    } else {
        "unknown".into()
    }
}

pub fn attribute_to_string(v: &AttributeValue) -> String {
    match v {
        AttributeValue::Str(s) => s.clone(),
        AttributeValue::Strs(s) => s.join(" | "),
        AttributeValue::Uchar(x) => x.to_string(),
        AttributeValue::Uchars(x) => format!("{x:?}"),
        AttributeValue::Schar(x) => x.to_string(),
        AttributeValue::Schars(x) => format!("{x:?}"),
        AttributeValue::Ushort(x) => x.to_string(),
        AttributeValue::Ushorts(x) => format!("{x:?}"),
        AttributeValue::Short(x) => x.to_string(),
        AttributeValue::Shorts(x) => format!("{x:?}"),
        AttributeValue::Uint(x) => x.to_string(),
        AttributeValue::Uints(x) => format!("{x:?}"),
        AttributeValue::Int(x) => x.to_string(),
        AttributeValue::Ints(x) => format!("{x:?}"),
        AttributeValue::Ulonglong(x) => x.to_string(),
        AttributeValue::Ulonglongs(x) => format!("{x:?}"),
        AttributeValue::Longlong(x) => x.to_string(),
        AttributeValue::Longlongs(x) => format!("{x:?}"),
        AttributeValue::Float(x) => x.to_string(),
        AttributeValue::Floats(x) => format!("{x:?}"),
        AttributeValue::Double(x) => x.to_string(),
        AttributeValue::Doubles(x) => format!("{x:?}"),
    }
}

/// Reads dimensions, variables (types, dims) and attributes from either netCDF3 or netCDF4/HDF5.
pub fn probe_netcdf(path: &Path) -> Result<NetcdfMetadata, D3dError> {
    if !path.exists() {
        return Err(D3dError::Corrupt(format!(
            "file not found: {}",
            path.display()
        )));
    }
    let container = container_kind(path);
    let file = netcdf::open(path)?;

    let dimensions = file
        .dimensions()
        .map(|d| DimensionMeta {
            name: d.name(),
            len: d.len(),
        })
        .collect();

    let mut variables = Vec::new();
    for var in file.variables() {
        let mut attributes = BTreeMap::new();
        for attr in var.attributes() {
            if let Ok(v) = attr.value() {
                attributes.insert(attr.name().to_string(), attribute_to_string(&v));
            }
        }
        variables.push(VariableMeta {
            dimensions: var.dimensions().iter().map(|d| d.name()).collect(),
            dtype: format!("{:?}", var.vartype()),
            name: var.name(),
            attributes,
        });
    }

    let mut attributes = BTreeMap::new();
    for attr in file.attributes() {
        if let Ok(v) = attr.value() {
            attributes.insert(attr.name().to_string(), attribute_to_string(&v));
        }
    }

    Ok(NetcdfMetadata {
        path: path.display().to_string(),
        container,
        dimensions,
        variables,
        attributes,
    })
}
