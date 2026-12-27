# d3dview — Delft3D grid viewer (Rust)

Fast, GPU-accelerated Delft3D UGRID (D-Flow FM) grid viewer with a GIS-style
workspace and a headless CLI for agents/CI/scripting.

> Phase 1 target: **Linux only** for now (Windows port deferred to `task122`).
> Phase 1 scope: FM UGRID `*_net.nc` + `.pli` overlays.

## Workspace crates

| Crate | Role |
|---|---|
| `crates/d3d-core` | GUI-free, wgpu-free shared types, NetCDF metadata probe, logging/crash hook, embedded Inter font |
| `crates/d3d-render` | Window-free, egui-free wgpu renderer: offscreen MSAA targets, perf spike, renderer-owned overlay/glyph text |
| `crates/d3d-cli` | Headless CLI (`d3d-cli`), zero GUI dependencies |
| `crates/d3d-app` | GUI `d3dview` (eframe/egui + wgpu), fixed collapsible panels |

Dependency direction: `d3d-core` ← `d3d-render` ← `d3d-cli`; `d3d-app` = core + render + egui.
CI enforces that `d3d-render` and `d3d-cli` contain no `egui`/`eframe`/`winit`/`rfd`/wayland/x11 crates
(`scripts/check_deps.sh`).

## Build (Arch Linux)

```bash
sudo pacman -S netcdf          # netCDF-C (netCDF3 + netCDF4)
sudo pacman -S vulkan-swrast   # optional: llvmpipe software adapter for `--backend cpu` / no-GPU tests
cargo build --release --workspace --examples
```

Headless CLI (works with no display):

```bash
./target/release/d3d-cli --json adapters
./target/release/d3d-cli --backend cpu adapters --json   # lists adapters (CPU entry present when llvmpipe installed)
./target/release/d3d-cli probe "/path/to/test_water_grid_net.nc" --json
./target/release/d3d-cli self-check --json
```

GUI canvas spike:

```bash
./target/release/d3dview
# optional smoke drivers:
D3D_SMOKE_SECS=3 ./target/release/d3dview
D3D_BENCH_FRAMES=120 ./target/release/d3dview
```

Perf spike (M0):

```bash
cargo run --release -p d3d-render --example perf_spike -- \
  "/path/to/test_water_grid_net.nc" --adapter NVIDIA --msaa 4 --json
```

Headless text spike:

```bash
cargo run -p d3d-render --example headless_text -- spike_text.png --msaa 4
```

See `docs/benchmarks.md` for M0 measurements and `docs/adr/0001-panels.md` for the
fixed-panel decision.
