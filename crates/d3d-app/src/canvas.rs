//! Multi-layer offscreen canvas host:
//! - Preallocated `1×` and `4×` MSAA `OffscreenTarget`s (recreated only on real resize)
//! - LRU GPU mesh cache under a soft VRAM budget + grace period (no hitch on A/B toggle!)
//! - Per-layer `LayerGpuUniforms` so multiple layers sharing one mesh style independently
//! - `PolylineGpuResource` cache for `.pli` overlays
//! - Non-MSAA 1× `RG32Uint` `FacePicker` for M4b overlapping-layer picking
//! - Export helper calling `SceneRenderer::render_layers_to_image` for `Ctrl+Shift+S`

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use d3d_core::OverlayConfig;
use d3d_core::geo::ScalarLocation;
use d3d_core::pli::PliFile;
use d3d_render::target::{OffscreenTarget, render_only};
use d3d_render::{
    AsyncPickResult, Camera2D, FacePicker, FrameStats, LayerGpuUniforms, MeshCpuTiles,
    MeshGpuResource, PickHit, PickSubmit, PointCloudGpuResource, PolylineGpuResource,
    QualityDecision, ScalarStyle, SceneLayerDraw, SceneRenderer,
};
use eframe::egui;
use eframe::egui_wgpu;

use crate::theme::Palette;

pub const SOFT_VRAM_BUDGET_BYTES: usize = 768 * 1024 * 1024;
pub const EVICTION_GRACE: Duration = Duration::from_secs(30);

pub struct CachedMesh {
    pub gpu: MeshGpuResource,
    pub last_visible: Instant,
}

pub struct CanvasHost {
    device: wgpu::Device,
    queue: wgpu::Queue,
    renderer: Arc<egui::mutex::RwLock<egui_wgpu::Renderer>>,
    scene: SceneRenderer,
    meshes: HashMap<String, CachedMesh>,
    points: HashMap<String, PointCloudGpuResource>,
    polylines: HashMap<String, PolylineGpuResource>,
    layer_uniforms: HashMap<String, LayerGpuUniforms>,
    picker: FacePicker,
    target1: OffscreenTarget,
    target4: OffscreenTarget,
    applied_msaa4: bool,
    pub texture_id: egui::TextureId,
    pub last_stats: FrameStats,
    pub offscreen_renders: u64,
    pub target_resizes: u64,
}

impl CanvasHost {
    pub fn new(rs: &egui_wgpu::RenderState, dark: bool) -> Self {
        let device = rs.device.clone();
        let queue = rs.queue.clone();
        let renderer = rs.renderer.clone();
        let target1 = OffscreenTarget::new(&device, 16, 16, 1);
        let target4 = OffscreenTarget::new(&device, 16, 16, 4);
        let texture_id = renderer.write().register_native_texture(
            &device,
            target1.final_view(),
            wgpu::FilterMode::Linear,
        );
        let mut scene = SceneRenderer::new(&device);
        scene.dark_theme = dark;
        let picker = FacePicker::new(&device, 16, 16);
        Self {
            device,
            queue,
            renderer,
            scene,
            meshes: HashMap::new(),
            points: HashMap::new(),
            polylines: HashMap::new(),
            layer_uniforms: HashMap::new(),
            picker,
            target1,
            target4,
            applied_msaa4: false,
            texture_id,
            last_stats: FrameStats::default(),
            offscreen_renders: 0,
            target_resizes: 0,
        }
    }

    pub fn insert_mesh(&mut self, key: String, cpu: MeshCpuTiles) {
        let gpu = self
            .scene
            .create_mesh_resource(&self.device, &self.queue, cpu);
        self.meshes.insert(
            key,
            CachedMesh {
                gpu,
                last_visible: Instant::now(),
            },
        );
    }

    pub fn has_mesh(&self, key: &str) -> bool {
        self.meshes.contains_key(key)
    }

    pub fn is_mesh_uploaded(&self, key: &str) -> bool {
        self.meshes
            .get(key)
            .is_some_and(|c| c.gpu.is_fully_uploaded())
    }

    pub fn all_uploaded(&self) -> bool {
        self.meshes.values().all(|c| c.gpu.is_fully_uploaded())
    }

    pub fn mesh_bounds(&self, key: &str) -> Option<d3d_render::TileAabb> {
        self.meshes
            .get(key)
            .map(|c| c.gpu.bounds)
            .or_else(|| self.polylines.get(key).map(|p| p.bounds))
    }

    /// Uploads a point cloud whose `points` are already in display coordinates (Web Mercator
    /// for geographic data); `is_geographic` documents the original CRS for overlays.
    pub fn insert_points(&mut self, key: String, points: &[[f64; 3]], is_geographic: bool) {
        let mut res = self
            .scene
            .create_point_cloud_resource(&self.device, points, false);
        res.is_geographic = is_geographic;
        self.points.insert(key, res);
    }

    pub fn insert_polyline(&mut self, key: String, pli: &PliFile, is_geographic: bool) {
        let res = self
            .scene
            .create_polyline_resource(&self.device, pli, is_geographic);
        self.polylines.insert(key, res);
    }

    pub fn insert_overlay(
        &mut self,
        key: String,
        polylines: &[Vec<[f64; 2]>],
        points: &[[f64; 2]],
        is_geographic: bool,
    ) {
        let res =
            self.scene
                .create_overlay_resource(&self.device, polylines, points, is_geographic);
        self.polylines.insert(key, res);
    }

    /// Releases all GPU resources (mesh tiles, overlay/polyline buffers) for an unloaded source.
    pub fn remove_source(&mut self, key: &str) {
        self.meshes.remove(key);
        self.points.remove(key);
        self.polylines.remove(key);
    }

    /// Releases per-layer uniform buffers (edge-camera bind groups) for removed layers.
    pub fn remove_layer_uniforms(&mut self, layer_id: &str) {
        self.layer_uniforms.remove(layer_id);
    }

    pub fn ensure_layer_uniforms(&mut self, layer_id: &str) {
        if !self.layer_uniforms.contains_key(layer_id) {
            let u = self.scene.create_layer_uniforms(&self.device);
            self.layer_uniforms.insert(layer_id.to_string(), u);
        }
    }

    pub fn touch_mesh(&mut self, key: &str) {
        if let Some(c) = self.meshes.get_mut(key) {
            c.last_visible = Instant::now();
        }
    }

    pub fn write_scalar_slice(&mut self, key: &str, domain: ScalarLocation, values: &[f32]) {
        if let Some(c) = self.meshes.get_mut(key) {
            c.gpu.write_scalar_slice(&self.queue, domain, values);
        }
    }

    pub fn seed_initial_node_scalar(&mut self, key: &str, values: Vec<f32>) {
        if let Some(c) = self.meshes.get_mut(key) {
            c.gpu.seed_initial_node_scalar(values);
        }
    }

    pub fn tile_origins(&self, key: &str, max_count: usize) -> Vec<[f64; 2]> {
        self.meshes
            .get(key)
            .map(|c| c.gpu.tile_origins(max_count))
            .unwrap_or_default()
    }

    pub fn recolor_preview(&mut self, key: &str, style: &ScalarStyle) {
        if let Some(c) = self.meshes.get_mut(key) {
            c.gpu.recolor_preview(&self.queue, style);
        }
    }

    pub fn reset_geom_upload_counters(&mut self) {
        for c in self.meshes.values_mut() {
            c.gpu.reset_geom_upload_counter();
        }
    }

    pub fn total_gpu_bytes(&self) -> usize {
        self.meshes.values().map(|m| m.gpu.gpu_bytes).sum::<usize>()
            + self.points.values().map(|p| p.gpu_bytes).sum::<usize>()
            + self.polylines.values().map(|p| p.gpu_bytes).sum::<usize>()
    }

    pub fn mesh_count(&self) -> usize {
        self.meshes.len()
    }

    /// LRU eviction under soft VRAM budget with grace period (never evicts visible meshes
    /// or recently toggled meshes so A/B comparisons stay instant).
    pub fn evict_lru_if_over_budget(&mut self, visible_keys: &[String]) -> Vec<String> {
        let mut evicted = Vec::new();
        if self.total_gpu_bytes() <= SOFT_VRAM_BUDGET_BYTES {
            return evicted;
        }
        let now = Instant::now();
        let mut candidates: Vec<(String, Instant)> = self
            .meshes
            .iter()
            .filter(|(k, c)| {
                !visible_keys.contains(k) && now.duration_since(c.last_visible) >= EVICTION_GRACE
            })
            .map(|(k, c)| (k.clone(), c.last_visible))
            .collect();
        candidates.sort_by_key(|(_, t)| *t);
        for (k, _) in candidates {
            if self.total_gpu_bytes() <= SOFT_VRAM_BUDGET_BYTES {
                break;
            }
            self.meshes.remove(&k);
            evicted.push(k);
        }
        evicted
    }

    /// Uploads queued sparse tiles across ALL meshes within one shared `budget` (2–4 ms/frame).
    pub fn pump_uploads(&mut self, budget: Duration) -> (usize, bool) {
        let start = Instant::now();
        let mut total_up = 0usize;
        let mut any_more = false;
        for c in self.meshes.values_mut() {
            if c.gpu.is_fully_uploaded() {
                continue;
            }
            let rem = budget.saturating_sub(start.elapsed());
            if rem.is_zero() && total_up > 0 {
                any_more = true;
                break;
            }
            total_up += c.gpu.upload_next_within_budget(
                &self.scene,
                &self.device,
                &self.queue,
                rem.max(Duration::from_micros(500)),
            );
            if !c.gpu.is_fully_uploaded() {
                any_more = true;
            }
        }
        (total_up, any_more)
    }

    pub fn active_target(&self, use_msaa4: bool) -> &OffscreenTarget {
        if use_msaa4 {
            &self.target4
        } else {
            &self.target1
        }
    }

    pub fn set_dark_theme(&mut self, dark: bool) {
        self.scene.dark_theme = dark;
    }

    pub fn ensure_target(&mut self, width: u32, height: u32, use_msaa4: bool) -> bool {
        let w = width.max(1);
        let h = height.max(1);
        if !self.target1.matches(w, h, 1) {
            self.target1 = OffscreenTarget::new(&self.device, w, h, 1);
            self.target4 = OffscreenTarget::new(&self.device, w, h, 4);
            let view = if use_msaa4 {
                self.target4.final_view()
            } else {
                self.target1.final_view()
            };
            self.renderer.write().update_egui_texture_from_wgpu_texture(
                &self.device,
                view,
                wgpu::FilterMode::Linear,
                self.texture_id,
            );
            self.applied_msaa4 = use_msaa4;
            self.target_resizes += 1;
            true
        } else if use_msaa4 != self.applied_msaa4 {
            let view = if use_msaa4 {
                self.target4.final_view()
            } else {
                self.target1.final_view()
            };
            self.renderer.write().update_egui_texture_from_wgpu_texture(
                &self.device,
                view,
                wgpu::FilterMode::Linear,
                self.texture_id,
            );
            self.applied_msaa4 = use_msaa4;
            true
        } else {
            false
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn render_layers(
        &mut self,
        palette: Palette,
        camera: &Camera2D,
        quality: QualityDecision,
        overlays: &OverlayConfig,
        active_style: Option<&ScalarStyle>,
        highlight_poly: Option<&[[f64; 2]]>,
        draw_list: &[ResolvedDraw],
    ) {
        let use_msaa4 = quality.sample_count == 4;
        let target = if use_msaa4 {
            &self.target4
        } else {
            &self.target1
        };
        let clear = palette.canvas_clear_wgpu();
        let mut draws: Vec<SceneLayerDraw<'_>> = Vec::with_capacity(draw_list.len());
        for d in draw_list {
            match d {
                ResolvedDraw::Mesh {
                    source_key,
                    layer_id,
                    opts,
                } => {
                    if let (Some(m), Some(u)) = (
                        self.meshes.get(source_key),
                        self.layer_uniforms.get(layer_id),
                    ) {
                        draws.push(SceneLayerDraw::Mesh {
                            mesh: &m.gpu,
                            uniforms: u,
                            opts,
                        });
                    }
                }
                ResolvedDraw::Polyline {
                    source_key,
                    layer_id,
                    color,
                } => {
                    if let (Some(p), Some(u)) = (
                        self.polylines.get(source_key),
                        self.layer_uniforms.get(layer_id),
                    ) {
                        draws.push(SceneLayerDraw::Polyline {
                            polyline: p,
                            uniforms: u,
                            color: *color,
                        });
                    }
                }
                ResolvedDraw::Points {
                    source_key,
                    layer_id,
                    style,
                    point_size,
                } => {
                    if let (Some(p), Some(u)) = (
                        self.points.get(source_key),
                        self.layer_uniforms.get(layer_id),
                    ) {
                        draws.push(SceneLayerDraw::Points {
                            points: p,
                            uniforms: u,
                            style,
                            point_size: *point_size,
                        });
                    }
                }
            }
        }
        if draws.is_empty() {
            let _ = render_only(&self.device, &self.queue, target, clear, |_pass| {});
            self.last_stats = FrameStats {
                sample_count: target.sample_count,
                ..Default::default()
            };
        } else {
            self.last_stats = self.scene.render_layers_to_target(
                &self.device,
                &self.queue,
                target,
                clear,
                &draws,
                camera,
                quality,
                overlays,
                active_style,
                highlight_poly,
            );
        }
        self.offscreen_renders += 1;
    }

    #[allow(clippy::too_many_arguments)]
    pub fn export_png(
        &mut self,
        path: &std::path::Path,
        palette: Palette,
        camera: &Camera2D,
        quality: QualityDecision,
        overlays: &OverlayConfig,
        active_style: Option<&ScalarStyle>,
        out_size: (u32, u32),
        draw_list: &[ResolvedDraw],
    ) -> Result<(), String> {
        let mut draws: Vec<SceneLayerDraw<'_>> = Vec::with_capacity(draw_list.len());
        for d in draw_list {
            match d {
                ResolvedDraw::Mesh {
                    source_key,
                    layer_id,
                    opts,
                } => {
                    if let (Some(m), Some(u)) = (
                        self.meshes.get(source_key),
                        self.layer_uniforms.get(layer_id),
                    ) {
                        draws.push(SceneLayerDraw::Mesh {
                            mesh: &m.gpu,
                            uniforms: u,
                            opts,
                        });
                    }
                }
                ResolvedDraw::Polyline {
                    source_key,
                    layer_id,
                    color,
                } => {
                    if let (Some(p), Some(u)) = (
                        self.polylines.get(source_key),
                        self.layer_uniforms.get(layer_id),
                    ) {
                        draws.push(SceneLayerDraw::Polyline {
                            polyline: p,
                            uniforms: u,
                            color: *color,
                        });
                    }
                }
                ResolvedDraw::Points {
                    source_key,
                    layer_id,
                    style,
                    point_size,
                } => {
                    if let (Some(p), Some(u)) = (
                        self.points.get(source_key),
                        self.layer_uniforms.get(layer_id),
                    ) {
                        draws.push(SceneLayerDraw::Points {
                            points: p,
                            uniforms: u,
                            style,
                            point_size: *point_size,
                        });
                    }
                }
            }
        }
        let clear = palette.canvas_clear_wgpu();
        let (rgba, _) = self
            .scene
            .render_layers_to_image(
                &self.device,
                &self.queue,
                &draws,
                camera,
                quality,
                overlays,
                active_style,
                out_size,
                clear,
            )
            .map_err(|e| e.to_string())?;
        let png = d3d_render::write_png(out_size.0.max(1), out_size.1.max(1), &rgba)
            .map_err(|e| e.to_string())?;
        std::fs::write(path, png).map_err(|e| e.to_string())?;
        Ok(())
    }

    pub fn submit_pick(
        &mut self,
        camera: &Camera2D,
        viewport_size: (u32, u32),
        cursor_px: (u32, u32),
        visible_mesh_layers: &[(u32, String)],
        token: u64,
    ) -> PickSubmit {
        let pairs: Vec<(u32, &MeshGpuResource)> = visible_mesh_layers
            .iter()
            .filter_map(|(lid, key)| self.meshes.get(key).map(|c| (*lid, &c.gpu)))
            .collect();
        self.picker.submit_pick(
            &self.device,
            &self.queue,
            camera,
            viewport_size,
            cursor_px,
            &pairs,
            token,
        )
    }

    pub fn poll_picks(&mut self) -> Vec<AsyncPickResult> {
        self.picker.poll_picks(&self.device)
    }

    pub fn has_pending_pick(&self) -> bool {
        self.picker.has_pending()
    }

    pub fn oldest_pending_pick_age(&self) -> Option<Duration> {
        self.picker.oldest_pending_age()
    }

    pub fn pick(
        &mut self,
        camera: &Camera2D,
        viewport_size: (u32, u32),
        cursor_px: (u32, u32),
        visible_mesh_layers: &[(u32, String)],
    ) -> Option<PickHit> {
        let pairs: Vec<(u32, &MeshGpuResource)> = visible_mesh_layers
            .iter()
            .filter_map(|(lid, key)| self.meshes.get(key).map(|c| (*lid, &c.gpu)))
            .collect();
        self.picker.pick_layers(
            &self.device,
            &self.queue,
            camera,
            viewport_size,
            cursor_px,
            &pairs,
        )
    }

    pub fn style_updates(&self) -> u64 {
        self.scene.style_updates
    }
}

pub enum ResolvedDraw {
    Mesh {
        source_key: String,
        layer_id: String,
        opts: d3d_render::LayerDrawOptions,
    },
    Polyline {
        source_key: String,
        layer_id: String,
        color: [f32; 4],
    },
    Points {
        source_key: String,
        layer_id: String,
        style: ScalarStyle,
        point_size: f32,
    },
}
