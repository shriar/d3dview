//! Point time-series sparkline card (`task125`) — displays extracted `*_map.nc` series
//! for the clicked face/node/edge with min/max bounds, NaN breaks, and current playhead marker.

use eframe::egui::{self, Color32, Pos2, Rect, RichText, Stroke, Vec2};

use crate::panels::ShellAction;
use crate::theme::Palette;

#[derive(Debug, Clone)]
pub struct PointSeries {
    pub source_key: String,
    pub var_name: String,
    pub units: String,
    pub location_label: String,
    pub entity_id: usize,
    pub coords_label: String,
    pub values: Vec<f64>,
    pub loading: bool,
    pub error: Option<String>,
}

pub fn show_point_series_card(
    ui: &mut egui::Ui,
    palette: Palette,
    series: Option<&PointSeries>,
    current_idx: usize,
    n_steps: usize,
    actions: &mut Vec<ShellAction>,
) {
    ui.separator();
    ui.label(
        RichText::new("Point time series")
            .strong()
            .size(12.0)
            .color(palette.text_primary),
    );
    let Some(s) = series else {
        ui.label(
            RichText::new("Click a cell on a time-varying map layer to plot its series.")
                .size(11.0)
                .color(palette.text_disabled),
        );
        return;
    };
    ui.label(
        RichText::new(format!(
            "{} · {} #{} ({})",
            s.var_name, s.location_label, s.entity_id, s.coords_label
        ))
        .monospace()
        .size(10.5)
        .color(palette.text_secondary),
    );
    if s.loading {
        ui.horizontal(|ui| {
            ui.spinner();
            ui.label(RichText::new("Reading series…").size(11.0));
        });
        return;
    }
    if let Some(err) = &s.error {
        ui.label(RichText::new(err).size(11.0).color(palette.status_error));
        return;
    }
    let mut vmin = f64::INFINITY;
    let mut vmax = f64::NEG_INFINITY;
    for &v in &s.values {
        if v.is_finite() {
            vmin = vmin.min(v);
            vmax = vmax.max(v);
        }
    }
    if !vmin.is_finite() || !vmax.is_finite() {
        ui.label(
            RichText::new("All timesteps dry / NaN at this location.")
                .size(11.0)
                .color(palette.text_disabled),
        );
        return;
    }
    if (vmax - vmin).abs() < 1e-12 {
        vmax = vmin + 1.0;
    }
    let cur_val = s
        .values
        .get(current_idx)
        .copied()
        .filter(|v| v.is_finite())
        .map(|v| format!("{v:.3} {}", s.units))
        .unwrap_or_else(|| "NaN (dry)".into());
    ui.label(
        RichText::new(format!("t[{current_idx}] = {cur_val}"))
            .monospace()
            .size(11.0)
            .color(palette.accent_primary),
    );
    if ui
        .small_button("+ Add to comparison plot")
        .on_hover_text("Add this grid time series to the multi-series comparison plot window")
        .clicked()
    {
        actions.push(ShellAction::AddPointSeriesToPlot);
    }

    let desired = Vec2::new(ui.available_width().max(120.0), 96.0);
    let (rect, _) = ui.allocate_exact_size(desired, egui::Sense::hover());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 4.0, palette.bg_canvas);
    painter.rect_stroke(
        rect,
        4.0,
        Stroke::new(1.0, palette.border_subtle),
        egui::StrokeKind::Inside,
    );
    let pad = 8.0;
    let inner = Rect::from_min_max(rect.min + Vec2::splat(pad), rect.max - Vec2::splat(pad));
    let len = s.values.len().max(n_steps).max(2);
    let x_for = |i: usize| -> f32 {
        let t = i as f32 / (len - 1) as f32;
        egui::lerp(inner.left()..=inner.right(), t)
    };
    let y_for = |v: f64| -> f32 {
        let t = ((v - vmin) / (vmax - vmin)).clamp(0.0, 1.0) as f32;
        egui::lerp(inner.bottom()..=inner.top(), t)
    };

    // Draw line segments, breaking cleanly across NaN/dry gaps.
    let line_stroke = Stroke::new(1.5, palette.accent_primary);
    let mut seg: Vec<Pos2> = Vec::new();
    for (i, &v) in s.values.iter().enumerate() {
        if v.is_finite() {
            seg.push(Pos2::new(x_for(i), y_for(v)));
        } else if seg.len() >= 2 {
            painter.add(egui::Shape::line(std::mem::take(&mut seg), line_stroke));
        } else {
            seg.clear();
        }
    }
    if seg.len() >= 2 {
        painter.add(egui::Shape::line(seg, line_stroke));
    }

    // Playhead vertical cursor + marker dot.
    if current_idx < len {
        let px = x_for(current_idx);
        painter.line_segment(
            [Pos2::new(px, inner.top()), Pos2::new(px, inner.bottom())],
            Stroke::new(1.0, Color32::from_rgba_unmultiplied(245, 190, 60, 180)),
        );
        if let Some(&cv) = s.values.get(current_idx)
            && cv.is_finite()
        {
            painter.circle_filled(Pos2::new(px, y_for(cv)), 3.0, palette.accent_primary);
        }
    }

    ui.horizontal(|ui| {
        ui.label(
            RichText::new(format!("min {vmin:.3}"))
                .monospace()
                .size(10.0)
                .color(palette.text_disabled),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.label(
                RichText::new(format!("max {vmax:.3}"))
                    .monospace()
                    .size(10.0)
                    .color(palette.text_disabled),
            );
        });
    });
}
