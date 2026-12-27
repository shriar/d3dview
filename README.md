# d3dview — fast Delft3D grid viewer (Rust)

Fast, GPU-accelerated Delft3D **UGRID / D-Flow FM** grid viewer with a GIS-style layer
workspace and a headless CLI for agents, CI and scripting. One shared engine
(`d3d-core` + `d3d-render`) drives both binaries, so GUI screenshots and `d3d-cli render`
output share the same renderer and overlay code.

![d3dview — multi-layer workspace with scalar bathymetry, colorbar and Inspector](docs/screenshots/overview.png)

> Phase 1 target: **Linux only** for now (Windows port deferred to `task122`).
> Phase 1 scope: FM UGRID `*_net.nc` (NETCDF3_CLASSIC + NETCDF4/HDF5) + `.pli` overlays.

## Features (Phase 1)

- **Fast tiled renderer** — sparse occupancy tiles, BVH culling, per-tile edge/node LOD,
  premultiplied preview raster, adaptive quality governor, progressive GPU upload, LRU
  VRAM cache with grace period, render-on-demand idle.
- **Scalar coloring** — node `z`, face `area`, edge `edge_length` scalars; colormaps
  `bathymetry`, `viridis`, `turbo`, `inferno`, `grayscale`; `linear` / `symlog` / `power`
  stretch; smart p2–p98 + 0 m-anchored default range; reverse, clip, opacity; colorbar
  with ticks and NaN swatch.
- **GIS layer workspace** — multi-file Open/drag-drop (`.nc`, `.pli`, `.d3dv.json`),
  file-grouped Layers tree (visibility, reorder via right-click Move up/Move down, duplicate,
  remove, **zoom to any layer** via row button / double-click / right-click / Inspector),
  Variables browser (derived layers, hidden index/aux vars), Inspector bound to the active
  layer, metadata-only undo/redo (`Ctrl+Z` / `Ctrl+Shift+Z`), single-CRS enforcement with
  clear refusal.
- **Map tools** — hover tooltip (lon/lat, z, face id, nearest node), click face selection
  + outline (`Esc` clears), dynamic UTM / decimal-degrees coordinate readout, view history
  (`Alt+←/→`), graticule, scale bar, animated zoom-to-fit, zoom box (`Shift+drag`).
- **Statistics & export** — asynchronous mesh statistics (counts/histogram, z
  min/median/p5/p95/max/mean + missing, edge min/median/p95/max, total geodesic area, CRS,
  load time), screenshot export (`Ctrl+Shift+S`) with colorbar/overlays to PNG.
- **Workspace persistence** — atomic `.d3dv.json` (shared GUI/CLI schema, `schema_version: 1`),
  missing-source detection & `Locate…` / `Drop`, recent files, persisted UI layout
  (`ui_layout.json`).
- **Desktop feel** — fixed collapsible panels, light/dark/system theme, UI scaling,
  welcome screen, toasts + Log drawer, error dialogs, F1 / `?` shortcut sheet, About dialog,
  F3 perf HUD, `Tab` canvas-only mode, version + open-file window title and app icon.
- **Headless CLI** — zero GUI dependencies, deterministic PNG output, one JSON object on
  stdout (except `batch`, which returns a JSON array), documented exit codes (`docs/cli.md`),
  no display needed (`--backend cpu` strictly requires llvmpipe/lavapipe), workspaces and
  single-load `batch` for agents and CI.

## Binaries

| Binary | Purpose |
|---|---|
| `d3dview` | Desktop GUI (eframe/egui 0.38 + wgpu 30) |
| `d3d-cli` | Headless agent/CI CLI: `inspect` `stats` `validate` `query` `render` `workspace` `batch` `adapters` `self-check` `probe` `describe` |

## Workspace crates

| Crate | Role |
|---|---|
| `crates/d3d-core` | GUI-free, wgpu-free: UGRID/PLI readers, canonical `Mesh`, CRS, geodesic metrics (WGS84 via `geographiclib-rs`), Web Mercator helpers, derived scalars (node z / face area / edge length), stats, CPU spatial query index, workspace types/ops, logging + crash hook, embedded Inter font |
| `crates/d3d-render` | Window-free, egui-free wgpu renderer: sparse occupancy tiles + BVH, per-tile edge/node LOD, premultiplied preview raster, scalar LUT colormaps + stretch, colorbar/overlay text with its own glyph layer, `RG32Uint` picking, f64 camera, quality governor, `render_layers_to_image` / `render_to_image` |
| `crates/d3d-app` | GUI `d3dview`: theme/light+dark, persisted layout (`schema_version:1`), panels, welcome screen, toasts, shortcuts, perf HUD, workspace manager |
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
Runtime needs `libnetcdf` + a Vulkan/OpenGL driver (Wayland or X11 session for the GUI).

## Quick start

GUI:

```bash
./target/release/d3dview path/to/grid_net.nc      # or open via button / drag-drop / Ctrl+O
./target/release/d3dview model.d3dv.json          # open a workspace
./target/release/d3dview --quality fast --backend cpu path/to/grid_net.nc
./target/release/d3dview --help                   # CLI options, examples, exit codes
./target/release/d3dview --version                # d3dview 0.1.0
# optional smoke/bench drivers:
D3D_SMOKE_SECS=3 ./target/release/d3dview
D3D_BENCH_FRAMES=120 D3D_BENCH_SCENARIO=pan D3D_BENCH_SIZE=2560x1440 ./target/release/d3dview grid_net.nc
D3D_ADAPTER=Intel ./target/release/d3dview grid_net.nc   # force adapter by name substring/index
```

`d3dview` validates `--quality` (`auto|high|balanced|fast`) and `--backend`
(`auto|vulkan|gl|dx12|cpu`, comma-separated lists allowed); invalid values or unknown flags
print a message and exit `2`. `--backend cpu` enforces a Cpu software adapter.

Headless CLI (no display; works via software Vulkan with `--backend cpu`):

```bash
./target/release/d3d-cli --json --no-timing inspect path/to/grid_net.nc
./target/release/d3d-cli --json stats path/to/grid_net.nc --var z
./target/release/d3d-cli --json query path/to/grid_net.nc --lon 90.0 --lat 21.0
./target/release/d3d-cli --json --backend cpu render path/to/grid_net.nc -o out.png \
  --width 1280 --height 800 --colormap bathymetry --stretch linear --colorbar
./target/release/d3d-cli --describe --json
```

Full CLI contract, exit codes, workspace/batch recipes: [`docs/cli.md`](docs/cli.md) and [`AGENTS.md`](AGENTS.md).

## Keyboard shortcuts

| Shortcut | Action |
|---|---|
| `Ctrl+O` | Open file(s) or workspace |
| `Ctrl+S` | Save workspace (`.d3dv.json`) |
| `Ctrl+Shift+S` | Export screenshot PNG |
| `Ctrl+Z` / `Ctrl+Shift+Z` | Undo / Redo layer edits |
| `F` | Zoom to fit |
| `Shift+drag` | Zoom box |
| `Alt+←` / `Alt+→` | View history Back / Forward |
| `L` | Toggle Layers / Variables panel |
| `P` | Toggle Inspector / Statistics panel |
| `Tab` | Canvas-only mode |
| `Esc` | Close dialog / clear selection / cancel |
| `F1` / `?` | Show keyboard shortcut sheet |
| `F3` | Toggle Perf HUD |
| `Double-click layer` | Zoom to layer (also per-row zoom button / right-click) |
| `Inspector` | Zoom to layer (active layer) |

Single-key shortcuts (`L`, `P`, `F`, `Tab`, `?`) are ignored while typing or while a dialog is
open. The in-app shortcut sheet also lists Phase 2 reserved keys (`Space`, `←/→`, `Home/End`,
`Shift+L`).

## Screenshots

| Overview (v4 BoB grid + `.pli`, scalar bathymetry) | Multi-layer Inspect (bathymetry + `edge_length` Turbo + PLI) |
|---|---|
| ![overview](docs/screenshots/overview.png) | ![layers](docs/screenshots/layers.png) |

## Supported input

- D-Flow FM UGRID NetCDF grids: `*_net.nc` in **NETCDF4/HDF5** and **NETCDF3_CLASSIC**;
  attribute-driven discovery (`cf_role=mesh_topology`, `face_node_connectivity`,
  `edge_node_connectivity`, `node_coordinates`), `start_index` 0/1, int32/int64/float64
  connectivity, `_FillValue`/NaN/-999/-1 handling, mixed triangles/quads/n-gons, missing edge
  connectivity derived from faces, CRS from grid-mapping attrs / units (EPSG:4326 supported).
- Delft3D `.pli` polylines (multi-block, CRLF/LF, 2–3 columns) as overlays.
- `.d3dv.json` workspaces (`schema_version: 1`, shared between GUI and CLI).
- Out of scope for Phase 1: classic structured `.grd/.enc/.dep`, `*_map.nc` time series and
  animation recording (Phase 2, `task117`/`task120`), grid editing via MeshKernel (Phase 3, `task118`),
  Windows port/packaging (`task122`).

## Known limits (v0.1.0)

- Linux desktop only (Wayland; X11/XWayland works). Windows deferred to `task122`.
- One CRS per workspace in Phase 1; adding a file with a different CRS is refused with a
  clear message (reprojection is Phase 2).
- Static grids only: `*_map.nc` time slicing / playback / animation are Phase 2.
- Layer reorder uses right-click **Move up / Move down**; pointer drag-reorder is deferred for
  v0.1.0. Other accepted v0.1.0 polish gaps (see `docs/ux-checklist.md`): panel collapse
  animation, canvas north arrow, metadata preview shimmer, tabular numerals, reduced-motion
  handling and edge-color picker.
- `Whole_BoB_v5_net.nc` has `mesh2d_node_z` entirely `_FillValue` (`-999`) in the source data,
  so no depths are invented: `d3d-cli stats --var z` reports `count: 0`, `missing: 71706` and
  `null` quantiles, and `d3d-cli render` falls back to flat fill with `scalar: null` (colorbar
  suppressed). The GUI loads the layer with all-NaN z, showing the NaN/missing swatch and
  reporting 71706 missing values in Statistics.
- Deterministic render bytes are guaranteed on the same adapter; cross-adapter comparisons
  should use visual/perceptual tolerance.

## Docs

- [`docs/ux-spec.md`](docs/ux-spec.md) — UX contract (layout, tokens, shortcuts, states)
- [`docs/cli.md`](docs/cli.md) + [`AGENTS.md`](AGENTS.md) — headless CLI / agent guide
- [`docs/benchmarks.md`](docs/benchmarks.md) — measured performance (M0/M2/M3/M5)
- [`docs/adr/0001-panels.md`](docs/adr/0001-panels.md) — fixed collapsible panels decision
- [`docs/usability-test.md`](docs/usability-test.md) — M6 usability test script & recorded walkthrough
- [`docs/ux-checklist.md`](docs/ux-checklist.md) — UX spec implementation checklist
- [`docs/cross-platform-audit.md`](docs/cross-platform-audit.md) — Linux/cross-platform audit

## Testing

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
bash scripts/check_deps.sh
# performance / smoothness gate (release build, CLI + GUI, writes docs/m5_gate.md):
python3 scripts/perf_gate.py
# heavy parity test (1M-face geodesic metrics):
cargo test -p d3d-core --test m1_readers --release real_grids_heavy_metrics -- --ignored
```

Real thesis grids live under `/mnt/Job/Extra/002 - Research - focus/003 - MSc_Thesis`
(override with `D3D_THESIS_DATA`); fixture parity JSONs are generated directly from `.nc` with
`scripts/make_m1_fixtures.py` (never from stale `*_grid_stats.json`).

## Packaging (Linux v0.1.0)

```bash
bash scripts/package_linux.sh 0.1.0       # dist/d3dview-0.1.0-linux-x86_64.tar.gz (+ .sha256)
bash scripts/clean_env_test.sh            # extract tarball, run clean-env CLI/GUI smoke
```

The tarball (`dist/d3dview-0.1.0-linux-x86_64.tar.gz` by default) contains `bin/d3dview`,
`bin/d3d-cli`, `share/doc/d3dview/{README.md, AGENTS.md, LICENSE, RUNTIME-DEPS.md, docs/,
examples/tiny_grid.nc}`, `share/applications/d3dview.desktop`, and the scalable icon
`share/icons/hicolor/scalable/apps/d3dview.svg` (source: [`assets/d3dview.svg`](assets/d3dview.svg)).
`bash scripts/clean_env_test.sh [tarball]` accepts an optional tarball path (defaults to
`dist/d3dview-0.1.0-linux-x86_64.tar.gz`).

## License

MIT — see [`LICENSE`](LICENSE).
