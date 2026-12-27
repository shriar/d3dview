# d3dview — fast Delft3D grid viewer (Rust)

Fast, GPU-accelerated Delft3D **UGRID / D-Flow FM** grid viewer with a GIS-style workspace
and a headless CLI for agents, CI and scripting. One shared engine (`d3d-core` + `d3d-render`)
drives both binaries so GUI screenshots and `d3d-cli render` output are pixel-identical.

> Phase 1 target: **Linux only** for now (Windows port deferred to `task122`).
> Phase 1 scope: FM UGRID `*_net.nc` (NETCDF3_CLASSIC + NETCDF4/HDF5) + `.pli` overlays.

## Binaries

| Binary | Purpose |
|---|---|
| `d3dview` | Desktop GUI (eframe/egui 0.38 + wgpu 30): fixed collapsible panels, layer tree, Inspector, colorbar, picking, statistics, workspace `.d3dv.json`, screenshot export |
| `d3d-cli` | Headless agent/CI CLI (zero GUI dependencies): inspect/stats/validate/query/render/workspace/batch/adapters/self-check/`--describe` |

## Workspace crates

| Crate | Role |
|---|---|
| `crates/d3d-core` | GUI-free, wgpu-free: UGRID/PLI readers, canonical `Mesh`, CRS, geodesic metrics (WGS84 via `geographiclib-rs`), Web Mercator helpers, derived scalars (node z / face area / edge length), stats, CPU spatial query index, workspace types/ops, logging + crash hook, embedded Inter font |
| `crates/d3d-render` | Window-free, egui-free wgpu renderer: sparse occupancy tiles + BVH, per-tile edge/node LOD, premultiplied preview raster, scalar LUT colormaps + stretch, colorbar/overlay text with its own glyph layer, f64 camera, quality governor, `render_frame_to_buffer`/`render_to_image` |
| `crates/d3d-app` | GUI `d3dview`: theme/light+dark, persisted layout (`schema_version:1`), panels, welcome screen, toasts, shortcuts, perf HUD |
| `crates/d3d-cli` | Headless CLI `d3d-cli` (clap) |

Dependency direction: `d3d-core` ← `d3d-render` ← `d3d-cli`; `d3d-app` = core + render + egui/eframe.
CI enforces that `d3d-render` and `d3d-cli` contain no GUI toolkit crates (`scripts/check_deps.sh`;
wgpu-hal's internal `raw-window-handle` + `wayland-sys` transitivity is explicitly allowed).

## Build (Arch Linux)

```bash
sudo pacman -S netcdf          # netCDF-C 4.x (netCDF3 classic + netCDF4/HDF5)
sudo pacman -S vulkan-swrast   # optional: llvmpipe software adapter for `--backend cpu` / no-GPU tests
cargo build --release --workspace --bins --examples
```

Other distros: `libnetcdf-dev` + `mesa-vulkan-drivers` (CI uses `ubuntu-latest`).

## Quick start

GUI:

```bash
./target/release/d3dview path/to/grid_net.nc      # or open via button / drag-drop
# optional smoke/bench drivers:
D3D_SMOKE_SECS=3 ./target/release/d3dview
D3D_BENCH_FRAMES=120 ./target/release/d3dview
```

Headless CLI (no display; works via software Vulkan with `--backend cpu`):

```bash
./target/release/d3d-cli --json --no-timing inspect path/to/grid_net.nc
./target/release/d3d-cli --json stats path/to/grid_net.nc --var z
./target/release/d3d-cli --json query path/to/grid_net.nc --lon 90.0 --lat 21.0
./target/release/d3d-cli --json --backend cpu render path/to/grid_net.nc -o out.png --width 1280 --height 800 --colorbar
./target/release/d3d-cli --describe --json
```

Full CLI contract, exit codes, workspace/batch recipes: [`docs/cli.md`](docs/cli.md) and [`AGENTS.md`](AGENTS.md).

## Supported input

- D-Flow FM UGRID NetCDF grids: `*_net.nc` in **NETCDF4/HDF5** and **NETCDF3_CLASSIC**;
  attribute-driven discovery (`cf_role=mesh_topology`, `face_node_connectivity`,
  `edge_node_connectivity`, `node_coordinates`), `start_index` 0/1, int32/int64/float64
  connectivity, `_FillValue`/NaN/-999/-1 handling, mixed triangles/quads/n-gons, missing edge
  connectivity derived from faces, CRS from grid-mapping attrs / units (EPSG:4326 supported).
- Delft3D `.pli` polylines (multi-block, CRLF/LF, 2–3 columns) as overlays.
- `.d3dv.json` workspaces (`schema_version: 1`, shared between GUI and CLI).
- Out of scope for Phase 1: classic structured `.grd/.enc/.dep`, `*_map.nc` time series and
  animation recording (Phase 2, `task117`/`task120`), grid editing via MeshKernel (Phase 3, `task118`).

## Docs

- [`docs/ux-spec.md`](docs/ux-spec.md) — UX contract (layout, tokens, shortcuts, states)
- [`docs/cli.md`](docs/cli.md) + [`AGENTS.md`](AGENTS.md) — headless CLI / agent guide
- [`docs/benchmarks.md`](docs/benchmarks.md) — measured performance (M0/M2/M3/M5)
- [`docs/adr/0001-panels.md`](docs/adr/0001-panels.md) — fixed collapsible panels decision
- [`docs/usability-test.md`](docs/usability-test.md) — M6 scripted usability checklist

## Testing

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
bash scripts/check_deps.sh
# heavy parity test (1M-face geodesic metrics):
cargo test -p d3d-core --test m1_readers --release real_grids_heavy_metrics -- --ignored
```

Real thesis grids live under `/mnt/Job/Extra/002 - Research - focus/003 - MSc_Thesis`
(override with `D3D_THESIS_DATA`); fixture parity JSONs are generated directly from `.nc` with
`scripts/make_m1_fixtures.py` (never from stale `*_grid_stats.json`).

## Packaging

```bash
bash scripts/package_linux.sh 0.1.0   # dist/d3dview-0.1.0-linux-x86_64.tar.gz (both binaries + docs)
```
