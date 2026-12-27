//! Manual load benchmark + peak RSS probe for the M1 UGRID reader.
use std::path::PathBuf;
use std::time::Instant;

use d3d_core::ReadOptions;
use d3d_core::ugrid::read_ugrid;

fn vm_hwm_kb() -> Option<u64> {
    let status = std::fs::read_to_string("/proc/self/status").ok()?;
    for line in status.lines() {
        if let Some(rest) = line.strip_prefix("VmHWM:") {
            return rest.split_whitespace().next()?.parse().ok();
        }
    }
    None
}

fn main() {
    let path = std::env::args()
        .nth(1)
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from("/mnt/Job/Extra/002 - Research - focus/003 - MSc_Thesis/023 - Grid/test_grid_output/test_water_grid_net.nc")
        });
    let mut events = 0usize;
    let opts = ReadOptions::new().with_progress(|_| {});
    // warm cache + warm code paths
    let _ = read_ugrid(&path, &ReadOptions::default()).expect("load");
    let t0 = Instant::now();
    let mesh = read_ugrid(&path, &opts).expect("load");
    let ms = t0.elapsed().as_secs_f64() * 1000.0;
    let _ = &mut events;
    println!(
        "load_ms={ms:.1} nodes={} faces={} edges={} peak_rss_kb={:?} crs={}",
        mesh.node_count(),
        mesh.face_count(),
        mesh.edge_count(),
        vm_hwm_kb(),
        mesh.crs.label()
    );
}
