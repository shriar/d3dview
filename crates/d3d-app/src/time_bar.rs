//! Bottom time-bar widget for Phase 2 (`task125`) — replaces the reserved 0 px slot whenever
//! a time-varying `*_map.nc` layer is loaded.

use d3d_core::time::TimeAxis;
use eframe::egui::{
    self, Align, Color32, Frame, Layout, Margin, Pos2, Rect, RichText, Stroke, Vec2,
};

use crate::theme::Palette;
use crate::time_state::{LoopMode, PlaybackState, SPEED_PRESETS};

#[derive(Debug, Clone)]
pub enum TimeBarAction {
    TogglePlay,
    Step(isize),
    JumpStart,
    JumpEnd,
    Seek(f64),
    CycleLoop,
    SetSpeed(f32),
    SetTrimIn(usize),
    SetTrimOut(usize),
    ToggleAutoRange,
    ToggleInterpolate,
    OpenExportDialog,
}

pub fn show_time_bar(
    ui: &mut egui::Ui,
    palette: Palette,
    axis: &TimeAxis,
    pb: &mut PlaybackState,
    cached_flags: &[bool],
    var_label: &str,
    actions: &mut Vec<TimeBarAction>,
) {
    let n = axis.len();
    if n == 0 {
        return;
    }
    let frame = Frame::NONE
        .fill(palette.bg_panel)
        .inner_margin(Margin::symmetric(10, 6))
        .stroke(Stroke::new(1.0, palette.border_subtle));
    egui::Panel::bottom("time_bar")
        .exact_size(64.0)
        .frame(frame)
        .show(ui, |ui| {
            // Row 1: transport buttons, ISO UTC timestamp, badges, toggles, export button
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 5.0;
                let r = ui.small_button("⏮").on_hover_text("Start (Home)");
                if r.clicked() {
                    actions.push(TimeBarAction::JumpStart);
                    r.surrender_focus();
                }
                let r = ui.small_button("◀").on_hover_text("Previous step (←)");
                if r.clicked() {
                    actions.push(TimeBarAction::Step(-1));
                    r.surrender_focus();
                }
                let play_lbl = if pb.playing { "⏸ Pause" } else { "▶ Play" };
                let r = ui
                    .small_button(play_lbl)
                    .on_hover_text("Play / Pause (Space)");
                if r.clicked() {
                    actions.push(TimeBarAction::TogglePlay);
                    pb.has_focus = true;
                    // Space must toggle playback via the shortcut only, not also re-activate
                    // this focused button (which would double-toggle).
                    r.surrender_focus();
                }
                let r = ui.small_button("▶|").on_hover_text("Next step (→)");
                if r.clicked() {
                    actions.push(TimeBarAction::Step(1));
                    r.surrender_focus();
                }
                let r = ui.small_button("⏭").on_hover_text("End (End)");
                if r.clicked() {
                    actions.push(TimeBarAction::JumpEnd);
                    r.surrender_focus();
                }
                let r = ui
                    .small_button(pb.loop_mode.label())
                    .on_hover_text("Cycle loop mode (Shift+L)");
                if r.clicked() {
                    actions.push(TimeBarAction::CycleLoop);
                    r.surrender_focus();
                }

                let cur_speed = pb.speed;
                egui::ComboBox::from_id_salt("tb_speed")
                    .selected_text(format!("{cur_speed}×"))
                    .width(56.0)
                    .show_ui(ui, |ui| {
                        for s in SPEED_PRESETS {
                            if ui
                                .selectable_label((cur_speed - s).abs() < 0.01, format!("{s}×"))
                                .clicked()
                            {
                                actions.push(TimeBarAction::SetSpeed(s));
                            }
                        }
                    });

                ui.separator();
                let idx = pb.current_idx().min(n - 1);
                let iso = axis.iso_utc(idx).unwrap_or_else(|| format!("step {idx}"));
                ui.label(
                    RichText::new(format!("{iso}  [{}/{n}]", idx + 1))
                        .monospace()
                        .size(11.5)
                        .color(palette.text_primary),
                );
                if !var_label.is_empty() {
                    ui.label(
                        RichText::new(var_label)
                            .size(11.0)
                            .color(palette.text_secondary),
                    );
                }
                if pb.is_interpolated_now() {
                    Frame::NONE
                        .fill(palette.accent_primary.linear_multiply(0.22))
                        .stroke(Stroke::new(1.0, palette.accent_primary))
                        .corner_radius(3)
                        .inner_margin(Margin::symmetric(5, 1))
                        .show(ui, |ui| {
                            ui.label(
                                RichText::new("Interpolated")
                                    .size(10.0)
                                    .color(palette.accent_primary),
                            );
                        });
                }

                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let r = ui
                        .small_button("Export…")
                        .on_hover_text("Export deterministic 2D map animation");
                    if r.clicked() {
                        actions.push(TimeBarAction::OpenExportDialog);
                        r.surrender_focus();
                    }
                    let mut interp = pb.interpolate;
                    if ui
                        .checkbox(&mut interp, "Lerp")
                        .on_hover_text("Linearly interpolate between adjacent timesteps")
                        .changed()
                    {
                        actions.push(TimeBarAction::ToggleInterpolate);
                    }
                    let mut auto_r = pb.per_frame_auto_range;
                    if ui
                        .checkbox(&mut auto_r, "Per-frame range")
                        .on_hover_text(
                            "Off (default) locks global p2–p98 range so colors don't flicker",
                        )
                        .changed()
                    {
                        actions.push(TimeBarAction::ToggleAutoRange);
                    }
                    let mut tin = pb.trim_in;
                    let mut tout = pb.trim_out.min(n - 1);
                    if ui
                        .add(
                            egui::DragValue::new(&mut tout)
                                .range(tin..=(n - 1))
                                .prefix("out "),
                        )
                        .changed()
                    {
                        actions.push(TimeBarAction::SetTrimOut(tout));
                    }
                    if ui
                        .add(egui::DragValue::new(&mut tin).range(0..=tout).prefix("in "))
                        .changed()
                    {
                        actions.push(TimeBarAction::SetTrimIn(tin));
                    }
                });
            });

            // Row 2: interactive timeline slider + cached slice tick strip.
            // Width is computed outside the horizontal row (inside it `available_width` can be
            // near zero), and programmatic playhead updates never emit Seek — only real pointer
            // interaction does, so playback is not paused by slider step rounding.
            let row_w = (ui.available_width() - 2.0).max(160.0);
            ui.horizontal(|ui| {
                let mut pos = pb.playhead;
                let max_f = (n - 1).max(1) as f64;
                ui.spacing_mut().slider_width = (row_w - 28.0).max(120.0);
                let step = if pb.interpolate { 0.05 } else { 1.0 };
                let slider_resp = ui.add(
                    egui::Slider::new(&mut pos, 0.0..=max_f)
                        .step_by(step)
                        .show_value(false),
                );
                let pointer_active = slider_resp.dragged() || slider_resp.clicked();
                if pointer_active {
                    pb.has_focus = true;
                }
                if pointer_active && slider_resp.changed() {
                    actions.push(TimeBarAction::Seek(pos));
                }
                // Paint trim highlight and cached tick markers directly under the slider track.
                let r = slider_resp.rect;
                let strip = Rect::from_min_max(
                    Pos2::new(r.left(), r.bottom() + 1.0),
                    Pos2::new(r.right(), r.bottom() + 5.0),
                );
                let painter = ui.painter();
                painter.rect_filled(strip, 1.0, palette.bg_canvas);
                let lo_t = pb.trim_in as f32 / max_f as f32;
                let hi_t = pb.trim_out.min(n - 1) as f32 / max_f as f32;
                let trim_rect = Rect::from_min_max(
                    Pos2::new(egui::lerp(strip.left()..=strip.right(), lo_t), strip.top()),
                    Pos2::new(
                        egui::lerp(strip.left()..=strip.right(), hi_t),
                        strip.bottom(),
                    ),
                );
                painter.rect_filled(trim_rect, 1.0, palette.accent_primary.linear_multiply(0.28));
                let tick_w = (strip.width() / n as f32).clamp(2.0, 10.0);
                for (i, &is_cached) in cached_flags.iter().enumerate().take(n) {
                    let t = if n <= 1 {
                        0.0
                    } else {
                        i as f32 / (n - 1) as f32
                    };
                    let x = egui::lerp(strip.left()..=strip.right(), t);
                    let col = if is_cached {
                        Color32::from_rgb(76, 175, 118)
                    } else {
                        palette.border_subtle
                    };
                    painter.rect_filled(
                        Rect::from_center_size(
                            Pos2::new(x, strip.center().y),
                            Vec2::new(tick_w.min(6.0), 3.0),
                        ),
                        0.5,
                        col,
                    );
                }
            });
            let _ = LoopMode::Off;
        });
}
