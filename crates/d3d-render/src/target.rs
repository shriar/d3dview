//! Preallocated offscreen render targets (MSAA 1×/4× → optional resolve) and readback.

use crate::RenderError;

/// M0 uses linear `Rgba8Unorm` (required format for egui native textures; sRGB colour
/// management is handled explicitly in M3 colormap/text work). The 2D pass has no depth
/// attachment yet; depth is deferred to M2 when 3D/vector depth testing is introduced.
pub const TARGET_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

pub struct OffscreenTarget {
    pub width: u32,
    pub height: u32,
    pub sample_count: u32,
    /// MSAA attachment when sample_count > 1, otherwise the final color texture.
    pub color: wgpu::Texture,
    pub color_view: wgpu::TextureView,
    /// Resolved non-MSAA texture when sample_count > 1.
    pub resolve: Option<wgpu::Texture>,
    pub resolve_view: Option<wgpu::TextureView>,
}

fn make_texture(
    device: &wgpu::Device,
    width: u32,
    height: u32,
    sample_count: u32,
    label: &str,
) -> (wgpu::Texture, wgpu::TextureView) {
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some(label),
        size: wgpu::Extent3d {
            width: width.max(1),
            height: height.max(1),
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count,
        dimension: wgpu::TextureDimension::D2,
        format: TARGET_FORMAT,
        usage: wgpu::TextureUsages::RENDER_ATTACHMENT
            | wgpu::TextureUsages::TEXTURE_BINDING
            | wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
    });
    let view = texture.create_view(&wgpu::TextureViewDescriptor::default());
    (texture, view)
}

impl OffscreenTarget {
    /// Allocates the target(s) once. Call this on init / real resize / MSAA toggle only.
    pub fn new(device: &wgpu::Device, width: u32, height: u32, sample_count: u32) -> Self {
        assert!(
            sample_count == 1 || sample_count == 4,
            "sample_count must be 1 or 4"
        );
        let (color, color_view) = make_texture(device, width, height, sample_count, "d3d-color");
        let (resolve, resolve_view) = if sample_count > 1 {
            let (t, v) = make_texture(device, width, height, 1, "d3d-resolve");
            (Some(t), Some(v))
        } else {
            (None, None)
        };
        Self {
            width,
            height,
            sample_count,
            color,
            color_view,
            resolve,
            resolve_view,
        }
    }

    pub fn final_texture(&self) -> &wgpu::Texture {
        self.resolve.as_ref().unwrap_or(&self.color)
    }

    pub fn final_view(&self) -> &wgpu::TextureView {
        self.resolve_view.as_ref().unwrap_or(&self.color_view)
    }

    pub fn matches(&self, width: u32, height: u32, sample_count: u32) -> bool {
        self.width == width && self.height == height && self.sample_count == sample_count
    }
}

/// Renders one pass into `target` (MSAA resolve included) without reading back
/// (the fast path used by the GUI to update the egui-registered native texture).
pub fn render_only<F>(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    target: &OffscreenTarget,
    clear: wgpu::Color,
    draw: F,
) -> Result<(), RenderError>
where
    F: FnOnce(&mut wgpu::RenderPass<'_>),
{
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("d3d-offscreen-encoder"),
    });
    {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("d3d-offscreen-pass"),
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
        draw(&mut pass);
    }
    queue.submit(Some(encoder.finish()));
    Ok(())
}

/// Renders one pass into `target` (MSAA resolve included) and reads back tightly packed RGBA8.
pub fn render_to_rgba<F>(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    target: &OffscreenTarget,
    clear: wgpu::Color,
    draw: F,
) -> Result<Vec<u8>, RenderError>
where
    F: FnOnce(&mut wgpu::RenderPass<'_>),
{
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
        label: Some("d3d-offscreen-encoder"),
    });
    {
        let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("d3d-offscreen-pass"),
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
        draw(&mut pass);
    }
    let bytes = readback_after_encoder(device, queue, target, encoder)?;
    Ok(bytes)
}

/// Reads back the final (resolved) texture of `target` as tightly packed RGBA8.
pub fn readback_after_encoder(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    target: &OffscreenTarget,
    mut encoder: wgpu::CommandEncoder,
) -> Result<Vec<u8>, RenderError> {
    let width = target.width.max(1);
    let height = target.height.max(1);
    let unpadded = width * 4;
    let align = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
    let padded = unpadded.div_ceil(align) * align;
    let buffer_size = (padded * height) as u64;
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("d3d-readback"),
        size: buffer_size,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    encoder.copy_texture_to_buffer(
        wgpu::TexelCopyTextureInfo {
            texture: target.final_texture(),
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        wgpu::TexelCopyBufferInfo {
            buffer: &buffer,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(padded),
                rows_per_image: Some(height),
            },
        },
        wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
    );
    queue.submit(Some(encoder.finish()));
    readback_rgba(device, &buffer, width, height, padded)
}

pub fn readback_rgba(
    device: &wgpu::Device,
    buffer: &wgpu::Buffer,
    width: u32,
    height: u32,
    padded_bytes_per_row: u32,
) -> Result<Vec<u8>, RenderError> {
    let slice = buffer.slice(..);
    let (tx, rx) = std::sync::mpsc::channel();
    slice.map_async(wgpu::MapMode::Read, move |res| {
        let _ = tx.send(res);
    });
    device
        .poll(wgpu::PollType::wait_indefinitely())
        .map_err(|e| RenderError::Other(format!("device poll: {e}")))?;
    rx.recv()
        .map_err(|e| RenderError::Other(format!("readback channel: {e}")))?
        .map_err(|e| RenderError::Other(format!("buffer map: {e}")))?;
    let data = slice
        .get_mapped_range()
        .map_err(|e| RenderError::Other(format!("mapped range: {e}")))?;
    let row_bytes = (width * 4) as usize;
    let mut out = Vec::with_capacity(row_bytes * height as usize);
    for row in 0..height as usize {
        let start = row * padded_bytes_per_row as usize;
        out.extend_from_slice(&data[start..start + row_bytes]);
    }
    drop(data);
    buffer.unmap();
    Ok(out)
}

/// Encodes RGBA pixels into PNG bytes (deterministic: no tIME/tEXt chunks).
pub fn write_png(width: u32, height: u32, rgba: &[u8]) -> Result<Vec<u8>, RenderError> {
    let mut out = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut out, width, height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        let mut writer = encoder
            .write_header()
            .map_err(|e| RenderError::Png(e.to_string()))?;
        writer
            .write_image_data(rgba)
            .map_err(|e| RenderError::Png(e.to_string()))?;
    }
    Ok(out)
}

pub fn render_to_png(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    target: &OffscreenTarget,
    clear: wgpu::Color,
    draw: impl FnOnce(&mut wgpu::RenderPass<'_>),
    path: &std::path::Path,
) -> Result<(), RenderError> {
    let rgba = render_to_rgba(device, queue, target, clear, draw)?;
    let png = write_png(target.width.max(1), target.height.max(1), &rgba)?;
    std::fs::write(path, png)?;
    Ok(())
}
