//! Window-free, egui-free sparse-tile wgpu renderer + renderer-owned overlays + export API.
//!
//! Precision rule: CPU computes `rel_origin = (tile_origin - camera_center)` in `f64` and
//! uploads that small delta as `f32` per tile uniform. Large Web Mercator coordinates are
//! never subtracted in WGSL.

use std::sync::Arc;
use std::time::{Duration, Instant};

use bytemuck::{Pod, Zeroable};
use d3d_core::OverlayConfig;
use fontdue::Font;
use wgpu::util::DeviceExt;

use crate::RenderError;
use crate::camera::{Camera2D, inverse_web_mercator};
use crate::quality::QualityDecision;
use crate::target::{OffscreenTarget, TARGET_FORMAT, readback_rgba};
use crate::text::{TextRenderer, load_inter_font};
use crate::tiles::{MeshCpuTiles, TileAabb, TileBvh};

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct CameraUniform {
    /// `(viewport_w, viewport_h, pixels_per_meter, _pad)`
    viewport_scale: [f32; 4],
    color: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct TileUniform {
    /// `(tile_origin - camera_center)` computed in f64 on CPU, cast to f32.
    rel_origin: [f32; 2],
    /// Optional scale for preview quad (`1.0, 1.0` for vector tiles).
    half_size: [f32; 2],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct ScreenVert {
    pos: [f32; 2],
    color: [f32; 4],
}

const TILE_WGSL: &str = r#"
struct Camera {
    viewport_scale: vec4<f32>,
    color: vec4<f32>,
};

struct Tile {
    rel_origin: vec2<f32>,
    half_size: vec2<f32>,
};

@group(0) @binding(0) var<uniform> cam: Camera;
@group(1) @binding(0) var<uniform> tile: Tile;

@vertex
fn vs_main(@location(0) local_pos: vec2<f32>) -> @builtin(position) vec4<f32> {
    let world_rel = local_pos + tile.rel_origin;
    let ppm = cam.viewport_scale.z;
    let ndc_x = (world_rel.x * ppm) / (cam.viewport_scale.x * 0.5);
    let ndc_y = (world_rel.y * ppm) / (cam.viewport_scale.y * 0.5);
    return vec4<f32>(ndc_x, ndc_y, 0.0, 1.0);
}

@fragment
fn fs_main() -> @location(0) vec4<f32> {
    return cam.color;
}
"#;

const PREVIEW_WGSL: &str = r#"
struct Camera {
    viewport_scale: vec4<f32>,
    color: vec4<f32>,
};

struct Tile {
    rel_origin: vec2<f32>,
    half_size: vec2<f32>,
};

struct VsOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@group(0) @binding(0) var<uniform> cam: Camera;
@group(1) @binding(0) var<uniform> tile: Tile;
@group(2) @binding(0) var preview_sampler: sampler;
@group(2) @binding(1) var preview_tex: texture_2d<f32>;

@vertex
fn vs_main(@location(0) corner: vec2<f32>) -> VsOut {
    let world_rel = tile.rel_origin + corner * tile.half_size;
    let ppm = cam.viewport_scale.z;
    var out: VsOut;
    out.pos = vec4<f32>(
        (world_rel.x * ppm) / (cam.viewport_scale.x * 0.5),
        (world_rel.y * ppm) / (cam.viewport_scale.y * 0.5),
        0.0,
        1.0
    );
    out.uv = vec2<f32>(corner.x * 0.5 + 0.5, 0.5 - corner.y * 0.5);
    return out;
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    return textureSample(preview_tex, preview_sampler, in.uv);
}
"#;

const OVERLAY_WGSL: &str = r#"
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

struct TileGpu {
    origin: [f64; 2],
    #[allow(dead_code)] // kept for M4b tile picking/diagnostics
    bounds: TileAabb,
    vb: wgpu::Buffer,
    tri_ib: Option<(wgpu::Buffer, u32)>,
    edge_ib: Option<(wgpu::Buffer, u32)>,
    vertex_count: u32,
    uniform_buf: wgpu::Buffer,
    bind_group: wgpu::BindGroup,
    edge_len_p90_m: f64,
    node_spacing_median_m: f64,
}

/// GPU resource shared across layers referencing the same mesh. Supports progressive upload
/// (`upload_next_within_budget`) so opening a 2nd large grid never stalls panning on the 1st.
pub struct MeshGpuResource {
    pub bounds: TileAabb,
    pub bvh: TileBvh,
    pub node_count: usize,
    pub face_count: usize,
    pub edge_count: usize,
    pub global_median_edge_m: f64,
    pub is_geographic: bool,
    pub total_tiles: usize,
    tiles: Vec<Option<TileGpu>>,
    pending_cpu: Option<MeshCpuTiles>,
    next_upload_idx: usize,
    preview_bg: wgpu::BindGroup,
    preview_ub: wgpu::Buffer,
    preview_tile_bg: wgpu::BindGroup,
    #[allow(dead_code)]
    preview_tex: wgpu::Texture,
    pub gpu_bytes: usize,
}

impl MeshGpuResource {
    pub fn uploaded_tiles(&self) -> usize {
        self.next_upload_idx
    }

    pub fn is_fully_uploaded(&self) -> bool {
        self.pending_cpu.is_none()
    }

    pub fn upload_fraction(&self) -> f32 {
        if self.total_tiles == 0 {
            1.0
        } else {
            self.next_upload_idx as f32 / self.total_tiles as f32
        }
    }

    /// Uploads queued tiles onto the GPU within `budget` (default 2–4 ms/frame).
    /// Returns the number of tiles uploaded this call.
    pub fn upload_next_within_budget(
        &mut self,
        renderer: &SceneRenderer,
        device: &wgpu::Device,
        budget: Duration,
    ) -> usize {
        let Some(cpu) = self.pending_cpu.as_ref() else {
            return 0;
        };
        let start = Instant::now();
        let mut uploaded = 0usize;
        while self.next_upload_idx < cpu.tiles.len() {
            let idx = self.next_upload_idx;
            let td = &cpu.tiles[idx];
            let vb = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("d3d-tile-vb"),
                contents: bytemuck::cast_slice(&td.positions),
                usage: wgpu::BufferUsages::VERTEX,
            });
            let mut bytes = std::mem::size_of_val(td.positions.as_slice());
            let tri_ib = if td.tri_indices.is_empty() {
                None
            } else {
                bytes += std::mem::size_of_val(td.tri_indices.as_slice());
                let buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("d3d-tile-tri-ib"),
                    contents: bytemuck::cast_slice(&td.tri_indices),
                    usage: wgpu::BufferUsages::INDEX,
                });
                Some((buf, td.tri_indices.len() as u32))
            };
            let edge_ib = if td.edge_indices.is_empty() {
                None
            } else {
                bytes += std::mem::size_of_val(td.edge_indices.as_slice());
                let buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("d3d-tile-edge-ib"),
                    contents: bytemuck::cast_slice(&td.edge_indices),
                    usage: wgpu::BufferUsages::INDEX,
                });
                Some((buf, td.edge_indices.len() as u32))
            };
            let uniform_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("d3d-tile-ub"),
                contents: bytemuck::bytes_of(&TileUniform {
                    rel_origin: [0.0, 0.0],
                    half_size: [1.0, 1.0],
                }),
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            });
            let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("d3d-tile-bg"),
                layout: &renderer.tile_bgl,
                entries: &[wgpu::BindGroupEntry {
                    binding: 0,
                    resource: uniform_buf.as_entire_binding(),
                }],
            });
            self.gpu_bytes += bytes;
            self.tiles[idx] = Some(TileGpu {
                origin: td.origin,
                bounds: td.bounds,
                vb,
                tri_ib,
                edge_ib,
                vertex_count: td.positions.len() as u32,
                uniform_buf,
                bind_group,
                edge_len_p90_m: td.edge_len_p90_m,
                node_spacing_median_m: td.node_spacing_median_m,
            });
            self.next_upload_idx += 1;
            uploaded += 1;
            if start.elapsed() >= budget {
                break;
            }
        }
        if self.next_upload_idx >= cpu.tiles.len() {
            self.pending_cpu = None;
        }
        uploaded
    }

    /// Synchronously uploads every remaining tile (used by headless CLI/tests/benchmarks).
    pub fn upload_all(&mut self, renderer: &SceneRenderer, device: &wgpu::Device) {
        self.upload_next_within_budget(renderer, device, Duration::from_secs(60));
    }
}

/// Statistics returned by a single rendered frame (drives the `F3` Perf HUD).
#[derive(Debug, Clone, Copy, Default)]
pub struct FrameStats {
    pub visible_tiles: usize,
    pub total_tiles: usize,
    pub uploaded_tiles: usize,
    pub triangles_submitted: u64,
    pub lines_submitted: u64,
    pub used_preview: bool,
    pub drew_edges: bool,
    pub drew_nodes: bool,
    pub sample_count: u32,
    pub gpu_bytes: usize,
}

#[derive(Debug, Clone, Copy)]
pub struct LayerDrawOptions {
    pub draw_fill: bool,
    pub fill_color: [f32; 4],
    pub draw_edges: bool,
    pub edge_color: [f32; 4],
    pub draw_nodes: bool,
    pub node_color: [f32; 4],
    pub force_edges: bool,
    pub force_nodes: bool,
    pub use_preview: bool,
}

impl Default for LayerDrawOptions {
    fn default() -> Self {
        Self {
            draw_fill: true,
            fill_color: [0.13, 0.45, 0.66, 0.95],
            draw_edges: true,
            edge_color: [0.85, 0.92, 0.97, 0.55],
            draw_nodes: false,
            node_color: [0.96, 0.80, 0.35, 0.85],
            force_edges: false,
            force_nodes: false,
            use_preview: true,
        }
    }
}

/// Reusable staging readback buffer (avoids reallocating per screenshot/animation frame).
#[derive(Default)]
pub struct ReadbackRing {
    buffer: Option<wgpu::Buffer>,
    size: u64,
    width: u32,
    height: u32,
    padded_row: u32,
}

impl ReadbackRing {
    pub fn new() -> Self {
        Self::default()
    }

    fn ensure(&mut self, device: &wgpu::Device, width: u32, height: u32) -> (&wgpu::Buffer, u32) {
        let w = width.max(1);
        let h = height.max(1);
        let unpadded = w * 4;
        let align = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
        let padded = unpadded.div_ceil(align) * align;
        let needed = (padded * h) as u64;
        if self.buffer.is_none() || self.size < needed {
            self.buffer = Some(device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("d3d-export-readback"),
                size: needed,
                usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                mapped_at_creation: false,
            }));
            self.size = needed;
        }
        self.width = w;
        self.height = h;
        self.padded_row = padded;
        (self.buffer.as_ref().expect("readback buffer"), padded)
    }
}

struct SamplePipelines {
    fill: wgpu::RenderPipeline,
    edges: wgpu::RenderPipeline,
    nodes: wgpu::RenderPipeline,
    preview: wgpu::RenderPipeline,
    overlay_lines: wgpu::RenderPipeline,
    overlay_tris: wgpu::RenderPipeline,
    text: TextRenderer,
}

/// Pure headless `wgpu` sparse-tile scene renderer (zero egui/window/surface dependencies).
pub struct SceneRenderer {
    #[allow(dead_code)] // kept for M3 scalar bind groups / per-layer uniforms
    camera_bgl: wgpu::BindGroupLayout,
    tile_bgl: wgpu::BindGroupLayout,
    preview_bgl: wgpu::BindGroupLayout,
    preview_sampler: wgpu::Sampler,
    preview_quad_vb: wgpu::Buffer,
    fill_cam_buf: wgpu::Buffer,
    fill_cam_bg: wgpu::BindGroup,
    edge_cam_buf: wgpu::Buffer,
    edge_cam_bg: wgpu::BindGroup,
    node_cam_buf: wgpu::Buffer,
    node_cam_bg: wgpu::BindGroup,
    pipe1: SamplePipelines,
    pipe4: SamplePipelines,
    visible_scratch: Vec<usize>,
    pub dark_theme: bool,
}

fn make_pipelines(
    device: &wgpu::Device,
    camera_bgl: &wgpu::BindGroupLayout,
    tile_bgl: &wgpu::BindGroupLayout,
    preview_bgl: &wgpu::BindGroupLayout,
    font: Arc<Font>,
    sample_count: u32,
) -> SamplePipelines {
    let tile_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("d3d-tile-shader"),
        source: wgpu::ShaderSource::Wgsl(TILE_WGSL.into()),
    });
    let tile_pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("d3d-tile-pl"),
        bind_group_layouts: &[Some(camera_bgl), Some(tile_bgl)],
        immediate_size: 0,
    });
    let pos_vb = wgpu::VertexBufferLayout {
        array_stride: 8,
        step_mode: wgpu::VertexStepMode::Vertex,
        attributes: &[wgpu::VertexAttribute {
            format: wgpu::VertexFormat::Float32x2,
            offset: 0,
            shader_location: 0,
        }],
    };
    let make_tile_pipe = |label: &str, topology: wgpu::PrimitiveTopology| {
        device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some(label),
            layout: Some(&tile_pl),
            vertex: wgpu::VertexState {
                module: &tile_shader,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &[Some(pos_vb.clone())],
            },
            primitive: wgpu::PrimitiveState {
                topology,
                ..Default::default()
            },
            depth_stencil: None,
            multisample: wgpu::MultisampleState {
                count: sample_count,
                mask: !0,
                alpha_to_coverage_enabled: false,
            },
            fragment: Some(wgpu::FragmentState {
                module: &tile_shader,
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
    };

    let preview_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("d3d-preview-shader"),
        source: wgpu::ShaderSource::Wgsl(PREVIEW_WGSL.into()),
    });
    let preview_pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
        label: Some("d3d-preview-pl"),
        bind_group_layouts: &[Some(camera_bgl), Some(tile_bgl), Some(preview_bgl)],
        immediate_size: 0,
    });
    let preview = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
        label: Some("d3d-preview-pipe"),
        layout: Some(&preview_pl),
        vertex: wgpu::VertexState {
            module: &preview_shader,
            entry_point: Some("vs_main"),
            compilation_options: Default::default(),
            buffers: &[Some(pos_vb.clone())],
        },
        primitive: wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::TriangleList,
            ..Default::default()
        },
        depth_stencil: None,
        multisample: wgpu::MultisampleState {
            count: sample_count,
            mask: !0,
            alpha_to_coverage_enabled: false,
        },
        fragment: Some(wgpu::FragmentState {
            module: &preview_shader,
            entry_point: Some("fs_main"),
            compilation_options: Default::default(),
            targets: &[Some(wgpu::ColorTargetState {
                format: TARGET_FORMAT,
                // Preview raster stores premultiplied alpha so empty pixels stay transparent with zero halos.
                blend: Some(wgpu::BlendState::PREMULTIPLIED_ALPHA_BLENDING),
                write_mask: wgpu::ColorWrites::ALL,
            })],
        }),
        multiview_mask: None,
        cache: None,
    });

    let overlay_shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("d3d-overlay-shader"),
        source: wgpu::ShaderSource::Wgsl(OVERLAY_WGSL.into()),
    });
    let overlay_vb = wgpu::VertexBufferLayout {
        array_stride: std::mem::size_of::<ScreenVert>() as wgpu::BufferAddress,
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
    let make_overlay_pipe = |label: &str, topology: wgpu::PrimitiveTopology| {
        device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some(label),
            layout: None,
            vertex: wgpu::VertexState {
                module: &overlay_shader,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &[Some(overlay_vb.clone())],
            },
            primitive: wgpu::PrimitiveState {
                topology,
                ..Default::default()
            },
            depth_stencil: None,
            multisample: wgpu::MultisampleState {
                count: sample_count,
                mask: !0,
                alpha_to_coverage_enabled: false,
            },
            fragment: Some(wgpu::FragmentState {
                module: &overlay_shader,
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
    };

    SamplePipelines {
        fill: make_tile_pipe("d3d-fill", wgpu::PrimitiveTopology::TriangleList),
        edges: make_tile_pipe("d3d-edges", wgpu::PrimitiveTopology::LineList),
        nodes: make_tile_pipe("d3d-nodes", wgpu::PrimitiveTopology::PointList),
        preview,
        overlay_lines: make_overlay_pipe("d3d-overlay-lines", wgpu::PrimitiveTopology::LineList),
        overlay_tris: make_overlay_pipe("d3d-overlay-tris", wgpu::PrimitiveTopology::TriangleList),
        text: TextRenderer::new_for_target(device, sample_count, font),
    }
}

fn uniform_bgl(device: &wgpu::Device, label: &str) -> wgpu::BindGroupLayout {
    device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
        label: Some(label),
        entries: &[wgpu::BindGroupLayoutEntry {
            binding: 0,
            visibility: wgpu::ShaderStages::VERTEX | wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Uniform,
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        }],
    })
}

fn make_cam_buf(
    device: &wgpu::Device,
    bgl: &wgpu::BindGroupLayout,
    label: &str,
) -> (wgpu::Buffer, wgpu::BindGroup) {
    let buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: Some(label),
        contents: bytemuck::bytes_of(&CameraUniform {
            viewport_scale: [1.0, 1.0, 1.0, 0.0],
            color: [1.0, 1.0, 1.0, 1.0],
        }),
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
    });
    let bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some(label),
        layout: bgl,
        entries: &[wgpu::BindGroupEntry {
            binding: 0,
            resource: buf.as_entire_binding(),
        }],
    });
    (buf, bg)
}

impl SceneRenderer {
    pub fn new(device: &wgpu::Device) -> Self {
        let font = load_inter_font();
        let camera_bgl = uniform_bgl(device, "d3d-camera-bgl");
        let tile_bgl = uniform_bgl(device, "d3d-tile-bgl");
        let preview_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("d3d-preview-bgl"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
            ],
        });
        let preview_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("d3d-preview-sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        });
        let quad: [[f32; 2]; 6] = [
            [-1.0, -1.0],
            [1.0, -1.0],
            [1.0, 1.0],
            [-1.0, -1.0],
            [1.0, 1.0],
            [-1.0, 1.0],
        ];
        let preview_quad_vb = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("d3d-preview-quad"),
            contents: bytemuck::cast_slice(&quad),
            usage: wgpu::BufferUsages::VERTEX,
        });
        let (fill_cam_buf, fill_cam_bg) = make_cam_buf(device, &camera_bgl, "d3d-fill-cam");
        let (edge_cam_buf, edge_cam_bg) = make_cam_buf(device, &camera_bgl, "d3d-edge-cam");
        let (node_cam_buf, node_cam_bg) = make_cam_buf(device, &camera_bgl, "d3d-node-cam");
        let pipe1 = make_pipelines(
            device,
            &camera_bgl,
            &tile_bgl,
            &preview_bgl,
            font.clone(),
            1,
        );
        let pipe4 = make_pipelines(device, &camera_bgl, &tile_bgl, &preview_bgl, font, 4);
        Self {
            camera_bgl,
            tile_bgl,
            preview_bgl,
            preview_sampler,
            preview_quad_vb,
            fill_cam_buf,
            fill_cam_bg,
            edge_cam_buf,
            edge_cam_bg,
            node_cam_buf,
            node_cam_bg,
            pipe1,
            pipe4,
            visible_scratch: Vec::with_capacity(256),
            dark_theme: true,
        }
    }

    /// Creates a `MeshGpuResource` with the mipmapped preview raster uploaded immediately
    /// (instant overview feedback) and vector tiles queued for progressive upload.
    pub fn create_mesh_resource(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        cpu: MeshCpuTiles,
    ) -> MeshGpuResource {
        let mip_count = cpu.preview.mips.len() as u32;
        let preview_tex = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("d3d-preview-tex"),
            size: wgpu::Extent3d {
                width: cpu.preview.width.max(1),
                height: cpu.preview.height.max(1),
                depth_or_array_layers: 1,
            },
            mip_level_count: mip_count,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: TARGET_FORMAT,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        let mut preview_bytes = 0usize;
        for (level, (mw, mh, data)) in cpu.preview.mips.iter().enumerate() {
            preview_bytes += data.len();
            queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &preview_tex,
                    mip_level: level as u32,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::All,
                },
                data,
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(mw * 4),
                    rows_per_image: Some(*mh),
                },
                wgpu::Extent3d {
                    width: *mw,
                    height: *mh,
                    depth_or_array_layers: 1,
                },
            );
        }
        let preview_view = preview_tex.create_view(&wgpu::TextureViewDescriptor::default());
        let preview_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("d3d-preview-bg"),
            layout: &self.preview_bgl,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::Sampler(&self.preview_sampler),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(&preview_view),
                },
            ],
        });
        let preview_ub = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("d3d-preview-ub"),
            contents: bytemuck::bytes_of(&TileUniform {
                rel_origin: [0.0, 0.0],
                half_size: [
                    (cpu.preview.bounds.width() * 0.5) as f32,
                    (cpu.preview.bounds.height() * 0.5) as f32,
                ],
            }),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });
        let preview_tile_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("d3d-preview-tile-bg"),
            layout: &self.tile_bgl,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: preview_ub.as_entire_binding(),
            }],
        });

        let total_tiles = cpu.tiles.len();
        let tiles = (0..total_tiles).map(|_| None).collect();
        MeshGpuResource {
            bounds: cpu.bounds,
            bvh: cpu.bvh.clone(),
            node_count: cpu.node_count,
            face_count: cpu.face_count,
            edge_count: cpu.edge_count,
            global_median_edge_m: cpu.global_median_edge_m,
            is_geographic: cpu.is_geographic,
            total_tiles,
            tiles,
            pending_cpu: Some(cpu),
            next_upload_idx: 0,
            preview_bg,
            preview_ub,
            preview_tile_bg,
            preview_tex,
            gpu_bytes: preview_bytes,
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn encode_mesh(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        target: &OffscreenTarget,
        clear: wgpu::Color,
        mesh: &MeshGpuResource,
        camera: &Camera2D,
        opts: &LayerDrawOptions,
        quality: QualityDecision,
        overlays: &OverlayConfig,
    ) -> (wgpu::CommandEncoder, FrameStats) {
        let vw = target.width.max(1) as f32;
        let vh = target.height.max(1) as f32;
        let ppm = camera.pixels_per_meter;
        let pipes = if target.sample_count == 4 {
            &self.pipe4
        } else {
            &self.pipe1
        };

        queue.write_buffer(
            &self.fill_cam_buf,
            0,
            bytemuck::bytes_of(&CameraUniform {
                viewport_scale: [vw, vh, ppm as f32, 0.0],
                color: opts.fill_color,
            }),
        );
        queue.write_buffer(
            &self.edge_cam_buf,
            0,
            bytemuck::bytes_of(&CameraUniform {
                viewport_scale: [vw, vh, ppm as f32, 0.0],
                color: opts.edge_color,
            }),
        );
        queue.write_buffer(
            &self.node_cam_buf,
            0,
            bytemuck::bytes_of(&CameraUniform {
                viewport_scale: [vw, vh, ppm as f32, 0.0],
                color: opts.node_color,
            }),
        );

        let view_bounds = camera.visible_bounds(vw as f64, vh as f64);
        mesh.bvh
            .query_visible(&view_bounds, &mut self.visible_scratch);

        // Update tile uniforms (CPU f64 subtraction → small f32 delta).
        let use_preview = opts.use_preview
            && (!mesh.is_fully_uploaded()
                || (mesh.global_median_edge_m * ppm) < quality.preview_cell_px);
        if use_preview {
            let rel = camera.tile_rel_origin(mesh.bounds.center());
            queue.write_buffer(
                &mesh.preview_ub,
                0,
                bytemuck::bytes_of(&TileUniform {
                    rel_origin: rel,
                    half_size: [
                        (mesh.bounds.width() * 0.5) as f32,
                        (mesh.bounds.height() * 0.5) as f32,
                    ],
                }),
            );
        }
        for &ti in &self.visible_scratch {
            if let Some(tile) = &mesh.tiles[ti] {
                let rel = camera.tile_rel_origin(tile.origin);
                queue.write_buffer(
                    &tile.uniform_buf,
                    0,
                    bytemuck::bytes_of(&TileUniform {
                        rel_origin: rel,
                        half_size: [1.0, 1.0],
                    }),
                );
            }
        }

        let mut stats = FrameStats {
            visible_tiles: self.visible_scratch.len(),
            total_tiles: mesh.total_tiles,
            uploaded_tiles: mesh.uploaded_tiles(),
            used_preview: use_preview,
            sample_count: target.sample_count,
            gpu_bytes: mesh.gpu_bytes,
            ..Default::default()
        };

        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("d3d-scene-encoder"),
        });
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("d3d-scene-pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &target.color_view,
                    depth_slice: None,
                    resolve_target: target.resolve_view.as_ref(),
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(clear),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });

            if use_preview && opts.draw_fill {
                pass.set_pipeline(&pipes.preview);
                pass.set_bind_group(0, &self.fill_cam_bg, &[]);
                pass.set_bind_group(1, &mesh.preview_tile_bg, &[]);
                pass.set_bind_group(2, &mesh.preview_bg, &[]);
                pass.set_vertex_buffer(0, self.preview_quad_vb.slice(..));
                pass.draw(0..6, 0..1);
            } else if opts.draw_fill {
                pass.set_pipeline(&pipes.fill);
                pass.set_bind_group(0, &self.fill_cam_bg, &[]);
                for &ti in &self.visible_scratch {
                    if let Some(tile) = &mesh.tiles[ti]
                        && let Some((ref ib, count)) = tile.tri_ib
                    {
                        pass.set_bind_group(1, &tile.bind_group, &[]);
                        pass.set_vertex_buffer(0, tile.vb.slice(..));
                        pass.set_index_buffer(ib.slice(..), wgpu::IndexFormat::Uint32);
                        pass.draw_indexed(0..count, 0, 0..1);
                        stats.triangles_submitted += (count / 3) as u64;
                    }
                }
            }

            if opts.draw_edges {
                pass.set_pipeline(&pipes.edges);
                pass.set_bind_group(0, &self.edge_cam_bg, &[]);
                for &ti in &self.visible_scratch {
                    if let Some(tile) = &mesh.tiles[ti]
                        && (opts.force_edges
                            || tile.edge_len_p90_m * ppm >= quality.edge_px_threshold)
                        && let Some((ref ib, count)) = tile.edge_ib
                    {
                        pass.set_bind_group(1, &tile.bind_group, &[]);
                        pass.set_vertex_buffer(0, tile.vb.slice(..));
                        pass.set_index_buffer(ib.slice(..), wgpu::IndexFormat::Uint32);
                        pass.draw_indexed(0..count, 0, 0..1);
                        stats.lines_submitted += (count / 2) as u64;
                        stats.drew_edges = true;
                    }
                }
            }

            if opts.draw_nodes {
                pass.set_pipeline(&pipes.nodes);
                pass.set_bind_group(0, &self.node_cam_bg, &[]);
                for &ti in &self.visible_scratch {
                    if let Some(tile) = &mesh.tiles[ti]
                        && (opts.force_nodes
                            || tile.node_spacing_median_m * ppm >= quality.node_px_threshold)
                    {
                        pass.set_bind_group(1, &tile.bind_group, &[]);
                        pass.set_vertex_buffer(0, tile.vb.slice(..));
                        pass.draw(0..tile.vertex_count, 0..1);
                        stats.drew_nodes = true;
                    }
                }
            }

            self.draw_overlays(
                device,
                queue,
                &mut pass,
                pipes,
                camera,
                mesh.is_geographic,
                overlays,
                target.width,
                target.height,
            );
        }

        (encoder, stats)
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_overlays(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        pass: &mut wgpu::RenderPass<'_>,
        pipes: &SamplePipelines,
        camera: &Camera2D,
        is_geographic: bool,
        overlays: &OverlayConfig,
        width: u32,
        height: u32,
    ) {
        let w = width.max(1) as f32;
        let h = height.max(1) as f32;
        let to_ndc = |x: f32, y: f32| -> [f32; 2] { [x / w * 2.0 - 1.0, 1.0 - y / h * 2.0] };
        let scale = (h / 800.0).clamp(0.8, 2.2);
        let fg_u8 = if self.dark_theme {
            [230, 236, 242]
        } else {
            [22, 30, 39]
        };
        let fg_f = if self.dark_theme {
            [0.90, 0.93, 0.95, 0.85]
        } else {
            [0.09, 0.12, 0.15, 0.85]
        };
        let mut line_verts: Vec<ScreenVert> = Vec::new();
        let mut tri_verts: Vec<ScreenVert> = Vec::new();

        // Optional graticule (lightweight screen-space lines for geographic grids).
        if overlays.graticule && is_geographic {
            let b = camera.visible_bounds(w as f64, h as f64);
            let ll0 = inverse_web_mercator(b.min_x, b.min_y);
            let ll1 = inverse_web_mercator(b.max_x, b.max_y);
            let span = (ll1[0] - ll0[0]).abs().max((ll1[1] - ll0[1]).abs());
            let step = nice_step_deg(span / 5.0);
            let gcol = if self.dark_theme {
                [1.0, 1.0, 1.0, 0.14]
            } else {
                [0.0, 0.0, 0.0, 0.12]
            };
            let mut lon = (ll0[0] / step).floor() * step;
            while lon <= ll1[0] {
                let wx = d3d_core::geo::web_mercator_xy(lon, 0.0)[0];
                let sx = camera.world_to_screen([wx, b.min_y], w as f64, h as f64)[0] as f32;
                if sx >= 0.0 && sx <= w {
                    line_verts.push(ScreenVert {
                        pos: to_ndc(sx, 0.0),
                        color: gcol,
                    });
                    line_verts.push(ScreenVert {
                        pos: to_ndc(sx, h),
                        color: gcol,
                    });
                }
                lon += step;
            }
            let mut lat = (ll0[1] / step).floor() * step;
            while lat <= ll1[1] {
                let wy = d3d_core::geo::web_mercator_xy(0.0, lat)[1];
                let sy = camera.world_to_screen([b.min_x, wy], w as f64, h as f64)[1] as f32;
                if sy >= 0.0 && sy <= h {
                    line_verts.push(ScreenVert {
                        pos: to_ndc(0.0, sy),
                        color: gcol,
                    });
                    line_verts.push(ScreenVert {
                        pos: to_ndc(w, sy),
                        color: gcol,
                    });
                }
                lat += step;
            }
        }

        // Optional scale bar (bottom-left, resolution-aware).
        let mut scale_label: Option<(String, f32, f32)> = None;
        if overlays.scale_bar && camera.pixels_per_meter > 0.0 {
            let target_px = 120.0 * scale;
            let raw_m = target_px as f64 / camera.pixels_per_meter;
            let bar_m = nice_metric_length(raw_m);
            let bar_px = (bar_m * camera.pixels_per_meter) as f32;
            let x0 = 20.0 * scale;
            let y0 = h - 22.0 * scale;
            let tick = 5.0 * scale;
            line_verts.push(ScreenVert {
                pos: to_ndc(x0, y0),
                color: fg_f,
            });
            line_verts.push(ScreenVert {
                pos: to_ndc(x0 + bar_px, y0),
                color: fg_f,
            });
            line_verts.push(ScreenVert {
                pos: to_ndc(x0, y0 - tick),
                color: fg_f,
            });
            line_verts.push(ScreenVert {
                pos: to_ndc(x0, y0 + tick * 0.4),
                color: fg_f,
            });
            line_verts.push(ScreenVert {
                pos: to_ndc(x0 + bar_px, y0 - tick),
                color: fg_f,
            });
            line_verts.push(ScreenVert {
                pos: to_ndc(x0 + bar_px, y0 + tick * 0.4),
                color: fg_f,
            });
            let lbl = if bar_m >= 1000.0 {
                format!("{:.0} km", bar_m / 1000.0)
            } else {
                format!("{bar_m:.0} m")
            };
            scale_label = Some((lbl, x0, y0 - 20.0 * scale));
        }

        // Basic M2 colorbar shell (flat placeholder; M3 drives full LUT ramp & ticks).
        if overlays.colorbar {
            let bx = w - 34.0 * scale;
            let by = h * 0.5 - 70.0 * scale;
            let bw = 14.0 * scale;
            let bh = 140.0 * scale;
            let top_c = [0.40, 0.78, 0.85, 0.92];
            let bot_c = [0.07, 0.22, 0.46, 0.92];
            tri_verts.extend_from_slice(&[
                ScreenVert {
                    pos: to_ndc(bx, by),
                    color: top_c,
                },
                ScreenVert {
                    pos: to_ndc(bx + bw, by),
                    color: top_c,
                },
                ScreenVert {
                    pos: to_ndc(bx + bw, by + bh),
                    color: bot_c,
                },
                ScreenVert {
                    pos: to_ndc(bx, by),
                    color: top_c,
                },
                ScreenVert {
                    pos: to_ndc(bx + bw, by + bh),
                    color: bot_c,
                },
                ScreenVert {
                    pos: to_ndc(bx, by + bh),
                    color: bot_c,
                },
            ]);
            let bc = fg_f;
            line_verts.extend_from_slice(&[
                ScreenVert {
                    pos: to_ndc(bx, by),
                    color: bc,
                },
                ScreenVert {
                    pos: to_ndc(bx + bw, by),
                    color: bc,
                },
                ScreenVert {
                    pos: to_ndc(bx + bw, by),
                    color: bc,
                },
                ScreenVert {
                    pos: to_ndc(bx + bw, by + bh),
                    color: bc,
                },
                ScreenVert {
                    pos: to_ndc(bx + bw, by + bh),
                    color: bc,
                },
                ScreenVert {
                    pos: to_ndc(bx, by + bh),
                    color: bc,
                },
                ScreenVert {
                    pos: to_ndc(bx, by + bh),
                    color: bc,
                },
                ScreenVert {
                    pos: to_ndc(bx, by),
                    color: bc,
                },
            ]);
        }

        if !tri_verts.is_empty() {
            let vb = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("d3d-overlay-tri-vb"),
                contents: bytemuck::cast_slice(&tri_verts),
                usage: wgpu::BufferUsages::VERTEX,
            });
            pass.set_pipeline(&pipes.overlay_tris);
            pass.set_vertex_buffer(0, vb.slice(..));
            pass.draw(0..tri_verts.len() as u32, 0..1);
        }
        if !line_verts.is_empty() {
            let vb = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("d3d-overlay-line-vb"),
                contents: bytemuck::cast_slice(&line_verts),
                usage: wgpu::BufferUsages::VERTEX,
            });
            pass.set_pipeline(&pipes.overlay_lines);
            pass.set_vertex_buffer(0, vb.slice(..));
            pass.draw(0..line_verts.len() as u32, 0..1);
        }
        if let Some((lbl, lx, ly)) = scale_label {
            pipes.text.draw_text(
                device,
                queue,
                pass,
                &lbl,
                lx,
                ly,
                12.0 * scale,
                fg_u8,
                width,
                height,
            );
        }
        if overlays.colorbar {
            let bx = w - 82.0 * scale;
            let by = h * 0.5 - 92.0 * scale;
            pipes.text.draw_text(
                device,
                queue,
                pass,
                "mesh (M2)",
                bx,
                by,
                12.0 * scale,
                fg_u8,
                width,
                height,
            );
        }
        if let Some(title) = &overlays.title
            && !title.is_empty()
        {
            pipes.text.draw_text(
                device,
                queue,
                pass,
                title,
                18.0 * scale,
                16.0 * scale,
                18.0 * scale,
                fg_u8,
                width,
                height,
            );
        }
        if let Some(ts) = &overlays.timestamp
            && !ts.is_empty()
        {
            pipes.text.draw_text(
                device,
                queue,
                pass,
                ts,
                18.0 * scale,
                h - 46.0 * scale,
                13.0 * scale,
                fg_u8,
                width,
                height,
            );
        }
    }

    /// Renders a mesh directly into a preallocated `OffscreenTarget` without readback (GUI fast path).
    #[allow(clippy::too_many_arguments)]
    pub fn render_to_target(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        target: &OffscreenTarget,
        clear: wgpu::Color,
        mesh: &MeshGpuResource,
        camera: &Camera2D,
        opts: &LayerDrawOptions,
        quality: QualityDecision,
        overlays: &OverlayConfig,
    ) -> FrameStats {
        let (encoder, stats) = self.encode_mesh(
            device, queue, target, clear, mesh, camera, opts, quality, overlays,
        );
        queue.submit(Some(encoder.finish()));
        stats
    }

    /// Canonical export contract shared by headless tests, `d3d-cli render`, `Ctrl+Shift+S`
    /// screenshots, and Phase 2 animation export. Reuses `target` and `readback`.
    #[allow(clippy::too_many_arguments)]
    pub fn render_frame_to_buffer(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        mesh: &MeshGpuResource,
        camera: &Camera2D,
        opts: &LayerDrawOptions,
        quality: QualityDecision,
        overlays: &OverlayConfig,
        out_size: (u32, u32),
        clear: wgpu::Color,
        target: &mut OffscreenTarget,
        readback: &mut ReadbackRing,
    ) -> Result<(Vec<u8>, FrameStats), RenderError> {
        let (w, h) = (out_size.0.max(1), out_size.1.max(1));
        if !target.matches(w, h, quality.sample_count) {
            *target = OffscreenTarget::new(device, w, h, quality.sample_count);
        }
        let (mut encoder, stats) = self.encode_mesh(
            device, queue, target, clear, mesh, camera, opts, quality, overlays,
        );
        let (buf, padded) = readback.ensure(device, w, h);
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: target.final_texture(),
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: buf,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(padded),
                    rows_per_image: Some(h),
                },
            },
            wgpu::Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: 1,
            },
        );
        queue.submit(Some(encoder.finish()));
        let rgba = readback_rgba(device, buf, w, h, padded)?;
        Ok((rgba, stats))
    }

    /// Convenience wrapper returning tightly packed RGBA8 image bytes (`out_size.0 × out_size.1`).
    #[allow(clippy::too_many_arguments)]
    pub fn render_to_image(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        mesh: &MeshGpuResource,
        camera: &Camera2D,
        opts: &LayerDrawOptions,
        quality: QualityDecision,
        overlays: &OverlayConfig,
        out_size: (u32, u32),
        clear: wgpu::Color,
    ) -> Result<(Vec<u8>, FrameStats), RenderError> {
        let mut target = OffscreenTarget::new(
            device,
            out_size.0.max(1),
            out_size.1.max(1),
            quality.sample_count,
        );
        let mut readback = ReadbackRing::new();
        self.render_frame_to_buffer(
            device,
            queue,
            mesh,
            camera,
            opts,
            quality,
            overlays,
            out_size,
            clear,
            &mut target,
            &mut readback,
        )
    }
}

fn nice_metric_length(raw: f64) -> f64 {
    if raw <= 0.0 || !raw.is_finite() {
        return 100.0;
    }
    let exp = 10.0_f64.powf(raw.log10().floor());
    let f = raw / exp;
    let nice = if f < 1.5 {
        1.0
    } else if f < 3.5 {
        2.0
    } else if f < 7.5 {
        5.0
    } else {
        10.0
    };
    nice * exp
}

fn nice_step_deg(raw: f64) -> f64 {
    for s in [
        0.01, 0.02, 0.05, 0.1, 0.2, 0.5, 1.0, 2.0, 5.0, 10.0, 15.0, 30.0,
    ] {
        if raw <= s {
            return s;
        }
    }
    45.0
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::adapter::{AdapterOptions, GpuContext};
    use crate::quality::QualityGovernor;
    use crate::target::write_png;
    use crate::tiles::build_tiles;
    use d3d_core::{Bbox, Crs, Mesh, MeshMetadata, Quality};
    use std::collections::BTreeMap;

    fn tiny_quad_mesh() -> Mesh {
        Mesh {
            node_xy: vec![
                [0.0, 0.0],
                [100.0, 0.0],
                [200.0, 0.0],
                [0.0, 100.0],
                [100.0, 100.0],
                [200.0, 100.0],
            ],
            node_z: Some(vec![-5.0, -3.0, -1.0, -4.0, -2.0, 0.0]),
            node_z_missing: 0,
            face_offsets: vec![0, 4, 8],
            face_nodes: vec![0, 1, 4, 3, 1, 2, 5, 4],
            edges: vec![[0, 1], [1, 2], [3, 4], [4, 5], [0, 3], [1, 4], [2, 5]],
            bbox: Bbox {
                min_x: 0.0,
                max_x: 200.0,
                min_y: 0.0,
                max_y: 100.0,
            },
            crs: Crs::Projected {
                epsg: None,
                units: "m".into(),
            },
            metadata: MeshMetadata {
                source: None,
                title: None,
                conventions: None,
                history: None,
                container: "synthetic".into(),
                mesh_variable: "mesh2d".into(),
                global_attributes: BTreeMap::new(),
            },
            time_axis: None,
        }
    }

    #[test]
    fn headless_render_to_image_produces_non_blank_deterministic_png() {
        let opts = AdapterOptions {
            backend: Some("cpu".into()),
            ..Default::default()
        };
        let Ok(ctx) = GpuContext::new(&opts) else {
            eprintln!("skipping headless render test: no CPU adapter");
            return;
        };
        let mesh = tiny_quad_mesh();
        let cpu = build_tiles(&mesh, 256);
        let mut renderer = SceneRenderer::new(&ctx.device);
        let mut gpu = renderer.create_mesh_resource(&ctx.device, &ctx.queue, cpu);
        gpu.upload_all(&renderer, &ctx.device);
        let cam = Camera2D::fit_bounds(gpu.bounds, 512.0, 320.0, 0.12);
        let quality = QualityGovernor::default().decide(Quality::Balanced);
        let overlays = OverlayConfig {
            colorbar: true,
            scale_bar: true,
            graticule: false,
            title: Some("M2 Headless Test".into()),
            timestamp: None,
            nan_swatch: false,
        };
        let clear = wgpu::Color {
            r: 0.06,
            g: 0.08,
            b: 0.11,
            a: 1.0,
        };
        let (rgba1, stats) = renderer
            .render_to_image(
                &ctx.device,
                &ctx.queue,
                &gpu,
                &cam,
                &LayerDrawOptions::default(),
                quality,
                &overlays,
                (512, 320),
                clear,
            )
            .expect("render 1");
        let (rgba2, _) = renderer
            .render_to_image(
                &ctx.device,
                &ctx.queue,
                &gpu,
                &cam,
                &LayerDrawOptions::default(),
                quality,
                &overlays,
                (512, 320),
                clear,
            )
            .expect("render 2");
        assert_eq!(rgba1, rgba2, "same adapter must be deterministic");
        let png1 = write_png(512, 320, &rgba1).unwrap();
        let png2 = write_png(512, 320, &rgba2).unwrap();
        assert_eq!(png1, png2, "PNG bytes must match deterministically");
        assert!(stats.triangles_submitted >= 4);
        assert!(stats.drew_edges);
        // Verify non-blank centre pixel (mesh fill differs from clear).
        let mid = ((160 * 512 + 256) * 4) as usize;
        assert!(
            rgba1[mid + 2] > rgba1[mid],
            "centre should be filled blue mesh"
        );
    }
}
