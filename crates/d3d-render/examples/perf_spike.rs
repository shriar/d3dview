//! M0 perf spike: `cargo run --release -p d3d-render --example perf_spike -- <grid.nc> [--adapter NAME] [--backend auto] [--msaa 4] [--frames 120] [--json]`

use std::path::PathBuf;
use std::time::Instant;

use d3d_core::spike_grid::load_spike_mesh;
use d3d_render::{AdapterOptions, GpuContext, run_perf_spike};

fn main() {
    let mut args = std::env::args().skip(1);
    let mut grid: Option<PathBuf> = None;
    let mut adapter: Option<String> = None;
    let mut backend: Option<String> = None;
    let mut msaa: u32 = 4;
    let mut frames: u32 = 120;
    let mut width: u32 = 2560;
    let mut height: u32 = 1440;
    let mut json = false;
    while let Some(a) = args.next() {
        match a.as_str() {
            "--adapter" => adapter = args.next(),
            "--backend" => backend = args.next(),
            "--msaa" => msaa = args.next().and_then(|v| v.parse().ok()).unwrap_or(4),
            "--frames" => frames = args.next().and_then(|v| v.parse().ok()).unwrap_or(120),
            "--width" => width = args.next().and_then(|v| v.parse().ok()).unwrap_or(2560),
            "--height" => height = args.next().and_then(|v| v.parse().ok()).unwrap_or(1440),
            "--json" => json = true,
            other => grid = Some(PathBuf::from(other)),
        }
    }
    let grid = grid.expect("usage: perf_spike <grid.nc> [--adapter NAME] [--backend auto] [--msaa 1|4] [--frames N] [--json]");
    let t0 = Instant::now();
    let mesh = load_spike_mesh(&grid).expect("load spike mesh");
    let load_ms = t0.elapsed().as_secs_f64() * 1000.0;
    let opts = AdapterOptions {
        backend,
        adapter,
        prefer_cpu: false,
    };
    let ctx = match GpuContext::new(&opts) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("error: {e}");
            std::process::exit(6);
        }
    };
    let res = run_perf_spike(&ctx, &mesh, width, height, msaa, frames).expect("perf spike");
    if json {
        let v = serde_json::json!({
            "load_ms": load_ms,
            "result": res,
        });
        println!("{}", serde_json::to_string_pretty(&v).unwrap());
    } else {
        println!(
            "adapter: {} [{}/{}]  target: {}x{} msaa={}x  frames={}  load={:.1}ms\n\
             mesh: nodes={} faces={} edges={} triangles={} line_segments={}\n\
             frame: avg={:.2}ms p50={:.2}ms p95={:.2}ms max={:.2}ms  fps={:.1}",
            res.adapter.name,
            res.adapter.backend,
            res.adapter.device_type,
            res.width,
            res.height,
            res.sample_count,
            res.frames,
            load_ms,
            res.node_count,
            res.face_count,
            res.edge_count,
            res.triangles,
            res.edge_line_segments,
            res.avg_ms,
            res.p50_ms,
            res.p95_ms,
            res.max_ms,
            res.fps
        );
    }
}
