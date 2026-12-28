//! Station history explorer UI (`*_his.nc`): selected station, variable list, and a
//! time-series plot with an interactive time-range filter.

use d3d_core::stations::StationFileSummary;
use d3d_core::time::TimeAxis;
use eframe::egui::{
    self, Align2, Color32, DragValue, FontId, Pos2, Rect, RichText, Sense, Stroke, Vec2,
};

use crate::panels::ShellAction;
use crate::theme::Palette;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StationSeriesKind {
    Station,
    Static,
    Global,
}

impl StationSeriesKind {
    pub fn label(self) -> &'static str {
        match self {
            Self::Station => "station",
            Self::Static => "static",
            Self::Global => "model-wide",
        }
    }
}

#[derive(Debug, Clone)]
pub struct SelectedStation {
    pub source_key: String,
    pub station_index: usize,
    pub summary: StationFileSummary,
}

#[derive(Debug, Clone)]
pub struct StationSeriesState {
    pub source_key: String,
    pub station_index: usize,
    pub var_name: String,
    pub long_name: String,
    pub units: String,
    pub kind: StationSeriesKind,
    pub loading: bool,
    pub error: Option<String>,
    pub values: Vec<f64>,
    pub static_value: Option<f64>,
    pub axis: Option<TimeAxis>,
    /// Inclusive index range into `values` selected by the time-range filter.
    pub range_in: usize,
    pub range_out: usize,
}

impl StationSeriesState {
    pub fn reset_range(&mut self) {
        self.range_in = 0;
        self.range_out = self.values.len().saturating_sub(1);
    }

    pub fn clamp_range(&mut self) {
        let n = self.values.len();
        if n == 0 {
            self.range_in = 0;
            self.range_out = 0;
            return;
        }
        self.range_in = self.range_in.min(n - 1);
        self.range_out = self.range_out.min(n - 1).max(self.range_in);
    }

    pub fn filtered(&self) -> (usize, usize) {
        let n = self.values.len();
        if n == 0 {
            return (0, 0);
        }
        let a = self.range_in.min(n - 1);
        let b = self.range_out.min(n - 1).max(a);
        (a, b)
    }

    pub fn filtered_stats(&self) -> Option<SeriesStats> {
        if self.kind == StationSeriesKind::Static {
            let v = self.static_value?;
            return v.is_finite().then_some(SeriesStats {
                count: 1,
                finite: 1,
                min: v,
                max: v,
                mean: v,
                last: Some(v),
            });
        }
        let (a, b) = self.filtered();
        if self.values.is_empty() || a > b || b >= self.values.len() {
            return None;
        }
        let slice = &self.values[a..=b];
        let count = slice.len();
        let finite: Vec<f64> = slice.iter().copied().filter(|v| v.is_finite()).collect();
        if finite.is_empty() {
            return Some(SeriesStats {
                count,
                finite: 0,
                min: f64::NAN,
                max: f64::NAN,
                mean: f64::NAN,
                last: None,
            });
        }
        let min = finite.iter().copied().fold(f64::INFINITY, f64::min);
        let max = finite.iter().copied().fold(f64::NEG_INFINITY, f64::max);
        let mean = finite.iter().sum::<f64>() / finite.len() as f64;
        let last = slice.last().copied().filter(|v| v.is_finite());
        Some(SeriesStats {
            count,
            finite: finite.len(),
            min,
            max,
            mean,
            last,
        })
    }

    pub fn filtered_iso(&self) -> Option<(String, String)> {
        let axis = self.axis.as_ref()?;
        let (a, b) = self.filtered();
        Some((axis.iso_utc(a)?, axis.iso_utc(b)?))
    }
}

#[derive(Debug, Clone, Copy)]
pub struct SeriesStats {
    pub count: usize,
    pub finite: usize,
    pub min: f64,
    pub max: f64,
    pub mean: f64,
    pub last: Option<f64>,
}

#[derive(Debug, Default)]
pub struct StationUiState {
    pub selected: Option<SelectedStation>,
    pub series: Option<StationSeriesState>,
    pub var_filter: String,
}

impl StationUiState {
    pub fn select(
        &mut self,
        source_key: String,
        station_index: usize,
        summary: StationFileSummary,
    ) {
        self.selected = Some(SelectedStation {
            source_key,
            station_index,
            summary,
        });
        self.series = None;
        self.var_filter.clear();
    }

    pub fn clear(&mut self) {
        self.selected = None;
        self.series = None;
        self.var_filter.clear();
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

fn kv_row(ui: &mut egui::Ui, palette: Palette, label: &str, val: &str) {
    ui.horizontal(|ui| {
        ui.label(
            RichText::new(label)
                .size(11.0)
                .color(palette.text_secondary),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.label(
                RichText::new(val)
                    .monospace()
                    .size(11.0)
                    .color(palette.text_primary),
            );
        });
    });
}

fn var_matches(filter: &str, name: &str, long_name: &str, units: &str) -> bool {
    if filter.is_empty() {
        return true;
    }
    let low = filter.to_ascii_lowercase();
    name.to_ascii_lowercase().contains(&low)
        || long_name.to_ascii_lowercase().contains(&low)
        || units.to_ascii_lowercase().contains(&low)
}

fn var_row(
    ui: &mut egui::Ui,
    palette: Palette,
    selected: bool,
    name: &str,
    long_name: &str,
    units: &str,
    chosen: &mut Option<String>,
) {
    let mut text = name.to_string();
    if !units.is_empty() {
        text.push_str(&format!("  [{units}]"));
    }
    let resp = ui
        .add(
            egui::Button::new(
                RichText::new(text)
                    .monospace()
                    .size(11.5)
                    .color(if selected {
                        palette.accent_primary
                    } else {
                        palette.text_primary
                    }),
            )
            .frame(false),
        )
        .on_hover_text(if long_name.is_empty() || long_name == name {
            name.to_string()
        } else {
            format!("{name} — {long_name}")
        });
    if resp.clicked() {
        *chosen = Some(name.to_string());
    }
    if selected {
        let r = resp.rect;
        ui.painter().rect_stroke(
            r,
            3.0,
            Stroke::new(1.0, palette.accent_primary),
            egui::StrokeKind::Inside,
        );
    }
}

pub fn show_station_panel(
    ui: &mut egui::Ui,
    palette: Palette,
    state: &mut StationUiState,
    actions: &mut Vec<ShellAction>,
) {
    let Some(selected) = state.selected.as_ref() else {
        ui.add_space(12.0);
        ui.label(
            RichText::new("No station selected")
                .color(palette.text_secondary)
                .size(13.0),
        );
        ui.add_space(4.0);
        ui.label(
            RichText::new(
                "Open a D-Flow FM *_his.nc history file, then click a station point (●) on the map to list its variables and plot time series.",
            )
            .color(palette.text_disabled)
            .size(11.5),
        );
        return;
    };
    let Some(station) = selected.summary.stations.get(selected.station_index) else {
        ui.label(
            RichText::new("Selected station no longer exists in the history file.")
                .color(palette.status_error)
                .size(11.5),
        );
        return;
    };

    let mut chosen_var: Option<String> = None;
    ui.horizontal(|ui| {
        ui.label(
            RichText::new(format!("Station: {}", station.name))
                .strong()
                .size(13.0)
                .color(palette.text_primary),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui
                .small_button("Clear")
                .on_hover_text("Clear selected station")
                .clicked()
            {
                actions.push(ShellAction::ClearStationSelection);
            }
        });
    });
    let crs = &selected.summary.crs;
    let coord_txt = if crs.is_geographic() {
        format!(
            "id: {} · {:.5}°E, {:.5}°N",
            station.id, station.x, station.y
        )
    } else {
        format!(
            "id: {} · {:.1} m, {:.1} m",
            station.id, station.x, station.y
        )
    };
    ui.label(
        RichText::new(coord_txt)
            .monospace()
            .size(10.5)
            .color(palette.text_secondary),
    );
    let nt = selected.summary.time.as_ref().map(|t| t.len()).unwrap_or(0);
    ui.label(
        RichText::new(format!(
            "{} station var(s) · {} static · {} model-wide · {nt} timestep(s)",
            selected.summary.station_variables.len(),
            selected.summary.static_variables.len(),
            selected.summary.global_variables.len(),
        ))
        .size(10.5)
        .color(palette.text_disabled),
    );
    ui.add_space(4.0);

    ui.add(
        egui::TextEdit::singleline(&mut state.var_filter)
            .hint_text("Filter variables…")
            .desired_width(f32::INFINITY),
    );
    let filter = state.var_filter.clone();
    let selected_var = state.series.as_ref().map(|s| s.var_name.clone());

    egui::ScrollArea::vertical()
        .id_salt("station_variable_list")
        .max_height(230.0)
        .min_scrolled_height(110.0)
        .auto_shrink([false, false])
        .show(ui, |ui| {
            let mut any = false;
            let groups: [(&str, &[d3d_core::stations::StationVarInfo]); 3] = [
                ("Station variables", &selected.summary.station_variables),
                ("Static", &selected.summary.static_variables),
                ("Model-wide time series", &selected.summary.global_variables),
            ];
            for (title, vars) in groups {
                let rows: Vec<_> = vars
                    .iter()
                    .filter(|v| var_matches(&filter, &v.name, &v.long_name, &v.units))
                    .collect();
                if rows.is_empty() {
                    continue;
                }
                any = true;
                ui.label(
                    RichText::new(format!("{title} ({})", rows.len()))
                        .strong()
                        .size(10.5)
                        .color(palette.accent_primary),
                );
                for v in rows {
                    let is_sel = selected_var.as_deref() == Some(v.name.as_str());
                    var_row(
                        ui,
                        palette,
                        is_sel,
                        &v.name,
                        &v.long_name,
                        &v.units,
                        &mut chosen_var,
                    );
                }
                ui.add_space(4.0);
            }
            if !any {
                ui.label(
                    RichText::new("No variables match filter.")
                        .size(11.0)
                        .color(palette.text_disabled),
                );
            }
        });

    if let Some(var_name) = chosen_var {
        actions.push(ShellAction::SelectStationVar {
            source_key: selected.source_key.clone(),
            station_index: selected.station_index,
            var_name,
        });
    }

    ui.separator();
    if state.series.is_none() {
        ui.label(
            RichText::new(
                "Select a variable above to plot its time series and filter the time range.",
            )
            .size(11.0)
            .color(palette.text_disabled),
        );
        return;
    }

    let Some(series) = state.series.as_mut() else {
        return;
    };
    ui.horizontal(|ui| {
        ui.label(
            RichText::new(&series.var_name)
                .strong()
                .monospace()
                .size(12.5)
                .color(palette.text_primary),
        );
        if !series.units.is_empty() {
            ui.label(
                RichText::new(format!("[{}]", series.units))
                    .monospace()
                    .size(11.0)
                    .color(palette.text_secondary),
            );
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.label(
                RichText::new(series.kind.label())
                    .size(10.0)
                    .color(palette.text_disabled),
            );
        });
    });
    if !series.long_name.is_empty() && series.long_name != series.var_name {
        ui.label(
            RichText::new(&series.long_name)
                .size(10.5)
                .color(palette.text_secondary),
        );
    }
    if series.loading {
        ui.horizontal(|ui| {
            ui.spinner();
            ui.label(RichText::new("Reading series…").size(11.0));
        });
        return;
    }
    if let Some(err) = &series.error {
        ui.label(RichText::new(err).size(11.0).color(palette.status_error));
        return;
    }
    if series.kind == StationSeriesKind::Static {
        let v = series.static_value.unwrap_or(f64::NAN);
        ui.add_space(4.0);
        ui.label(
            RichText::new(format!("{} {}", fmt_val(v), series.units))
                .monospace()
                .size(14.0)
                .color(palette.accent_primary),
        );
        ui.label(
            RichText::new("Static value at this station (no time dimension).")
                .size(10.5)
                .color(palette.text_disabled),
        );
        return;
    }
    if series.values.is_empty() {
        ui.label(
            RichText::new("No time values available for this variable.")
                .size(11.0)
                .color(palette.text_disabled),
        );
        return;
    }
    if ui
        .small_button("+ Add to comparison plot")
        .on_hover_text("Add this station/model-wide time series to the comparison plot window")
        .clicked()
    {
        actions.push(ShellAction::AddStationSeriesToPlot);
    }
    series.clamp_range();
    let n = series.values.len();
    let (a, b) = series.filtered();
    let (full_lo, full_hi) = series
        .axis
        .as_ref()
        .and_then(|ax| Some((ax.iso_utc(0)?, ax.iso_utc(n.saturating_sub(1))?)))
        .unwrap_or_default();

    if let Some(hover) = paint_series_plot(ui, palette, series) {
        ui.label(
            RichText::new(hover)
                .monospace()
                .size(10.5)
                .color(palette.accent_primary),
        );
    }
    if let Some(st) = series.filtered_stats() {
        ui.add_space(2.0);
        if st.finite == 0 {
            ui.label(
                RichText::new(format!(
                    "All {} selected timestep(s) are missing/NaN.",
                    st.count
                ))
                .size(11.0)
                .color(palette.text_disabled),
            );
        } else {
            kv_row(
                ui,
                palette,
                "Min / Max",
                &format!("{} / {} {}", fmt_val(st.min), fmt_val(st.max), series.units),
            );
            kv_row(
                ui,
                palette,
                "Mean / Last",
                &format!(
                    "{} / {}",
                    fmt_val(st.mean),
                    st.last.map(fmt_val).unwrap_or_else(|| "NaN".into())
                ),
            );
            kv_row(
                ui,
                palette,
                "Finite / steps",
                &format!("{} / {}", st.finite, st.count),
            );
        }
    }

    ui.add_space(6.0);
    ui.label(
        RichText::new("Time range filter")
            .strong()
            .size(11.5)
            .color(palette.text_secondary),
    );
    if n > 1 {
        let mut ra = a;
        let mut rb = b;
        ui.horizontal(|ui| {
            if ui.small_button("All").clicked() {
                ra = 0;
                rb = n - 1;
            }
            if ui.small_button("First half").clicked() {
                ra = 0;
                rb = (n - 1) / 2;
            }
            if ui.small_button("Second half").clicked() {
                ra = n / 2;
                rb = n - 1;
            }
        });
        ui.horizontal(|ui| {
            ui.label(RichText::new("From").size(11.0));
            ui.add(DragValue::new(&mut ra).range(0..=rb).speed(0.25));
            ui.label(RichText::new("to").size(11.0));
            ui.add(DragValue::new(&mut rb).range(ra..=n - 1).speed(0.25));
            ui.label(
                RichText::new(format!("of t[0..{}]", n - 1))
                    .monospace()
                    .size(10.5)
                    .color(palette.text_disabled),
            );
        });
        let mut sa = ra;
        let mut sb = rb;
        ui.add(
            egui::Slider::new(&mut sa, 0..=rb)
                .show_value(false)
                .text("Start"),
        );
        if sa != ra {
            ra = sa;
        }
        ui.add(
            egui::Slider::new(&mut sb, ra..=n - 1)
                .show_value(false)
                .text("End"),
        );
        if sb != rb {
            rb = sb;
        }
        if ra != a || rb != b {
            series.range_in = ra;
            series.range_out = rb;
        }
    } else {
        ui.label(
            RichText::new("Single timestep — range filter unavailable.")
                .size(10.5)
                .color(palette.text_disabled),
        );
    }
    let range_txt = match series.filtered_iso() {
        Some((s, e)) => format!("{s}\n→ {e}"),
        None => format!("t[{a}] → t[{b}]"),
    };
    ui.label(
        RichText::new(range_txt)
            .monospace()
            .size(10.0)
            .color(palette.text_secondary),
    );
    ui.label(
        RichText::new(format!(
            "Showing {} of {} timesteps (t[{a}..{b}]{}).",
            b - a + 1,
            n,
            if a == 0 && b + 1 == n {
                String::new()
            } else if !full_lo.is_empty() && !full_hi.is_empty() {
                format!(" · full file {full_lo} → {full_hi}")
            } else {
                String::new()
            }
        ))
        .size(10.0)
        .color(palette.text_disabled),
    );
}

/// Paints the selected & filtered series; returns hover text (timestamp + value) when hovering.
fn paint_series_plot(
    ui: &mut egui::Ui,
    palette: Palette,
    series: &StationSeriesState,
) -> Option<String> {
    let (a, b) = series.filtered();
    let vals = &series.values;
    if vals.is_empty() || a > b || b >= vals.len() {
        return None;
    }
    let slice = &vals[a..=b];
    let count = slice.len();
    let mut ymin = f64::INFINITY;
    let mut ymax = f64::NEG_INFINITY;
    for &v in slice {
        if v.is_finite() {
            ymin = ymin.min(v);
            ymax = ymax.max(v);
        }
    }
    let all_nan = !ymin.is_finite() || !ymax.is_finite();
    if !all_nan {
        if (ymax - ymin).abs() < 1e-12 {
            let pad = if ymin.abs() > 1.0 {
                ymin.abs() * 0.05
            } else {
                0.5
            };
            ymin -= pad;
            ymax += pad;
        } else {
            let pad = (ymax - ymin) * 0.06;
            ymin -= pad;
            ymax += pad;
        }
    } else {
        ymin = 0.0;
        ymax = 1.0;
    }

    let (rect, response) = ui.allocate_exact_size(
        Vec2::new(ui.available_width().max(120.0), 168.0),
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
        Pos2::new(rect.left() + 8.0, rect.top() + 18.0),
        Pos2::new(rect.right() - 8.0, rect.bottom() - 24.0),
    );
    if inner.width() < 10.0 || inner.height() < 10.0 {
        return None;
    }

    // Horizontal grid lines + y range labels.
    for frac in [0.0_f32, 0.5, 1.0] {
        let y = egui::lerp(inner.bottom()..=inner.top(), frac);
        painter.line_segment(
            [Pos2::new(inner.left(), y), Pos2::new(inner.right(), y)],
            Stroke::new(1.0, palette.border_subtle.linear_multiply(0.6)),
        );
    }
    if !all_nan {
        painter.text(
            Pos2::new(inner.left() + 2.0, rect.top() + 2.0),
            Align2::LEFT_TOP,
            fmt_val(ymax),
            FontId::monospace(9.5),
            palette.text_disabled,
        );
        painter.text(
            Pos2::new(inner.left() + 2.0, inner.bottom() + 2.0),
            Align2::LEFT_BOTTOM,
            fmt_val(ymin),
            FontId::monospace(9.5),
            palette.text_disabled,
        );
    } else {
        painter.text(
            rect.center(),
            Align2::CENTER_CENTER,
            "All selected timesteps are NaN / missing",
            FontId::proportional(11.0),
            palette.text_disabled,
        );
    }

    let x_for = |i: usize| -> f32 {
        if count <= 1 {
            inner.center().x
        } else {
            egui::lerp(inner.left()..=inner.right(), i as f32 / (count - 1) as f32)
        }
    };
    let y_for = |v: f64| -> f32 {
        let t = ((v - ymin) / (ymax - ymin)).clamp(0.0, 1.0) as f32;
        egui::lerp(inner.bottom()..=inner.top(), t)
    };

    if !all_nan {
        let line_stroke = Stroke::new(1.6, palette.accent_primary);
        let mut seg: Vec<Pos2> = Vec::new();
        for (i, &v) in slice.iter().enumerate() {
            if v.is_finite() {
                seg.push(Pos2::new(x_for(i), y_for(v)));
            } else {
                if seg.len() >= 2 {
                    painter.add(egui::Shape::line(std::mem::take(&mut seg), line_stroke));
                } else {
                    seg.clear();
                }
            }
        }
        if seg.len() >= 2 {
            painter.add(egui::Shape::line(seg, line_stroke));
        }
        if count <= 80 {
            for (i, &v) in slice.iter().enumerate() {
                if v.is_finite() {
                    painter.circle_filled(
                        Pos2::new(x_for(i), y_for(v)),
                        2.0,
                        palette.accent_primary,
                    );
                }
            }
        }
    }

    // Hover crosshair + readout.
    let mut hover_text = None;
    if let Some(pos) = response.hover_pos()
        && rect.contains(pos)
        && count > 0
    {
        let frac = ((pos.x - inner.left()) / inner.width().max(1.0)).clamp(0.0, 1.0);
        let local = if count <= 1 {
            0
        } else {
            (frac * (count - 1) as f32).round() as usize
        }
        .min(count - 1);
        let gi = a + local;
        let x = x_for(local);
        painter.line_segment(
            [Pos2::new(x, inner.top()), Pos2::new(x, inner.bottom())],
            Stroke::new(1.0, Color32::from_rgba_unmultiplied(245, 190, 60, 160)),
        );
        let v = slice[local];
        if v.is_finite() {
            painter.circle_filled(Pos2::new(x, y_for(v)), 3.2, Color32::from_rgb(245, 190, 60));
        }
        let iso = series
            .axis
            .as_ref()
            .and_then(|ax| ax.iso_utc(gi))
            .unwrap_or_else(|| format!("t[{gi}]"));
        let vtxt = if v.is_finite() {
            format!("{} {}", fmt_val(v), series.units)
        } else {
            "NaN".into()
        };
        painter.text(
            Pos2::new(inner.right() - 2.0, rect.top() + 2.0),
            Align2::RIGHT_TOP,
            format!("{} · {vtxt}", short_iso(&iso)),
            FontId::monospace(9.5),
            palette.text_primary,
        );
        hover_text = Some(format!("t[{gi}] {iso}: {vtxt}"));
    }

    // X axis start/end labels.
    let (start_lbl, end_lbl) = match series.filtered_iso() {
        Some((s, e)) => (short_iso(&s), short_iso(&e)),
        None => (format!("t[{a}]"), format!("t[{b}]")),
    };
    painter.text(
        Pos2::new(inner.left(), rect.bottom() - 4.0),
        Align2::LEFT_BOTTOM,
        start_lbl,
        FontId::monospace(9.0),
        palette.text_disabled,
    );
    painter.text(
        Pos2::new(inner.right(), rect.bottom() - 4.0),
        Align2::RIGHT_BOTTOM,
        end_lbl,
        FontId::monospace(9.0),
        palette.text_disabled,
    );
    hover_text
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_series() -> StationSeriesState {
        StationSeriesState {
            source_key: "his".into(),
            station_index: 0,
            var_name: "waterlevel".into(),
            long_name: "water level".into(),
            units: "m".into(),
            kind: StationSeriesKind::Station,
            loading: false,
            error: None,
            values: vec![1.0, 2.0, f64::NAN, 4.0, 5.0],
            static_value: None,
            axis: None,
            range_in: 0,
            range_out: 4,
        }
    }

    #[test]
    fn range_filter_clamps_and_updates_stats() {
        let mut s = sample_series();
        s.range_in = 1;
        s.range_out = 3;
        let st = s.filtered_stats().unwrap();
        assert_eq!((st.count, st.finite), (3, 2));
        assert_eq!(st.min, 2.0);
        assert_eq!(st.max, 4.0);
        assert!((st.mean - 3.0).abs() < 1e-9);
        assert_eq!(st.last, Some(4.0));
        // out-of-range values are clamped rather than panicking
        s.range_in = 99;
        s.range_out = 99;
        s.clamp_range();
        assert_eq!(s.filtered(), (4, 4));
        let st = s.filtered_stats().unwrap();
        assert_eq!(st.min, 5.0);
        // reset restores full range
        s.reset_range();
        assert_eq!(s.filtered(), (0, 4));
    }

    #[test]
    fn static_series_reports_single_value() {
        let mut s = sample_series();
        s.kind = StationSeriesKind::Static;
        s.values.clear();
        s.static_value = Some(-4.5);
        let st = s.filtered_stats().unwrap();
        assert_eq!((st.count, st.finite), (1, 1));
        assert_eq!(st.min, -4.5);
        assert_eq!(st.max, -4.5);
        assert!(s.filtered_iso().is_none());
    }
}
