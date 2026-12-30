# AGENTS.md — how an agent drives d3dview / d3d-cli

This project ships two binaries with one shared engine (`d3d-core` + `d3d-render`):

- `d3dview` — GUI (eframe/egui + wgpu; fixed collapsible panels, Phase 2 playback/export/station explorer/comparison plot)
- `d3d-cli` — headless CLI for agents, CI and scripting (zero GUI dependencies)

No display is needed for `d3d-cli`. Use `--backend cpu` when no hardware GPU is available
(software Vulkan via llvmpipe/lavapipe; on CI `mesa-vulkan-drivers` provides it).
For `render`/`animate` (and `self-check` adapter selection), `--backend cpu` requires a Cpu
adapter and exits `6` if none is found — it never silently uses a hardware GPU. (`adapters`
just lists all adapters for the selected backend(s); an unknown `--backend` also exits `6`.)

## Quick agent recipes

```bash
# 1. Discover capabilities and health
d3d-cli --describe --json
d3d-cli --json self-check
d3d-cli --json adapters                     # lists all adapters; Cpu = software fallback

# 2. Inspect a grid/map without loading the full mesh (~20 ms on 99 MB)
d3d-cli --json --no-timing inspect grid_net.nc | jq '{counts,crs,bbox,data_variables}'
d3d-cli --json --no-timing inspect grid_net.nc --all-vars   # include Aux/Index/GridMapping
# ASCII XYZ point clouds (.xyz: raw x y z scatter points colored by z; no binning/mesh)
d3d-cli --json --no-timing inspect bathymetry.xyz | jq '{container,geometry,counts,crs,xyz}'
d3d-cli --json --no-timing --backend cpu render bathymetry.xyz -o bathy.png --colorbar
d3d-cli --json --no-timing query bathymetry.xyz --lon 90.0 --lat 21.0   # nearest raw point

# 3. Time axis and variables (*_map.nc, *_his.nc, static grids; metadata only, no GPU)
d3d-cli --json --no-timing times grid_map.nc | jq '{time, time_variables, variables}'
d3d-cli --json --no-timing times FlowFM_his.nc | jq '{note, time, time_variables}'

# 3b. Station history (*_his.nc): stations/coords/variables + series (CPU-only, no GPU)
d3d-cli --json --no-timing stations FlowFM_his.nc
d3d-cli --json --no-timing series FlowFM_his.nc --station sagarhooghli \
  --var waterlevel --time-range 0:5
d3d-cli --json --no-timing series FlowFM_his.nc --station 2 --var bedlevel  # static: kind/value
d3d-cli --json --no-timing series FlowFM_his.nc --var water_balance_Gravitational_Input

# 4. Statistics
d3d-cli --json stats grid_net.nc --var z
d3d-cli --json stats grid_net.nc --var area          # geodesic WGS84 face areas (m2)
d3d-cli --json stats grid_net.nc --var edge_length

# 5. Validate (exit 7 with --strict if issues)
d3d-cli --json validate grid_net.nc
d3d-cli --json validate grid_net.nc --strict

# 6. CPU spatial queries (no GPU)
d3d-cli --json query grid_net.nc --lon 90.0 --lat 21.0
d3d-cli --json query grid_net.nc --points "[[90.0,21.0],[90.1,21.1]]"
d3d-cli --json query grid_net.nc --face 1234
d3d-cli --json query grid_net.nc --node 0

# 7. Deterministic headless render (same renderer/overlays as GUI screenshots)
d3d-cli --json --backend cpu render grid_net.nc -o out.png --width 1280 --height 800 \
  --colormap bathymetry --stretch linear --colorbar

# 8. Time-slice render (*_map.nc; --time is 0-based index or ISO-8601 UTC timestamp)
d3d-cli --json --backend cpu render grid_map.nc -o t0.png --width 1280 --height 800
d3d-cli --json --backend cpu render grid_map.nc -o t2.png --time 2 --var mesh2d_s1
d3d-cli --json --backend cpu render grid_map.nc -o t_iso.png --time 2025-07-15T02:30:00Z --colorbar

# 9. Deterministic animation (MP4/WebM/GIF or PNG sequence; falls back to PNG if ffmpeg missing)
d3d-cli --json --backend cpu animate grid_map.nc -o anim.mp4 --width 1280 --height 720 \
  --fps 15 --time-range 0:9 --stride 1 --var mesh2d_s1 --colorbar
d3d-cli --json --backend cpu animate grid_map.nc -o frames/ --format png \
  --time-range 0:4 --stride 2 --progress-jsonl

# 10. Build a workspace for the GUI / reuse in CLI render/animate
d3d-cli --json workspace create model.d3dv.json
d3d-cli --json workspace add-layer model.d3dv.json --id bathy --source grid_net.nc \
  --kind mesh_fill --scalar z
d3d-cli --json workspace add-layer model.d3dv.json --id coast --source coast.ldb --kind polyline
d3d-cli --json workspace add-layer model.d3dv.json --id geo --source basin.geojson --kind polyline --color "#4DA9FF"
d3d-cli --json workspace set-style model.d3dv.json --id geo --color "#FF44AA"
d3d-cli --json workspace add-layer model.d3dv.json --id stn --source FlowFM_his.nc --kind stations
d3d-cli --json workspace set-style model.d3dv.json --id bathy --clip false --show-nan-swatch false
d3d-cli --json workspace validate model.d3dv.json
d3d-cli --json render model.d3dv.json -o model.png
d3d-cli --json animate model.d3dv.json -o model_anim --format png --time-range 0:2

# 11. Batch many ops with a single file load (inspect/stats/validate/query/render)
# render ops also accept "time" (string idx/ISO) and "var"
d3d-cli --json batch script.json      # or: cat script.json | d3d-cli --json batch -

# 12. Full-window d3dview GUI screenshot for agents/QA (needs a display; hides toasts,
#     does not persist layout/recent changes; prints JSON summary and exits)
d3dview --screenshot shot.png --window-size 1280x800 grid_net.nc
d3dview --screenshot shot.png --screenshot-delay 1.0 --screenshot-timeout 60 --backend cpu model.d3dv.json
# MCP: call tool `screenshot` (inputs?, out?, width?, height?, delay?, timeout?, quality?, backend?)
```

`.mdu` files and model folders are resolved by the GUI (`File → Open model folder… (.mdu)` /
opening a `.mdu` / dropping a folder), not by `d3d-cli`; for the CLI pass the `*_net.nc` /
`*_map.nc` and overlays/workspace directly.

ASCII XYZ point clouds (`*.xyz`) are handled by `d3d-core/src/xyz.rs`: parse `x y z` lines
(whitespace/comma/semicolon, comments/header skipped, malformed lines counted) into raw
`Vec<[f64; 3]>` points + stats (`XyzStats`: points, skipped_lines, bbox, min/max/mean z, CRS
EPSG:4326 when bounds fit lon/lat else Unknown; static `time_axis: None`). No binning or
synthetic mesh. Rendering uses the GPU instanced point-sprite pipeline in
`crates/d3d-render/src/renderer.rs` (`PointCloudGpuResource` + `POINT_WGSL` +
`SceneLayerDraw::Points`), colored by z through the shared scalar LUT/range/stretch pipeline
with `StyleSpec.point_size` (px). GUI `pump_load_queue` branches to `read_xyz_points`
(projected to Web Mercator for display), `SourceData::Points` + `LayerKind::Points` +
`CanvasHost::insert_points`, default layer via `add_default_points_layer_with_range`;
clicking a point uses CPU nearest-point hit test (`point_hit_in_layers`/`point_hit_at`),
shows a callout + Inspector/log/toast value readout and a selected-point ring
(`SelectedPoint`, `paint_selected_point_marker`), Escape clears it. CLI `is_xyz_path`
branches handle inspect/probe/times/stats/validate/query/render/workspace/batch;
`inspect` reports `container:"XYZ"`, `geometry:"points"`, `counts:{points}` and
`xyz{points,skipped_lines,min_z,max_z,mean_z}`; `query` returns nearest raw point;
`render` colors raw points via `render_xyz_points`; workspace `.xyz` sources auto-detect
kind `points`; `animate` exits 3. On the user's `12_BoB_bathy_merged.xyz` (3.79M points) the
CLI reads in ~1.5s, uploads ~45 MB point buffer, and CPU-renders a z-colored PNG.
In the GUI, clicking a point shows its index/z/coordinates and colors come from the z
colormap (bathymetry default with smart p2–p98 range).

Boundary / polyline layers (`.pli`, `.ldb`, `.geojson` → `LayerKind::Polyline`) get distinct
default colors from `d3d_core::color::POLYLINE_PALETTE` (12 colors, amber first) and are
stored per-layer in `StyleSpec.color` (`Option<String>` hex `#RRGGBB`, serde default/skip None);
new GUI layers use `WorkspaceState::next_polyline_color`, old workspaces get missing colors on
GUI load via `d3d_core::color::ensure_polyline_colors`, and `Workspace::validate` reports
`invalid_color` for bad values. GUI: line swatch in Layers rows; active polyline Inspector has
**Line color** (egui color picker + hex label + 12 palette swatches; undoable via
`InspectorSnapshot`, persisted when saving workspace, applied to canvas/export via
`build_draw_list` `polyline_color_rgba`). CLI/MCP: `workspace add-layer|set-style --color
"#RRGGBB"` (`none` clears; hex 3/6 digits normalized; invalid exits 2), MCP `workspace` field
`color`.

## MCP server (`d3d-cli mcp`)

- Built-in stdio Model Context Protocol server in `crates/d3d-cli/src/mcp.rs` (integration
  tests `crates/d3d-cli/tests/mcp.rs`, docs `docs/mcp.md`, `describe` -> `commands.mcp`). It
  speaks newline-delimited JSON-RPC 2.0 on stdin/stdout; stdout is protocol-only (logs go to
  the log file, diagnostics to stderr).
- Protocol: legacy `initialize` handshake supports revisions `2024-11-05`, `2025-03-26`,
  `2025-06-18`, `2025-11-25` (echoes supported requested version, else `2025-11-25`);
  capabilities `tools`/`resources`/`prompts` + server `instructions`; `ping`;
  `server/discover` returns `-32601` so OpenCode's default `auto` probe falls back to legacy
  (config `"protocol":"legacy"` skips the probe process).
- Tools: `describe`, `self_check`, `adapters`, `inspect`, `probe`, `times`, `stations`,
  `series`, `stats`, `validate`, `query`, `render`, `screenshot`, `animate`, `workspace`,
  `batch`. Each tool invokes the current `d3d-cli` executable with `--json` (plus
  `--no-timing` for inspect/stats/render) and returns CLI JSON text; non-zero exits become
  `isError:true` with the CLI error JSON; argument errors use `kind:"invalid_arguments"` code
  2. `render` returns text JSON + base64 PNG image content (<=8 MiB, disable with
  `include_image:false`); if `out` is omitted it renders to
  `<tmp>/d3dview-mcp/render-<pid>-<ms>-<n>.png`. `screenshot` invokes the sibling/PATH
  `d3dview` binary (override with `D3DVIEW_BIN`) as `d3dview --screenshot OUT [--window-size
  WxH] [--screenshot-delay S] [--screenshot-timeout S] [--quality ...] [--backend ...] inputs...`
  with a temp `screenshot-<pid>-<ms>-<n>.png` if `out` is omitted, then returns the JSON
  summary + PNG image content; needs a desktop display and fails with `d3dview_not_found` if
  the GUI binary is missing. `d3dview --screenshot` waits for load/upload/first render + delay
  (default 0.75 s, timeout 60 s), hides toasts, skips layout/recent saves, and prints JSON
  (`command:"screenshot"`, `out`, `width`, `height`, `png_bytes`, `pixel_hash`, `adapter`,
  `files`, `delay_s`).
- Resources: `d3dview://docs/skill` (embeds `skills/d3dview/SKILL.md`), `d3dview://docs/cli`
  (embeds `docs/cli.md`), `d3dview://describe` (live `--describe --json`). Prompts:
  `inspect_grid`, `extract_series`, `render_preview`, `animate_map`. Rebuild the binary when
  the embedded skill/CLI docs change.
- OpenCode registration: `opencode mcp add d3dview --global -- d3d-cli mcp` (writes
  `mcp.servers.d3dview`; manual config `{"type":"local","command":["d3d-cli","mcp"],
  "protocol":"legacy"}`; Windows uses `d3d-cli.exe mcp` full path with bundled DLLs beside it).
  `README-WINDOWS.txt`/`docs/installation.md`/`README.md`/`docs/mcp.md` document clients; the
  Windows zip bundles `mcp.md` + the skill.

## GUI comparison plot (Phase 2d, `d3dview` only)

- Toolbar line-chart **Plot** button toggles the `Time-series comparison` pop-up; its active
  highlight shows open state and the count badge shows the number of series. With zero series
  it opens a centered empty-state card with instructions.
- Entry points: **Station** tab `+ Add to comparison plot` (station or model-wide series only;
  static `bedlevel`-style variables show value only, no Add); **Statistics** point-series card
  `+ Add to comparison plot` (after left-clicking a grid cell); right-click a grid cell on the
  **active time-varying map layer** → `Add to plot: <var> · face/node #N` (menu also has
  `Cancel`; hover-pick tooltip is suppressed while the menu is open). Right-click when the
  active time layer is a different source shows a hint instead of adding; edge time layers
  cannot be added from a clicked cell.
- Adding auto-opens the window. Series get palette colors (slot 0 cyan, 1 orange, …),
  plot title derived for same-station multi-series (`<station> — <var>, <var>`, else
  `Time-series comparison`), subtitle (`N series · start → end UTC`, `normalized 0–1` when
  enabled), y-axis label (`Value [unit]`, `Normalized value (0–1)`, `Value (mixed units)`),
  x-axis `Time (UTC)`, nice y ticks and span-adapted time ticks. Plot left + integrated
  **Legend** panel right; each legend row has line swatch, label, subtitle, 3 stats lines
  (`min/max`, `mean <unit>`, `last · finite/total`) and remove `×`; duplicate IDs (same
  station/var, same global var, same grid face/node/var) show `<label> is already in the
  comparison plot` and are not added. With ≥2 series (or Normalize enabled) `Normalize (0–1)`
  scales each series independently for mixed units. Hover shows a crosshair, per-series
  markers and a compact readout box **inside the plot** (timestamp + colored nearest values;
  no floating tooltip over chrome). Header controls right side: `Clear all`, `Export PNG…`,
  `Maximize`/`Restore`, header `×`; title-bar `×` also closes while retaining series in
  session memory.
- Default pop-up is a stable centered resizable ~860×590 logical window (min 640×420; size
  fixed across repaints); `Maximize` fills the app content area and becomes `Restore`, which
  returns to the exact prior size/position; both preserve series/normalization. At min size
  title/subtitle/y label ellipsize and legend labels/stats truncate with full hover text while
  remove `×` remains visible. Station markers and labels remain behind the opaque pop-up.
- **Export PNG…** is enabled when series exist and opens the native save dialog (default
  `comparison-time-series.png`), writing a deterministic **1600×1000** CPU-rendered PNG
  (fontdue text + PNG) with title/subtitle/axes/ticks/units/grid/series/legend stats/footer
  `d3dview · time-series comparison`. Success → toast + log path; Cancel → no-op; render/write
  failure → error toast + log. The app adds `.png` if the chosen name lacks it. Native dialog
  under isolated sway needs a private D-Bus session whose environment matches the nested
  `XDG_RUNTIME_DIR`/`WAYLAND_DISPLAY`/`XDG_CURRENT_DESKTOP=sway` so xdg-desktop-portal-gtk
  opens in that compositor.
- Limits: comparison state is in-memory only (not saved in workspaces or across app
  restarts), series are snapshots of the full series at add time (not cropped by the Station
  time-range filter and not live-updated by playback), static variables cannot be added, and
  PNG is the only export format (no CSV/SVG). Clear all clears series but leaves a checked
  `Normalize` box visible until unchecked or restart if it was enabled. Fixture QA:
  `tiny_map.nc` 10 steps / 4 faces face/node `mesh2d_s1`; real 019 `FlowFM_his.nc` 2161
  steps (15-day run) station/model-wide series.

## Contract every agent can rely on

- With `--json`, stdout is **exactly one JSON object** (success or
  `{schema_version, ok:false, error:{code,kind,message}}`) — except `batch`, which prints a
  JSON array of per-op results. Logs/progress never touch stdout.
- Exit codes: `0` ok, `1` IO/runtime, `2` bad args (clap/parse errors, invalid
  colormap/stretch/edges/nodes/quality/format/fps, invalid/out-of-range `--time`, unknown or
  static map `--var`, bad `--time-range`/`--range`, per-station `series` variable missing
  `--station`, model-wide variable given `--station`), `3` missing mesh topology / unsupported
  format (valid NetCDF without UGRID mesh, `*_his.nc` render/animate, non-station file passed
  to `stations`/`series`, `render --time`/`--var` on a file without a CF time axis, `animate`
  on a static/non-map file, unknown `stats` column), `4` CRS mismatch (reserved; no CLI command
  currently emits it — CRS compatibility is checked in the GUI), `5` missing file/non-NetCDF/
  corrupt workspace, `6` no adapter/GPU, `7` validation failed (also out-of-range query ids,
  duplicate/unknown workspace layer ids, workspace with no eligible mesh layer, unknown
  station or variable in `series`), `8` timeout/cancelled (`--timeout SECS`, checked at
  mesh-read checkpoints and per animation frame; `inspect`/`probe`/`times`/`stations`/
  `series`/`workspace` do not watch it; `animate` cancellation removes partial output/temp
  files).
- Missing `ffmpeg` (or a required codec) is **not** an error for `animate`: it exits `0` and
  falls back to a PNG sequence (`format:"png_sequence"`, `used_fallback:true`, `out` = fallback
  dir, `out_requested` = requested path). Fallback dir is `out.with_extension("frames")` when
  `out` has an extension (e.g. `anim.mp4` → `anim.frames`), else `out` itself.
- `times` is metadata-only (no GPU, no timeout watch) and accepts static grids, `*_map.nc`,
  and `*_his.nc` (no mesh topology → `time` + station `variables`, `mesh_variable:null`,
  `note`); missing/non-NetCDF files exit `5`.
- `stations` and `series` are CPU-only (no GPU, no timeout watch; `--no-timing` is accepted).
  `stations <file>` requires a station-history file with a `station`/`stations` dimension
  (else exit `3`; missing file exit `5`) and returns `stations[{index,id,name,x,y}]`, `crs`,
  `time`, `station_variables[]`, `static_variables[]`, `global_variables[]` (each variable
  has `name`, `units`, `long_name`, `standard_name`, `dims`, `station_count`, `time_count`).
  `series <file> --var <name> [--station <idx|name>] [--time-range a:b]` requires `--var`;
  per-station variables require `--station` (missing → exit `2`, unknown station/variable →
  exit `7`); model-wide variables omit `--station` (`kind:"global"`, `station:null`; passing
  `--station` exits `2`); static variables return `kind:"static"` with `value` (if `--station`
  given) or all-station `values` (no station), `time:null`, `time_range:null`; time series
  return `kind:"station"|"global"`, `values`, `times_iso`, `times_seconds`, `stats
  {count,finite,min,max,mean}`, and `time_range {start_index,end_index,start_iso,end_iso}`
  (non-finite samples become JSON `null`; `min/max/mean` are `null` if `finite==0`).
  `--time-range a:b` is inclusive, with 0-based indices or ISO-8601 UTC endpoints (`:` inside
  timestamps handled; empty side means first/last; `a..b`/`a,b` aliases also accepted).
  Workspace layer kind `stations` (alias `station`) is accepted by `workspace add-layer` and
  `validate`; GUI renders those layers as station markers, while CLI `render`/`animate` only
  consider mesh layers (station-only workspace → no eligible mesh layer, exit `7`).
- Face/node and timestep indices are **0-based**. Face `z` = mean of finite corner z; `null`
  if none. `render --time` accepts a timestep index or ISO-8601 UTC timestamp (nearest
  timestep); `animate --time-range a:b` is inclusive with 0-based index or ISO-8601 UTC
  endpoints (timestamps containing `:` work; `a..b` and `a,b` are accepted aliases).
- Deterministic render: same args + same backend/adapter → identical PNG bytes
  (`pixel_hash` is FNV-1a 64 of RGBA). `animate` reports `hash` FNV-1a 64 over RGBA frames
  (`hash_kind:"fnv1a64_rgba_frames"`): same args/backend/adapter → identical frame pixels and
  hash across MP4/WebM/GIF/PNG sequence; container bytes differ. Cross-adapter comparisons
  should use tolerance.
- Inputs are opened read-only; never modified. Workspace writes are atomic.
- `validate` non-strict always exits `0` (`report.valid`/`report.issues`); `--strict` exits `7`
  when invalid. `workspace validate` also always exits `0` and reports `valid:false` for
  invalid/missing/corrupt workspaces (`list`/`inspect`/layer edits exit `5` on those).
- `render` defaults: `1280x800`, `bathymetry`, `linear`, `auto` quality/edges/nodes; `--fit` is
  the default view; `--theme` is echoed in `style.theme` but not applied; `--layers`
  id1,id2 filters workspace layers; on `*_map.nc` timestep `0` and the default time-varying
  variable render automatically unless `--time`/`--var` are given; `--time`/`--var` on static
  grids exit `3`; time slices use a locked global p2–p98 range reported in `time.locked_range`
  unless `--range`, a workspace range, or `--auto-percentile lo,hi` overrides/opts out
  (`--auto-percentile` computes the requested percentile range per slice and reports
  `locked_range:null`).
- `animate` defaults: `1280x800`, `fps 10`, `crf 23`, `stride 1`, colormap `bathymetry`,
  locked global p2–p98 range; default overlay title is `"{var} — {file}"` unless `--title` or
  the workspace title is set; `--auto-percentile` switches to per-frame range only when no
  explicit `--range`/workspace range is set; PNG sequence writes `frame_0001.png`, … (1-based);
  `--progress-jsonl` writes per-frame JSON progress lines to stderr (`{type:"progress",frame,
  total,time_index,iso,elapsed_s,eta_s}`).
- Workspace `polyline` (alias `pli`) layers accept `.pli`, `.ldb` (land boundary) and
  `.geojson` overlay sources; the GUI draws `.ldb`/GeoJSON vectors (polygons as outlines,
  points as markers); `d3d-cli render`/`animate` skip polyline layers for mesh selection and
  do not draw them. `stations` layers reference `*_his.nc` station/history files; the GUI
  opens the file from the layer, draws station markers/labels and enables the Station tab.
  `workspace set-style` supports `--clip true|false` and `--show-nan-swatch true|false` (both
  default `true`).
- `--no-timing` removes the non-deterministic `timing` field from `inspect`/`stats`/`render`
  (and batch results); `animate` always reports `elapsed_ms`.
- `--describe --json` is the authoritative machine-readable command/schema reference (also
  printed when no command is given).
- `d3d-cli` never opens a window/surface; no `DISPLAY`/`WAYLAND_DISPLAY` needed.

## Phase 2 fixtures and real data

- `crates/d3d-core/tests/fixtures/phase2/`:
  - `tiny_map.nc` — NETCDF4 map file, 10 hourly steps; `mesh2d_node_s1` (node),
    `mesh2d_s1` (face), `mesh2d_ucx` (edge), plus static `mesh2d_flowelem_bl`/`mesh2d_node_z`.
  - `tiny_map_nc3.nc` — NETCDF3_CLASSIC equivalent of the same map file.
  - `tiny_his.nc` — no UGRID mesh (station/history); `waterlevel` over 10 half-hour steps;
    `times` works, `render`/`animate` exit `3`.
  - `tiny_stations.nc` — station/history fixture for `stations`/`series` and GUI QA: 3
    stations (`alpha`/`bravo`/`charlie`, EPSG:4326), 5 ten-minute steps, station variables
    `velocity`/`waterlevel`, static `bedlevel` and model-wide `water_balance_total_volume`.
- Static grid fixture: `crates/d3d-cli/tests/fixtures/tiny_grid.nc` (no CF time axis;
  `render --time`/`--var` and `animate` exit `3`; passing it to `stations`/`series` exits `3`).
- Real thesis data under `/mnt/Job/Extra/002 - Research - focus/003 - MSc_Thesis` (override
  with `D3D_THESIS_DATA`; read-only) contains `FlowFM.mdu` files, `.ldb`/`.geojson` overlays,
  and nested `output/FlowFM_his.nc` station files (e.g. 016: 145 steps/8 station variables;
  019: 5 stations/12 steps/18 station variables/1 static/37 model-wide; older files up to
  2161 steps/44 station variables). Never modify it.

## Installation and release packaging

- User-facing install steps (Linux release tarball/source build, Windows portable zip/standalone
  exe, requirements, troubleshooting, uninstall): `docs/installation.md` (linked from README).
- `scripts/install.sh` installs both binaries plus desktop entry/icon/docs into `~/.local`
  (default), `--prefix DIR`, or `--system` (`/usr/local`), supports `--tarball FILE` for
  prebuilt release archives and `--uninstall`; it never removes user config/data.
- `scripts/package_linux.sh <version>` builds `dist/d3dview-<version>-linux-x86_64.tar.gz`
  (includes `install.sh` + `share/doc/d3dview/skills/d3dview/SKILL.md`) + `.sha256`;
  `scripts/clean_env_test.sh` extracts it and checks the CLI, tarball installer/uninstaller,
  agent-skill install/auto-link/uninstall and GUI smoke when a display is available.
- Portable agent skill: `skills/d3dview/SKILL.md` (YAML frontmatter `name: d3dview`,
  trigger-rich description; concise d3d-cli JSON contract, exit codes, headless `--backend cpu`
  rule and inspect/times/stations/series/stats/validate/query/render/animate/workspace/batch
  recipes). Keep it in sync when CLI flags/contracts change. `install.sh` installs it to
  `$PREFIX/share/doc/d3dview/skills/d3dview/SKILL.md`; for default `~/.local` non-root
  installs it symlinks that folder into existing `~/.config/opencode/skills`,
  `~/.agents/skills` and/or `~/.claude/skills` dirs (`--no-skill-links` disables; uninstall
  removes only symlinks pointing into the installed docs dir). `package_windows.sh` copies
  `skills/` into the zip (`skills/d3dview/SKILL.md`) and `README-WINDOWS.txt` + docs explain
  copying it into `%USERPROFILE%\.config\opencode\skills` or `%USERPROFILE%\.agents\skills`.
- Windows x86_64 binaries are built with the Rust `x86_64-pc-windows-msvc` target via
  `cargo-xwin` (clang/lld/llvm-rc) against a conda-forge win-64 `libnetcdf` environment
  (`micromamba create -y -p /tmp/opencode/win/netcdf -c conda-forge --platform win-64 libnetcdf`).
  `crates/d3d-app/src/main.rs` sets `windows_subsystem = "windows"` in non-debug Windows builds
  (no console window for the GUI); `d3d-cli.exe` stays a console program. The GUI exe still
  prints `--version`/`--help` when stdout is piped/redirected.
- `scripts/build_windows_cross.sh [version]` (env `WIN_NETCDF_ROOT`) automates the cross-build
  and packaging; `scripts/package_windows.sh [version]` (env `WIN_TARGET_DIR`, `WIN_NETCDF_ROOT`)
  stages `d3dview.exe` + `d3d-cli.exe`, computes the transitive PE-import DLL closure from the
  conda runtime (netcdf/HDF5/curl/OpenSSL/ICU/zlib + VC runtime; Windows system DLLs excluded),
  adds `README-WINDOWS.txt`, docs and `examples/tiny_grid.nc`, and writes
  `dist/d3dview-<version>-windows-x86_64.zip` + `.sha256` and standalone `dist/d3dview.exe` +
  `.sha256`. Build-script quirk: conda-forge Windows headers use CRLF and `hdf5-metno-sys`
  0.12's header regex fails on CRLF, and during a Linux cross-build its runtime check cannot
  load the PE `hdf5.dll` so it validates against the host `libhdf5` and panics on a version
  mismatch (conda 2.3.1 vs host 2.3.0). `build_windows_cross.sh` therefore stages LF-normalized
  headers in `$D3D_WIN_CACHE/hdf5-include` (`HDF5_DIR`) with `H5_VERSION` aligned to the host
  `pkg-config --modversion hdf5` when available; runtime DLLs still come from the conda env.
- Windows smoke check under Wine (Wine 11 works with a fresh prefix; `wineboot -u` can hang in
  setupapi headless, so skip it and run the exe directly with a 60s timeout):
  `WINEPREFIX=/tmp/opencode/win/wineprefix WINEDEBUG=-all wine ./d3d-cli.exe --version`,
  `... --json --no-timing inspect examples/tiny_grid.nc`, `wine ./d3dview.exe --version`.
- Release checks before publishing: `cargo fmt --all -- --check`, `cargo clippy --workspace
  --all-targets -- -D warnings`, `cargo test --workspace`, `bash scripts/check_deps.sh`,
  `bash scripts/package_linux.sh 0.1.0`, `bash scripts/clean_env_test.sh`; for Windows also
  `WIN_NETCDF_ROOT=... bash scripts/build_windows_cross.sh 0.1.0` + Wine smoke; attach Linux
  tarball + Windows zip/standalone exe + `.sha256` files to the GitHub Release (same version as
  Cargo.toml).

## Development rules for agents

- `crates/d3d-render` and `crates/d3d-cli` must stay free of GUI crates
  (`egui*`, `eframe`, `winit`, `rfd`, gtk/gdk, x11/xcb, wayland-client/backend, …).
  Run `bash scripts/check_deps.sh` — wgpu-hal's internal `raw-window-handle` + `wayland-sys`
  are explicitly allowed.
- Before finishing work: `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets -- -D warnings`,
  `cargo test --workspace`, `bash scripts/check_deps.sh`.
- Real thesis grids live under `/mnt/Job/Extra/002 - Research - focus/003 - MSc_Thesis`
  (override with `D3D_THESIS_DATA`); parity fixtures are generated from `.nc` files with
  `scripts/make_m1_fixtures.py` (never from stale `*_grid_stats.json`).
- See `docs/cli.md` for full command/flag documentation, `docs/ux-spec.md` for the GUI UX
  contract, and `docs/benchmarks.md` for performance budgets/measurements.
