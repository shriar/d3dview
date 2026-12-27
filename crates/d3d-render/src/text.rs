//! Renderer-owned overlay text (no egui): fontdue rasterisation of the shared Inter TTF
//! bytes into RGBA, drawn as textured quads by a small wgpu pipeline.

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::Arc;

use bytemuck::{Pod, Zeroable};
use d3d_core::INTER_REGULAR;
use fontdue::{Font, FontSettings};
use wgpu::util::DeviceExt;

use crate::target::TARGET_FORMAT;

pub struct RasterizedText {
    pub width: u32,
    pub height: u32,
    /// RGBA8, straight alpha (rgb tinted, alpha = glyph coverage).
    pub rgba: Vec<u8>,
}

/// Rasterises a single line of text with fontdue into an RGBA8 bitmap.
pub fn rasterize_text(font: &Font, text: &str, px: f32, color: [u8; 3]) -> RasterizedText {
    let px = px.max(1.0);
    let baseline = (px * 1.25).ceil() as i32;
    let canvas_h = (px * 1.7).ceil() as i32;
    let mut pen_x = 0.0f32;
    let mut glyphs = Vec::new();
    let mut max_x = 0i32;
    for ch in text.chars() {
        let (m, bitmap) = font.rasterize(ch, px);
        if m.width > 0 && m.height > 0 {
            max_x = max_x.max(pen_x.floor() as i32 + m.xmin + m.width as i32);
        }
        glyphs.push((pen_x, m, bitmap));
        pen_x += m.advance_width;
    }
    let width = max_x.max(1) as u32;
    let height = canvas_h.max(1) as u32;
    let mut rgba = vec![0u8; (width * height * 4) as usize];
    for (gx, m, bitmap) in glyphs {
        if m.width == 0 || m.height == 0 {
            continue;
        }
        let ox = gx.floor() as i32 + m.xmin;
        let oy = baseline - (m.ymin + m.height as i32);
        for row in 0..m.height {
            let y = oy + row as i32;
            if y < 0 || y >= height as i32 {
                continue;
            }
            for col in 0..m.width {
                let x = ox + col as i32;
                if x < 0 || x >= width as i32 {
                    continue;
                }
                let cov = bitmap[row * m.width + col];
                if cov == 0 {
                    continue;
                }
                let i = ((y as u32 * width + x as u32) * 4) as usize;
                let a = cov;
                if a > rgba[i + 3] {
                    rgba[i] = color[0];
                    rgba[i + 1] = color[1];
                    rgba[i + 2] = color[2];
                    rgba[i + 3] = a;
                }
            }
        }
    }
    RasterizedText {
        width,
        height,
        rgba,
    }
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct TextVertex {
    pos: [f32; 2],
    uv: [f32; 2],
}

const TEXT_WGSL: &str = r#"
struct VsOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_main(@location(0) pos: vec2<f32>, @location(1) uv: vec2<f32>) -> VsOut {
    var out: VsOut;
    out.pos = vec4<f32>(pos, 0.0, 1.0);
    out.uv = uv;
    return out;
}

@group(0) @binding(0) var tex_sampler: sampler;
@group(0) @binding(1) var tex: texture_2d<f32>;

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    return textureSample(tex, tex_sampler, in.uv);
}
"#;

/// Loads the embedded Inter TTF bytes once (shared with `d3d-app`'s egui fonts).
pub fn load_inter_font() -> Arc<Font> {
    Arc::new(
        Font::from_bytes(INTER_REGULAR, FontSettings::default())
            .expect("embedded Inter font must be valid TTF"),
    )
}

#[derive(Hash, PartialEq, Eq)]
struct LabelKey {
    text: String,
    px_tenths: u32,
    color: [u8; 3],
}

struct CachedLabel {
    width: u32,
    height: u32,
    _texture: wgpu::Texture,
    bind_group: wgpu::BindGroup,
}

const MAX_CACHED_LABELS: usize = 256;

/// Renderer-owned text renderer with a bounded label cache (zero fontdue rasterization or
/// texture/bind-group allocation on repeated overlay labels during pan/zoom).
/// Font bytes come once from `d3d_core::INTER_REGULAR` (shared with `d3d-app`'s egui fonts).
pub struct TextRenderer {
    pub font: Arc<Font>,
    pipeline: wgpu::RenderPipeline,
    bind_group_layout: wgpu::BindGroupLayout,
    sampler: wgpu::Sampler,
    cache: RefCell<HashMap<LabelKey, CachedLabel>>,
}

impl TextRenderer {
    pub fn new(
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
        sample_count: u32,
        font: Arc<Font>,
    ) -> Self {
        Self::with_format(device, format, sample_count, font)
    }

    /// Creates the text renderer for the shared offscreen target format.
    pub fn new_for_target(device: &wgpu::Device, sample_count: u32, font: Arc<Font>) -> Self {
        Self::with_format(device, TARGET_FORMAT, sample_count, font)
    }

    fn with_format(
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
        sample_count: u32,
        font: Arc<Font>,
    ) -> Self {
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("d3d-text-shader"),
            source: wgpu::ShaderSource::Wgsl(TEXT_WGSL.into()),
        });
        let bind_group_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("d3d-text-bgl"),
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
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("d3d-text-layout"),
            bind_group_layouts: &[Some(&bind_group_layout)],
            immediate_size: 0,
        });
        let vb_layout = wgpu::VertexBufferLayout {
            array_stride: std::mem::size_of::<TextVertex>() as wgpu::BufferAddress,
            step_mode: wgpu::VertexStepMode::Vertex,
            attributes: &[
                wgpu::VertexAttribute {
                    format: wgpu::VertexFormat::Float32x2,
                    offset: 0,
                    shader_location: 0,
                },
                wgpu::VertexAttribute {
                    format: wgpu::VertexFormat::Float32x2,
                    offset: 8,
                    shader_location: 1,
                },
            ],
        };
        let pipeline = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("d3d-text-pipeline"),
            layout: Some(&pipeline_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &[Some(vb_layout)],
            },
            primitive: wgpu::PrimitiveState {
                topology: wgpu::PrimitiveTopology::TriangleList,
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
                entry_point: Some("fs_main"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: Some(wgpu::BlendState::ALPHA_BLENDING),
                    write_mask: wgpu::ColorWrites::ALL,
                })],
            }),
            multiview_mask: None,
            cache: None,
        });
        let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("d3d-text-sampler"),
            address_mode_u: wgpu::AddressMode::ClampToEdge,
            address_mode_v: wgpu::AddressMode::ClampToEdge,
            address_mode_w: wgpu::AddressMode::ClampToEdge,
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            mipmap_filter: wgpu::MipmapFilterMode::Linear,
            ..Default::default()
        });
        Self {
            font,
            pipeline,
            bind_group_layout,
            sampler,
            cache: RefCell::new(HashMap::new()),
        }
    }

    /// Draws a single line of text with its top-left corner at `(x_px, y_px)` in a
    /// `viewport_w × viewport_h` target (pixels, origin top-left).
    #[allow(clippy::too_many_arguments)]
    pub fn draw_text(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        pass: &mut wgpu::RenderPass<'_>,
        text: &str,
        x_px: f32,
        y_px: f32,
        px_size: f32,
        color: [u8; 3],
        viewport_w: u32,
        viewport_h: u32,
    ) {
        if text.is_empty() {
            return;
        }
        let px_tenths = (px_size.max(1.0) * 10.0).round() as u32;
        let key = LabelKey {
            text: text.to_string(),
            px_tenths,
            color,
        };
        let mut cache = self.cache.borrow_mut();
        if !cache.contains_key(&key) {
            if cache.len() >= MAX_CACHED_LABELS {
                cache.clear();
            }
            let raster = rasterize_text(&self.font, text, px_tenths as f32 * 0.1, color);
            let (w, h) = (raster.width, raster.height);
            if w == 0 || h == 0 {
                return;
            }
            let texture = device.create_texture(&wgpu::TextureDescriptor {
                label: Some("d3d-text-texture"),
                size: wgpu::Extent3d {
                    width: w,
                    height: h,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba8Unorm,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
            });
            queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &texture,
                    mip_level: 0,
                    origin: wgpu::Origin3d::ZERO,
                    aspect: wgpu::TextureAspect::All,
                },
                &raster.rgba,
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(w * 4),
                    rows_per_image: Some(h),
                },
                wgpu::Extent3d {
                    width: w,
                    height: h,
                    depth_or_array_layers: 1,
                },
            );
            let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
            let bind_group = device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("d3d-text-bg"),
                layout: &self.bind_group_layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: wgpu::BindingResource::Sampler(&self.sampler),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: wgpu::BindingResource::TextureView(&view),
                    },
                ],
            });
            cache.insert(
                LabelKey {
                    text: text.to_string(),
                    px_tenths,
                    color,
                },
                CachedLabel {
                    width: w,
                    height: h,
                    _texture: texture,
                    bind_group,
                },
            );
        }
        let Some(entry) = cache.get(&key) else {
            return;
        };
        let (w, h) = (entry.width, entry.height);
        let vw = viewport_w.max(1) as f32;
        let vh = viewport_h.max(1) as f32;
        let left = x_px / vw * 2.0 - 1.0;
        let right = (x_px + w as f32) / vw * 2.0 - 1.0;
        let top = 1.0 - y_px / vh * 2.0;
        let bottom = 1.0 - (y_px + h as f32) / vh * 2.0;
        let vertices = [
            TextVertex {
                pos: [left, top],
                uv: [0.0, 0.0],
            },
            TextVertex {
                pos: [left, bottom],
                uv: [0.0, 1.0],
            },
            TextVertex {
                pos: [right, top],
                uv: [1.0, 0.0],
            },
            TextVertex {
                pos: [right, top],
                uv: [1.0, 0.0],
            },
            TextVertex {
                pos: [left, bottom],
                uv: [0.0, 1.0],
            },
            TextVertex {
                pos: [right, bottom],
                uv: [1.0, 1.0],
            },
        ];
        let vb = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
            label: Some("d3d-text-vb"),
            contents: bytemuck::cast_slice(&vertices),
            usage: wgpu::BufferUsages::VERTEX,
        });
        pass.set_pipeline(&self.pipeline);
        pass.set_bind_group(0, &entry.bind_group, &[]);
        pass.set_vertex_buffer(0, vb.slice(..));
        pass.draw(0..6, 0..1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_inter_rasterizes_non_empty_text() {
        let font = Font::from_bytes(INTER_REGULAR, FontSettings::default()).expect("inter font");
        let out = rasterize_text(&font, "Bathymetry z (m) −20", 28.0, [240, 240, 240]);
        assert!(out.width > 20 && out.height > 10);
        assert!(out.rgba.as_chunks::<4>().0.iter().any(|p| p[3] > 0));
    }
}
