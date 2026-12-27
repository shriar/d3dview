//! Offscreen canvas host: owns preallocated `1×` and `4×` MSAA `OffscreenTarget`s,
//! the shared-Inter `TextRenderer`, and registers the resolved texture with `egui_wgpu`.
//!
//! M0.5 renders a calm, themed neutral canvas placeholder (no M0 spike triangle).
//! M2 (`task112`) swaps the draw body for the tiled mesh renderer.

use std::sync::Arc;

use bytemuck::{Pod, Zeroable};
use d3d_render::target::{OffscreenTarget, TARGET_FORMAT, render_only};
use d3d_render::text::load_inter_font;
use d3d_render::{AdapterReport, TextRenderer};
use eframe::egui;
use eframe::egui_wgpu;
use wgpu::util::DeviceExt;

use crate::theme::Palette;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct GridVert {
    pos: [f32; 2],
    color: [f32; 4],
}

const GRID_WGSL: &str = r#"
struct VsOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) color: vec4<f32>,
};

@vertex
fn vs_main(@location(0) pos: vec2<f32>, @location(1) color: vec4<f32>) -> VsOut {
    var out: VsOut;
    out.pos = vec4<f32>(pos, 0.0, 1.0);
    out.color = color;
    return out;
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    return in.color;
}
"#;

pub struct CanvasHost {
    device: wgpu::Device,
    queue: wgpu::Queue,
    renderer: Arc<egui::mutex::RwLock<egui_wgpu::Renderer>>,
    target1: OffscreenTarget,
    target4: OffscreenTarget,
    applied_msaa4: bool,
    pub texture_id: egui::TextureId,
    text1: TextRenderer,
    text4: TextRenderer,
    grid_pipe1: wgpu::RenderPipeline,
    grid_pipe4: wgpu::RenderPipeline,
    grid_vb: wgpu::Buffer,
    grid_vert_count: u32,
    pub offscreen_renders: u64,
    pub target_resizes: u64,
}

fn make_grid_pipeline(device: &wgpu::Device, sample_count: u32) -> wgpu::RenderPipeline {
    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("canvas-placeholder-shader"),
        source: wgpu::ShaderSource::Wgsl(GRID_WGSL.into()),
    });
    let vb_layout = wgpu::VertexBufferLayout {
        array_stride: std::mem::size_of::<GridVert>() as wgpu::BufferAddress,
        step_mode: wgpu::VertexStepMode::Vertex,
        attributes: &[
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x2,
                offset: 0,
                shader_location: 0,
            },
            wgpu::VertexAttribute {
                format: wgpu::VertexFormat::Float32x4,
                offset: 8,
                shader_location: 1,
            },
        ],
    };
    device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("canvas-placeholder-grid"),
        layout: None,
        vertex: wgpu::VertexState {
            module: &shader,
            entry_point: Some("vs_main"),
            compilation_options: Default::default(),
            buffers: &[Some(vb_layout)],
        },
        primitive: wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::LineList,
            ..Default::default()
        },
        depth_stencil: None,
        multisample: wgpu::MultisampleState {
            count: sample_count,
            mask: !0,
            alpha_to_coverage_enabled: false,
        },
        fragment: Some(wgpu::FragmentState {
            module: &shader,
            entry_point: Some("fs_main"),
            compilation_options: Default::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format: TARGET_FORMAT,
                blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        multiview_mask: None,
        cache: None,
    })
}

fn build_grid_verts(dark: bool) -> Vec<GridVert> {
    let minor = if dark {
        [1.0, 1.0, 1.0, 0.04]
    } else {
        [0.0, 0.0, 0.0, 0.05]
    };
    let axis = if dark {
        [1.0, 1.0, 1.0, 0.10]
    } else {
        [0.0, 0.0, 0.0, 0.11]
    };
    let mut verts = Vec::with_capacity(64);
    for i in -4..=4 {
        let t = i as f32 * 0.25;
        let c = if i == 0 { axis } else { minor };
        verts.push(GridVert {
            pos: [t, -1.0],
            color: c,
        });
        verts.push(GridVert {
            pos: [t, 1.0],
            color: c,
        });
        verts.push(GridVert {
            pos: [-1.0, t],
            color: c,
        });
        verts.push(GridVert {
            pos: [1.0, t],
            color: c,
        });
    }
    verts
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
        let font = load_inter_font();
        let text1 = TextRenderer::new_for_target(&device, 1, font.clone());
        let text4 = TextRenderer::new_for_target(&device, 4, font);
        let grid_pipe1 = make_grid_pipeline(&device, 1);
        let grid_pipe4 = make_grid_pipeline(&device, 4);
        let verts = build_grid_verts(dark);
        let grid_vert_count = verts.len() as u32;
        let grid_vb = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("canvas-placeholder-vb"),
            contents: bytemuck::cast_slice(&verts),
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
        });
        Self {
            device,
            queue,
            renderer,
            target1,
            target4,
            applied_msaa4: false,
            texture_id,
            text1,
            text4,
            grid_pipe1,
            grid_pipe4,
            grid_vb,
            grid_vert_count,
            offscreen_renders: 0,
            target_resizes: 0,
        }
    }

    pub fn active_target(&self, use_msaa4: bool) -> &OffscreenTarget {
        if use_msaa4 {
            &self.target4
        } else {
            &self.target1
        }
    }

    /// Updates target size (only when real physical pixels change) and MSAA view binding
    /// (without reallocating on MSAA toggles). Returns `true` if a canvas redraw is needed.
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

    pub fn update_grid_theme(&self, dark: bool) {
        let verts = build_grid_verts(dark);
        self.queue
            .write_buffer(&self.grid_vb, 0, bytemuck::cast_slice(&verts));
    }

    /// Renders the neutral M0.5 placeholder (subtle background grid + optional caption)
    /// into the active preallocated offscreen target.
    pub fn render_placeholder(
        &mut self,
        palette: Palette,
        use_msaa4: bool,
        report: &AdapterReport,
        show_caption: bool,
    ) {
        let target = if use_msaa4 {
            &self.target4
        } else {
            &self.target1
        };
        let msaa = target.sample_count;
        let text = if msaa == 4 { &self.text4 } else { &self.text1 };
        let pipe = if msaa == 4 {
            &self.grid_pipe4
        } else {
            &self.grid_pipe1
        };
        let w = target.width;
        let h = target.height;
        let clear = palette.canvas_clear_wgpu();
        let fg = if palette.dark {
            [154, 167, 181]
        } else {
            [78, 93, 108]
        };
        let caption = format!(
            "Canvas ready · {} ({}) · {}× MSAA · {}×{} px",
            report.name, report.backend, msaa, w, h
        );
        let res = render_only(&self.device, &self.queue, target, clear, |pass| {
            pass.set_pipeline(pipe);
            pass.set_vertex_buffer(0, self.grid_vb.slice(..));
            pass.draw(0..self.grid_vert_count, 0..1);
            if show_caption && w > 240 && h > 120 {
                text.draw_text(
                    &self.device,
                    &self.queue,
                    pass,
                    &caption,
                    16.0,
                    h as f32 - 28.0,
                    12.0,
                    fg,
                    w,
                    h,
                );
            }
        });
        if let Err(e) = res {
            tracing::error!("canvas render_only failed: {e}");
        }
        self.offscreen_renders += 1;
        tracing::info!(
            "offscreen render #{} target={}x{} msaa={}x",
            self.offscreen_renders,
            w,
            h,
            msaa
        );
    }
}
