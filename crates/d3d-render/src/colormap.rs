//! Colormap LUTs (256×1 RGBA8), stretch transforms (Linear/Symlog/Power), smart
//! bathymetry `p2–p98` range calculation, and stretch-aware colorbar ticks.

use d3d_core::Stretch;
use serde::{Deserialize, Serialize};

pub const LUT_SIZE: usize = 256;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Colormap {
    #[default]
    Bathymetry,
    Viridis,
    Turbo,
    Inferno,
    Grayscale,
}

impl Colormap {
    pub const ALL: [Colormap; 5] = [
        Colormap::Bathymetry,
        Colormap::Viridis,
        Colormap::Turbo,
        Colormap::Inferno,
        Colormap::Grayscale,
    ];

    pub fn id(self) -> &'static str {
        match self {
            Colormap::Bathymetry => "bathymetry",
            Colormap::Viridis => "viridis",
            Colormap::Turbo => "turbo",
            Colormap::Inferno => "inferno",
            Colormap::Grayscale => "grayscale",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Colormap::Bathymetry => "Bathymetry (0 m)",
            Colormap::Viridis => "Viridis",
            Colormap::Turbo => "Turbo",
            Colormap::Inferno => "Inferno",
            Colormap::Grayscale => "Grayscale",
        }
    }

    pub fn parse(name: &str) -> Option<Self> {
        match name.trim().to_ascii_lowercase().as_str() {
            "bathymetry" | "bathy" | "elevation" => Some(Colormap::Bathymetry),
            "viridis" => Some(Colormap::Viridis),
            "turbo" => Some(Colormap::Turbo),
            "inferno" => Some(Colormap::Inferno),
            "grayscale" | "gray" | "grey" => Some(Colormap::Grayscale),
            _ => None,
        }
    }
}

fn lerp_stops(stops: &[(f32, [f32; 3])], t: f32) -> [u8; 4] {
    let t = t.clamp(0.0, 1.0);
    for w in stops.windows(2) {
        let (t0, c0) = w[0];
        let (t1, c1) = w[1];
        if t <= t1 {
            let f = if (t1 - t0).abs() > 1e-6 {
                (t - t0) / (t1 - t0)
            } else {
                0.0
            };
            let r = c0[0] + (c1[0] - c0[0]) * f;
            let g = c0[1] + (c1[1] - c0[1]) * f;
            let b = c0[2] + (c1[2] - c0[2]) * f;
            return [
                (r.clamp(0.0, 1.0) * 255.0).round() as u8,
                (g.clamp(0.0, 1.0) * 255.0).round() as u8,
                (b.clamp(0.0, 1.0) * 255.0).round() as u8,
                255,
            ];
        }
    }
    let last = stops.last().map(|s| s.1).unwrap_or([1.0, 1.0, 1.0]);
    [
        (last[0] * 255.0).round() as u8,
        (last[1] * 255.0).round() as u8,
        (last[2] * 255.0).round() as u8,
        255,
    ]
}

const BATHY_STOPS: &[(f32, [f32; 3])] = &[
    (0.00, [0.03, 0.09, 0.25]), // deep ocean
    (0.28, [0.05, 0.24, 0.50]), // ocean
    (0.52, [0.08, 0.48, 0.68]), // continental shelf
    (0.70, [0.24, 0.72, 0.78]), // shallow coastal
    (0.76, [0.68, 0.87, 0.79]), // very shallow / 0 m transition
    (0.80, [0.86, 0.83, 0.60]), // intertidal sand
    (0.90, [0.56, 0.70, 0.42]), // low land
    (1.00, [0.38, 0.48, 0.30]), // high land
];

const VIRIDIS_STOPS: &[(f32, [f32; 3])] = &[
    (0.00, [0.267, 0.005, 0.329]),
    (0.25, [0.230, 0.322, 0.546]),
    (0.50, [0.128, 0.567, 0.551]),
    (0.75, [0.369, 0.789, 0.383]),
    (1.00, [0.993, 0.906, 0.144]),
];

const TURBO_STOPS: &[(f32, [f32; 3])] = &[
    (0.00, [0.190, 0.072, 0.232]),
    (0.18, [0.260, 0.478, 0.949]),
    (0.38, [0.138, 0.835, 0.651]),
    (0.56, [0.643, 0.988, 0.235]),
    (0.74, [0.984, 0.663, 0.133]),
    (0.90, [0.867, 0.220, 0.067]),
    (1.00, [0.478, 0.016, 0.012]),
];

const INFERNO_STOPS: &[(f32, [f32; 3])] = &[
    (0.00, [0.001, 0.000, 0.014]),
    (0.25, [0.258, 0.039, 0.407]),
    (0.50, [0.578, 0.148, 0.404]),
    (0.75, [0.865, 0.317, 0.226]),
    (1.00, [0.988, 0.998, 0.645]),
];

const GRAY_STOPS: &[(f32, [f32; 3])] = &[(0.0, [0.06, 0.06, 0.06]), (1.0, [0.95, 0.95, 0.95])];

fn stops_for(cmap: Colormap) -> &'static [(f32, [f32; 3])] {
    match cmap {
        Colormap::Bathymetry => BATHY_STOPS,
        Colormap::Viridis => VIRIDIS_STOPS,
        Colormap::Turbo => TURBO_STOPS,
        Colormap::Inferno => INFERNO_STOPS,
        Colormap::Grayscale => GRAY_STOPS,
    }
}

pub fn sample_lut(cmap: Colormap, t: f32, reverse: bool) -> [u8; 4] {
    let t = t.clamp(0.0, 1.0);
    let u = if reverse { 1.0 - t } else { t };
    lerp_stops(stops_for(cmap), u)
}

/// Builds a 256×1 RGBA8 LUT texture payload.
pub fn build_lut_rgba(cmap: Colormap, reverse: bool) -> [u8; LUT_SIZE * 4] {
    let mut out = [0u8; LUT_SIZE * 4];
    for i in 0..LUT_SIZE {
        let t = i as f32 / (LUT_SIZE - 1) as f32;
        let c = sample_lut(cmap, t, reverse);
        out[i * 4..i * 4 + 4].copy_from_slice(&c);
    }
    out
}

/// Signed-log helper matching the WGSL shader verbatim.
pub fn symlog(v: f64, linthresh: f64) -> f64 {
    let lt = linthresh.max(1e-9);
    v.signum() * (1.0 + v.abs() / lt).ln()
}

pub fn inv_symlog(s: f64, linthresh: f64) -> f64 {
    let lt = linthresh.max(1e-9);
    s.signum() * (s.abs().exp() - 1.0) * lt
}

/// Default symlog linear threshold derived from the active range.
pub fn symlog_linthresh(min: f64, max: f64) -> f64 {
    ((max - min).abs() * 0.02).max(1e-3)
}

/// Maps a data value to normalized `[0, 1]` using the active stretch (matches WGSL).
pub fn normalize_scalar(val: f64, min: f64, max: f64, stretch: Stretch, clip: bool) -> f64 {
    let lo = min.min(max);
    let hi = max.max(min);
    if (hi - lo).abs() < 1e-12 {
        return 0.5;
    }
    let u = match stretch {
        Stretch::Linear => (val - lo) / (hi - lo),
        Stretch::Symlog => {
            let lt = symlog_linthresh(lo, hi);
            let a = symlog(lo, lt);
            let b = symlog(hi, lt);
            (symlog(val, lt) - a) / (b - a)
        }
        Stretch::Power => {
            let lin = ((val - lo) / (hi - lo)).clamp(0.0, 1.0);
            lin.powf(0.5)
        }
    };
    if clip { u.clamp(0.0, 1.0) } else { u }
}

/// Inverse mapping from colorbar position `u ∈ [0, 1]` back to data value.
pub fn denormalize_scalar(u: f64, min: f64, max: f64, stretch: Stretch) -> f64 {
    let u = u.clamp(0.0, 1.0);
    let lo = min.min(max);
    let hi = max.max(min);
    match stretch {
        Stretch::Linear => lo + (hi - lo) * u,
        Stretch::Symlog => {
            let lt = symlog_linthresh(lo, hi);
            let a = symlog(lo, lt);
            let b = symlog(hi, lt);
            inv_symlog(a + (b - a) * u, lt)
        }
        Stretch::Power => lo + (hi - lo) * u * u,
    }
}

/// Percentile `(lo, hi)` over finite values (NaN/inf ignored).
pub fn percentile_range(values: &[f32], lo_pct: f64, hi_pct: f64) -> Option<(f64, f64)> {
    let mut finite: Vec<f32> = values.iter().copied().filter(|v| v.is_finite()).collect();
    if finite.is_empty() {
        return None;
    }
    finite.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let pick = |p: f64| -> f64 {
        let p = (p / 100.0).clamp(0.0, 1.0);
        let pos = (finite.len() - 1) as f64 * p;
        let i0 = pos.floor() as usize;
        let i1 = pos.ceil() as usize;
        let w = pos - i0 as f64;
        finite[i0] as f64 * (1.0 - w) + finite[i1.min(finite.len() - 1)] as f64 * w
    };
    let a = pick(lo_pct);
    let b = pick(hi_pct);
    if (b - a).abs() < 1e-12 {
        Some((finite[0] as f64, finite[finite.len() - 1] as f64))
    } else {
        Some((a, b))
    }
}

/// Smart bathymetry default: `p2–p98` finite stretch so deep offshore trenches never crush
/// coastal/estuary detail (e.g. BoB v4/v5 medians ≈ −2.4 m vs −3,957 m min).
pub fn smart_default_range(values: &[f32], colormap: Colormap) -> (f64, f64) {
    let (lo, hi) = percentile_range(values, 2.0, 98.0).unwrap_or((-1.0, 1.0));
    if colormap == Colormap::Bathymetry && lo < 0.0 && hi > 0.0 {
        // Keep 0 m comfortably anchored at stop ~0.76 (deep→shelf→shallow→land split).
        (lo, hi)
    } else if (hi - lo).abs() < 1e-9 {
        (lo - 0.5, hi + 0.5)
    } else {
        (lo, hi)
    }
}

/// Returns a `0`-symmetric range covering `[min, max]`.
pub fn symmetric_range(min: f64, max: f64) -> (f64, f64) {
    let m = min.abs().max(max.abs()).max(1e-6);
    (-m, m)
}

/// Nice rounded colorbar ticks `(data_value, normalized_pos_0_to_1)` following `stretch`.
pub fn colorbar_ticks(min: f64, max: f64, stretch: Stretch, target_count: usize) -> Vec<(f64, f32)> {
    let count = target_count.clamp(2, 9);
    let lo = min.min(max);
    let hi = max.max(min);
    if (hi - lo).abs() < 1e-12 {
        return vec![(lo, 0.5)];
    }
    let mut out = Vec::with_capacity(count);
    for i in 0..count {
        let u = i as f64 / (count - 1) as f64;
        let raw = denormalize_scalar(u, lo, hi, stretch);
        let rounded = round_nice(raw, hi - lo);
        out.push((rounded, u as f32));
    }
    out
}

fn round_nice(v: f64, span: f64) -> f64 {
    if v.abs() < span * 1e-9 {
        return 0.0;
    }
    let step = 10.0_f64.powf((span / 5.0).max(1e-9).log10().floor());
    let dec_step = step * 0.1;
    (v / dec_step).round() * dec_step
}

/// Formats a colorbar tick label cleanly (no trailing `.00000`).
pub fn format_tick(v: f64) -> String {
    if v.abs() >= 10_000.0 {
        format!("{v:.0}")
    } else if v.abs() >= 100.0 {
        format!("{v:.0}")
    } else if v.abs() >= 10.0 {
        format!("{v:.1}").trim_end_matches(".0").to_string()
    } else if v.abs() >= 1e-4 {
        format!("{v:.2}").trim_end_matches('0').trim_end_matches('.').to_string()
    } else {
        "0".to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lut_reverse_flips_endpoints() {
        let fwd = build_lut_rgba(Colormap::Viridis, false);
        let rev = build_lut_rgba(Colormap::Viridis, true);
        assert_eq!(&fwd[0..4], &rev[(LUT_SIZE - 1) * 4..LUT_SIZE * 4]);
        assert_eq!(&fwd[(LUT_SIZE - 1) * 4..LUT_SIZE * 4], &rev[0..4]);
    }

    #[test]
    fn stretch_round_trips_linear_symlog_power() {
        for stretch in [Stretch::Linear, Stretch::Symlog, Stretch::Power] {
            for u in [0.0, 0.25, 0.5, 0.75, 1.0] {
                let v = denormalize_scalar(u, -50.0, 10.0, stretch);
                let back = normalize_scalar(v, -50.0, 10.0, stretch, true);
                assert!(
                    (back - u).abs() < 1e-6,
                    "stretch={stretch:?} u={u} v={v} back={back}"
                );
            }
        }
    }

    #[test]
    fn smart_default_range_resists_deep_outlier() {
        let mut vals: Vec<f32> = (0..100).map(|i| -10.0 + i as f32 * 0.1).collect();
        vals[0] = -3957.0; // extreme deep trench outlier (BoB v4 style)
        let (lo, hi) = smart_default_range(&vals, Colormap::Bathymetry);
        assert!(lo > -50.0, "p2 should ignore extreme outlier, got lo={lo}");
        assert!(hi <= 1.0, "got hi={hi}");
    }

    #[test]
    fn colorbar_ticks_follow_symlog_transform() {
        let lin = colorbar_ticks(-100.0, 100.0, Stretch::Linear, 5);
        let sym = colorbar_ticks(-100.0, 100.0, Stretch::Symlog, 5);
        assert_eq!(lin.len(), 5);
        assert_eq!(sym.len(), 5);
        // At u=0.25, symlog puts values much closer to zero than linear (-50).
        assert!(sym[1].0.abs() < lin[1].0.abs());
    }
}
