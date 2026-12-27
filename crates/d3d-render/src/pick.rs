//! GPU picking pass (`RG32Uint`, `(face_id, layer_id)`) — non-MSAA 1× scissored at the
//! cursor with explicit background sentinel `layer_id = u32::MAX` so face 0 and layer 0
//! are unambiguously pickable.

use bytemuck::{Pod, Zeroable};
use wgpu::util::DeviceExt;

use crate::camera::Camera2D;
use crate::renderer::MeshGpuResource;

pub const PICK_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rg32Uint;
pub const PICK_SENTINEL_LAYER: u32 = u32::MAX;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct PickCamUniform {
    /// `(viewport_w, viewport_h, pixels_per_meter, _pad)`
    viewport_scale: [f32; 4],
    /// `(layer_id, 0, 0, 0)`
    meta: [u32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct PickTileUniform {
    rel_origin: [f32; 2],
    half_size: [f32; 2],
}

const PICK_WGSL: &str = r#"
struct Camera {
    viewport_scale: vec4<f32>,
    layer_info: vec4<u32>,
};

struct Tile {
    rel_origin: vec2<f32>,
    half_size: vec2<f32>,
};

@group(0) @binding(0) var<uniform> cam: Camera;
@group(1) @binding(0) var<uniform> tile: Tile;

struct VsOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) @interpolate(flat) face_id: u32,
};

@vertex
fn vs_main(@location(0) local_pos: vec2<f32>, @location(1) face_id: u32) -> VsOut {
    let world_rel = local_pos + tile.rel_origin;
    let ppm = cam.viewport_scale.z;
    var out: VsOut;
    out.pos = vec4<f32>(
        (world_rel.x * ppm) / (cam.viewport_scale.x * 0.5),
        (world_rel.y * ppm) / (cam.viewport_scale.y * 0.5),
        0.0,
        1.0
    );
    out.face_id = face_id;
    return out;
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec2<u32> {
    return vec2<u32>(in.face_id, cam.layer_info.x);
}
"#;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PickHit {
    pub face_id: u32,
    pub layer_id: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AsyncPickResult {
    pub token: u64,
    pub cursor_px: (u32, u32),
    pub hit: Option<PickHit>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PickSubmit {
    Submitted,
    NoTileHit,
    RingBusy,
}

const READBACK_RING_LEN: usize = 2;

struct PendingSlot {
    rx: std::sync::mpsc::Receiver<Result<(), wgpu::BufferAsyncError>>,
    token: u64,
    cursor_px: (u32, u32),
    submitted_at: std::time::Instant,
}

struct ReadbackSlot {
    buffer: wgpu::Buffer,
    pending: Option<PendingSlot>,
}

/// Reusable non-MSAA `RG32Uint` 1×1-scissored GPU picker with a 2-slot async staging-buffer ring
/// (non-blocking hover picks) plus a dedicated sync readback buffer (click picks / unit tests).
pub struct FacePicker {
    pipeline: wgpu::RenderPipeline,
    cam_bgl: wgpu::BindGroupLayout,
    tile_bgl: wgpu::BindGroupLayout,
    tex: wgpu::Texture,
    view: wgpu::TextureView,
    width: u32,
    height: u32,
    ring: [ReadbackSlot; READBACK_RING_LEN],
    sync_readback: wgpu::Buffer,
}

fn make_readback_buffer(device: &wgpu::Device, label: &str) -> wgpu::Buffer {
    // 1×1 RG32Uint = 8 bytes, aligned to COPY_BYTES_PER_ROW_ALIGNMENT (256)
    device.create_buffer(&wgpu::BufferDescriptor {
        label: Some(label),
        size: wgpu::COPY_BYTES_PER_ROW_ALIGNMENT as u64,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    })
}

fn decode_pick_hit(data: &[u8]) -> Option<PickHit> {
    if data.len() < 8 {
        return None;
    }
    let face_id = u32::from_le_bytes([data[0], data[1], data[2], data[3]]);
    let layer_id = u32::from_le_bytes([data[4], data[5], data[6], data[7]]);
    if layer_id == PICK_SENTINEL_LAYER {
        None
    } else {
        Some(PickHit { face_id, layer_id })
    }
}

impl FacePicker {
    pub fn new(device: &wgpu::Device, width: u32, height: u32) -> Self {
        let w = width.max(1);
        let h = height.max(1);
        let cam_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("d3d-pick-cam-bgl"),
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
        });
        let tile_bgl = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("d3d-pick-tile-bgl"),
            entries: &[wgpu::BindGroupLayoutEntry {
                binding: 0,
                visibility: wgpu::ShaderStages::VERTEX,
                ty: wgpu::BindingType::Buffer {
                    ty: wgpu::BufferBindingType::Uniform,
                    has_dynamic_offset: false,
                    min_binding_size: None,
                },
                count: None,
            }],
        });
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("d3d-pick-shader"),
            source: wgpu::ShaderSource::Wgsl(PICK_WGSL.into()),
        });
        let pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("d3d-pick-pl"),
            bind_group_layouts: &[Some(&cam_bgl), Some(&tile_bgl)],
            immediate_size: 0,
        });
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("d3d-pick-pipe"),
            layout: Some(&pl),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &[
                    Some(wgpu::VertexBufferLayout {
                        array_stride: 8,
                        step_mode: wgpu::VertexStepMode::Vertex,
                        attributes: &[wgpu::VertexAttribute {
                            format: wgpu::VertexFormat::Float32x2,
                            offset: 0,
                            shader_location: 0,
                        }],
                    }),
                    Some(wgpu::VertexBufferLayout {
                        array_stride: 4,
                        step_mode: wgpu::VertexStepMode::Vertex,
                        attributes: &[wgpu::VertexAttribute {
                            format: wgpu::VertexFormat::Uint32,
                            offset: 0,
                            shader_location: 1,
                        }],
                    }),
                ],
            },
            primitive: wgpu::PrimitiveState::default(),
            depth_stencil: None,
            multisample: wgpu::MultisampleState::default(), // 1× non-MSAA
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_main"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: PICK_FORMAT,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });
        let (tex, view) = make_pick_target(device, w, h);
        let ring = [
            ReadbackSlot {
                buffer: make_readback_buffer(device, "d3d-pick-readback-0"),
                pending: None,
            },
            ReadbackSlot {
                buffer: make_readback_buffer(device, "d3d-pick-readback-1"),
                pending: None,
            },
        ];
        let sync_readback = make_readback_buffer(device, "d3d-pick-sync-readback");
        Self {
            pipeline,
            cam_bgl,
            tile_bgl,
            tex,
            view,
            width: w,
            height: h,
            ring,
            sync_readback,
        }
    }

    pub fn ensure_size(&mut self, device: &wgpu::Device, width: u32, height: u32) {
        let w = width.max(1);
        let h = height.max(1);
        if self.width != w || self.height != h {
            let (tex, view) = make_pick_target(device, w, h);
            self.tex = tex;
            self.view = view;
            self.width = w;
            self.height = h;
        }
    }

    pub fn has_pending(&self) -> bool {
        self.ring.iter().any(|s| s.pending.is_some())
    }

    pub fn oldest_pending_age(&self) -> Option<std::time::Duration> {
        self.ring
            .iter()
            .filter_map(|s| s.pending.as_ref().map(|p| p.submitted_at.elapsed()))
            .max()
    }

    /// Encodes the 1×1 scissored `RG32Uint` pass and copies the cursor pixel into `dst`.
    /// Returns `false` if no tile intersects the cursor pixel (caller treats as background hit).
    #[allow(clippy::too_many_arguments)]
    fn encode_pick(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        camera: &Camera2D,
        viewport_size: (u32, u32),
        cursor_px: (u32, u32),
        layers: &[(u32, &MeshGpuResource)],
        dst: &wgpu::Buffer,
    ) -> bool {
        let (vw, vh) = (viewport_size.0.max(1), viewport_size.1.max(1));
        if cursor_px.0 >= vw || cursor_px.1 >= vh || layers.is_empty() {
            return false;
        }
        self.ensure_size(device, vw, vh);
        let world_pt = camera.screen_to_world(
            [cursor_px.0 as f64 + 0.5, cursor_px.1 as f64 + 0.5],
            vw as f64,
            vh as f64,
        );
        let pt_aabb = crate::tiles::TileAabb {
            min_x: world_pt[0],
            min_y: world_pt[1],
            max_x: world_pt[0],
            max_y: world_pt[1],
        };

        struct DrawEntry {
            cam_bg: wgpu::BindGroup,
            tile_bg: wgpu::BindGroup,
            pos_buf: wgpu::Buffer,
            fid_buf: wgpu::Buffer,
            vcount: u32,
        }
        let mut draws: Vec<DrawEntry> = Vec::new();
        let mut hits = Vec::new();
        for &(layer_id, mesh) in layers {
            mesh.bvh.query_visible(&pt_aabb, &mut hits);
            if hits.is_empty() {
                continue;
            }
            let cam_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("d3d-pick-cam-ub"),
                contents: bytemuck::bytes_of(&PickCamUniform {
                    viewport_scale: [vw as f32, vh as f32, camera.pixels_per_meter as f32, 0.0],
                    meta: [layer_id, 0, 0, 0],
                }),
                usage: wgpu::BufferUsages::UNIFORM,
            });
            let cam_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("d3d-pick-cam-bg"),
                layout: &self.cam_bgl,
                entries: &[wgpu::BindGroupEntry {
                    binding: 0,
                    resource: cam_buf.as_entire_binding(),
                }],
            });
            for &ti in &hits {
                if let Some((pos_buf, fid_buf, vcount, origin)) = mesh.pick_tile_buffers(device, ti)
                {
                    let rel = camera.tile_rel_origin(origin);
                    let tile_buf = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
                        label: Some("d3d-pick-tile-ub"),
                        contents: bytemuck::bytes_of(&PickTileUniform {
                            rel_origin: rel,
                            half_size: [1.0, 1.0],
                        }),
                        usage: wgpu::BufferUsages::UNIFORM,
                    });
                    let tile_bg = device.create_bind_group(&wgpu::BindGroupDescriptor {
                        label: Some("d3d-pick-tile-bg"),
                        layout: &self.tile_bgl,
                        entries: &[wgpu::BindGroupEntry {
                            binding: 0,
                            resource: tile_buf.as_entire_binding(),
                        }],
                    });
                    draws.push(DrawEntry {
                        cam_bg: cam_bg.clone(),
                        tile_bg,
                        pos_buf,
                        fid_buf,
                        vcount,
                    });
                }
            }
        }
        if draws.is_empty() {
            return false;
        }

        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("d3d-pick-encoder"),
        });
        {
            let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("d3d-pick-pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &self.view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        // Sentinel background: (0, u32::MAX) — face 0 and layer 0 are valid hits.
                        load: wgpu::LoadOp::Clear(wgpu::Color {
                            r: 0.0,
                            g: PICK_SENTINEL_LAYER as f64,
                            b: 0.0,
                            a: 0.0,
                        }),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                timestamp_writes: None,
                occlusion_query_set: None,
                multiview_mask: None,
            });
            pass.set_scissor_rect(cursor_px.0, cursor_px.1, 1, 1);
            pass.set_pipeline(&self.pipeline);
            for d in &draws {
                pass.set_bind_group(0, &d.cam_bg, &[]);
                pass.set_bind_group(1, &d.tile_bg, &[]);
                pass.set_vertex_buffer(0, d.pos_buf.slice(..));
                pass.set_vertex_buffer(1, d.fid_buf.slice(..));
                pass.draw(0..d.vcount, 0..1);
            }
        }
        encoder.copy_texture_to_buffer(
            wgpu::TexelCopyTextureInfo {
                texture: &self.tex,
                mip_level: 0,
                origin: wgpu::Origin3d {
                    x: cursor_px.0,
                    y: cursor_px.1,
                    z: 0,
                },
                aspect: wgpu::TextureAspect::All,
            },
            wgpu::TexelCopyBufferInfo {
                buffer: dst,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT),
                    rows_per_image: Some(1),
                },
            },
            wgpu::Extent3d {
                width: 1,
                height: 1,
                depth_or_array_layers: 1,
            },
        );
        queue.submit(Some(encoder.finish()));
        true
    }

    /// Submits a **non-blocking** hover pick using the next free slot in the staging ring.
    #[allow(clippy::too_many_arguments)]
    pub fn submit_pick(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        camera: &Camera2D,
        viewport_size: (u32, u32),
        cursor_px: (u32, u32),
        layers: &[(u32, &MeshGpuResource)],
        token: u64,
    ) -> PickSubmit {
        let Some(slot_idx) = self.ring.iter().position(|s| s.pending.is_none()) else {
            return PickSubmit::RingBusy;
        };
        let dst = self.ring[slot_idx].buffer.clone();
        if !self.encode_pick(
            device,
            queue,
            camera,
            viewport_size,
            cursor_px,
            layers,
            &dst,
        ) {
            return PickSubmit::NoTileHit;
        }
        let (tx, rx) = std::sync::mpsc::channel();
        self.ring[slot_idx]
            .buffer
            .slice(..)
            .map_async(wgpu::MapMode::Read, move |res| {
                let _ = tx.send(res);
            });
        self.ring[slot_idx].pending = Some(PendingSlot {
            rx,
            token,
            cursor_px,
            submitted_at: std::time::Instant::now(),
        });
        PickSubmit::Submitted
    }

    /// Non-blocking drain of completed async hover picks from the staging-buffer ring.
    pub fn poll_picks(&mut self, device: &wgpu::Device) -> Vec<AsyncPickResult> {
        let mut out = Vec::new();
        if !self.has_pending() {
            return out;
        }
        let _ = device.poll(wgpu::PollType::Poll);
        for slot in &mut self.ring {
            let Some(pending) = slot.pending.take() else {
                continue;
            };
            match pending.rx.try_recv() {
                Ok(Ok(())) => {
                    let hit = {
                        let slice = slot.buffer.slice(..);
                        slice
                            .get_mapped_range()
                            .ok()
                            .and_then(|d| decode_pick_hit(&d))
                    };
                    slot.buffer.unmap();
                    out.push(AsyncPickResult {
                        token: pending.token,
                        cursor_px: pending.cursor_px,
                        hit,
                    });
                }
                Ok(Err(_)) | Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    out.push(AsyncPickResult {
                        token: pending.token,
                        cursor_px: pending.cursor_px,
                        hit: None,
                    });
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => {
                    slot.pending = Some(pending);
                }
            }
        }
        out
    }

    /// Synchronous convenience pick (for click selection and unit tests).
    /// Returns `None` when the cursor hits background (`layer_id == PICK_SENTINEL_LAYER`).
    pub fn pick_layers(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        camera: &Camera2D,
        viewport_size: (u32, u32),
        cursor_px: (u32, u32),
        layers: &[(u32, &MeshGpuResource)],
    ) -> Option<PickHit> {
        let dst = self.sync_readback.clone();
        if !self.encode_pick(
            device,
            queue,
            camera,
            viewport_size,
            cursor_px,
            layers,
            &dst,
        ) {
            return None;
        }
        let slice = self.sync_readback.slice(..);
        let (tx, rx) = std::sync::mpsc::channel();
        slice.map_async(wgpu::MapMode::Read, move |res| {
            let _ = tx.send(res);
        });
        let _ = device.poll(wgpu::PollType::wait_indefinitely());
        let ok = rx.recv().ok()?.is_ok();
        if !ok {
            return None;
        }
        let hit = slice
            .get_mapped_range()
            .ok()
            .and_then(|d| decode_pick_hit(&d));
        self.sync_readback.unmap();
        hit
    }
}

fn make_pick_target(
    device: &wgpu::Device,
    width: u32,
    height: u32,
) -> (wgpu::Texture, wgpu::TextureView) {
    let tex = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("d3d-pick-tex"),
        size: wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: PICK_FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let view = tex.create_view(&wgpu::TextureViewDescriptor::default());
    (tex, view)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::adapter::{AdapterOptions, GpuContext};
    use crate::renderer::SceneRenderer;
    use crate::tiles::build_tiles;
    use d3d_core::{Bbox, Crs, Mesh, MeshMetadata};
    use std::collections::BTreeMap;

    fn unit_quads(x_offset: f64) -> Mesh {
        Mesh {
            node_xy: vec![
                [x_offset, 0.0],
                [x_offset + 100.0, 0.0],
                [x_offset + 200.0, 0.0],
                [x_offset, 100.0],
                [x_offset + 100.0, 100.0],
                [x_offset + 200.0, 100.0],
            ],
            node_z: Some(vec![0.0; 6]),
            node_z_missing: 0,
            face_offsets: vec![0, 4, 8],
            face_nodes: vec![0, 1, 4, 3, 1, 2, 5, 4],
            edges: vec![[0, 1], [1, 2], [3, 4], [4, 5], [0, 3], [1, 4], [2, 5]],
            bbox: Bbox {
                min_x: x_offset,
                max_x: x_offset + 200.0,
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
    fn rg32uint_pick_distinguishes_face_0_layer_0_topmost_and_sentinel() {
        let Ok(ctx) = GpuContext::new(&AdapterOptions {
            backend: Some("cpu".into()),
            ..Default::default()
        }) else {
            eprintln!("skipping GPU pick test: no CPU adapter");
            return;
        };
        let renderer = SceneRenderer::new(&ctx.device);
        let m0 = unit_quads(0.0);
        let mut g0 = renderer.create_mesh_resource(&ctx.device, &ctx.queue, build_tiles(&m0, 256));
        g0.upload_all(&renderer, &ctx.device, &ctx.queue);

        let m1 = unit_quads(100.0);
        let mut g1 = renderer.create_mesh_resource(&ctx.device, &ctx.queue, build_tiles(&m1, 256));
        g1.upload_all(&renderer, &ctx.device, &ctx.queue);

        let cam = Camera2D {
            center_x: 150.0,
            center_y: 50.0,
            pixels_per_meter: 1.0,
        };
        let mut picker = FacePicker::new(&ctx.device, 400, 200);
        assert_eq!(
            picker.pick_layers(
                &ctx.device,
                &ctx.queue,
                &cam,
                (400, 200),
                (10, 10),
                &[(0, &g0), (1, &g1)]
            ),
            None
        );
        let h0 = picker.pick_layers(
            &ctx.device,
            &ctx.queue,
            &cam,
            (400, 200),
            (100, 100),
            &[(0, &g0), (1, &g1)],
        );
        assert_eq!(
            h0,
            Some(PickHit {
                face_id: 0,
                layer_id: 0
            })
        );
        let h_top = picker.pick_layers(
            &ctx.device,
            &ctx.queue,
            &cam,
            (400, 200),
            (200, 100),
            &[(0, &g0), (1, &g1)],
        );
        assert_eq!(
            h_top,
            Some(PickHit {
                face_id: 0,
                layer_id: 1
            })
        );

        // Verify non-blocking async staging-buffer ring returns identical hits.
        let sub = picker.submit_pick(
            &ctx.device,
            &ctx.queue,
            &cam,
            (400, 200),
            (200, 100),
            &[(0, &g0), (1, &g1)],
            42,
        );
        assert_eq!(sub, PickSubmit::Submitted);
        let mut got = None;
        for _ in 0..200 {
            let res = picker.poll_picks(&ctx.device);
            if let Some(r) = res.into_iter().next() {
                got = Some(r);
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
        assert_eq!(
            got,
            Some(AsyncPickResult {
                token: 42,
                cursor_px: (200, 100),
                hit: Some(PickHit {
                    face_id: 0,
                    layer_id: 1
                }),
            })
        );
        assert!(!picker.has_pending());
    }
}
