//! `D3dApp` — complete Phase 1 GIS workspace (`task114` M4a + `task119` M4b):
//! multi-file layers, shared GPU resources with LRU cache, Variables browser, Inspector,
//! Statistics panel, `RG32Uint` GPU picking + hover tooltip + selection outline, metadata-only
//! undo/redo, `.d3dv.json` open/save (shared with `d3d-cli`), `Locate…` missing sources,
//! `Ctrl+Shift+S` screenshot PNG, clickable colorbar min/max, dynamic UTM, idle = 0 GPU frames.

use std::collections::VecDeque;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

use d3d_core::geo::{ScalarLocation, web_mercator_xy};
use d3d_core::pli::read_pli;
use d3d_core::query::MeshQueryIndex;
use d3d_core::stats::{MeshStats, compute_mesh_stats};
use d3d_core::ugrid::{inspect_dataset, read_ugrid};
use d3d_core::{
    CancelToken, Crs, DatasetInfo, LayerKind, OverlayConfig, Quality, ReadOptions, logging,
};
use d3d_render::{
    AdapterReport, Camera2D, CameraAnimator, Colormap, DEFAULT_TARGET_FACES, LayerDrawOptions,
    MeshCpuTiles, QualityGovernor, ScalarStyle, TileAabb, build_tiles, dynamic_utm_label,
    inverse_web_mercator, smart_default_range, symmetric_range,
};
use eframe::egui;

use crate::canvas::{CanvasHost, ResolvedDraw};
use crate::layout::{
    LoadOutcome, SecondaryCrsReadout, UiLayoutState, default_layout_path, load_layout, save_layout,
};
use crate::panels::{
    self, ShellAction, StatusInfo, show_error_dialog, show_left_panel, show_log_panel,
    show_perf_hud, show_right_panel, show_shortcut_sheet, show_status_bar, show_time_bar_slot,
    show_toasts, show_toolbar,
};
use crate::theme::{Palette, apply_theme, install_fonts};
use crate::ui_state::{AppLog, ErrorDialog, LogLevel, SavedPanels, ToastAction, ToastQueue};
use crate::workspace_mgr::{
    SourceData, SourceEntry, WorkspaceState, canonical_key, check_crs_compatible,
    resolve_source_path,
};

#[allow(clippy::large_enum_variant)]
enum LoadEvent {
    Progress {
        stage: String,
        fraction: f32,
    },
    MeshDone {
        key: String,
        path: PathBuf,
        mesh: Box<d3d_core::Mesh>,
        info: Box<Option<DatasetInfo>>,
        node_z_f32: Option<Vec<f32>>,
        cpu: Box<MeshCpuTiles>,
        query: Arc<MeshQueryIndex>,
        elapsed_ms: f64,
        add_default_layer: bool,
    },
    Failed {
        path: PathBuf,
        error: String,
    },
}

enum StatsEvent {
    Done { key: String, stats: Box<MeshStats> },
}

struct ActiveLoad {
    rx: Receiver<LoadEvent>,
    cancel: CancelToken,
    stage: String,
    fraction: f32,
}

struct VisiblePickLayers {
    gpu: Vec<(u32, String)>,
    names: Vec<(u32, String, String)>,
}

#[derive(Debug, Clone)]
struct HoverPick {
    cursor_screen: egui::Pos2,
    since: Instant,
    text: String,
}

#[derive(Debug, Clone)]
struct SelectedFace {
    #[allow(dead_code)]
    source_key: String,
    #[allow(dead_code)]
    face_id: u32,
    world_poly: Vec<[f64; 2]>,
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
    ws: WorkspaceState,
    force_edges: bool,
    quality_gov: QualityGovernor,
    last_frame_start: Option<Instant>,
    rolling_frame_ms: f64,
    show_help: bool,
    show_perf_hud: bool,
    colorbar_edit_open: bool,
    saved_panels: Option<SavedPanels>,
    canvas_only_chip_until: Option<Instant>,
    load_queue: VecDeque<(PathBuf, bool)>,
    active_load: Option<ActiveLoad>,
    stats_rx: Option<Receiver<StatsEvent>>,
    stats_in_flight: Option<String>,
    last_hover_px: Option<(u32, u32)>,
    hover_moved_at: Option<Instant>,
    hover_screen_pos: egui::Pos2,
    hover_pick_token: u64,
    hover_submitted_token: Option<u64>,
    hover_viewport: (u32, u32),
    hover_layers_snap: Vec<(u32, String, String)>,
    hover_pick: Option<HoverPick>,
    selected_face: Option<SelectedFace>,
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
        cli_files: Vec<PathBuf>,
        cli_quality: Option<Quality>,
    ) -> Result<Self, Box<dyn std::error::Error + Send + Sync>> {
        install_fonts(&cc.egui_ctx);

        let layout_path = default_layout_path();
        let (mut layout, outcome) = load_layout(&layout_path);
        if let Some(q) = cli_quality {
            layout.quality = q;
        }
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
            ws: WorkspaceState::default(),
            force_edges: false,
            quality_gov: QualityGovernor::default(),
            last_frame_start: None,
            rolling_frame_ms: 0.0,
            show_help: false,
            show_perf_hud: false,
            colorbar_edit_open: false,
            saved_panels: None,
            canvas_only_chip_until: None,
            load_queue: VecDeque::new(),
            active_load: None,
            stats_rx: None,
            stats_in_flight: None,
            last_hover_px: None,
            hover_moved_at: None,
            hover_screen_pos: egui::Pos2::ZERO,
            hover_pick_token: 0,
            hover_submitted_token: None,
            hover_viewport: (1, 1),
            hover_layers_snap: Vec::new(),
            hover_pick: None,
            selected_face: None,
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

        for p in cli_files {
            app.enqueue_path(p);
        }

        Ok(app)
    }

    fn enqueue_path(&mut self, path: PathBuf) {
        let lower = path.display().to_string().to_ascii_lowercase();
        if lower.ends_with(".d3dv.json") {
            self.load_workspace_file(&path);
            return;
        }
        if lower.ends_with(".pli") {
            self.load_pli_file(&path, true);
            return;
        }
        if lower.ends_with(".nc") {
            let key = canonical_key(&path);
            if self.ws.sources.contains_key(&key) {
                // Re-opening activates existing source instead of duplicating GPU resources.
                if let Some(lid) = self
                    .ws
                    .workspace
                    .layers
                    .iter()
                    .find(|l| l.source == key)
                    .map(|l| l.id.clone())
                {
                    self.ws.active_layer_id = Some(lid);
                }
                self.toasts
                    .push(LogLevel::Info, "File already open — activated.", None);
                return;
            }
            self.load_queue.push_back((path, true));
            return;
        }
        self.show_error(
            "Unsupported file format",
            &path.display().to_string(),
            "Unsupported extension. Phase 1 supports FM UGRID *_net.nc (netCDF3/4), .pli, and .d3dv.json workspaces.",
        );
    }

    fn pump_load_queue(&mut self) {
        if self.active_load.is_some() {
            return;
        }
        let Some((path, add_default_layer)) = self.load_queue.pop_front() else {
            return;
        };
        let key = canonical_key(&path);
        let cancel = CancelToken::new();
        let (tx, rx) = mpsc::channel();
        let tx_prog = tx.clone();
        let cancel_bg = cancel.clone();
        let path_bg = path.clone();
        self.log
            .push(LogLevel::Info, format!("Loading {}", path.display()));
        std::thread::spawn(move || {
            let t0 = Instant::now();
            let info = inspect_dataset(&path_bg).ok();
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
                    let node_z_f32 = mesh
                        .node_z
                        .as_ref()
                        .map(|z| z.iter().map(|&v| v as f32).collect::<Vec<f32>>());
                    let cpu = build_tiles(&mesh, DEFAULT_TARGET_FACES);
                    let query = Arc::new(MeshQueryIndex::build(&mesh));
                    let elapsed_ms = t0.elapsed().as_secs_f64() * 1000.0;
                    let _ = tx.send(LoadEvent::MeshDone {
                        key,
                        path: path_bg,
                        mesh: Box::new(mesh),
                        info: Box::new(info),
                        node_z_f32,
                        cpu: Box::new(cpu),
                        query,
                        elapsed_ms,
                        add_default_layer,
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

    fn load_pli_file(&mut self, path: &Path, add_layer: bool) {
        let key = canonical_key(path);
        if self.ws.sources.contains_key(&key) {
            if add_layer
                && let Some(lid) = self
                    .ws
                    .workspace
                    .layers
                    .iter()
                    .find(|l| l.source == key)
                    .map(|l| l.id.clone())
            {
                self.ws.active_layer_id = Some(lid);
            }
            return;
        }
        let t0 = Instant::now();
        match read_pli(path) {
            Ok(pli) => {
                let is_geo = self
                    .ws
                    .workspace_crs
                    .as_ref()
                    .is_none_or(|c| c.is_geographic());
                let pts: usize = pli.polylines.iter().map(|b| b.points.len()).sum();
                let blocks = pli.polylines.len();
                self.canvas.insert_polyline(key.clone(), &pli, is_geo);
                let name = path
                    .file_name()
                    .map(|s| s.to_string_lossy().to_string())
                    .unwrap_or_else(|| key.clone());
                self.ws.sources.insert(
                    key.clone(),
                    SourceEntry {
                        canonical_key: key.clone(),
                        path: path.to_path_buf(),
                        display_name: name.clone(),
                        crs: self.ws.workspace_crs.clone().unwrap_or(Crs::Unknown),
                        load_ms: t0.elapsed().as_secs_f64() * 1000.0,
                        data: SourceData::Polyline {
                            pli,
                            is_geographic: is_geo,
                        },
                    },
                );
                if add_layer {
                    self.ws.add_polyline_layer(&key);
                }
                self.layout.push_recent(path.display().to_string());
                self.layout_dirty = true;
                self.needs_render = true;
                let msg = format!("Loaded {name}: {blocks} block(s), {pts} points");
                self.log.push(LogLevel::Info, msg.clone());
                self.toasts.push(LogLevel::Info, msg, None);
            }
            Err(e) => self.show_error(
                "Cannot open .pli",
                &path.display().to_string(),
                &e.to_string(),
            ),
        }
    }

    fn load_workspace_file(&mut self, path: &Path) {
        match WorkspaceState::read_workspace_file(path) {
            Ok((ws, missing)) => {
                self.ws.workspace = ws.clone();
                self.ws.workspace_path = Some(path.to_path_buf());
                self.ws.missing_sources = missing.clone();
                self.ws.active_layer_id = ws.layers.last().map(|l| l.id.clone());
                self.camera = Camera2D::from(ws.view);
                self.layout.show_colorbar = ws.overlays.colorbar;
                self.layout.show_scale_bar = ws.overlays.scale_bar;
                self.layout.show_graticule = ws.overlays.graticule;
                self.layout.push_recent(path.display().to_string());
                self.layout_dirty = true;
                // Queue unique existing sources without adding duplicate default layers.
                let mut seen = std::collections::HashSet::new();
                for l in &ws.layers {
                    if !seen.insert(l.source.clone()) {
                        continue;
                    }
                    let resolved = resolve_source_path(path, &l.source);
                    if !resolved.exists() {
                        continue;
                    }
                    let lower = resolved.display().to_string().to_ascii_lowercase();
                    if lower.ends_with(".pli") {
                        self.load_pli_file(&resolved, false);
                    } else if lower.ends_with(".nc") {
                        self.load_queue.push_back((resolved, false));
                    }
                }
                self.needs_render = true;
                let msg = if missing.is_empty() {
                    format!("Opened workspace {}", path.display())
                } else {
                    format!(
                        "Opened workspace ({} missing source(s) — use Locate…)",
                        missing.len()
                    )
                };
                self.log.push(LogLevel::Info, msg.clone());
                self.toasts.push(
                    if missing.is_empty() {
                        LogLevel::Info
                    } else {
                        LogLevel::Warn
                    },
                    msg,
                    None,
                );
            }
            Err(e) => self.show_error("Invalid workspace", &path.display().to_string(), &e),
        }
    }

    fn save_workspace_dialog(&mut self) {
        self.ws.workspace.view = self.camera.into();
        self.ws.workspace.overlays.colorbar = self.layout.show_colorbar;
        self.ws.workspace.overlays.scale_bar = self.layout.show_scale_bar;
        self.ws.workspace.overlays.graticule = self.layout.show_graticule;
        let path = self.ws.workspace_path.clone().or_else(|| {
            rfd::FileDialog::new()
                .add_filter("d3dview workspace", &["d3dv.json", "json"])
                .set_file_name("model.d3dv.json")
                .save_file()
        });
        let Some(path) = path else {
            return;
        };
        match self.ws.save_workspace(&path) {
            Ok(()) => {
                self.ws.workspace_path = Some(path.clone());
                self.layout.push_recent(path.display().to_string());
                self.layout_dirty = true;
                let msg = format!("Saved workspace {}", path.display());
                self.log.push(LogLevel::Info, msg.clone());
                self.toasts.push(LogLevel::Info, msg, None);
            }
            Err(e) => self.show_error("Failed to save workspace", &path.display().to_string(), &e),
        }
    }

    fn export_screenshot_dialog(&mut self, palette: Palette, quality: d3d_render::QualityDecision) {
        let Some(path) = rfd::FileDialog::new()
            .add_filter("PNG image", &["png"])
            .set_file_name("d3dview.png")
            .save_file()
        else {
            return;
        };
        let (draw_list, active_style) = self.build_draw_list();
        let overlays = OverlayConfig {
            colorbar: self.layout.show_colorbar && active_style.is_some(),
            scale_bar: self.layout.show_scale_bar && !draw_list.is_empty(),
            graticule: self.layout.show_graticule && !draw_list.is_empty(),
            title: None,
            timestamp: None,
            nan_swatch: active_style.as_ref().is_some_and(|s| s.show_nan_swatch),
        };
        let size = (
            self.last_canvas_px.0.max(1.0) as u32,
            self.last_canvas_px.1.max(1.0) as u32,
        );
        match self.canvas.export_png(
            &path,
            palette,
            &self.camera,
            quality,
            &overlays,
            active_style.as_ref(),
            size,
            &draw_list,
        ) {
            Ok(()) => {
                let msg = format!("Exported screenshot {}", path.display());
                self.log.push(LogLevel::Info, msg.clone());
                self.toasts.push(LogLevel::Info, msg, None);
            }
            Err(e) => self.show_error("Screenshot export failed", &path.display().to_string(), &e),
        }
    }

    fn show_error(&mut self, title: &str, path: &str, msg: &str) {
        let diag = format!(
            "d3dview {}\nadapter: {} [{}]\nlog_dir: {}\nfile: {path}\nerror: {msg}",
            env!("CARGO_PKG_VERSION"),
            self.report.name,
            self.report.backend,
            logging::log_dir().display()
        );
        self.log
            .push(LogLevel::Error, format!("{title} `{path}`: {msg}"));
        self.error_dialog = Some(ErrorDialog {
            title: title.into(),
            message: format!("{msg}\n\nFile: {path}"),
            hint: "Phase 1 supports FM UGRID *_net.nc (netCDF3/4), .pli overlays, and .d3dv.json workspaces.".into(),
            diagnostics: diag,
        });
    }

    fn poll_loader(&mut self, ctx: &egui::Context) {
        let mut finished = false;
        let mut mesh_done = None;
        let mut failed = None;
        if let Some(load) = &mut self.active_load {
            while let Ok(ev) = load.rx.try_recv() {
                match ev {
                    LoadEvent::Progress { stage, fraction } => {
                        load.stage = stage;
                        load.fraction = fraction;
                    }
                    LoadEvent::MeshDone {
                        key,
                        path,
                        mesh,
                        info,
                        node_z_f32,
                        cpu,
                        query,
                        elapsed_ms,
                        add_default_layer,
                    } => {
                        mesh_done = Some((
                            key,
                            path,
                            mesh,
                            info,
                            node_z_f32,
                            cpu,
                            query,
                            elapsed_ms,
                            add_default_layer,
                        ));
                        finished = true;
                        break;
                    }
                    LoadEvent::Failed { path, error } => {
                        failed = Some((path, error));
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

        if let Some((key, path, mesh, info, node_z_f32, cpu, query, elapsed_ms, add_default)) =
            mesh_done
        {
            if let Err(msg) = check_crs_compatible(self.ws.workspace_crs.as_ref(), &mesh.crs) {
                self.show_error("CRS mismatch", &path.display().to_string(), &msg);
                return;
            }
            if self.ws.workspace_crs.is_none() && !matches!(mesh.crs, Crs::Unknown) {
                self.ws.workspace_crs = Some(mesh.crs.clone());
            }
            let faces = cpu.face_count;
            let nodes = cpu.node_count;
            let tiles = cpu.tiles.len();
            let bounds = cpu.bounds;
            let crs = mesh.crs.clone();
            let short = path
                .file_name()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_else(|| key.clone());
            self.canvas.insert_mesh(key.clone(), *cpu);
            if let Some(vals) = &node_z_f32 {
                self.canvas
                    .write_scalar_slice(&key, ScalarLocation::Node, vals);
            }
            self.ws.sources.insert(
                key.clone(),
                SourceEntry {
                    canonical_key: key.clone(),
                    path: path.clone(),
                    display_name: short.clone(),
                    crs,
                    load_ms: elapsed_ms,
                    data: SourceData::Mesh {
                        mesh,
                        info,
                        node_z_f32,
                        face_area_f32: None,
                        edge_len_f32: None,
                        stats: Box::new(None),
                        query: Some(query),
                    },
                },
            );
            if add_default {
                self.ws.add_default_mesh_layer(&key);
            }
            self.sync_layer_scalars(&key);
            self.layout.push_recent(path.display().to_string());
            self.layout_dirty = true;
            if self.ws.sources.len() == 1 && add_default {
                let fit = Camera2D::fit_bounds(
                    bounds,
                    self.last_canvas_px.0,
                    self.last_canvas_px.1,
                    0.05,
                );
                self.camera = fit;
                self.cam_anim = None;
                self.view_history.clear();
                self.view_history.push(fit);
                self.view_hist_idx = 0;
            }
            self.needs_render = true;
            let msg = format!(
                "Loaded {short}: {faces} faces, {nodes} nodes, {tiles} tiles ({elapsed_ms:.0} ms)"
            );
            self.log.push(LogLevel::Info, msg.clone());
            self.toasts.push(LogLevel::Info, msg, None);
        }

        if let Some((path, error)) = failed {
            if error.to_ascii_lowercase().contains("cancelled") {
                self.log
                    .push(LogLevel::Info, format!("Cancelled {}", path.display()));
                self.toasts.push(LogLevel::Info, "Load cancelled.", None);
            } else {
                self.show_error("Cannot open file", &path.display().to_string(), &error);
            }
        }
    }

    fn sync_layer_scalars(&mut self, source_key: &str) {
        let mut needed: Vec<String> = Vec::new();
        for l in &self.ws.workspace.layers {
            if l.source == source_key
                && let Some(s) = &l.scalar
            {
                needed.push(s.clone());
            }
        }
        for sname in needed {
            let fetched = self
                .ws
                .sources
                .get_mut(source_key)
                .and_then(|s| s.scalar_f32(&sname));
            if let Some((dom, vals, _)) = fetched {
                self.canvas.write_scalar_slice(source_key, dom, &vals);
                if dom == ScalarLocation::Node {
                    let style = self.scalar_style_for_name(&vals, &sname);
                    self.canvas.recolor_preview(source_key, &style);
                }
            }
        }
        self.canvas.reset_geom_upload_counters();
    }

    fn scalar_style_for_name(&self, vals: &[f32], sname: &str) -> ScalarStyle {
        let cm = match sname {
            "area" => Colormap::Viridis,
            "edge_length" => Colormap::Turbo,
            _ => Colormap::Bathymetry,
        };
        let (lo, hi) = smart_default_range(vals, cm);
        ScalarStyle {
            active: true,
            domain: match sname {
                "area" => ScalarLocation::Face,
                "edge_length" => ScalarLocation::Edge,
                _ => ScalarLocation::Node,
            },
            name: sname.to_string(),
            units: if sname == "area" { "m2" } else { "m" }.to_string(),
            colormap: cm,
            range_min: lo,
            range_max: hi,
            ..Default::default()
        }
    }

    fn ensure_stats_for_active(&mut self, ctx: &egui::Context) {
        if let Some(rx) = &self.stats_rx {
            if let Ok(StatsEvent::Done { key, stats }) = rx.try_recv() {
                if let Some(src) = self.ws.sources.get_mut(&key)
                    && let SourceData::Mesh { stats: dst, .. } = &mut src.data
                {
                    **dst = Some(*stats);
                }
                self.stats_rx = None;
                self.stats_in_flight = None;
                ctx.request_repaint();
            } else {
                ctx.request_repaint_after(Duration::from_millis(60));
            }
            return;
        }
        if self.layout.right_tab != crate::layout::RightTab::Statistics {
            return;
        }
        let Some(key) = self.ws.active_layer().map(|l| l.source.clone()) else {
            return;
        };
        let Some(src) = self.ws.sources.get(&key) else {
            return;
        };
        let SourceData::Mesh { mesh, stats, .. } = &src.data else {
            return;
        };
        if stats.is_some() || self.stats_in_flight.as_deref() == Some(key.as_str()) {
            return;
        }
        let mesh_bg = mesh.clone();
        let key_bg = key.clone();
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            if let Ok(st) = compute_mesh_stats(&mesh_bg, None) {
                let _ = tx.send(StatsEvent::Done {
                    key: key_bg,
                    stats: Box::new(st),
                });
            }
        });
        self.stats_rx = Some(rx);
        self.stats_in_flight = Some(key);
    }

    fn build_draw_list(&mut self) -> (Vec<ResolvedDraw>, Option<ScalarStyle>) {
        let mut draws = Vec::new();
        let mut active_style = None;
        let active_id = self.ws.active_layer_id.clone();
        let layers = self.ws.workspace.layers.clone();
        for l in layers {
            if !l.visible {
                continue;
            }
            self.canvas.ensure_layer_uniforms(&l.id);
            match l.kind {
                LayerKind::Polyline => {
                    draws.push(ResolvedDraw::Polyline {
                        source_key: l.source.clone(),
                        layer_id: l.id.clone(),
                        color: [0.98, 0.72, 0.25, l.style.opacity.clamp(0.05, 1.0)],
                    });
                }
                LayerKind::MeshFill | LayerKind::MeshEdges | LayerKind::MeshNodes => {
                    self.canvas.touch_mesh(&l.source);
                    let domain = match l.scalar.as_deref() {
                        Some("area") => ScalarLocation::Face,
                        Some("edge_length") => ScalarLocation::Edge,
                        _ => ScalarLocation::Node,
                    };
                    let scalar_active = l.scalar.is_some();
                    let cm = Colormap::parse(&l.style.colormap).unwrap_or(match domain {
                        ScalarLocation::Face => Colormap::Viridis,
                        ScalarLocation::Edge => Colormap::Turbo,
                        ScalarLocation::Node => Colormap::Bathymetry,
                    });
                    let style = ScalarStyle {
                        active: scalar_active,
                        domain,
                        name: l.scalar.clone().unwrap_or_else(|| "mesh".into()),
                        units: if domain == ScalarLocation::Face {
                            "m2"
                        } else {
                            "m"
                        }
                        .into(),
                        colormap: cm,
                        reverse: l.style.reverse,
                        stretch: l.style.stretch,
                        range_min: l.style.range_min.unwrap_or(-10.0),
                        range_max: l.style.range_max.unwrap_or(2.0),
                        clip: true,
                        show_nan_swatch: true,
                        nan_color: [0.33, 0.37, 0.41],
                        opacity: l.style.opacity.clamp(0.05, 1.0),
                    };
                    if active_id.as_deref() == Some(l.id.as_str()) && scalar_active {
                        active_style = Some(style.clone());
                    }
                    let opts = LayerDrawOptions {
                        draw_fill: l.kind == LayerKind::MeshFill,
                        draw_edges: l.kind == LayerKind::MeshEdges
                            || (l.kind == LayerKind::MeshFill && l.scalar.is_none()),
                        draw_nodes: l.kind == LayerKind::MeshNodes,
                        force_edges: self.force_edges,
                        use_preview: l.kind == LayerKind::MeshFill
                            && domain == ScalarLocation::Node,
                        scalar: style,
                        ..Default::default()
                    };
                    draws.push(ResolvedDraw::Mesh {
                        source_key: l.source.clone(),
                        layer_id: l.id.clone(),
                        opts,
                    });
                }
            }
        }
        (draws, active_style)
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

    fn workspace_bounds(&self) -> Option<TileAabb> {
        let mut total = TileAabb::empty();
        for l in &self.ws.workspace.layers {
            if !l.visible {
                continue;
            }
            if let Some(m) = self.canvas.mesh_bounds(&l.source) {
                total = total.union(m);
            }
        }
        total.is_valid().then_some(total)
    }

    fn fit_workspace(&mut self) {
        if let Some(b) = self.workspace_bounds() {
            let target =
                Camera2D::fit_bounds(b, self.last_canvas_px.0, self.last_canvas_px.1, 0.05);
            self.push_history(self.camera);
            self.animate_to(target, 200);
        }
    }

    fn handle_actions(
        &mut self,
        ctx: &egui::Context,
        palette: Palette,
        quality: d3d_render::QualityDecision,
        actions: Vec<ShellAction>,
    ) {
        for action in actions {
            match action {
                ShellAction::OpenFiles => {
                    if let Some(paths) = rfd::FileDialog::new()
                        .add_filter("Delft3D UGRID / PLI / Workspace", &["nc", "pli", "json"])
                        .pick_files()
                    {
                        for p in paths {
                            self.enqueue_path(p);
                        }
                    }
                }
                ShellAction::OpenWorkspace => {
                    if let Some(p) = rfd::FileDialog::new()
                        .add_filter("d3dview workspace", &["json"])
                        .pick_file()
                    {
                        self.load_workspace_file(&p);
                    }
                }
                ShellAction::SaveWorkspace => self.save_workspace_dialog(),
                ShellAction::ExportScreenshot => self.export_screenshot_dialog(palette, quality),
                ShellAction::FitWorkspace => self.fit_workspace(),
                ShellAction::ZoomBoxToggle => {
                    self.zoom_box_mode = !self.zoom_box_mode;
                    self.zoom_box_start = None;
                }
                ShellAction::HistoryBack => {
                    if self.view_hist_idx > 0 {
                        self.view_hist_idx -= 1;
                        self.animate_to(self.view_history[self.view_hist_idx], 180);
                    }
                }
                ShellAction::HistoryForward => {
                    if self.view_hist_idx + 1 < self.view_history.len() {
                        self.view_hist_idx += 1;
                        self.animate_to(self.view_history[self.view_hist_idx], 180);
                    }
                }
                ShellAction::Undo => {
                    if self.ws.undo() {
                        self.needs_render = true;
                        self.toasts.push(LogLevel::Info, "Undone.", None);
                    }
                }
                ShellAction::Redo => {
                    if self.ws.redo() {
                        self.needs_render = true;
                        self.toasts.push(LogLevel::Info, "Redone.", None);
                    }
                }
                ShellAction::OpenRecent(p) => self.enqueue_path(PathBuf::from(p)),
                ShellAction::RemoveRecent(p) => {
                    self.layout.recent_files.retain(|x| x != &p);
                    self.layout_dirty = true;
                }
                ShellAction::CancelLoad => {
                    if let Some(load) = &self.active_load {
                        load.cancel.cancel();
                    }
                }
                ShellAction::SelectLayer(id) => {
                    self.ws.active_layer_id = Some(id);
                    self.needs_render = true;
                }
                ShellAction::ToggleLayerVisible { id, shift } => {
                    if shift
                        && let Some(active) = self.ws.active_layer_id.clone()
                        && let (Some(a), Some(b)) = (
                            self.ws.workspace.layers.iter().position(|l| l.id == active),
                            self.ws.workspace.layers.iter().position(|l| l.id == id),
                        )
                    {
                        let next = !self.ws.workspace.layers[b].visible;
                        let (lo, hi) = (a.min(b), a.max(b));
                        self.ws.snapshot();
                        for l in &mut self.ws.workspace.layers[lo..=hi] {
                            l.visible = next;
                        }
                        self.needs_render = true;
                    } else if let Some(l) = self.ws.workspace.layer(&id) {
                        let next = !l.visible;
                        self.ws.snapshot();
                        let _ = self.ws.workspace.set_visible(&id, next);
                        self.needs_render = true;
                    }
                }
                ShellAction::ToggleGroupVisible { source_key } => {
                    let any_vis = self
                        .ws
                        .workspace
                        .layers
                        .iter()
                        .any(|l| l.source == source_key && l.visible);
                    self.ws.snapshot();
                    for l in &mut self.ws.workspace.layers {
                        if l.source == source_key {
                            l.visible = !any_vis;
                        }
                    }
                    self.needs_render = true;
                }
                ShellAction::MoveLayer { id, delta } => {
                    if let Some(idx) = self.ws.workspace.layers.iter().position(|l| l.id == id) {
                        let next = (idx as isize + delta)
                            .clamp(0, self.ws.workspace.layers.len().saturating_sub(1) as isize)
                            as usize;
                        self.ws.snapshot();
                        let _ = self.ws.workspace.move_layer(&id, next);
                        self.needs_render = true;
                    }
                }
                ShellAction::ZoomToLayer(id) => {
                    if let Some(src) = self.ws.workspace.layer(&id).map(|l| l.source.clone())
                        && let Some(b) = self.canvas.mesh_bounds(&src)
                    {
                        let t = Camera2D::fit_bounds(
                            b,
                            self.last_canvas_px.0,
                            self.last_canvas_px.1,
                            0.05,
                        );
                        self.push_history(self.camera);
                        self.animate_to(t, 200);
                    }
                }
                ShellAction::DuplicateLayer(id) => {
                    self.ws.duplicate_layer(&id);
                    self.needs_render = true;
                }
                ShellAction::RemoveLayer(id) => {
                    self.ws.snapshot();
                    let _ = self.ws.workspace.remove_layer(&id);
                    if self.ws.active_layer_id.as_deref() == Some(id.as_str()) {
                        self.ws.active_layer_id =
                            self.ws.workspace.layers.last().map(|l| l.id.clone());
                    }
                    self.needs_render = true;
                }
                ShellAction::AddDerivedLayer { source_key, scalar } => {
                    if self.ws.add_derived_layer(&source_key, &scalar).is_some() {
                        self.sync_layer_scalars(&source_key);
                        self.needs_render = true;
                    }
                }
                ShellAction::LocateMissing(old) => {
                    if let Some(new_p) = rfd::FileDialog::new()
                        .add_filter("Delft3D", &["nc", "pli"])
                        .pick_file()
                    {
                        self.ws.relink_source(&old, &new_p);
                        self.enqueue_path(new_p);
                    }
                }
                ShellAction::DropMissing(old) => {
                    self.ws.snapshot();
                    self.ws.workspace.layers.retain(|l| l.source != old);
                    self.ws.missing_sources.retain(|s| s != &old);
                    self.needs_render = true;
                }
                ShellAction::InspectorSnapshot => self.ws.snapshot(),
                ShellAction::SetLayerScalar(s) => {
                    self.ws.snapshot();
                    let src_key = self.ws.active_layer().map(|l| l.source.clone());
                    if let Some(layer) = self.ws.active_layer_mut() {
                        layer.scalar = s.clone();
                        if s.as_deref() == Some("edge_length") {
                            layer.kind = LayerKind::MeshEdges;
                        } else if s.is_some() {
                            layer.kind = LayerKind::MeshFill;
                        }
                    }
                    if let (Some(sk), Some(sn)) = (src_key, s)
                        && let Some((_, vals, _)) = self
                            .ws
                            .sources
                            .get_mut(&sk)
                            .and_then(|src| src.scalar_f32(&sn))
                    {
                        let st = self.scalar_style_for_name(&vals, &sn);
                        if let Some(layer) = self.ws.active_layer_mut() {
                            layer.style.colormap = st.colormap.id().to_string();
                            layer.style.range_min = Some(st.range_min);
                            layer.style.range_max = Some(st.range_max);
                        }
                        self.canvas.write_scalar_slice(&sk, st.domain, &vals);
                        if st.domain == ScalarLocation::Node {
                            self.canvas.recolor_preview(&sk, &st);
                        }
                    }
                    self.canvas.reset_geom_upload_counters();
                    self.needs_render = true;
                }
                ShellAction::SetLayerColormap(cm) => {
                    self.ws.snapshot();
                    if let Some(l) = self.ws.active_layer_mut() {
                        l.style.colormap = cm;
                    }
                    self.refresh_active_preview();
                    self.needs_render = true;
                }
                ShellAction::SetLayerStretch(st) => {
                    self.ws.snapshot();
                    if let Some(l) = self.ws.active_layer_mut() {
                        l.style.stretch = st;
                    }
                    self.refresh_active_preview();
                    self.needs_render = true;
                }
                ShellAction::SetLayerReverse(r) => {
                    self.ws.snapshot();
                    if let Some(l) = self.ws.active_layer_mut() {
                        l.style.reverse = r;
                    }
                    self.refresh_active_preview();
                    self.needs_render = true;
                }
                ShellAction::StyleChanged => {
                    self.refresh_active_preview();
                    self.canvas.reset_geom_upload_counters();
                    self.needs_render = true;
                }
                ShellAction::ResetRange => {
                    if let Some(l) = self.ws.active_layer().cloned()
                        && let Some(sn) = l.scalar
                        && let Some((_, vals, _)) = self
                            .ws
                            .sources
                            .get_mut(&l.source)
                            .and_then(|s| s.scalar_f32(&sn))
                    {
                        let cm = Colormap::parse(&l.style.colormap).unwrap_or_default();
                        let (lo, hi) = smart_default_range(&vals, cm);
                        self.ws.snapshot();
                        if let Some(mut_l) = self.ws.active_layer_mut() {
                            mut_l.style.range_min = Some(lo);
                            mut_l.style.range_max = Some(hi);
                        }
                        self.refresh_active_preview();
                        self.needs_render = true;
                    }
                }
                ShellAction::SymmetricRange => {
                    if let Some(l) = self.ws.active_layer().cloned() {
                        let (lo, hi) = symmetric_range(
                            l.style.range_min.unwrap_or(-10.0),
                            l.style.range_max.unwrap_or(10.0),
                        );
                        self.ws.snapshot();
                        if let Some(mut_l) = self.ws.active_layer_mut() {
                            mut_l.style.range_min = Some(lo);
                            mut_l.style.range_max = Some(hi);
                        }
                        self.refresh_active_preview();
                        self.needs_render = true;
                    }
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

    fn refresh_active_preview(&mut self) {
        if let Some(l) = self.ws.active_layer().cloned()
            && l.kind == LayerKind::MeshFill
            && matches!(l.scalar.as_deref(), Some("z") | Some("mesh2d_node_z"))
        {
            let cm = Colormap::parse(&l.style.colormap).unwrap_or(Colormap::Bathymetry);
            let st = ScalarStyle {
                active: true,
                domain: ScalarLocation::Node,
                colormap: cm,
                reverse: l.style.reverse,
                stretch: l.style.stretch,
                range_min: l.style.range_min.unwrap_or(-10.0),
                range_max: l.style.range_max.unwrap_or(2.0),
                ..Default::default()
            };
            self.canvas.recolor_preview(&l.source, &st);
        }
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

    fn handle_canvas_input(
        &mut self,
        ctx: &egui::Context,
        canvas_rect: egui::Rect,
        resp: &egui::Response,
        ppp: f32,
        palette: Palette,
    ) {
        if self.ws.workspace.layers.is_empty() {
            return;
        }
        let is_geo = self
            .ws
            .workspace_crs
            .as_ref()
            .is_some_and(|c| c.is_geographic());
        let vw = (canvas_rect.width() * ppp).max(1.0) as f64;
        let vh = (canvas_rect.height() * ppp).max(1.0) as f64;
        self.last_canvas_px = (vw, vh);

        // Clickable colorbar detection (right side of canvas).
        let scale = (vh as f32 / 800.0).clamp(0.75, 2.5);
        let cb_rect = egui::Rect::from_min_size(
            egui::pos2(
                canvas_rect.right() - (110.0 * scale / ppp),
                canvas_rect.center().y - (115.0 * scale / ppp),
            ),
            egui::vec2(100.0 * scale / ppp, 240.0 * scale / ppp),
        );
        if self.layout.show_colorbar
            && resp.clicked()
            && resp
                .interact_pointer_pos()
                .is_some_and(|p| cb_rect.contains(p))
        {
            self.colorbar_edit_open = !self.colorbar_edit_open;
            return;
        }

        // Dynamic coordinate readout + throttled GPU picking hover tooltip.
        if let Some(pos) = resp.hover_pos() {
            let local_x = ((pos.x - canvas_rect.left()) * ppp).round().max(0.0) as u32;
            let local_y = ((pos.y - canvas_rect.top()) * ppp).round().max(0.0) as u32;
            let world = self
                .camera
                .screen_to_world([local_x as f64, local_y as f64], vw, vh);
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

            if self.last_hover_px != Some((local_x, local_y)) {
                self.last_hover_px = Some((local_x, local_y));
                self.hover_moved_at = Some(Instant::now());
                self.hover_screen_pos = pos;
                self.hover_pick_token = self.hover_pick_token.wrapping_add(1);
                self.hover_submitted_token = None;
                self.hover_viewport = (vw as u32, vh as u32);
                self.hover_pick = None;
            }
        } else {
            self.hover_pick = None;
            self.last_hover_px = None;
            self.hover_moved_at = None;
            self.hover_submitted_token = None;
        }

        // Click to select & outline face.
        if resp.clicked()
            && let Some(pos) = resp.interact_pointer_pos()
        {
            let lx = ((pos.x - canvas_rect.left()) * ppp).round().max(0.0) as u32;
            let ly = ((pos.y - canvas_rect.top()) * ppp).round().max(0.0) as u32;
            if let Some((_, sel)) = self.pick_at(lx, ly, vw as u32, vh as u32, pos) {
                self.selected_face = Some(sel);
                self.needs_render = true;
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

    fn visible_pick_layers(&self) -> VisiblePickLayers {
        let mut vis_layers: Vec<(u32, String)> = Vec::new();
        let mut layer_names: Vec<(u32, String, String)> = Vec::new();
        for (i, l) in self.ws.workspace.layers.iter().enumerate() {
            if l.visible && l.kind == LayerKind::MeshFill && l.style.opacity > 0.01 {
                vis_layers.push((i as u32, l.source.clone()));
                layer_names.push((i as u32, l.source.clone(), l.name.clone()));
            }
        }
        VisiblePickLayers {
            gpu: vis_layers,
            names: layer_names,
        }
    }

    fn resolve_pick_hit(
        &self,
        hit: d3d_render::PickHit,
        cursor_px: (u32, u32),
        vw: u32,
        vh: u32,
        layer_names: &[(u32, String, String)],
    ) -> Option<(String, SelectedFace)> {
        let (_, src_key, lname) = layer_names
            .iter()
            .find(|(lid, _, _)| *lid == hit.layer_id)?;
        let src = self.ws.sources.get(src_key)?;
        let SourceData::Mesh { mesh, query, .. } = &src.data else {
            return None;
        };
        let q = query.as_ref()?;
        let fi = hit.face_id as usize;
        if fi >= mesh.face_count() {
            return None;
        }
        let info = q.face_info(mesh, fi);
        let z_txt = info
            .z
            .map(|z| format!("{z:.2} m"))
            .unwrap_or_else(|| "NaN".into());
        let world_pt = self.camera.screen_to_world(
            [cursor_px.0 as f64 + 0.5, cursor_px.1 as f64 + 0.5],
            vw.max(1) as f64,
            vh.max(1) as f64,
        );
        let hit_crs = if mesh.crs.is_geographic() {
            inverse_web_mercator(world_pt[0], world_pt[1])
        } else {
            world_pt
        };
        let node_line = q
            .nearest_node(mesh, hit_crs[0], hit_crs[1])
            .map(|(nid, _)| {
                let nq = q.node_info(mesh, nid);
                let nz =
                    nq.z.map(|z| format!("{z:.2} m"))
                        .unwrap_or_else(|| "NaN".into());
                format!("\nNode #{nid} · z: {nz}")
            })
            .unwrap_or_default();
        let poly_world: Vec<[f64; 2]> = info
            .nodes
            .iter()
            .map(|&n| {
                let p = mesh.node(n);
                if mesh.crs.is_geographic() {
                    web_mercator_xy(p[0], p[1])
                } else {
                    p
                }
            })
            .collect();
        let tip = format!(
            "{lname}\nFace #{fi} · z: {z_txt}{node_line}\n({:.4}, {:.4}) · {:.0} m²",
            hit_crs[0], hit_crs[1], info.area_m2
        );
        Some((
            tip,
            SelectedFace {
                source_key: src_key.clone(),
                face_id: hit.face_id,
                world_poly: poly_world,
            },
        ))
    }

    fn poll_async_hover_pick(&mut self, ctx: &egui::Context) {
        if self.ws.workspace.layers.is_empty() {
            return;
        }
        // Drain completed staging-ring readbacks without blocking.
        if self.canvas.has_pending_pick() {
            let results = self.canvas.poll_picks();
            for res in results {
                if res.token != self.hover_pick_token {
                    continue;
                }
                if let Some(hit) = res.hit
                    && let Some((text, _)) = self.resolve_pick_hit(
                        hit,
                        res.cursor_px,
                        self.hover_viewport.0,
                        self.hover_viewport.1,
                        &self.hover_layers_snap,
                    )
                {
                    self.hover_pick = Some(HoverPick {
                        cursor_screen: self.hover_screen_pos,
                        since: self.hover_moved_at.unwrap_or_else(Instant::now),
                        text,
                    });
                } else {
                    self.hover_pick = None;
                }
            }
            if self.canvas.has_pending_pick() {
                ctx.request_repaint_after(Duration::from_millis(8));
            }
        }

        // Debounce hover submit so rapid mouse movement does zero wasted GPU passes.
        if let (Some(px), Some(moved_at)) = (self.last_hover_px, self.hover_moved_at)
            && self.hover_submitted_token != Some(self.hover_pick_token)
        {
            let debounce = Duration::from_millis(100);
            let elapsed = moved_at.elapsed();
            if elapsed >= debounce {
                let vis = self.visible_pick_layers();
                if vis.gpu.is_empty() {
                    self.hover_submitted_token = Some(self.hover_pick_token);
                    return;
                }
                match self.canvas.submit_pick(
                    &self.camera,
                    self.hover_viewport,
                    px,
                    &vis.gpu,
                    self.hover_pick_token,
                ) {
                    d3d_render::PickSubmit::Submitted => {
                        self.hover_layers_snap = vis.names;
                        self.hover_submitted_token = Some(self.hover_pick_token);
                        ctx.request_repaint_after(Duration::from_millis(8));
                    }
                    d3d_render::PickSubmit::NoTileHit => {
                        // Immediate BVH miss — nothing to read back.
                        self.hover_submitted_token = Some(self.hover_pick_token);
                        self.hover_pick = None;
                    }
                    d3d_render::PickSubmit::RingBusy => {
                        // Ring busy — retry shortly without blocking.
                        ctx.request_repaint_after(Duration::from_millis(8));
                    }
                }
            } else {
                ctx.request_repaint_after(debounce - elapsed);
            }
        }
    }

    fn pick_at(
        &mut self,
        px: u32,
        py: u32,
        vw: u32,
        vh: u32,
        _pos: egui::Pos2,
    ) -> Option<(String, SelectedFace)> {
        let vis = self.visible_pick_layers();
        let hit = self
            .canvas
            .pick(&self.camera, (vw, vh), (px, py), &vis.gpu)?;
        self.resolve_pick_hit(hit, (px, py), vw, vh, &vis.names)
    }
}

impl eframe::App for D3dApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let frame_start = Instant::now();
        let interacting = self.needs_render || self.cam_anim.is_some();
        if let Some(prev) = self.last_frame_start {
            let dt_ms = frame_start.duration_since(prev).as_secs_f64() * 1000.0;
            if interacting {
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

        self.pump_load_queue();
        self.poll_loader(&ctx);
        self.ensure_stats_for_active(&ctx);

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
            self.enqueue_path(f.path().to_path_buf());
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
                actions.push(ShellAction::OpenFiles);
            }
            if i.modifiers.command && i.modifiers.shift && i.key_pressed(egui::Key::S) {
                actions.push(ShellAction::ExportScreenshot);
            } else if i.modifiers.command && i.key_pressed(egui::Key::S) {
                actions.push(ShellAction::SaveWorkspace);
            }
            if i.modifiers.command && i.modifiers.shift && i.key_pressed(egui::Key::Z) {
                actions.push(ShellAction::Redo);
            } else if i.modifiers.command && i.key_pressed(egui::Key::Z) {
                actions.push(ShellAction::Undo);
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
                } else if self.colorbar_edit_open {
                    self.colorbar_edit_open = false;
                } else if self.zoom_box_mode {
                    actions.push(ShellAction::ZoomBoxToggle);
                } else if self.selected_face.is_some() {
                    self.selected_face = None;
                    self.needs_render = true;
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
                    actions.push(ShellAction::FitWorkspace);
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
        let gpu_mb = self.canvas.total_gpu_bytes() as f64 / (1024.0 * 1024.0);
        let crs_short = self
            .ws
            .workspace_crs
            .as_ref()
            .and_then(|c| c.epsg().map(|e| format!("EPSG:{e}")))
            .unwrap_or_default();

        if !canvas_only {
            show_toolbar(
                ui,
                palette,
                &mut self.layout,
                self.zoom_box_mode,
                self.ws.can_undo(),
                self.ws.can_redo(),
                &mut actions,
            );
            if self.layout.show_left {
                show_left_panel(ui, palette, &mut self.layout, &mut self.ws, &mut actions);
            }
            if self.layout.show_right {
                let active_src = self.ws.active_layer().map(|l| l.source.clone());
                let (has_z, stats_opt, load_ms) = active_src
                    .as_ref()
                    .and_then(|k| self.ws.sources.get(k))
                    .map(|s| match &s.data {
                        SourceData::Mesh {
                            node_z_f32, stats, ..
                        } => (
                            node_z_f32.is_some(),
                            stats.as_ref().clone(),
                            Some(s.load_ms),
                        ),
                        SourceData::Polyline { .. } => (false, None, Some(s.load_ms)),
                    })
                    .unwrap_or((false, None, None));
                let stats_loading =
                    self.stats_in_flight.is_some() && self.stats_in_flight == active_src;
                show_right_panel(
                    ui,
                    palette,
                    &mut self.layout,
                    &self.report,
                    self.ws.active_layer_mut(),
                    has_z,
                    &mut self.force_edges,
                    stats_opt.as_ref(),
                    stats_loading,
                    load_ms,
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
                    open_count: self.ws.sources.len(),
                    cursor_text: &self.cursor_text,
                    crs_short: &crs_short,
                    loading,
                    stepped_down: quality.stepped_down,
                    gpu_mb,
                    cached_meshes: self.canvas.mesh_count(),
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
        self.poll_async_hover_pick(&ctx);

        if self.needs_render {
            // Re-upload any visible mesh evicted by LRU grace period.
            let missing_gpu: Vec<(String, MeshCpuTiles)> = self
                .ws
                .workspace
                .layers
                .iter()
                .filter(|l| {
                    l.visible && l.kind != LayerKind::Polyline && !self.canvas.has_mesh(&l.source)
                })
                .filter_map(|l| {
                    let src = self.ws.sources.get(&l.source)?;
                    let SourceData::Mesh { mesh, .. } = &src.data else {
                        return None;
                    };
                    Some((l.source.clone(), build_tiles(mesh, DEFAULT_TARGET_FACES)))
                })
                .collect();
            for (k, cpu) in missing_gpu {
                self.canvas.insert_mesh(k.clone(), cpu);
                self.sync_layer_scalars(&k);
            }
            let (draw_list, active_style) = self.build_draw_list();
            let visible_keys: Vec<String> = self
                .ws
                .workspace
                .layers
                .iter()
                .filter(|l| l.visible)
                .map(|l| l.source.clone())
                .collect();
            self.canvas.evict_lru_if_over_budget(&visible_keys);
            let overlays = OverlayConfig {
                colorbar: self.layout.show_colorbar && active_style.is_some(),
                scale_bar: self.layout.show_scale_bar && !draw_list.is_empty(),
                graticule: self.layout.show_graticule && !draw_list.is_empty(),
                title: None,
                timestamp: None,
                nan_swatch: active_style.as_ref().is_some_and(|s| s.show_nan_swatch),
            };
            let hl = self.selected_face.as_ref().map(|s| s.world_poly.as_slice());
            self.canvas.render_layers(
                palette,
                &self.camera,
                quality,
                &overlays,
                active_style.as_ref(),
                hl,
                &draw_list,
            );
            self.needs_render = false;
        }

        // Inline colorbar range popover when clicked.
        if self.colorbar_edit_open
            && let Some(layer) = self.ws.active_layer_mut()
        {
            let mut rmin = layer.style.range_min.unwrap_or(-10.0);
            let mut rmax = layer.style.range_max.unwrap_or(2.0);
            let mut changed = false;
            egui::Area::new(egui::Id::unique("colorbar_popover"))
                .fixed_pos(egui::pos2(
                    canvas_rect.right() - 190.0,
                    canvas_rect.center().y - 36.0,
                ))
                .show(&ctx, |ui| {
                    egui::Frame::NONE
                        .fill(palette.bg_elevated)
                        .stroke(egui::Stroke::new(1.0, palette.accent_primary))
                        .corner_radius(egui::CornerRadius::same(6))
                        .inner_margin(egui::Margin::same(8))
                        .show(ui, |ui| {
                            ui.label(egui::RichText::new("Edit range").size(11.5).strong());
                            changed |= ui
                                .add(egui::DragValue::new(&mut rmin).speed(0.1).prefix("min "))
                                .changed();
                            changed |= ui
                                .add(egui::DragValue::new(&mut rmax).speed(0.1).prefix("max "))
                                .changed();
                            if ui.small_button("Done").clicked() {
                                self.colorbar_edit_open = false;
                            }
                        });
                });
            if changed {
                layer.style.range_min = Some(rmin);
                layer.style.range_max = Some(rmax);
                actions.push(ShellAction::StyleChanged);
            }
        }

        // Edge-scalar zoom-hint pill when an explicit edge scalar layer is LOD-hidden.
        let active_is_edge_scalar = self
            .ws
            .active_layer()
            .is_some_and(|l| l.visible && l.kind == LayerKind::MeshEdges && l.scalar.is_some());
        if active_is_edge_scalar && self.canvas.last_stats.edges_lod_hidden && !self.force_edges {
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

        // Hover pick tooltip (300 ms delay).
        if let Some(hp) = &self.hover_pick {
            let elapsed = hp.since.elapsed();
            if elapsed >= Duration::from_millis(300) {
                egui::Area::new(egui::Id::unique("pick_tooltip"))
                    .fixed_pos(hp.cursor_screen + egui::vec2(14.0, 14.0))
                    .order(egui::Order::Tooltip)
                    .show(&ctx, |ui| {
                        egui::Frame::NONE
                            .fill(palette.bg_elevated.linear_multiply(0.96))
                            .stroke(egui::Stroke::new(1.0, palette.border_strong))
                            .corner_radius(egui::CornerRadius::same(5))
                            .inner_margin(egui::Margin::symmetric(8, 5))
                            .show(ui, |ui| {
                                ui.label(
                                    egui::RichText::new(&hp.text)
                                        .monospace()
                                        .size(11.0)
                                        .color(palette.text_primary),
                                );
                            });
                    });
            } else {
                ctx.request_repaint_after(Duration::from_millis(300) - elapsed);
            }
        }

        if self.ws.workspace.layers.is_empty() && !canvas_only {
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

        self.handle_actions(&ctx, palette, quality, actions);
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
