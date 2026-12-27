//! `D3dApp` — M0.5 window shell wiring theme, fixed collapsible `egui::Panel`s,
//! persisted layout (`schema_version: 1`), welcome screen, drag-drop, toasts, error
//! dialog, `F1` shortcut sheet, `F3` perf HUD, and idle-zero offscreen canvas host.

use std::path::PathBuf;
use std::time::{Duration, Instant};

use d3d_core::{Quality, logging};
use d3d_render::AdapterReport;
use d3d_render::adapter::adapter_report;
use eframe::egui;

use crate::canvas::CanvasHost;
use crate::layout::{LoadOutcome, UiLayoutState, default_layout_path, load_layout, save_layout};
use crate::panels::{
    self, ShellAction, show_error_dialog, show_left_panel, show_log_panel, show_perf_hud,
    show_right_panel, show_shortcut_sheet, show_status_bar, show_time_bar_slot, show_toasts,
    show_toolbar,
};
use crate::theme::{Palette, apply_theme, install_fonts};
use crate::ui_state::{AppLog, ErrorDialog, LogLevel, SavedPanels, ToastAction, ToastQueue};

pub struct D3dApp {
    report: AdapterReport,
    canvas: CanvasHost,
    layout: UiLayoutState,
    layout_path: PathBuf,
    layout_dirty: bool,
    applied_dark: bool,
    needs_render: bool,
    zoom_box_mode: bool,
    show_help: bool,
    show_perf_hud: bool,
    saved_panels: Option<SavedPanels>,
    canvas_only_chip_until: Option<Instant>,
    open_files: Vec<String>,
    log: AppLog,
    toasts: ToastQueue,
    error_dialog: Option<ErrorDialog>,
    // Optional M0/M0.5 smoke & bench drivers
    smoke_start: Option<Instant>,
    smoke_secs: Option<f32>,
    bench_frames: Option<u32>,
    bench_last: Option<Instant>,
    bench_times: Vec<f64>,
    bench_done: bool,
}

impl D3dApp {
    pub fn new(
        cc: &eframe::CreationContext<'_>,
    ) -> Result<Self, Box<dyn std::error::Error + Send + Sync>> {
        install_fonts(&cc.egui_ctx);

        let layout_path = default_layout_path();
        let (layout, outcome) = load_layout(&layout_path);
        let dark = layout.theme_mode.resolve_dark(cc.egui_ctx.system_theme());
        let palette = Palette::for_dark(dark);
        apply_theme(&cc.egui_ctx, palette, layout.ui_scale);

        let rs = cc
            .wgpu_render_state
            .as_ref()
            .ok_or("eframe wgpu render state unavailable")?;
        let report = adapter_report(&rs.adapter);
        let canvas = CanvasHost::new(rs, dark);

        let mut log = AppLog::default();
        log.push(
            LogLevel::Info,
            format!("d3dview ready on {} [{}]", report.name, report.backend),
        );
        let mut toasts = ToastQueue::default();
        if let LoadOutcome::Fallback(msg) = outcome {
            tracing::warn!("{msg}");
            log.push(LogLevel::Warn, msg.clone());
            toasts.push(LogLevel::Warn, msg, Some(ToastAction::ViewLog));
        }

        let smoke_secs = std::env::var("D3D_SMOKE_SECS")
            .ok()
            .and_then(|v| v.parse().ok());
        let bench_frames = std::env::var("D3D_BENCH_FRAMES")
            .ok()
            .and_then(|v| v.parse().ok());

        // Optional CLI file arg (adds stub entry / recent without blocking launch).
        let mut open_files = Vec::new();
        for arg in std::env::args().skip(1) {
            if !arg.starts_with('-') {
                log.push(LogLevel::Info, format!("CLI argument received: {arg}"));
                open_files.push(arg);
            }
        }

        Ok(Self {
            report,
            canvas,
            layout,
            layout_path,
            layout_dirty: false,
            applied_dark: dark,
            needs_render: true,
            zoom_box_mode: false,
            show_help: false,
            show_perf_hud: false,
            saved_panels: None,
            canvas_only_chip_until: None,
            open_files,
            log,
            toasts,
            error_dialog: None,
            smoke_start: Some(Instant::now()),
            smoke_secs,
            bench_frames,
            bench_last: None,
            bench_times: Vec::new(),
            bench_done: false,
        })
    }

    fn use_msaa4(&self) -> bool {
        matches!(self.layout.quality, Quality::High)
    }

    fn save_layout_if_dirty(&mut self) {
        if !self.layout_dirty {
            return;
        }
        if let Err(e) = save_layout(&self.layout_path, &self.layout) {
            let msg = format!("Failed to save layout: {e}");
            tracing::warn!("{msg}");
            self.log.push(LogLevel::Warn, msg.clone());
            self.toasts
                .push(LogLevel::Warn, msg, Some(ToastAction::ViewLog));
        }
        self.layout_dirty = false;
    }

    fn handle_dropped_files(&mut self, files: &[egui::DroppedFileHandle]) {
        for f in files {
            let path = f.path().display().to_string();
            let lower = path.to_ascii_lowercase();
            if lower.ends_with(".nc") || lower.ends_with(".pli") || lower.ends_with(".d3dv.json") {
                self.layout.push_recent(path.clone());
                self.layout_dirty = true;
                self.log.push(
                    LogLevel::Info,
                    format!("Queued file (stub in M0.5): {path}"),
                );
                self.toasts.push(
                    LogLevel::Info,
                    format!(
                        "Added to recents (grid loading wires in M4a): {}",
                        std::path::Path::new(&path)
                            .file_name()
                            .map(|s| s.to_string_lossy().to_string())
                            .unwrap_or(path)
                    ),
                    None,
                );
            } else {
                let diag = format!(
                    "d3dview {}\nadapter: {} [{}]\nlog_dir: {}\nfile: {path}\nerror: unsupported extension",
                    env!("CARGO_PKG_VERSION"),
                    self.report.name,
                    self.report.backend,
                    logging::log_dir().display()
                );
                self.log
                    .push(LogLevel::Error, format!("Unsupported file dropped: {path}"));
                self.error_dialog = Some(ErrorDialog {
                    title: "Unsupported file format".into(),
                    message: format!("Cannot open `{}`.", path),
                    hint: "Phase 1 supports FM UGRID *_net.nc (netCDF3/4), .pli, and .d3dv.json workspaces.".into(),
                    diagnostics: diag,
                });
            }
        }
    }

    fn handle_actions(&mut self, ctx: &egui::Context, actions: Vec<ShellAction>) {
        for action in actions {
            match action {
                ShellAction::OpenStub => {
                    self.toasts.push(
                        LogLevel::Info,
                        "File picker wires in M4a — drag & drop a .nc or .pli file to test.",
                        None,
                    );
                }
                ShellAction::FitStub => {
                    self.needs_render = true;
                    self.toasts.push(
                        LogLevel::Info,
                        "Zoom to fit (map renderer wires in M2).",
                        None,
                    );
                }
                ShellAction::ZoomBoxToggle => {
                    self.zoom_box_mode = !self.zoom_box_mode;
                }
                ShellAction::HistoryBack | ShellAction::HistoryForward => {
                    self.toasts
                        .push(LogLevel::Info, "View history wires in M4a.", None);
                }
                ShellAction::OpenRecent(p) => {
                    if !std::path::Path::new(&p).exists() {
                        let diag = format!(
                            "d3dview {}\nadapter: {} [{}]\nlog_dir: {}\nmissing_file: {p}",
                            env!("CARGO_PKG_VERSION"),
                            self.report.name,
                            self.report.backend,
                            logging::log_dir().display()
                        );
                        self.error_dialog = Some(ErrorDialog {
                            title: "File not found".into(),
                            message: format!("`{p}` no longer exists at that path."),
                            hint: "Remove it from Recent or open the moved file (\"Locate…\" flow arrives in M4b).".into(),
                            diagnostics: diag,
                        });
                    } else {
                        self.layout.push_recent(p.clone());
                        self.layout_dirty = true;
                        self.toasts
                            .push(LogLevel::Info, "Loading wires in M4a.", None);
                    }
                }
                ShellAction::RemoveRecent(p) => {
                    self.layout.recent_files.retain(|x| x != &p);
                    self.layout_dirty = true;
                }
                ShellAction::ToggleLeft => {
                    self.saved_panels = None;
                    self.layout.show_left = !self.layout.show_left;
                    self.layout_dirty = true;
                }
                ShellAction::ToggleRight => {
                    self.saved_panels = None;
                    self.layout.show_right = !self.layout.show_right;
                    self.layout_dirty = true;
                }
                ShellAction::ToggleLog => {
                    self.saved_panels = None;
                    self.layout.show_log = !self.layout.show_log;
                    self.layout_dirty = true;
                }
                ShellAction::ToggleCanvasOnly => {
                    if let Some(prev) = self.saved_panels.take() {
                        self.layout.show_left = prev.show_left;
                        self.layout.show_right = prev.show_right;
                        self.layout.show_log = prev.show_log;
                        self.canvas_only_chip_until = None;
                    } else {
                        self.saved_panels = Some(SavedPanels {
                            show_left: self.layout.show_left,
                            show_right: self.layout.show_right,
                            show_log: self.layout.show_log,
                        });
                        self.layout.show_left = false;
                        self.layout.show_right = false;
                        self.layout.show_log = false;
                        self.canvas_only_chip_until = Some(Instant::now() + Duration::from_secs(2));
                    }
                    self.layout_dirty = true;
                }
                ShellAction::ResetLayout => {
                    self.saved_panels = None;
                    self.canvas_only_chip_until = None;
                    self.layout.reset_layout();
                    self.layout_dirty = true;
                    let dark = self.layout.theme_mode.resolve_dark(ctx.system_theme());
                    apply_theme(ctx, Palette::for_dark(dark), self.layout.ui_scale);
                    self.applied_dark = dark;
                    self.canvas.update_grid_theme(dark);
                    self.needs_render = true;
                    self.toasts
                        .push(LogLevel::Info, "Layout reset to defaults.", None);
                }
                ShellAction::CycleTheme => {
                    let next = self.layout.theme_mode.cycle();
                    self.layout.theme_mode = next;
                    self.layout_dirty = true;
                }
                ShellAction::SetTheme(m) => {
                    self.layout.theme_mode = m;
                    self.layout_dirty = true;
                }
                ShellAction::SetUiScale(s) => {
                    self.layout.ui_scale = s;
                    self.layout_dirty = true;
                    let dark = self.layout.theme_mode.resolve_dark(ctx.system_theme());
                    apply_theme(ctx, Palette::for_dark(dark), s);
                    self.needs_render = true;
                }
                ShellAction::SetQuality(q) => {
                    self.layout.quality = q;
                    self.layout_dirty = true;
                    self.needs_render = true;
                }
                ShellAction::SetSecondaryCrs(c) => {
                    self.layout.secondary_crs = c;
                    self.layout_dirty = true;
                }
                ShellAction::ToggleHelp => {
                    self.show_help = !self.show_help;
                }
                ShellAction::TogglePerfHud => {
                    self.show_perf_hud = !self.show_perf_hud;
                }
                ShellAction::DismissToast(id) => {
                    self.toasts.dismiss(id);
                }
                ShellAction::ToastViewLog => {
                    self.layout.show_log = true;
                    self.layout_dirty = true;
                }
                ShellAction::CopyText(text, label) => {
                    ctx.copy_text(text);
                    self.toasts.push(LogLevel::Info, label, None);
                }
                ShellAction::ClearLog => {
                    self.log.clear();
                }
                ShellAction::OpenLogPath => {
                    let p = logging::log_dir().join("d3dview.log").display().to_string();
                    ctx.copy_text(p.clone());
                    self.toasts
                        .push(LogLevel::Info, format!("Log path copied: {p}"), None);
                }
                ShellAction::CloseErrorDialog => {
                    self.error_dialog = None;
                }
                ShellAction::RequestRedraw => {
                    self.layout_dirty = true;
                    self.needs_render = true;
                }
            }
        }
    }
}

impl eframe::App for D3dApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        let ppp = ctx.pixels_per_point();

        // Sync theme if System mode changed or user toggled theme.
        let want_dark = self.layout.theme_mode.resolve_dark(ctx.system_theme());
        if want_dark != self.applied_dark {
            self.applied_dark = want_dark;
            apply_theme(&ctx, Palette::for_dark(want_dark), self.layout.ui_scale);
            self.canvas.update_grid_theme(want_dark);
            self.needs_render = true;
        }
        let palette = Palette::for_dark(self.applied_dark);

        // Full-window drag-and-drop.
        let (dropped, drag_hovering) =
            ctx.input(|i| (i.raw.dropped_files.clone(), !i.raw.hovered_files.is_empty()));
        if !dropped.is_empty() {
            self.handle_dropped_files(&dropped);
        }

        // Shortcuts (never steal single keys while typing in text fields).
        let typing = ctx.egui_wants_keyboard_input();
        let any_modal = self.show_help || self.error_dialog.is_some();
        let mut actions = Vec::new();
        ctx.input(|i| {
            if i.key_pressed(egui::Key::F1) {
                actions.push(ShellAction::ToggleHelp);
            }
            if i.key_pressed(egui::Key::F3) {
                actions.push(ShellAction::TogglePerfHud);
            }
            if i.modifiers.command && i.key_pressed(egui::Key::O) {
                actions.push(ShellAction::OpenStub);
            }
            if i.key_pressed(egui::Key::Escape) {
                if self.error_dialog.is_some() {
                    actions.push(ShellAction::CloseErrorDialog);
                } else if self.show_help {
                    actions.push(ShellAction::ToggleHelp);
                } else if self.zoom_box_mode {
                    actions.push(ShellAction::ZoomBoxToggle);
                }
            }
            if !typing && !any_modal {
                if i.key_pressed(egui::Key::L) && !i.modifiers.shift && !i.modifiers.command {
                    actions.push(ShellAction::ToggleLeft);
                }
                if i.key_pressed(egui::Key::P) && !i.modifiers.shift && !i.modifiers.command {
                    actions.push(ShellAction::ToggleRight);
                }
                if i.key_pressed(egui::Key::F) && !i.modifiers.command {
                    actions.push(ShellAction::FitStub);
                }
                if i.key_pressed(egui::Key::Tab) && !i.modifiers.any() {
                    actions.push(ShellAction::ToggleCanvasOnly);
                }
            }
        });

        let canvas_only = self.saved_panels.is_some();
        let before_layout_sizes = (
            self.layout.left_width,
            self.layout.right_width,
            self.layout.log_height,
        );

        if !canvas_only {
            show_toolbar(
                ui,
                palette,
                &mut self.layout,
                self.zoom_box_mode,
                &mut actions,
            );
            if self.layout.show_left {
                show_left_panel(
                    ui,
                    palette,
                    &mut self.layout,
                    &self.open_files,
                    &mut actions,
                );
            }
            if self.layout.show_right {
                show_right_panel(ui, palette, &mut self.layout, &self.report, &mut actions);
            }
            show_status_bar(
                ui,
                palette,
                &self.layout,
                &self.report,
                ppp,
                self.open_files.len(),
            );
            show_time_bar_slot(ui, palette, false);
            if self.layout.show_log {
                show_log_panel(ui, palette, &mut self.layout, &mut self.log, &mut actions);
            }
        }

        if (self.layout.left_width - before_layout_sizes.0).abs() > 0.5
            || (self.layout.right_width - before_layout_sizes.1).abs() > 0.5
            || (self.layout.log_height - before_layout_sizes.2).abs() > 0.5
        {
            self.layout_dirty = true;
        }

        // Central offscreen canvas.
        let mut canvas_rect = egui::Rect::NOTHING;
        let use_msaa4 = self.use_msaa4();
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE.fill(palette.bg_canvas))
            .show(ui, |ui| {
                let avail = ui.available_size();
                canvas_rect = ui.max_rect();
                let w = ((avail.x * ppp).round() as u32).max(1);
                let h = ((avail.y * ppp).round() as u32).max(1);
                if self.canvas.ensure_target(w, h, use_msaa4) {
                    self.needs_render = true;
                }
                if self.bench_frames.is_some() && !self.bench_done {
                    self.needs_render = true;
                }
                ui.add(
                    egui::Image::new(egui::load::SizedTexture::new(self.canvas.texture_id, avail))
                        .fit_to_exact_size(avail),
                );
            });

        if self.needs_render {
            self.canvas.render_placeholder(
                palette,
                use_msaa4,
                &self.report,
                !self.open_files.is_empty(),
            );
            self.needs_render = false;
        }

        if self.open_files.is_empty() && !canvas_only {
            panels::show_welcome_overlay(
                &ctx,
                palette,
                &self.layout,
                canvas_rect,
                drag_hovering,
                &mut actions,
            );
        }

        if canvas_only && let Some(until) = self.canvas_only_chip_until {
            if Instant::now() < until {
                egui::Area::new(egui::Id::unique("canvas_only_chip"))
                    .anchor(egui::Align2::RIGHT_BOTTOM, egui::vec2(-14.0, -14.0))
                    .show(&ctx, |ui| {
                        egui::Frame::NONE
                            .fill(palette.bg_elevated.linear_multiply(0.9))
                            .stroke(egui::Stroke::new(1.0, palette.border_subtle))
                            .corner_radius(egui::CornerRadius::same(6))
                            .inner_margin(egui::Margin::symmetric(10, 5))
                            .show(ui, |ui| {
                                ui.label(
                                    egui::RichText::new("Press Tab to show panels")
                                        .size(11.5)
                                        .color(palette.text_secondary),
                                );
                            });
                    });
                ctx.request_repaint_after(until.saturating_duration_since(Instant::now()));
            } else {
                self.canvas_only_chip_until = None;
            }
        }

        if self.show_perf_hud {
            let t = self.canvas.active_target(use_msaa4);
            show_perf_hud(
                &ctx,
                palette,
                panels::PerfHudInfo {
                    report: &self.report,
                    quality: self.layout.quality,
                    offscreen_renders: self.canvas.offscreen_renders,
                    target_resizes: self.canvas.target_resizes,
                    target_size: (t.width, t.height),
                    msaa: t.sample_count,
                },
            );
        }

        let hovered_toast = show_toasts(&ctx, palette, &self.toasts, &mut actions);
        if let Some(wake) = self.toasts.tick(hovered_toast) {
            ctx.request_repaint_after(wake);
        }

        if let Some(dialog) = &self.error_dialog {
            show_error_dialog(&ctx, palette, dialog, &mut actions);
        }
        if self.show_help {
            show_shortcut_sheet(&ctx, palette, &mut self.show_help);
        }

        self.handle_actions(&ctx, actions);
        self.save_layout_if_dirty();

        // Optional bench / idle smoke drivers (same interface as M0).
        if let Some(target_frames) = self.bench_frames
            && !self.bench_done
        {
            let now = Instant::now();
            if let Some(last) = self.bench_last {
                self.bench_times
                    .push(now.duration_since(last).as_secs_f64() * 1000.0);
            }
            self.bench_last = Some(now);
            if self.bench_times.len() as u32 >= target_frames {
                let mut t = self.bench_times.clone();
                t.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
                let avg = t.iter().sum::<f64>() / t.len().max(1) as f64;
                let p50 = t[t.len() / 2];
                let p95 = t[((t.len() - 1) as f64 * 0.95).round() as usize];
                eprintln!(
                    "bench: frames={} avg_frame_ms={:.2} p50={:.2} p95={:.2} fps={:.1} offscreen_renders={} target_resizes={} (shell placeholder only)",
                    t.len(),
                    avg,
                    p50,
                    p95,
                    if avg > 0.0 { 1000.0 / avg } else { 0.0 },
                    self.canvas.offscreen_renders,
                    self.canvas.target_resizes
                );
                self.bench_done = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            } else {
                ctx.request_repaint();
            }
        }
        if let (Some(start), Some(secs)) = (self.smoke_start, self.smoke_secs) {
            let elapsed = start.elapsed().as_secs_f32();
            if elapsed >= secs {
                eprintln!(
                    "smoke: elapsed={:.2}s offscreen_renders={} target_resizes={}",
                    elapsed, self.canvas.offscreen_renders, self.canvas.target_resizes
                );
                self.smoke_start = None;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            } else {
                ctx.request_repaint_after(Duration::from_millis(100));
            }
        }
    }

    fn on_exit(&mut self) {
        self.save_layout_if_dirty();
    }
}
