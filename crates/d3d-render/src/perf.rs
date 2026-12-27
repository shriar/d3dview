//! M0 naive single-buffer perf spike: 1M-cell mesh fill + edges at 1440p, MSAA 1×/4×.

use std::time::Instant;

use d3d_core::spike_grid::SpikeMesh;
use serde::{Deserialize, Serialize};

use crate::RenderError;
use crate::adapter::{AdapterReport, GpuContext};
use crate::target::{OffscreenTarget, TARGET_FORMAT, render_to_rgba};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PerfResult {
    pub adapter: AdapterReport,
    pub width: u32,
    pub height: u32,
    pub sample_count: u32,
    pub frames: u32,
    pub avg_ms: f64,
    pub p50_ms: f64,
    pub p95_ms: f64,
    pub max_ms: f64,
    pub fps: f64,
    pub node_count: usize,
    pub face_count: usize,
    pub edge_count: usize,
    pub triangles: usize,
    pub edge_line_segments: usize,
}

const PERF_WGSL: &str = r#"
@vertex
fn vs_main(@location(0) pos: vec2<f32>) -> @builtin(position) vec4<f32> {
    return vec4<f32>(pos, 0.0, 1.0);
}

@fragment
fn fs_fill() -> @location(0) vec4<f32> {
    return vec4<f32>(0.08, 0.42, 0.60, 1.0);
}

@fragment
fn fs_edge() -> @location(0) vec4<f32> {
    return vec4<f32>(0.88, 0.93, 0.97, 1.0);
}
"#;

fn percentile(sorted: &[f64], p: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    let idx = ((sorted.len() - 1) as f64 * p).round() as usize;
    sorted[idx.min(sorted.len() - 1)]
}

pub fn run_perf_spike(
    ctx: &GpuContext,
    mesh: &SpikeMesh,
    width: u32,
    height: u32,
    sample_count: u32,
    frames: u32,
) -> Result<PerfResult, RenderError> {
    // Convert local metre positions once into clip-space (f32) fitting the viewport.
    let max_abs_x = mesh
        .node_positions
        .iter()
        .map(|p| p[0].abs())
        .fold(0.0f32, f32::max)
        .max(1.0);
    let max_abs_y = mesh
        .node_positions
        .iter()
        .map(|p| p[1].abs())
        .fold(0.0f32, f32::max)
        .max(1.0);
    // Uniform metres→pixels scale (preserve geographic aspect within the 1440p target).
    let half_w = (width as f32 * 0.5).max(1.0);
    let half_h = (height as f32 * 0.5).max(1.0);
    let px_per_m = (half_w / max_abs_x).min(half_h / max_abs_y) * 0.98;
    let ndc: Vec<[f32; 2]> = mesh
        .node_positions
        .iter()
        .map(|p| [(p[0] * px_per_m) / half_w, (p[1] * px_per_m) / half_h])
        .collect();

    let device = &ctx.device;
    let queue = &ctx.queue;

    let vertex_buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("perf-vertices"),
        size: (ndc.len() * std::mem::size_of::<[f32; 2]>()) as u64,
        usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    queue.write_buffer(&vertex_buffer, 0, bytemuck::cast_slice(&ndc));

    let make_index_buffer = |label: &str, data: &[u32]| {
        device.create_buffer(&wgpu::BufferDescriptor {
            label: Some(label),
            size: std::mem::size_of_val(data) as u64,
            usage: wgpu::BufferUsages::INDEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        })
    };
    let tri_buffer = make_index_buffer("perf-tri-indices", &mesh.triangle_indices);
    if !mesh.triangle_indices.is_empty() {
        queue.write_buffer(&tri_buffer, 0, bytemuck::cast_slice(&mesh.triangle_indices));
    }
    let edge_buffer = make_index_buffer("perf-edge-indices", &mesh.edge_indices);
    if !mesh.edge_indices.is_empty() {
        queue.write_buffer(&edge_buffer, 0, bytemuck::cast_slice(&mesh.edge_indices));
    }

    let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
        label: Some("perf-shader"),
        source: wgpu::ShaderSource::Wgsl(PERF_WGSL.into()),
    });
    let vb_layout = wgpu::VertexBufferLayout {
        array_stride: 8,
        step_mode: wgpu::VertexStepMode::Vertex,
        attributes: &[wgpu::VertexAttribute {
            format: wgpu::VertexFormat::Float32x2,
            offset: 0,
            shader_location: 0,
        }],
    };
    let make_pipeline = |label: &str, topology: wgpu::PrimitiveTopology, fs_entry: &str| {
        device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some(label),
            layout: None,
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &[Some(vb_layout.clone())],
            },
            primitive: wgpu::PrimitiveState {
                topology,
                strip_index_format: None,
                front_face: wgpu::FrontFace::Ccw,
                cull_mode: None,
                unclipped_depth: false,
                polygon_mode: wgpu::PolygonMode::Fill,
                conservative: false,
            },
            depth_stencil: None,
            multisample: wgpu::MultisampleState {
                count: sample_count,
                mask: !0,
                alpha_to_coverage_enabled: false,
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some(fs_entry),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: TARGET_FORMAT,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        })
    };
    let fill_pipeline = make_pipeline(
        "perf-fill",
        wgpu::PrimitiveTopology::TriangleList,
        "fs_fill",
    );
    let edge_pipeline = make_pipeline("perf-edges", wgpu::PrimitiveTopology::LineList, "fs_edge");

    let target = OffscreenTarget::new(device, width, height, sample_count);
    let clear = wgpu::Color {
        r: 0.06,
        g: 0.07,
        b: 0.09,
        a: 1.0,
    };

    let render_one = |do_readback: bool| -> Result<(), RenderError> {
        if do_readback {
            let rgba = render_to_rgba(device, queue, &target, clear, |pass| {
                if !mesh.triangle_indices.is_empty() {
                    pass.set_pipeline(&fill_pipeline);
                    pass.set_vertex_buffer(0, vertex_buffer.slice(..));
                    pass.set_index_buffer(tri_buffer.slice(..), wgpu::IndexFormat::Uint32);
                    pass.draw_indexed(0..mesh.triangle_indices.len() as u32, 0, 0..1);
                }
                if !mesh.edge_indices.is_empty() {
                    pass.set_pipeline(&edge_pipeline);
                    pass.set_vertex_buffer(0, vertex_buffer.slice(..));
                    pass.set_index_buffer(edge_buffer.slice(..), wgpu::IndexFormat::Uint32);
                    pass.draw_indexed(0..mesh.edge_indices.len() as u32, 0, 0..1);
                }
            })?;
            let _ = rgba.len();
        } else {
            let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("perf-encoder"),
            });
            {
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("perf-pass"),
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
                if !mesh.triangle_indices.is_empty() {
                    pass.set_pipeline(&fill_pipeline);
                    pass.set_vertex_buffer(0, vertex_buffer.slice(..));
                    pass.set_index_buffer(tri_buffer.slice(..), wgpu::IndexFormat::Uint32);
                    pass.draw_indexed(0..mesh.triangle_indices.len() as u32, 0, 0..1);
                }
                if !mesh.edge_indices.is_empty() {
                    pass.set_pipeline(&edge_pipeline);
                    pass.set_vertex_buffer(0, vertex_buffer.slice(..));
                    pass.set_index_buffer(edge_buffer.slice(..), wgpu::IndexFormat::Uint32);
                    pass.draw_indexed(0..mesh.edge_indices.len() as u32, 0, 0..1);
                }
            }
            queue.submit(Some(encoder.finish()));
            device
                .poll(wgpu::PollType::wait_indefinitely())
                .map_err(|e| RenderError::Other(format!("poll: {e}")))?;
        }
        Ok(())
    };

    // Warm-up (shader/pipeline/upload + one readback to validate the target).
    render_one(true)?;
    for _ in 0..5 {
        render_one(false)?;
    }

    let mut times = Vec::with_capacity(frames as usize);
    for _ in 0..frames {
        let t0 = Instant::now();
        render_one(false)?;
        times.push(t0.elapsed().as_secs_f64() * 1000.0);
    }
    times.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let avg = times.iter().sum::<f64>() / times.len().max(1) as f64;

    Ok(PerfResult {
        adapter: ctx.report.clone(),
        width,
        height,
        sample_count,
        frames,
        avg_ms: avg,
        p50_ms: percentile(&times, 0.50),
        p95_ms: percentile(&times, 0.95),
        max_ms: times.last().copied().unwrap_or(0.0),
        fps: if avg > 0.0 { 1000.0 / avg } else { 0.0 },
        node_count: mesh.node_count,
        face_count: mesh.face_count,
        edge_count: mesh.edge_count,
        triangles: mesh.triangle_indices.len() / 3,
        edge_line_segments: mesh.edge_indices.len() / 2,
    })
}
