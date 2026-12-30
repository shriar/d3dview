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
  encode) · `2` bad args (clap/parse errors, unknown kind/stretch/colormap/quality/edges/nodes/
  animate format/fps, invalid or out-of-range `--time`, unknown or static map `--var`, bad
  `--time-range`/`--range`, per-station `series` variable missing `--station`, model-wide
  `series` variable given `--station`) · `3` missing mesh topology / unsupported format (valid
  NetCDF without UGRID mesh, `*_his.nc` render/animate, non-station file passed to
  `stations`/`series`, `render --time`/`--var` on a file without a CF time axis, `animate` on
  a static/non-map file, unknown `stats` column) · `4` CRS mismatch (reserved in the shared
  error enum; the CLI currently has no command that emits it — CRS compatibility is checked
  by the GUI open path) · `5` missing file / non-NetCDF file / corrupt workspace / unreadable
  batch script · `6` no suitable adapter (including invalid `--backend` and unmatched
  `--adapter`) · `7` validation failed (`validate --strict`, out-of-range
  `query --face/--node`, duplicate/unknown workspace layer id, workspace with no eligible
  mesh/points layer, unknown station or variable in `series`) · `8` timeout/cancelled.
- No interactive prompts. stdin is only read when a command is explicitly passed `-`
  (e.g. `batch -`).
- `--backend cpu` strictly requires a `Cpu` software adapter (llvmpipe/lavapipe) for commands
  that create a GPU context (`render`, `self-check` adapter selection); it never silently
  falls back to a hardware GPU and exits `6` if none is found. `adapters` only enumerates
  adapters for the selected backend(s) and ignores `--adapter` / CPU preference.
- `--timeout SECS` is checked at mesh-read checkpoints (`stats`, `validate`, `query`, `render`
  and `batch` mesh ops) and per animation frame in `animate` (cancellation removes partial
  output/temp files); metadata-only/CPU commands `inspect`, `probe`, `times`, `stations`,
  `series` and `workspace` do not check the timeout (they still exit `0` with `--timeout 0`).
  `--timeout 0` exits `8` on the mesh-loading commands and `animate`.
- `--no-timing` omits the non-deterministic `timing` object from `inspect`, `stats`, `render`
  (and batch inspect/stats/render results). `animate` always reports `elapsed_ms`.
- `--adapter NAME|IDX`: numeric index is into the compatible adapter list for the selected
  backend(s); with `--backend cpu` only Cpu adapters are eligible.
- `--describe --json` prints the full machine-readable command/schema description; running
  with no command prints the same description.

## Input formats

- UGRID NetCDF: `*_net.nc` static grids, `*_map.nc` time-varying maps, `*_his.nc` station
  histories (NETCDF3_CLASSIC and NETCDF4/HDF5).
- ASCII XYZ point clouds (`*.xyz`): `x y z` per line (whitespace, comma or semicolon
  separated; optional `#`/`%`/`//` comments and non-numeric header; extra columns ignored;
  malformed lines skipped). Points are kept **raw** (no binning/gridding) and rendered as GPU
  point sprites **colored by z** through the colormap/stretch/range; clicking a point in the
  GUI shows its index, z and coordinates. CRS is detected as EPSG:4326 when coordinates fit
  lon/lat bounds, otherwise Unknown. XYZ is static (no CF time axis).
  `inspect`/`probe`/`times`/`stats`/`validate`/`query`/`render`/`workspace` support `.xyz`;
  `animate` exits `3`. `inspect` reports `container:"XYZ"`, `geometry:"points"`,
  `counts:{points}` plus `xyz{points,skipped_lines,min_z,max_z,mean_z}`; `stats --var z|x|y`
  reports point statistics; `query --lon/--lat` or `--points` returns the nearest raw point
  (`nearest_point{index,x,y,z,distance}`; `--face`/`--node` exit `3`).
- `.d3dv.json` workspaces (shared with the GUI), plus `.pli`/`.ldb`/`.geojson` overlay layers.

## Commands

| Command | Purpose |
|---|---|
| `inspect <file> [--all-vars] --json` | Classification (Data/Aux/Index/GridMapping), counts, CRS, bbox, fill values, time axis, variables, timing.load_ms; for `*.xyz` returns `container:"XYZ"`, `geometry:"points"` + point stats |
| `times <file> --json` | CF time axis + time-varying variables for `*_map.nc`, `*_his.nc` and static NetCDF; metadata-only, no GPU |
| `stations <file> --json` | `*_his.nc` station/history metadata: CRS, CF time axis, `stations[{index,id,name,x,y}]`, station/static/model-wide variable metadata; CPU-only |
| `series <file> --var <name> [--station <idx\|name>] [--time-range a:b] --json` | Station/static/model-wide series (or static value) + stats from a `*_his.nc` file; CPU-only |
| `stats <file> [--var z\|area\|edge_length\|<column>] [--percentiles] --json` | count/missing/min/p5/mean/median/p90/p95/max; location node/face/edge (XYZ points: `x`/`y`/`z`, location `point`). `--percentiles` is accepted but all percentiles are always emitted. `face_area` aliases `area`; any other name reads a 1-D numeric variable and infers location by length (else exit 3) |
| `validate <file> [--strict] --json` | Issue kinds: `isolated_nodes`, `degenerate_faces`, `missing_node_z`, `unknown_crs`, `edge_self_loops`, `no_faces`; non-strict always exits 0 with `ok:true`; `--strict` exits 7 with `ok:false` + `report` when invalid. XYZ point clouds report `container:"XYZ"`, `counts:{points}` and `unknown_crs` if applicable |
| `query <file> --lon X --lat Y` / `--face ID` / `--node ID` / `--points ...` | CPU-only spatial queries (uniform face grid + nearest-node ring search); 0-based ids; out-of-range face/node exits 7. For `.xyz`, returns the nearest raw point for `--lon/--lat` or `--points` (`--face/--node` exit 3) |
| `render <file\|workspace.d3dv.json> -o out.png [flags]` | Deterministic headless PNG render (same path as GUI), including `--time idx\|ISO` / `--var` map slices and XYZ point clouds (raw points colored by z); see `render` below |
| `animate <file\|workspace.d3dv.json> -o out [flags]` | Deterministic headless 2D map animation to MP4/WebM/GIF or PNG sequence; see `animate` below |
| `workspace create\|add-layer\|set-style\|remove-layer\|list\|validate\|inspect` | Build `.d3dv.json` workspaces shared with the GUI |
| `batch <script.json\|-> --json` | Run many ops (inspect/stats/validate/query/render; render accepts `time`/`var`) while loading each file only once; stdout is a JSON array |
| `mcp` | Run a built-in Model Context Protocol (MCP) stdio server exposing tools/resources/prompts for AI agents (see [MCP server](mcp.md)) |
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
`inspect` is metadata-only and does not watch `--timeout`. For `*_map.nc` files `time_axis`
is populated (`{units, calendar, length, variable}`; `null` for static grids).

### `times`

```bash
d3d-cli --json --no-timing times grid_map.nc
d3d-cli --json --no-timing times FlowFM_his.nc
```

For a mesh map file (`*_map.nc`, NETCDF4/HDF5 or NETCDF3_CLASSIC) `times` returns the CF time
axis, time-varying variables and all mesh variables:

```json
{"schema_version":1,"ok":true,"command":"times","file":"tiny_map.nc","container":"NETCDF4/HDF5",
 "mesh_variable":"mesh2d","crs":{"kind":"geographic","epsg":4326,"wkt":null},
 "bbox":{"min_x":90.0,"max_x":90.2,"min_y":22.0,"max_y":22.2},
 "counts":{"nodes":9,"faces":4,"edges":12},
 "time":{"units":"hours since 2025-07-15 00:00:00","calendar":"standard","count":10,
         "seconds":[...],"iso":["2025-07-15T00:00:00Z",...],
         "start_iso":"2025-07-15T00:00:00Z","end_iso":"2025-07-15T09:00:00Z",
         "range_seconds":[1752537600.0,1752570000.0],
         "range_iso":["2025-07-15T00:00:00Z","2025-07-15T09:00:00Z"],
         "bnds_seconds":[[...],...],"bnds_iso":[[...],...]},
 "time_variables":["mesh2d_node_s1","mesh2d_s1","mesh2d_ucx"],
 "variables":[
   {"name":"mesh2d_node_s1","location":"node","units":"m","long_name":"water level at nodes",
    "standard_name":"","dims":["time","nmesh2d_node"],"is_time_varying":true,"length":9},
   {"name":"mesh2d_s1","location":"face","units":"m","long_name":"water level at faces",
    "standard_name":"sea_surface_height_above_geoid","dims":["time","nmesh2d_face"],
    "is_time_varying":true,"length":4},
   {"name":"mesh2d_ucx","location":"edge","units":"m s-1","long_name":"x velocity at edges",
    "standard_name":"","dims":["time","nmesh2d_edge"],"is_time_varying":true,"length":12},
   {"name":"mesh2d_flowelem_bl","location":"face","units":"m",
    "long_name":"bathymetry at faces","standard_name":"","dims":["nmesh2d_face"],
    "is_time_varying":false,"length":4}
 ]}
```

- The fixture `tiny_map.nc`/`tiny_map_nc3.nc` (10 hourly steps) exposes face `mesh2d_s1` (and
  static `mesh2d_flowelem_bl`), node `mesh2d_node_s1` (and static `mesh2d_node_z`) and edge
  `mesh2d_ucx`. Real FlowFM map files use the same `mesh2d_*` conventions; `times` is the
  authoritative list for any file (`variable` entries carry `dims`, `length`, `location`,
  `units`, `long_name`, `standard_name`, `is_time_varying`). `time_variables` is the list of
  time-varying names in file order.
- `time` is `null` and `time_variables` is `[]` for a static grid (e.g.
  `crates/d3d-cli/tests/fixtures/tiny_grid.nc`); `crs`, `bbox`, `counts` and `variables` are
  still returned.
- For a non-mesh CF file such as `*_his.nc` (station/history output), `times` succeeds without
  a mesh and returns a reduced schema: `{schema_version, ok, command:"times", file,
  mesh_variable:null, note:"no UGRID mesh topology (station/history file); time axis parsed
  only", time:{...}, time_variables:[...], variables:[{name, location:"station",
  is_time_varying:true}]}` (no `container`/`crs`/`bbox`/`counts`). A real `FlowFM_his.nc`
  (2161 steps, 44 station variables) parses with this schema.
- `times` is metadata-only: no GPU context, no `--timeout` watch (exits `0` with
  `--timeout 0`), and missing/non-NetCDF files exit `5`.

### `stations`

```bash
d3d-cli --json --no-timing stations FlowFM_his.nc
```

Inspects a D-Flow FM station/history file (`*_his.nc`, NETCDF3_CLASSIC or NETCDF4/HDF5) on
the CPU without needing a mesh or GPU. The response includes `container`, `crs`, the CF `time`
axis (same shape as `times`), `stations` (0-based `index`, `id`, `name`, `x`, `y`), and three
variable-metadata lists: `station_variables` (per-station time series), `static_variables`
(per-station static values) and `global_variables` (model-wide time series). Each variable
entry carries `name`, `units`, `long_name`, `standard_name`, `dims`, `station_count` and
`time_count`:

```json
{"schema_version":1,"ok":true,"command":"stations","file":"FlowFM_his.nc",
 "container":"NETCDF3_CLASSIC","crs":{"kind":"geographic","epsg":4326,"wkt":null},
 "time":{"units":"seconds since 2025-07-15 00:00:00 +00:00","calendar":"standard",
         "count":12,"start_iso":"2025-07-15T00:00:00Z","end_iso":"2025-07-15T01:50:00Z",
         "seconds":[...],"iso":[...],"range_iso":[...],"bnds_iso":[...]},
 "stations":[{"index":0,"id":"chittagong","name":"chittagong","x":91.747,"y":22.2691}, ...],
 "station_variables":[{"name":"waterlevel","units":"m","long_name":"water level",
   "standard_name":"sea_surface_height","dims":["time","station"],
   "station_count":5,"time_count":12}, ...],
 "static_variables":[{"name":"bedlevel","units":"m","long_name":"bottom level",
   "standard_name":"","dims":["station"],"station_count":5,"time_count":1}],
 "global_variables":[{"name":"water_balance_Gravitational_Input","units":"TJ",
   "long_name":"water_balance_Gravitational_Input","standard_name":"",
   "dims":["time"],"station_count":0,"time_count":12}, ...]}
```

The real 019 `FlowFM_his.nc` returns 5 stations, 12 steps, 18 station variables, 1 static
variable (`bedlevel`) and 37 model-wide variables; the 016 file returns 145 steps and 8
station variables. A non-station NetCDF (no `station`/`stations` dimension, e.g. a UGRID grid)
exits `3` (`not a station history file: no ... dimension found`); a missing/non-NetCDF file
exits `5`.

### `series`

```bash
# per-station time series (0-based index or name), optional inclusive time range
d3d-cli --json --no-timing series FlowFM_his.nc --station sagarhooghli \
  --var waterlevel --time-range 0:5
# static per-station value
d3d-cli --json --no-timing series FlowFM_his.nc --station 2 --var bedlevel
# model-wide series (no station)
d3d-cli --json --no-timing series FlowFM_his.nc \
  --var water_balance_Gravitational_Input
```

`--var <name>` is required. For a per-station time variable (`waterlevel`, `velocity`, ...)
`--station <idx|name>` is required (missing → exit `2`; unknown station → exit `7`; unknown
variable → exit `7`). Model-wide variables omit `--station` (`kind:"global"`, `station:null`);
passing `--station` with a model-wide variable exits `2` (`is model-wide (no station
dimension); omit --station`). For a static variable, `--station` returns that station's single
`value` (`values:null`); omitting `--station` returns `value:null` and all-station `values` in
file order. Static responses have `kind:"static"`, `time:null`, `time_range:null`, no `stats`
or `times_*`.

Time-series response shape (`kind` is `"station"` or `"global"`):

```json
{"schema_version":1,"ok":true,"command":"series","file":"FlowFM_his.nc",
 "kind":"station",
 "station":{"index":4,"id":"sagarhooghli","name":"sagarhooghli","x":88.041,"y":21.6446},
 "var":{"name":"waterlevel","units":"m","long_name":"water level",
   "standard_name":"sea_surface_height","dims":["time","station"],
   "station_count":5,"time_count":12},
 "times_iso":["2025-07-15T00:00:00Z", ..., "2025-07-15T00:50:00Z"],
 "times_seconds":[1752537600.0, ..., 1752540600.0],
 "values":[0.0, ..., 0.023302769288420677],
 "stats":{"count":6,"finite":6,"min":0.0,
   "max":0.023302769288420677,"mean":0.009612195562416067},
 "time_range":{"start_index":0,"end_index":5,
   "start_iso":"2025-07-15T00:00:00Z","end_iso":"2025-07-15T00:50:00Z"}}
```

- `--time-range a:b` is inclusive and may use 0-based timestep indices or ISO-8601 UTC
  timestamps; timestamps containing `:` are handled, empty sides mean first/last, and
  `a..b`/`a,b` are accepted aliases. `start > end` or invalid/out-of-range selectors exit `2`.
  It applies to time-series responses; static variables ignore it.
- Non-finite/fill values are emitted as JSON `null`; `stats` counts `count` (selected steps)
  and `finite` (finite values), with `min`/`max`/`mean` `null` when `finite == 0`.
- `stations`/`series` are CPU-only (no GPU, no timeout watch) and use the same
  `d3d_core::stations` reader as the GUI Station tab; `render`/`animate` still reject
  `*_his.nc` (exit `3`) because there is no mesh topology.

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
d3d-cli render <grid_net.nc|*_map.nc|*.xyz|workspace.d3dv.json> -o out.png [--width 1280] [--height 800] \
  [--bbox x0,y0,x1,y1] [--fit] [--layers id1,id2] [--edges auto|on|off] [--nodes auto|on|off] \
  [--colormap bathymetry|viridis|turbo|inferno|grayscale|flat] [--reverse] \
  [--range min,max | --auto-percentile 2,98] [--stretch linear|symlog|power] \
  [--colorbar] [--scale-bar] [--graticule] [--quality auto|high|balanced|fast] \
  [--theme NAME] [--time idx|ISO] [--var name] [--backend cpu] [--json] \
  [--save-workspace ws.d3dv.json]
```

- Defaults: width `1280`, height `800` (both `1..=16384`), colormap `bathymetry`, stretch
  `linear`, quality `auto`, edges/nodes `auto`. Invalid colormap/stretch/edges/nodes/quality
  values exit `2`.
- `--bbox` is in mesh CRS coordinates (lon/lat degrees for geographic grids, converted to
  Web Mercator for display); `--fit` is accepted and is the default view behaviour.
- `--colormap flat` (aliases `none`/`off`) disables scalar coloring (`"scalar": null` and
  `"time": null`); `--reverse` flips the LUT.
- **Time slices (`*_map.nc`):** for a NetCDF file whose UGRID mesh has a CF time axis,
  `render` automatically renders timestep `0` and the default time-varying variable even
  without `--time`/`--var` (same pixels as `--time 0`). `--time` selects a 0-based timestep
  index or an ISO-8601 UTC timestamp (nearest timestep; e.g. `2025-07-15T02:30:00Z` resolves
  to index 2 / `02:00:00Z`). `--var` selects a time-varying variable (`mesh2d_s1` by default
  if present, else first time-varying face variable, else first time-varying variable; use
  `times` to list them). Face, node and edge map variables are supported; node-domain time
  slices bypass the static preview raster. Workspace input uses the layer's time-varying
  scalar (`scalar`) and supports `--time` too; polyline overlay layers are skipped.
- **Time metadata & range:** time-sliced renders add
  `"time":{"count":10,"index":0,"iso":"2025-07-15T00:00:00Z","variable":"mesh2d_s1",
  "location":"face","units":"m","locked_range":{"range_min":0.368,"range_max":1.774,
  "sample_steps":10,"percentiles":[2.0,98.0]}}` (numbers illustrative; `locked_range` is
  `null` when `--range`, a workspace range, or `--auto-percentile` pins/opts out). The
  locked global p2–p98 range is computed once across up to 16 evenly spaced timesteps so
  colours stay stable; `--range` or workspace `range_min`/`range_max` overrides it.
  `--auto-percentile lo,hi` opts out of the locked range and computes the requested
  percentile range per slice (`time.locked_range` is `null`). Static grids report
  `"time": null`.
- **Time-slice errors:** `--time`/`--var` on a file without a CF time axis (static `*_net.nc`,
  non-map) exits `3`; invalid selector, out-of-range index, unknown variable or static
  variable exits `2`; `*_his.nc` has no mesh topology and exits `3`. `times` lists valid
  indices, timestamps and variables.
- Output JSON keys: `input`, `out`, `width`, `height`, `png_bytes`, `pixel_hash` (FNV-1a 64 of
  RGBA, `pixel_hash_kind: "fnv1a64"`), `adapter {name, backend, device_type}`, `stats`
  (`visible_tiles`, `total_tiles`, `uploaded_tiles`, `triangles_submitted`, `lines_submitted`,
  `points_submitted`, `used_preview`, `drew_edges`, `drew_nodes`, `sample_count`, `gpu_bytes`,
  `edges_lod_hidden`, `geom_uploads_since_style`), `style {colormap, range, auto_percentile,
  stretch, theme, layers}`, `scalar` (object `{active, domain, name, units, colormap, reverse,
  stretch, range_min, range_max}` or `null`), `time` (object above or `null`), and
  `timing {load_ms}` unless `--no-timing`.
- **XYZ point clouds:** `*.xyz` (or a workspace `points` layer) renders the raw points as
  GPU point sprites colored by `z` — the same colormap/range/stretch/reverse/colorbar/pixel
  pipeline as grids. Output also includes `"geometry":"points"` and `"points": N`;
  `stats.points_submitted` is the point count; `--var z` is accepted (`--var` other than `z`
  exits `3`), `--time` exits `3`, and `--colormap flat` is rejected (exit `2`) because points
  are always colored by value. Workspace `points` layers use `style.colormap`, range,
  stretch, reverse, opacity, clip/show_nan_swatch and `style.point_size` (1–16 px; default
  2.5 in the GUI, 2.0 for CLI-created workspace layers). `--save-workspace` writes a
  one-layer workspace with `kind:"points"`, `scalar:"z"`.
- Deterministic: same args + same backend/adapter → identical PNG bytes; cross-adapter
  comparisons should use per-pixel/perceptual tolerance.
- `--theme` is accepted and echoed in `style.theme`; it is not applied to rendering.
- `--save-workspace PATH` writes a one-layer `.d3dv.json` after rendering (`id:"grid"`,
  `scalar:"z"`, `source` = input path as given, overlays from CLI flags).
- Workspace input (`.json` extension) renders the topmost visible mesh or points layer
  (last layer in file order), or the last matching layer when `--layers id1,id2` is given.
  The layer's style (`colormap`, `range_min`/`range_max`, `stretch`, `reverse`, `opacity`,
  `clip`, `show_nan_swatch`, `point_size`) is applied; workspace overlay flags (`colorbar`,
  `scale_bar`, `graticule`, `title`, `timestamp`) are OR'd with CLI flags. Relative `source`
  paths resolve against the workspace file directory. No eligible mesh/points layer → exit
  `7` (`ValidationFailed`). Polyline/station layers (`.pli`, `.ldb`, `.geojson`, `stations`)
  are skipped for selection and are not drawn by `d3d-cli render`/`animate` (the GUI renders
  them); a points workspace renders via the point-cloud path.
- **Scalar coloring (M3):** default scalar is node `z` with `bathymetry` colormap and smart
  p2–p98 / 0 m-anchored default range; `--range min,max` overrides, `--auto-percentile lo,hi`
  or `--stretch linear|symlog|power` tune normalization; `stats.geom_uploads_since_style`
  stays 0 for style changes. Workspace layers support `scalar: z | area | edge_length` and
  time-varying map variables.

### `animate`

```
d3d-cli animate <*_map.nc|workspace.d3dv.json> -o <out> [--width 1280] [--height 800] [--fps 10] \
  [--format mp4|webm|gif|png] [--crf 23] [--time-range a:b] [--stride 1] [--var name] \
  [--colormap bathymetry|viridis|turbo|inferno|grayscale] [--reverse] \
  [--range min,max | --auto-percentile lo,hi] [--stretch linear|symlog|power] \
  [--colorbar] [--scale-bar] [--graticule] [--title TEXT] [--no-timestamp] \
  [--edges auto|on|off] [--nodes auto|on|off] [--quality auto|high|balanced|fast] \
  [--layers id1,id2] [--progress-jsonl] [--ffmpeg PATH] [--timeout SECS] [--backend cpu] [--json]
```

- **Input:** a time-varying `*_map.nc` file or workspace (selected like `render`: topmost
  visible non-polyline mesh layer, or `--layers`). Static grids, plain `*_net.nc` and
  `*_his.nc` (no time axis / no mesh) exit `3`; a workspace with no eligible layer exits `7`.
- **Defaults:** `1280x800` (`1..=16384`), `fps 10`, `crf 23` (clamped to `<= 51`), `stride 1`,
  colormap `bathymetry`, stretch `linear`, quality `auto`, edges/nodes `auto`. `--fps 0` or
  unknown values exit `2`. `flat`/`none`/`off` colormaps are rejected for animation.
- **Variable:** `--var` defaults to `mesh2d_s1` if present, else the first time-varying face
  variable, else the first time-varying variable; unknown or static variables exit `2`. Node,
  face and edge variables are supported (edge variables draw mesh edges).
- **Time range:** `--time-range a:b` is inclusive; either side may be empty (`0` / last
  timestep). Endpoints may be 0-based indices or ISO-8601 UTC timestamps (timestamps
  containing `:` are handled, e.g. `2025-07-15T02:00:00Z:2025-07-15T04:00:00Z` selects
  indices 2..4); `a..b` and `a,b` are accepted as unambiguous aliases. `start > end`,
  out-of-range selectors or an empty range exit `2`. `--stride N` takes every Nth timestep
  in the range.
- **Locked range:** by default a global p2–p98 range is computed once across up to 16 sampled
  timesteps (`locked_range {range_min, range_max, sample_steps}`) so colours never flicker.
  `--range min,max` or a workspace range pins an explicit locked range (`sample_steps: 0`).
  `--auto-percentile lo,hi` (only when no explicit range is set) disables the locked range and
  recomputes the given percentiles per frame (`locked_range: null`, `per_frame_range: true`).
- **Style & overlays:** `--colorbar`, `--scale-bar`, `--graticule`, `--reverse`, `--stretch`,
  `--edges`, `--nodes`, `--quality`; `--no-timestamp` suppresses the per-frame timestamp
  badge (default `{iso}  ·  {var}`). `--title TEXT` burns an overlay title; if omitted the
  workspace `overlays.title` is used when present, otherwise the default title
  `"{var} — {file}"` (variable name, em dash, input filename) is burned. Workspace style
  (`colormap`, range, stretch, reverse, opacity, clip, show_nan_swatch) and workspace
  overlays are applied and merged with CLI flags.
- **Formats & fallback:** `--format` accepts `mp4` (H.264), `webm` (VP9), `gif`, `png`
  (aliases `png_sequence`, `png-sequence`, `sequence`); without `--format` it is inferred
  from the `-o` extension (`.mp4`/`.webm`/`.gif`, otherwise PNG sequence). MP4/WebM/GIF need
  `ffmpeg` on `PATH` (with `libx264`/`libvpx-vp9`/`gif`) or `--ffmpeg PATH`. A PNG sequence
  writes a directory of `frame_0001.png`, `frame_0002.png`, … (1-based). If ffmpeg or the
  required codec is unavailable, `animate` **does not fail**: it exits `0` and writes a PNG
  sequence to `out.with_extension("frames")` when `-o` had an extension (e.g. `anim.mp4` →
  `anim.frames`), or to `-o` itself otherwise; the result reports
  `"format":"png_sequence"`, `"used_fallback":true`, `"out"` = fallback directory,
  `"out_requested"` = requested path, and a warning on stderr unless `--quiet`.
- **Progress:** default stderr prints frame 1, every 10th and the last
  (`animate: i/n t=idx iso`); `--progress-jsonl` emits one JSON line per frame to stderr
  instead: `{type:"progress",frame,total,time_index,iso,elapsed_s,eta_s}` (`frame` is
  1-based); `--quiet` suppresses normal progress.
- **Determinism:** frames are hashed with FNV-1a 64 over concatenated RGBA frames
  (`hash_kind:"fnv1a64_rgba_frames"`). Same args + same backend/adapter → identical frame
  pixels and `hash` across containers (verified equal for MP4, WebM, GIF and PNG sequence);
  container bytes differ (`bytes` is container size or total PNG frame bytes;
  `duration_s = frames / fps`).
- **Timeout/cancel:** `--timeout SECS` is checked per frame (`--timeout 0` exits `8`
  immediately); cancellation kills ffmpeg and removes partial output/temp files.
- **Output JSON keys:** `schema_version`, `ok`, `command:"animate"`, `input`, `out`,
  `out_requested`, `format`, `width`, `height`, `fps`, `crf`, `frames`, `duration_s`, `bytes`,
  `hash`, `hash_kind`, `used_fallback`, `variable`, `location`, `units`, `time_indices`
  (rendered 0-based indices), `time_count`, `first_iso`, `last_iso`, `locked_range` (object or
  `null`), `per_frame_range`, `colormap`, `stretch`, `reverse`, `scale_bar`, `graticule`,
  `adapter {name, backend, device_type}`, `elapsed_ms`.

```bash
# MP4 (locked global range, timestamps burned in)
d3d-cli --json --backend cpu animate tiny_map.nc -o anim.mp4 --width 1280 --height 720 \
  --fps 15 --time-range 0:9 --var mesh2d_s1 --colorbar --crf 20
# PNG sequence for a subset with per-frame auto range
d3d-cli --json --backend cpu animate tiny_map.nc -o frames/ --format png \
  --time-range 0:4 --stride 2 --auto-percentile 2,98 --progress-jsonl
```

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
  [--edge-width 1.5] [--point-size 3] [--clip false] [--show-nan-swatch false] [--scalar z]
d3d-cli --json workspace add-layer model.d3dv.json --id coast --source coast.ldb --kind polyline
d3d-cli --json workspace add-layer model.d3dv.json --id geo --source basin.geojson --kind polyline --color "#4DA9FF"
d3d-cli --json workspace set-style model.d3dv.json --id coast --color "#FF44AA"
d3d-cli --json workspace add-layer model.d3dv.json --id stn --source FlowFM_his.nc --kind stations
d3d-cli --json workspace add-layer model.d3dv.json --id bathy_pts --source bathymetry.xyz --kind points
d3d-cli --json workspace list model.d3dv.json
d3d-cli --json workspace validate model.d3dv.json
d3d-cli --json workspace inspect model.d3dv.json
d3d-cli --json workspace remove-layer model.d3dv.json --id bathy
```

- **Boundary/polyline colors:** new `polyline` layers get distinct default colors from a
  12-color palette when `--color` is omitted; `--color "#RRGGBB"` (3- or 6-digit hex accepted,
  normalized to `#RRGGBB`) sets an explicit color on `add-layer`/`set-style`; `--color none`
  clears it. `style.color` is stored in `.d3dv.json` and edited in the GUI Inspector
  (**Line color** picker + palette swatches). Invalid color exits `2`; workspace validation
  reports `invalid_color`.

- Kinds: `mesh_fill` (default), `mesh_edges`, `mesh_nodes`, `polyline` (alias `pli`),
  `stations` (alias `station`), `points` (aliases `point`, `point_cloud`, `scatter`);
  stretches: `linear`, `symlog`, `power`. `add-layer` defaults `name` to `id`, `kind` to
  `mesh_fill` (auto-detected as `points` when `--source` ends in `.xyz`), and uses style
  defaults `opacity: 1.0`, `edge_width: 1.0`, `point_size: 2.0`, `clip: true`,
  `show_nan_swatch: true`, `stretch: "linear"`, `reverse: false` (colormap/range unset until
  `set-style`); `.xyz` point layers default to `scalar:"z"`, `colormap:"bathymetry"`,
  `point_size: 2.5`. `--hidden` sets `visible: false`. Unknown kind/stretch exits `2`;
  duplicate/unknown layer id exits `7`.
- **Vector overlays:** `polyline` layers can point at `.pli`, `.ldb` (Delft3D land boundaries)
  or `.geojson` (FeatureCollection/Feature/GeometryCollection/bare geometry with
  Point/MultiPoint/LineString/MultiLineString/Polygon/MultiPolygon; polygon outer rings are
  closed and holes become extra `name[hole]` polygons). The GUI opens `.ldb`/GeoJSON as overlay
  layers (polygons drawn as outlines, points as markers); `d3d-cli render`/`animate` skip
  polyline layers for mesh selection and do not draw them. CLI workspace `validate` only checks
  that the source file exists.
- **Station layers:** `stations` layers reference a `*_his.nc` station/history file; the GUI
  loads it as cyan station markers with names and enables the Station tab (variable list,
  series plot, time-range filter). `d3d-cli render`/`animate` skip `stations` layers for mesh
  selection and do not draw them (a workspace containing only station/polyline layers has no
  eligible mesh/points layer → exit `7`). CLI `workspace validate` only checks that the source
  exists, not that it is a valid station file.
- **Point layers:** `points` layers reference an ASCII `.xyz` point cloud; the GUI loads the
  raw points as z-colored sprites (click a point to see its value), and `d3d-cli render`
  renders them (workspaces containing only point layers are valid; `animate` exits `3`).
  `workspace inspect`/`validate`/list include the layer like any other.
- `set-style` supports `--clip true|false` and `--show-nan-swatch true|false` in addition to
  colormap/range/stretch/reverse/opacity/edge-width/point-size/scalar; `add-layer` and
  `set-style` return the updated `layer` object including `style.clip` and
  `style.show_nan_swatch`.
- `create` on an existing file without `--force` exits `1`. Writes are atomic (temp file +
  rename). Negative numbers can be passed as `--range-min=-30` or `--range-min -30`.
- `validate` checks duplicate/empty ids, empty or missing sources (checked relative to cwd or
  the workspace file directory), and opacity 0..=1; it **always exits 0 with `ok:true`**, and
  reports `valid:false` (with `issues`) for an invalid or missing/corrupt workspace
  (`kind: "corrupt_or_missing"`). `list`/`inspect`/`add-layer`/`set-style`/`remove-layer` on a
  missing/corrupt/unreadable workspace exit `5`. `inspect` returns `layers` with
  `id, name, source, kind, visible, scalar, source_exists`, plus `view`, `overlays`,
  `schema_version_value` and `layer_count`. `.mdu` files and model folders are resolved by the
  GUI (it queues the grid, `.ext` boundaries and nearby overlays); headless agents pass the
  `*_net.nc`/`*_map.nc` and overlays to the CLI directly.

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
time, var, save_workspace}` (`time` is a string timestep index/ISO; `var` selects a map-file
time-varying variable). `times`/`animate` are not batch ops. The mesh for each file is loaded
and indexed once (`MeshQueryIndex`, keyed by canonical path) and reused across ops. `--json`
stdout is a **JSON array** of per-op
results (each has `op` plus the op's fields; not every result includes `schema_version`);
progress lines
`batch: [i/n] ...` go to stderr (suppressed with `--quiet`). Any failing op aborts the batch
with that op's error object and exit code; unknown op → exit `2`; missing script → exit `5`.
`--timeout` applies only to ops that load the mesh (not `inspect`).

### `mcp` — Model Context Protocol stdio server

```bash
d3d-cli mcp          # newline-delimited JSON-RPC 2.0 on stdin/stdout; stdout is protocol-only
```

Runs a built-in MCP server for AI agents (full details and client config:
[`docs/mcp.md`](mcp.md)). It implements the classic `initialize` handshake (protocol revisions
`2024-11-05` .. `2025-11-25`), declines the `2026-07-28` `server/discover` probe with `-32601`
so auto-negotiating clients fall back, and exposes `tools`, `resources` and `prompts` plus
server `instructions`. Tools wrap the CLI JSON contract by invoking the current executable with
`--json`:

- Tools: `describe`, `self_check`, `adapters`, `inspect`, `probe`, `times`, `stations`,
  `series`, `stats`, `validate`, `query`, `render` (returns JSON + PNG image content; `out`
  optional, temp path if omitted), `screenshot` (full-window `d3dview` GUI capture via
  `d3dview --screenshot`; returns JSON + PNG image content; needs a desktop display),
  `animate`, `workspace`, `batch`.
- Resources: `d3dview://docs/skill`, `d3dview://docs/cli`, `d3dview://describe`.
- Prompts: `inspect_grid`, `extract_series`, `render_preview`, `animate_map`.

Global CLI flags are accepted when starting the server, but MCP tool calls take their own
`backend`/`adapter`/`timeout` arguments. `--describe --json` includes `commands.mcp` with the
tool/resource/prompt names.

## No-display / CI usage

```bash
export DISPLAY= WAYLAND_DISPLAY=
d3d-cli --backend cpu adapters --json     # enumerates backend adapters (Cpu = llvmpipe/lavapipe in CI)
d3d-cli --backend cpu render grid_net.nc -o out.png --width 800 --height 600 --json
d3d-cli --backend cpu render grid_map.nc -o t0.png --width 800 --height 600 --time 0 --json
d3d-cli --backend cpu animate grid_map.nc -o anim.mp4 --width 640 --height 480 --time-range 0:3 --json
d3d-cli self-check --json
```

Locally install `vulkan-swrast` (`sudo pacman -S vulkan-swrast`) to exercise `--backend cpu`;
CI installs `mesa-vulkan-drivers` (lavapipe) and asserts a `Cpu` adapter is enumerated.
