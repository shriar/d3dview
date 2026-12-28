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
use crate::theme::Palette;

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

fn chart_title(state: &ComparisonPlotState) -> String {
    if state.series.is_empty() {
        return "Time-series comparison".into();
    }
    if state.series.len() == 1 {
        return state.series[0].label.clone();
    }
    let mut common_suffix: Option<&str> = None;
    let mut prefixes: Vec<&str> = Vec::new();
    for s in &state.series {
        let Some((prefix, suffix)) = s.label.split_once(" @ ") else {
            return "Time-series comparison".into();
        };
        match common_suffix {
            Some(prev) if prev != suffix => return "Time-series comparison".into(),
            None => common_suffix = Some(suffix),
            _ => {}
        }
        prefixes.push(prefix);
    }
    if let Some(suffix) = common_suffix {
        let title = format!("{suffix} — {}", prefixes.join(", "));
        if title.chars().count() <= 72 {
            return title;
        }
    }
    "Time-series comparison".into()
}

fn chart_subtitle(state: &ComparisonPlotState, t0: f64, t1: f64) -> String {
    let start = short_iso(&format_secs_utc(t0));
    let end = short_iso(&format_secs_utc(t1));
    let unit_note = if state.normalize {
        " · normalized 0–1"
    } else {
        ""
    };
    let n = state.series.len();
    format!("{n} series · {start} → {end} UTC{unit_note}")
}

fn y_axis_label(state: &ComparisonPlotState) -> String {
    if state.normalize {
        return "Normalized value (0–1)".into();
    }
    let mut units: Vec<&str> = state
        .series
        .iter()
        .map(|s| s.units.trim())
        .filter(|u| !u.is_empty())
        .collect();
    units.sort_unstable();
    units.dedup();
    match units.as_slice() {
        [] => "Value".into(),
        [one] => format!("Value [{one}]"),
        _ => "Value (mixed units)".into(),
    }
}

fn nice_step(raw: f64) -> f64 {
    if !raw.is_finite() || raw <= 0.0 {
        return 1.0;
    }
    let exp = raw.log10().floor();
    let base = 10f64.powf(exp);
    let frac = raw / base;
    let nice = if frac <= 1.0 {
        1.0
    } else if frac <= 2.0 {
        2.0
    } else if frac <= 2.5 {
        2.5
    } else if frac <= 5.0 {
        5.0
    } else {
        10.0
    };
    nice * base
}

/// Computes a nice y domain and tick positions. Returns `(lo, hi, step, ticks)`.
fn value_ticks_for(state: &ComparisonPlotState, lo: f64, hi: f64) -> (f64, f64, f64, Vec<f64>) {
    if state.normalize {
        let ticks = vec![0.0, 0.25, 0.5, 0.75, 1.0];
        return (0.0, 1.0, 0.25, ticks);
    }
    let span = (hi - lo).abs();
    if !span.is_finite() || span <= 1e-12 {
        let base = if lo.is_finite() { lo } else { 0.0 };
        let pad = if base.abs() > 1.0 {
            base.abs() * 0.05
        } else {
            0.5
        };
        let nlo = base - pad;
        let nhi = base + pad;
        let step = nice_step((nhi - nlo) / 4.0);
        let ticks = vec![nlo, nlo + step, nlo + 2.0 * step, nlo + 3.0 * step, nhi];
        return (nlo, nhi, step, ticks);
    }
    let step = nice_step(span / 4.0);
    let nlo = (lo / step).floor() * step;
    let nhi = (hi / step).ceil() * step;
    let count = ((nhi - nlo) / step).round().clamp(1.0, 10.0) as usize;
    let ticks: Vec<f64> = (0..=count).map(|i| nlo + step * i as f64).collect();
    (nlo, nhi, step, ticks)
}

fn decimals_for_step(step: f64) -> usize {
    let s = step.abs();
    if !s.is_finite() || s <= 0.0 {
        return 2;
    }
    let mut v = s;
    let mut d = 0usize;
    while d < 6 && (v - v.round()).abs() > 1e-6 * (1.0 + v.abs()) {
        v *= 10.0;
        d += 1;
    }
    d
}

fn fmt_axis_value(v: f64, step: f64) -> String {
    if !v.is_finite() {
        return "NaN".into();
    }
    if v.abs() < step.abs().max(1e-12) * 1e-6 {
        let d = decimals_for_step(step);
        return format!("{:.*}", d, 0.0);
    }
    if v.abs() >= 100_000.0 || (v != 0.0 && v.abs() < 0.0001) {
        return format!("{v:.3e}");
    }
    format!("{:.*}", decimals_for_step(step), v)
}

fn format_time_tick(t: f64, span: f64) -> String {
    let iso = format_secs_utc(t);
    let s = iso.replace('T', " ").replace('Z', "");
    if s.len() < 19 {
        return s;
    }
    if span <= 6.0 * 3600.0 {
        s[11..16].to_string()
    } else if span <= 2.0 * 86400.0 {
        format!("{} {}", &s[5..10], &s[11..16])
    } else if span <= 120.0 * 86400.0 {
        s[5..10].to_string()
    } else {
        s[..10].to_string()
    }
}

fn time_ticks(t0: f64, t1: f64, target: usize) -> Vec<(f64, String)> {
    let span = t1 - t0;
    let target = target.max(2);
    if !span.is_finite() || span <= 0.0 {
        return vec![(t0, format_time_tick(t0, 0.0))];
    }
    let candidates = [
        1.0,
        5.0,
        10.0,
        15.0,
        30.0,
        60.0,
        120.0,
        300.0,
        600.0,
        900.0,
        1800.0,
        3600.0,
        7200.0,
        10800.0,
        21600.0,
        43200.0,
        86400.0,
        2.0 * 86400.0,
        3.0 * 86400.0,
        4.0 * 86400.0,
        5.0 * 86400.0,
        6.0 * 86400.0,
        7.0 * 86400.0,
        10.0 * 86400.0,
        14.0 * 86400.0,
        30.0 * 86400.0,
        90.0 * 86400.0,
        180.0 * 86400.0,
        365.0 * 86400.0,
    ];
    let raw = span / (target.saturating_sub(1)) as f64;
    let mut step = candidates
        .iter()
        .copied()
        .find(|&c| c >= raw)
        .unwrap_or_else(|| nice_step(raw));
    if step <= 0.0 {
        step = 86400.0;
    }
    // Keep ticks within a reasonable count when the candidate list is exhausted.
    while span / step > target as f64 + 2.0 {
        step *= 2.0;
    }
    let first = (t0 / step).ceil() * step;
    let mut ticks = Vec::new();
    let mut t = first;
    let mut guard = 0;
    while t <= t1 + step * 1e-6 && guard < 32 {
        ticks.push((t, format_time_tick(t, span)));
        t += step;
        guard += 1;
    }
    if ticks.len() < 2 {
        ticks = vec![
            (t0, format_time_tick(t0, span)),
            (t1, format_time_tick(t1, span)),
        ];
    }
    ticks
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

#[derive(Debug, Clone, Copy, Default)]
pub struct ComparisonPlotActions {
    pub export_png: bool,
}

/// Renders the floating comparison window (no-op when closed).
pub fn show_comparison_window(
    ctx: &egui::Context,
    palette: Palette,
    state: &mut ComparisonPlotState,
) -> ComparisonPlotActions {
    let mut actions = ComparisonPlotActions::default();
    if !state.open {
        return actions;
    }
    let mut open = state.open;
    let content_rect = ctx.content_rect();
    let mut toggle_maximize = false;
    let mut clear_all = false;
    let mut close_window = false;
    let default_outer = Rect::from_center_size(
        content_rect.center(),
        Vec2::new(
            (content_rect.width() - 80.0).clamp(640.0, 860.0),
            (content_rect.height() - 80.0).clamp(420.0, 590.0),
        ),
    );
    let mut win = egui::Window::new("Time-series comparison")
        .id(egui::Id::unique("comparison_plot_window"))
        .open(&mut open)
        .collapsible(false)
        .resizable(!state.maximized)
        .default_rect(default_outer)
        .min_width(640.0)
        .min_height(420.0);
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
                RichText::new(format!("{} series", state.series.len()))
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
                if close_button(ui, "Close comparison plot").clicked() {
                    close_window = true;
                }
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
                    .add_enabled(!state.series.is_empty(), egui::Button::new("Export PNG…"))
                    .on_hover_text("Save the comparison plot as a high-resolution PNG")
                    .clicked()
                {
                    actions.export_png = true;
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

        let margin = 8.0_f32;
        let content_w = (inner_w - 2.0 * margin).max(300.0);
        let content_h = (body_h - 2.0 * margin - 8.0).max(120.0);
        let legend_w = if content_w > 760.0 {
            250.0
        } else if content_w > 660.0 {
            230.0
        } else {
            (content_w * 0.34).clamp(190.0, 230.0)
        };
        let plot_w = (content_w - legend_w - 38.0).max(220.0);
        Frame::NONE
            .fill(palette.bg_canvas)
            .stroke(Stroke::new(1.0, palette.border_subtle))
            .corner_radius(CornerRadius::same(4))
            .inner_margin(Margin::same(8))
            .show(ui, |ui| {
                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    ui.allocate_ui_with_layout(
                        Vec2::new(plot_w, content_h),
                        Layout::top_down(egui::Align::Min),
                        |ui| {
                            ui.set_min_size(Vec2::new(plot_w, content_h));
                            show_plot(ui, palette, state, plot_w, content_h);
                        },
                    );
                    ui.separator();
                    ui.allocate_ui_with_layout(
                        Vec2::new(legend_w, content_h),
                        Layout::top_down(egui::Align::Min),
                        |ui| {
                            ui.set_min_size(Vec2::new(legend_w, content_h));
                            show_legend(ui, palette, state);
                        },
                    );
                });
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
    state.open = open && !close_window;
    actions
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

fn fit_text_egui(painter: &egui::Painter, text: &str, font: FontId, max_w: f32) -> String {
    if max_w <= 8.0 {
        return String::new();
    }
    let width = |t: &str| {
        painter
            .layout_no_wrap(t.to_string(), font.clone(), Color32::WHITE)
            .size()
            .x
    };
    if width(text) <= max_w {
        return text.to_string();
    }
    let ell = "…";
    let ell_w = width(ell);
    let mut out = String::new();
    for ch in text.chars() {
        let mut trial = out.clone();
        trial.push(ch);
        if width(&trial) + ell_w > max_w {
            break;
        }
        out = trial;
    }
    while !out.is_empty() && width(&out) + ell_w > max_w {
        out.pop();
    }
    out.push_str(ell);
    out
}

fn show_legend(ui: &mut egui::Ui, palette: Palette, state: &mut ComparisonPlotState) {
    ui.horizontal(|ui| {
        ui.label(
            RichText::new("Legend")
                .strong()
                .size(11.5)
                .color(palette.text_secondary),
        );
        ui.with_layout(Layout::right_to_left(egui::Align::Center), |ui| {
            ui.label(
                RichText::new(format!("{} series", state.series.len()))
                    .size(10.0)
                    .color(palette.text_disabled),
            );
        });
    });
    ui.separator();
    egui::ScrollArea::vertical()
        .id_salt("comparison_legend_scroll")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            let mut to_remove: Option<String> = None;
            let close_w = 24.0_f32;
            let swatch_w = 24.0_f32;
            for s in &state.series {
                let st = s.stats();
                let text_w = (ui.available_width() - close_w - swatch_w - 8.0).max(72.0);
                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    let (swatch, _) = ui.allocate_exact_size(Vec2::new(18.0, 12.0), Sense::hover());
                    let cy = swatch.center().y;
                    ui.painter().line_segment(
                        [
                            egui::pos2(swatch.left(), cy),
                            egui::pos2(swatch.right(), cy),
                        ],
                        Stroke::new(2.4, s.color32()),
                    );
                    ui.painter()
                        .circle_filled(swatch.center(), 2.6, s.color32());
                    ui.allocate_ui_with_layout(
                        Vec2::new(text_w, 1.0),
                        Layout::top_down(egui::Align::Min),
                        |ui| {
                            ui.set_width(text_w);
                            ui.add(
                                egui::Label::new(
                                    RichText::new(&s.label)
                                        .strong()
                                        .size(11.5)
                                        .color(palette.text_primary),
                                )
                                .truncate(),
                            )
                            .on_hover_text(&s.label);
                            if !s.subtitle.is_empty() {
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(&s.subtitle)
                                            .size(9.5)
                                            .color(palette.text_disabled),
                                    )
                                    .truncate(),
                                )
                                .on_hover_text(&s.subtitle);
                            }
                            if st.finite == 0 {
                                ui.add(
                                    egui::Label::new(
                                        RichText::new("All timesteps NaN / missing")
                                            .size(10.0)
                                            .color(palette.status_warn),
                                    )
                                    .truncate(),
                                );
                            } else {
                                let unit = if s.units.is_empty() {
                                    String::new()
                                } else {
                                    format!(" {}", s.units)
                                };
                                let line1 =
                                    format!("min {} · max {}", fmt_val(st.min), fmt_val(st.max));
                                let line2 = format!("mean {}{unit}", fmt_val(st.mean));
                                let line3 = format!(
                                    "last {} · finite {}/{}",
                                    st.last.map(fmt_val).unwrap_or_else(|| "NaN".into()),
                                    st.finite,
                                    st.total
                                );
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(&line1)
                                            .monospace()
                                            .size(9.5)
                                            .color(palette.text_secondary),
                                    )
                                    .truncate(),
                                )
                                .on_hover_text(&line1);
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(&line2)
                                            .monospace()
                                            .size(9.5)
                                            .color(palette.text_secondary),
                                    )
                                    .truncate(),
                                )
                                .on_hover_text(&line2);
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(&line3)
                                            .monospace()
                                            .size(9.5)
                                            .color(palette.text_disabled),
                                    )
                                    .truncate(),
                                )
                                .on_hover_text(&line3);
                            }
                        },
                    );
                    if close_button(ui, "Remove series").clicked() {
                        to_remove = Some(s.id.clone());
                    }
                });
                ui.separator();
            }
            if let Some(id) = to_remove {
                state.remove(&id);
            }
        });
}

fn show_plot(
    ui: &mut egui::Ui,
    palette: Palette,
    state: &ComparisonPlotState,
    width: f32,
    height: f32,
) {
    let (rect, response) = ui.allocate_exact_size(
        Vec2::new(width.max(200.0), height.max(140.0)),
        Sense::hover(),
    );
    let painter = ui.painter_at(rect);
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
    let Some((vlo, vhi)) = state.value_domain() else {
        painter.text(
            rect.center(),
            Align2::CENTER_CENTER,
            "All selected series are NaN / missing",
            FontId::proportional(12.0),
            palette.text_disabled,
        );
        return;
    };
    let (ylo, yhi, ystep, yticks) = value_ticks_for(state, vlo, vhi);

    // Header: title + subtitle + axis titles (ellipsized on narrow windows).
    let title_text = fit_text_egui(
        &painter,
        &chart_title(state),
        FontId::proportional(14.0),
        (rect.width() - 16.0).max(80.0),
    );
    painter.text(
        Pos2::new(rect.center().x, rect.top() + 8.0),
        Align2::CENTER_TOP,
        title_text,
        FontId::proportional(14.0),
        palette.text_primary,
    );
    let subtitle_text = fit_text_egui(
        &painter,
        &chart_subtitle(state, t0, t1),
        FontId::proportional(9.5),
        (rect.width() - 16.0).max(80.0),
    );
    painter.text(
        Pos2::new(rect.center().x, rect.top() + 27.0),
        Align2::CENTER_TOP,
        subtitle_text,
        FontId::proportional(9.5),
        palette.text_secondary,
    );

    let top_pad = 54.0_f32;
    let bottom_pad = 44.0_f32;
    let left_pad = 62.0_f32.min((width * 0.28).max(44.0));
    let inner = Rect::from_min_max(
        Pos2::new(rect.left() + left_pad, rect.top() + top_pad),
        Pos2::new(rect.right() - 10.0, rect.bottom() - bottom_pad),
    );
    if inner.width() < 40.0 || inner.height() < 36.0 {
        return;
    }
    let ylabel = fit_text_egui(
        &painter,
        &y_axis_label(state),
        FontId::proportional(10.0),
        (inner.width() - 8.0).max(60.0),
    );
    painter.text(
        Pos2::new(inner.left(), inner.top() - 6.0),
        Align2::LEFT_BOTTOM,
        ylabel,
        FontId::proportional(10.0),
        palette.text_secondary,
    );
    painter.text(
        Pos2::new(inner.center().x, rect.bottom() - 5.0),
        Align2::CENTER_BOTTOM,
        "Time (UTC)",
        FontId::proportional(10.0),
        palette.text_secondary,
    );

    let x_for = |t: f64| -> f32 {
        let frac = ((t - t0) / (t1 - t0).max(1e-12)).clamp(0.0, 1.0) as f32;
        egui::lerp(inner.left()..=inner.right(), frac)
    };
    let y_for_val = |v: f64| -> f32 {
        let frac = ((v - ylo) / (yhi - ylo).max(1e-12)).clamp(0.0, 1.0) as f32;
        egui::lerp(inner.bottom()..=inner.top(), frac)
    };
    let y_for = |s: &ComparisonSeries, v: f64| -> f32 {
        if state.normalize {
            let st = s.stats();
            let (lo, hi) = if st.finite == 0 || (st.max - st.min).abs() < 1e-12 {
                (st.min, st.min + 1.0)
            } else {
                (st.min, st.max)
            };
            let frac = ((v - lo) / (hi - lo).max(1e-12)).clamp(0.0, 1.0) as f32;
            egui::lerp(inner.bottom()..=inner.top(), frac)
        } else {
            y_for_val(v)
        }
    };

    let grid = Stroke::new(1.0, palette.border_subtle.linear_multiply(0.5));
    let axis = Stroke::new(1.0, palette.border_strong);
    // Horizontal grid + y ticks.
    for &yval in &yticks {
        let y = egui::lerp(
            inner.bottom()..=inner.top(),
            ((yval - ylo) / (yhi - ylo).max(1e-12)) as f32,
        );
        painter.line_segment(
            [Pos2::new(inner.left(), y), Pos2::new(inner.right(), y)],
            grid,
        );
        painter.line_segment(
            [Pos2::new(inner.left() - 4.0, y), Pos2::new(inner.left(), y)],
            axis,
        );
        painter.text(
            Pos2::new(inner.left() - 7.0, y),
            Align2::RIGHT_CENTER,
            fmt_axis_value(yval, ystep),
            FontId::monospace(9.5),
            palette.text_secondary,
        );
    }
    // Vertical grid + time ticks.
    let target = ((inner.width() / 80.0).floor() as usize).clamp(3, 7);
    let tticks = time_ticks(t0, t1, target);
    for (i, (t, label)) in tticks.iter().enumerate() {
        let x = x_for(*t);
        painter.line_segment(
            [Pos2::new(x, inner.top()), Pos2::new(x, inner.bottom())],
            grid,
        );
        painter.line_segment(
            [
                Pos2::new(x, inner.bottom()),
                Pos2::new(x, inner.bottom() + 4.0),
            ],
            axis,
        );
        let align = if i == 0 && x <= inner.left() + 1.0 {
            Align2::LEFT_TOP
        } else if i + 1 == tticks.len() && x >= inner.right() - 1.0 {
            Align2::RIGHT_TOP
        } else {
            Align2::CENTER_TOP
        };
        painter.text(
            Pos2::new(x, inner.bottom() + 7.0),
            align,
            label,
            FontId::monospace(9.0),
            palette.text_secondary,
        );
    }
    // Axis lines.
    painter.line_segment(
        [inner.left_top(), inner.left_bottom()],
        Stroke::new(1.0, palette.border_strong),
    );
    painter.line_segment(
        [inner.left_bottom(), inner.right_bottom()],
        Stroke::new(1.0, palette.border_strong),
    );

    // Series lines.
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
        if n <= 80 {
            for p in points {
                painter.circle_filled(p, 2.3, color);
            }
        }
    }

    // In-plot hover readout (no floating tooltip covering window chrome).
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
        let mut rows: Vec<(Color32, String)> = Vec::new();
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
                    3.4,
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
            rows.push((s.color32(), txt.trim_end().to_string()));
        }
        if !rows.is_empty() {
            let ts = format!(
                "{} UTC",
                format_secs_utc(t_hover).replace('T', " ").replace('Z', "")
            );
            let max_rows = ((inner.height() - 52.0) / 15.0).floor().max(1.0) as usize;
            let show_rows = rows.len().min(max_rows);
            let mut lines: Vec<(Option<Color32>, String)> = Vec::with_capacity(show_rows + 2);
            lines.push((None, ts));
            for (c, t) in rows.iter().take(show_rows) {
                lines.push((Some(*c), t.clone()));
            }
            if rows.len() > show_rows {
                lines.push((None, format!("+{} more series", rows.len() - show_rows)));
            }
            let max_chars = lines
                .iter()
                .map(|(_, t)| t.chars().count())
                .max()
                .unwrap_or(10);
            let box_w = ((max_chars as f32 * 5.8) + 22.0)
                .min(inner.width() - 16.0)
                .max(120.0);
            let box_h = lines.len() as f32 * 15.0 + 10.0;
            let box_rect = Rect::from_min_size(
                Pos2::new(inner.left() + 8.0, inner.top() + 8.0),
                Vec2::new(box_w, box_h),
            );
            painter.rect_filled(
                box_rect,
                CornerRadius::same(4),
                Color32::from_rgba_unmultiplied(
                    palette.bg_elevated.r(),
                    palette.bg_elevated.g(),
                    palette.bg_elevated.b(),
                    232,
                ),
            );
            painter.rect_stroke(
                box_rect,
                CornerRadius::same(4),
                Stroke::new(1.0, palette.border_strong),
                egui::StrokeKind::Inside,
            );
            let mut y = box_rect.top() + 6.0;
            for (c, text) in lines {
                if let Some(c) = c {
                    let r = Rect::from_min_size(
                        Pos2::new(box_rect.left() + 7.0, y + 3.0),
                        Vec2::new(7.0, 7.0),
                    );
                    painter.rect_filled(r, CornerRadius::same(1), c);
                    painter.text(
                        Pos2::new(box_rect.left() + 18.0, y),
                        Align2::LEFT_TOP,
                        text,
                        FontId::monospace(9.5),
                        palette.text_primary,
                    );
                } else {
                    painter.text(
                        Pos2::new(box_rect.left() + 7.0, y),
                        Align2::LEFT_TOP,
                        text,
                        FontId::monospace(9.5),
                        palette.text_secondary,
                    );
                }
                y += 15.0;
            }
        }
    }
}

// ---------------------------------------------------------------------------
// CPU PNG export renderer (no GPU/egui screen capture; fontdue text + PNG)
// ---------------------------------------------------------------------------

pub const EXPORT_WIDTH: u32 = 1600;
pub const EXPORT_HEIGHT: u32 = 1000;

#[derive(Clone, Copy)]
enum TextX {
    Left,
    Center,
    Right,
}

#[derive(Clone, Copy)]
enum TextY {
    Top,
    Middle,
    Bottom,
}

fn rgb_of(c: Color32) -> [u8; 3] {
    [c.r(), c.g(), c.b()]
}

struct Canvas {
    w: usize,
    h: usize,
    data: Vec<u8>,
}

impl Canvas {
    fn new(w: usize, h: usize, bg: Color32) -> Self {
        let [r, g, b] = rgb_of(bg);
        let mut data = vec![0u8; w * h * 4];
        for px in data.as_chunks_mut::<4>().0 {
            px[0] = r;
            px[1] = g;
            px[2] = b;
            px[3] = 255;
        }
        Self { w, h, data }
    }

    fn into_rgba(self) -> Vec<u8> {
        self.data
    }

    fn blend(&mut self, x: i32, y: i32, rgb: [u8; 3], alpha: f32) {
        if x < 0 || y < 0 || x >= self.w as i32 || y >= self.h as i32 {
            return;
        }
        let a = alpha.clamp(0.0, 1.0);
        if a <= 0.0 {
            return;
        }
        let i = ((y as usize) * self.w + x as usize) * 4;
        let inv = 1.0 - a;
        self.data[i] = (rgb[0] as f32 * a + self.data[i] as f32 * inv).round() as u8;
        self.data[i + 1] = (rgb[1] as f32 * a + self.data[i + 1] as f32 * inv).round() as u8;
        self.data[i + 2] = (rgb[2] as f32 * a + self.data[i + 2] as f32 * inv).round() as u8;
        self.data[i + 3] = 255;
    }

    fn fill_rect(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, color: Color32, alpha: f32) {
        let (xa, xb) = if x0 <= x1 { (x0, x1) } else { (x1, x0) };
        let (ya, yb) = if y0 <= y1 { (y0, y1) } else { (y1, y0) };
        let rgb = rgb_of(color);
        let x_start = xa.floor().max(0.0) as i32;
        let x_end = xb.ceil().min(self.w as f32) as i32;
        let y_start = ya.floor().max(0.0) as i32;
        let y_end = yb.ceil().min(self.h as f32) as i32;
        for y in y_start..y_end {
            for x in x_start..x_end {
                self.blend(x, y, rgb, alpha);
            }
        }
    }

    fn rect_stroke(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, color: Color32, thickness: f32) {
        let t = thickness.max(1.0);
        self.fill_rect(x0, y0, x1, y0 + t, color, 1.0);
        self.fill_rect(x0, y1 - t, x1, y1, color, 1.0);
        self.fill_rect(x0, y0, x0 + t, y1, color, 1.0);
        self.fill_rect(x1 - t, y0, x1, y1, color, 1.0);
    }

    fn line(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, color: Color32, width: f32) {
        let rgb = rgb_of(color);
        let half = (width * 0.5).max(0.5);
        let min_x = (x0.min(x1) - half - 1.0).floor() as i32;
        let max_x = (x0.max(x1) + half + 1.0).ceil() as i32;
        let min_y = (y0.min(y1) - half - 1.0).floor() as i32;
        let max_y = (y0.max(y1) + half + 1.0).ceil() as i32;
        let dx = x1 - x0;
        let dy = y1 - y0;
        let len2 = dx * dx + dy * dy;
        for y in min_y.max(0)..max_y.min(self.h as i32) {
            for x in min_x.max(0)..max_x.min(self.w as i32) {
                let px = x as f32 + 0.5;
                let py = y as f32 + 0.5;
                let t = if len2 > 1e-9 {
                    (((px - x0) * dx + (py - y0) * dy) / len2).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                let cx = x0 + t * dx;
                let cy = y0 + t * dy;
                let dist = ((px - cx).powi(2) + (py - cy).powi(2)).sqrt();
                let cov = (half + 0.5 - dist).clamp(0.0, 1.0);
                if cov > 0.0 {
                    self.blend(x, y, rgb, cov);
                }
            }
        }
    }

    fn circle(&mut self, cx: f32, cy: f32, radius: f32, color: Color32) {
        let rgb = rgb_of(color);
        let r = radius.max(0.5);
        let min_x = (cx - r - 1.0).floor() as i32;
        let max_x = (cx + r + 1.0).ceil() as i32;
        let min_y = (cy - r - 1.0).floor() as i32;
        let max_y = (cy + r + 1.0).ceil() as i32;
        for y in min_y.max(0)..max_y.min(self.h as i32) {
            for x in min_x.max(0)..max_x.min(self.w as i32) {
                let px = x as f32 + 0.5;
                let py = y as f32 + 0.5;
                let dist = ((px - cx).powi(2) + (py - cy).powi(2)).sqrt();
                let cov = (r + 0.5 - dist).clamp(0.0, 1.0);
                if cov > 0.0 {
                    self.blend(x, y, rgb, cov);
                }
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn text(
        &mut self,
        font: &fontdue::Font,
        x: f32,
        y: f32,
        ax: TextX,
        ay: TextY,
        text: &str,
        px: f32,
        color: Color32,
    ) {
        if text.is_empty() {
            return;
        }
        let [r, g, b] = rgb_of(color);
        let bmp = d3d_render::rasterize_text(font, text, px, [r, g, b]);
        let bw = bmp.width as f32;
        let bh = bmp.height as f32;
        let ox = match ax {
            TextX::Left => x,
            TextX::Center => x - bw * 0.5,
            TextX::Right => x - bw,
        };
        let oy = match ay {
            TextY::Top => y,
            TextY::Middle => y - bh * 0.5,
            TextY::Bottom => y - bh,
        };
        let ix = ox.round() as i32;
        let iy = oy.round() as i32;
        let rgb = [r, g, b];
        for row in 0..bmp.height {
            for col in 0..bmp.width {
                let a = bmp.rgba[((row * bmp.width + col) * 4 + 3) as usize] as f32 / 255.0;
                if a > 0.0 {
                    self.blend(ix + col as i32, iy + row as i32, rgb, a);
                }
            }
        }
    }
}

fn measure_text(font: &fontdue::Font, text: &str, px: f32) -> f32 {
    text.chars()
        .map(|ch| font.metrics(ch, px).advance_width)
        .sum()
}

fn fit_text(font: &fontdue::Font, text: &str, px: f32, max_w: f32) -> String {
    if measure_text(font, text, px) <= max_w {
        return text.to_string();
    }
    let ell = "…";
    let ell_w = measure_text(font, ell, px);
    let mut out = String::new();
    for ch in text.chars() {
        let mut trial = out.clone();
        trial.push(ch);
        if measure_text(font, &trial, px) + ell_w > max_w {
            break;
        }
        out = trial;
    }
    out.push_str(ell);
    out
}

/// Renders the comparison plot to RGBA (used by PNG export and tests).
pub fn render_comparison_rgba(
    state: &ComparisonPlotState,
    palette: Palette,
    width: u32,
    height: u32,
) -> Result<Vec<u8>, String> {
    if state.series.is_empty() {
        return Err("No series to export — add at least one time series first.".into());
    }
    let Some((t0, t1)) = state.time_domain() else {
        return Err("No timestamps in selected series.".into());
    };
    let Some((vlo, vhi)) = state.value_domain() else {
        return Err("All selected series are NaN / missing.".into());
    };
    let (w, h) = (width.max(320) as usize, height.max(220) as usize);
    let mut c = Canvas::new(w, h, palette.bg_panel);
    let wf = w as f32;
    let hf = h as f32;
    let margin = 18.0_f32;
    let chart_x0 = margin;
    let chart_y0 = margin;
    let chart_x1 = wf - margin;
    let chart_y1 = hf - margin;
    c.fill_rect(
        chart_x0,
        chart_y0,
        chart_x1,
        chart_y1,
        palette.bg_canvas,
        1.0,
    );
    c.rect_stroke(
        chart_x0,
        chart_y0,
        chart_x1,
        chart_y1,
        palette.border_subtle,
        1.2,
    );
    let legend_w = 360.0_f32.min((wf * 0.30).max(240.0));
    let legend_x = chart_x1 - legend_w;
    c.line(
        legend_x,
        chart_y0 + 14.0,
        legend_x,
        chart_y1 - 14.0,
        palette.border_subtle,
        1.0,
    );
    let plot_left = chart_x0 + 84.0;
    let plot_right = legend_x - 34.0;
    let plot_top = chart_y0 + 84.0;
    let plot_bottom = chart_y1 - 66.0;
    let font = d3d_render::load_inter_font();

    c.text(
        &font,
        (plot_left + plot_right) * 0.5,
        chart_y0 + 18.0,
        TextX::Center,
        TextY::Top,
        &fit_text(
            &font,
            &chart_title(state),
            24.0,
            (plot_right - plot_left - 24.0).max(120.0),
        ),
        24.0,
        palette.text_primary,
    );
    c.text(
        &font,
        (plot_left + plot_right) * 0.5,
        chart_y0 + 50.0,
        TextX::Center,
        TextY::Top,
        &fit_text(
            &font,
            &chart_subtitle(state, t0, t1),
            12.5,
            (plot_right - plot_left - 24.0).max(120.0),
        ),
        12.5,
        palette.text_secondary,
    );
    c.text(
        &font,
        plot_left,
        plot_top - 20.0,
        TextX::Left,
        TextY::Bottom,
        &y_axis_label(state),
        12.0,
        palette.text_secondary,
    );
    c.text(
        &font,
        (plot_left + plot_right) * 0.5,
        chart_y1 - 14.0,
        TextX::Center,
        TextY::Bottom,
        "Time (UTC)",
        12.5,
        palette.text_secondary,
    );

    let (ylo, yhi, ystep, yticks) = value_ticks_for(state, vlo, vhi);
    let x_for = |t: f64| -> f32 {
        let frac = ((t - t0) / (t1 - t0).max(1e-12)).clamp(0.0, 1.0) as f32;
        plot_left + (plot_right - plot_left) * frac
    };
    let y_for_val = |v: f64| -> f32 {
        let frac = ((v - ylo) / (yhi - ylo).max(1e-12)).clamp(0.0, 1.0) as f32;
        plot_bottom - (plot_bottom - plot_top) * frac
    };
    let y_for = |s: &ComparisonSeries, v: f64| -> f32 {
        if state.normalize {
            let st = s.stats();
            let (lo, hi) = if st.finite == 0 || (st.max - st.min).abs() < 1e-12 {
                (st.min, st.min + 1.0)
            } else {
                (st.min, st.max)
            };
            let frac = ((v - lo) / (hi - lo).max(1e-12)).clamp(0.0, 1.0) as f32;
            plot_bottom - (plot_bottom - plot_top) * frac
        } else {
            y_for_val(v)
        }
    };

    let grid = palette.border_subtle.gamma_multiply(0.55);
    let axis = palette.border_strong;
    for &yval in &yticks {
        let y = y_for_val(yval);
        c.line(plot_left, y, plot_right, y, grid, 1.0);
        c.line(plot_left - 6.0, y, plot_left, y, axis, 1.2);
        c.text(
            &font,
            plot_left - 11.0,
            y,
            TextX::Right,
            TextY::Middle,
            &fmt_axis_value(yval, ystep),
            12.5,
            palette.text_secondary,
        );
    }
    let target = (((plot_right - plot_left) / 120.0).floor() as usize).clamp(3, 7);
    let tticks = time_ticks(t0, t1, target);
    for (i, (t, label)) in tticks.iter().enumerate() {
        let x = x_for(*t);
        c.line(x, plot_top, x, plot_bottom, grid, 1.0);
        c.line(x, plot_bottom, x, plot_bottom + 6.0, axis, 1.2);
        let ax = if i == 0 && x <= plot_left + 1.0 {
            TextX::Left
        } else if i + 1 == tticks.len() && x >= plot_right - 1.0 {
            TextX::Right
        } else {
            TextX::Center
        };
        c.text(
            &font,
            x,
            plot_bottom + 10.0,
            ax,
            TextY::Top,
            label,
            12.0,
            palette.text_secondary,
        );
    }
    c.line(plot_left, plot_top, plot_left, plot_bottom, axis, 1.4);
    c.line(plot_left, plot_bottom, plot_right, plot_bottom, axis, 1.4);

    for s in &state.series {
        let color = s.color32();
        let n = s.values.len().min(s.axis.values_secs.len());
        let mut prev: Option<(f32, f32)> = None;
        for i in 0..n {
            let v = s.values[i];
            if !v.is_finite() {
                prev = None;
                continue;
            }
            let p = (x_for(s.axis.values_secs[i]), y_for(s, v));
            if let Some(q) = prev {
                c.line(q.0, q.1, p.0, p.1, color, 2.2);
            }
            prev = Some(p);
        }
        if n <= 80 {
            for i in 0..n {
                let v = s.values[i];
                if v.is_finite() {
                    c.circle(x_for(s.axis.values_secs[i]), y_for(s, v), 3.2, color);
                }
            }
        }
    }

    // Legend panel.
    let lx = legend_x + 18.0;
    let lr = chart_x1 - 14.0;
    c.text(
        &font,
        lx,
        chart_y0 + 18.0,
        TextX::Left,
        TextY::Top,
        "Legend",
        16.0,
        palette.text_secondary,
    );
    c.line(
        lx,
        chart_y0 + 44.0,
        lr,
        chart_y0 + 44.0,
        palette.border_subtle,
        1.0,
    );
    let mut y = chart_y0 + 58.0;
    let bottom_limit = chart_y1 - 16.0;
    let total = state.series.len();
    for (idx, s) in state.series.iter().enumerate() {
        let st = s.stats();
        let row_h = if s.subtitle.is_empty() { 58.0 } else { 74.0 };
        if y + row_h > bottom_limit {
            let remaining = total - idx;
            c.text(
                &font,
                lx,
                y + 4.0,
                TextX::Left,
                TextY::Top,
                &format!("+{remaining} more series"),
                12.0,
                palette.text_disabled,
            );
            break;
        }
        let cy = y + 12.0;
        c.line(lx, cy, lx + 28.0, cy, s.color32(), 3.2);
        c.circle(lx + 14.0, cy, 3.6, s.color32());
        let tx = lx + 40.0;
        let tw = lr - tx;
        c.text(
            &font,
            tx,
            y,
            TextX::Left,
            TextY::Top,
            &fit_text(&font, &s.label, 14.5, tw),
            14.5,
            palette.text_primary,
        );
        let mut yy = y + 22.0;
        if !s.subtitle.is_empty() {
            c.text(
                &font,
                tx,
                yy,
                TextX::Left,
                TextY::Top,
                &fit_text(&font, &s.subtitle, 10.5, tw),
                10.5,
                palette.text_disabled,
            );
            yy += 15.0;
        }
        if st.finite == 0 {
            c.text(
                &font,
                tx,
                yy,
                TextX::Left,
                TextY::Top,
                "All timesteps NaN / missing",
                11.0,
                palette.status_warn,
            );
        } else {
            let unit = if s.units.is_empty() {
                String::new()
            } else {
                format!(" {}", s.units)
            };
            let line1 = format!(
                "min {} · max {} · mean {}{unit}",
                fmt_val(st.min),
                fmt_val(st.max),
                fmt_val(st.mean)
            );
            c.text(
                &font,
                tx,
                yy,
                TextX::Left,
                TextY::Top,
                &fit_text(&font, &line1, 11.0, tw),
                11.0,
                palette.text_secondary,
            );
            yy += 15.0;
            let line2 = format!(
                "finite {}/{} · last {}",
                st.finite,
                st.total,
                st.last.map(fmt_val).unwrap_or_else(|| "NaN".into())
            );
            c.text(
                &font,
                tx,
                yy,
                TextX::Left,
                TextY::Top,
                &fit_text(&font, &line2, 10.5, tw),
                10.5,
                palette.text_disabled,
            );
        }
        y += row_h;
    }
    c.text(
        &font,
        lr,
        chart_y1 - 12.0,
        TextX::Right,
        TextY::Bottom,
        "d3dview · time-series comparison",
        10.0,
        palette.text_disabled,
    );
    Ok(c.into_rgba())
}

/// Renders and encodes the comparison plot PNG (1600×1000).
pub fn export_comparison_png(
    state: &ComparisonPlotState,
    palette: Palette,
) -> Result<Vec<u8>, String> {
    let rgba = render_comparison_rgba(state, palette, EXPORT_WIDTH, EXPORT_HEIGHT)?;
    d3d_render::write_png(EXPORT_WIDTH, EXPORT_HEIGHT, &rgba).map_err(|e| e.to_string())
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
            heights.iter().all(|&h| (h - 590.0).abs() < 1.0),
            "window height should stay near default 590, got {heights:?}"
        );
        assert!(
            widths.iter().all(|&w| (w - 860.0).abs() < 1.0),
            "window width should stay near default 860, got {widths:?}"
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
            heights2.iter().all(|&h| (h - 590.0).abs() < 1.0),
            "window height should stay stable with a series, got {heights2:?}"
        );
        assert!(
            widths2.iter().all(|&w| (w - 860.0).abs() < 1.0),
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
            heights3.iter().all(|&h| (h - 590.0).abs() < 1.0),
            "restore should return to 590 height, got {heights3:?}"
        );
        assert!(
            widths3.iter().all(|&w| (w - 860.0).abs() < 1.0),
            "restore should return to 860 width, got {widths3:?}"
        );
        let expected_min = first_rect.unwrap().min;
        assert!(
            mins3.iter().all(|&(x, y)| (x - expected_min.x).abs() < 1.0
                && (y - expected_min.y).abs() < 1.0),
            "restore should return to saved position {expected_min:?}, got {mins3:?}"
        );
    }

    #[test]
    fn nice_ticks_and_time_ticks_are_sane() {
        let s = ComparisonSeries {
            id: "s".into(),
            label: "S @ station".into(),
            subtitle: String::new(),
            units: "m".into(),
            color: [0, 170, 230],
            axis: axis(&[0.0, 3600.0]),
            values: vec![1.0, 2.0],
        };
        let mut state = ComparisonPlotState::default();
        state.series.push(s);
        let (lo, hi, step, ticks) = value_ticks_for(&state, -0.41, 0.5273);
        assert!(lo <= -0.41 && hi >= 0.5273);
        assert!(step > 0.0 && ticks.len() >= 3);
        let tt = time_ticks(0.0, 15.0 * 86400.0, 5);
        assert!(tt.len() >= 2 && tt.len() <= 10);
        assert!(tt.iter().all(|(t, lbl)| *t >= -1.0 && !lbl.is_empty()));
        let tt2 = time_ticks(0.0, 3600.0, 5);
        assert!(tt2.len() >= 2);
        state.normalize = true;
        let (lo, hi, _, ticks) = value_ticks_for(&state, -100.0, 100.0);
        assert_eq!((lo, hi), (0.0, 1.0));
        assert_eq!(ticks.len(), 5);
    }

    #[test]
    fn png_export_renders_title_axes_legend_and_series() {
        let mut st = ComparisonPlotState::default();
        st.add(
            "s1".into(),
            "x_velocity @ sagarhooghli".into(),
            "FlowFM_his.nc · sagarhooghli".into(),
            "m s-1".into(),
            axis(&[0.0, 3600.0, 7200.0, 10800.0]),
            vec![-0.2, 0.4, -0.1, 0.3],
        );
        st.add(
            "s2".into(),
            "y_velocity @ sagarhooghli".into(),
            "FlowFM_his.nc · sagarhooghli".into(),
            "m s-1".into(),
            axis(&[0.0, 3600.0, 7200.0, 10800.0]),
            vec![0.3, -0.2, 0.35, -0.25],
        );
        assert_eq!(chart_title(&st), "sagarhooghli — x_velocity, y_velocity");
        let bytes = export_comparison_png(&st, Palette::DARK).unwrap();
        assert_eq!(&bytes[..8], b"\x89PNG\r\n\x1a\n");
        assert!(bytes.len() > 10_000);
        let rgba = render_comparison_rgba(&st, Palette::DARK, 1000, 640).unwrap();
        assert_eq!(rgba.len(), 1000 * 640 * 4);
        let has_color = |target: [u8; 3]| {
            rgba.as_chunks::<4>().0.iter().any(|px| {
                (px[0] as i32 - target[0] as i32).abs() <= 8
                    && (px[1] as i32 - target[1] as i32).abs() <= 8
                    && (px[2] as i32 - target[2] as i32).abs() <= 8
            })
        };
        assert!(has_color(SERIES_COLORS[0]), "first series color missing");
        assert!(has_color(SERIES_COLORS[1]), "second series color missing");
        // Legend region (right panel) contains colored swatches.
        let w = 1000usize;
        let legend_start = (w as f32 * 0.68) as usize;
        let legend_has_color = (0..640).any(|y| {
            (legend_start..w).any(|x| {
                let i = (y * w + x) * 4;
                let px = &rgba[i..i + 3];
                (px[0] as i32 - SERIES_COLORS[0][0] as i32).abs() <= 8
                    && (px[1] as i32 - SERIES_COLORS[0][1] as i32).abs() <= 8
                    && (px[2] as i32 - SERIES_COLORS[0][2] as i32).abs() <= 8
            })
        });
        assert!(legend_has_color, "legend swatch missing");
        // Empty state is rejected.
        let empty = ComparisonPlotState::default();
        assert!(export_comparison_png(&empty, Palette::DARK).is_err());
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
