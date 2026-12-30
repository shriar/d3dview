//! Color helpers shared by GUI, CLI and renderer (hex styles + default vector palette).

use std::collections::HashSet;

use crate::types::{LayerKind, StyleSpec, Workspace};

/// Distinct default line colors for boundary / polyline layers (first = familiar amber).
pub const POLYLINE_PALETTE: &[&str] = &[
    "#FFB84D", "#4DA9FF", "#6FDD8B", "#FF7EB6", "#B58BFF", "#FF8A5C", "#4FE0D0", "#D9E36B",
    "#E0A0FF", "#FFD166", "#7FC8A9", "#FF6B6B",
];

/// Normalize `#RGB`, `#RRGGBB`, `RGB` or `RRGGBB` to uppercase `#RRGGBB`.
pub fn normalize_hex_color(raw: &str) -> Option<String> {
    let s = raw.trim();
    let hex = s.strip_prefix('#').unwrap_or(s);
    let bytes = parse_hex_bytes(hex)?;
    Some(format!("#{:02X}{:02X}{:02X}", bytes[0], bytes[1], bytes[2]))
}

fn parse_hex_bytes(hex: &str) -> Option<[u8; 3]> {
    if !hex.is_ascii() {
        return None;
    }
    match hex.len() {
        3 => {
            let mut out = [0u8; 3];
            for (i, ch) in hex.chars().enumerate() {
                let v = ch.to_digit(16)? as u8;
                out[i] = v * 17;
            }
            Some(out)
        }
        6 => {
            let b = hex.as_bytes();
            let mut out = [0u8; 3];
            for i in 0..3 {
                let hi = (b[i * 2] as char).to_digit(16)? as u8;
                let lo = (b[i * 2 + 1] as char).to_digit(16)? as u8;
                out[i] = (hi << 4) | lo;
            }
            Some(out)
        }
        _ => None,
    }
}

pub fn hex_to_rgb_u8(raw: &str) -> Option<[u8; 3]> {
    let s = raw.trim();
    parse_hex_bytes(s.strip_prefix('#').unwrap_or(s))
}

pub fn hex_to_rgba_f32(raw: &str) -> Option<[f32; 4]> {
    let [r, g, b] = hex_to_rgb_u8(raw)?;
    Some([r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0, 1.0])
}

pub fn default_polyline_color(index: usize) -> &'static str {
    POLYLINE_PALETTE[index % POLYLINE_PALETTE.len()]
}

/// Effective hex color for a layer style (falls back to the palette by layer order).
pub fn polyline_color_hex(style: &StyleSpec, fallback_index: usize) -> String {
    style
        .color
        .as_deref()
        .and_then(normalize_hex_color)
        .unwrap_or_else(|| default_polyline_color(fallback_index).to_string())
}

/// Effective RGBA color for a polyline style (fallback palette when `style.color` is unset).
pub fn polyline_color_rgba(style: &StyleSpec, fallback_index: usize) -> [f32; 4] {
    style
        .color
        .as_deref()
        .and_then(hex_to_rgba_f32)
        .unwrap_or_else(|| {
            hex_to_rgba_f32(default_polyline_color(fallback_index)).unwrap_or([1.0, 1.0, 1.0, 1.0])
        })
}

fn used_polyline_colors(ws: &Workspace) -> HashSet<String> {
    ws.layers
        .iter()
        .filter(|l| l.kind == LayerKind::Polyline)
        .filter_map(|l| l.style.color.as_deref().and_then(normalize_hex_color))
        .collect()
}

/// Pick the next unused palette color for a newly added polyline layer.
pub fn next_polyline_color(ws: &Workspace) -> String {
    let used = used_polyline_colors(ws);
    for c in POLYLINE_PALETTE {
        if !used.contains(*c) {
            return (*c).to_string();
        }
    }
    let count = ws
        .layers
        .iter()
        .filter(|l| l.kind == LayerKind::Polyline)
        .count();
    default_polyline_color(count).to_string()
}

/// Normalize explicit polyline colors and assign distinct defaults to missing ones.
pub fn ensure_polyline_colors(ws: &mut Workspace) {
    let mut used = HashSet::new();
    for l in &mut ws.layers {
        if l.kind == LayerKind::Polyline {
            if let Some(c) = l.style.color.as_deref().and_then(normalize_hex_color) {
                l.style.color = Some(c.clone());
                used.insert(c);
            } else {
                l.style.color = None;
            }
        }
    }
    let mut assigned = 0usize;
    for l in &mut ws.layers {
        if l.kind != LayerKind::Polyline || l.style.color.is_some() {
            continue;
        }
        let mut chosen = None;
        for k in 0..POLYLINE_PALETTE.len() {
            let c = default_polyline_color(assigned + k);
            if !used.contains(c) {
                chosen = Some(c.to_string());
                break;
            }
        }
        let color = chosen.unwrap_or_else(|| default_polyline_color(assigned).to_string());
        used.insert(color.clone());
        l.style.color = Some(color);
        assigned += 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::{LayerSpec, StyleSpec, Workspace};

    fn poly_layer(id: &str, color: Option<&str>) -> LayerSpec {
        LayerSpec {
            id: id.into(),
            name: id.into(),
            source: format!("{id}.pli"),
            kind: LayerKind::Polyline,
            visible: true,
            style: StyleSpec {
                color: color.map(str::to_string),
                ..Default::default()
            },
            scalar: None,
            time_axis: None,
        }
    }

    #[test]
    fn hex_color_parsing_normalizes_and_rejects_garbage() {
        assert_eq!(normalize_hex_color("#abc").as_deref(), Some("#AABBCC"));
        assert_eq!(normalize_hex_color("ffb84d").as_deref(), Some("#FFB84D"));
        assert_eq!(normalize_hex_color(" #123456 ").as_deref(), Some("#123456"));
        assert!(normalize_hex_color("").is_none());
        assert!(normalize_hex_color("#12").is_none());
        assert!(normalize_hex_color("#GGGGGG").is_none());
        assert_eq!(hex_to_rgb_u8("#FF8000"), Some([255, 128, 0]));
    }

    #[test]
    fn palette_is_unique_and_defaults_are_distinct() {
        let set: HashSet<&str> = POLYLINE_PALETTE.iter().copied().collect();
        assert_eq!(set.len(), POLYLINE_PALETTE.len());
        let mut ws = Workspace::default();
        for i in 0..5 {
            let id = format!("b{i}");
            let layer = poly_layer(&id, None);
            ws.add_layer(layer).unwrap();
        }
        assert_eq!(next_polyline_color(&ws), "#FFB84D");
        ensure_polyline_colors(&mut ws);
        let colors: Vec<String> = ws
            .layers
            .iter()
            .map(|l| l.style.color.clone().unwrap())
            .collect();
        assert_eq!(colors.len(), 5);
        assert_eq!(
            colors.iter().collect::<HashSet<_>>().len(),
            5,
            "default colors must be distinct"
        );
        assert_eq!(colors[0], "#FFB84D");
        assert_eq!(colors[1], "#4DA9FF");
        // Applying again is idempotent.
        let before = colors.clone();
        ensure_polyline_colors(&mut ws);
        let after: Vec<String> = ws
            .layers
            .iter()
            .map(|l| l.style.color.clone().unwrap())
            .collect();
        assert_eq!(before, after);
    }

    #[test]
    fn explicit_colors_are_preserved_and_fallbacks_used() {
        let mut ws = Workspace::default();
        ws.add_layer(poly_layer("a", Some("#4da9ff"))).unwrap();
        ws.add_layer(poly_layer("b", None)).unwrap();
        ensure_polyline_colors(&mut ws);
        assert_eq!(ws.layers[0].style.color.as_deref(), Some("#4DA9FF"));
        assert_ne!(ws.layers[1].style.color.as_deref(), Some("#4DA9FF"));
        let style = StyleSpec::default();
        assert_eq!(polyline_color_hex(&style, 2), "#6FDD8B");
        assert_eq!(polyline_color_rgba(&style, 0)[3], 1.0);
    }
}
