//! Multi-series time-series comparison pop-up window (Phase 2d).
//!
//! Holds independent copies of selected station / model-wide / grid-cell time series so the
//! user can compare them in one plot. The pop-up is resizable/movable, has maximize/restore,
//! legend with per-series stats + remove, clear-all, hover crosshair readout, and an optional
//! per-series 0–1 normalization for mixed units.

use d3d_core::time::{TimeAxis, format_secs_utc};
use eframe::egui::{
    self, Align2, Color32, CornerRadius, FontId, Frame, Layout, Margin, Pos2, Rect, RichText,
    Sense, Stroke, Vec2,
};

use crate::icons::{Icon, close_button, paint_icon};
use crate::theme::{Palette, spacing};

pub const SERIES_COLORS: [[u8; 3]; 12] = [
    [0, 170, 230],
    [235, 130, 30],
    [50, 180, 100],
    [230, 70, 160],
    [125, 110, 240],
    [235, 80, 80],
    [0, 180, 180],
    [190, 150, 40],
    [70, 130, 200],
    [160, 90, 200],
    [100, 160, 60],
    [220, 110, 140],
];

#[derive(Debug, Clone)]
pub struct ComparisonSeries {
    pub id: String,
    pub label: String,
    pub subtitle: String,
    pub units: String,
    pub color: [u8; 3],
    pub axis: TimeAxis,
    pub values: Vec<f64>,
}

impl ComparisonSeries {
    pub fn color32(&self) -> Color32 {
        Color32::from_rgb(self.color[0], self.color[1], self.color[2])
    }

    pub fn stats(&self) -> SeriesStats {
        SeriesStats::from_values(&self.values)
    }
}

#[derive(Debug, Clone, Copy)]
pub struct SeriesStats {
    pub finite: usize,
    pub total: usize,
    pub min: f64,
    pub max: f64,
    pub mean: f64,
    pub last: Option<f64>,
}

impl SeriesStats {
    pub fn from_values(values: &[f64]) -> Self {
        let mut finite = 0usize;
        let mut min = f64::INFINITY;
        let mut max = f64::NEG_INFINITY;
        let mut sum = 0.0;
        for &v in values {
            if v.is_finite() {
                finite += 1;
                min = min.min(v);
                max = max.max(v);
                sum += v;
            }
        }
        let last = values.last().copied().filter(|v| v.is_finite());
        if finite == 0 {
            Self {
                finite: 0,
                total: values.len(),
                min: f64::NAN,
                max: f64::NAN,
                mean: f64::NAN,
                last,
            }
        } else {
            Self {
                finite,
                total: values.len(),
                min,
                max,
                mean: sum / finite as f64,
                last,
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AddSeriesResult {
    Added,
    Duplicate,
}

#[derive(Debug, Clone)]
pub struct GridSeriesRequest {
    pub source_key: String,
    pub var_name: String,
    pub entity_id: usize,
    pub location_label: String,
    pub coords_label: String,
}

#[derive(Default)]
pub struct ComparisonPlotState {
    pub open: bool,
    pub maximized: bool,
    pub normalize: bool,
    pub series: Vec<ComparisonSeries>,
    next_color: usize,
    last_normal_rect: Option<Rect>,
    pending_restore: Option<Rect>,
}

impl ComparisonPlotState {
    /// Adds a series (assigns next palette colour) and opens the window. Duplicate `id`s are
    /// rejected without changing state.
    pub fn add(
        &mut self,
        id: String,
        label: String,
        subtitle: String,
        units: String,
        axis: TimeAxis,
        values: Vec<f64>,
    ) -> AddSeriesResult {
        self.open = true;
        if self.series.iter().any(|s| s.id == id) {
            return AddSeriesResult::Duplicate;
        }
        let color = SERIES_COLORS[self.next_color % SERIES_COLORS.len()];
        self.next_color += 1;
        self.series.push(ComparisonSeries {
            id,
            label,
            subtitle,
            units,
            color,
            axis,
            values,
        });
        AddSeriesResult::Added
    }

    pub fn remove(&mut self, id: &str) {
        self.series.retain(|s| s.id != id);
    }

    pub fn clear(&mut self) {
        self.series.clear();
    }

    fn time_domain(&self) -> Option<(f64, f64)> {
        let mut lo = f64::INFINITY;
        let mut hi = f64::NEG_INFINITY;
        for s in &self.series {
            for &t in &s.axis.values_secs {
                if t.is_finite() {
                    lo = lo.min(t);
                    hi = hi.max(t);
                }
            }
        }
        if !lo.is_finite() || !hi.is_finite() {
            return None;
        }
        if (hi - lo).abs() < 1e-9 {
            Some((lo - 1.0, hi + 1.0))
        } else {
            Some((lo, hi))
        }
    }

    fn value_domain(&self) -> Option<(f64, f64)> {
        let mut lo = f64::INFINITY;
        let mut hi = f64::NEG_INFINITY;
        for s in &self.series {
            for &v in &s.values {
                if v.is_finite() {
                    lo = lo.min(v);
                    hi = hi.max(v);
                }
            }
        }
        if !lo.is_finite() || !hi.is_finite() {
            return None;
        }
        if (hi - lo).abs() < 1e-12 {
            let pad = if lo.abs() > 1.0 { lo.abs() * 0.05 } else { 0.5 };
            Some((lo - pad, hi + pad))
        } else {
            let pad = (hi - lo) * 0.06;
            Some((lo - pad, hi + pad))
        }
    }
}

fn fmt_val(v: f64) -> String {
    if !v.is_finite() {
        return "NaN".into();
    }
    if v != 0.0 && (v.abs() >= 100_000.0 || v.abs() < 0.001) {
        format!("{v:.4e}")
    } else {
        format!("{v:.4}")
    }
}

fn short_iso(iso: &str) -> String {
    let s = iso.replace('T', " ").replace('Z', "");
    if s.len() >= 19 && s.ends_with(":00") {
        s[..16].to_string()
    } else {
        s
    }
}

fn nearest_index(times: &[f64], t: f64) -> Option<usize> {
    if times.is_empty() {
        return None;
    }
    let idx = times
        .partition_point(|&v| v < t)
        .min(times.len().saturating_sub(1));
    if idx > 0 && (times[idx] - t).abs() > (times[idx - 1] - t).abs() {
        Some(idx - 1)
    } else {
        Some(idx)
    }
}

/// Renders the floating comparison window (no-op when closed).
pub fn show_comparison_window(
    ctx: &egui::Context,
    palette: Palette,
    state: &mut ComparisonPlotState,
) {
    if !state.open {
        return;
    }
    let mut open = state.open;
    let content_rect = ctx.content_rect();
    let mut toggle_maximize = false;
    let mut clear_all = false;
    let default_outer = Rect::from_center_size(
        content_rect.center(),
        Vec2::new(
            (content_rect.width() - 80.0).clamp(480.0, 820.0),
            (content_rect.height() - 80.0).clamp(320.0, 560.0),
        ),
    );
    let mut win = egui::Window::new("Time-series comparison")
        .id(egui::Id::unique("comparison_plot_window"))
        .open(&mut open)
        .collapsible(false)
        .resizable(!state.maximized)
        .default_rect(default_outer)
        .min_width(460.0)
        .min_height(320.0);
    if state.maximized {
        let r = content_rect.shrink2(egui::vec2(10.0, 10.0));
        win = win.fixed_rect(r);
    } else if let Some(r) = state.pending_restore.take() {
        // One-frame fixed rect restores both position and size. Disable constraining for that
        // frame: the Area still remembers the maximized size until Resize updates it, so
        // constraining the saved position against that stale size would push the window to
        // the top-left corner.
        win = win.fixed_rect(r).constrain(false);
    }

    let frame = Frame::NONE
        .fill(palette.bg_panel)
        .inner_margin(Margin::same(10))
        .stroke(Stroke::new(1.0, palette.border_subtle));

    let resp = win.frame(frame).show(ctx, |ui| {
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(format!(
                    "{} series",
                    if state.series.len() == 1 {
                        "1".to_string()
                    } else {
                        state.series.len().to_string()
                    }
                ))
                .strong()
                .size(12.0)
                .color(palette.text_primary),
            );
            if state.series.len() > 1 || state.normalize {
                let mut norm = state.normalize;
                if ui
                    .checkbox(&mut norm, "Normalize (0–1)")
                    .on_hover_text("Scale each series independently to 0–1 for mixed units")
                    .changed()
                {
                    state.normalize = norm;
                }
            }
            ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
                if ui
                    .small_button(if state.maximized {
                        "Restore"
                    } else {
                        "Maximize"
                    })
                    .on_hover_text(if state.maximized {
                        "Restore window size"
                    } else {
                        "Maximize plot window"
                    })
                    .clicked()
                {
                    toggle_maximize = true;
                }
                if ui
                    .add_enabled(!state.series.is_empty(), egui::Button::new("Clear all"))
                    .clicked()
                {
                    clear_all = true;
                }
            });
        });
        ui.separator();

        let avail = ui.available_size();
        let inner_w = avail.x.max(420.0);
        let body_h = avail.y.max(140.0);
        if state.series.is_empty() {
            show_empty_state(ui, palette, inner_w, body_h);
            return;
        }

        let legend_w = if inner_w > 700.0 {
            270.0
        } else {
            (inner_w * 0.36).clamp(170.0, 270.0)
        };
        // Reserve room for the separator + horizontal item spacing so the side-by-side
        // plot/legend row never exceeds available width (which would grow the window).
        let plot_w = (inner_w - legend_w - 40.0).max(180.0);
        ui.horizontal_top(|ui| {
            ui.allocate_ui_with_layout(
                Vec2::new(plot_w, body_h),
                Layout::top_down(egui::Align::Min),
                |ui| {
                    ui.set_min_size(Vec2::new(plot_w, body_h));
                    show_plot(ui, palette, state, plot_w, body_h);
                },
            );
            ui.separator();
            ui.allocate_ui_with_layout(
                Vec2::new(legend_w, body_h),
                Layout::top_down(egui::Align::Min),
                |ui| {
                    ui.set_min_size(Vec2::new(legend_w, body_h));
                    egui::ScrollArea::vertical()
                        .id_salt("comparison_legend_scroll")
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            let mut to_remove: Option<String> = None;
                            for s in &state.series {
                                let st = s.stats();
                                Frame::NONE
                                    .fill(palette.bg_elevated)
                                    .stroke(Stroke::new(1.0, palette.border_subtle))
                                    .corner_radius(CornerRadius::same(spacing::RADIUS_SM))
                                    .inner_margin(Margin::same(6))
                                    .show(ui, |ui| {
                                        ui.horizontal(|ui| {
                                            let (swatch, _) = ui.allocate_exact_size(
                                                Vec2::new(10.0, 10.0),
                                                Sense::hover(),
                                            );
                                            ui.painter().rect_filled(
                                                swatch,
                                                CornerRadius::same(2),
                                                s.color32(),
                                            );
                                            ui.label(
                                                RichText::new(&s.label)
                                                    .strong()
                                                    .size(11.5)
                                                    .color(palette.text_primary),
                                            );
                                            ui.with_layout(
                                                Layout::right_to_left(egui::Align::Center),
                                                |ui| {
                                                    if close_button(ui, "Remove series").clicked() {
                                                        to_remove = Some(s.id.clone());
                                                    }
                                                },
                                            );
                                        });
                                        if !s.subtitle.is_empty() {
                                            ui.label(
                                                RichText::new(&s.subtitle)
                                                    .size(10.0)
                                                    .color(palette.text_disabled),
                                            );
                                        }
                                        if st.finite == 0 {
                                            ui.label(
                                                RichText::new("All timesteps NaN / missing")
                                                    .size(10.0)
                                                    .color(palette.status_warn),
                                            );
                                        } else {
                                            let unit = if s.units.is_empty() {
                                                String::new()
                                            } else {
                                                format!(" {}", s.units)
                                            };
                                            ui.label(
                                                RichText::new(format!(
                                                    "min {} · max {} · mean {}{unit}",
                                                    fmt_val(st.min),
                                                    fmt_val(st.max),
                                                    fmt_val(st.mean)
                                                ))
                                                .monospace()
                                                .size(9.5)
                                                .color(palette.text_secondary),
                                            );
                                            ui.label(
                                                RichText::new(format!(
                                                    "finite {}/{} · last {}",
                                                    st.finite,
                                                    st.total,
                                                    st.last
                                                        .map(fmt_val)
                                                        .unwrap_or_else(|| "NaN".into())
                                                ))
                                                .monospace()
                                                .size(9.5)
                                                .color(palette.text_disabled),
                                            );
                                        }
                                    });
                                ui.add_space(4.0);
                            }
                            if let Some(id) = to_remove {
                                state.remove(&id);
                            }
                        });
                },
            );
        });
    });

    if clear_all {
        state.clear();
    }
    if let Some(r) = resp
        && !state.maximized
        && state.pending_restore.is_none()
    {
        state.last_normal_rect = Some(r.response.rect);
    }
    if toggle_maximize {
        if state.maximized {
            state.maximized = false;
            state.pending_restore = state.last_normal_rect;
        } else {
            state.maximized = true;
        }
    }
    state.open = open;
}

fn show_empty_state(ui: &mut egui::Ui, palette: Palette, width: f32, height: f32) {
    let (rect, _) = ui.allocate_exact_size(
        Vec2::new(width.max(240.0), height.max(180.0)),
        Sense::hover(),
    );
    let painter = ui.painter_at(rect);
    let icon_rect = Rect::from_center_size(
        Pos2::new(rect.center().x, rect.top() + 70.0),
        Vec2::splat(36.0),
    );
    paint_icon(&painter, icon_rect, Icon::Plot, palette.accent_primary);
    painter.text(
        Pos2::new(rect.center().x, rect.top() + 112.0),
        Align2::CENTER_CENTER,
        "No time series yet",
        FontId::proportional(14.0),
        palette.text_primary,
    );
    let lines = [
        "Add series from:",
        "• Station tab — select a variable and click “+ Add to plot”",
        "• Statistics point-series card — click “+ Add to plot”",
        "• Right-click a grid cell on a time-varying map layer → “Add to plot”",
        "Multiple series overlay here with a shared time axis and legend.",
    ];
    for (i, line) in lines.iter().enumerate() {
        painter.text(
            Pos2::new(rect.center().x, rect.top() + 142.0 + i as f32 * 18.0),
            Align2::CENTER_CENTER,
            *line,
            FontId::proportional(11.5),
            if i == 0 {
                palette.text_secondary
            } else {
                palette.text_disabled
            },
        );
    }
}

fn show_plot(
    ui: &mut egui::Ui,
    palette: Palette,
    state: &ComparisonPlotState,
    width: f32,
    height: f32,
) {
    let (rect, response) = ui.allocate_exact_size(
        Vec2::new(width.max(200.0), height.max(160.0)),
        Sense::hover(),
    );
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 4.0, palette.bg_canvas);
    painter.rect_stroke(
        rect,
        4.0,
        Stroke::new(1.0, palette.border_subtle),
        egui::StrokeKind::Inside,
    );
    let inner = Rect::from_min_max(
        Pos2::new(rect.left() + 52.0, rect.top() + 14.0),
        Pos2::new(rect.right() - 12.0, rect.bottom() - 28.0),
    );
    if inner.width() < 20.0 || inner.height() < 20.0 {
        return;
    }
    let Some((t0, t1)) = state.time_domain() else {
        painter.text(
            rect.center(),
            Align2::CENTER_CENTER,
            "No timestamps in selected series",
            FontId::proportional(12.0),
            palette.text_disabled,
        );
        return;
    };
    let (y0, y1) = if state.normalize {
        (0.0, 1.0)
    } else {
        match state.value_domain() {
            Some(d) => d,
            None => {
                painter.text(
                    rect.center(),
                    Align2::CENTER_CENTER,
                    "All selected series are NaN / missing",
                    FontId::proportional(12.0),
                    palette.text_disabled,
                );
                return;
            }
        }
    };

    // Horizontal grid + y-axis labels.
    for i in 0..=4 {
        let frac = i as f32 / 4.0;
        let y = egui::lerp(inner.bottom()..=inner.top(), frac);
        painter.line_segment(
            [Pos2::new(inner.left(), y), Pos2::new(inner.right(), y)],
            Stroke::new(1.0, palette.border_subtle.linear_multiply(0.55)),
        );
        let val = y0 + (y1 - y0) * frac as f64;
        painter.text(
            Pos2::new(inner.left() - 5.0, y),
            Align2::RIGHT_CENTER,
            fmt_val(val),
            FontId::monospace(9.5),
            palette.text_disabled,
        );
    }
    // Vertical grid + time labels.
    for i in 0..=4 {
        let frac = i as f32 / 4.0;
        let x = egui::lerp(inner.left()..=inner.right(), frac);
        painter.line_segment(
            [Pos2::new(x, inner.top()), Pos2::new(x, inner.bottom())],
            Stroke::new(1.0, palette.border_subtle.linear_multiply(0.35)),
        );
        if i == 0 || i == 4 {
            let t = t0 + (t1 - t0) * frac as f64;
            let iso = format_secs_utc(t);
            painter.text(
                Pos2::new(x, rect.bottom() - 6.0),
                if i == 0 {
                    Align2::LEFT_BOTTOM
                } else {
                    Align2::RIGHT_BOTTOM
                },
                short_iso(&iso),
                FontId::monospace(9.0),
                palette.text_disabled,
            );
        }
    }

    let x_for = |t: f64| -> f32 {
        let frac = ((t - t0) / (t1 - t0).max(1e-12)).clamp(0.0, 1.0) as f32;
        egui::lerp(inner.left()..=inner.right(), frac)
    };
    let y_for = |s: &ComparisonSeries, v: f64| -> f32 {
        let (lo, hi) = if state.normalize {
            let st = s.stats();
            if st.finite == 0 || (st.max - st.min).abs() < 1e-12 {
                (st.min, st.min + 1.0)
            } else {
                (st.min, st.max)
            }
        } else {
            (y0, y1)
        };
        let frac = ((v - lo) / (hi - lo).max(1e-12)).clamp(0.0, 1.0) as f32;
        egui::lerp(inner.bottom()..=inner.top(), frac)
    };

    // Draw each series line with NaN gaps.
    for s in &state.series {
        let color = s.color32();
        let stroke = Stroke::new(1.8, color);
        let n = s.values.len().min(s.axis.values_secs.len());
        let mut seg: Vec<Pos2> = Vec::new();
        let mut points: Vec<Pos2> = Vec::new();
        for i in 0..n {
            let v = s.values[i];
            if v.is_finite() {
                let p = Pos2::new(x_for(s.axis.values_secs[i]), y_for(s, v));
                seg.push(p);
                points.push(p);
            } else {
                if seg.len() >= 2 {
                    painter.add(egui::Shape::line(std::mem::take(&mut seg), stroke));
                } else {
                    seg.clear();
                }
            }
        }
        if seg.len() >= 2 {
            painter.add(egui::Shape::line(seg, stroke));
        }
        if n <= 60 {
            for p in points {
                painter.circle_filled(p, 2.4, color);
            }
        }
    }

    // Hover crosshair + per-series nearest values tooltip.
    let mut hover_text: Vec<(Color32, String)> = Vec::new();
    let mut hover_cursor: Option<Pos2> = None;
    if let Some(pos) = response.hover_pos()
        && inner.contains(pos)
    {
        let frac = ((pos.x - inner.left()) / inner.width().max(1.0)).clamp(0.0, 1.0);
        let t_hover = t0 + (t1 - t0) * frac as f64;
        let x = x_for(t_hover);
        painter.line_segment(
            [Pos2::new(x, inner.top()), Pos2::new(x, inner.bottom())],
            Stroke::new(1.0, Color32::from_rgba_unmultiplied(245, 190, 60, 180)),
        );
        hover_cursor = Some(Pos2::new(x, pos.y));
        hover_text.push((palette.text_primary, short_iso(&format_secs_utc(t_hover))));
        for s in &state.series {
            let n = s.values.len().min(s.axis.values_secs.len());
            if n == 0 {
                continue;
            }
            let Some(idx) = nearest_index(&s.axis.values_secs[..n], t_hover) else {
                continue;
            };
            let v = s.values[idx];
            let txt = if v.is_finite() {
                painter.circle_filled(
                    Pos2::new(x_for(s.axis.values_secs[idx]), y_for(s, v)),
                    3.6,
                    s.color32(),
                );
                format!(
                    "{}: {} {}",
                    s.label,
                    fmt_val(v),
                    if s.units.is_empty() { "" } else { &s.units }
                )
            } else {
                format!("{}: NaN", s.label)
            };
            hover_text.push((s.color32(), txt.trim_end().to_string()));
        }
    }
    if let Some(cur) = hover_cursor {
        painter.circle_stroke(
            cur,
            4.0,
            Stroke::new(1.0, Color32::from_rgba_unmultiplied(245, 190, 60, 160)),
        );
    }
    if !hover_text.is_empty() {
        response.on_hover_ui(|ui| {
            ui.spacing_mut().item_spacing.y = 2.0;
            for (i, (color, text)) in hover_text.iter().enumerate() {
                ui.horizontal(|ui| {
                    if i == 0 {
                        ui.label(RichText::new(text).strong().monospace().size(11.0));
                    } else {
                        let (sw, _) = ui.allocate_exact_size(Vec2::new(8.0, 8.0), Sense::hover());
                        ui.painter().rect_filled(sw, CornerRadius::same(2), *color);
                        ui.label(RichText::new(text).monospace().size(11.0));
                    }
                });
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn axis(vals: &[f64]) -> TimeAxis {
        TimeAxis {
            values_secs: vals.to_vec(),
            bnds_secs: None,
            units: "seconds since 2025-07-15 00:00:00".into(),
            calendar: "standard".into(),
        }
    }

    #[test]
    fn add_dedupes_and_assigns_distinct_colors() {
        let mut st = ComparisonPlotState::default();
        assert!(!st.open);
        let r = st.add(
            "a".into(),
            "A".into(),
            "file.nc".into(),
            "m".into(),
            axis(&[0.0, 60.0]),
            vec![1.0, 2.0],
        );
        assert_eq!(r, AddSeriesResult::Added);
        assert!(st.open);
        assert_eq!(st.series[0].color, SERIES_COLORS[0]);
        let r2 = st.add(
            "b".into(),
            "B".into(),
            String::new(),
            "m".into(),
            axis(&[0.0, 60.0]),
            vec![3.0, 4.0],
        );
        assert_eq!(r2, AddSeriesResult::Added);
        assert_ne!(st.series[0].color, st.series[1].color);
        let dup = st.add(
            "a".into(),
            "A".into(),
            String::new(),
            "m".into(),
            axis(&[0.0, 60.0]),
            vec![9.0],
        );
        assert_eq!(dup, AddSeriesResult::Duplicate);
        assert_eq!(st.series.len(), 2);
        assert_eq!(st.series[0].values, vec![1.0, 2.0]);
        st.remove("a");
        assert_eq!(st.series.len(), 1);
        assert_eq!(st.series[0].id, "b");
        st.clear();
        assert!(st.series.is_empty());
    }

    #[test]
    fn stats_and_domains_handle_nan_and_constant() {
        let s = ComparisonSeries {
            id: "s".into(),
            label: "S".into(),
            subtitle: String::new(),
            units: "m".into(),
            color: [1, 2, 3],
            axis: axis(&[100.0, 160.0, 220.0]),
            values: vec![1.0, f64::NAN, 3.0],
        };
        let st = s.stats();
        assert_eq!(st.finite, 2);
        assert_eq!(st.total, 3);
        assert_eq!(st.min, 1.0);
        assert_eq!(st.max, 3.0);
        assert_eq!(st.mean, 2.0);
        assert_eq!(st.last, Some(3.0));
        let mut state = ComparisonPlotState::default();
        state.series.push(s);
        assert_eq!(state.time_domain(), Some((100.0, 220.0)));
        let (lo, hi) = state.value_domain().unwrap();
        assert!(lo < 1.0 && hi > 3.0);
        let flat = ComparisonSeries {
            id: "f".into(),
            label: "F".into(),
            subtitle: String::new(),
            units: String::new(),
            color: [0, 0, 0],
            axis: axis(&[5.0, 5.0]),
            values: vec![2.0, 2.0],
        };
        let mut state2 = ComparisonPlotState::default();
        state2.series.push(flat);
        let (lo, hi) = state2.time_domain().unwrap();
        assert!(lo < 5.0 && hi > 5.0);
        let (vlo, vhi) = state2.value_domain().unwrap();
        assert!(vlo < 2.0 && vhi > 2.0);
    }

    #[test]
    fn window_height_stays_stable_across_frames() {
        let ctx = egui::Context::default();
        let mut state = ComparisonPlotState {
            open: true,
            ..Default::default()
        };
        let raw = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1536.0, 864.0))),
            ..Default::default()
        };
        let palette = Palette::DARK;
        let mut heights = Vec::new();
        let mut widths = Vec::new();
        for _ in 0..8 {
            let mut out = ctx.run_ui(raw.clone(), |ui| {
                let ctx = ui.ctx().clone();
                show_comparison_window(&ctx, palette, &mut state);
            });
            out.textures_delta.clear();
            if let Some(r) = state.last_normal_rect {
                heights.push(r.height());
                widths.push(r.width());
            }
        }
        assert!(!heights.is_empty());
        assert!(
            heights.iter().all(|&h| (h - 560.0).abs() < 1.0),
            "window height should stay near default 560, got {heights:?}"
        );
        assert!(
            widths.iter().all(|&w| (w - 820.0).abs() < 1.0),
            "window width should stay near default 820, got {widths:?}"
        );
        // adding a series must keep the window stable too
        state.add(
            "a".into(),
            "A".into(),
            "x.nc".into(),
            "m".into(),
            axis(&[0.0, 60.0, 120.0]),
            vec![1.0, 2.0, 3.0],
        );
        let mut heights2 = Vec::new();
        let mut widths2 = Vec::new();
        let first_rect = state.last_normal_rect;
        for _ in 0..8 {
            let mut out = ctx.run_ui(raw.clone(), |ui| {
                let ctx = ui.ctx().clone();
                show_comparison_window(&ctx, palette, &mut state);
            });
            out.textures_delta.clear();
            if let Some(r) = state.last_normal_rect {
                heights2.push(r.height());
                widths2.push(r.width());
            }
        }
        assert!(
            heights2.iter().all(|&h| (h - 560.0).abs() < 1.0),
            "window height should stay stable with a series, got {heights2:?}"
        );
        assert!(
            widths2.iter().all(|&w| (w - 820.0).abs() < 1.0),
            "window width should stay stable with a series, got {widths2:?}"
        );
        // Maximize then restore must not feed a larger outer rect back into content sizing.
        state.maximized = true;
        for _ in 0..3 {
            let mut out = ctx.run_ui(raw.clone(), |ui| {
                let ctx = ui.ctx().clone();
                show_comparison_window(&ctx, palette, &mut state);
            });
            out.textures_delta.clear();
        }
        state.maximized = false;
        state.pending_restore = state.last_normal_rect;
        let mut heights3 = Vec::new();
        let mut widths3 = Vec::new();
        let mut mins3 = Vec::new();
        for _ in 0..4 {
            let mut out = ctx.run_ui(raw.clone(), |ui| {
                let ctx = ui.ctx().clone();
                show_comparison_window(&ctx, palette, &mut state);
            });
            out.textures_delta.clear();
            if let Some(r) = state.last_normal_rect {
                heights3.push(r.height());
                widths3.push(r.width());
                mins3.push((r.min.x, r.min.y));
            }
        }
        assert!(
            heights3.iter().all(|&h| (h - 560.0).abs() < 1.0),
            "restore should return to 560 height, got {heights3:?}"
        );
        assert!(
            widths3.iter().all(|&w| (w - 820.0).abs() < 1.0),
            "restore should return to 820 width, got {widths3:?}"
        );
        let expected_min = first_rect.unwrap().min;
        assert!(
            mins3.iter().all(|&(x, y)| (x - expected_min.x).abs() < 1.0
                && (y - expected_min.y).abs() < 1.0),
            "restore should return to saved position {expected_min:?}, got {mins3:?}"
        );
    }

    #[test]
    fn nearest_index_picks_closest_sample() {
        let times = [0.0, 600.0, 1200.0];
        assert_eq!(nearest_index(&times, -100.0), Some(0));
        assert_eq!(nearest_index(&times, 149.0), Some(0));
        assert_eq!(nearest_index(&times, 400.0), Some(1));
        assert_eq!(nearest_index(&times, 1200.0), Some(2));
        assert_eq!(nearest_index(&[], 0.0), None);
    }
}
