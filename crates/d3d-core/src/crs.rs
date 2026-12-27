//! Coordinate reference system detection from CF/UGRID attributes.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Crs {
    Geographic {
        epsg: Option<u32>,
        wkt: Option<String>,
    },
    Projected {
        epsg: Option<u32>,
        units: String,
    },
    Unknown,
}

impl Crs {
    pub fn is_geographic(&self) -> bool {
        matches!(self, Crs::Geographic { .. })
    }

    pub fn epsg(&self) -> Option<u32> {
        match self {
            Crs::Geographic { epsg, .. } | Crs::Projected { epsg, .. } => *epsg,
            Crs::Unknown => None,
        }
    }

    pub fn label(&self) -> String {
        match self {
            Crs::Geographic { epsg, .. } => match epsg {
                Some(e) => format!("EPSG:{e} (geographic)"),
                None => "geographic".to_string(),
            },
            Crs::Projected { epsg, units } => match epsg {
                Some(e) => format!("EPSG:{e} (projected, {units})"),
                None => format!("projected ({units})"),
            },
            Crs::Unknown => "unknown".to_string(),
        }
    }
}

fn find_epsg_in_text(text: &str) -> Option<u32> {
    for pat in ["EPSG\",", "EPSG\":", "EPSG:", "EPSG,"] {
        if let Some(i) = text.find(pat) {
            let rest = &text[i + pat.len()..];
            let digits: String = rest
                .trim_start_matches([' ', '"', '\\'])
                .chars()
                .take_while(|c| c.is_ascii_digit())
                .collect();
            if let Ok(n) = digits.parse::<u32>() {
                return Some(n);
            }
        }
    }
    None
}

fn parse_epsg(attrs: &BTreeMap<String, String>) -> Option<u32> {
    for key in ["epsg", "EPSG", "epsg_code", "EPSG_code"] {
        if let Some(v) = attrs.get(key) {
            let cleaned = v.trim().trim_start_matches("EPSG:").trim();
            if let Ok(n) = cleaned.parse::<u32>()
                && n != 0
                && n != 2_147_483_647
            {
                return Some(n);
            }
        }
    }
    for key in ["spatial_ref", "crs_wkt", "wkt"] {
        if let Some(v) = attrs.get(key)
            && let Some(n) = find_epsg_in_text(v)
        {
            return Some(n);
        }
    }
    None
}

/// Combines grid-mapping variable attributes with node coordinate `units` /
/// `standard_name` fallbacks. Axis order is always x = longitude/easting, y = latitude/northing.
pub fn crs_from_attributes(
    mapping_attrs: &BTreeMap<String, String>,
    x_units: Option<&str>,
    y_units: Option<&str>,
    x_standard_name: Option<&str>,
    y_standard_name: Option<&str>,
) -> Crs {
    let epsg = parse_epsg(mapping_attrs);
    let wkt = mapping_attrs
        .get("crs_wkt")
        .or_else(|| mapping_attrs.get("spatial_ref"))
        .cloned();
    let gm_name = mapping_attrs
        .get("grid_mapping_name")
        .map(|s| s.to_ascii_lowercase());

    let units_hint = format!(
        "{} {}",
        x_units.unwrap_or("").to_ascii_lowercase(),
        y_units.unwrap_or("").to_ascii_lowercase()
    );
    let std_hint = format!(
        "{} {}",
        x_standard_name.unwrap_or("").to_ascii_lowercase(),
        y_standard_name.unwrap_or("").to_ascii_lowercase()
    );
    let geographic_hint = units_hint.contains("degree")
        || std_hint.contains("longitude")
        || std_hint.contains("latitude")
        || epsg == Some(4326)
        || epsg == Some(4269);
    let projected_hint = units_hint.contains("metre")
        || units_hint.contains("meter")
        || units_hint.contains(" m")
        || units_hint.ends_with('m')
        || std_hint.contains("easting")
        || std_hint.contains("northing")
        || std_hint.contains("projection");

    match gm_name.as_deref() {
        Some(n)
            if n.contains("latitude_longitude") || n.contains("latlon") || n == "geographic" =>
        {
            Crs::Geographic { epsg, wkt }
        }
        Some(n) if !n.is_empty() => Crs::Projected {
            epsg,
            units: "m".to_string(),
        },
        _ => {
            if geographic_hint {
                Crs::Geographic { epsg, wkt }
            } else if projected_hint {
                Crs::Projected {
                    epsg,
                    units: "m".to_string(),
                }
            } else {
                Crs::Unknown
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn geographic_from_wkt_and_units() {
        let mut attrs = BTreeMap::new();
        attrs.insert(
            "crs_wkt".to_string(),
            "GEOGCS[\"WGS 84\", ... ID[\"EPSG\",4326]]".into(),
        );
        attrs.insert("grid_mapping_name".to_string(), "latitude_longitude".into());
        let crs = crs_from_attributes(&attrs, None, None, None, None);
        assert_eq!(
            crs,
            Crs::Geographic {
                epsg: Some(4326),
                wkt: attrs.get("crs_wkt").cloned()
            }
        );
        assert!(crs.is_geographic());
    }

    #[test]
    fn geographic_from_units_only() {
        let attrs = BTreeMap::new();
        let crs = crs_from_attributes(
            &attrs,
            Some("degrees_east"),
            Some("degrees_north"),
            None,
            None,
        );
        assert!(matches!(crs, Crs::Geographic { epsg: None, .. }));
    }

    #[test]
    fn projected_from_mapping_name() {
        let mut attrs = BTreeMap::new();
        attrs.insert("grid_mapping_name".into(), "transverse_mercator".into());
        attrs.insert("epsg".into(), "32646".into());
        let crs = crs_from_attributes(&attrs, Some("m"), Some("m"), None, None);
        assert_eq!(
            crs,
            Crs::Projected {
                epsg: Some(32646),
                units: "m".into()
            }
        );
    }

    #[test]
    fn unknown_without_hints() {
        assert_eq!(
            crs_from_attributes(&BTreeMap::new(), None, None, None, None),
            Crs::Unknown
        );
    }
}
