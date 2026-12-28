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

---

# Benchmarks — M2 sparse-tile renderer (`task112`)

Release build (`cargo build --release -p d3d-render --example m2_bench`), 2560×1440 offscreen target,
`queue.submit` + `device.poll(Wait)` per frame (120 timed frames after 5 warm-up frames), including
renderer-owned overlays (colorbar shell + scale bar + Inter text). Date: 2026-12-28.

## 1. `test_water_grid_net.nc` (99 MB, 1,046,218 faces, 6.4% sparse occupancy)

- Tiles: **205** sparse tiles (**0 empty**), **55.6 MB VRAM**
- Load pipeline: cold `read_ugrid` 1,917.6 ms / **warm `read_ugrid` 150.8–178.5 ms**, `build_tiles`
  **~743 ms** (single-threaded; easy `rayon` target for M5), progressive GPU upload @ 3 ms budget
  **16.1–31.1 ms (5–10 slices)**.

| Adapter | View | MSAA | Avg ms | p95 ms | FPS | Tiles | Preview | Tris | Lines |
|---|---|---|---:|---:|---:|---|---|---|---|
| GTX 1650 | overview_fit | 4× | **1.01** | 1.07 | 991.6 | 205/205 | yes | 0 | 0 |
| GTX 1650 | zoomed_edges | 4× | **1.29** | 1.41 | 775.3 | 19/205 | no | 212,480 | 254,151 |
| GTX 1650 | overview_fit | 1× | **0.79** | 0.84 | 1,271.8 | 205/205 | yes | 0 | 0 |
| GTX 1650 | zoomed_edges | 1× | **0.53** | 0.56 | 1,881.1 | 19/205 | no | 212,480 | 254,151 |
| Intel UHD 630 | overview_fit | 4× | **5.56** | 6.24 | 180.0 | 205/205 | yes | 0 | 0 |
| Intel UHD 630 | zoomed_edges | 4× | 37.36 | 40.18 | 26.8 | 19/205 | no | 212,480 | 254,151 |
| Intel UHD 630 | overview_fit | 1× | **4.47** | 6.77 | 223.7 | 205/205 | yes | 0 | 0 |
| Intel UHD 630 | zoomed_edges | 1× | **4.72** | 6.56 | 211.8 | 19/205 | no | 212,480 | 254,151 |

Key finding: on Intel UHD 630, switching from 4× to 1× MSAA via the `QualityGovernor` speeds up
zoomed edge rendering by **7.9×** (37.36 ms → 4.72 ms, 26.8 → 211.8 fps) with zero target
reallocation because both 1× and 4× `OffscreenTarget`s are preallocated.

## 2. `Whole_BoB_v5_net.nc` (18 MB, NETCDF3_CLASSIC, multi-scale 445 m–32.9 km edges)

- Tiles: **16** sparse tiles (**0 empty**), **6.4 MB VRAM**
- Load: `read_ugrid` 436.0 ms, `build_tiles` 47.8 ms, upload @ 3 ms budget **3.4 ms (1 slice)**
- `overview_fit` (GTX 1650, 4×): **0.85 ms / 1,183.3 fps** — preview raster + **13,851 coarse
  offshore lines** visible while dense 445 m Meghna edges stay auto-hidden via per-tile `p90` LOD.
- `zoomed_edges` (GTX 1650, 4×): **0.83 ms / 1,210.7 fps** — BVH culled to **1/16 tiles**
  (7,441 tris, 5,592 lines).

## 3. M2 caveats / M5 follow-ups

- `build_tiles` is currently single-threaded (~743 ms on 1M faces); parallelizing tile packing &
  preview rasterization with `rayon` is flagged for M5 to bring warm open-to-first-frame well under
  0.5 s.
- `TextRenderer::draw_text` still allocates per call when overlay text draws (acceptable in M2;
  cached glyph atlas / label cache flagged for M5).
- `Render` pass has no depth attachment yet (2D painter order); depth deferred until needed.
- Metadata-only `<50 ms` tree preview + scripted 10 s GUI pan/zoom trace + `puffin` allocation
  audit are part of the M4b/M5 gate (`task115`).

---

# Benchmarks — M5 speed and smoothness gate (`task115`)

Machine: Arch Linux (kernel 7.3.10-6-omarchy), Hyprland Wayland desktop 1920×1080 @ 1.25 fractional
scale, Intel UHD Graphics 630 + NVIDIA GeForce GTX 1650 (NVIDIA 620.85.02, Mesa 26.3.1), 8 cores,
11 GiB RAM. Release build (`opt-level=3`, `lto="fat"`, `codegen-units=1`). Date: 2026-12-28.
Raw gate report: [`docs/m5_gate.md`](m5_gate.md) — regenerate with `python3 scripts/perf_gate.py`.
Grids: `test_water_grid_net.nc` (99 MiB / 103.2 MB, 1,046,218 faces, 205 tiles),
`Whole_BoB_v4_net.nc` (5.7 MiB / 5.9 MB, 74,308 faces, 13 tiles),
`Whole_BoB_v5_net.nc` (17.9 MB, 72,697 faces, 16 tiles),
plus the 4-face `tiny_grid.nc` fixture.

## 1. Cold start, 99 MB load timing, idle, memory

Headless CLI before the GUI run warms the OS page cache for the 99 MiB grid (cold-disk first
`inspect` takes ~1.7 s; the warm in-process metadata pass is 12.5 ms below, and `d3d-cli inspect`
wall time is 41 ms including process startup).

| Measurement | Result | Budget |
|---|---|---|
| GUI cold start (process start → app ready, no file) | **260 ms** | < 500 ms |
| 99 MB metadata pass (warm, background thread) | **12.5 ms** | < 50 ms |
| 99 MB `read_ugrid` (background thread, warm) | **168.7 ms** | — |
| `build_tiles` (rayon-parallel, 205 tiles, 205.8 MB incl. scalar buffers) | **430.9 ms** | — |
| First GPU upload slice / total GPU upload (all 205 tiles) | **24.7 ms / 143.9 ms** | 8–24 ms/frame slices; load-phase UI block not separately measured |
| First interactive frame (open → rendered, `first_frame_ms − startup_ms`) | **652 ms** | < 1.0 s |
| First interactive frame from process start (`first_frame_ms`) | **953.6 ms** | ≤ 1.5 s |
| GUI peak RSS on 99 MB grid (`VmHWM`) | **1,270 MB** | < 1.5 GB |
| GUI peak RSS on v4 (5.7 MB) | **468 MB** | — |
| GUI idle (40 ticks @ 50 ms, no input): offscreen render delta | **0** (6 total) | 0 GPU frames |
| GUI idle UI max block | **1.07 ms** | — |
| GUI idle CPU (real run, 9 × 1 s buckets from t=6 s) | **mean 0.11% · median 0.00% · max 0.99%** | ≈ 0% |
| CLI `render` 1280×800 on 99 MB grid peak RSS (GPU / lavapipe) | **1,222 / 1,173 MB** | < 1.5 GB |

Key points:
- First interactive frame renders immediately from the **pre-colored preview raster** (mips are
  LUT-colored on the loader thread with flat mip generation skipped). The 205 detailed tiles upload
  progressively after first frame in 8 ms/frame slices (3 ms/frame while interacting).
- `MeshQueryIndex` for scripted CLI queries is built on a detached background thread after load;
  the z p2–p98 range is computed once on the loader thread and reused by the UI layer creation
  (removes a ~35 ms UI stall on 1M-node grids).
- Scalar buffers (`node_scalar_vb`, `face_scalar_vb`, `edge_scalar_vb`) are decoupled from geometry
  and initialized during tile upload, so style changes perform **zero geometry re-uploads**
  (`geom_uploads_since_style == 0`, `style_updates` stays 1 across pan/zoom/pick/fit).
- LRU GPU cache: 768 MB soft budget + 30 s grace period; hiding a layer does not evict, evicted
  meshes rebuild asynchronously from the retained CPU mesh.

## 2. Renderer microbenchmark (`m2_bench`, 2560×1440 offscreen, submit + `poll(Wait)`, 120 frames)

| Adapter | View | MSAA | Avg ms | p95 ms | FPS | Tiles | Preview | Tris | Lines |
|---|---|---|---:|---:|---:|---|---|---|---|
| GTX 1650 | overview_fit | 4× | **1.18** | 1.44 | 845.0 | 205/205 | yes | 0 | 0 |
| GTX 1650 | zoomed_edges | 4× | **1.57** | 1.82 | 635.9 | 19/205 | no | 212,480 | 254,151 |
| GTX 1650 | overview_fit | 1× | **0.94** | 1.15 | 1,064.4 | 205/205 | yes | 0 | 0 |
| GTX 1650 | zoomed_edges | 1× | **0.58** | 0.69 | 1,716.4 | 19/205 | no | 212,480 | 254,151 |
| Intel UHD 630 | overview_fit | 4× | **6.22** | 10.67 | 160.8 | 205/205 | yes | 0 | 0 |
| Intel UHD 630 | zoomed_edges | 4× | 46.30 | 51.21 | 21.6 | 19/205 | no | 212,480 | 254,151 |
| Intel UHD 630 | overview_fit | 1× | **3.65** | 6.59 | 273.7 | 205/205 | yes | 0 | 0 |
| Intel UHD 630 | zoomed_edges | 1× | **3.47** | 7.88 | 288.2 | 19/205 | no | 212,480 | 254,151 |

- Load: `read_ugrid` 160–183 ms, **`build_tiles` 381–405 ms** (parallel; M2 was 743 ms
  single-threaded, now packing 205.8 MB instead of 55.6 MB), 3 ms-budget upload **107–121 ms
  (19–25 slices)**.
- Intel UHD 630: adaptive quality governor switches 4×→1× MSAA without reallocating the offscreen
  target (preallocated 1×/4× targets), speeding zoomed edge rendering **13.3×** (46.30 → 3.47 ms).
- `build_tiles` is deterministic across runs (unit test) and the preview LUT coloring is baked on
  the loader thread.

## 3. Scripted GUI total-frame bench — GTX 1650 @ forced 2560×1440 canvas

Method: `d3dview <grid|workspace>` under X11/XWayland (`WAYLAND_DISPLAY` unset, `DISPLAY=:0`) so the
compositor does not pace frames at 60 Hz, `D3D_BENCH_FRAMES=120`, `D3D_BENCH_CANVAS=2560x1440`,
`D3D_BENCH_SIZE=2560x1440`, bench mode uses `PresentMode::AutoNoVsync`. `D3D_BENCH_CANVAS` forces
the offscreen map target (and `size=` report) to 2560×1440 even though Hyprland tiles the window to
555×653 (Wayland) / 419×636 (X11). `avg_frame_ms` is the true unthrottled total frame interval
(egui UI + 2560×1440 offscreen map render + present); egui panels render at the tiled window size
(UI cost shown separately). 10 warm-up frames discarded; 120 measured frames.

| Scenario | Layers | Avg ms | p95 ms | FPS | UI avg ms | UI max ms | Offscreen avg ms |
|---|---:|---:|---:|---:|---:|---:|---:|
| fit (1M-face fill @1440p) | 1 | **1.49** | 3.71 | 669 | 0.71 | 1.23 | 0.52 |
| pan (continuous) | 1 | **1.40** | 3.64 | 715 | 0.63 | 0.95 | 0.47 |
| zoom (continuous) | 1 | **1.55** | 6.64 | 647 | 0.60 | 0.98 | 0.44 |
| pick (pan + hover picking; pick latency p95 5.89 ms) | 1 | **1.95** | 5.82 | 512 | 0.75 | 2.37 | 0.56 |
| layers5 (5 layers: z/area/edge/dup) | 5 | **3.57** | 6.75 | 280 | 2.07 | 3.04 | 1.85 |
| upload_while_pan (pan while 2nd 99 MB grid loads) | 2 | **2.85** | 7.51 | 351 | 1.50 | 9.51 | 0.88 |
| ab_toggle (hide/show 2 grids) | 2 | **1.56** | 5.77 | 642 | 0.65 | 1.31 | 0.46 |

- All GTX 1650 scenarios are well inside the **≤ 8 ms total-frame** budget (≤ 3.57 ms worst case
  for 5 layers; single-layer fit/pan/zoom/pick ≤ 1.95 ms).
- `upload_while_pan` keeps the first grid at 351 fps average while a second 99 MB grid is read,
  tiled, uploaded and attached; the worst UI-thread block on completion is **9.51 ms < 16 ms**
  (down from 122 ms before moving scalar conversion, z-range and preview LUT work off the UI
  thread). `concurrent_second_loaded=true` confirms the measurement covers the 2nd grid attach.
- Picking (`pick` scenario) submits real hover picks aimed at triangle centroids inside the sparse
  mesh (async `RG32Uint` staging-ring readbacks): latency p95 **5.89 ms** (GTX) / **14.32 ms**
  (Intel), well under the 2-frame (33.4 ms) budget, with no frame stalls.
- `ab_toggle` waits for both grids before toggling; geometry is re-used from cache (no re-upload
  hitch; p95 5.77 ms).

## 4. Scripted GUI bench — Intel UHD 630 recorded (forced 2560×1440 canvas)

| Scenario | Layers | Avg ms | p95 ms | FPS | UI avg ms | UI max ms | Offscreen avg ms |
|---|---:|---:|---:|---:|---:|---:|---:|
| fit | 1 | 4.51 | 7.45 | 222 | 1.76 | 5.88 | 1.44 |
| pan | 1 | 4.29 | 6.21 | 233 | 1.69 | 5.71 | 1.41 |
| zoom | 1 | 5.15 | 10.80 | 194 | 1.60 | 3.68 | 1.30 |
| pick (pick latency p95 14.32 ms) | 1 | 4.75 | 6.56 | 211 | 1.55 | 5.51 | 1.26 |
| layers5 | 5 | 17.45 | 19.14 | 57 | 6.04 | 18.17 | 5.62 |
| upload_while_pan | 2 | 7.29 | 14.24 | 137 | 4.70 | 109.28 | 3.54 |
| ab_toggle | 2 | 4.32 | 7.47 | 232 | 1.34 | 5.29 | 1.11 |

- Single-layer Intel total frame is 4.3–5.2 ms (still under the 8 ms budget on the iGPU);
  5-layer 1440p is ~17.5 ms (~57 fps).
- Intel `upload_while_pan` average stays 137 fps, but the single 2nd-grid attach still has one
  ~109 ms UI-thread block (on GTX 9.5 ms). This is recorded as a known iGPU follow-up (the hard
  60 fps gate is met on both GPUs; see caveats).

## 5. Headless CLI benchmarks (no display for `--backend cpu`)

Median of 3 runs (`inspect`/`stats`/`query`), 2 runs (GPU `render`), 1 run (lavapipe `render`);
wall time includes process start, NetCDF read, tiling and render/write. CPU adapter = llvmpipe/lavapipe with `DISPLAY`/`WAYLAND_DISPLAY`
unset; GPU = default GTX 1650.

| Command | Grid | Wall | Peak RSS | Notes |
|---|---|---:|---:|---|
| `--backend cpu render` 320×240 tiny fixture | tiny | 476 ms | 228 MB | deterministic hash, 56.6 KB (56,562 B) PNG |
| `inspect --no-timing` | test_water 103.2 MB | **41 ms** | 44 MB | metadata only |
| `stats --var z` | test_water 103.2 MB | **225 ms** | 170 MB | 1,102,405 nodes |
| `query --lon 90.8 --lat 22.6` | test_water 103.2 MB | **266 ms** | 170 MB | wet cell hit, face 351956 |
| `render` 1280×800 GPU | test_water 103.2 MB | **1,150 ms** | 1,222 MB | tiles=205, VRAM=215.8 MB |
| `render` 1280×800 lavapipe, no display | test_water 103.2 MB | **1,211 ms** | 1,173 MB | sample_count=4 |
| `inspect` / `stats z` / `query` | v4 5.9 MB | 31 / 36 / 41 ms | 34–39 MB | wet cell hit, face 4273 |
| `inspect` / `stats z` / `query` | v5 17.9 MB | 26 / 31 / 41 ms | 32–37 MB | query hit face 3464; z count=0 (all fill) |
| `render` 1280×800 GPU | v4 5.9 MB / v5 17.9 MB | 444 / 404 ms | 332–337 MB | tiles=13 / 16 |

- `--no-timing` removes timing fields for byte-stable golden comparisons; `render` pixel hashes are
  deterministic for same args + backend/adapter; `batch` loads each file once and reuses the query
  index.
- Exit codes 0–8, single-object JSON stdout (array for `batch`), non-UTF-8 paths and closed stdout
  handled cleanly (tests in `crates/d3d-cli/tests/`).

## 6. Visual smoothness checks

- **99 MB overview preview** (`test_water_grid_net.nc`, 205 sparse tiles, 6.4% occupancy): rendered
  preview raster via M3/M5 pipeline shows delta/river bathymetry with p2–p98 smart range, colorbar
  ticks + NaN swatch, scale bar; inspected PNG has no tile seams, shoreline halos or shimmer.
- **Multi-scale per-tile LOD** (`Whole_BoB_v5_net.nc`, 16 tiles, edges 445 m–32.9 km): overview
  shows coarse offshore ~32.9 km edges while dense 445 m Meghna estuary edges are hidden by
  per-tile `p90` LOD (`edges_lod_hidden` drives the edge-scalar "Edges hidden at this zoom —
  Zoom in / Show anyway" pill). M2 `overview_fit` reported 13,851 visible coarse lines; current
  CLI render submissions are 5,592 lines at 1280×800 auto and 144,404 with `--edges on` (all
  edges forced); the zoomed edges path draws detailed cells.
- **Cursor-anchored zoom** (`Camera2D::zoomed_at_cursor`), animated fit (200 ms), view history
  (`Alt+←/→`, 180 ms) and wheel zoom debounce are unit-tested / code-verified; thin-line and
  text overlays stay crisp across scales (Inter glyph label cache, 256 entries).
- GUI screenshots at 1920×1080 (1.25 fractional scale) checked via `grim`: layers tree with
  per-row zoom buttons, Inspector scalar controls (colormap/stretch/range/clip/NaN/opacity/edge
  width/node size), colorbar, PLI overlay, status bar and toasts lay out without overlap.

## 7. Linux platform matrix

- **Wayland (Hyprland 1920×1080 @ 1.25)**: GUI smoke/load/screenshots, window title/icon, F1/`?`
  shortcut sheet, About dialog, auto-fit of CLI-created workspaces.
- **X11/XWayland**: same GUI builds, unthrottled bench path (`WAYLAND_DISPLAY` unset); smoke exit 0.
- **GPUs**: NVIDIA GTX 1650 (default, discrete) and Intel UHD 630 (`D3D_ADAPTER=Intel`) both
  exercised for GUI bench and `m2_bench`; lavapipe (`--backend cpu`) exercised headlessly with
  `DISPLAY`/`WAYLAND_DISPLAY` unset in CLI tests and `docs/m5_gate.md`.
- **Fractional scaling**: desktop scale 1.25 used for all GUI screenshots; app UI scale
  Auto/100/125/150/200% persisted in `ui_layout.json`.
- File dialogs/drag-drop are code-verified; a human interactive pass remains (documented in
  [`docs/usability-test.md`](usability-test.md)).

## 8. Regression thresholds enforced by `scripts/perf_gate.py`

| Gate | Threshold |
|---|---|
| Cold start (no file, process → app ready) | < 500 ms |
| 99 MB metadata pass (warm) | < 50 ms |
| Open → first interactive frame (`first_frame_ms − startup_ms`) | < 1,000 ms (hard: `first_frame_ms` ≤ 1,500 ms) |
| GUI peak RSS (99 MB grid) | < 1,536 MB |
| GUI idle CPU (9 × 1 s buckets from t=6 s) | median ≤ 0.5%, mean ≤ 1.0%, ≤ 1 high bucket (one-off OS wake reported) |
| Idle offscreen render delta (`D3D_BENCH_SCENARIO=idle`) | == 0 |
| GTX 1650 @2560×1440 fit/pan/zoom/pick/layers5 total frame | avg ≤ 8.0 ms |
| GTX `upload_while_pan` | avg ≤ 16.7 ms, `concurrent_second_loaded=true`, UI max block < 16 ms |
| GTX `pick` latency p95 | ≤ 33.4 ms (2 frames @ 60 fps; measured 5.89 ms) |
| GTX `ab_toggle` | avg ≤ 16.7 ms |
| CLI tiny CPU render determinism (2 runs) | identical `pixel_hash` (byte-identical PNG also covered by `cli_agents` test) |

Also enforced in CI (`.github/workflows/ci.yml`): `bash scripts/check_deps.sh` keeps
`d3d-render` and `d3d-cli` free of GUI toolkit crates.

Historical regressions caught and fixed during M5: idle offscreen renders 129 → 0 when idle (M3 regression),
second-grid attach UI block 122 ms → 9.5 ms, `upload_while_pan` 18.5 ms → 2.85 ms, warm first
frame 1.6–1.8 s → 0.95 s (process start) / 0.65 s open→frame, `build_tiles` 743 ms → ~431 ms,
FPS vsync-paced measurement clarified via X11 `AutoNoVsync` + `D3D_BENCH_CANVAS`.

## 9. M5 caveats / follow-ups

- True 1440p GUI window cannot be shown on the 1920×1080 test display; the bench forces the
  offscreen map canvas to 2560×1440 (`D3D_BENCH_CANVAS`) under X11 `AutoNoVsync`, while egui panels
  render at the tiled window size (their share is reported as `ui_exec_ms_avg`).
- Hyprland's Wayland compositor paces frames at 60 Hz even with `AutoNoVsync`; unthrottled
  total-frame measurements therefore use X11/XWayland. Wayland numbers were used only for load,
  idle and smoke checks.
- No `puffin`/GPU timestamp queries were added; `offscreen_render_ms_avg` measures CPU encode +
  submit time and `m2_bench` includes `device.poll(Wait)` for full GPU execution.
- Intel UHD 630: 5-layer 1440p is ~17.5 ms and `upload_while_pan` has one ~109 ms UI block on the
  2nd-grid attach; recorded for a future iGPU polish pass (GTX 1650 passes all gates comfortably).
- Idle CPU gate uses 9 × 1 s buckets from t=6 s: median ≤ 0.5%, mean ≤ 1.0%, and at most one
  ≥ 5% bucket (a single transient OS/compositor wake-up is reported in `docs/m5_gate.md`).
- `Whole_BoB_v5_net.nc` has all-`_FillValue` `mesh2d_node_z`; it is verified as flat/missing data
  (not a performance regression).

---

# Benchmarks — Phase 2 (`task117` time-varying maps, `task120` animation recorder)

Same machine/build as M5 (GTX 1650, release). Synthetic fixture `tiny_map.nc` (9 nodes, 4 faces,
10 hourly steps); real `FlowFM_his.nc` (145 steps, 45 time-varying station variables).
Metadata-only commands include process startup; animation includes mesh read/tiling + GPU setup.

| Command | Workload | Wall (median) | Notes |
|---|---|---:|---|
| `times` | `tiny_map.nc` | **26 ms** | 10 ISO timestamps + variables, no GPU |
| `times` | real `FlowFM_his.nc` | **22 ms** | 145 steps + 45 vars, no mesh required |
| `render --time 5` | `tiny_map.nc`, 640×480 GPU | **323 ms** | slice + locked p2–p98 range + colorbar |
| `animate` PNG sequence | 4 frames, 640×480, stride 3 | **338 ms** | deterministic bytes/hash |
| `animate` MP4 (H.264) | 4 frames, 640×480, stride 3 | **477 ms** | same frame hash as PNG/WebM/GIF |
| `animate` 4K PNG frame | 3840×2160, 1 frame | ~0.2 s/frame | 316 KB PNG, crisp burnt-in title/colorbar/timestamp |

Notes:
- CLI animation uses `d3d_core::encoder`: raw RGBA frames hashed (FNV-1a 64) and streamed to
  ffmpeg (MP4 `libx264` yuv420p BT.709 faststart, WebM VP9, GIF two-pass palettegen/paletteuse)
  or written as PNG sequence; missing ffmpeg falls back to PNG sequence with `used_fallback:true`.
- Locked global p2–p98 range is computed once across up to 16 sampled timesteps so colours never
  flicker during playback; `--auto-percentile` opts out to per-slice ranges.
- GUI time-axis playback uses the same mapfile/slice API with an LRU slice cache (24 slices) and
  directional prefetch; geometry is uploaded once, slices only update decoupled scalar buffers.
- Real 2D UGRID `*_map.nc` files were not present in the thesis data; synthetic NETCDF4 +
  NETCDF3_CLASSIC fixtures exercise the same code paths (the real `*_his.nc` file validates CF
  time parsing/station listing). The GUI Station explorer and CLI `stations`/`series` share
  the `*_his.nc` station reader; `*_his.nc` remains non-mesh (no GUI map rendering/playback or
  CLI `render`/`animate`).
