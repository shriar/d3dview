use std::path::PathBuf;

use criterion::{Criterion, criterion_group, criterion_main};
use d3d_core::ReadOptions;
use d3d_core::ugrid::read_ugrid;

fn grid_path() -> Option<PathBuf> {
    if let Ok(p) = std::env::var("D3D_BENCH_GRID") {
        return Some(PathBuf::from(p));
    }
    let default = "/mnt/Job/Extra/002 - Research - focus/003 - MSc_Thesis/023 - Grid/test_grid_output/test_water_grid_net.nc";
    let p = PathBuf::from(default);
    p.exists().then_some(p)
}

fn bench_load(c: &mut Criterion) {
    if let Some(path) = grid_path() {
        let opts = ReadOptions::default();
        let mesh = read_ugrid(&path, &opts).expect("load benchmark grid");
        eprintln!(
            "bench grid: nodes={} faces={} edges={}",
            mesh.node_count(),
            mesh.face_count(),
            mesh.edge_count()
        );
        c.bench_function("read_ugrid_99mb_to_canonical_mesh", |b| {
            b.iter(|| read_ugrid(&path, &opts).expect("load grid"));
        });
    } else {
        c.bench_function("read_ugrid_no_fixture", |b| b.iter(|| 1u32));
    }
}

criterion_group!(benches, bench_load);
criterion_main!(benches);
