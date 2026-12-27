//! M2 tiled renderer benchmark: measures sparse-tile build, preview raster, progressive
//! GPU upload, and 1440p render speed on the 99 MB test grid.
//!
//! `cargo run --release -p d3d-render --example m2_bench -- <grid.nc> [--adapter NAME] [--backend auto] [--msaa 1|4] [--frames 120]`

use std::path::PathBuf;
use std::time::{Duration, Instant};

use d3d_core::OverlayConfig;
use d3d_core::Quality;
use d3d_core::ReadOptions;
use d3d_core::ugrid::read_ugrid;
use d3d_render::{
    AdapterOptions, Camera2D, DEFAULT_TARGET_FACES, GpuContext, LayerDrawOptions, OffscreenTarget,
    QualityGovernor, SceneRenderer, build_tiles,
};

fn main() {
    let mut args = std::env::args().skip(1);
    let mut grid: Option<PathBuf> = None;
    let mut adapter: Option<String> = None;
    let mut backend: Option<String> = None;
    let mut msaa: u32 = 4;
    let mut frames: u32 = 120;
    while let Some(a) = args.next() {
        match a.as_str() {
            "--adapter" => adapter = args.next(),
            "--backend" => backend = args.next(),
            "--msaa" => msaa = args.next().and_then(|v| v.parse().ok()).unwrap_or(4),
            "--frames" => frames = args.next().and_then(|v| v.parse().ok()).unwrap_or(120),
            other => grid = Some(PathBuf::from(other)),
        }
    }
    let grid = grid.expect(
        "usage: m2_bench <grid.nc> [--adapter NAME] [--backend auto] [--msaa 1|4] [--frames N]",
    );
    let t0 = Instant::now();
    let mesh = read_ugrid(&grid, &ReadOptions::new()).expect("read_ugrid");
    let read_ms = t0.elapsed().as_secs_f64() * 1000.0;

    let t1 = Instant::now();
    let cpu = build_tiles(&mesh, DEFAULT_TARGET_FACES);
    let tile_ms = t1.elapsed().as_secs_f64() * 1000.0;
    let tile_count = cpu.tiles.len();
    let empty_tiles = cpu.tiles.iter().filter(|t| t.face_count == 0).count();

    let ctx = GpuContext::new(&AdapterOptions {
        backend,
        adapter,
        prefer_cpu: false,
    })
    .expect("GPU context");
    let mut renderer = SceneRenderer::new(&ctx.device);
    let t2 = Instant::now();
    let mut gpu = renderer.create_mesh_resource(&ctx.device, &ctx.queue, cpu);
    let mut upload_frames = 0u32;
    while !gpu.is_fully_uploaded() {
        gpu.upload_next_within_budget(&renderer, &ctx.device, &ctx.queue, Duration::from_millis(3));
        upload_frames += 1;
    }
    let upload_ms = t2.elapsed().as_secs_f64() * 1000.0;

    let (w, h) = (2560u32, 1440u32);
    let target = OffscreenTarget::new(&ctx.device, w, h, msaa);
    let clear = wgpu::Color {
        r: 0.06,
        g: 0.07,
        b: 0.09,
        a: 1.0,
    };
    let cam_fit = Camera2D::fit_bounds(gpu.bounds, w as f64, h as f64, 0.04);
    let cam_zoom = Camera2D {
        center_x: cam_fit.center_x,
        center_y: cam_fit.center_y,
        pixels_per_meter: 0.08, // zoomed-in so edges are visible
    };
    let q = QualityGovernor::default().decide(if msaa == 4 {
        Quality::High
    } else {
        Quality::Balanced
    });
    let opts = LayerDrawOptions::default();
    let overlays = OverlayConfig {
        colorbar: true,
        scale_bar: true,
        graticule: false,
        title: None,
        timestamp: None,
        nan_swatch: false,
    };

    for (label, cam) in [("overview_fit", &cam_fit), ("zoomed_edges", &cam_zoom)] {
        for _ in 0..5 {
            renderer.render_to_target(
                &ctx.device,
                &ctx.queue,
                &target,
                clear,
                &gpu,
                cam,
                &opts,
                q,
                &overlays,
            );
            let _ = ctx.device.poll(wgpu::PollType::wait_indefinitely());
        }
        let mut times = Vec::with_capacity(frames as usize);
        let mut last_stats = d3d_render::FrameStats::default();
        for _ in 0..frames {
            let tf = Instant::now();
            last_stats = renderer.render_to_target(
                &ctx.device,
                &ctx.queue,
                &target,
                clear,
                &gpu,
                cam,
                &opts,
                q,
                &overlays,
            );
            let _ = ctx.device.poll(wgpu::PollType::wait_indefinitely());
            times.push(tf.elapsed().as_secs_f64() * 1000.0);
        }
        times.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        let avg = times.iter().sum::<f64>() / times.len().max(1) as f64;
        let p95 = times[((times.len() - 1) as f64 * 0.95).round() as usize];
        println!(
            "{label}: adapter={} msaa={msaa}x avg={avg:.2}ms p95={p95:.2}ms fps={:.1} tiles={}/{} preview={} tris={} lines={} gpu_mb={:.1}",
            ctx.report.name,
            if avg > 0.0 { 1000.0 / avg } else { 0.0 },
            last_stats.visible_tiles,
            last_stats.total_tiles,
            last_stats.used_preview,
            last_stats.triangles_submitted,
            last_stats.lines_submitted,
            last_stats.gpu_bytes as f64 / (1024.0 * 1024.0)
        );
    }
    println!(
        "load: read_ugrid={read_ms:.1}ms build_tiles={tile_ms:.1}ms upload_3ms_budget={upload_ms:.1}ms ({upload_frames} slices) tiles={tile_count} empty={empty_tiles}"
    );
}
