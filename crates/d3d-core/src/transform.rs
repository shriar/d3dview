//! Basic CRS transforms for mixing Phase 2 layers without external PROJ:
//! WGS84 geographic (EPSG:4326), Web Mercator (EPSG:3857) and UTM zones 1–60
//! north/south (EPSG:326xx / EPSG:327xx), WGS84 ellipsoid.
//!
//! Used by the GUI workspace to reproject incoming meshes/overlays into the workspace CRS
//! (Phase 1 refused mixed CRS; Phase 2 supports the common Delft3D grid CRSs). Unsupported CRS
//! pairs return a clear `UnsupportedFormat` error so the GUI keeps its friendly refusal dialog.

use crate::crs::Crs;
use crate::types::D3dError;

const WGS84_A: f64 = 6378137.0;
const WGS84_F: f64 = 1.0 / 298.257223563;
const UTM_K0: f64 = 0.9996;

/// A CRS supported by the built-in transforms.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BasicCrs {
    Wgs84,
    WebMercator,
    Utm { zone: u8, north: bool },
}

impl BasicCrs {
    pub fn label(self) -> String {
        match self {
            Self::Wgs84 => "EPSG:4326 (WGS84)".into(),
            Self::WebMercator => "EPSG:3857 (Web Mercator)".into(),
            Self::Utm { zone, north } => format!(
                "EPSG:{} (WGS84 / UTM {}{})",
                if north {
                    32600 + zone as u32
                } else {
                    32700 + zone as u32
                },
                zone,
                if north { 'N' } else { 'S' }
            ),
        }
    }
}

/// Maps a [`Crs`] to a [`BasicCrs`] if the built-in transform knows how to handle it.
pub fn basic_crs(crs: &Crs) -> Option<BasicCrs> {
    match crs {
        Crs::Geographic { epsg, .. } => match epsg {
            None | Some(4326) => Some(BasicCrs::Wgs84),
            _ => None,
        },
        Crs::Projected { epsg, .. } => {
            let code = (*epsg)?;
            match code {
                3857 => Some(BasicCrs::WebMercator),
                32601..=32660 => Some(BasicCrs::Utm {
                    zone: (code - 32600) as u8,
                    north: true,
                }),
                32701..=32760 => Some(BasicCrs::Utm {
                    zone: (code - 32700) as u8,
                    north: false,
                }),
                _ => None,
            }
        }
        Crs::Unknown => None,
    }
}

/// True when both CRSs are equal-supported or can be transformed by [`transform_point`].
pub fn can_transform(from: &Crs, to: &Crs) -> bool {
    if crs_same(from, to) {
        return true;
    }
    basic_crs(from).is_some() && basic_crs(to).is_some()
}

fn crs_same(a: &Crs, b: &Crs) -> bool {
    if matches!(a, Crs::Unknown) || matches!(b, Crs::Unknown) {
        return matches!(a, Crs::Unknown) && matches!(b, Crs::Unknown);
    }
    a.is_geographic() == b.is_geographic() && a.epsg() == b.epsg()
}

/// Transforms one point from `from` to `to`. Identity when the CRSs are equivalent.
pub fn transform_point(from: &Crs, to: &Crs, x: f64, y: f64) -> Result<[f64; 2], D3dError> {
    if crs_same(from, to) {
        return Ok([x, y]);
    }
    let a = basic_crs(from).ok_or_else(|| {
        D3dError::UnsupportedFormat(format!(
            "CRS reprojection not supported for {} (supported: EPSG:4326, 3857, UTM 326xx/327xx)",
            from.label()
        ))
    })?;
    let b = basic_crs(to).ok_or_else(|| {
        D3dError::UnsupportedFormat(format!(
            "CRS reprojection not supported for {} (supported: EPSG:4326, 3857, UTM 326xx/327xx)",
            to.label()
        ))
    })?;
    // Convert source -> WGS84 lon/lat, then lon/lat -> target.
    let lonlat = match a {
        BasicCrs::Wgs84 => [x, y],
        BasicCrs::WebMercator => web_mercator_to_lonlat(x, y),
        BasicCrs::Utm { zone, north } => utm_to_lonlat(x, y, zone, north),
    };
    let out = match b {
        BasicCrs::Wgs84 => lonlat,
        BasicCrs::WebMercator => lonlat_to_web_mercator(lonlat[0], lonlat[1]),
        BasicCrs::Utm { zone, north } => lonlat_to_utm(lonlat[0], lonlat[1], zone, north),
    };
    if out[0].is_finite() && out[1].is_finite() {
        Ok(out)
    } else {
        Err(D3dError::Validation(format!(
            "CRS transform produced non-finite coordinate from {} to {}",
            from.label(),
            to.label()
        )))
    }
}

fn lonlat_to_web_mercator(lon: f64, lat: f64) -> [f64; 2] {
    let lat = lat.clamp(-85.05112878, 85.05112878).to_radians();
    [
        WGS84_A * lon.to_radians(),
        WGS84_A * (std::f64::consts::FRAC_PI_4 + lat / 2.0).tan().ln(),
    ]
}

fn web_mercator_to_lonlat(x: f64, y: f64) -> [f64; 2] {
    [
        (x / WGS84_A).to_degrees(),
        (2.0 * (y / WGS84_A).exp().atan() - std::f64::consts::FRAC_PI_2).to_degrees(),
    ]
}

/// UTM central meridian longitude (degrees) for zone 1..=60.
fn utm_central_meridian(zone: u8) -> f64 {
    (zone as f64 - 1.0) * 6.0 - 180.0 + 3.0
}

fn lonlat_to_utm(lon: f64, lat: f64, zone: u8, north: bool) -> [f64; 2] {
    let e2 = WGS84_F * (2.0 - WGS84_F);
    let ep2 = e2 / (1.0 - e2);
    let lat_r = lat.to_radians();
    let lon_r = lon.to_radians();
    let cm = utm_central_meridian(zone).to_radians();
    let sin_lat = lat_r.sin();
    let cos_lat = lat_r.cos();
    let tan_lat = lat_r.tan();
    let n = WGS84_A / (1.0 - e2 * sin_lat * sin_lat).sqrt();
    let t = tan_lat * tan_lat;
    let c = ep2 * cos_lat * cos_lat;
    let a = cos_lat * (lon_r - cm);
    let m = WGS84_A
        * ((1.0 - e2 / 4.0 - 3.0 * e2 * e2 / 64.0 - 5.0 * e2 * e2 * e2 / 256.0) * lat_r
            - (3.0 * e2 / 8.0 + 3.0 * e2 * e2 / 32.0 + 45.0 * e2 * e2 * e2 / 1024.0)
                * (2.0 * lat_r).sin()
            + (15.0 * e2 * e2 / 256.0 + 45.0 * e2 * e2 * e2 / 1024.0) * (4.0 * lat_r).sin()
            - (35.0 * e2 * e2 * e2 / 3072.0) * (6.0 * lat_r).sin());
    let easting = UTM_K0
        * n
        * (a + (1.0 - t + c) * a.powi(3) / 6.0
            + (5.0 - 18.0 * t + t * t + 72.0 * c - 58.0 * ep2) * a.powi(5) / 120.0)
        + 500_000.0;
    let mut northing = UTM_K0
        * (m + n
            * tan_lat
            * (a * a / 2.0
                + (5.0 - t + 9.0 * c + 4.0 * c * c) * a.powi(4) / 24.0
                + (61.0 - 58.0 * t + t * t + 600.0 * c - 330.0 * ep2) * a.powi(6) / 720.0));
    if !north {
        northing += 10_000_000.0;
    }
    [easting, northing]
}

fn utm_to_lonlat(easting: f64, northing: f64, zone: u8, north: bool) -> [f64; 2] {
    let e2 = WGS84_F * (2.0 - WGS84_F);
    let ep2 = e2 / (1.0 - e2);
    let e1 = (1.0 - (1.0 - e2).sqrt()) / (1.0 + (1.0 - e2).sqrt());
    let x = easting - 500_000.0;
    let y = if north {
        northing
    } else {
        northing - 10_000_000.0
    };
    let m = y / UTM_K0;
    let mu = m / (WGS84_A * (1.0 - e2 / 4.0 - 3.0 * e2 * e2 / 64.0 - 5.0 * e2 * e2 * e2 / 256.0));
    let phi1 = mu
        + (3.0 * e1 / 2.0 - 27.0 * e1.powi(3) / 32.0) * (2.0 * mu).sin()
        + (21.0 * e1 * e1 / 16.0 - 55.0 * e1.powi(4) / 32.0) * (4.0 * mu).sin()
        + (151.0 * e1.powi(3) / 96.0) * (6.0 * mu).sin()
        + (1097.0 * e1.powi(4) / 512.0) * (8.0 * mu).sin();
    let sin1 = phi1.sin();
    let cos1 = phi1.cos();
    let tan1 = phi1.tan();
    let c1 = ep2 * cos1 * cos1;
    let t1 = tan1 * tan1;
    let n1 = WGS84_A / (1.0 - e2 * sin1 * sin1).sqrt();
    let r1 = WGS84_A * (1.0 - e2) / (1.0 - e2 * sin1 * sin1).powf(1.5);
    let d = x / (n1 * UTM_K0);
    let lat = phi1
        - (n1 * tan1 / r1)
            * (d * d / 2.0
                - (5.0 + 3.0 * t1 + 10.0 * c1 - 4.0 * c1 * c1 - 9.0 * ep2) * d.powi(4) / 24.0
                + (61.0 + 90.0 * t1 + 298.0 * c1 + 45.0 * t1 * t1 - 252.0 * ep2 - 3.0 * c1 * c1)
                    * d.powi(6)
                    / 720.0);
    let lon = utm_central_meridian(zone).to_radians()
        + (d - (1.0 + 2.0 * t1 + c1) * d.powi(3) / 6.0
            + (5.0 - 2.0 * c1 + 28.0 * t1 - 3.0 * c1 * c1 + 8.0 * ep2 + 24.0 * t1 * t1)
                * d.powi(5)
                / 120.0)
            / cos1;
    [lon.to_degrees(), lat.to_degrees()]
}

/// Transforms a slice of `[x, y]` pairs from `from` to `to` in place.
pub fn transform_points(from: &Crs, to: &Crs, pts: &mut [[f64; 2]]) -> Result<(), D3dError> {
    if crs_same(from, to) {
        return Ok(());
    }
    if !can_transform(from, to) {
        return Err(D3dError::UnsupportedFormat(format!(
            "CRS reprojection not supported from {} to {} (supported: EPSG:4326, 3857, UTM 326xx/327xx)",
            from.label(),
            to.label()
        )));
    }
    for p in pts.iter_mut() {
        *p = transform_point(from, to, p[0], p[1])?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wgs() -> Crs {
        Crs::Geographic {
            epsg: Some(4326),
            wkt: None,
        }
    }
    fn utm(zone: u8, north: bool) -> Crs {
        Crs::Projected {
            epsg: Some(if north { 32600 } else { 32700 } + zone as u32),
            units: "m".into(),
        }
    }
    fn merc() -> Crs {
        Crs::Projected {
            epsg: Some(3857),
            units: "m".into(),
        }
    }

    #[test]
    fn basic_crs_identification() {
        assert_eq!(basic_crs(&wgs()), Some(BasicCrs::Wgs84));
        assert_eq!(basic_crs(&merc()), Some(BasicCrs::WebMercator));
        assert_eq!(
            basic_crs(&utm(46, true)),
            Some(BasicCrs::Utm {
                zone: 46,
                north: true
            })
        );
        assert_eq!(
            basic_crs(&utm(56, false)),
            Some(BasicCrs::Utm {
                zone: 56,
                north: false
            })
        );
        let other = Crs::Projected {
            epsg: Some(2154),
            units: "m".into(),
        };
        assert!(basic_crs(&other).is_none());
        assert!(!can_transform(&wgs(), &other));
    }

    #[test]
    fn wgs84_utm_roundtrip_and_known_point() {
        // 90.0E 22.0N is in UTM zone 46N (central meridian 93E); easting < 500000.
        let ll = [90.0, 22.0];
        let from = wgs();
        let to = utm(46, true);
        let xy = transform_point(&from, &to, ll[0], ll[1]).unwrap();
        assert!(xy[0] > 166_000.0 && xy[0] < 500_000.0, "{xy:?}");
        assert!(xy[1] > 2_400_000.0 && xy[1] < 2_500_000.0, "{xy:?}");
        let back = transform_point(&to, &from, xy[0], xy[1]).unwrap();
        assert!((back[0] - ll[0]).abs() < 1e-7, "{back:?}");
        assert!((back[1] - ll[1]).abs() < 1e-7, "{back:?}");
        // Known UTM 46N point near 93E (central meridian) should be ~500000E.
        let cm = transform_point(&from, &to, 93.0, 22.0).unwrap();
        assert!((cm[0] - 500_000.0).abs() < 1.0, "{cm:?}");
        // Southern hemisphere false northing offset
        let s = transform_point(&from, &utm(56, false), 151.2, -33.86).unwrap();
        assert!(s[1] > 6_200_000.0 && s[1] < 6_300_000.0, "{s:?}");
        let sb = transform_point(&utm(56, false), &from, s[0], s[1]).unwrap();
        assert!(
            (sb[0] - 151.2).abs() < 1e-6 && (sb[1] + 33.86).abs() < 1e-6,
            "{sb:?}"
        );
    }

    #[test]
    fn web_mercator_roundtrip_and_identity() {
        let ll = [90.0, 22.0];
        let xy = transform_point(&wgs(), &merc(), ll[0], ll[1]).unwrap();
        assert!((xy[0] - 10_018_754.17).abs() < 1.0, "{xy:?}");
        assert!((xy[1] - 2_511_525.23).abs() < 5.0, "{xy:?}");
        let back = transform_point(&merc(), &wgs(), xy[0], xy[1]).unwrap();
        assert!((back[0] - ll[0]).abs() < 1e-9 && (back[1] - ll[1]).abs() < 1e-9);
        // same CRS identity
        assert_eq!(
            transform_point(&wgs(), &wgs(), 1.0, 2.0).unwrap(),
            [1.0, 2.0]
        );
        // unsupported target
        let other = Crs::Projected {
            epsg: Some(2154),
            units: "m".into(),
        };
        assert!(transform_point(&wgs(), &other, 1.0, 2.0).is_err());
    }

    #[test]
    fn transform_points_slice_and_utm_to_mercator() {
        let mut pts = vec![[90.0, 22.0], [91.0, 23.0]];
        let original = pts.clone();
        transform_points(&wgs(), &merc(), &mut pts).unwrap();
        let utm_pts: Vec<[f64; 2]> = original
            .iter()
            .map(|p| transform_point(&wgs(), &utm(46, true), p[0], p[1]).unwrap())
            .collect();
        for (i, p) in utm_pts.iter().enumerate() {
            let m = transform_point(&utm(46, true), &merc(), p[0], p[1]).unwrap();
            assert!((m[0] - pts[i][0]).abs() < 1e-3 && (m[1] - pts[i][1]).abs() < 1e-3);
        }
    }
}
