//! Background deterministic 2D map animation exporter (`task125` / `task120` GUI half).
//!
//! Renders frames off the UI thread using its own headless `GpuContext` + `SceneRenderer`
//! (zero contention with the live egui canvas) and writes either a PNG sequence or pipes
//! raw RGBA8 frames directly into `ffmpeg` stdin (bounded, cancellable, cleans up partial output).

use std::path::PathBuf;
use std::sync::mpsc::Sender;
use std::time::Instant;

use d3d_core::encoder::{AnimFormat, Encoder, EncoderOptions};
use d3d_core::geo::ScalarLocation;
use d3d_core::mapfile::{MapFileSummary, read_map_time_slice};
use d3d_core::ugrid::read_ugrid;
use d3d_core::{CancelToken, OverlayConfig, Quality, ReadOptions};
use d3d_render::{
    AdapterOptions, Camera2D, DEFAULT_TARGET_FACES, GpuContext, LayerDrawOptions, QualityGovernor,
    ScalarStyle, SceneLayerDraw, SceneRenderer, build_tiles,
};

use crate::export_dialog::{ExportEvent, ExportFormat};

pub struct ExportRequest {
    pub nc_path: PathBuf,
    pub map_summary: MapFileSummary,
    pub var_name: String,
    pub location: ScalarLocation,
    pub style: ScalarStyle,
    pub camera: Camera2D,
    pub frame_in: usize,
    pub frame_out: usize,
    pub stride: usize,
    pub fps: u32,
    pub out_size: (u32, u32),
    pub format: ExportFormat,
    pub crf: u32,
    pub output_path: PathBuf,
    pub colorbar: bool,
    pub timestamp: bool,
    pub title: Option<String>,
    pub scale_bar: bool,
    pub graticule: bool,
    pub clear_color: wgpu::Color,
    pub dark_theme: bool,
}

pub fn spawn_export_job(req: ExportRequest, cancel: CancelToken, tx: Sender<ExportEvent>) {
    std::thread::spawn(move || {
        if let Err(e) = run_export(req, &cancel, &tx) {
            let _ = tx.send(ExportEvent::Failed { error: e });
        }
    });
}

fn run_export(
    req: ExportRequest,
    cancel: &CancelToken,
    tx: &Sender<ExportEvent>,
) -> Result<(), String> {
    let (w, h) = (req.out_size.0.max(2), req.out_size.1.max(2));
    let mut indices = Vec::new();
    let mut i = req.frame_in;
    while i <= req.frame_out {
        indices.push(i);
        i += req.stride.max(1);
    }
    if indices.is_empty() {
        return Err("empty frame range".into());
    }
    let total = indices.len();

    let mesh = read_ugrid(
        &req.nc_path,
        &ReadOptions::new().with_cancel(cancel.clone()),
    )
    .map_err(|e| e.to_string())?;
    let cpu = build_tiles(&mesh, DEFAULT_TARGET_FACES);
    let ctx = GpuContext::new(&AdapterOptions::default()).map_err(|e| e.to_string())?;
    let mut renderer = SceneRenderer::new(&ctx.device);
    renderer.dark_theme = req.dark_theme;
    let mut gpu = renderer.create_mesh_resource(&ctx.device, &ctx.queue, cpu);
    gpu.upload_all(&renderer, &ctx.device, &ctx.queue);
    let uniforms = renderer.create_layer_uniforms(&ctx.device);
    let quality = QualityGovernor::default().decide(Quality::High);

    // Shared deterministic encoder engine (same as `d3d-cli animate`): MP4/WebM/GIF via ffmpeg
    // (two-pass GIF palette, yuv420p BT.709, faststart) or direct PNG sequence fallback.
    let anim_fmt = match req.format {
        ExportFormat::Mp4 => AnimFormat::Mp4,
        ExportFormat::Webm => AnimFormat::Webm,
        ExportFormat::Gif => AnimFormat::Gif,
        ExportFormat::PngSequence => AnimFormat::PngSequence,
    };
    let quality_crf = req.crf.clamp(12, 36) as u8;
    let fps = req.fps.max(1);
    let mut encoder = match Encoder::start(EncoderOptions {
        format: anim_fmt,
        width: w,
        height: h,
        fps,
        quality: quality_crf,
        out_path: req.output_path.clone(),
        ffmpeg_path: None,
    }) {
        Ok(e) => e,
        Err(d3d_core::D3dError::UnsupportedFormat(msg)) if anim_fmt.requires_ffmpeg() => {
            let fallback_dir = if req.output_path.extension().is_some() {
                req.output_path.with_extension("frames")
            } else {
                req.output_path.clone()
            };
            eprintln!(
                "export: {msg}; falling back to PNG sequence {}",
                fallback_dir.display()
            );
            Encoder::start(EncoderOptions {
                format: AnimFormat::PngSequence,
                width: w,
                height: h,
                fps,
                quality: quality_crf,
                out_path: fallback_dir,
                ffmpeg_path: None,
            })
            .map_err(|e| e.to_string())?
        }
        Err(e) => return Err(e.to_string()),
    };

    let t0 = Instant::now();
    for (pos, &frame_idx) in indices.iter().enumerate() {
        if cancel.is_cancelled() {
            encoder.cancel();
            return Err("export cancelled".into());
        }
        let slice = read_map_time_slice(&req.nc_path, &req.var_name, frame_idx)
            .map_err(|e| e.to_string())?;
        gpu.write_scalar_slice(&ctx.queue, req.location, &slice);
        let ts = if req.timestamp {
            req.map_summary
                .time
                .as_ref()
                .and_then(|t| t.iso_utc(frame_idx))
        } else {
            None
        };
        let overlays = OverlayConfig {
            colorbar: req.colorbar,
            scale_bar: req.scale_bar,
            graticule: req.graticule,
            title: req.title.clone().filter(|s| !s.trim().is_empty()),
            timestamp: ts,
            nan_swatch: req.style.show_nan_swatch,
        };
        let opts = LayerDrawOptions {
            draw_fill: req.location != ScalarLocation::Edge,
            draw_edges: req.location == ScalarLocation::Edge,
            draw_nodes: false,
            force_edges: false,
            use_preview: false,
            scalar: req.style.clone(),
            ..Default::default()
        };
        let draw = SceneLayerDraw::Mesh {
            mesh: &gpu,
            uniforms: &uniforms,
            opts: &opts,
        };
        let (rgba, _) = renderer
            .render_layers_to_image(
                &ctx.device,
                &ctx.queue,
                &[draw],
                &req.camera,
                quality,
                &overlays,
                Some(&req.style),
                (w, h),
                req.clear_color,
            )
            .map_err(|e| e.to_string())?;
        encoder.push_frame(&rgba).map_err(|e| e.to_string())?;

        let done = pos + 1;
        let elapsed = t0.elapsed().as_secs_f64();
        let eta_s = if done > 0 {
            elapsed / done as f64 * (total - done) as f64
        } else {
            0.0
        };
        let _ = tx.send(ExportEvent::Progress { done, total, eta_s });
    }
    let report = encoder.finish().map_err(|e| e.to_string())?;
    let _ = tx.send(ExportEvent::Done {
        output: report.out_path,
        frames: report.frames as usize,
    });
    Ok(())
}
