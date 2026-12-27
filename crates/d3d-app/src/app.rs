//! `D3dApp` — wires the M0.5 shell to the M2 sparse-tile renderer and M3 node/face/edge
//! scalar coloring, LUT colormaps, smart bathymetry defaults, Inspector style controls,
//! edge-scalar zoom-hint pill, f64 camera/input, quality governor, and background loader.

use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

use d3d_core::geo::{ScalarLocation, edge_lengths, face_areas};
use d3d_core::ugrid::read_ugrid;
use d3d_core::{CancelToken, Mesh, OverlayConfig, ReadOptions, logging};
use d3d_render::{
    AdapterReport, Camera2D, CameraAnimator, Colormap, DEFAULT_TARGET_FACES, LayerDrawOptions,
    MeshCpuTiles, QualityGovernor, ScalarStyle, TileAabb, build_tiles, dynamic_utm_label,
    inverse_web_mercator, smart_default_range, symmetric_range,
};
use eframe::egui;

use crate::canvas::CanvasHost;
use crate::layout::{
    LoadOutcome, SecondaryCrsReadout, UiLayoutState, default_layout_path, load_layout, save_layout,
};
use crate::panels::{
    self, InspectorState, ScalarChoice, ShellAction, StatusInfo, show_error_dialog,
    show_left_panel, show_log_panel, show_perf_hud, show_right_panel, show_shortcut_sheet,
    show_status_bar, show_time_bar_slot, show_toasts, show_toolbar,
};
use crate::theme::{Palette, apply_theme, install_fonts};
use crate::ui_state::{AppLog, ErrorDialog, LogLevel, SavedPanels, ToastAction, ToastQueue};

enum LoadEvent {
    Progress {
        stage: String,
        fraction: f32,
    },
    Done {
        path: PathBuf,
        crs_label: String,
        cpu: Box<MeshCpuTiles>,
        node_z: Option<Vec<f32>>,
        mesh_for_derived: Box<Mesh>,
        elapsed_ms: f64,
    },
    Failed {
        path: PathBuf,
        error: String,
    },
}

struct ActiveLoad {
    rx: Receiver<LoadEvent>,
    cancel: CancelToken,
    stage: String,
    fraction: f32,
}

pub struct D3dApp {
    report: AdapterReport,
    canvas: CanvasHost,
    layout: UiLayoutState,
    layout_path: PathBuf,
    layout_dirty: bool,
    applied_dark: bool,
    needs_render: bool,
    camera: Camera2D,
    cam_anim: Option<CameraAnimator>,
    view_history: Vec<Camera2D>,
    view_hist_idx: usize,
    zoom_box_mode: bool,
    zoom_box_start: Option<egui::Pos2>,
    last_canvas_px: (f64, f64),
    cursor_text: String,
    loaded_crs_label: String,
    // M3 scalar state
    loaded_mesh: Option<Mesh>,
    node_z_f32: Option<Vec<f32>>,
    face_area_f32: Option<Vec<f32>>,
    edge_len_f32: Option<Vec<f32>>,
    scalar_choice: ScalarChoice,
    scalar_style: ScalarStyle,
    draw_edges: bool,
    force_edges: bool,
    quality_gov: QualityGovernor,
    last_frame_start: Option<Instant>,
    rolling_frame_ms: f64,
    show_help: bool,
    show_perf_hud: bool,
    saved_panels: Option<SavedPanels>,
    canvas_only_chip_until: Option<Instant>,
    open_files: Vec<String>,
    active_load: Option<ActiveLoad>,
    log: AppLog,
    toasts: ToastQueue,
    error_dialog: Option<ErrorDialog>,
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
        let report = d3d_render::adapter::adapter_report(&rs.adapter);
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

        let mut app = Self {
            report,
            canvas,
            layout,
            layout_path,
            layout_dirty: false,
            applied_dark: dark,
            needs_render: true,
            camera: Camera2D::default(),
            cam_anim: None,
            view_history: Vec::new(),
            view_hist_idx: 0,
            zoom_box_mode: false,
            zoom_box_start: None,
            last_canvas_px: (800.0, 600.0),
            cursor_text: "—°E, —°N".into(),
            loaded_crs_label: String::new(),
            loaded_mesh: None,
            node_z_f32: None,
            face_area_f32: None,
            edge_len_f32: None,
            scalar_choice: ScalarChoice::Flat,
            scalar_style: ScalarStyle::default(),
            draw_edges: true,
            force_edges: false,
            quality_gov: QualityGovernor::default(),
            last_frame_start: None,
            rolling_frame_ms: 0.0,
            show_help: false,
            show_perf_hud: false,
            saved_panels: None,
            canvas_only_chip_until: None,
            open_files: Vec::new(),
            active_load: None,
            log,
            toasts,
            error_dialog: None,
            smoke_start: Some(Instant::now()),
            smoke_secs,
            bench_frames,
            bench_last: None,
            bench_times: Vec::new(),
            bench_done: false,
        };

        if let Some(arg) = std::env::args().skip(1).find(|a| !a.starts_with('-')) {
            app.start_load(PathBuf::from(arg));
        }

        Ok(app)
    }

    fn current_scalar_values(&self) -> Option<&[f32]> {
        match self.scalar_choice {
            ScalarChoice::Flat => None,
            ScalarChoice::NodeZ => self.node_z_f32.as_deref(),
            ScalarChoice::FaceArea => self.face_area_f32.as_deref(),
            ScalarChoice::EdgeLength => self.edge_len_f32.as_deref(),
        }
    }

    fn select_scalar(&mut self, choice: ScalarChoice) {
        self.scalar_choice = choice;
        match choice {
            ScalarChoice::Flat => {
                self.scalar_style.active = false;
                self.canvas.recolor_preview(&self.scalar_style);
                self.canvas.reset_geom_upload_counter();
            }
            ScalarChoice::NodeZ => {
                if let Some(vals) = self.node_z_f32.clone() {
                    let (lo, hi) = smart_default_range(&vals, Colormap::Bathymetry);
                    self.scalar_style = ScalarStyle {
                        active: true,
                        domain: ScalarLocation::Node,
                        name: "z".into(),
                        units: "m".into(),
                        colormap: Colormap::Bathymetry,
                        range_min: lo,
                        range_max: hi,
                        ..self.scalar_style.clone()
                    };
                    self.canvas.write_scalar_slice(ScalarLocation::Node, &vals);
                    self.canvas.recolor_preview(&self.scalar_style);
                    self.canvas.reset_geom_upload_counter();
                }
            }
            ScalarChoice::FaceArea => {
                if self.face_area_f32.is_none()
                    && let Some(m) = &self.loaded_mesh
                    && let Ok(areas) = face_areas(m, None)
                {
                    self.face_area_f32 = Some(areas.into_iter().map(|v| v as f32).collect());
                }
                if let Some(vals) = self.face_area_f32.clone() {
                    let (lo, hi) = smart_default_range(&vals, Colormap::Viridis);
                    self.scalar_style = ScalarStyle {
                        active: true,
                        domain: ScalarLocation::Face,
                        name: "area".into(),
                        units: "m2".into(),
                        colormap: Colormap::Viridis,
                        range_min: lo,
                        range_max: hi,
                        ..self.scalar_style.clone()
                    };
                    self.canvas.write_scalar_slice(ScalarLocation::Face, &vals);
                    self.canvas.reset_geom_upload_counter();
                }
            }
            ScalarChoice::EdgeLength => {
                if self.edge_len_f32.is_none()
                    && let Some(m) = &self.loaded_mesh
                    && let Ok(lens) = edge_lengths(m, None)
                {
                    self.edge_len_f32 = Some(lens.into_iter().map(|v| v as f32).collect());
                }
                if let Some(vals) = self.edge_len_f32.clone() {
                    let (lo, hi) = smart_default_range(&vals, Colormap::Turbo);
                    self.scalar_style = ScalarStyle {
                        active: true,
                        domain: ScalarLocation::Edge,
                        name: "edge_length".into(),
                        units: "m".into(),
                        colormap: Colormap::Turbo,
                        range_min: lo,
                        range_max: hi,
                        ..self.scalar_style.clone()
                    };
                    self.canvas.write_scalar_slice(ScalarLocation::Edge, &vals);
                    self.canvas.reset_geom_upload_counter();
                }
            }
        }
        self.needs_render = true;
    }

    fn start_load(&mut self, path: PathBuf) {
        let lower = path.display().to_string().to_ascii_lowercase();
        if !lower.ends_with(".nc") {
            let p_str = path.display().to_string();
            if lower.ends_with(".pli") || lower.ends_with(".d3dv.json") {
                self.layout.push_recent(p_str);
                self.layout_dirty = true;
                self.toasts.push(
                    LogLevel::Info,
                    "PLI / workspace overlay wiring arrives in M4a/M4b.",
                    None,
                );
            } else {
                self.show_unsupported_error(&p_str, "Unsupported file extension");
            }
            return;
        }
        if let Some(prev) = self.active_load.take() {
            prev.cancel.cancel();
        }
        let cancel = CancelToken::new();
        let (tx, rx) = mpsc::channel();
        let tx_prog = tx.clone();
        let cancel_bg = cancel.clone();
        let path_bg = path.clone();
        self.log
            .push(LogLevel::Info, format!("Loading {}", path.display()));
        std::thread::spawn(move || {
            let t0 = Instant::now();
            let opts = ReadOptions::new()
                .with_cancel(cancel_bg)
                .with_progress(move |ev| {
                    let _ = tx_prog.send(LoadEvent::Progress {
                        stage: ev.stage,
                        fraction: ev.fraction * 0.75,
                    });
                });
            match read_ugrid(&path_bg, &opts) {
                Ok(mesh) => {
                    let _ = tx.send(LoadEvent::Progress {
                        stage: "tiling".into(),
                        fraction: 0.80,
                    });
                    let crs_label = mesh.crs.label();
                    let node_z = mesh
                        .node_z
                        .as_ref()
                        .map(|z| z.iter().map(|&v| v as f32).collect::<Vec<f32>>());
                    let cpu = build_tiles(&mesh, DEFAULT_TARGET_FACES);
                    let elapsed_ms = t0.elapsed().as_secs_f64() * 1000.0;
                    let _ = tx.send(LoadEvent::Done {
                        path: path_bg,
                        crs_label,
                        cpu: Box::new(cpu),
                        node_z,
                        mesh_for_derived: Box::new(mesh),
                        elapsed_ms,
                    });
                }
                Err(e) => {
                    let _ = tx.send(LoadEvent::Failed {
                        path: path_bg,
                        error: e.to_string(),
                    });
                }
            }
        });
        self.active_load = Some(ActiveLoad {
            rx,
            cancel,
            stage: "open".into(),
            fraction: 0.0,
        });
    }

    fn show_unsupported_error(&mut self, path: &str, msg: &str) {
        let diag = format!(
            "d3dview {}\nadapter: {} [{}]\nlog_dir: {}\nfile: {path}\nerror: {msg}",
            env!("CARGO_PKG_VERSION"),
            self.report.name,
            self.report.backend,
            logging::log_dir().display()
        );
        self.log
            .push(LogLevel::Error, format!("Failed to open `{path}`: {msg}"));
        self.error_dialog = Some(ErrorDialog {
            title: "Cannot open file".into(),
            message: format!("{msg}\n\nFile: {path}"),
            hint: "Phase 1 supports FM UGRID *_net.nc (netCDF3/4) with cf_role=mesh_topology and .pli overlays.".into(),
            diagnostics: diag,
        });
    }

    fn poll_loader(&mut self, ctx: &egui::Context) {
        let mut finished = false;
        let mut loaded_event = None;
        let mut failed_event = None;
        if let Some(load) = &mut self.active_load {
            while let Ok(ev) = load.rx.try_recv() {
                match ev {
                    LoadEvent::Progress { stage, fraction } => {
                        load.stage = stage;
                        load.fraction = fraction;
                    }
                    LoadEvent::Done {
                        path,
                        crs_label,
                        cpu,
                        node_z,
                        mesh_for_derived,
                        elapsed_ms,
                    } => {
                        loaded_event =
                            Some((path, crs_label, cpu, node_z, mesh_for_derived, elapsed_ms));
                        finished = true;
                        break;
                    }
                    LoadEvent::Failed { path, error } => {
                        failed_event = Some((path, error));
                        finished = true;
                        break;
                    }
                }
            }
        }
        if finished {
            self.active_load = None;
        } else if self.active_load.is_some() {
            ctx.request_repaint_after(Duration::from_millis(33));
        }

        if let Some((path, crs_label, cpu, node_z, mesh, elapsed_ms)) = loaded_event {
            let faces = cpu.face_count;
            let nodes = cpu.node_count;
            let tiles = cpu.tiles.len();
            let bounds = cpu.bounds;
            self.canvas.set_mesh(*cpu);
            self.loaded_mesh = Some(*mesh);
            self.node_z_f32 = node_z;
            self.face_area_f32 = None;
            self.edge_len_f32 = None;
            self.force_edges = false;
            if self.node_z_f32.is_some() {
                self.select_scalar(ScalarChoice::NodeZ);
            } else {
                self.select_scalar(ScalarChoice::Flat);
            }
            let p_str = path.display().to_string();
            let short = path
                .file_name()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_else(|| p_str.clone());
            self.open_files.clear();
            self.open_files.push(short.clone());
            self.layout.push_recent(p_str);
            self.layout_dirty = true;
            self.loaded_crs_label = crs_label;
            let fit =
                Camera2D::fit_bounds(bounds, self.last_canvas_px.0, self.last_canvas_px.1, 0.05);
            self.camera = fit;
            self.cam_anim = None;
            self.view_history.clear();
            self.view_history.push(fit);
            self.view_hist_idx = 0;
            self.needs_render = true;
            let msg = format!(
                "Loaded {short}: {faces} faces, {nodes} nodes, {tiles} tiles ({elapsed_ms:.0} ms)"
            );
            self.log.push(LogLevel::Info, msg.clone());
            self.toasts.push(LogLevel::Info, msg, None);
        }

        if let Some((path, error)) = failed_event {
            if error.to_ascii_lowercase().contains("cancelled") {
                self.log
                    .push(LogLevel::Info, format!("Cancelled {}", path.display()));
                self.toasts.push(LogLevel::Info, "Load cancelled.", None);
            } else {
                self.show_unsupported_error(&path.display().to_string(), &error);
            }
        }
    }

    fn animate_to(&mut self, target: Camera2D, duration_ms: u64) {
        self.cam_anim = Some(CameraAnimator::new(self.camera, target, duration_ms));
        self.needs_render = true;
    }

    fn push_history(&mut self, cam: Camera2D) {
        if self.view_history.len() > self.view_hist_idx + 1 {
            self.view_history.truncate(self.view_hist_idx + 1);
        }
        self.view_history.push(cam);
        if self.view_history.len() > 32 {
            self.view_history.remove(0);
        }
        self.view_hist_idx = self.view_history.len().saturating_sub(1);
    }

    fn fit_mesh(&mut self) {
        let Some(mesh) = self.canvas.mesh() else {
            return;
        };
        let target = Camera2D::fit_bounds(
            mesh.bounds,
            self.last_canvas_px.0,
            self.last_canvas_px.1,
            0.05,
        );
        self.push_history(self.camera);
        self.animate_to(target, 200);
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

    fn open_file_dialog(&mut self) {
        if let Some(path) = rfd::FileDialog::new()
            .add_filter("Delft3D UGRID / PLI", &["nc", "pli"])
            .pick_file()
        {
            self.start_load(path);
        }
    }

    fn handle_actions(&mut self, ctx: &egui::Context, actions: Vec<ShellAction>) {
        for action in actions {
            match action {
                ShellAction::OpenStub => self.open_file_dialog(),
                ShellAction::FitStub => self.fit_mesh(),
                ShellAction::ZoomBoxToggle => {
                    self.zoom_box_mode = !self.zoom_box_mode;
                    self.zoom_box_start = None;
                }
                ShellAction::HistoryBack => {
                    if self.view_hist_idx > 0 {
                        self.view_hist_idx -= 1;
                        let target = self.view_history[self.view_hist_idx];
                        self.animate_to(target, 180);
                    }
                }
                ShellAction::HistoryForward => {
                    if self.view_hist_idx + 1 < self.view_history.len() {
                        self.view_hist_idx += 1;
                        let target = self.view_history[self.view_hist_idx];
                        self.animate_to(target, 180);
                    }
                }
                ShellAction::OpenRecent(p) => self.start_load(PathBuf::from(p)),
                ShellAction::RemoveRecent(p) => {
                    self.layout.recent_files.retain(|x| x != &p);
                    self.layout_dirty = true;
                }
                ShellAction::CancelLoad => {
                    if let Some(load) = &self.active_load {
                        load.cancel.cancel();
                    }
                }
                ShellAction::SelectScalar(c) => self.select_scalar(c),
                ShellAction::StyleChanged => {
                    if self.scalar_style.active && self.scalar_style.domain == ScalarLocation::Node
                    {
                        self.canvas.recolor_preview(&self.scalar_style);
                    }
                    self.canvas.reset_geom_upload_counter();
                    self.needs_render = true;
                }
                ShellAction::ResetRange => {
                    if let Some(vals) = self.current_scalar_values() {
                        let (lo, hi) = smart_default_range(vals, self.scalar_style.colormap);
                        self.scalar_style.range_min = lo;
                        self.scalar_style.range_max = hi;
                        if self.scalar_style.domain == ScalarLocation::Node {
                            self.canvas.recolor_preview(&self.scalar_style);
                        }
                        self.canvas.reset_geom_upload_counter();
                        self.needs_render = true;
                    }
                }
                ShellAction::SymmetricRange => {
                    let (lo, hi) =
                        symmetric_range(self.scalar_style.range_min, self.scalar_style.range_max);
                    self.scalar_style.range_min = lo;
                    self.scalar_style.range_max = hi;
                    if self.scalar_style.domain == ScalarLocation::Node {
                        self.canvas.recolor_preview(&self.scalar_style);
                    }
                    self.canvas.reset_geom_upload_counter();
                    self.needs_render = true;
                }
                ShellAction::ZoomInEdges => {
                    let target = Camera2D {
                        center_x: self.camera.center_x,
                        center_y: self.camera.center_y,
                        pixels_per_meter: (self.camera.pixels_per_meter * 4.0)
                            .clamp(Camera2D::MIN_PPM, Camera2D::MAX_PPM),
                    };
                    self.animate_to(target, 200);
                }
                ShellAction::ForceEdgesToggle => {
                    self.force_edges = !self.force_edges;
                    self.needs_render = true;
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
                    self.canvas.set_dark_theme(dark);
                    self.needs_render = true;
                    self.toasts
                        .push(LogLevel::Info, "Layout reset to defaults.", None);
                }
                ShellAction::CycleTheme => {
                    self.layout.theme_mode = self.layout.theme_mode.cycle();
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
                ShellAction::ToggleHelp => self.show_help = !self.show_help,
                ShellAction::TogglePerfHud => self.show_perf_hud = !self.show_perf_hud,
                ShellAction::DismissToast(id) => self.toasts.dismiss(id),
                ShellAction::ToastViewLog => {
                    self.layout.show_log = true;
                    self.layout_dirty = true;
                }
                ShellAction::CopyText(text, label) => {
                    ctx.copy_text(text);
                    self.toasts.push(LogLevel::Info, label, None);
                }
                ShellAction::ClearLog => self.log.clear(),
                ShellAction::OpenLogPath => {
                    let p = logging::log_dir().join("d3dview.log").display().to_string();
                    ctx.copy_text(p.clone());
                    self.toasts
                        .push(LogLevel::Info, format!("Log path copied: {p}"), None);
                }
                ShellAction::CloseErrorDialog => self.error_dialog = None,
                ShellAction::RequestRedraw => {
                    self.layout_dirty = true;
                    self.needs_render = true;
                }
            }
        }
    }

    fn handle_canvas_input(
        &mut self,
        ctx: &egui::Context,
        canvas_rect: egui::Rect,
        resp: &egui::Response,
        ppp: f32,
        palette: Palette,
    ) {
        let Some(mesh) = self.canvas.mesh() else {
            return;
        };
        let is_geo = mesh.is_geographic;
        let vw = (canvas_rect.width() * ppp).max(1.0) as f64;
        let vh = (canvas_rect.height() * ppp).max(1.0) as f64;
        self.last_canvas_px = (vw, vh);

        if let Some(pos) = resp.hover_pos() {
            let local = [
                (pos.x - canvas_rect.left()) * ppp,
                (pos.y - canvas_rect.top()) * ppp,
            ];
            let world = self
                .camera
                .screen_to_world([local[0] as f64, local[1] as f64], vw, vh);
            if is_geo {
                let ll = inverse_web_mercator(world[0], world[1]);
                self.cursor_text = match self.layout.secondary_crs {
                    SecondaryCrsReadout::AutoUtm => format!(
                        "{:.4}°E, {:.4}°N · {}",
                        ll[0],
                        ll[1],
                        dynamic_utm_label(ll[0], ll[1])
                    ),
                    SecondaryCrsReadout::Off => format!("{:.4}°E, {:.4}°N", ll[0], ll[1]),
                };
            } else {
                self.cursor_text = format!("{:.1} m, {:.1} m", world[0], world[1]);
            }
        }

        let shift = ctx.input(|i| i.modifiers.shift);
        let box_active = self.zoom_box_mode || shift;

        if box_active && resp.drag_started_by(egui::PointerButton::Primary) {
            self.zoom_box_start = resp.interact_pointer_pos();
            self.cam_anim = None;
        }
        if let Some(start) = self.zoom_box_start {
            if let Some(cur) = ctx.input(|i| i.pointer.interact_pos()) {
                let r = egui::Rect::from_two_pos(start, cur);
                ctx.layer_painter(egui::LayerId::new(
                    egui::Order::Foreground,
                    egui::Id::unique("zoom_box"),
                ))
                .rect_stroke(
                    r,
                    2.0,
                    egui::Stroke::new(1.5, palette.accent_primary),
                    egui::StrokeKind::Inside,
                );
                if resp.drag_stopped() && r.width() > 6.0 && r.height() > 6.0 {
                    let p0 = [
                        ((r.left() - canvas_rect.left()) * ppp) as f64,
                        ((r.top() - canvas_rect.top()) * ppp) as f64,
                    ];
                    let p1 = [
                        ((r.right() - canvas_rect.left()) * ppp) as f64,
                        ((r.bottom() - canvas_rect.top()) * ppp) as f64,
                    ];
                    let w0 = self.camera.screen_to_world(p0, vw, vh);
                    let w1 = self.camera.screen_to_world(p1, vw, vh);
                    let box_b = TileAabb {
                        min_x: w0[0].min(w1[0]),
                        max_x: w0[0].max(w1[0]),
                        min_y: w0[1].min(w1[1]),
                        max_y: w0[1].max(w1[1]),
                    };
                    self.push_history(self.camera);
                    let target = Camera2D::fit_bounds(box_b, vw, vh, 0.0);
                    self.animate_to(target, 200);
                    self.zoom_box_start = None;
                    self.zoom_box_mode = false;
                }
            }
            if resp.drag_stopped() {
                self.zoom_box_start = None;
            }
        } else if resp.dragged_by(egui::PointerButton::Primary)
            || resp.dragged_by(egui::PointerButton::Middle)
        {
            let d = resp.drag_delta();
            if d.x != 0.0 || d.y != 0.0 {
                self.cam_anim = None;
                self.camera
                    .pan_by_pixels([(d.x * ppp) as f64, (d.y * ppp) as f64]);
                self.needs_render = true;
            }
        }

        if resp.hovered() {
            let (scroll, pinch) = ctx.input(|i| (i.smooth_scroll_delta, i.zoom_delta()));
            if let Some(pos) = resp.hover_pos() {
                let cursor = [
                    ((pos.x - canvas_rect.left()) * ppp) as f64,
                    ((pos.y - canvas_rect.top()) * ppp) as f64,
                ];
                if (pinch - 1.0).abs() > 1e-4 {
                    self.cam_anim = None;
                    self.camera = self.camera.zoomed_at_cursor(cursor, vw, vh, pinch as f64);
                    self.needs_render = true;
                } else if scroll.y.abs() > 0.01 {
                    let factor = (scroll.y as f64 * 0.0025).exp();
                    let base = self
                        .cam_anim
                        .as_ref()
                        .map(|a| a.target())
                        .unwrap_or(self.camera);
                    let target = base.zoomed_at_cursor(cursor, vw, vh, factor);
                    self.animate_to(target, 140);
                }
            }
        }
    }
}

impl eframe::App for D3dApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let frame_start = Instant::now();
        if let Some(prev) = self.last_frame_start {
            let dt_ms = frame_start.duration_since(prev).as_secs_f64() * 1000.0;
            if self.needs_render || self.cam_anim.is_some() {
                self.rolling_frame_ms = if self.rolling_frame_ms <= 0.0 {
                    dt_ms
                } else {
                    self.rolling_frame_ms * 0.85 + dt_ms * 0.15
                };
                self.quality_gov.record_frame_ms(dt_ms, self.layout.quality);
            }
        }
        self.last_frame_start = Some(frame_start);

        let ctx = ui.ctx().clone();
        let ppp = ctx.pixels_per_point();

        self.poll_loader(&ctx);

        let (up, more_uploads) = self.canvas.pump_uploads(Duration::from_millis(3));
        if up > 0 {
            self.needs_render = true;
        }
        if more_uploads {
            ctx.request_repaint();
        }

        if let Some(anim) = &self.cam_anim {
            let (cam, done) = anim.sample();
            self.camera = cam;
            self.needs_render = true;
            if done {
                self.cam_anim = None;
            } else {
                ctx.request_repaint();
            }
        }

        let want_dark = self.layout.theme_mode.resolve_dark(ctx.system_theme());
        if want_dark != self.applied_dark {
            self.applied_dark = want_dark;
            apply_theme(&ctx, Palette::for_dark(want_dark), self.layout.ui_scale);
            self.canvas.set_dark_theme(want_dark);
            self.needs_render = true;
        }
        let palette = Palette::for_dark(self.applied_dark);

        let (dropped, drag_hovering) =
            ctx.input(|i| (i.raw.dropped_files.clone(), !i.raw.hovered_files.is_empty()));
        for f in dropped {
            self.start_load(f.path().to_path_buf());
        }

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
            if i.modifiers.alt && i.key_pressed(egui::Key::ArrowLeft) {
                actions.push(ShellAction::HistoryBack);
            }
            if i.modifiers.alt && i.key_pressed(egui::Key::ArrowRight) {
                actions.push(ShellAction::HistoryForward);
            }
            if i.key_pressed(egui::Key::Escape) {
                if self.error_dialog.is_some() {
                    actions.push(ShellAction::CloseErrorDialog);
                } else if self.show_help {
                    actions.push(ShellAction::ToggleHelp);
                } else if self.zoom_box_mode {
                    actions.push(ShellAction::ZoomBoxToggle);
                } else if self.active_load.is_some() {
                    actions.push(ShellAction::CancelLoad);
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

        let quality = self.quality_gov.decide(self.layout.quality);
        let canvas_only = self.saved_panels.is_some();
        let before_sizes = (
            self.layout.left_width,
            self.layout.right_width,
            self.layout.log_height,
        );
        let gpu_mb = self
            .canvas
            .mesh()
            .map(|m| m.gpu_bytes as f64 / (1024.0 * 1024.0))
            .unwrap_or(0.0);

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
                show_right_panel(
                    ui,
                    palette,
                    &mut self.layout,
                    &self.report,
                    InspectorState {
                        has_mesh: self.canvas.mesh().is_some(),
                        has_z: self.node_z_f32.is_some(),
                        choice: self.scalar_choice,
                        style: &mut self.scalar_style,
                        draw_edges: &mut self.draw_edges,
                        force_edges: &mut self.force_edges,
                    },
                    &mut actions,
                );
            }
            let loading = self
                .active_load
                .as_ref()
                .map(|l| (l.stage.as_str(), l.fraction));
            show_status_bar(
                ui,
                palette,
                &self.layout,
                StatusInfo {
                    report: &self.report,
                    ppp,
                    open_count: self.open_files.len(),
                    cursor_text: &self.cursor_text,
                    crs_label: &self.loaded_crs_label,
                    loading,
                    stepped_down: quality.stepped_down,
                    gpu_mb,
                },
                &mut actions,
            );
            show_time_bar_slot(ui, palette, false);
            if self.layout.show_log {
                show_log_panel(ui, palette, &mut self.layout, &mut self.log, &mut actions);
            }
        }

        if (self.layout.left_width - before_sizes.0).abs() > 0.5
            || (self.layout.right_width - before_sizes.1).abs() > 0.5
            || (self.layout.log_height - before_sizes.2).abs() > 0.5
        {
            self.layout_dirty = true;
        }

        let mut canvas_rect = egui::Rect::NOTHING;
        let use_msaa4 = quality.sample_count == 4;
        let mut canvas_resp: Option<egui::Response> = None;
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE.fill(palette.bg_canvas))
            .show(ui, |ui| {
                let avail = ui.available_size();
                canvas_rect = ui.max_rect();
                let w = ((avail.x * ppp).round() as u32).max(1);
                let h = ((avail.y * ppp).round() as u32).max(1);
                self.last_canvas_px = (w as f64, h as f64);
                if self.canvas.ensure_target(w, h, use_msaa4) {
                    self.needs_render = true;
                }
                if self.bench_frames.is_some() && !self.bench_done {
                    self.needs_render = true;
                }
                let img = ui.add(
                    egui::Image::new(egui::load::SizedTexture::new(self.canvas.texture_id, avail))
                        .fit_to_exact_size(avail)
                        .sense(egui::Sense::click_and_drag()),
                );
                canvas_resp = Some(img);
            });

        if let Some(resp) = &canvas_resp {
            self.handle_canvas_input(&ctx, canvas_rect, resp, ppp, palette);
        }

        if self.needs_render {
            let overlays = OverlayConfig {
                colorbar: self.layout.show_colorbar
                    && self.canvas.mesh().is_some()
                    && self.scalar_style.active,
                scale_bar: self.layout.show_scale_bar && self.canvas.mesh().is_some(),
                graticule: self.layout.show_graticule && self.canvas.mesh().is_some(),
                title: None,
                timestamp: None,
                nan_swatch: self.scalar_style.show_nan_swatch,
            };
            let draw_opts = LayerDrawOptions {
                draw_fill: self.scalar_choice != ScalarChoice::EdgeLength,
                draw_edges: self.draw_edges || self.scalar_choice == ScalarChoice::EdgeLength,
                force_edges: self.force_edges,
                use_preview: self.scalar_choice == ScalarChoice::NodeZ
                    || self.scalar_choice == ScalarChoice::Flat,
                scalar: self.scalar_style.clone(),
                ..Default::default()
            };
            self.canvas.render_frame(
                palette,
                &self.camera,
                &draw_opts,
                quality,
                &overlays,
                &self.report,
            );
            self.needs_render = false;
        }

        // Edge-scalar zoom-hint pill (when an explicit edge scalar layer is LOD-hidden).
        if self.scalar_choice == ScalarChoice::EdgeLength
            && self.canvas.last_stats.edges_lod_hidden
            && !self.force_edges
        {
            egui::Area::new(egui::Id::unique("edge_lod_hint"))
                .fixed_pos(egui::pos2(canvas_rect.center().x, canvas_rect.top() + 26.0))
                .pivot(egui::Align2::CENTER_CENTER)
                .show(&ctx, |ui| {
                    egui::Frame::NONE
                        .fill(palette.bg_elevated.linear_multiply(0.95))
                        .stroke(egui::Stroke::new(1.0, palette.accent_primary))
                        .corner_radius(egui::CornerRadius::same(16))
                        .inner_margin(egui::Margin::symmetric(12, 5))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.label(
                                    egui::RichText::new("Edges hidden at this zoom")
                                        .size(12.0)
                                        .color(palette.text_primary),
                                );
                                if ui.small_button("Zoom in").clicked() {
                                    actions.push(ShellAction::ZoomInEdges);
                                }
                                if ui.small_button("Show anyway").clicked() {
                                    actions.push(ShellAction::ForceEdgesToggle);
                                }
                            });
                        });
                });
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
            let fps = if self.rolling_frame_ms > 0.0 {
                1000.0 / self.rolling_frame_ms
            } else {
                0.0
            };
            show_perf_hud(
                &ctx,
                palette,
                panels::PerfHudInfo {
                    report: &self.report,
                    quality: self.layout.quality,
                    stepped_down: quality.stepped_down,
                    fps,
                    frame_ms: self.rolling_frame_ms,
                    stats: self.canvas.last_stats,
                    offscreen_renders: self.canvas.offscreen_renders,
                    target_resizes: self.canvas.target_resizes,
                    target_size: (t.width, t.height),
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

        // Optional bench / idle smoke drivers.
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
                    "bench: frames={} avg_frame_ms={:.2} p50={:.2} p95={:.2} fps={:.1} offscreen_renders={} target_resizes={} style_updates={}",
                    t.len(),
                    avg,
                    p50,
                    p95,
                    if avg > 0.0 { 1000.0 / avg } else { 0.0 },
                    self.canvas.offscreen_renders,
                    self.canvas.target_resizes,
                    self.canvas.style_updates()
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
