//! Export Animation dialog (`task125` / `task120` GUI half).
//!
//! Renders deterministic 2D map animation frames on a background thread using `d3d-render`
//! and writes either a PNG sequence (always available) or MP4 / WebM / GIF via `ffmpeg`.

use std::path::PathBuf;
use std::sync::mpsc::Receiver;

use d3d_core::CancelToken;
use eframe::egui::{self, Align2, RichText, Vec2};

use crate::theme::Palette;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExportFormat {
    Mp4,
    Webm,
    Gif,
    PngSequence,
}

impl ExportFormat {
    pub const ALL: [ExportFormat; 4] = [
        ExportFormat::Mp4,
        ExportFormat::Webm,
        ExportFormat::Gif,
        ExportFormat::PngSequence,
    ];

    pub fn label(self) -> &'static str {
        match self {
            ExportFormat::Mp4 => "MP4 (H.264)",
            ExportFormat::Webm => "WebM (VP9)",
            ExportFormat::Gif => "GIF",
            ExportFormat::PngSequence => "PNG sequence",
        }
    }

    pub fn ext(self) -> &'static str {
        match self {
            ExportFormat::Mp4 => "mp4",
            ExportFormat::Webm => "webm",
            ExportFormat::Gif => "gif",
            ExportFormat::PngSequence => "png",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExportResolution {
    Canvas,
    P1080,
    P1440,
    P4k,
}

impl ExportResolution {
    pub const ALL: [ExportResolution; 4] = [
        ExportResolution::Canvas,
        ExportResolution::P1080,
        ExportResolution::P1440,
        ExportResolution::P4k,
    ];

    pub fn label(self) -> &'static str {
        match self {
            ExportResolution::Canvas => "Canvas",
            ExportResolution::P1080 => "1920×1080",
            ExportResolution::P1440 => "2560×1440",
            ExportResolution::P4k => "3840×2160",
        }
    }

    pub fn dims(self, canvas: (u32, u32)) -> (u32, u32) {
        match self {
            ExportResolution::Canvas => (canvas.0.max(2), canvas.1.max(2)),
            ExportResolution::P1080 => (1920, 1080),
            ExportResolution::P1440 => (2560, 1440),
            ExportResolution::P4k => (3840, 2160),
        }
    }
}

pub enum ExportEvent {
    Progress {
        done: usize,
        total: usize,
        eta_s: f64,
    },
    Done {
        output: PathBuf,
        frames: usize,
    },
    Failed {
        error: String,
    },
}

pub struct ExportJob {
    pub rx: Receiver<ExportEvent>,
    pub cancel: CancelToken,
    pub done: usize,
    pub total: usize,
    pub eta_s: f64,
}

pub struct ExportDialogState {
    pub open: bool,
    pub frame_in: usize,
    pub frame_out: usize,
    pub stride: usize,
    pub fps: u32,
    pub resolution: ExportResolution,
    pub format: ExportFormat,
    pub crf: u32,
    pub colorbar: bool,
    pub timestamp: bool,
    pub title: String,
    pub scale_bar: bool,
    pub graticule: bool,
    pub output_path: String,
    pub ffmpeg_ok: Option<bool>,
    pub job: Option<ExportJob>,
    pub last_preview_info: Option<String>,
}

impl Default for ExportDialogState {
    fn default() -> Self {
        Self {
            open: false,
            frame_in: 0,
            frame_out: 0,
            stride: 1,
            fps: 15,
            resolution: ExportResolution::P1080,
            format: ExportFormat::Mp4,
            crf: 20,
            colorbar: true,
            timestamp: true,
            title: String::new(),
            scale_bar: true,
            graticule: false,
            output_path: String::new(),
            ffmpeg_ok: None,
            job: None,
            last_preview_info: None,
        }
    }
}

impl ExportDialogState {
    pub fn estimated_frames(&self) -> usize {
        if self.frame_out < self.frame_in {
            0
        } else {
            (self.frame_out - self.frame_in) / self.stride.max(1) + 1
        }
    }

    pub fn estimated_duration_s(&self) -> f64 {
        self.estimated_frames() as f64 / self.fps.max(1) as f64
    }
}

pub enum ExportDialogAction {
    BrowseOutput,
    PreviewFrame,
    StartExport,
    CancelExport,
    Close,
}

pub fn show_export_dialog(
    ctx: &egui::Context,
    palette: Palette,
    st: &mut ExportDialogState,
    n_steps: usize,
    canvas_size: (u32, u32),
) -> Option<ExportDialogAction> {
    if !st.open {
        return None;
    }
    let mut act = None;
    let mut open = st.open;
    let max_idx = n_steps.saturating_sub(1);
    st.frame_in = st.frame_in.min(max_idx);
    st.frame_out = st.frame_out.min(max_idx).max(st.frame_in);
    let busy = st.job.is_some();

    egui::Window::new("Export animation")
        .open(&mut open)
        .collapsible(false)
        .resizable(false)
        .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
        .default_width(440.0)
        .show(ctx, |ui| {
            let ff_txt = match st.ffmpeg_ok {
                Some(true) => ("ffmpeg detected", palette.accent_primary),
                Some(false) => (
                    "ffmpeg not found (PNG sequence available)",
                    palette.status_warn,
                ),
                None => ("checking ffmpeg…", palette.text_secondary),
            };
            ui.label(RichText::new(ff_txt.0).size(11.0).color(ff_txt.1));
            ui.separator();

            ui.add_enabled_ui(!busy, |ui| {
                egui::Grid::new("export_anim_grid")
                    .num_columns(2)
                    .spacing([14.0, 6.0])
                    .show(ui, |ui| {
                        ui.label("Range");
                        ui.horizontal(|ui| {
                            ui.add(
                                egui::DragValue::new(&mut st.frame_in)
                                    .range(0..=max_idx)
                                    .prefix("in "),
                            );
                            ui.add(
                                egui::DragValue::new(&mut st.frame_out)
                                    .range(st.frame_in..=max_idx)
                                    .prefix("out "),
                            );
                            ui.add(
                                egui::DragValue::new(&mut st.stride)
                                    .range(1..=100)
                                    .prefix("stride "),
                            );
                        });
                        ui.end_row();

                        ui.label("FPS");
                        ui.horizontal(|ui| {
                            for f in [10u32, 15, 24, 30] {
                                ui.selectable_value(&mut st.fps, f, format!("{f}"));
                            }
                        });
                        ui.end_row();

                        ui.label("Resolution");
                        egui::ComboBox::from_id_salt("exp_res")
                            .selected_text(st.resolution.label())
                            .width(180.0)
                            .show_ui(ui, |ui| {
                                for r in ExportResolution::ALL {
                                    ui.selectable_value(&mut st.resolution, r, r.label());
                                }
                            });
                        ui.end_row();

                        ui.label("Format");
                        egui::ComboBox::from_id_salt("exp_fmt")
                            .selected_text(st.format.label())
                            .width(180.0)
                            .show_ui(ui, |ui| {
                                for f in ExportFormat::ALL {
                                    ui.selectable_value(&mut st.format, f, f.label());
                                }
                            });
                        ui.end_row();

                        if matches!(st.format, ExportFormat::Mp4 | ExportFormat::Webm) {
                            ui.label("Quality (CRF)");
                            ui.add(egui::Slider::new(&mut st.crf, 12..=36));
                            ui.end_row();
                        }

                        ui.label("Title");
                        ui.text_edit_singleline(&mut st.title);
                        ui.end_row();

                        ui.label("Output");
                        ui.horizontal(|ui| {
                            ui.text_edit_singleline(&mut st.output_path);
                            if ui.small_button("Browse…").clicked() {
                                act = Some(ExportDialogAction::BrowseOutput);
                            }
                        });
                        ui.end_row();
                    });

                ui.add_space(4.0);
                ui.horizontal_wrapped(|ui| {
                    ui.checkbox(&mut st.colorbar, "Colorbar");
                    ui.checkbox(&mut st.timestamp, "Timestamp");
                    ui.checkbox(&mut st.scale_bar, "Scale bar");
                    ui.checkbox(&mut st.graticule, "Graticule");
                });
            });

            let (rw, rh) = st.resolution.dims(canvas_size);
            ui.add_space(4.0);
            ui.label(
                RichText::new(format!(
                    "Estimate: {} frames · {:.1} s · {rw}×{rh}",
                    st.estimated_frames(),
                    st.estimated_duration_s()
                ))
                .monospace()
                .size(11.0)
                .color(palette.text_secondary),
            );
            if let Some(info) = &st.last_preview_info {
                ui.label(RichText::new(info).size(11.0).color(palette.accent_primary));
            }

            if let Some(job) = &st.job {
                let frac = if job.total > 0 {
                    job.done as f32 / job.total as f32
                } else {
                    0.0
                };
                ui.add(egui::ProgressBar::new(frac).text(format!(
                    "{}/{} · ETA {:.1}s",
                    job.done, job.total, job.eta_s
                )));
            }

            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if busy {
                    if ui.button("Cancel").clicked() {
                        act = Some(ExportDialogAction::CancelExport);
                    }
                } else {
                    if ui.button("Preview frame").clicked() {
                        act = Some(ExportDialogAction::PreviewFrame);
                    }
                    if ui
                        .add_enabled(
                            st.estimated_frames() > 0 && !st.output_path.trim().is_empty(),
                            egui::Button::new("Start export"),
                        )
                        .clicked()
                    {
                        act = Some(ExportDialogAction::StartExport);
                    }
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button("Close").clicked() {
                        act = Some(ExportDialogAction::Close);
                    }
                });
            });
        });

    if !open {
        st.open = false;
        act = Some(ExportDialogAction::Close);
    }
    act
}

/// Checks whether `ffmpeg` is executable on `PATH` (used non-blockingly at dialog open).
pub fn probe_ffmpeg() -> bool {
    std::process::Command::new("ffmpeg")
        .arg("-version")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}
