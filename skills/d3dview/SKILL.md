---
name: d3dview
description: Use d3d-cli (and d3dview) to inspect, validate, query, render, and animate Delft3D / D-Flow FM UGRID NetCDF files — grids (*_net.nc), time-varying maps (*_map.nc), station histories (*_his.nc), ASCII XYZ point clouds (*.xyz), and .d3dv.json workspaces. Use for mesh/bathymetry statistics, station or model-wide time series, spatial queries, deterministic headless PNG renders and animations, and NetCDF mesh health checks on Linux or Windows.
---

# d3dview / d3d-cli

`d3dview` is the desktop GUI; `d3d-cli` is its headless companion (same `d3d-core` +
`d3d-render` engine, zero GUI dependencies). **Use `d3d-cli` for agent/CI work**: it never
opens a window, needs no `DISPLAY`/`WAYLAND_DISPLAY`, and reads inputs read-only.

## MCP server (prefer when available)

`d3d-cli mcp` is a built-in stdio Model Context Protocol (MCP) server exposing the same
functionality as native tools. If your harness connects the `d3dview` MCP server (or exposes
tools named `d3dview_<tool>` / namespace `d3dview`), prefer those tools over shelling out:

- Tools: `describe`, `self_check`, `adapters`, `inspect`, `probe`, `times`, `stations`,
  `series`, `stats`, `validate`, `query`, `render` (returns JSON + PNG image content; `out`
  optional), `screenshot` (full-window `d3dview` GUI capture; returns JSON + PNG image
  content; needs a desktop display; `out` optional), `animate`, `workspace`, `batch`.
- Resources: `d3dview://docs/skill`, `d3dview://docs/cli`, `d3dview://describe`.
- Prompts: `inspect_grid`, `extract_series`, `render_preview`, `animate_map`.

Register in OpenCode with `opencode mcp add d3dview --global -- d3d-cli mcp` (or config
`mcp.servers.d3dview: {type:"local", command:["d3d-cli","mcp"], protocol:"legacy"}`); full
details are in `docs/mcp.md`. Tool failures set `isError:true` with the same JSON error object
as the CLI. When MCP is not available (or shell/batch is simpler), use the `d3d-cli` commands
below — both paths share the same contract.

## Find and verify the binary

- Linux install: `d3d-cli` (usually `~/.local/bin/d3d-cli`, may need full path).
- Source checkout: `./target/release/d3d-cli` (or `cargo run --release -p d3d-cli -- ...`).
- Extracted release: `bin/d3d-cli` (Linux tarball) or `d3d-cli.exe` in the extracted Windows
  zip folder (keep the bundled DLLs beside the exes).
- Check availability and capabilities:

```bash
d3d-cli --version
d3d-cli --describe --json            # authoritative machine-readable command/flag reference
d3d-cli --json self-check            # netcdf_c_linked, adapters, ffmpeg, log/config paths
d3d-cli --json adapters              # all wgpu adapters; device_type Cpu = software fallback
```

If `d3d-cli` is missing, install d3dview or use the release package; do not invent flags —
`d3d-cli --describe --json` and `d3d-cli --help` are authoritative. Full reference:
`docs/cli.md` (in the repo, or `share/doc/d3dview/docs/cli.md` after a Linux install).

## Golden rules

- **Always pass `--json`** when parsing output. stdout is exactly one JSON object (success or
  `{schema_version, ok:false, error:{code,kind,message}}`) — except `batch`, which prints a
  JSON array. Logs/progress go to stderr/the log file, never stdout.
- Add `--no-timing` to `inspect`, `stats`, and `render` for byte-stable/golden JSON
  (`animate` always reports `elapsed_ms`).
- **Check the exit code**, not just stdout: `0` ok · `1` IO/runtime · `2` bad args ·
  `3` missing mesh topology / unsupported format · `4` CRS mismatch (reserved) · `5` missing
  or corrupt file/workspace · `6` no suitable adapter (or unknown `--backend`/`--adapter`) ·
  `7` validation failed / unknown id or variable · `8` timeout/cancelled.
- **No GPU required** for `inspect`, `probe`, `times`, `stations`, `series`, `stats`,
  `validate`, `query`, `workspace`, `adapters`, `self-check`. `render` and `animate` need a
  GPU adapter; on headless/CI machines pass `--backend cpu` (requires a `Cpu` adapter such as
  Mesa llvmpipe/lavapipe — it exits `6` rather than silently using a hardware GPU).
- **Indices are 0-based**: faces, nodes, timesteps, station indices.
- **Time selectors**: `--time <index|ISO-8601 UTC>` (nearest timestep for ISO);
  `--time-range a:b` is inclusive and accepts indices or ISO UTC timestamps (timestamps with
  `:` work; an empty side means first/last; `a..b` and `a,b` aliases are accepted).
- **Large files**: pass `--timeout SECS` to mesh-loading commands (`stats`, `validate`,
  `query`, `render`, `batch` mesh ops) or `animate`; metadata/station commands do not check it.
- **Multiple ops on one file**: use `batch` so the mesh is loaded/indexed once (`times` and
  `animate` are not batch ops).
- Quote paths with spaces; use Python or `jq` to parse JSON. Inputs are opened read-only;
  write outputs/workspaces only where the user asks.

## Discover the data first

File roles: `*_net.nc` static UGRID grid, `*_map.nc` time-varying map, `*_his.nc` station
history (no UGRID mesh), `*.xyz` ASCII `x y z` point clouds. `inspect`/`probe` classify
NetCDF files by content, so don't rely only on names. `.xyz` files are **raw points** (no
binning/gridding, static/no time axis): `inspect` returns `container:"XYZ"`,
`geometry:"points"`, `counts:{points}` plus `xyz{points,skipped_lines,min_z,max_z,mean_z}`;
`stats --var z|x|y` gives point stats; `query --lon/--lat` or `--points` returns the nearest
raw point (`nearest_point{index,x,y,z,distance}`; `--face/--node` exit 3); `validate`,
`render` (points colored by z) and `points` workspace layers work (`animate` exits 3). In
the GUI, open `.xyz` by drag-drop / `Ctrl+O` / `d3dview file.xyz`; points are colored by z
and **clicking a point shows its value** (index, z, coordinates) in the canvas callout,
Inspector, log and toast.

```bash
d3d-cli --json --no-timing inspect grid.nc | jq '{counts,crs,bbox,data_variables}'
d3d-cli --json --no-timing inspect grid.nc --all-vars      # include Aux/Index/GridMapping
d3d-cli --json --no-timing inspect points.xyz | jq '{container,geometry,counts,xyz}'
d3d-cli --json --no-timing --backend cpu render points.xyz -o points.png --colorbar
d3d-cli --json --no-timing query points.xyz --lon 90.0 --lat 21.0   # nearest raw point
d3d-cli --json --no-timing probe file.nc                  # raw NetCDF metadata (dims/vars/attrs)
d3d-cli --json --no-timing times grid_map.nc | jq '{time,time_variables,variables}'
d3d-cli --json --no-timing times FlowFM_his.nc             # note + station variables, mesh_variable:null
```

- `inspect` returns counts (`nodes`/`faces`/`edges`), `crs` (`kind`, `epsg`, `wkt`), `bbox`,
  `container` (`NETCDF3_CLASSIC` or `NETCDF4/HDF5`), `time_axis` (object or `null`),
  `data_variables`, fill values, and mesh variable names.
- `times` returns the CF axis (`count`, `iso`, `start_iso`, `end_iso`, ...) and
  time-varying variables; it works on maps, station histories, and static grids.

### Station history files (`*_his.nc`)

```bash
d3d-cli --json --no-timing stations FlowFM_his.nc
d3d-cli --json --no-timing series FlowFM_his.nc --station sagarhooghli \
  --var waterlevel --time-range 0:5
d3d-cli --json --no-timing series FlowFM_his.nc --station 2 --var bedlevel   # static value
d3d-cli --json --no-timing series FlowFM_his.nc --var water_balance_Gravitational_Input
```

- `stations` lists 0-based station entries (`index`, `id`, `name`, `x`, `y`) plus
  `station_variables` (per-station time series), `static_variables` (per-station constant) and
  `global_variables` (model-wide series).
- `series` requires `--var`. Per-station time variables require `--station <idx|name>`
  (missing → exit 2; unknown station/variable → exit 7). Model-wide variables omit
  `--station` (passing it → exit 2). Static variables return `kind:"static"` with `value`
  (with station) or all-station `values` (without station). Time series include `values`,
  `times_iso`, `times_seconds`, `stats {count,finite,min,max,mean}`, `time_range`; non-finite
  samples are JSON `null`.
- `render`/`animate` reject `*_his.nc` (exit 3: no mesh topology).

### Statistics, validation, spatial queries

```bash
d3d-cli --json stats grid.nc --var z
d3d-cli --json stats grid.nc --var area          # geodesic WGS84 face areas (m2)
d3d-cli --json stats grid.nc --var edge_length
d3d-cli --json validate grid.nc                  # exit 0, report.valid/issues
d3d-cli --json validate grid.nc --strict         # exits 7 with ok:false + report if invalid
d3d-cli --json query grid.nc --lon 90.0 --lat 21.0
d3d-cli --json query grid.nc --points "[[90.0,21.0],[90.1,21.1]]"
d3d-cli --json query grid.nc --face 1234
d3d-cli --json query grid.nc --node 0
```

- `stats` returns count/missing/min/p5/mean/median/p90/p95/max; `--var` can be `z`, `area`,
  `edge_length`, or a 1-D numeric variable (unknown column exits 3).
- `validate` issues include `isolated_nodes`, `degenerate_faces`, `missing_node_z`,
  `unknown_crs`, `edge_self_loops`, `no_faces`; non-strict always exits 0.
- `query` is CPU-only; face/node ids are 0-based and out-of-range ids exit 7. `--points`
  accepts a JSON array, an inline `lon,lat;...` string, or a CSV/whitespace file path.
  Results include `hit`, `face {face_id, nodes, centroid, z, area_m2}` and
  `nearest_node {node_id, distance, z, x, y}`.

## Deterministic renders and animations

```bash
# Static grid → PNG (same renderer/overlays as the GUI)
d3d-cli --json --no-timing --backend cpu render grid.nc -o out.png \
  --width 1280 --height 800 --colormap bathymetry --stretch linear --colorbar

# Map time slice: --time is 0-based index or ISO-8601 UTC; --var picks the map variable
d3d-cli --json --no-timing --backend cpu render grid_map.nc -o t2.png \
  --time 2 --var mesh2d_s1 --colorbar
d3d-cli --json --no-timing --backend cpu render grid_map.nc -o t_iso.png \
  --time 2025-07-15T02:30:00Z --colorbar

# Workspace render (shared with the GUI)
d3d-cli --json --no-timing --backend cpu render model.d3dv.json -o model.png

# Animation: MP4/WebM/GIF need ffmpeg; PNG sequence always works
d3d-cli --json --backend cpu animate grid_map.nc -o anim.mp4 --width 1280 --height 720 \
  --fps 15 --time-range 0:9 --stride 1 --var mesh2d_s1 --colorbar
d3d-cli --json --backend cpu animate grid_map.nc -o frames/ --format png \
  --time-range 0:4 --stride 2 --progress-jsonl
```

- `render` defaults: `1280x800`, colormap `bathymetry`, stretch `linear`, `--fit`; PNG
  output JSON has `out`, `width`, `height`, `png_bytes`, `pixel_hash` (FNV-1a 64 of RGBA),
  `adapter`, `stats`, `style`, `scalar`, `time` (map slices, or `null`). `--range min,max`
  overrides the default p2–p98 smart/locked range; `--auto-percentile lo,hi` opts out of a
  map's locked global range. `--theme` is echoed but not applied.
- On `*_map.nc`, `render` defaults to timestep 0 and the default time-varying variable; use
  `times` to list valid `--time`/`--var` values. `--time`/`--var` on a static grid exits 3;
  invalid/out-of-range selectors exit 2. Same args + same adapter → identical PNG bytes
  (`pixel_hash`); compare cross-adapter output with tolerance.
- `animate` requires a time-varying map/workspace (static grids and `*_his.nc` exit 3).
  Closed/open `--time-range` and `--stride` select frames. If `ffmpeg` or a codec is
  unavailable, `animate` still exits 0 and falls back to a PNG sequence (`format:
  "png_sequence"`, `used_fallback:true`; check `out`/`out_requested` rather than assuming the
  requested container path exists). Frame pixel `hash` (`fnv1a64_rgba_frames`) is identical
  across containers on the same adapter.

## Full-window GUI screenshots (`d3dview --screenshot`)

To show the actual **d3dview UI** (toolbar, panels, canvas, status bar), not just a map canvas:

```bash
d3dview --screenshot shot.png --window-size 1280x800 path/to/grid_net.nc
d3dview --screenshot shot.png --screenshot-delay 1.0 --backend cpu model.d3dv.json
```

- Waits for files to load, GPU upload + first render, then a settle delay (`--screenshot-delay
  SECS`, default 0.75; `--screenshot-timeout SECS`, default 60), captures the whole window,
  writes the PNG, prints a JSON summary (`ok`, `command:"screenshot"`, `out`, `width`, `height`,
  `png_bytes`, `pixel_hash`, `adapter`, `files`, `delay_s`) and exits 0 (1 runtime/timeout,
  2 bad args).
- Needs a desktop display (Wayland/X11; on headless machines run under a compositor/Xvfb).
  Pass `--backend cpu` if no hardware GPU adapter is available. Window managers may
  resize/clamp `--window-size`; trust the reported `width`/`height`.
- Screenshot mode hides transient toasts and does not persist layout/recent changes. Omit
  input files to capture the welcome screen. `Ctrl+Shift+S` / the GUI export dialog only
  exports the map canvas, not the full UI.
- Via MCP, call the `screenshot` tool (`inputs` array, optional `out`/`width`/`height`/
  `delay`/`timeout`/`quality`/`backend`/`include_image`) — it launches `d3dview --screenshot`
  and returns the JSON plus the PNG image content.

## Workspace (`.d3dv.json`, shared with the GUI)

```bash
d3d-cli --json workspace create model.d3dv.json
d3d-cli --json workspace add-layer model.d3dv.json --id bathy \
  --source grid.nc --kind mesh_fill --scalar z
d3d-cli --json workspace add-layer model.d3dv.json --id coast --source coast.ldb --kind polyline
d3d-cli --json workspace add-layer model.d3dv.json --id geo --source basin.geojson --kind polyline --color "#4DA9FF"
d3d-cli --json workspace set-style model.d3dv.json --id coast --color "#FF44AA"
d3d-cli --json workspace add-layer model.d3dv.json --id stn --source FlowFM_his.nc --kind stations
d3d-cli --json workspace set-style model.d3dv.json --id bathy \
  --colormap viridis --stretch symlog --clip false --show-nan-swatch false
d3d-cli --json workspace validate model.d3dv.json
d3d-cli --json workspace list model.d3dv.json
```

- Kinds: `mesh_fill`, `mesh_edges`, `mesh_nodes`, `polyline`/`pli`, `stations`/`station`.
  `create` on an existing path needs `--force` (else exit 1); writes are atomic.
- Boundary/polyline layers get distinct default colors from a 12-color palette; set/edit a
  layer's line color with `--color "#RRGGBB"` on `add-layer`/`set-style` (or `--color none`
  to clear; invalid hex exits 2). `style.color` persists in `.d3dv.json`; in the GUI, select
  a boundary layer and use Inspector → **Line color** (color picker, hex, palette swatches).
  Hex values are normalized to `#RRGGBB`.
- `workspace validate` always exits 0 and reports `valid:false`/`issues` for invalid or
  missing/corrupt workspaces — inspect the JSON, don't rely on its exit code. Other workspace
  ops on a missing/corrupt file exit 5; duplicate/unknown layer ids exit 7.
- CLI `render`/`animate` skip `polyline` and `stations` layers and do not draw vector
  overlays; a workspace with no mesh layer exits 7.

## Batch (load each file once)

```bash
cat > ops.json <<'EOF'
{"ops":[
  {"op":"inspect","file":"grid.nc"},
  {"op":"stats","file":"grid.nc","var":"area"},
  {"op":"query","file":"grid.nc","lon":90.0,"lat":21.0},
  {"op":"validate","file":"grid.nc"},
  {"op":"render","input":"grid.nc","out":"out.png","width":800,"height":600}
]}
EOF
d3d-cli --json batch ops.json          # or: cat ops.json | d3d-cli --json batch -
```

Supported ops: `inspect`, `stats`, `validate`, `query`, `render` (render accepts string
`time` and `var`). stdout is a JSON array of per-op results; any failing op aborts with that
op's error object/exit code. `times`/`animate` are not batch ops.

## Limits and platform notes

- `.mdu` files/model folders are resolved by the GUI only; for CLI, pass the `*_net.nc` /
  `*_map.nc` and overlay/workspace files explicitly.
- Interactive features — station explorer UI, comparison plot and its fixed 1600×1000 PNG
  export, playback, file unload — belong to the `d3dview` GUI, not `d3d-cli`.
- On Windows use `d3d-cli.exe` (console) and `d3dview.exe` (GUI); keep the bundled DLLs in
  their folder. Paths like `examples\tiny_grid.nc` work, as do PowerShell/cmd quoting rules.
  `d3dview.exe --version/--help` prints to stdout when redirected/piped.
- If in the repo checkout, quick fixtures are
  `crates/d3d-cli/tests/fixtures/tiny_grid.nc`,
  `crates/d3d-core/tests/fixtures/phase2/tiny_map.nc` (10 steps, 4 faces) and
  `crates/d3d-core/tests/fixtures/phase2/tiny_stations.nc` (3 stations). Release packages
  include `examples/tiny_grid.nc`.
- When reporting results, include the input file, key counts/CRS/time range, output paths
  (PNG/video/workspace), exit code and any relevant hash; never claim success if the exit
  code is non-zero or `ok` is false.
