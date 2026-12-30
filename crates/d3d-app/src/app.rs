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
use d3d_core::mapfile::{
    MapFileSummary, compute_global_range, inspect_map_file, read_map_time_slice,
    read_map_var_series,
};
use d3d_core::overlay::{OverlayKind, read_overlay};
use d3d_core::pli::read_pli;
use d3d_core::query::MeshQueryIndex;
use d3d_core::stations::{
    inspect_station_file, is_station_file, read_global_series, read_station_series,
    read_station_static_values,
};
use d3d_core::stats::{MeshStats, compute_mesh_stats};
use d3d_core::transform::{can_transform, transform_point, transform_points};
use d3d_core::ugrid::{inspect_dataset, read_ugrid};
use d3d_core::{
    Bbox, CancelToken, Crs, DatasetInfo, LayerKind, OverlayConfig, Quality, ReadOptions, logging,
};
use d3d_render::{
    AdapterReport, Camera2D, CameraAnimator, Colormap, DEFAULT_TARGET_FACES, LayerDrawOptions,
    MeshCpuTiles, QualityGovernor, ScalarStyle, TileAabb, build_tiles, dynamic_utm_label,
    inverse_web_mercator, smart_default_range, symmetric_range,
};
use eframe::egui;

use crate::about;
use crate::canvas::{CanvasHost, ResolvedDraw};
use crate::export_dialog::{
    ExportDialogAction, ExportDialogState, ExportEvent, ExportFormat, ExportJob, probe_ffmpeg,
    show_export_dialog,
};
use crate::export_worker::{ExportRequest, spawn_export_job};
use crate::layout::{
    LoadOutcome, SecondaryCrsReadout, UiLayoutState, default_layout_path, load_layout, save_layout,
};
use crate::mdu::{discover_model_folder, parse_mdu};
use crate::panels::{
    self, ShellAction, StatusInfo, show_error_dialog, show_left_panel, show_log_panel,
    show_perf_hud, show_right_panel, show_shortcut_sheet, show_status_bar, show_toasts,
    show_toolbar,
};
use crate::plot_window::{
    AddSeriesResult, ComparisonPlotState, GridSeriesRequest, export_comparison_png,
    show_comparison_window,
};
use crate::series::PointSeries;
use crate::station_ui::{StationSeriesKind, StationSeriesState, StationUiState};
use crate::theme::{Palette, apply_theme, install_fonts};
use crate::time_bar::{TimeBarAction, show_time_bar};
use crate::time_state::{PlaybackState, SliceCache, interpolate_slices};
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
        map_summary: Box<Option<MapFileSummary>>,
        node_z_f32: Option<Vec<f32>>,
        cpu: Box<MeshCpuTiles>,
        meta_ms: f64,
        read_ms: f64,
        tiles_ms: f64,
        elapsed_ms: f64,
        z_range: Option<(f64, f64)>,
        add_default_layer: bool,
    },
    PointsDone {
        key: String,
        path: PathBuf,
        points: Vec<[f64; 3]>,
        stats: Box<d3d_core::xyz::XyzStats>,
        is_geographic: bool,
        bounds: d3d_render::TileAabb,
        z_range: Option<(f64, f64)>,
        elapsed_ms: f64,
        add_default_layer: bool,
    },
    Failed {
        path: PathBuf,
        error: String,
    },
}

struct SliceReady {
    source_key: String,
    var_name: String,
    idx: usize,
    values: Vec<f32>,
}

struct SeriesReady {
    source_key: String,
    var_name: String,
    entity_id: usize,
    result: Result<Vec<f64>, String>,
}

struct PlotSeriesReady {
    request: GridSeriesRequest,
    result: Result<Vec<f64>, String>,
}

struct GridContextMenuState {
    screen_pos: egui::Pos2,
    request: Option<GridSeriesRequest>,
    button_label: Option<String>,
    note: Option<String>,
    just_opened: bool,
}

struct StationSeriesReady {
    source_key: String,
    station_index: usize,
    var_name: String,
    result: Result<(Vec<f64>, Option<f64>), String>,
}

struct RangeReady {
    layer_id: String,
    lo: f64,
    hi: f64,
}

struct QueryReady {
    key: String,
    query: Arc<MeshQueryIndex>,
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

#[derive(Debug, Clone)]
struct SelectedPoint {
    source_key: String,
    layer_id: String,
    layer_name: String,
    index: usize,
    /// Display coordinates [x, y] + z (Web Mercator for geographic point clouds).
    world: [f64; 3],
    /// Original file coordinates (lon/lat when `is_geographic`).
    coord_x: f64,
    coord_y: f64,
    z: f64,
    is_geographic: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum BenchScenario {
    Fit,
    Pan,
    Zoom,
    Pick,
    Layers5,
    UploadWhilePan,
    AbToggle,
    Idle,
}

impl BenchScenario {
    fn parse(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "pan" => Self::Pan,
            "zoom" => Self::Zoom,
            "pick" => Self::Pick,
            "layers5" => Self::Layers5,
            "upload_while_pan" => Self::UploadWhilePan,
            "ab_toggle" => Self::AbToggle,
            "idle" => Self::Idle,
            _ => Self::Fit,
        }
    }

    fn as_str(self) -> &'static str {
        match self {
            Self::Fit => "fit",
            Self::Pan => "pan",
            Self::Zoom => "zoom",
            Self::Pick => "pick",
            Self::Layers5 => "layers5",
            Self::UploadWhilePan => "upload_while_pan",
            Self::AbToggle => "ab_toggle",
            Self::Idle => "idle",
        }
    }
}

struct PendingLoadTiming {
    file: String,
    source_key: String,
    meta_ms: f64,
    read_ms: f64,
    tiles_ms: f64,
    tiles: usize,
    upload_started: Instant,
    first_upload_ms: Option<f64>,
    total_upload_ms: Option<f64>,
    first_frame_logged: bool,
}

struct BenchState {
    scenario: BenchScenario,
    target_frames: u32,
    second_path: Option<PathBuf>,
    second_key: Option<String>,
    second_upload_done_at: Option<usize>,
    forced_canvas: Option<(u32, u32)>,
    setup_done: bool,
    warmup_left: u32,
    last_frame_start: Option<Instant>,
    frame_times_ms: Vec<f64>,
    ui_block_ms: Vec<f64>,
    offscreen_render_ms: Vec<f64>,
    pick_times_ms: Vec<f64>,
    pick_pending_since: Option<(u64, Instant)>,
    pick_targets: Vec<[f64; 2]>,
    next_pick_token: u64,
    base_cam: Option<Camera2D>,
    idle_baseline_renders: Option<u64>,
    done: bool,
}

impl BenchState {
    fn from_env() -> Option<Self> {
        let target_frames: u32 = std::env::var("D3D_BENCH_FRAMES")
            .ok()
            .and_then(|v| v.parse().ok())?;
        let scenario = std::env::var("D3D_BENCH_SCENARIO")
            .map(|s| BenchScenario::parse(&s))
            .unwrap_or(BenchScenario::Fit);
        let second_path = std::env::var("D3D_BENCH_SECOND")
            .ok()
            .map(PathBuf::from)
            .filter(|p| !p.as_os_str().is_empty());
        let forced_canvas = std::env::var("D3D_BENCH_CANVAS").ok().and_then(|s| {
            let (w, h) = s.split_once('x').or_else(|| s.split_once('X'))?;
            let w: u32 = w.trim().parse().ok()?;
            let h: u32 = h.trim().parse().ok()?;
            (w >= 64 && h >= 64).then_some((w, h))
        });
        Some(Self {
            scenario,
            target_frames: target_frames.max(1),
            second_path,
            second_key: None,
            second_upload_done_at: None,
            forced_canvas,
            setup_done: false,
            warmup_left: 10,
            last_frame_start: None,
            frame_times_ms: Vec::with_capacity(target_frames as usize),
            ui_block_ms: Vec::with_capacity(target_frames as usize),
            offscreen_render_ms: Vec::with_capacity(target_frames as usize),
            pick_times_ms: Vec::new(),
            pick_pending_since: None,
            pick_targets: Vec::new(),
            next_pick_token: 1_000_000,
            base_cam: None,
            idle_baseline_renders: None,
            done: false,
        })
    }
}

/// Options for the non-interactive full-window screenshot mode (`d3dview --screenshot OUT.png`).
#[derive(Clone, Debug)]
pub struct ScreenshotOptions {
    pub path: PathBuf,
    /// Settle time after workspaces finish loading/uploading and the first frame renders.
    pub delay: Duration,
    /// Maximum time to wait for loading + capture before failing.
    pub timeout: Duration,
}

/// Result of a full-window screenshot written by `d3dview --screenshot`.
#[derive(Clone, Debug)]
pub struct ScreenshotInfo {
    pub width: u32,
    pub height: u32,
    pub png_bytes: u64,
    pub pixel_hash: String,
    pub adapter_name: String,
    pub adapter_backend: String,
    pub adapter_device_type: String,
}

/// Shared hand-off from the GUI app back to `main` after a scripted screenshot.
#[derive(Clone, Default)]
pub struct ScreenshotOutcome {
    inner: Arc<std::sync::Mutex<Option<Result<ScreenshotInfo, String>>>>,
}

impl ScreenshotOutcome {
    pub fn set(&self, result: Result<ScreenshotInfo, String>) {
        if let Ok(mut guard) = self.inner.lock() {
            *guard = Some(result);
        }
    }

    pub fn take(&self) -> Option<Result<ScreenshotInfo, String>> {
        self.inner.lock().ok().and_then(|mut guard| guard.take())
    }
}

struct ShotSaved {
    width: u32,
    height: u32,
    png_bytes: u64,
    pixel_hash: String,
}

struct ScreenshotState {
    options: ScreenshotOptions,
    outcome: ScreenshotOutcome,
    started: Instant,
    ready_since: Option<Instant>,
    requested: bool,
    rx: Option<Receiver<Result<ShotSaved, String>>>,
    done: bool,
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
    show_about: bool,
    pending_fit: bool,
    /// Keep the view fitted to the visible workspace as the window/panels resize, until the
    /// user pans or zooms manually.
    auto_fit: bool,
    fit_canvas_px: (f64, f64),
    window_title: String,
    show_perf_hud: bool,
    colorbar_edit_open: bool,
    saved_panels: Option<SavedPanels>,
    canvas_only_chip_until: Option<Instant>,
    load_queue: VecDeque<(PathBuf, bool)>,
    active_load: Option<ActiveLoad>,
    query_tx: mpsc::Sender<QueryReady>,
    query_rx: Receiver<QueryReady>,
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
    selected_point: Option<SelectedPoint>,
    log: AppLog,
    toasts: ToastQueue,
    error_dialog: Option<ErrorDialog>,
    smoke_start: Option<Instant>,
    smoke_secs: Option<f32>,
    screenshot: Option<ScreenshotState>,
    app_start: Instant,
    startup_logged: bool,
    load_timing: Option<PendingLoadTiming>,
    bench: Option<BenchState>,
    // Phase 2: time-series playback, slice LRU cache, point series, animation export
    playback: PlaybackState,
    playback_last_tick: Option<Instant>,
    slice_cache: SliceCache,
    slice_in_flight: std::collections::HashSet<(String, String, usize)>,
    slice_tx: mpsc::Sender<SliceReady>,
    slice_rx: Receiver<SliceReady>,
    range_tx: mpsc::Sender<RangeReady>,
    range_rx: Receiver<RangeReady>,
    series_tx: mpsc::Sender<SeriesReady>,
    series_rx: Receiver<SeriesReady>,
    station_tx: mpsc::Sender<StationSeriesReady>,
    station_rx: Receiver<StationSeriesReady>,
    station_ui: StationUiState,
    plot_window: ComparisonPlotState,
    plot_series_tx: mpsc::Sender<PlotSeriesReady>,
    plot_series_rx: Receiver<PlotSeriesReady>,
    grid_menu: Option<GridContextMenuState>,
    point_series: Option<PointSeries>,
    export_dialog: ExportDialogState,
    ffmpeg_probe_rx: Option<Receiver<bool>>,
}

impl D3dApp {
    pub fn new(
        cc: &eframe::CreationContext<'_>,
        cli_files: Vec<PathBuf>,
        cli_quality: Option<Quality>,
        process_start: Instant,
        screenshot: Option<ScreenshotOptions>,
        screenshot_outcome: ScreenshotOutcome,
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
        let bench = BenchState::from_env();
        let initial_canvas_px = bench
            .as_ref()
            .and_then(|b| b.forced_canvas)
            .map(|(w, h)| (w as f64, h as f64))
            .unwrap_or((800.0, 600.0));
        let (query_tx, query_rx) = mpsc::channel();
        let (slice_tx, slice_rx) = mpsc::channel();
        let (range_tx, range_rx) = mpsc::channel();
        let (series_tx, series_rx) = mpsc::channel();
        let (station_tx, station_rx) = mpsc::channel();
        let (plot_series_tx, plot_series_rx) = mpsc::channel();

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
            last_canvas_px: initial_canvas_px,
            cursor_text: "—°E, —°N".into(),
            ws: WorkspaceState::default(),
            force_edges: false,
            quality_gov: QualityGovernor::default(),
            last_frame_start: None,
            rolling_frame_ms: 0.0,
            show_help: false,
            show_about: false,
            pending_fit: false,
            auto_fit: false,
            fit_canvas_px: initial_canvas_px,
            window_title: about::window_title(None),
            show_perf_hud: false,
            colorbar_edit_open: false,
            saved_panels: None,
            canvas_only_chip_until: None,
            load_queue: VecDeque::new(),
            active_load: None,
            query_tx,
            query_rx,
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
            selected_point: None,
            log,
            toasts,
            error_dialog: None,
            smoke_start: Some(Instant::now()),
            smoke_secs,
            screenshot: screenshot.map(|options| ScreenshotState {
                options,
                outcome: screenshot_outcome,
                started: Instant::now(),
                ready_since: None,
                requested: false,
                rx: None,
                done: false,
            }),
            app_start: process_start,
            startup_logged: false,
            load_timing: None,
            bench,
            playback: PlaybackState::default(),
            playback_last_tick: None,
            slice_cache: SliceCache::default(),
            slice_in_flight: std::collections::HashSet::new(),
            slice_tx,
            slice_rx,
            range_tx,
            range_rx,
            series_tx,
            series_rx,
            station_tx,
            station_rx,
            station_ui: StationUiState::default(),
            plot_window: ComparisonPlotState::default(),
            plot_series_tx,
            plot_series_rx,
            grid_menu: None,
            point_series: None,
            export_dialog: ExportDialogState::default(),
            ffmpeg_probe_rx: None,
        };

        for p in cli_files {
            app.enqueue_path(p);
        }

        Ok(app)
    }

    fn enqueue_path(&mut self, path: PathBuf) {
        if path.is_dir() {
            self.load_model_folder(&path);
            return;
        }
        let lower = path.display().to_string().to_ascii_lowercase();
        if lower.ends_with(".mdu") {
            self.load_mdu_file(&path);
            return;
        }
        if lower.ends_with(".d3dv.json") {
            self.load_workspace_file(&path);
            return;
        }
        if lower.ends_with(".ldb") || lower.ends_with(".geojson") {
            self.load_overlay_file(&path, true);
            return;
        }
        if lower.ends_with(".pli") {
            self.load_pli_file(&path, true);
            return;
        }
        if lower.ends_with(".xyz") {
            let key = canonical_key(&path);
            if self.ws.sources.contains_key(&key) {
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
            if is_station_file(&path) {
                self.load_station_file(&path, true);
                return;
            }
            self.load_queue.push_back((path, true));
            return;
        }
        self.show_error(
            "Unsupported file format",
            &path.display().to_string(),
            "Supported: FM UGRID *_net.nc / *_map.nc, *_his.nc station histories (netCDF3/4), .xyz ASCII bathymetry/point files, .pli, .ldb, .geojson, .mdu / model folder, and .d3dv.json workspaces.",
        );
    }

    fn load_overlay_file(&mut self, path: &Path, add_layer: bool) {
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
        match read_overlay(path) {
            Ok(ovl) => {
                let mut polylines: Vec<Vec<[f64; 2]>> = Vec::new();
                let mut points: Vec<[f64; 2]> = Vec::new();
                for f in &ovl.features {
                    match f.kind {
                        OverlayKind::Polyline | OverlayKind::Polygon => {
                            let line: Vec<[f64; 2]> = f.points.iter().map(|p| [p.x, p.y]).collect();
                            if line.len() >= 2 {
                                polylines.push(line);
                            }
                        }
                        OverlayKind::Point => {
                            for p in &f.points {
                                points.push([p.x, p.y]);
                            }
                        }
                    }
                }
                let ovl_crs = if ovl.crs_geographic {
                    Crs::Geographic {
                        epsg: Some(4326),
                        wkt: None,
                    }
                } else {
                    self.ws.workspace_crs.clone().unwrap_or(Crs::Unknown)
                };
                let target_crs = self.ws.workspace_crs.clone();
                if let Some(target) = &target_crs {
                    if !matches!(target, Crs::Unknown)
                        && !matches!(ovl_crs, Crs::Unknown)
                        && !(target.is_geographic() == ovl_crs.is_geographic()
                            && match (target.epsg(), ovl_crs.epsg()) {
                                (Some(a), Some(b)) => a == b,
                                _ => true,
                            })
                    {
                        let mut ok = can_transform(&ovl_crs, target);
                        if ok {
                            for line in &mut polylines {
                                if transform_points(&ovl_crs, target, line).is_err() {
                                    ok = false;
                                    break;
                                }
                            }
                            if ok && transform_points(&ovl_crs, target, &mut points).is_err() {
                                ok = false;
                            }
                        }
                        if !ok {
                            self.show_error(
                                "CRS mismatch",
                                &path.display().to_string(),
                                &format!(
                                    "CRS mismatch: workspace uses {}, overlay uses {}. Built-in reprojection supports EPSG:4326, 3857 and UTM 326xx/327xx.",
                                    target.label(),
                                    ovl_crs.label()
                                ),
                            );
                            return;
                        }
                    }
                } else if !matches!(ovl_crs, Crs::Unknown) {
                    self.ws.workspace_crs = Some(ovl_crs.clone());
                }
                let is_geo = self
                    .ws
                    .workspace_crs
                    .as_ref()
                    .map_or(ovl.crs_geographic, |c| c.is_geographic());
                let stored_crs = self.ws.workspace_crs.clone().unwrap_or(ovl_crs);
                let kind_tag = if ovl.source_format == "ldb" {
                    "ldb"
                } else {
                    "geo"
                };
                let n_lines = polylines.len();
                let n_pts = points.len();
                self.canvas
                    .insert_overlay(key.clone(), &polylines, &points, is_geo);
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
                        crs: stored_crs,
                        load_ms: t0.elapsed().as_secs_f64() * 1000.0,
                        data: SourceData::Overlay {
                            polylines,
                            points,
                            is_geographic: is_geo,
                            kind_tag,
                        },
                    },
                );
                if add_layer {
                    self.ws.add_overlay_layer(&key, &ovl.source_format);
                }
                if self.ws.sources.len() == 1
                    && add_layer
                    && self
                        .ws
                        .sources
                        .get(&key)
                        .and_then(|s| s.world_bounds())
                        .is_some()
                {
                    self.pending_fit = true;
                    self.auto_fit = true;
                }
                self.layout.push_recent(path.display().to_string());
                self.layout_dirty = true;
                self.needs_render = true;
                let msg = format!(
                    "Loaded {name} ({}): {n_lines} line/poly feature(s), {n_pts} point(s)",
                    ovl.source_format
                );
                self.log.push(LogLevel::Info, msg.clone());
                self.toasts.push(LogLevel::Info, msg, None);
            }
            Err(e) => self.show_error(
                "Cannot open overlay",
                &path.display().to_string(),
                &e.to_string(),
            ),
        }
    }

    fn load_station_file(&mut self, path: &Path, add_layer: bool) {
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
        match inspect_station_file(path) {
            Ok(summary) => {
                let incoming = summary.crs.clone();
                let mut points: Vec<[f64; 2]> =
                    summary.stations.iter().map(|s| [s.x, s.y]).collect();
                if let Some(target) = self.ws.workspace_crs.clone() {
                    if !matches!(target, Crs::Unknown) && !matches!(incoming, Crs::Unknown) {
                        let same_kind = target.is_geographic() == incoming.is_geographic();
                        let same_epsg = match (target.epsg(), incoming.epsg()) {
                            (Some(a), Some(b)) => a == b,
                            _ => true,
                        };
                        if !(same_kind && same_epsg) {
                            if !can_transform(&incoming, &target) {
                                self.show_error(
                                    "CRS mismatch",
                                    &path.display().to_string(),
                                    &format!(
                                        "CRS mismatch: workspace uses {}, history file uses {}. Built-in reprojection supports EPSG:4326, 3857 and UTM 326xx/327xx.",
                                        target.label(),
                                        incoming.label()
                                    ),
                                );
                                return;
                            }
                            if let Err(e) = transform_points(&incoming, &target, &mut points) {
                                self.show_error(
                                    "CRS mismatch",
                                    &path.display().to_string(),
                                    &e.to_string(),
                                );
                                return;
                            }
                        }
                    }
                } else if !matches!(incoming, Crs::Unknown) {
                    self.ws.workspace_crs = Some(incoming.clone());
                }
                let stored_crs = self.ws.workspace_crs.clone().unwrap_or(incoming);
                let is_geo = self
                    .ws
                    .workspace_crs
                    .as_ref()
                    .map_or(summary.crs.is_geographic(), |c| c.is_geographic());
                let name = path
                    .file_name()
                    .map(|s| s.to_string_lossy().to_string())
                    .unwrap_or_else(|| key.clone());
                let n_st = summary.stations.len();
                let n_steps = summary.time.as_ref().map(|t| t.len()).unwrap_or(0);
                let n_vars = summary.station_variables.len();
                self.canvas
                    .insert_overlay(key.clone(), &[], &points, is_geo);
                self.ws.sources.insert(
                    key.clone(),
                    SourceEntry {
                        canonical_key: key.clone(),
                        path: path.to_path_buf(),
                        display_name: name.clone(),
                        crs: stored_crs,
                        load_ms: t0.elapsed().as_secs_f64() * 1000.0,
                        data: SourceData::Stations {
                            summary: Box::new(summary),
                            points,
                            is_geographic: is_geo,
                        },
                    },
                );
                if add_layer {
                    self.ws.add_station_layer(&key);
                }
                if self.ws.sources.len() == 1 && add_layer {
                    self.pending_fit = true;
                    self.auto_fit = true;
                }
                self.layout.push_recent(path.display().to_string());
                self.layout_dirty = true;
                self.needs_render = true;
                let msg = format!(
                    "Loaded {name}: {n_st} station(s), {n_steps} timestep(s), {n_vars} station variable(s)"
                );
                self.log.push(LogLevel::Info, msg.clone());
                self.toasts.push(LogLevel::Info, msg, None);
            }
            Err(e) => self.show_error(
                "Cannot open station history file",
                &path.display().to_string(),
                &e.to_string(),
            ),
        }
    }

    fn load_mdu_file(&mut self, path: &Path) {
        match parse_mdu(path) {
            Ok(bundle) => self.apply_model_bundle(bundle),
            Err(e) => self.show_error("Cannot open .mdu", &path.display().to_string(), &e),
        }
    }

    fn load_model_folder(&mut self, dir: &Path) {
        match discover_model_folder(dir) {
            Ok(bundle) => self.apply_model_bundle(bundle),
            Err(e) => self.show_error("Cannot open model folder", &dir.display().to_string(), &e),
        }
    }

    fn apply_model_bundle(&mut self, bundle: crate::mdu::ModelBundle) {
        let mut loaded = 0usize;
        if let Some(net) = bundle.net_file {
            self.enqueue_path(net);
            loaded += 1;
        } else if let Some(map) = bundle.map_file {
            self.enqueue_path(map);
            loaded += 1;
        }
        if let Some(his) = bundle.his_file {
            self.enqueue_path(his);
            loaded += 1;
        }
        for ov in bundle.overlays {
            self.enqueue_path(ov);
            loaded += 1;
        }
        let msg = if bundle.missing.is_empty() {
            format!(
                "Queued {loaded} file(s) from {}",
                bundle.model_dir.display()
            )
        } else {
            format!(
                "Queued {loaded} file(s) ({} referenced file(s) missing)",
                bundle.missing.len()
            )
        };
        self.log.push(LogLevel::Info, msg.clone());
        self.toasts.push(
            if bundle.missing.is_empty() {
                LogLevel::Info
            } else {
                LogLevel::Warn
            },
            msg,
            None,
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
        let ws_crs_bg = self.ws.workspace_crs.clone();
        let query_tx = self.query_tx.clone();
        self.log
            .push(LogLevel::Info, format!("Loading {}", path.display()));
        std::thread::spawn(move || {
            let t0 = Instant::now();
            let is_xyz = path_bg
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("xyz"));
            if is_xyz {
                let _ = tx.send(LoadEvent::Progress {
                    stage: "reading XYZ points".into(),
                    fraction: 0.25,
                });
                match d3d_core::xyz::read_xyz_points(&path_bg) {
                    Ok(mut cloud) => {
                        let is_geo = cloud.stats.crs.is_geographic();
                        let mut bounds = d3d_render::TileAabb::empty();
                        for p in &mut cloud.points {
                            if !p[0].is_finite() || !p[1].is_finite() || !p[2].is_finite() {
                                continue;
                            }
                            if is_geo {
                                let m = web_mercator_xy(
                                    p[0].clamp(-180.0, 180.0),
                                    p[1].clamp(-85.0, 85.0),
                                );
                                p[0] = m[0];
                                p[1] = m[1];
                            }
                            bounds.include(p[0], p[1]);
                        }
                        let zs: Vec<f32> = cloud.points.iter().map(|p| p[2] as f32).collect();
                        let z_range = zs
                            .iter()
                            .any(|v| v.is_finite())
                            .then(|| smart_default_range(&zs, Colormap::Bathymetry));
                        let elapsed_ms = t0.elapsed().as_secs_f64() * 1000.0;
                        let _ = tx.send(LoadEvent::PointsDone {
                            key,
                            path: path_bg,
                            points: cloud.points,
                            stats: Box::new(cloud.stats),
                            is_geographic: is_geo,
                            bounds,
                            z_range,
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
                return;
            }
            let mut info = inspect_dataset(&path_bg).ok();
            let mut map_summary = inspect_map_file(&path_bg).ok();
            let meta_ms = t0.elapsed().as_secs_f64() * 1000.0;
            let t_read = Instant::now();
            let opts = ReadOptions::new()
                .with_cancel(cancel_bg)
                .with_progress(move |ev| {
                    let _ = tx_prog.send(LoadEvent::Progress {
                        stage: ev.stage,
                        fraction: ev.fraction * 0.75,
                    });
                });
            match read_ugrid(&path_bg, &opts) {
                Ok(mut mesh) => {
                    // Phase 2: reproject into the workspace CRS when supported (EPSG:4326/3857/
                    // UTM 326xx/327xx); unsupported mismatches fail with a clear message.
                    if let Some(target) = &ws_crs_bg
                        && !matches!(target, Crs::Unknown)
                        && !matches!(mesh.crs, Crs::Unknown)
                    {
                        let same = mesh.crs.is_geographic() == target.is_geographic()
                            && match (mesh.crs.epsg(), target.epsg()) {
                                (Some(a), Some(b)) => a == b,
                                _ => true,
                            };
                        if !same {
                            if !can_transform(&mesh.crs, target) {
                                let _ = tx.send(LoadEvent::Failed {
                                    path: path_bg,
                                    error: format!(
                                        "CRS mismatch: workspace uses {}, file uses {}. Built-in reprojection supports EPSG:4326, 3857 and UTM 326xx/327xx.",
                                        target.label(),
                                        mesh.crs.label()
                                    ),
                                });
                                return;
                            }
                            let from = mesh.crs.clone();
                            let mut failed: Option<String> = None;
                            for p in &mut mesh.node_xy {
                                match transform_point(&from, target, p[0], p[1]) {
                                    Ok(q) => *p = q,
                                    Err(e) => {
                                        failed = Some(e.to_string());
                                        break;
                                    }
                                }
                            }
                            if let Some(err) = failed {
                                let _ = tx.send(LoadEvent::Failed {
                                    path: path_bg,
                                    error: err,
                                });
                                return;
                            }
                            let (mut min_x, mut max_x, mut min_y, mut max_y) = (
                                f64::INFINITY,
                                f64::NEG_INFINITY,
                                f64::INFINITY,
                                f64::NEG_INFINITY,
                            );
                            for p in &mesh.node_xy {
                                if p[0].is_finite() && p[1].is_finite() {
                                    min_x = min_x.min(p[0]);
                                    max_x = max_x.max(p[0]);
                                    min_y = min_y.min(p[1]);
                                    max_y = max_y.max(p[1]);
                                }
                            }
                            mesh.bbox = Bbox {
                                min_x,
                                max_x,
                                min_y,
                                max_y,
                            };
                            mesh.crs = target.clone();
                            if let Some(i) = info.as_mut() {
                                i.crs = target.clone();
                            }
                            if let Some(m) = map_summary.as_mut() {
                                m.crs = target.clone();
                            }
                        }
                    }
                    let read_ms = t_read.elapsed().as_secs_f64() * 1000.0;
                    let _ = tx.send(LoadEvent::Progress {
                        stage: "tiling".into(),
                        fraction: 0.80,
                    });
                    let node_z_f32 = mesh
                        .node_z
                        .as_ref()
                        .map(|z| z.iter().map(|&v| v as f32).collect::<Vec<f32>>());
                    let t_tiles = Instant::now();
                    let has_valid_z = node_z_f32
                        .as_deref()
                        .is_some_and(|vals| vals.iter().any(|v| v.is_finite()));
                    // Skip building the flat preview mip chain when pre-coloring immediately after.
                    let mut cpu = d3d_render::build_tiles_with_options(
                        &mesh,
                        DEFAULT_TARGET_FACES,
                        !has_valid_z,
                    );
                    let mut z_range: Option<(f64, f64)> = None;
                    if has_valid_z {
                        if let Some(vals) = &node_z_f32 {
                            let (lo, hi) = smart_default_range(vals, Colormap::Bathymetry);
                            z_range = Some((lo, hi));
                            let style = ScalarStyle {
                                active: true,
                                domain: ScalarLocation::Node,
                                name: "z".into(),
                                units: "m".into(),
                                colormap: Colormap::Bathymetry,
                                range_min: lo,
                                range_max: hi,
                                ..Default::default()
                            };
                            d3d_render::colorize_preview_cpu(&mut cpu.preview, &style);
                        }
                    } else {
                        // All-fill z (e.g. v5): flat grid preview instead of a NaN-gray sheet.
                        let style = ScalarStyle {
                            active: false,
                            show_nan_swatch: false,
                            ..Default::default()
                        };
                        d3d_render::colorize_preview_cpu(&mut cpu.preview, &style);
                    }
                    let tiles_ms = t_tiles.elapsed().as_secs_f64() * 1000.0;
                    // Build MeshQueryIndex off the MeshDone / first-frame critical path.
                    let mesh_for_query = mesh.clone();
                    let key_for_query = key.clone();
                    std::thread::spawn(move || {
                        let query = Arc::new(MeshQueryIndex::build(&mesh_for_query));
                        let _ = query_tx.send(QueryReady {
                            key: key_for_query,
                            query,
                        });
                    });
                    let elapsed_ms = t0.elapsed().as_secs_f64() * 1000.0;
                    let _ = tx.send(LoadEvent::MeshDone {
                        key,
                        path: path_bg,
                        mesh: Box::new(mesh),
                        info: Box::new(info),
                        map_summary: Box::new(map_summary),
                        node_z_f32,
                        cpu: Box::new(cpu),
                        meta_ms,
                        read_ms,
                        tiles_ms,
                        elapsed_ms,
                        z_range,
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
                if self.ws.sources.len() == 1 && add_layer {
                    self.pending_fit = true;
                    self.auto_fit = true;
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
            Ok((mut ws, missing)) => {
                // Older workspaces have no explicit boundary colors: assign distinct palette
                // defaults (and normalize explicit colors) so each boundary file is separable.
                d3d_core::color::ensure_polyline_colors(&mut ws);
                self.ws.workspace = ws.clone();
                self.ws.workspace_path = Some(path.to_path_buf());
                self.ws.missing_sources = missing.clone();
                self.ws.active_layer_id = ws.layers.last().map(|l| l.id.clone());
                self.selected_face = None;
                self.selected_point = None;
                // CLI-created workspaces leave the view at the default (0,0,1): auto-fit once
                // sources are loaded instead of showing an empty map at world origin.
                let view_default = ws.view.center_x.abs() < 1e-9
                    && ws.view.center_y.abs() < 1e-9
                    && (ws.view.pixels_per_meter - 1.0).abs() < 1e-9;
                if view_default && !ws.layers.is_empty() {
                    self.pending_fit = true;
                    self.auto_fit = true;
                } else {
                    self.pending_fit = false;
                    self.auto_fit = false;
                    self.camera = Camera2D::from(ws.view);
                }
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
                    } else if lower.ends_with(".ldb") || lower.ends_with(".geojson") {
                        self.load_overlay_file(&resolved, false);
                    } else if lower.ends_with(".xyz") {
                        self.load_queue.push_back((resolved, false));
                    } else if lower.ends_with(".nc") {
                        if is_station_file(&resolved) {
                            self.load_station_file(&resolved, false);
                        } else {
                            self.load_queue.push_back((resolved, false));
                        }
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
            hint: "Supports FM UGRID *_net.nc / *_map.nc, *_his.nc station histories (netCDF3/4), .xyz ASCII bathymetry/point files, .pli/.ldb/.geojson overlays, .mdu/model folders, and .d3dv.json workspaces.".into(),
            diagnostics: diag,
        });
    }

    fn poll_loader(&mut self, ctx: &egui::Context) {
        let mut finished = false;
        let mut mesh_done = None;
        let mut points_done = None;
        let mut failed = None;
        if let Some(load) = &mut self.active_load {
            while let Ok(ev) = load.rx.try_recv() {
                match ev {
                    LoadEvent::Progress { stage, fraction } => {
                        load.stage = stage;
                        load.fraction = fraction;
                    }
                    LoadEvent::PointsDone {
                        key,
                        path,
                        points,
                        stats,
                        is_geographic,
                        bounds,
                        z_range,
                        elapsed_ms,
                        add_default_layer,
                    } => {
                        points_done = Some((
                            key,
                            path,
                            points,
                            stats,
                            is_geographic,
                            bounds,
                            z_range,
                            elapsed_ms,
                            add_default_layer,
                        ));
                        finished = true;
                        break;
                    }
                    LoadEvent::MeshDone {
                        key,
                        path,
                        mesh,
                        info,
                        map_summary,
                        node_z_f32,
                        cpu,
                        meta_ms,
                        read_ms,
                        tiles_ms,
                        elapsed_ms,
                        z_range,
                        add_default_layer,
                    } => {
                        mesh_done = Some((
                            key,
                            path,
                            mesh,
                            info,
                            map_summary,
                            node_z_f32,
                            cpu,
                            meta_ms,
                            read_ms,
                            tiles_ms,
                            elapsed_ms,
                            z_range,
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

        if let Some((
            key,
            path,
            mesh,
            info,
            map_summary,
            node_z_f32,
            cpu,
            meta_ms,
            read_ms,
            tiles_ms,
            elapsed_ms,
            z_range,
            add_default,
        )) = mesh_done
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
            let crs = mesh.crs.clone();
            let short = path
                .file_name()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_else(|| key.clone());
            self.canvas.insert_mesh(key.clone(), *cpu);
            self.load_timing = Some(PendingLoadTiming {
                file: short.clone(),
                source_key: key.clone(),
                meta_ms,
                read_ms,
                tiles_ms,
                tiles,
                upload_started: Instant::now(),
                first_upload_ms: None,
                total_upload_ms: None,
                first_frame_logged: false,
            });
            // Seed node scalars lazily into the tile uploader (zero main-thread write_buffer
            // or preview recolor spike — preview mips were pre-colored on the loader thread).
            if let Some(vals) = node_z_f32.clone() {
                self.canvas.seed_initial_node_scalar(&key, vals);
            }
            let first_time_var = map_summary.as_ref().as_ref().and_then(|ms| {
                ms.time.as_ref().filter(|t| !t.is_empty()).and_then(|t| {
                    ms.variables
                        .iter()
                        .find(|v| v.is_time_varying)
                        .and_then(|v| {
                            v.scalar_location()
                                .map(|loc| (v.name.clone(), loc, t.len()))
                        })
                })
            });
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
                        map_summary,
                        node_z_f32,
                        face_area_f32: None,
                        edge_len_f32: None,
                        stats: Box::new(None),
                        query: None,
                    },
                },
            );
            if add_default {
                if let Some((var_name, loc, n_steps)) = first_time_var {
                    if let Some(lid) = self.ws.add_time_layer(&key, &var_name, loc, None) {
                        self.playback.reset_for_steps(n_steps);
                        self.request_global_range(&key, &var_name, &lid);
                        self.request_time_slice(&key, &var_name, 0);
                    }
                } else {
                    self.ws.add_default_mesh_layer_with_range(&key, z_range);
                }
            } else {
                // Workspace restore may reference face/edge derived layers.
                self.sync_non_node_layer_scalars(&key);
            }
            self.layout.push_recent(path.display().to_string());
            self.layout_dirty = true;
            if self.ws.sources.len() == 1 && add_default {
                // Defer fit until the canvas size for this frame is known (avoids fitting to
                // a stale/default window size on startup or after maximize/fullscreen).
                self.pending_fit = true;
                self.auto_fit = true;
            }
            self.needs_render = true;
            let msg = format!(
                "Loaded {short}: {faces} faces, {nodes} nodes, {tiles} tiles ({elapsed_ms:.0} ms)"
            );
            self.log.push(LogLevel::Info, msg.clone());
            self.toasts.push(LogLevel::Info, msg, None);
        }

        if let Some((
            key,
            path,
            points,
            stats,
            is_geographic,
            bounds,
            z_range,
            elapsed_ms,
            add_default,
        )) = points_done
        {
            let crs = stats.crs.clone();
            if let Err(msg) = check_crs_compatible(self.ws.workspace_crs.as_ref(), &crs) {
                self.show_error("CRS mismatch", &path.display().to_string(), &msg);
                return;
            }
            if self.ws.workspace_crs.is_none() && !matches!(crs, Crs::Unknown) {
                self.ws.workspace_crs = Some(crs.clone());
            }
            let short = path
                .file_name()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_else(|| key.clone());
            let n_points = points.len();
            self.canvas
                .insert_points(key.clone(), &points, is_geographic);
            self.ws.sources.insert(
                key.clone(),
                SourceEntry {
                    canonical_key: key.clone(),
                    path: path.clone(),
                    display_name: short.clone(),
                    crs,
                    load_ms: elapsed_ms,
                    data: SourceData::Points {
                        points,
                        stats: *stats,
                        is_geographic,
                        bounds,
                    },
                },
            );
            if add_default {
                if let Some(lid) = self.ws.add_default_points_layer_with_range(&key, z_range) {
                    self.ws.active_layer_id = Some(lid);
                }
            } else {
                // Workspace restore: tolerate older workspaces that referenced a .xyz source
                // with mesh_fill kind; treat it as a point cloud layer.
                for l in &mut self.ws.workspace.layers {
                    if l.source == key && l.kind == LayerKind::MeshFill {
                        l.kind = LayerKind::Points;
                        if l.scalar.is_none() {
                            l.scalar = Some("z".into());
                        }
                        if l.style.point_size <= 0.0 {
                            l.style.point_size = 2.5;
                        }
                    }
                    if l.source == key && l.kind == LayerKind::Points {
                        if l.scalar.is_none() {
                            l.scalar = Some("z".into());
                        }
                        if let Some((lo, hi)) = z_range
                            && l.style.range_min.is_none()
                            && l.style.range_max.is_none()
                        {
                            l.style.range_min = Some(lo);
                            l.style.range_max = Some(hi);
                        }
                    }
                }
            }
            self.layout.push_recent(path.display().to_string());
            self.layout_dirty = true;
            if self.ws.sources.len() == 1 && add_default {
                self.pending_fit = true;
                self.auto_fit = true;
            }
            self.needs_render = true;
            let msg = format!("Loaded {short}: {n_points} points ({elapsed_ms:.0} ms)");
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
        // Attach asynchronously built MeshQueryIndex instances AFTER the source was inserted
        // above (a QueryReady arriving before MeshDone is buffered in the channel and drained
        // on the next pass, so it is never lost).
        let mut attached_query = false;
        while let Ok(qr) = self.query_rx.try_recv() {
            if let Some(src) = self.ws.sources.get_mut(&qr.key)
                && let SourceData::Mesh { query, .. } = &mut src.data
            {
                *query = Some(qr.query);
                attached_query = true;
            }
        }
        if attached_query {
            ctx.request_repaint();
        }
        // If a mesh just finished loading, its background query index may arrive shortly;
        // schedule one follow-up poll while idle so picking/series works without user input.
        if self
            .ws
            .sources
            .values()
            .any(|s| matches!(&s.data, SourceData::Mesh { query: None, .. }))
        {
            ctx.request_repaint_after(Duration::from_millis(80));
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

    fn sync_non_node_layer_scalars(&mut self, source_key: &str) {
        let mut needed: Vec<String> = Vec::new();
        for l in &self.ws.workspace.layers {
            if l.source == source_key
                && let Some(s) = &l.scalar
                && matches!(s.as_str(), "area" | "face_area" | "edge_length" | "length")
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
        for l in &layers {
            if !l.visible {
                continue;
            }
            self.canvas.ensure_layer_uniforms(&l.id);
            match l.kind {
                LayerKind::Polyline => {
                    let idx = layers
                        .iter()
                        .filter(|x| x.kind == LayerKind::Polyline)
                        .position(|x| x.id == l.id)
                        .unwrap_or(0);
                    let rgba = d3d_core::color::polyline_color_rgba(&l.style, idx);
                    draws.push(ResolvedDraw::Polyline {
                        source_key: l.source.clone(),
                        layer_id: l.id.clone(),
                        color: [rgba[0], rgba[1], rgba[2], l.style.opacity.clamp(0.05, 1.0)],
                    });
                }
                LayerKind::Stations => {
                    draws.push(ResolvedDraw::Polyline {
                        source_key: l.source.clone(),
                        layer_id: l.id.clone(),
                        color: [0.16, 0.78, 1.0, l.style.opacity.clamp(0.05, 1.0)],
                    });
                }
                LayerKind::Points => {
                    let cm = Colormap::parse(&l.style.colormap).unwrap_or(Colormap::Bathymetry);
                    let style = ScalarStyle {
                        active: true,
                        domain: ScalarLocation::Node,
                        name: "z".into(),
                        units: "m".into(),
                        colormap: cm,
                        reverse: l.style.reverse,
                        stretch: l.style.stretch,
                        range_min: l.style.range_min.unwrap_or(-10.0),
                        range_max: l.style.range_max.unwrap_or(10.0),
                        clip: l.style.clip,
                        show_nan_swatch: l.style.show_nan_swatch,
                        nan_color: [0.33, 0.37, 0.41],
                        opacity: l.style.opacity.clamp(0.05, 1.0),
                    };
                    if active_id.as_deref() == Some(l.id.as_str()) {
                        active_style = Some(style.clone());
                    }
                    draws.push(ResolvedDraw::Points {
                        source_key: l.source.clone(),
                        layer_id: l.id.clone(),
                        style,
                        point_size: l.style.point_size.clamp(1.0, 16.0),
                    });
                }
                LayerKind::MeshFill | LayerKind::MeshEdges | LayerKind::MeshNodes => {
                    self.canvas.touch_mesh(&l.source);
                    let domain = self
                        .ws
                        .sources
                        .get(&l.source)
                        .and_then(|s| match &s.data {
                            SourceData::Mesh { map_summary, .. } => map_summary
                                .as_ref()
                                .as_ref()
                                .and_then(|ms| l.scalar.as_deref().and_then(|n| ms.variable(n)))
                                .and_then(|v| v.scalar_location()),
                            _ => None,
                        })
                        .unwrap_or(match l.scalar.as_deref() {
                            Some("area") => ScalarLocation::Face,
                            Some("edge_length") => ScalarLocation::Edge,
                            _ => ScalarLocation::Node,
                        });
                    let scalar_active = l.scalar.is_some();
                    let is_time_layer = l.time_axis.is_some();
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
                        clip: l.style.clip,
                        show_nan_swatch: l.style.show_nan_swatch,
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
                        // Explicit scalar-free grid geometry layers must show the whole mesh at
                        // overview zoom instead of dropping dense tiles via edge/node LOD.
                        force_edges: self.force_edges
                            || (l.kind == LayerKind::MeshEdges && l.scalar.is_none()),
                        force_nodes: l.kind == LayerKind::MeshNodes && l.scalar.is_none(),
                        use_preview: l.kind == LayerKind::MeshFill
                            && scalar_active
                            && domain == ScalarLocation::Node
                            && !is_time_layer,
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
            if let Some(m) = self.canvas.mesh_bounds(&l.source).or_else(|| {
                self.ws
                    .sources
                    .get(&l.source)
                    .and_then(|entry| entry.world_bounds())
            }) {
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
            self.auto_fit = true;
            self.fit_canvas_px = self.last_canvas_px;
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
                        .add_filter(
                            "Delft3D / XYZ / GeoJSON / Workspace",
                            &["nc", "xyz", "pli", "ldb", "geojson", "mdu", "json"],
                        )
                        .pick_files()
                    {
                        for p in paths {
                            self.enqueue_path(p);
                        }
                    }
                }
                ShellAction::OpenModelFolder => {
                    if let Some(dir) = rfd::FileDialog::new().pick_folder() {
                        self.load_model_folder(&dir);
                    }
                }
                ShellAction::OpenExportDialog => {
                    if let Some((_, _, axis, _, _)) = self.active_time_context() {
                        self.export_dialog.frame_in = self.playback.trim_in;
                        self.export_dialog.frame_out =
                            self.playback.trim_out.min(axis.len().saturating_sub(1));
                    }
                    if self.export_dialog.output_path.is_empty() {
                        let default_name = self.default_export_filename();
                        self.export_dialog.output_path = default_name;
                    }
                    if self.export_dialog.ffmpeg_ok.is_none() && self.ffmpeg_probe_rx.is_none() {
                        let (tx, rx) = mpsc::channel();
                        std::thread::spawn(move || {
                            let _ = tx.send(probe_ffmpeg());
                        });
                        self.ffmpeg_probe_rx = Some(rx);
                    }
                    self.export_dialog.open = true;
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
                        self.auto_fit = false;
                        self.view_hist_idx -= 1;
                        self.animate_to(self.view_history[self.view_hist_idx], 180);
                    }
                }
                ShellAction::HistoryForward => {
                    if self.view_hist_idx + 1 < self.view_history.len() {
                        self.auto_fit = false;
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
                ShellAction::MoveLayerRelative {
                    id,
                    target_id,
                    above,
                } => {
                    self.ws.snapshot();
                    if self.ws.move_layer_relative(&id, &target_id, above).is_ok() {
                        self.needs_render = true;
                    }
                }
                ShellAction::ZoomToLayer(id) => {
                    let src = self.ws.workspace.layer(&id).map(|l| l.source.clone());
                    // Prefer cached GPU bounds; fall back to CPU world bounds so hidden,
                    // polyline, derived-shared-mesh and LRU-evicted layers all zoom reliably.
                    let bounds = src.as_ref().and_then(|key| {
                        self.canvas.mesh_bounds(key).or_else(|| {
                            self.ws
                                .sources
                                .get(key)
                                .and_then(|entry| entry.world_bounds())
                        })
                    });
                    match bounds {
                        Some(b) => {
                            self.ws.active_layer_id = Some(id);
                            self.auto_fit = false;
                            let t = Camera2D::fit_bounds(
                                b,
                                self.last_canvas_px.0,
                                self.last_canvas_px.1,
                                0.05,
                            );
                            self.push_history(self.camera);
                            self.animate_to(t, 200);
                        }
                        None => {
                            let missing_source = src
                                .as_ref()
                                .is_some_and(|key| !self.ws.sources.contains_key(key));
                            let msg = if missing_source {
                                "Layer source is not loaded — use Locate… to relink it."
                            } else {
                                "Layer has no geometry bounds to zoom to."
                            };
                            self.toasts.push(LogLevel::Warn, msg, None);
                        }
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
                ShellAction::UnloadSource { source_key } => {
                    let display = self
                        .ws
                        .sources
                        .get(&source_key)
                        .map(|s| s.display_name.clone())
                        .or_else(|| {
                            Path::new(&source_key)
                                .file_name()
                                .map(|n| n.to_string_lossy().to_string())
                        })
                        .unwrap_or_else(|| source_key.clone());
                    if let Some(removed_ids) = self.ws.unload_source(&source_key) {
                        for id in &removed_ids {
                            self.canvas.remove_layer_uniforms(id);
                        }
                        self.canvas.remove_source(&source_key);
                        self.slice_cache.remove_source(&source_key);
                        self.slice_in_flight.retain(|(k, _, _)| k != &source_key);
                        if self
                            .selected_face
                            .as_ref()
                            .is_some_and(|s| s.source_key == source_key)
                        {
                            self.selected_face = None;
                        }
                        if self
                            .selected_point
                            .as_ref()
                            .is_some_and(|s| s.source_key == source_key)
                        {
                            self.selected_point = None;
                        }
                        if self
                            .point_series
                            .as_ref()
                            .is_some_and(|s| s.source_key == source_key)
                        {
                            self.point_series = None;
                        }
                        if self
                            .station_ui
                            .selected
                            .as_ref()
                            .is_some_and(|s| s.source_key == source_key)
                        {
                            self.station_ui.clear();
                            if self.layout.right_tab == crate::layout::RightTab::Station {
                                self.layout.right_tab = crate::layout::RightTab::Inspector;
                            }
                        }
                        if self.stats_in_flight.as_deref() == Some(source_key.as_str()) {
                            self.stats_rx = None;
                            self.stats_in_flight = None;
                        }
                        if self
                            .load_timing
                            .as_ref()
                            .is_some_and(|lt| lt.source_key == source_key)
                        {
                            self.load_timing = None;
                        }
                        if self.active_time_context().is_none() {
                            self.playback.playing = false;
                        }
                        self.hover_pick = None;
                        self.needs_render = true;
                        let n = removed_ids.len();
                        let msg = if n == 0 {
                            format!("Removed {display} from app (file on disk untouched)")
                        } else {
                            format!(
                                "Removed {display} from app: {n} layer(s) unloaded (file on disk untouched)"
                            )
                        };
                        self.log.push(LogLevel::Info, msg.clone());
                        self.toasts.push(LogLevel::Info, msg, None);
                    } else {
                        self.toasts.push(
                            LogLevel::Warn,
                            "Nothing to remove — source is not loaded.",
                            None,
                        );
                    }
                }
                ShellAction::SelectStationVar {
                    source_key,
                    station_index,
                    var_name,
                } => {
                    self.start_station_series(source_key, station_index, var_name);
                }
                ShellAction::ClearStationSelection => {
                    self.station_ui.clear();
                    self.needs_render = true;
                }
                ShellAction::TogglePlotWindow => {
                    self.plot_window.open = !self.plot_window.open;
                    ctx.request_repaint();
                }
                ShellAction::AddStationSeriesToPlot => self.add_station_series_to_plot(),
                ShellAction::AddPointSeriesToPlot => self.add_point_series_to_plot(),
                ShellAction::AddGridSeriesToPlot(req) => self.spawn_add_grid_series(req),
                ShellAction::AddDerivedLayer { source_key, scalar } => {
                    if self.ws.add_derived_layer(&source_key, &scalar).is_some() {
                        self.sync_layer_scalars(&source_key);
                        self.needs_render = true;
                    }
                }
                ShellAction::AddGridLayer { source_key, mode } => {
                    if self.ws.add_grid_layer(&source_key, &mode).is_some() {
                        self.needs_render = true;
                    }
                }
                ShellAction::AddTimeLayer {
                    source_key,
                    var_name,
                } => {
                    let info = self
                        .ws
                        .sources
                        .get(&source_key)
                        .and_then(|s| match &s.data {
                            SourceData::Mesh { map_summary, .. } => {
                                map_summary.as_ref().as_ref().and_then(|ms| {
                                    let nt = ms.time.as_ref()?.len();
                                    let v = ms.variable(&var_name)?;
                                    let loc = v.scalar_location()?;
                                    Some((loc, nt))
                                })
                            }
                            _ => None,
                        });
                    if let Some((loc, nt)) = info
                        && let Some(lid) = self.ws.add_time_layer(&source_key, &var_name, loc, None)
                    {
                        self.playback.reset_for_steps(nt);
                        self.request_global_range(&source_key, &var_name, &lid);
                        self.request_time_slice(&source_key, &var_name, 0);
                        self.needs_render = true;
                    }
                }
                ShellAction::LocateMissing(old) => {
                    if let Some(new_p) = rfd::FileDialog::new()
                        .add_filter("Delft3D / XYZ", &["nc", "xyz", "pli", "ldb", "geojson"])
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
                    self.auto_fit = false;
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
                ShellAction::ShowAbout => self.show_about = true,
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
                    let file = logging::log_dir().join("d3dview.log");
                    let p = file.display().to_string();
                    let opened = std::process::Command::new("xdg-open")
                        .arg(&file)
                        .stdin(std::process::Stdio::null())
                        .stdout(std::process::Stdio::null())
                        .stderr(std::process::Stdio::null())
                        .spawn()
                        .is_ok();
                    if opened {
                        self.toasts
                            .push(LogLevel::Info, format!("Opened log file: {p}"), None);
                    } else {
                        ctx.copy_text(p.clone());
                        self.toasts
                            .push(LogLevel::Info, format!("Log path copied: {p}"), None);
                    }
                }
                ShellAction::CloseErrorDialog => self.error_dialog = None,
                ShellAction::RequestRedraw => {
                    self.layout_dirty = true;
                    self.needs_render = true;
                }
            }
        }
    }

    fn desired_window_title(&self) -> String {
        let name = self
            .ws
            .workspace_path
            .as_ref()
            .and_then(|p| p.file_name())
            .map(|s| s.to_string_lossy().to_string())
            .or_else(|| {
                self.ws
                    .active_layer()
                    .map(|l| l.source.clone())
                    .or_else(|| self.ws.workspace.layers.last().map(|l| l.source.clone()))
                    .and_then(|src| self.ws.sources.get(&src).map(|s| s.display_name.clone()))
            });
        about::window_title(name.as_deref())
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
                clip: l.style.clip,
                show_nan_swatch: l.style.show_nan_swatch,
                opacity: l.style.opacity.clamp(0.05, 1.0),
                ..Default::default()
            };
            self.canvas.recolor_preview(&l.source, &st);
        }
    }

    fn save_layout_if_dirty(&mut self) {
        if self.screenshot.is_some() || !self.layout_dirty {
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

    fn station_hit_at(
        &self,
        lx: f64,
        ly: f64,
        vw: f64,
        vh: f64,
        radius_px: f64,
    ) -> Option<(String, usize)> {
        let mut best: Option<(f64, String, usize)> = None;
        for l in &self.ws.workspace.layers {
            if !l.visible || l.kind != LayerKind::Stations {
                continue;
            }
            let Some(src) = self.ws.sources.get(&l.source) else {
                continue;
            };
            let SourceData::Stations {
                points,
                is_geographic,
                ..
            } = &src.data
            else {
                continue;
            };
            for (i, p) in points.iter().enumerate() {
                if !p[0].is_finite() || !p[1].is_finite() {
                    continue;
                }
                let world = self.station_world_point(*p, *is_geographic);
                let s = self.camera.world_to_screen(world, vw, vh);
                let d = ((s[0] - lx).powi(2) + (s[1] - ly).powi(2)).sqrt();
                if d <= radius_px && best.as_ref().is_none_or(|(bd, _, _)| d < *bd) {
                    best = Some((d, l.source.clone(), i));
                }
            }
        }
        best.map(|(_, k, i)| (k, i))
    }

    fn point_hit_at(&self, lx: f64, ly: f64, vw: f64, vh: f64, ppp: f32) -> Option<SelectedPoint> {
        point_hit_in_layers(
            &self.camera,
            &self.ws.workspace.layers,
            &self.ws.sources,
            lx,
            ly,
            vw,
            vh,
            ppp,
        )
    }

    fn station_world_point(&self, p: [f64; 2], is_geographic: bool) -> [f64; 2] {
        if is_geographic
            && !self
                .ws
                .workspace_crs
                .as_ref()
                .is_some_and(|c| !c.is_geographic() && !matches!(c, Crs::Unknown))
        {
            web_mercator_xy(p[0].clamp(-180.0, 180.0), p[1].clamp(-85.0, 85.0))
        } else {
            p
        }
    }

    fn paint_station_markers(&self, painter: &egui::Painter, canvas_rect: egui::Rect, ppp: f32) {
        let has_station_layer = self
            .ws
            .workspace
            .layers
            .iter()
            .any(|l| l.visible && l.kind == LayerKind::Stations);
        if !has_station_layer {
            return;
        }
        let (vw, vh) = self.last_canvas_px;
        let painter = painter.with_clip_rect(canvas_rect);
        let selected = self
            .station_ui
            .selected
            .as_ref()
            .map(|s| (s.source_key.clone(), s.station_index));
        for l in &self.ws.workspace.layers {
            if !l.visible || l.kind != LayerKind::Stations {
                continue;
            }
            let Some(src) = self.ws.sources.get(&l.source) else {
                continue;
            };
            let SourceData::Stations {
                summary,
                points,
                is_geographic,
            } = &src.data
            else {
                continue;
            };
            let show_names = summary.stations.len() <= 40;
            let op = l.style.opacity.clamp(0.05, 1.0);
            let alpha = (op * 255.0) as u8;
            let base_r = (l.style.point_size * 0.9).clamp(2.5, 9.0);
            for (i, p) in points.iter().enumerate() {
                if !p[0].is_finite() || !p[1].is_finite() {
                    continue;
                }
                let world = self.station_world_point(*p, *is_geographic);
                let s = self.camera.world_to_screen(world, vw, vh);
                let pos = egui::pos2(
                    canvas_rect.left() + (s[0] / ppp as f64) as f32,
                    canvas_rect.top() + (s[1] / ppp as f64) as f32,
                );
                if !canvas_rect.expand(24.0).contains(pos) {
                    continue;
                }
                let is_sel = selected
                    .as_ref()
                    .is_some_and(|(k, si)| k == &l.source && *si == i);
                let r = if is_sel { base_r + 2.0 } else { base_r };
                painter.circle_filled(
                    pos,
                    r + 2.5,
                    egui::Color32::from_black_alpha((175.0 * op) as u8),
                );
                painter.circle_filled(
                    pos,
                    r,
                    if is_sel {
                        egui::Color32::from_rgba_unmultiplied(255, 205, 80, alpha)
                    } else {
                        egui::Color32::from_rgba_unmultiplied(40, 200, 255, alpha)
                    },
                );
                if is_sel {
                    painter.circle_stroke(
                        pos,
                        r + 4.5,
                        egui::Stroke::new(1.5, egui::Color32::from_rgb(255, 205, 80)),
                    );
                }
                if show_names || is_sel {
                    let name = summary
                        .stations
                        .get(i)
                        .map(|st| st.name.clone())
                        .unwrap_or_default();
                    if !name.is_empty() {
                        let text_pos = pos + egui::vec2(9.0, -9.0);
                        painter.text(
                            text_pos + egui::vec2(1.0, 1.0),
                            egui::Align2::LEFT_CENTER,
                            &name,
                            egui::FontId::proportional(11.0),
                            egui::Color32::from_black_alpha(210),
                        );
                        painter.text(
                            text_pos,
                            egui::Align2::LEFT_CENTER,
                            &name,
                            egui::FontId::proportional(11.0),
                            egui::Color32::from_white_alpha(240),
                        );
                    }
                }
            }
        }
    }

    fn paint_selected_point_marker(
        &self,
        painter: &egui::Painter,
        canvas_rect: egui::Rect,
        ppp: f32,
    ) {
        let Some(sp) = self.selected_point.as_ref() else {
            return;
        };
        if !self
            .ws
            .workspace
            .layers
            .iter()
            .any(|l| l.id == sp.layer_id && l.visible)
        {
            return;
        }
        let (vw, vh) = self.last_canvas_px;
        let s = self
            .camera
            .world_to_screen([sp.world[0], sp.world[1]], vw, vh);
        let pos = egui::pos2(
            canvas_rect.left() + (s[0] / ppp as f64) as f32,
            canvas_rect.top() + (s[1] / ppp as f64) as f32,
        );
        if !canvas_rect.expand(64.0).contains(pos) {
            return;
        }
        let painter = painter.with_clip_rect(canvas_rect);
        let amber = egui::Color32::from_rgb(255, 205, 80);
        painter.circle_stroke(pos, 8.0, egui::Stroke::new(2.5, amber));
        painter.circle_stroke(
            pos,
            10.5,
            egui::Stroke::new(1.0, egui::Color32::from_black_alpha(200)),
        );
        let coord = if sp.is_geographic {
            format!("{:.5}°, {:.5}°", sp.coord_x, sp.coord_y)
        } else {
            format!("{:.2}, {:.2}", sp.coord_x, sp.coord_y)
        };
        let label = format!("Point #{} · z = {:.2} m · {}", sp.index, sp.z, coord);
        let galley = painter.layout_no_wrap(
            label,
            egui::FontId::monospace(11.5),
            egui::Color32::from_white_alpha(245),
        );
        let size = galley.size() + egui::vec2(12.0, 6.0);
        let mut origin = pos + egui::vec2(14.0, -size.y - 6.0);
        origin.x = origin
            .x
            .min(canvas_rect.right() - size.x - 4.0)
            .max(canvas_rect.left() + 4.0);
        origin.y = origin.y.max(canvas_rect.top() + 4.0);
        let rect = egui::Rect::from_min_size(origin, size);
        painter.rect_filled(rect, 4.0, egui::Color32::from_black_alpha(220));
        painter.rect_stroke(
            rect,
            4.0,
            egui::Stroke::new(1.0, amber),
            egui::StrokeKind::Inside,
        );
        painter.galley(origin + egui::vec2(6.0, 3.0), galley, egui::Color32::WHITE);
    }

    fn start_station_series(&mut self, source_key: String, station_index: usize, var_name: String) {
        let Some(src) = self.ws.sources.get(&source_key) else {
            return;
        };
        let SourceData::Stations { summary, .. } = &src.data else {
            return;
        };
        let Some(var) = summary.station_var(&var_name).cloned() else {
            return;
        };
        let kind = if summary.station_variables.iter().any(|v| v.name == var_name) {
            StationSeriesKind::Station
        } else if summary.static_variables.iter().any(|v| v.name == var_name) {
            StationSeriesKind::Static
        } else {
            StationSeriesKind::Global
        };
        let axis = if kind == StationSeriesKind::Static {
            None
        } else {
            summary.time.clone()
        };
        let path = src.path.clone();
        let sk = source_key.clone();
        let vn = var_name.clone();
        self.station_ui.series = Some(StationSeriesState {
            source_key,
            station_index,
            var_name: var_name.clone(),
            long_name: var.long_name.clone(),
            units: var.units.clone(),
            kind,
            loading: true,
            error: None,
            values: Vec::new(),
            static_value: None,
            axis,
            range_in: 0,
            range_out: 0,
        });
        let tx = self.station_tx.clone();
        std::thread::spawn(move || {
            let result: Result<(Vec<f64>, Option<f64>), String> = match kind {
                StationSeriesKind::Station => read_station_series(&path, &vn, station_index)
                    .map(|v| (v, None))
                    .map_err(|e| e.to_string()),
                StationSeriesKind::Global => read_global_series(&path, &vn)
                    .map(|v| (v, None))
                    .map_err(|e| e.to_string()),
                StationSeriesKind::Static => read_station_static_values(&path, &vn)
                    .map_err(|e| e.to_string())
                    .and_then(|vals| {
                        vals.get(station_index)
                            .copied()
                            .map(|v| (Vec::new(), Some(v)))
                            .ok_or_else(|| "station index out of range".to_string())
                    }),
            };
            let _ = tx.send(StationSeriesReady {
                source_key: sk,
                station_index,
                var_name: vn,
                result,
            });
        });
    }

    fn open_grid_context_menu(&mut self, screen_pos: egui::Pos2, sel: &SelectedFace) {
        let mut request: Option<GridSeriesRequest> = None;
        let mut button_label: Option<String> = None;
        let mut note: Option<String> = None;
        if let Some((t_src, var_name, _axis, loc, _units)) = self.active_time_context() {
            if t_src == sel.source_key {
                if let Some(src) = self.ws.sources.get(&sel.source_key)
                    && let SourceData::Mesh { mesh, .. } = &src.data
                {
                    let face_id = sel.face_id as usize;
                    if face_id < mesh.face_count() {
                        let entity = match loc {
                            ScalarLocation::Face => Some((face_id, "face")),
                            ScalarLocation::Node => mesh
                                .face(face_id)
                                .first()
                                .copied()
                                .map(|nid| (nid as usize, "node")),
                            ScalarLocation::Edge => None,
                        };
                        if let Some((entity_id, loc_label)) = entity {
                            let c = mesh.face_centroid(face_id);
                            let coords_label = if mesh.crs.is_geographic() {
                                format!("{:.4}°E, {:.4}°N", c[0], c[1])
                            } else {
                                format!("{:.1}, {:.1}", c[0], c[1])
                            };
                            button_label = Some(format!(
                                "Add to plot: {var_name} · {loc_label} #{entity_id}"
                            ));
                            request = Some(GridSeriesRequest {
                                source_key: sel.source_key.clone(),
                                var_name,
                                entity_id,
                                location_label: loc_label.into(),
                                coords_label,
                            });
                        } else {
                            note = Some(
                                "Edge time series cannot be added from a clicked cell.".into(),
                            );
                        }
                    }
                }
            } else {
                let active_name = self
                    .ws
                    .sources
                    .get(&t_src)
                    .map(|s| s.display_name.clone())
                    .unwrap_or_else(|| t_src.clone());
                note = Some(format!(
                    "Click a cell on the active time-varying layer ({active_name}) to add its series."
                ));
            }
        } else {
            note = Some(
                "Open or select a time-varying *_map.nc layer to add grid-cell series.".into(),
            );
        }
        self.hover_pick = None;
        self.grid_menu = Some(GridContextMenuState {
            screen_pos,
            request,
            button_label,
            note,
            just_opened: true,
        });
    }

    fn show_grid_context_menu(
        &mut self,
        ctx: &egui::Context,
        palette: Palette,
        actions: &mut Vec<ShellAction>,
    ) {
        let Some((pos, request, button_label, note)) = self.grid_menu.as_ref().map(|m| {
            (
                m.screen_pos,
                m.request.clone(),
                m.button_label.clone(),
                m.note.clone(),
            )
        }) else {
            return;
        };
        let mut close = false;
        let area_resp = egui::Area::new(egui::Id::unique("grid_context_menu"))
            .fixed_pos(pos)
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                egui::Frame::NONE
                    .fill(palette.bg_elevated)
                    .stroke(egui::Stroke::new(1.0, palette.border_strong))
                    .corner_radius(egui::CornerRadius::same(5))
                    .inner_margin(egui::Margin::same(5))
                    .show(ui, |ui| {
                        ui.set_min_width(230.0);
                        if let (Some(req), Some(label)) = (request, button_label)
                            && ui.button(label).clicked()
                        {
                            actions.push(ShellAction::AddGridSeriesToPlot(req));
                            close = true;
                        }
                        if let Some(note) = note {
                            ui.label(
                                egui::RichText::new(note)
                                    .size(11.0)
                                    .color(palette.text_secondary),
                            );
                        }
                        if ui.button("Cancel").clicked() {
                            close = true;
                        }
                    });
            });
        let just_opened = self.grid_menu.as_ref().is_some_and(|m| m.just_opened);
        if let Some(m) = self.grid_menu.as_mut() {
            m.just_opened = false;
        }
        let clicked_outside = !just_opened
            && ctx.input(|i| i.pointer.primary_pressed() || i.pointer.secondary_pressed())
            && ctx
                .input(|i| i.pointer.interact_pos())
                .is_some_and(|p| !area_resp.response.rect.contains(p));
        if close || clicked_outside {
            self.grid_menu = None;
        }
    }

    fn add_comparison_series(
        &mut self,
        id: String,
        label: String,
        subtitle: String,
        units: String,
        mut axis: d3d_core::time::TimeAxis,
        mut values: Vec<f64>,
    ) {
        let n = values.len().min(axis.values_secs.len());
        if n == 0 {
            self.toasts.push(
                LogLevel::Warn,
                "Cannot add an empty time series to the comparison plot.",
                None,
            );
            return;
        }
        axis.values_secs.truncate(n);
        values.truncate(n);
        let duplicate = matches!(
            self.plot_window
                .add(id, label.clone(), subtitle, units, axis, values),
            AddSeriesResult::Duplicate
        );
        let msg = if duplicate {
            format!("{label} is already in the comparison plot")
        } else {
            format!("Added {label} to comparison plot")
        };
        if duplicate {
            self.toasts.push(LogLevel::Info, msg, None);
        } else {
            self.log.push(LogLevel::Info, msg.clone());
            self.toasts.push(LogLevel::Info, msg, None);
        }
    }

    fn add_station_series_to_plot(&mut self) {
        let Some(selected) = self.station_ui.selected.as_ref() else {
            return;
        };
        let Some(series) = self.station_ui.series.as_ref() else {
            return;
        };
        if series.kind == StationSeriesKind::Static
            || series.loading
            || series.error.is_some()
            || series.values.is_empty()
        {
            return;
        }
        let Some(axis) = series.axis.clone() else {
            return;
        };
        let display_name = self
            .ws
            .sources
            .get(&series.source_key)
            .map(|s| s.display_name.clone())
            .unwrap_or_else(|| "station history".into());
        let station_name = selected
            .summary
            .stations
            .get(selected.station_index)
            .map(|st| st.name.clone())
            .unwrap_or_else(|| format!("station {}", selected.station_index));
        let (id, label, subtitle) = if series.kind == StationSeriesKind::Global {
            (
                format!("station:{}:{}", series.source_key, series.var_name),
                format!("{} · model-wide", series.var_name),
                display_name,
            )
        } else {
            (
                format!(
                    "station:{}:{}:{}",
                    series.source_key, series.station_index, series.var_name
                ),
                format!("{} @ {}", series.var_name, station_name),
                format!("{display_name} · {station_name}"),
            )
        };
        let units = series.units.clone();
        let values = series.values.clone();
        self.add_comparison_series(id, label, subtitle, units, axis, values);
    }

    fn add_point_series_to_plot(&mut self) {
        let Some(ps) = self.point_series.as_ref() else {
            return;
        };
        if ps.loading || ps.error.is_some() || ps.values.is_empty() {
            return;
        }
        let Some((axis, display_name)) = self.ws.sources.get(&ps.source_key).and_then(|src| {
            let SourceData::Mesh { map_summary, .. } = &src.data else {
                return None;
            };
            let axis = map_summary.as_ref().as_ref()?.time.clone()?;
            Some((axis, src.display_name.clone()))
        }) else {
            return;
        };
        let id = format!("grid:{}:{}:{}", ps.source_key, ps.var_name, ps.entity_id);
        let label = format!("{} · {} #{}", ps.var_name, ps.location_label, ps.entity_id);
        let subtitle = format!("{display_name} · {}", ps.coords_label);
        let units = ps.units.clone();
        let values = ps.values.clone();
        self.add_comparison_series(id, label, subtitle, units, axis, values);
    }

    fn spawn_add_grid_series(&mut self, req: GridSeriesRequest) {
        let Some(path) = self
            .ws
            .sources
            .get(&req.source_key)
            .map(|src| src.path.clone())
        else {
            self.toasts.push(
                LogLevel::Warn,
                "Cannot add grid series: source file is no longer loaded.",
                None,
            );
            return;
        };
        let tx = self.plot_series_tx.clone();
        let vn = req.var_name.clone();
        std::thread::spawn(move || {
            let result = read_map_var_series(&path, &vn, req.entity_id).map_err(|e| e.to_string());
            let _ = tx.send(PlotSeriesReady {
                request: req,
                result,
            });
        });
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
        let (vw, vh) = self
            .bench
            .as_ref()
            .and_then(|b| b.forced_canvas)
            .map(|(w, h)| (w as f64, h as f64))
            .unwrap_or_else(|| {
                (
                    (canvas_rect.width() * ppp).max(1.0) as f64,
                    (canvas_rect.height() * ppp).max(1.0) as f64,
                )
            });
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

        // Click a station point first (station layers overlay any mesh), otherwise pick a face.
        if resp.clicked()
            && let Some(pos) = resp.interact_pointer_pos()
        {
            let lx_f = ((pos.x - canvas_rect.left()) * ppp).max(0.0) as f64;
            let ly_f = ((pos.y - canvas_rect.top()) * ppp).max(0.0) as f64;
            let lx = lx_f.round() as u32;
            let ly = ly_f.round() as u32;
            if let Some((s_key, s_idx)) = self.station_hit_at(lx_f, ly_f, vw, vh, 12.0 * ppp as f64)
            {
                let summary = self.ws.sources.get(&s_key).and_then(|src| match &src.data {
                    SourceData::Stations { summary, .. } => Some((**summary).clone()),
                    _ => None,
                });
                if let Some(summary) = summary {
                    self.station_ui.select(s_key, s_idx, summary);
                    self.selected_face = None;
                    self.selected_point = None;
                    if let Some(prev) = self.saved_panels.take() {
                        self.layout.show_left = prev.show_left;
                        self.layout.show_log = prev.show_log;
                        self.canvas_only_chip_until = None;
                    }
                    self.layout.show_right = true;
                    self.layout.right_tab = crate::layout::RightTab::Station;
                    self.layout_dirty = true;
                    self.needs_render = true;
                }
            } else if let Some(sp) = self.point_hit_at(lx_f, ly_f, vw, vh, ppp) {
                let msg = if sp.is_geographic {
                    format!(
                        "Point #{} · {} · z = {:.2} m · ({:.5}°, {:.5}°)",
                        sp.index, sp.layer_name, sp.z, sp.coord_x, sp.coord_y
                    )
                } else {
                    format!(
                        "Point #{} · {} · z = {:.2} m · ({:.2}, {:.2})",
                        sp.index, sp.layer_name, sp.z, sp.coord_x, sp.coord_y
                    )
                };
                self.ws.active_layer_id = Some(sp.layer_id.clone());
                self.selected_face = None;
                self.selected_point = Some(sp);
                self.layout.right_tab = crate::layout::RightTab::Inspector;
                self.layout_dirty = true;
                self.log.push(LogLevel::Info, msg.clone());
                self.toasts.push(LogLevel::Info, msg, None);
                self.needs_render = true;
            } else if let Some((_, sel)) = self.pick_at(lx, ly, vw as u32, vh as u32, pos) {
                let s_key = sel.source_key.clone();
                let s_face = sel.face_id as usize;
                self.selected_face = Some(sel);
                self.selected_point = None;
                self.playback.has_focus = true;
                self.spawn_point_series_for_face(&s_key, s_face);
                self.needs_render = true;
            }
        }
        // Right-click on a map cell: context menu with "Add to plot" for time-varying grids.
        if resp.secondary_clicked()
            && let Some(pos) = resp.interact_pointer_pos()
        {
            let lx = ((pos.x - canvas_rect.left()) * ppp).round().max(0.0) as u32;
            let ly = ((pos.y - canvas_rect.top()) * ppp).round().max(0.0) as u32;
            if let Some((_tip, sel)) = self.pick_at(lx, ly, vw as u32, vh as u32, pos) {
                self.open_grid_context_menu(pos, &sel);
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
                    self.auto_fit = false;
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
                self.auto_fit = false;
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
                    self.auto_fit = false;
                    self.cam_anim = None;
                    self.camera = self.camera.zoomed_at_cursor(cursor, vw, vh, pinch as f64);
                    self.needs_render = true;
                } else if scroll.y.abs() > 0.01 {
                    self.auto_fit = false;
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
        if self.grid_menu.is_some() {
            self.hover_pick = None;
            return;
        }
        // Scripted benchmarks own the picking ring (tick_bench submits/polls its own picks).
        if self.bench.is_some() {
            return;
        }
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
            if self
                .canvas
                .oldest_pending_pick_age()
                .is_some_and(|age| age < Duration::from_millis(250))
            {
                ctx.request_repaint_after(Duration::from_millis(16));
            }
        }

        // Debounce hover submit so rapid mouse movement does zero wasted GPU passes.
        if !self.canvas.all_uploaded() {
            return;
        }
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
                        ctx.request_repaint_after(Duration::from_millis(16));
                    }
                    d3d_render::PickSubmit::NoTileHit => {
                        // Immediate BVH miss — nothing to read back.
                        self.hover_submitted_token = Some(self.hover_pick_token);
                        self.hover_pick = None;
                    }
                    d3d_render::PickSubmit::RingBusy => {
                        // Back off cleanly and avoid spinning if a readback is stalled.
                        if self
                            .canvas
                            .oldest_pending_pick_age()
                            .is_some_and(|age| age < Duration::from_millis(250))
                        {
                            ctx.request_repaint_after(Duration::from_millis(33));
                        }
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

fn fnv1a64_hex(data: &[u8]) -> String {
    let mut h: u64 = 0xcbf29ce484222325;
    for &b in data {
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    format!("{h:016x}")
}

fn save_screenshot_image(path: &Path, image: &egui::ColorImage) -> Result<ShotSaved, String> {
    let [w, h] = image.resolution();
    if w == 0 || h == 0 {
        return Err("captured screenshot has zero size".into());
    }
    let mut rgba = Vec::with_capacity(w * h * 4);
    for p in image.pixels() {
        let [r, g, b, a] = p.to_srgba_unmultiplied();
        rgba.extend_from_slice(&[r, g, b, a]);
    }
    let png = d3d_render::write_png(w as u32, h as u32, &rgba)
        .map_err(|e| format!("PNG encode failed: {e}"))?;
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("failed to create {}: {e}", parent.display()))?;
    }
    std::fs::write(path, &png).map_err(|e| format!("failed to write {}: {e}", path.display()))?;
    Ok(ShotSaved {
        width: w as u32,
        height: h as u32,
        png_bytes: png.len() as u64,
        pixel_hash: fnv1a64_hex(&rgba),
    })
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
        self.poll_phase2_channels(&ctx);
        self.ensure_stats_for_active(&ctx);

        // Use a larger upload budget during solo initial load (no existing mesh being panned)
        // so small grids like v4 finish in 1 frame even under throttled compositor callbacks;
        // stay strictly at 3 ms when a second grid loads concurrently.
        let upload_budget = if self.ws.sources.len() <= 1 && !self.canvas.all_uploaded() {
            Duration::from_millis(24)
        } else {
            Duration::from_millis(3)
        };
        let (up, more_uploads) = self.canvas.pump_uploads(upload_budget);
        if up > 0 {
            self.needs_render = true;
            if let Some(lt) = &mut self.load_timing {
                if lt.first_upload_ms.is_none() {
                    lt.first_upload_ms = Some(lt.upload_started.elapsed().as_secs_f64() * 1000.0);
                }
                if self.canvas.is_mesh_uploaded(&lt.source_key) && lt.total_upload_ms.is_none() {
                    let total_up = lt.upload_started.elapsed().as_secs_f64() * 1000.0;
                    lt.total_upload_ms = Some(total_up);
                    let first_up = lt.first_upload_ms.unwrap_or(total_up);
                    eprintln!(
                        "load_timing: file={} meta_ms={:.1} read_ms={:.1} tiles_ms={:.1} first_upload_ms={:.1} total_upload_ms={:.1} upload_done_ms={:.1} tiles={}",
                        lt.file,
                        lt.meta_ms,
                        lt.read_ms,
                        lt.tiles_ms,
                        first_up,
                        total_up,
                        self.app_start.elapsed().as_secs_f64() * 1000.0,
                        lt.tiles
                    );
                }
            }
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
        let want_title = self.desired_window_title();
        if want_title != self.window_title {
            self.window_title = want_title.clone();
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(want_title));
        }

        let (dropped, drag_hovering) =
            ctx.input(|i| (i.raw.dropped_files.clone(), !i.raw.hovered_files.is_empty()));
        for f in dropped {
            self.enqueue_path(f.path().to_path_buf());
        }

        let typing = ctx.egui_wants_keyboard_input();
        let any_modal = self.show_help || self.show_about || self.error_dialog.is_some();
        let mut actions = Vec::new();
        ctx.input(|i| {
            if i.key_pressed(egui::Key::F1) {
                actions.push(ShellAction::ToggleHelp);
            }
            if !typing && i.key_pressed(egui::Key::Questionmark) {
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
                } else if self.show_about {
                    self.show_about = false;
                } else if self.show_help {
                    actions.push(ShellAction::ToggleHelp);
                } else if self.colorbar_edit_open {
                    self.colorbar_edit_open = false;
                } else if self.grid_menu.is_some() {
                    self.grid_menu = None;
                } else if self.zoom_box_mode {
                    actions.push(ShellAction::ZoomBoxToggle);
                } else if self.selected_point.is_some() {
                    self.selected_point = None;
                    self.needs_render = true;
                } else if self.selected_face.is_some() {
                    self.selected_face = None;
                    self.needs_render = true;
                } else if self.station_ui.selected.is_some() {
                    self.station_ui.clear();
                    self.needs_render = true;
                } else if self.active_load.is_some() {
                    actions.push(ShellAction::CancelLoad);
                }
            }
            if !typing && !any_modal {
                if self.active_time_context().is_some() && self.playback.has_focus {
                    if i.key_pressed(egui::Key::Space) && !i.modifiers.any() {
                        self.playback.playing = !self.playback.playing;
                        self.playback_last_tick = Some(Instant::now());
                    }
                    if i.key_pressed(egui::Key::ArrowLeft)
                        && !i.modifiers.alt
                        && !i.modifiers.command
                    {
                        self.playback.step(-1);
                        self.apply_playback_slice();
                    }
                    if i.key_pressed(egui::Key::ArrowRight)
                        && !i.modifiers.alt
                        && !i.modifiers.command
                    {
                        self.playback.step(1);
                        self.apply_playback_slice();
                    }
                    if i.key_pressed(egui::Key::Home) {
                        self.playback.jump_start();
                        self.apply_playback_slice();
                    }
                    if i.key_pressed(egui::Key::End) {
                        self.playback.jump_end();
                        self.apply_playback_slice();
                    }
                    if i.key_pressed(egui::Key::L) && i.modifiers.shift && !i.modifiers.command {
                        self.playback.loop_mode = self.playback.loop_mode.cycle();
                    }
                }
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

        let time_ctx = self.active_time_context();
        let cur_t_idx = self.playback.current_idx();
        let n_t_steps = time_ctx.as_ref().map(|t| t.2.len()).unwrap_or(0);
        if !canvas_only {
            show_toolbar(
                ui,
                palette,
                &mut self.layout,
                self.zoom_box_mode,
                self.ws.can_undo(),
                self.ws.can_redo(),
                self.plot_window.open,
                self.plot_window.series.len(),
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
                        SourceData::Points { .. } => (true, None, Some(s.load_ms)),
                        SourceData::Polyline { .. }
                        | SourceData::Overlay { .. }
                        | SourceData::Stations { .. } => (false, None, Some(s.load_ms)),
                    })
                    .unwrap_or((false, None, None));
                let stats_loading =
                    self.stats_in_flight.is_some() && self.stats_in_flight == active_src;
                let selected_point_text = self.selected_point.as_ref().map(|sp| {
                    if sp.is_geographic {
                        format!(
                            "Point #{} · z = {:.2} m\n({:.5}°, {:.5}°)",
                            sp.index, sp.z, sp.coord_x, sp.coord_y
                        )
                    } else {
                        format!(
                            "Point #{} · z = {:.2} m\n({:.2}, {:.2})",
                            sp.index, sp.z, sp.coord_x, sp.coord_y
                        )
                    }
                });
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
                    self.point_series.as_ref(),
                    &mut self.station_ui,
                    cur_t_idx,
                    n_t_steps,
                    selected_point_text.as_deref(),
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
            if let Some((src_key, var_name, axis, _, units)) = &time_ctx {
                let flags = self.slice_cache.cached_flags(src_key, var_name, axis.len());
                let lbl = if units.is_empty() {
                    var_name.clone()
                } else {
                    format!("{var_name} ({units})")
                };
                let mut tb_actions = Vec::new();
                show_time_bar(
                    ui,
                    palette,
                    axis,
                    &mut self.playback,
                    &flags,
                    &lbl,
                    &mut tb_actions,
                );
                self.handle_time_bar_actions(tb_actions, &mut actions);
            }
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
                let (w, h) = self
                    .bench
                    .as_ref()
                    .and_then(|b| b.forced_canvas)
                    .unwrap_or_else(|| {
                        (
                            ((avail.x * ppp).round() as u32).max(1),
                            ((avail.y * ppp).round() as u32).max(1),
                        )
                    });
                self.last_canvas_px = (w as f64, h as f64);
                if self.canvas.ensure_target(w, h, use_msaa4) {
                    self.needs_render = true;
                }
                if self
                    .bench
                    .as_ref()
                    .is_some_and(|b| !b.done && b.scenario != BenchScenario::Idle && b.setup_done)
                {
                    self.needs_render = true;
                }
                let img = ui.add(
                    egui::Image::new(egui::load::SizedTexture::new(self.canvas.texture_id, avail))
                        .fit_to_exact_size(avail)
                        .sense(egui::Sense::click_and_drag()),
                );
                self.paint_station_markers(ui.painter(), canvas_rect, ppp);
                self.paint_selected_point_marker(ui.painter(), canvas_rect, ppp);
                canvas_resp = Some(img);
            });

        // Apply pending / automatic workspace fits with this frame's actual canvas size.
        // Auto-fit stays active through window/panel resizing until the user pans/zooms.
        let fit_idle = self.active_load.is_none() && self.load_queue.is_empty();
        if fit_idle && (self.pending_fit || self.auto_fit) {
            let size_changed = (self.last_canvas_px.0 - self.fit_canvas_px.0).abs() > 0.5
                || (self.last_canvas_px.1 - self.fit_canvas_px.1).abs() > 0.5;
            if self.pending_fit || size_changed {
                if let Some(b) = self.workspace_bounds() {
                    let fit =
                        Camera2D::fit_bounds(b, self.last_canvas_px.0, self.last_canvas_px.1, 0.05);
                    self.camera = fit;
                    self.cam_anim = None;
                    if self.pending_fit {
                        self.view_history.clear();
                        self.view_history.push(fit);
                        self.view_hist_idx = 0;
                    } else if self.view_history.is_empty() {
                        self.view_history.push(fit);
                        self.view_hist_idx = 0;
                    } else if self.view_hist_idx == self.view_history.len().saturating_sub(1)
                        && let Some(top) = self.view_history.last_mut()
                    {
                        *top = fit;
                    }
                    self.fit_canvas_px = self.last_canvas_px;
                    self.needs_render = true;
                }
                if self.pending_fit {
                    self.pending_fit = false;
                }
            }
        }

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
                    l.visible
                        && !matches!(
                            l.kind,
                            LayerKind::Polyline | LayerKind::Stations | LayerKind::Points
                        )
                        && !self.canvas.has_mesh(&l.source)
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
            let t_render = Instant::now();
            self.canvas.render_layers(
                palette,
                &self.camera,
                quality,
                &overlays,
                active_style.as_ref(),
                hl,
                &draw_list,
            );
            let render_ms = t_render.elapsed().as_secs_f64() * 1000.0;
            if let Some(b) = &mut self.bench
                && b.setup_done
                && b.warmup_left == 0
                && !b.done
            {
                b.offscreen_render_ms.push(render_ms);
            }
            if let Some(lt) = &mut self.load_timing
                && !lt.first_frame_logged
                && self.canvas.has_mesh(&lt.source_key)
            {
                // First interactive frame renders immediately using the pre-colored preview raster.
                let first_frame_ms = self.app_start.elapsed().as_secs_f64() * 1000.0;
                let total_up = lt.total_upload_ms.unwrap_or(0.0);
                let first_up = lt.first_upload_ms.unwrap_or(0.0);
                eprintln!(
                    "load_timing: file={} meta_ms={:.1} read_ms={:.1} tiles_ms={:.1} first_upload_ms={:.1} total_upload_ms={:.1} first_frame_ms={:.1} tiles={}",
                    lt.file,
                    lt.meta_ms,
                    lt.read_ms,
                    lt.tiles_ms,
                    first_up,
                    total_up,
                    first_frame_ms,
                    lt.tiles
                );
                lt.first_frame_logged = true;
            }
            self.needs_render = false;
        }

        if !self.startup_logged {
            eprintln!(
                "startup_ms={:.1}",
                self.app_start.elapsed().as_secs_f64() * 1000.0
            );
            self.startup_logged = true;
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
        if self.grid_menu.is_none()
            && let Some(hp) = &self.hover_pick
        {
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

        // Scripted screenshots capture a clean UI: skip transient toasts/hover noise.
        if self.screenshot.is_none() {
            let hovered_toast = show_toasts(&ctx, palette, &self.toasts, &mut actions);
            if let Some(wake) = self.toasts.tick(hovered_toast) {
                ctx.request_repaint_after(wake);
            }
        }

        if let Some(dialog) = &self.error_dialog {
            show_error_dialog(&ctx, palette, dialog, &mut actions);
        }
        if self.show_help {
            show_shortcut_sheet(&ctx, palette, &mut self.show_help);
        }
        if self.show_about {
            about::show_about_dialog(&ctx, palette, &mut self.show_about, &self.report);
        }
        let canvas_sz = (
            self.last_canvas_px.0.max(2.0) as u32,
            self.last_canvas_px.1.max(2.0) as u32,
        );
        if let Some(exp_act) = show_export_dialog(
            &ctx,
            palette,
            &mut self.export_dialog,
            n_t_steps.max(1),
            canvas_sz,
        ) {
            self.handle_export_action(exp_act, palette);
        }

        self.show_grid_context_menu(&ctx, palette, &mut actions);
        self.handle_actions(&ctx, palette, quality, actions);
        let plot_actions = show_comparison_window(&ctx, palette, &mut self.plot_window);
        if plot_actions.export_png {
            self.export_comparison_png(palette);
        }
        self.save_layout_if_dirty();

        // Scripted M5 benchmark / idle smoke drivers.
        let ui_exec_ms = frame_start.elapsed().as_secs_f64() * 1000.0;
        self.tick_bench(&ctx, frame_start, ui_exec_ms);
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
        self.tick_screenshot(&ctx);
    }

    fn on_exit(&mut self) {
        self.save_layout_if_dirty();
    }
}

impl D3dApp {
    fn tick_screenshot(&mut self, ctx: &egui::Context) {
        let ready = self.active_load.is_none()
            && self.load_queue.is_empty()
            && self.canvas.all_uploaded()
            && self.stats_in_flight.is_none()
            && !self.needs_render;
        let adapter_name = self.report.name.clone();
        let adapter_backend = self.report.backend.clone();
        let adapter_device_type = self.report.device_type.clone();
        let Some(shot) = self.screenshot.as_mut() else {
            return;
        };
        if shot.done {
            return;
        }
        let now = Instant::now();
        if shot.requested {
            let Some(rx) = shot.rx.as_ref() else {
                shot.outcome
                    .set(Err("screenshot result channel missing".into()));
                shot.done = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                return;
            };
            match rx.try_recv() {
                Ok(Ok(saved)) => {
                    eprintln!(
                        "screenshot: saved {} ({}x{}, {} bytes, pixel_hash {})",
                        shot.options.path.display(),
                        saved.width,
                        saved.height,
                        saved.png_bytes,
                        saved.pixel_hash
                    );
                    shot.outcome.set(Ok(ScreenshotInfo {
                        width: saved.width,
                        height: saved.height,
                        png_bytes: saved.png_bytes,
                        pixel_hash: saved.pixel_hash,
                        adapter_name,
                        adapter_backend,
                        adapter_device_type,
                    }));
                    shot.done = true;
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
                Ok(Err(e)) => {
                    eprintln!("screenshot: failed: {e}");
                    shot.outcome.set(Err(e));
                    shot.done = true;
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
                Err(mpsc::TryRecvError::Empty) => {
                    if now.duration_since(shot.started) >= shot.options.timeout {
                        let msg = format!(
                            "screenshot timed out after {:.1}s waiting for GPU readback",
                            shot.options.timeout.as_secs_f32()
                        );
                        eprintln!("screenshot: {msg}");
                        shot.outcome.set(Err(msg));
                        shot.done = true;
                        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    } else {
                        ctx.request_repaint_after(Duration::from_millis(20));
                    }
                }
                Err(mpsc::TryRecvError::Disconnected) => {
                    let msg = "screenshot capture callback ended without a result".to_string();
                    eprintln!("screenshot: {msg}");
                    shot.outcome.set(Err(msg));
                    shot.done = true;
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
            }
            return;
        }
        if now.duration_since(shot.started) >= shot.options.timeout {
            let msg = format!(
                "screenshot timed out after {:.1}s waiting for load/upload/first render",
                shot.options.timeout.as_secs_f32()
            );
            eprintln!("screenshot: {msg}");
            shot.outcome.set(Err(msg));
            shot.done = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            return;
        }
        if !ready {
            ctx.request_repaint_after(Duration::from_millis(50));
            return;
        }
        let ready_since = *shot.ready_since.get_or_insert(now);
        let delay = shot.options.delay;
        let elapsed = now.duration_since(ready_since);
        if elapsed < delay {
            ctx.request_repaint_after(delay - elapsed);
            return;
        }
        let (tx, rx) = mpsc::channel();
        shot.rx = Some(rx);
        shot.requested = true;
        let path = shot.options.path.clone();
        let callback_ctx = ctx.clone();
        ctx.request_screenshot(move |image| {
            let res = save_screenshot_image(&path, &image);
            let _ = tx.send(res);
            callback_ctx.request_repaint();
        });
        ctx.request_repaint();
    }

    fn tick_bench(&mut self, ctx: &egui::Context, frame_start: Instant, ui_exec_ms: f64) {
        let Some(mut b) = self.bench.take() else {
            return;
        };
        if b.done {
            self.bench = Some(b);
            return;
        }
        // Wait until any initial CLI mesh load + GPU upload completes.
        let has_primary = !self.ws.sources.is_empty();
        let ready = if has_primary {
            self.active_load.is_none() && self.load_queue.is_empty() && self.canvas.all_uploaded()
        } else {
            // Allow triangle-less bench if user passed no files.
            self.active_load.is_none() && self.load_queue.is_empty()
        };
        if !b.setup_done {
            if !ready {
                ctx.request_repaint();
                self.bench = Some(b);
                return;
            }
            if b.scenario == BenchScenario::Layers5
                && let Some(src_key) = self
                    .ws
                    .sources
                    .iter()
                    .find(|(_, s)| matches!(s.data, SourceData::Mesh { .. }))
                    .map(|(k, _)| k.clone())
            {
                let _ = self.ws.add_derived_layer(&src_key, "area");
                let _ = self.ws.add_derived_layer(&src_key, "edge_length");
                let _ = self.ws.add_derived_layer(&src_key, "z");
                while self.ws.workspace.layers.len() < 5 {
                    let Some(first_id) = self.ws.workspace.layers.first().map(|l| l.id.clone())
                    else {
                        break;
                    };
                    if self.ws.duplicate_layer(&first_id).is_none() {
                        break;
                    }
                }
                self.sync_layer_scalars(&src_key);
                self.needs_render = true;
            }
            if b.scenario == BenchScenario::AbToggle
                && let Some(p2) = b.second_path.clone()
            {
                let key2 = canonical_key(&p2);
                if !self.ws.sources.contains_key(&key2) {
                    if self.active_load.is_none() && self.load_queue.is_empty() {
                        self.enqueue_path(p2);
                    }
                    ctx.request_repaint();
                    self.bench = Some(b);
                    return;
                }
            }
            if b.scenario == BenchScenario::Pick
                && let Some(src_key) = self
                    .ws
                    .sources
                    .iter()
                    .find(|(_, s)| matches!(s.data, SourceData::Mesh { .. }))
                    .map(|(k, _)| k.clone())
            {
                b.pick_targets = self.canvas.tile_origins(&src_key, 256);
            }
            b.base_cam = Some(self.camera);
            b.setup_done = true;
            ctx.request_repaint();
            self.bench = Some(b);
            return;
        }

        if b.warmup_left > 0 {
            b.warmup_left -= 1;
            if b.scenario != BenchScenario::Idle {
                self.needs_render = true;
                ctx.request_repaint();
            } else {
                ctx.request_repaint_after(Duration::from_millis(50));
            }
            self.bench = Some(b);
            return;
        }

        if b.idle_baseline_renders.is_none() && b.scenario == BenchScenario::Idle {
            b.idle_baseline_renders = Some(self.canvas.offscreen_renders);
        }

        // Kick off 2nd grid load right when measurement begins for upload_while_pan.
        if b.scenario == BenchScenario::UploadWhilePan
            && b.frame_times_ms.is_empty()
            && let Some(p2) = b.second_path.clone()
        {
            b.second_key = Some(canonical_key(&p2));
            self.enqueue_path(p2);
        }
        if b.scenario == BenchScenario::UploadWhilePan
            && b.second_upload_done_at.is_none()
            && let Some(k2) = b.second_key.as_deref()
            && self.ws.sources.contains_key(k2)
            && self.canvas.is_mesh_uploaded(k2)
        {
            b.second_upload_done_at = Some(b.frame_times_ms.len());
        }

        if let Some(prev) = b.last_frame_start {
            b.frame_times_ms
                .push(frame_start.duration_since(prev).as_secs_f64() * 1000.0);
            b.ui_block_ms.push(ui_exec_ms);
        }
        b.last_frame_start = Some(frame_start);

        let fi = b.frame_times_ms.len();
        let base_cam = b.base_cam.unwrap_or(self.camera);
        match b.scenario {
            BenchScenario::Fit => {
                self.needs_render = true;
            }
            BenchScenario::Pan | BenchScenario::UploadWhilePan | BenchScenario::Layers5 => {
                let t = fi as f64 * 0.12;
                let span_m = 40.0 / base_cam.pixels_per_meter.max(1e-6);
                self.camera = Camera2D {
                    center_x: base_cam.center_x + t.sin() * span_m,
                    center_y: base_cam.center_y + (t * 0.7).cos() * span_m,
                    pixels_per_meter: base_cam.pixels_per_meter,
                };
                self.needs_render = true;
            }
            BenchScenario::Zoom => {
                let t = fi as f64 * 0.15;
                let scale = (t.sin() * 1.4).exp();
                self.camera = Camera2D {
                    center_x: base_cam.center_x,
                    center_y: base_cam.center_y,
                    pixels_per_meter: (base_cam.pixels_per_meter * scale)
                        .clamp(Camera2D::MIN_PPM, Camera2D::MAX_PPM),
                };
                self.needs_render = true;
            }
            BenchScenario::Pick => {
                // Poll any in-flight async hover pick and record end-to-end latency.
                if self.canvas.has_pending_pick() {
                    let results = self.canvas.poll_picks();
                    if let Some((tok, started)) = b.pick_pending_since
                        && results.iter().any(|r| r.token == tok)
                    {
                        b.pick_times_ms
                            .push(started.elapsed().as_secs_f64() * 1000.0);
                        b.pick_pending_since = None;
                    }
                }
                if b.pick_pending_since.is_none() {
                    let vis = self.visible_pick_layers();
                    if !vis.gpu.is_empty() {
                        let vw = self.last_canvas_px.0.max(1.0) as u32;
                        let vh = self.last_canvas_px.1.max(1.0) as u32;
                        let px = if !b.pick_targets.is_empty() {
                            let world = b.pick_targets[fi % b.pick_targets.len()];
                            let sc = self.camera.world_to_screen(world, vw as f64, vh as f64);
                            (
                                (sc[0].round() as i32).clamp(1, vw as i32 - 2) as u32,
                                (sc[1].round() as i32).clamp(1, vh as i32 - 2) as u32,
                            )
                        } else {
                            let fx = ((fi as f64 * 0.37).sin() * 0.25 + 0.5).clamp(0.1, 0.9);
                            let fy = ((fi as f64 * 0.53).cos() * 0.25 + 0.5).clamp(0.1, 0.9);
                            ((vw as f64 * fx) as u32, (vh as f64 * fy) as u32)
                        };
                        let tok = b.next_pick_token;
                        b.next_pick_token += 1;
                        let t_sub = Instant::now();
                        if self
                            .canvas
                            .submit_pick(&self.camera, (vw, vh), px, &vis.gpu, tok)
                            == d3d_render::PickSubmit::Submitted
                        {
                            b.pick_pending_since = Some((tok, t_sub));
                        }
                    }
                }
                let t = fi as f64 * 0.1;
                let span_m = 15.0 / base_cam.pixels_per_meter.max(1e-6);
                self.camera = Camera2D {
                    center_x: base_cam.center_x + t.sin() * span_m,
                    center_y: base_cam.center_y + t.cos() * span_m,
                    pixels_per_meter: base_cam.pixels_per_meter,
                };
                self.needs_render = true;
            }
            BenchScenario::AbToggle => {
                if fi > 0 && fi.is_multiple_of(15) && !self.ws.workspace.layers.is_empty() {
                    let idx = (fi / 15) % self.ws.workspace.layers.len();
                    let next = !self.ws.workspace.layers[idx].visible;
                    self.ws.workspace.layers[idx].visible = next;
                }
                self.needs_render = true;
            }
            BenchScenario::Idle => {
                // Deliberately do NOT touch camera or set needs_render!
            }
        }

        let should_finish = if b.scenario == BenchScenario::UploadWhilePan && b.second_key.is_some()
        {
            let frames_now = b.frame_times_ms.len() as u32;
            let done_plus_tail = b
                .second_upload_done_at
                .is_some_and(|at| b.frame_times_ms.len() >= at + 20);
            (frames_now >= b.target_frames && done_plus_tail)
                || frames_now >= b.target_frames + 1200
        } else {
            b.frame_times_ms.len() as u32 >= b.target_frames
        };
        if should_finish {
            let mut ft = b.frame_times_ms.clone();
            ft.sort_by(|a, c| a.partial_cmp(c).unwrap_or(std::cmp::Ordering::Equal));
            let avg = ft.iter().sum::<f64>() / ft.len().max(1) as f64;
            let p50 = ft[ft.len() / 2];
            let p95 = ft[((ft.len() - 1) as f64 * 0.95).round() as usize];
            let ui_avg = if b.ui_block_ms.is_empty() {
                0.0
            } else {
                b.ui_block_ms.iter().sum::<f64>() / b.ui_block_ms.len() as f64
            };
            let ui_max = b.ui_block_ms.iter().copied().fold(0.0f64, f64::max);
            let off_avg = if b.offscreen_render_ms.is_empty() {
                0.0
            } else {
                b.offscreen_render_ms.iter().sum::<f64>() / b.offscreen_render_ms.len() as f64
            };
            let pick_p95 = if b.pick_times_ms.is_empty() {
                0.0
            } else {
                let mut pt = b.pick_times_ms.clone();
                pt.sort_by(|a, c| a.partial_cmp(c).unwrap_or(std::cmp::Ordering::Equal));
                pt[((pt.len() - 1) as f64 * 0.95).round() as usize]
            };
            let idle_delta = b
                .idle_baseline_renders
                .map(|base| self.canvas.offscreen_renders.saturating_sub(base));
            let concurrent_extra = if b.scenario == BenchScenario::UploadWhilePan {
                format!(
                    " concurrent_second_loaded={}",
                    b.second_upload_done_at.is_some()
                )
            } else {
                String::new()
            };
            eprintln!(
                "bench: scenario={} adapter=\"{}\" size={}x{} layers={} frames={} avg_frame_ms={:.2} p50={:.2} p95={:.2} fps={:.1} ui_exec_ms_avg={:.2} ui_max_block_ms={:.2} offscreen_render_ms_avg={:.2} pick_ms_p95={:.2} offscreen_renders={} target_resizes={} style_updates={}{}{}",
                b.scenario.as_str(),
                self.report.name,
                self.last_canvas_px.0.round() as u32,
                self.last_canvas_px.1.round() as u32,
                self.ws.workspace.layers.len(),
                ft.len(),
                avg,
                p50,
                p95,
                if avg > 0.0 { 1000.0 / avg } else { 0.0 },
                ui_avg,
                ui_max,
                off_avg,
                pick_p95,
                self.canvas.offscreen_renders,
                self.canvas.target_resizes,
                self.canvas.style_updates(),
                idle_delta
                    .map(|d| format!(" idle_delta_renders={d}"))
                    .unwrap_or_default(),
                concurrent_extra
            );
            b.done = true;
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        } else if b.scenario == BenchScenario::Idle {
            ctx.request_repaint_after(Duration::from_millis(50));
        } else {
            ctx.request_repaint();
        }
        self.bench = Some(b);
    }

    // ------------------------------------------------------------------
    // Phase 2 helpers: time-varying map.nc, slice LRU/prefetch, series, export
    // ------------------------------------------------------------------

    /// Returns `(source_key, var_name, time_axis, location, units)` for the active (or first
    /// visible) time-varying layer, if any.
    fn active_time_context(
        &self,
    ) -> Option<(
        String,
        String,
        d3d_core::time::TimeAxis,
        ScalarLocation,
        String,
    )> {
        let candidate = self
            .ws
            .active_layer()
            .filter(|l| l.time_axis.is_some())
            .or_else(|| {
                self.ws
                    .workspace
                    .layers
                    .iter()
                    .find(|l| l.time_axis.is_some())
            })?;
        let var_name = candidate.scalar.clone()?;
        let src = self.ws.sources.get(&candidate.source)?;
        let SourceData::Mesh { map_summary, .. } = &src.data else {
            return None;
        };
        let ms = map_summary.as_ref().as_ref()?;
        let axis = ms.time.clone()?;
        let vinfo = ms.variable(&var_name)?;
        let loc = vinfo.scalar_location()?;
        Some((
            candidate.source.clone(),
            var_name,
            axis,
            loc,
            vinfo.units.clone(),
        ))
    }

    fn request_time_slice(&mut self, source_key: &str, var_name: &str, idx: usize) {
        if self.slice_cache.contains(source_key, var_name, idx) {
            return;
        }
        let flight_key = (source_key.to_string(), var_name.to_string(), idx);
        if !self.slice_in_flight.insert(flight_key) {
            return;
        }
        let Some(src) = self.ws.sources.get(source_key) else {
            return;
        };
        let path = src.path.clone();
        let sk = source_key.to_string();
        let vn = var_name.to_string();
        let tx = self.slice_tx.clone();
        std::thread::spawn(move || {
            if let Ok(values) = read_map_time_slice(&path, &vn, idx) {
                let _ = tx.send(SliceReady {
                    source_key: sk,
                    var_name: vn,
                    idx,
                    values,
                });
            }
        });
    }

    fn request_global_range(&self, source_key: &str, var_name: &str, layer_id: &str) {
        let Some(src) = self.ws.sources.get(source_key) else {
            return;
        };
        let path = src.path.clone();
        let vn = var_name.to_string();
        let lid = layer_id.to_string();
        let tx = self.range_tx.clone();
        std::thread::spawn(move || {
            if let Ok((lo, hi, _)) = compute_global_range(&path, &vn, None, 2.0, 98.0) {
                let _ = tx.send(RangeReady {
                    layer_id: lid,
                    lo,
                    hi,
                });
            }
        });
    }

    fn apply_playback_slice(&mut self) {
        let Some((src_key, var_name, axis, loc, _)) = self.active_time_context() else {
            return;
        };
        let n = axis.len();
        if n == 0 {
            return;
        }
        let idx = self.playback.current_idx().min(n - 1);
        let frac = self.playback.frac() as f32;
        let use_lerp = self.playback.is_interpolated_now() && idx + 1 < n;

        // Gather slice data from LRU cache; queue missing slices asynchronously.
        let cur_opt = self
            .slice_cache
            .get(&src_key, &var_name, idx)
            .map(|s| s.to_vec());
        let next_opt = if use_lerp {
            self.slice_cache
                .get(&src_key, &var_name, idx + 1)
                .map(|s| s.to_vec())
        } else {
            None
        };

        let Some(cur_vals) = cur_opt else {
            self.request_time_slice(&src_key, &var_name, idx);
            return;
        };
        let slice = if let Some(nxt) = next_opt {
            interpolate_slices(&cur_vals, &nxt, frac)
        } else {
            if use_lerp {
                self.request_time_slice(&src_key, &var_name, idx + 1);
            }
            cur_vals
        };

        if self.playback.per_frame_auto_range
            && let Some(layer) = self.ws.active_layer_mut()
            && layer.time_axis.is_some()
        {
            let cm = Colormap::parse(&layer.style.colormap).unwrap_or(Colormap::Viridis);
            let (lo, hi) = smart_default_range(&slice, cm);
            layer.style.range_min = Some(lo);
            layer.style.range_max = Some(hi);
        }

        // Pure scalar buffer upload (zero geometry re-upload).
        self.canvas.write_scalar_slice(&src_key, loc, &slice);
        self.canvas.reset_geom_upload_counters();
        self.needs_render = true;

        // Directional prefetch ahead of the playhead.
        for pf in self.playback.prefetch_indices(3) {
            self.request_time_slice(&src_key, &var_name, pf);
        }
    }

    fn poll_phase2_channels(&mut self, ctx: &egui::Context) {
        let mut got_slice = false;
        while let Ok(sr) = self.slice_rx.try_recv() {
            self.slice_in_flight
                .remove(&(sr.source_key.clone(), sr.var_name.clone(), sr.idx));
            self.slice_cache
                .insert(sr.source_key, sr.var_name, sr.idx, sr.values);
            got_slice = true;
        }
        if got_slice {
            self.apply_playback_slice();
        }
        if !self.slice_in_flight.is_empty() {
            ctx.request_repaint_after(Duration::from_millis(25));
        }

        while let Ok(rr) = self.range_rx.try_recv() {
            if let Some(layer) = self.ws.workspace.layer_mut(&rr.layer_id) {
                layer.style.range_min = Some(rr.lo);
                layer.style.range_max = Some(rr.hi);
                self.needs_render = true;
            }
        }

        while let Ok(ready) = self.plot_series_rx.try_recv() {
            let req = ready.request;
            match ready.result {
                Ok(values) => {
                    let meta = self.ws.sources.get(&req.source_key).and_then(|src| {
                        let SourceData::Mesh { map_summary, .. } = &src.data else {
                            return None;
                        };
                        let ms = map_summary.as_ref().as_ref()?;
                        let axis = ms.time.clone()?;
                        let units = ms
                            .variable(&req.var_name)
                            .map(|v| v.units.clone())
                            .unwrap_or_default();
                        Some((axis, units, src.display_name.clone()))
                    });
                    if let Some((axis, units, display_name)) = meta {
                        let id =
                            format!("grid:{}:{}:{}", req.source_key, req.var_name, req.entity_id);
                        let label = format!(
                            "{} · {} #{}",
                            req.var_name, req.location_label, req.entity_id
                        );
                        let subtitle = format!("{display_name} · {}", req.coords_label);
                        self.add_comparison_series(id, label, subtitle, units, axis, values);
                    } else {
                        self.toasts.push(
                            LogLevel::Warn,
                            "Cannot add grid series: source layer is no longer available.",
                            None,
                        );
                    }
                }
                Err(e) => {
                    self.toasts
                        .push(LogLevel::Warn, format!("Cannot add grid series: {e}"), None)
                }
            }
        }

        while let Ok(sres) = self.station_rx.try_recv() {
            if let Some(series) = &mut self.station_ui.series
                && series.source_key == sres.source_key
                && series.station_index == sres.station_index
                && series.var_name == sres.var_name
            {
                series.loading = false;
                match sres.result {
                    Ok((vals, static_value)) => {
                        series.static_value = static_value;
                        series.values = vals;
                        series.reset_range();
                        series.clamp_range();
                    }
                    Err(e) => series.error = Some(e),
                }
                ctx.request_repaint();
            }
        }
        if self.station_ui.series.as_ref().is_some_and(|s| s.loading) {
            ctx.request_repaint_after(Duration::from_millis(33));
        }

        while let Ok(sres) = self.series_rx.try_recv() {
            if let Some(ps) = &mut self.point_series
                && ps.source_key == sres.source_key
                && ps.var_name == sres.var_name
                && ps.entity_id == sres.entity_id
            {
                ps.loading = false;
                match sres.result {
                    Ok(vals) => ps.values = vals,
                    Err(e) => ps.error = Some(e),
                }
                ctx.request_repaint();
            }
        }

        if let Some(rx) = &self.ffmpeg_probe_rx
            && let Ok(ok) = rx.try_recv()
        {
            self.export_dialog.ffmpeg_ok = Some(ok);
            if !ok && self.export_dialog.format != ExportFormat::PngSequence {
                self.export_dialog.format = ExportFormat::PngSequence;
            }
            self.ffmpeg_probe_rx = None;
            ctx.request_repaint();
        }

        // Poll background animation export job.
        let mut export_done: Option<Result<(PathBuf, usize), String>> = None;
        if let Some(job) = &mut self.export_dialog.job {
            while let Ok(ev) = job.rx.try_recv() {
                match ev {
                    ExportEvent::Progress { done, total, eta_s } => {
                        job.done = done;
                        job.total = total;
                        job.eta_s = eta_s;
                    }
                    ExportEvent::Done { output, frames } => {
                        export_done = Some(Ok((output, frames)));
                    }
                    ExportEvent::Failed { error } => {
                        export_done = Some(Err(error));
                    }
                }
            }
            if export_done.is_none() {
                ctx.request_repaint_after(Duration::from_millis(60));
            }
        }
        if let Some(res) = export_done {
            self.export_dialog.job = None;
            match res {
                Ok((output, frames)) => {
                    let msg = format!("Exported {frames} frames to {}", output.display());
                    self.log.push(LogLevel::Info, msg.clone());
                    self.toasts.push(LogLevel::Info, msg, None);
                }
                Err(e) => {
                    if e.to_ascii_lowercase().contains("cancelled") {
                        self.toasts
                            .push(LogLevel::Info, "Animation export cancelled.", None);
                    } else {
                        self.show_error("Animation export failed", "", &e);
                    }
                }
            }
        }

        // Advance playback clock only while playing (idle stays 0 repaints).
        if self.playback.playing && self.active_time_context().is_some() {
            let now = Instant::now();
            let dt = self
                .playback_last_tick
                .map(|prev| now.duration_since(prev).as_secs_f64().clamp(0.0, 0.25))
                .unwrap_or(0.0);
            self.playback_last_tick = Some(now);
            if self.playback.advance(dt) {
                self.apply_playback_slice();
            }
            ctx.request_repaint_after(Duration::from_millis(16));
        } else {
            self.playback_last_tick = None;
        }
    }

    fn handle_time_bar_actions(
        &mut self,
        tb_actions: Vec<TimeBarAction>,
        shell_actions: &mut Vec<ShellAction>,
    ) {
        for act in tb_actions {
            match act {
                TimeBarAction::TogglePlay => {
                    self.playback.playing = !self.playback.playing;
                    self.playback_last_tick = Some(Instant::now());
                }
                TimeBarAction::Step(d) => {
                    self.playback.step(d);
                    self.apply_playback_slice();
                }
                TimeBarAction::JumpStart => {
                    self.playback.jump_start();
                    self.apply_playback_slice();
                }
                TimeBarAction::JumpEnd => {
                    self.playback.jump_end();
                    self.apply_playback_slice();
                }
                TimeBarAction::Seek(pos) => {
                    self.playback.playing = false;
                    self.playback.playhead = pos;
                    self.playback.clamp_trim();
                    self.apply_playback_slice();
                }
                TimeBarAction::CycleLoop => {
                    self.playback.loop_mode = self.playback.loop_mode.cycle();
                }
                TimeBarAction::SetSpeed(s) => self.playback.speed = s,
                TimeBarAction::SetTrimIn(v) => {
                    self.playback.trim_in = v;
                    self.playback.clamp_trim();
                }
                TimeBarAction::SetTrimOut(v) => {
                    self.playback.trim_out = v;
                    self.playback.clamp_trim();
                }
                TimeBarAction::ToggleAutoRange => {
                    self.playback.per_frame_auto_range = !self.playback.per_frame_auto_range;
                    self.apply_playback_slice();
                }
                TimeBarAction::ToggleInterpolate => {
                    self.playback.interpolate = !self.playback.interpolate;
                    self.apply_playback_slice();
                }
                TimeBarAction::OpenExportDialog => {
                    shell_actions.push(ShellAction::OpenExportDialog);
                }
            }
        }
    }

    fn spawn_point_series_for_face(&mut self, source_key: &str, face_id: usize) {
        let Some((t_src, var_name, _axis, loc, units)) = self.active_time_context() else {
            return;
        };
        if t_src != source_key {
            return;
        }
        let Some(src) = self.ws.sources.get(source_key) else {
            return;
        };
        let SourceData::Mesh { mesh, .. } = &src.data else {
            return;
        };
        if face_id >= mesh.face_count() {
            return;
        }
        let entity_id = match loc {
            ScalarLocation::Face => face_id,
            ScalarLocation::Node => mesh.face(face_id).first().copied().unwrap_or(0) as usize,
            ScalarLocation::Edge => return,
        };
        let c = mesh.face_centroid(face_id);
        let coords_label = if mesh.crs.is_geographic() {
            format!("{:.4}°E, {:.4}°N", c[0], c[1])
        } else {
            format!("{:.1}, {:.1}", c[0], c[1])
        };
        let loc_label = if loc == ScalarLocation::Face {
            "face"
        } else {
            "node"
        };
        self.point_series = Some(PointSeries {
            source_key: source_key.to_string(),
            var_name: var_name.clone(),
            units,
            location_label: loc_label.into(),
            entity_id,
            coords_label,
            values: Vec::new(),
            loading: true,
            error: None,
        });
        let path = src.path.clone();
        let sk = source_key.to_string();
        let vn = var_name;
        let tx = self.series_tx.clone();
        std::thread::spawn(move || {
            let result = read_map_var_series(&path, &vn, entity_id).map_err(|e| e.to_string());
            let _ = tx.send(SeriesReady {
                source_key: sk,
                var_name: vn,
                entity_id,
                result,
            });
        });
    }

    fn export_comparison_png(&mut self, palette: Palette) {
        if self.plot_window.series.is_empty() {
            self.toasts.push(
                LogLevel::Warn,
                "No series to export — add a series first.",
                None,
            );
            return;
        }
        let Some(mut path) = rfd::FileDialog::new()
            .add_filter("PNG image", &["png"])
            .set_file_name("comparison-time-series.png")
            .save_file()
        else {
            return;
        };
        if path
            .extension()
            .and_then(|e| e.to_str())
            .is_none_or(|e| !e.eq_ignore_ascii_case("png"))
        {
            path.set_extension("png");
        }
        match export_comparison_png(&self.plot_window, palette) {
            Ok(bytes) => match std::fs::write(&path, bytes) {
                Ok(()) => {
                    let msg = format!("Exported comparison plot PNG: {}", path.display());
                    self.log.push(LogLevel::Info, msg.clone());
                    self.toasts.push(LogLevel::Info, msg, None);
                }
                Err(e) => {
                    let msg = format!(
                        "Failed to write comparison plot PNG `{}`: {e}",
                        path.display()
                    );
                    self.log.push(LogLevel::Error, msg.clone());
                    self.toasts.push(LogLevel::Error, msg, None);
                }
            },
            Err(e) => {
                let msg = format!("Failed to render comparison plot PNG: {e}");
                self.log.push(LogLevel::Error, msg.clone());
                self.toasts.push(LogLevel::Error, msg, None);
            }
        }
    }

    fn default_export_filename(&self) -> String {
        let Some((sk, var_name, axis, _, _)) = self.active_time_context() else {
            return "animation.mp4".into();
        };
        let stem = self
            .ws
            .sources
            .get(&sk)
            .and_then(|s| s.path.file_stem())
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| "model".into());
        let ext = self.export_dialog.format.ext();
        let s0 = axis
            .iso_utc(self.export_dialog.frame_in)
            .unwrap_or_else(|| "start".into())
            .replace([':', 'Z'], "");
        let s1 = axis
            .iso_utc(self.export_dialog.frame_out)
            .unwrap_or_else(|| "end".into())
            .replace([':', 'Z'], "");
        if self.export_dialog.format == ExportFormat::PngSequence {
            format!("{stem}_{var_name}_{s0}_{s1}_frames")
        } else {
            format!("{stem}_{var_name}_{s0}_{s1}.{ext}")
        }
    }

    fn handle_export_action(&mut self, act: ExportDialogAction, palette: Palette) {
        match act {
            ExportDialogAction::Close => self.export_dialog.open = false,
            ExportDialogAction::CancelExport => {
                if let Some(job) = &self.export_dialog.job {
                    job.cancel.cancel();
                }
            }
            ExportDialogAction::BrowseOutput => {
                if self.export_dialog.format == ExportFormat::PngSequence {
                    if let Some(dir) = rfd::FileDialog::new().pick_folder() {
                        self.export_dialog.output_path = dir.display().to_string();
                    }
                } else {
                    let ext = self.export_dialog.format.ext();
                    if let Some(p) = rfd::FileDialog::new()
                        .add_filter(self.export_dialog.format.label(), &[ext])
                        .set_file_name(self.default_export_filename())
                        .save_file()
                    {
                        self.export_dialog.output_path = p.display().to_string();
                    }
                }
            }
            ExportDialogAction::PreviewFrame => {
                let (rw, rh) = self.export_dialog.resolution.dims((
                    self.last_canvas_px.0.max(2.0) as u32,
                    self.last_canvas_px.1.max(2.0) as u32,
                ));
                let idx = self.export_dialog.frame_in;
                let info = format!(
                    "Preview ready: frame {idx} @ {rw}×{rh} ({})",
                    self.export_dialog.format.label()
                );
                let out_tmp = std::env::temp_dir().join("d3dview_anim_preview.png");
                let (draw_list, active_style) = self.build_draw_list();
                let overlays = OverlayConfig {
                    colorbar: self.export_dialog.colorbar && active_style.is_some(),
                    scale_bar: self.export_dialog.scale_bar && !draw_list.is_empty(),
                    graticule: self.export_dialog.graticule && !draw_list.is_empty(),
                    title: (!self.export_dialog.title.trim().is_empty())
                        .then(|| self.export_dialog.title.trim().to_string()),
                    timestamp: self.active_time_context().and_then(|t| t.2.iso_utc(idx)),
                    nan_swatch: active_style.as_ref().is_some_and(|s| s.show_nan_swatch),
                };
                let q = self.quality_gov.decide(d3d_core::Quality::High);
                match self.canvas.export_png(
                    &out_tmp,
                    palette,
                    &self.camera,
                    q,
                    &overlays,
                    active_style.as_ref(),
                    (rw.min(1920), rh.min(1080)),
                    &draw_list,
                ) {
                    Ok(()) => {
                        self.export_dialog.last_preview_info =
                            Some(format!("{info} → {}", out_tmp.display()));
                    }
                    Err(e) => {
                        self.export_dialog.last_preview_info = Some(format!("Preview failed: {e}"));
                    }
                }
            }
            ExportDialogAction::StartExport => {
                let Some((src_key, var_name, axis, loc, units)) = self.active_time_context() else {
                    self.show_error(
                        "Cannot export animation",
                        "",
                        "Select a time-varying *_map.nc layer first.",
                    );
                    return;
                };
                let Some(src) = self.ws.sources.get(&src_key) else {
                    return;
                };
                let SourceData::Mesh { map_summary, .. } = &src.data else {
                    return;
                };
                let Some(ms) = map_summary.as_ref().clone() else {
                    return;
                };
                let style = self
                    .ws
                    .active_layer()
                    .map(|l| ScalarStyle {
                        active: true,
                        domain: loc,
                        name: var_name.clone(),
                        units,
                        colormap: Colormap::parse(&l.style.colormap).unwrap_or(Colormap::Viridis),
                        reverse: l.style.reverse,
                        stretch: l.style.stretch,
                        range_min: l.style.range_min.unwrap_or(-10.0),
                        range_max: l.style.range_max.unwrap_or(2.0),
                        clip: l.style.clip,
                        show_nan_swatch: l.style.show_nan_swatch,
                        nan_color: [0.33, 0.37, 0.41],
                        opacity: l.style.opacity.clamp(0.05, 1.0),
                    })
                    .unwrap_or_default();
                let (w, h) = self.export_dialog.resolution.dims((
                    self.last_canvas_px.0.max(2.0) as u32,
                    self.last_canvas_px.1.max(2.0) as u32,
                ));
                let frame_out = self
                    .export_dialog
                    .frame_out
                    .min(axis.len().saturating_sub(1));
                let frame_in = self.export_dialog.frame_in.min(frame_out);
                let total = (frame_out - frame_in) / self.export_dialog.stride.max(1) + 1;
                let req = ExportRequest {
                    nc_path: src.path.clone(),
                    map_summary: ms,
                    var_name,
                    location: loc,
                    style,
                    camera: self.camera,
                    frame_in,
                    frame_out,
                    stride: self.export_dialog.stride.max(1),
                    fps: self.export_dialog.fps,
                    out_size: (w, h),
                    format: self.export_dialog.format,
                    crf: self.export_dialog.crf,
                    output_path: PathBuf::from(self.export_dialog.output_path.trim()),
                    colorbar: self.export_dialog.colorbar,
                    timestamp: self.export_dialog.timestamp,
                    title: (!self.export_dialog.title.trim().is_empty())
                        .then(|| self.export_dialog.title.trim().to_string()),
                    scale_bar: self.export_dialog.scale_bar,
                    graticule: self.export_dialog.graticule,
                    clear_color: palette.canvas_clear_wgpu(),
                    dark_theme: self.applied_dark,
                };
                let cancel = CancelToken::new();
                let (tx, rx) = mpsc::channel();
                spawn_export_job(req, cancel.clone(), tx);
                self.export_dialog.job = Some(ExportJob {
                    rx,
                    cancel,
                    done: 0,
                    total,
                    eta_s: 0.0,
                });
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn point_hit_in_layers(
    camera: &Camera2D,
    layers: &[d3d_core::LayerSpec],
    sources: &std::collections::HashMap<String, SourceEntry>,
    lx: f64,
    ly: f64,
    vw: f64,
    vh: f64,
    ppp: f32,
) -> Option<SelectedPoint> {
    let world_click = camera.screen_to_world([lx, ly], vw, vh);
    let ppm = camera.pixels_per_meter;
    let mut best: Option<(f64, SelectedPoint)> = None;
    for l in layers.iter().rev() {
        if !l.visible || l.kind != LayerKind::Points {
            continue;
        }
        let Some(src) = sources.get(&l.source) else {
            continue;
        };
        let SourceData::Points {
            points,
            is_geographic,
            ..
        } = &src.data
        else {
            continue;
        };
        let radius_px = (10.0 * ppp as f64).max(l.style.point_size as f64 * 0.75 + 4.0);
        let world_r = radius_px / ppm;
        for (i, p) in points.iter().enumerate() {
            if !p[0].is_finite() || !p[1].is_finite() || !p[2].is_finite() {
                continue;
            }
            if (p[0] - world_click[0]).abs() > world_r || (p[1] - world_click[1]).abs() > world_r {
                continue;
            }
            let sx = vw * 0.5 + (p[0] - camera.center_x) * ppm;
            let sy = vh * 0.5 - (p[1] - camera.center_y) * ppm;
            let d2 = (sx - lx).powi(2) + (sy - ly).powi(2);
            if d2 <= radius_px * radius_px && best.as_ref().is_none_or(|(bd, _)| d2 < *bd) {
                let (coord_x, coord_y) = if *is_geographic {
                    let ll = inverse_web_mercator(p[0], p[1]);
                    (ll[0], ll[1])
                } else {
                    (p[0], p[1])
                };
                best = Some((
                    d2,
                    SelectedPoint {
                        source_key: l.source.clone(),
                        layer_id: l.id.clone(),
                        layer_name: l.name.clone(),
                        index: i,
                        world: *p,
                        coord_x,
                        coord_y,
                        z: p[2],
                        is_geographic: *is_geographic,
                    },
                ));
            }
        }
    }
    best.map(|(_, sp)| sp)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn point_source(points: Vec<[f64; 3]>, is_geographic: bool) -> SourceEntry {
        let crs = if is_geographic {
            Crs::Geographic {
                epsg: Some(4326),
                wkt: None,
            }
        } else {
            Crs::Unknown
        };
        SourceEntry {
            canonical_key: "pts.xyz".into(),
            path: PathBuf::from("pts.xyz"),
            display_name: "pts.xyz".into(),
            crs: crs.clone(),
            load_ms: 0.0,
            data: SourceData::Points {
                points,
                stats: d3d_core::xyz::XyzStats {
                    points: 1,
                    skipped_lines: 0,
                    min_x: 0.0,
                    max_x: 0.0,
                    min_y: 0.0,
                    max_y: 0.0,
                    min_z: 0.0,
                    max_z: 0.0,
                    mean_z: 0.0,
                    crs,
                },
                is_geographic,
                bounds: TileAabb::empty(),
            },
        }
    }

    fn point_layer(source: &str, visible: bool) -> d3d_core::LayerSpec {
        d3d_core::LayerSpec {
            id: "pts".into(),
            name: "Points".into(),
            source: source.into(),
            kind: LayerKind::Points,
            visible,
            style: d3d_core::StyleSpec {
                point_size: 2.5,
                ..Default::default()
            },
            scalar: Some("z".into()),
            time_axis: None,
        }
    }

    #[test]
    fn click_hits_nearest_point_and_reports_value() {
        let mut sources = HashMap::new();
        sources.insert(
            "pts.xyz".to_string(),
            point_source(vec![[0.0, 0.0, 12.5], [30.0, 5.0, -40.0]], false),
        );
        let layers = vec![point_layer("pts.xyz", true)];
        let camera = Camera2D {
            center_x: 0.0,
            center_y: 0.0,
            pixels_per_meter: 1.0,
        };
        let hit = point_hit_in_layers(&camera, &layers, &sources, 103.0, 98.0, 200.0, 200.0, 1.0)
            .expect("click near point should hit");
        assert_eq!(hit.index, 0);
        assert_eq!(hit.z, 12.5);
        assert!((hit.coord_x).abs() < 1e-9 && (hit.coord_y).abs() < 1e-9);
        assert!(!hit.is_geographic);
        assert!(
            point_hit_in_layers(&camera, &layers, &sources, 10.0, 10.0, 200.0, 200.0, 1.0)
                .is_none()
        );
        let hidden = vec![point_layer("pts.xyz", false)];
        assert!(
            point_hit_in_layers(&camera, &hidden, &sources, 100.0, 100.0, 200.0, 200.0, 1.0)
                .is_none()
        );
    }

    #[test]
    fn click_geographic_point_reports_lon_lat_and_z() {
        let lon = 80.25_f64;
        let lat = 15.5_f64;
        let xy = web_mercator_xy(lon, lat);
        let mut sources = HashMap::new();
        sources.insert(
            "geo.xyz".to_string(),
            point_source(vec![[xy[0], xy[1], -123.0]], true),
        );
        let layers = vec![point_layer("geo.xyz", true)];
        let camera = Camera2D {
            center_x: xy[0],
            center_y: xy[1],
            pixels_per_meter: 1.0,
        };
        let hit = point_hit_in_layers(&camera, &layers, &sources, 100.0, 100.0, 200.0, 200.0, 1.0)
            .expect("center click should hit geographic point");
        assert!((hit.coord_x - lon).abs() < 1e-4);
        assert!((hit.coord_y - lat).abs() < 1e-4);
        assert_eq!(hit.z, -123.0);
        assert!(hit.is_geographic);
    }
}
