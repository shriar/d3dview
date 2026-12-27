# `d3d-cli` — headless agent/CI CLI

`d3d-cli` is the headless companion to `d3dview`. It links only `d3d-core` + `d3d-render`
(zero GUI toolkit crates) and renders with the same `d3d-render` scene + overlay code, so
`d3d-cli render` and GUI screenshots share the same rendering path.

## Global contract

```
d3d-cli [--json] [--quiet] [--backend auto|vulkan|gl|dx12|cpu] [--adapter NAME|IDX]
        [--timeout SECS] [--no-timing] [--describe] <command> [...]
```

- `--json`: **one JSON object on stdout** (success or error) for every command except
  `batch`, which prints a JSON array of per-op results; logs go to the log file, batch
  progress to stderr. Non-JSON mode prints pretty JSON. `--quiet` suppresses non-error
  stderr (batch progress; error text in non-JSON mode).
- Exit codes: `0` ok · `1` IO/runtime (e.g. `workspace create` on an existing file, PNG
  encode) · `2` bad args (clap/parse errors, unknown kind/stretch/colormap/quality/edges/nodes)
  · `3` missing mesh topology / unsupported format (valid NetCDF without UGRID mesh, `--time`,
  unknown `stats` column) · `4` CRS mismatch (reserved in the shared error enum; the CLI
  currently has no command that emits it — CRS compatibility is checked by the GUI open path)
  · `5` missing file / non-NetCDF file / corrupt workspace / unreadable batch script ·
  `6` no suitable adapter (including invalid `--backend` and unmatched `--adapter`) ·
  `7` validation failed (`validate --strict`, out-of-range `query --face/--node`,
  duplicate/unknown workspace layer id) · `8` timeout/cancelled.
- No interactive prompts. stdin is only read when a command is explicitly passed `-`
  (e.g. `batch -`).
- `--backend cpu` strictly requires a `Cpu` software adapter (llvmpipe/lavapipe) for commands
  that create a GPU context (`render`, `self-check` adapter selection); it never silently
  falls back to a hardware GPU and exits `6` if none is found. `adapters` only enumerates
  adapters for the selected backend(s) and ignores `--adapter` / CPU preference.
- `--timeout SECS` is checked at mesh-read checkpoints (`stats`, `validate`, `query`, `render`
  and `batch` mesh ops); metadata-only `inspect`, `probe` and `workspace` commands do not
  check the timeout (they still exit `0` with `--timeout 0`). `--timeout 0` exits `8` on the
  mesh-loading commands.
- `--no-timing` omits the non-deterministic `timing` object from `inspect`, `stats`, `render`
  (and batch inspect/stats/render results).
- `--adapter NAME|IDX`: numeric index is into the compatible adapter list for the selected
  backend(s); with `--backend cpu` only Cpu adapters are eligible.
- `--describe --json` prints the full machine-readable command/schema description; running
  with no command prints the same description.

## Commands

| Command | Purpose |
|---|---|
| `inspect <file> [--all-vars] --json` | Classification (Data/Aux/Index/GridMapping), counts, CRS, bbox, fill values, time axis, variables, timing.load_ms |
| `stats <file> [--var z\|area\|edge_length\|<column>] [--percentiles] --json` | count/missing/min/p5/mean/median/p90/p95/max; location node/face/edge. `--percentiles` is accepted but all percentiles are always emitted. `face_area` aliases `area`; any other name reads a 1-D numeric variable and infers location by length (else exit 3) |
| `validate <file> [--strict] --json` | Issue kinds: `isolated_nodes`, `degenerate_faces`, `missing_node_z`, `unknown_crs`, `edge_self_loops`, `no_faces`; non-strict always exits 0 with `ok:true`; `--strict` exits 7 with `ok:false` + `report` when invalid |
| `query <file> --lon X --lat Y` / `--face ID` / `--node ID` / `--points ...` | CPU-only spatial queries (uniform face grid + nearest-node ring search); 0-based ids; out-of-range face/node exits 7 |
| `render <file\|workspace.d3dv.json> -o out.png [flags]` | Deterministic headless PNG render (same path as GUI); see `render` below |
| `workspace create\|add-layer\|set-style\|remove-layer\|list\|validate\|inspect` | Build `.d3dv.json` workspaces shared with the GUI |
| `batch <script.json\|-> --json` | Run many ops while loading each file only once; stdout is a JSON array |
| `adapters --json` | Enumerate wgpu adapters for the selected backend(s) (headless, no surface) |
| `self-check --json` | Version, adapters, selected adapter (or null), ffmpeg path, netcdf linked, log/config paths |
| `probe <file> [--all-vars] --json` | Raw NetCDF metadata (NETCDF3 + NETCDF4) under `metadata`; default filters variables to `mesh2d*`/`time*`/`crs*`/`wgs84` names, `--all-vars` shows all |
| `describe --json` / `--describe --json` | Machine-readable command tree (also printed when no command is given) |

### `inspect`

```json
{"schema_version":1,"ok":true,"command":"inspect","file":"grid_net.nc","container":"NETCDF4/HDF5",
 "counts":{"nodes":73371,"faces":74308,"edges":147681},
 "crs":{"kind":"geographic","epsg":4326,"wkt":"..."},
 "bbox":{"min_x":79.351,"max_x":98.951,"min_y":9.813,"max_y":23.137},
 "bbox_order":["min_x","max_x","min_y","max_y"],
 "fill_values":{"mesh2d_edge_nodes":-1,"mesh2d_face_nodes":-1,"mesh2d_node_x":"NaN","mesh2d_node_y":"NaN","mesh2d_node_z":1.0e20},
 "time_axis":null,"data_variables":["mesh2d_face_nodes","mesh2d_edge_nodes","mesh2d_node_x","mesh2d_node_y","mesh2d_node_z"],
 "hidden_variables":{"aux":0,"index":2,"grid_mapping":1},
 "mesh_variable":"mesh2d","node_x_variable":"mesh2d_node_x","node_y_variable":"mesh2d_node_y",
 "face_nodes_variable":"mesh2d_face_nodes","edge_nodes_variable":"mesh2d_edge_nodes","node_z_variable":"mesh2d_node_z",
 "variables":[...], "timing":{"load_ms":18.3}}
```

`variables` contains Data variables only unless `--all-vars` is passed. `--no-timing` removes
`timing` (also from `stats`/`render`/batch results) for byte-stable golden comparisons.
`inspect` is metadata-only and does not watch `--timeout`.

### Other commands (`adapters`, `self-check`, `probe`)

- `probe` returns `{"schema_version":1,"ok":true,"command":"probe","metadata":{path,container,dimensions,variables,attributes}}`.
  By default only names containing `mesh2d`, starting with `time`, containing `crs`, or equal
  to `wgs84` are kept; `--all-vars` shows all variables.
- `adapters` returns `adapters: [{name, vendor, device, backend, device_type, driver, driver_info}]`
  for the selected backend(s); it does not filter by `--backend cpu` or `--adapter`.
- `self-check` returns `version`, `adapters`, `selected_adapter` (object or `null`), `ffmpeg`
  (path or `null`), `netcdf_c_linked`, `log_dir`, `config_dir`, `backends {requested,
  adapter_hint}`, `timeout_secs`, `renderer`.

### `render`

```
d3d-cli render <grid_net.nc|workspace.d3dv.json> -o out.png [--width 1280] [--height 800] \
  [--bbox x0,y0,x1,y1] [--fit] [--layers id1,id2] [--edges auto|on|off] [--nodes auto|on|off] \
  [--colormap bathymetry|viridis|turbo|inferno|grayscale|flat] [--reverse] \
  [--range min,max | --auto-percentile 2,98] [--stretch linear|symlog|power] \
  [--colorbar] [--scale-bar] [--graticule] [--quality auto|high|balanced|fast] \
  [--theme NAME] [--time SECS] [--backend cpu] [--json] [--save-workspace ws.d3dv.json]
```

- Defaults: width `1280`, height `800`, colormap `bathymetry`, stretch `linear`, quality
  `auto`, edges/nodes `auto`. Invalid colormap/stretch/edges/nodes/quality values exit `2`.
- `--bbox` is in mesh CRS coordinates (lon/lat degrees for geographic grids, converted to
  Web Mercator for display); `--fit` is accepted and is the default view behaviour.
- `--colormap flat` (aliases `none`/`off`) disables scalar coloring (`"scalar": null`);
  `--reverse` flips the LUT.
- Output JSON keys: `input`, `out`, `width`, `height`, `png_bytes`, `pixel_hash` (FNV-1a 64 of
  RGBA, `pixel_hash_kind: "fnv1a64"`), `adapter {name, backend, device_type}`, `stats`
  (`visible_tiles`, `total_tiles`, `uploaded_tiles`, `triangles_submitted`, `lines_submitted`,
  `used_preview`, `drew_edges`, `drew_nodes`, `sample_count`, `gpu_bytes`, `edges_lod_hidden`,
  `geom_uploads_since_style`), `style {colormap, range, auto_percentile, stretch, theme, layers}`,
  `scalar` (object `{active, domain, name, units, colormap, reverse, stretch, range_min,
  range_max}` or `null`), and `timing {load_ms}` unless `--no-timing`.
- Deterministic: same args + same backend/adapter → identical PNG bytes; cross-adapter
  comparisons should use per-pixel/perceptual tolerance.
- `--time` is reserved for Phase 2 (`task117`) and currently exits 3 with a clear message.
- `--theme` is accepted and echoed in `style.theme`; it is not applied to rendering in Phase 1.
- `--save-workspace PATH` writes a one-layer `.d3dv.json` after rendering (`id:"grid"`,
  `scalar:"z"`, `source` = input path as given, overlays from CLI flags).
- Workspace input (`.json` extension) renders the topmost visible non-polyline mesh layer
  (last layer in file order), or the last matching layer when `--layers id1,id2` is given.
  The layer's style (`colormap`, `range_min`/`range_max`, `stretch`, `reverse`, `opacity`) is
  applied; workspace overlay flags (`colorbar`, `scale_bar`, `graticule`, `title`, `timestamp`)
  are OR'd with CLI flags. Relative `source` paths resolve against the workspace file
  directory. No eligible layer → exit `7` (`ValidationFailed`).
- **Scalar coloring (M3):** default scalar is node `z` with `bathymetry` colormap and smart
  p2–p98 / 0 m-anchored default range; `--range min,max` overrides, `--auto-percentile lo,hi`
  or `--stretch linear|symlog|power` tune normalization; `stats.geom_uploads_since_style`
  stays 0 for style changes. Workspace layers support `scalar: z | area | edge_length`.

### `query`

```bash
d3d-cli --json query grid_net.nc --lon 90.0 --lat 21.0
d3d-cli --json query grid_net.nc --face 1234
d3d-cli --json query grid_net.nc --node 0
d3d-cli --json query grid_net.nc --points "[[90.0,21.0],[90.1,21.1]]"
d3d-cli --json query grid_net.nc --points points.csv
d3d-cli --json query grid_net.nc --points "90.0,21.0;90.1,21.1"
```

`--points` accepts a JSON array (`[[lon,lat],...]` or `{lon|x, lat|y}` objects), a CSV/
whitespace/semicolon-separated file path (optional header, `#` comments), or an inline
`lon,lat;lon,lat` string. Negative coordinates work (`--lon -10 --lat -5`). Exactly one query
mode is required (mixing `--lon` with `--face` exits `2`); out-of-range `--face`/`--node`
exits `7`.

Output has `mode` = `point` (`result`), `points` (`count`, `results` with an `input` array),
`face` (`face`), or `node` (`node`). A face has `face_id`, `nodes`, `node_count`, `centroid`,
`z`, `area_m2`; a node has `node_id`, `x`, `y`, `z`; a point result has `hit`, `face`,
`nearest_node {node_id, distance, z, x, y}` and `x`, `y`. Face ids/nodes are 0-based. `z` for
a face is the mean of finite corner z values (`null` if none).

### `workspace` (`.d3dv.json`, schema_version 1)

```bash
d3d-cli --json workspace create model.d3dv.json [--force]
d3d-cli --json workspace add-layer model.d3dv.json --id bathy [--name Bathymetry] \
  --source grid_net.nc [--kind mesh_fill] [--scalar z] [--hidden]
d3d-cli --json workspace set-style model.d3dv.json --id bathy --colormap bathymetry \
  [--range-min=-30] [--range-max=10] [--stretch symlog] [--reverse true] [--opacity 0.9] \
  [--edge-width 1.5] [--point-size 3] [--scalar z]
d3d-cli --json workspace list model.d3dv.json
d3d-cli --json workspace validate model.d3dv.json
d3d-cli --json workspace inspect model.d3dv.json
d3d-cli --json workspace remove-layer model.d3dv.json --id bathy
```

- Kinds: `mesh_fill` (default), `mesh_edges`, `mesh_nodes`, `polyline` (alias `pli`); stretches:
  `linear`, `symlog`, `power`. `add-layer` defaults `name` to `id`, `kind` to `mesh_fill`,
  and starts with `opacity: 1.0` (`edge_width`/`point_size` 0.0 until set); `--hidden` sets
  `visible: false`. Unknown kind/stretch exits `2`; duplicate/unknown layer id exits `7`.
- `create` on an existing file without `--force` exits `1`. Writes are atomic (temp file +
  rename). Negative numbers can be passed as `--range-min=-30` or `--range-min -30`.
- `validate` checks duplicate/empty ids, empty or missing sources (checked relative to cwd or
  the workspace file directory), and opacity 0..=1; it **always exits 0 with `ok:true`**, and
  reports `valid:false` (with `issues`) for an invalid or missing/corrupt workspace
  (`kind: "corrupt_or_missing"`). `list`/`inspect`/`add-layer`/`set-style`/`remove-layer` on a
  missing/corrupt/unreadable workspace exit `5`. `inspect` returns `layers` with
  `id, name, source, kind, visible, scalar, source_exists`, plus `view`, `overlays`,
  `schema_version_value` and `layer_count`.

### `batch` — load each file once

```json
{"ops": [
  {"op": "inspect", "file": "grid_net.nc"},
  {"op": "stats",   "file": "grid_net.nc", "var": "area"},
  {"op": "query",   "file": "grid_net.nc", "lon": 90.0, "lat": 21.0},
  {"op": "validate","file": "grid_net.nc"},
  {"op": "render",  "input": "grid_net.nc", "out": "out.png", "width": 800, "height": 600}
]}
```

A top-level JSON array is also accepted; `-` reads stdin (`batch -`). Supported ops and keys:
`inspect {file, all_vars}`, `stats {file, var}`, `validate {file}`, `query {file, lon, lat,
face, node, points}`, `render {input|file, out, width, height, bbox, layers, colormap, reverse,
range, auto_percentile, stretch, colorbar, scale_bar, graticule, edges, nodes, theme, quality,
time, save_workspace}`. The mesh for each file is loaded and indexed once (`MeshQueryIndex`,
keyed by canonical path) and reused across ops. `--json` stdout is a **JSON array** of per-op
results (each has `op` plus the op's fields; not every result includes `schema_version`);
progress lines
`batch: [i/n] ...` go to stderr (suppressed with `--quiet`). Any failing op aborts the batch
with that op's error object and exit code; unknown op → exit `2`; missing script → exit `5`.
`--timeout` applies only to ops that load the mesh (not `inspect`).

## No-display / CI usage

```bash
export DISPLAY= WAYLAND_DISPLAY=
d3d-cli --backend cpu adapters --json     # enumerates backend adapters (Cpu = llvmpipe/lavapipe in CI)
d3d-cli --backend cpu render grid_net.nc -o out.png --width 800 --height 600 --json
d3d-cli self-check --json
```

Locally install `vulkan-swrast` (`sudo pacman -S vulkan-swrast`) to exercise `--backend cpu`;
CI installs `mesa-vulkan-drivers` (lavapipe) and asserts a `Cpu` adapter is enumerated.
