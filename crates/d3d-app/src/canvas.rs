//! Offscreen canvas host: owns preallocated `1×` and `4×` MSAA `OffscreenTarget`s,
//! the window-free `SceneRenderer`, and registers the resolved texture with `egui_wgpu`.

use std::sync::Arc;
use std::time::Duration;

use d3d_core::OverlayConfig;
use d3d_core::geo::ScalarLocation;
use d3d_render::target::{OffscreenTarget, render_only};
use d3d_render::{
    AdapterReport, Camera2D, FrameStats, LayerDrawOptions, MeshCpuTiles, MeshGpuResource,
    QualityDecision, ScalarStyle, SceneRenderer,
};
use eframe::egui;
use eframe::egui_wgpu;

use crate::theme::Palette;

pub struct CanvasHost {
    device: wgpu::Device,
    queue: wgpu::Queue,
    renderer: Arc<egui::mutex::RwLock<egui_wgpu::Renderer>>,
    scene: SceneRenderer,
    mesh: Option<MeshGpuResource>,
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
        Self {
            device,
            queue,
            renderer,
            scene,
            mesh: None,
            target1,
            target4,
            applied_msaa4: false,
            texture_id,
            last_stats: FrameStats::default(),
            offscreen_renders: 0,
            target_resizes: 0,
        }
    }

    pub fn set_mesh(&mut self, cpu: MeshCpuTiles) -> &MeshGpuResource {
        let res = self
            .scene
            .create_mesh_resource(&self.device, &self.queue, cpu);
        self.mesh = Some(res);
        self.mesh.as_ref().expect("mesh set")
    }

    pub fn mesh(&self) -> Option<&MeshGpuResource> {
        self.mesh.as_ref()
    }

    pub fn write_scalar_slice(&mut self, domain: ScalarLocation, values: &[f32]) {
        if let Some(mesh) = &mut self.mesh {
            mesh.write_scalar_slice(&self.queue, domain, values);
        }
    }

    pub fn recolor_preview(&mut self, style: &ScalarStyle) {
        if let Some(mesh) = &mut self.mesh {
            mesh.recolor_preview(&self.queue, style);
        }
    }

    pub fn reset_geom_upload_counter(&mut self) {
        if let Some(mesh) = &mut self.mesh {
            mesh.reset_geom_upload_counter();
        }
    }

    pub fn style_updates(&self) -> u64 {
        self.scene.style_updates
    }

    /// Uploads queued sparse tiles within `budget` (2–4 ms/frame). Returns `true` if more remain.
    pub fn pump_uploads(&mut self, budget: Duration) -> (usize, bool) {
        let Some(mesh) = self.mesh.as_mut() else {
            return (0, false);
        };
        if mesh.is_fully_uploaded() {
            return (0, false);
        }
        let n = mesh.upload_next_within_budget(&self.scene, &self.device, &self.queue, budget);
        (n, !mesh.is_fully_uploaded())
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

    /// Updates target size (only when real physical pixels change) and MSAA view binding.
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
    pub fn render_frame(
        &mut self,
        palette: Palette,
        camera: &Camera2D,
        draw_opts: &LayerDrawOptions,
        quality: QualityDecision,
        overlays: &OverlayConfig,
        _report: &AdapterReport,
    ) {
        let use_msaa4 = quality.sample_count == 4;
        let target = if use_msaa4 {
            &self.target4
        } else {
            &self.target1
        };
        let clear = palette.canvas_clear_wgpu();
        if let Some(mesh) = &self.mesh {
            self.last_stats = self.scene.render_to_target(
                &self.device,
                &self.queue,
                target,
                clear,
                mesh,
                camera,
                draw_opts,
                quality,
                overlays,
            );
        } else {
            let _ = render_only(&self.device, &self.queue, target, clear, |_pass| {});
            self.last_stats = FrameStats {
                sample_count: target.sample_count,
                ..Default::default()
            };
        }
        self.offscreen_renders += 1;
    }
}
