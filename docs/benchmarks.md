# Benchmarks — M0 perf spike (task109)

Machine: Arch Linux (kernel 7.3.10-6-omarchy), Wayland, Intel UHD Graphics 630 + NVIDIA GeForce GTX 1650
(NVIDIA driver 620.85.02, Mesa 26.3.1), 8 cores, 11 GB RAM. Release build (`opt-level=3`,
`lto="fat"`, `codegen-units=1`). Date: 2026-12-28.

## 1. Raw single-buffer map pass (`perf_spike`, 1M-cell grid)

Workload: naive single-buffer draw of the full 99 MB `test_water_grid_net.nc` — **1,046,218 faces →
2,092,436 triangles** (quad split) + **2,148,907 edges → 2,148,907 line segments**, one vertex
buffer + two `u32` index buffers, no tiling/LOD/preview raster. Target **2560×1440**, 240 timed
frames after 6 warm-up frames; each frame is `queue.submit` + `device.poll(Wait)` so the
measurement includes CPU encoding + GPU execution. Warm netCDF read/convert: ~101–106 ms.

| Adapter | Backend | MSAA | Avg ms | p50 ms | p95 ms | Max ms | FPS |
|---|---|---|---|---|---|---|---|
| NVIDIA GeForce GTX 1650 | Vulkan | 1× | **2.27** | 2.24 | 2.70 | 2.83 | 440.1 |
| NVIDIA GeForce GTX 1650 | Vulkan | 4× | **2.01** | 2.01 | 2.15 | 2.23 | 497.4 |
| Intel UHD Graphics 630 | Vulkan | 1× | **10.54** | 9.61 | 12.64 | 14.35 | 94.9 |
| Intel UHD Graphics 630 | Vulkan | 4× | **14.69** | 14.25 | 16.73 | 17.30 | 68.1 |
| llvmpipe (CPU, `--backend cpu`) | Vulkan | 1× | 298.65 | 304.22 | 308.18 | – | 3.3 |
| llvmpipe (CPU, `--backend cpu`) | Vulkan | 4× | 430.74 | 436.72 | 445.48 | – | 2.3 |

Notes:
- GTX 1650: map pass 2.0–2.3 ms — **well inside the 8 ms total-frame budget**; MSAA 4× adds no
  measurable cost at 1440p on this GPU (GPU clocks; measured 4× is even slightly faster than 1×).
- Intel UHD 630: 1× ≈ 10.5 ms (95 fps), 4× ≈ 14.7 ms (68 fps) — **60 fps is reachable on the iGPU
  even with the naive no-tiling pass**, but the 8 ms budget is not met at 4×; the M2 quality
  governor (MSAA 4×→1×, per-tile LOD, sparse tiles + preview raster) is required for iGPU headroom.
- llvmpipe (`--backend cpu`) is the **software fallback for headless CI/agents**, not the speed path;
  it is correct but ~300–430 ms/frame. Locally `vulkan-swrast` was installed to exercise it; CI
  (`ubuntu-latest`) installs `mesa-vulkan-drivers` and asserts a `Cpu` adapter is enumerated.
- The raw map pass excludes egui/UI composition and the upcoming tiling/LOD work; it validates the
  budget feasibility *before* those optimizations, as planned in M0.

## 2. GUI eframe spike (`d3dview`, triangle-only — NOT the 1M-cell benchmark)

`D3D_BENCH_FRAMES=120 ./target/release/d3dview` (vsync `AutoVsync`, frame latency 1, continuous
repaint; scene = 3-vertex gradient triangle + renderer-owned text labels inside the offscreen canvas):

| Adapter | Avg frame ms | p50 ms | p95 ms | FPS | offscreen renders |
|---|---|---|---|---|---|
| GTX 1650 [Vulkan] | 16.60 | 16.73 | 17.76 | 60.3 | 121 |
| Intel UHD 630 [Vulkan] | 16.76 | 16.70 | 17.73 | 59.7 | 121 |

This only verifies the eframe/egui + offscreen-canvas + native-texture path holds vsync; the
1M-cell numbers are in §1. `D3D_ADAPTER` (name substring or index) selects the GUI adapter; verified
`D3D_ADAPTER=Intel` logs/uses `Intel(R) UHD Graphics 630 (CFL GT2) [Vulkan]`.

## 3. Idle smoke (`D3D_SMOKE_SECS=4`)

`smoke: elapsed=4.07s offscreen_renders=2 target_resizes=2` (NVIDIA, release): after the initial
dummy `16×16` target is sized to the canvas (two layout passes: `target_resizes=2` counts the
initial `16×16→canvas` sizing plus the settled layout; this is **not** mid-frame reallocation),
UI timer repaints do **not** re-render the offscreen canvas (offscreen render counter stays at 2).
Normal (non-smoke) runs use render-on-demand only — no repaint timer.

## 4. Headless text + CLI checks (no display)

- `headless_text --backend cpu --msaa 4` with `DISPLAY`/`WAYLAND_DISPLAY` unset → rendered
  `1024×512` RGBA PNG on llvmpipe; also on NVIDIA Vulkan. Text uses the renderer-owned
  fontdue/wgpu layer and the single embedded Inter TTF bytes (`d3d_core::INTER_REGULAR`, shared
  with `d3d-app`'s egui font definitions).
- `d3d-cli probe` reads metadata from both `test_water_grid_net.nc` (NETCDF4/HDF5) and
  `Whole_BoB_v5_net.nc` (NETCDF3_CLASSIC); missing file → exit 5 JSON error.
- `d3d-cli --backend cpu adapters --json` lists `llvmpipe (LLVM 23.1.5, 256 bits) [Vulkan/Cpu]`.
- `scripts/check_deps.sh`: `d3d-render` and `d3d-cli` contain no GUI toolkit crates
  (wgpu-hal's internal `raw-window-handle` + `wayland-sys` transitivity is explicitly allowed).

## 5. M0 caveats / deferred to later milestones

- Offscreen target is `Rgba8Unorm` (linear; format required by egui native texture registration);
  explicit sRGB colour management is part of M3 colormap/text work.
- `TextRenderer::draw_text` currently allocates a small texture + vertex buffer per call — a
  throwaway M0 spike; M2 replaces it with a cached glyph atlas/label cache.
- 2D pass has no depth attachment; depth is deferred to M2 when 3D/vector depth testing arrives.
- Production reader (M1) replaces the M0 `spike_grid` NetCDF loader; tiling/LOD/preview raster
  (M2) supersede the naive single-buffer draw benchmarked in §1.
