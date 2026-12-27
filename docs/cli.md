# `d3d-cli` — headless agent/CI CLI

`d3d-cli` is the headless companion to `d3dview`. It links only `d3d-core` + `d3d-render`
(zero GUI toolkit crates) and renders with the same `d3d-render` scene + overlay code, so
`d3d-cli render` and GUI screenshots share the same rendering path.

## Global contract

```
d3d-cli [--json] [--quiet] [--backend auto|vulkan|gl|dx12|cpu] [--adapter NAME|IDX]
        [--timeout SECS] [--no-timing] [--describe] <command> [...]
```

- `--json`: **one JSON object on stdout** (success or error); logs go to the log file,
  progress to stderr. Non-JSON mode prints pretty JSON.
- Exit codes: `0` ok · `1` IO/runtime · `2` bad args · `3` missing mesh topology /
  unsupported format · `4` CRS mismatch · `5` missing file / corrupt workspace ·
  `6` no suitable adapter · `7` validation failed · `8` timeout/cancelled.
- No interactive prompts. stdin is only read when a command is explicitly passed `-`
  (e.g. `batch -`).
- `--backend cpu` strictly requires a `Cpu` software adapter (llvmpipe/lavapipe);
  it never silently falls back to a hardware GPU.
- `--describe --json` prints the full machine-readable command/schema description.

## Commands

| Command | Purpose |
|---|---|
| `inspect <file> [--all-vars] --json` | Classification (Data/Aux/Index/GridMapping), counts, CRS, bbox, fill values, time axis, variables, timing.load_ms |
| `stats <file> [--var z\|area\|edge_length\|<column>] --json` | count/missing/min/p5/mean/median/p90/p95/max; location node/face/edge |
| `validate <file> [--strict] --json` | isolated nodes, degenerate faces, NaN z, unknown CRS, self-loop edges; `--strict` → exit 7 when invalid |
| `query <file> --lon X --lat Y` / `--face ID` / `--node ID` / `--points ...` | CPU-only spatial queries (uniform face grid + nearest-node ring search); 0-based ids |
| `render <file\|workspace.d3dv.json> -o out.png [flags]` | Deterministic headless PNG render (same path as GUI) |
| `workspace create\|add-layer\|set-style\|remove-layer\|list\|validate\|inspect` | Build `.d3dv.json` workspaces shared with the GUI |
| `batch <script.json\|-> --json` | Run many ops while loading each file only once |
| `adapters --json` | Enumerate wgpu adapters (headless, no surface) |
| `self-check --json` | Version, adapters, selected adapter, ffmpeg, netcdf linked, log/config paths |
| `probe <file> [--all-vars] --json` | Raw NetCDF metadata (NETCDF3 + NETCDF4) |
| `describe --json` / `--describe --json` | Machine-readable command tree |

### `inspect`

```json
{"schema_version":1,"ok":true,"command":"inspect","container":"NETCDF4/HDF5",
 "counts":{"nodes":73371,"faces":74308,"edges":147681},
 "crs":{"kind":"geographic","epsg":4326,"wkt":"..."},
 "bbox":{"min_x":79.351,"max_x":98.951,"min_y":9.813,"max_y":23.137},
 "fill_values":{"mesh2d_node_z":1.0e20},
 "time_axis":null,"data_variables":["mesh2d_edge_nodes","mesh2d_face_nodes","mesh2d_node_x","mesh2d_node_y","mesh2d_node_z"],
 "hidden_variables":{"aux":0,"index":2,"grid_mapping":1},
 "variables":[...], "timing":{"load_ms":18.3}}
```

Use `--no-timing` for byte-stable golden comparisons.

### `render`

```
d3d-cli render grid_net.nc -o out.png --width 1280 --height 800 \
  [--bbox x0,y0,x1,y1] [--fit] [--edges auto|on|off] [--nodes auto|on|off] \
  [--colormap bathymetry|viridis|turbo|inferno|grayscale|flat] [--reverse] \
  [--range min,max | --auto-percentile 2,98] [--stretch linear|symlog|power] \
  [--colorbar] [--scale-bar] [--graticule] [--quality auto|high|balanced|fast] \
  [--backend cpu] [--json] [--save-workspace ws.d3dv.json]
```

- Output JSON includes `width`, `height`, `png_bytes`, `pixel_hash` (FNV-1a 64 of RGBA),
  adapter info and `stats` (`visible_tiles`, `triangles_submitted`, `lines_submitted`,
  `used_preview`, `sample_count`, `gpu_bytes`, ...).
- Deterministic: same args + same backend/adapter → identical PNG bytes; cross-adapter
  comparisons should use per-pixel/perceptual tolerance.
- `--time` is reserved for Phase 2 (`task117`) and currently exits 3 with a clear message.
- **Scalar coloring (M3):** default scalar is node `z` with `bathymetry` colormap and smart
  p2–p98 / 0 m-anchored default range; `--range min,max` overrides, `--auto-percentile lo,hi`
  or `--stretch linear|symlog|power` tune normalization, `--reverse` flips the LUT,
  `--colormap flat` falls back to flat fill. Output JSON `scalar` reports the resolved
  domain/colormap/stretch/range; `stats.geom_uploads_since_style` stays 0 for style changes.
  Workspace layers support `scalar: z | area | edge_length` with per-layer style.

### `query`

```bash
d3d-cli --json query grid_net.nc --lon 90.0 --lat 21.0
d3d-cli --json query grid_net.nc --face 1234
d3d-cli --json query grid_net.nc --node 0
d3d-cli --json query grid_net.nc --points "[[90.0,21.0],[90.1,21.1]]"
d3d-cli --json query grid_net.nc --points points.csv
```

A point result has `hit`, `face {face_id, nodes, centroid, z, area_m2}`, and
`nearest_node {node_id, distance, z, x, y}`. Face ids/nodes are 0-based. `z` for a face is
the mean of finite corner z values (`null` if none).

### `workspace` (`.d3dv.json`, schema_version 1)

```bash
d3d-cli --json workspace create model.d3dv.json
d3d-cli --json workspace add-layer model.d3dv.json --id bathy --name Bathymetry \
  --source grid_net.nc --kind mesh_fill --scalar z
d3d-cli --json workspace set-style model.d3dv.json --id bathy --colormap bathymetry \
  --range-min=-30 --range-max=10 --stretch symlog --reverse true --opacity 0.9
d3d-cli --json workspace list model.d3dv.json
d3d-cli --json workspace validate model.d3dv.json
d3d-cli --json workspace inspect model.d3dv.json
d3d-cli --json workspace remove-layer model.d3dv.json --id bathy
```

Kinds: `mesh_fill`, `mesh_edges`, `mesh_nodes`, `polyline`; stretches: `linear`, `symlog`,
`power`. Writes are atomic (temp file + rename). Negative numbers can be passed as
`--range-min=-30` or `--range-min -30`.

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

A top-level JSON array is also accepted; `-` reads stdin. The mesh for each file is loaded
and indexed once (`MeshQueryIndex`) and reused across ops. stdout is a JSON array of
per-op results; progress lines go to stderr (suppressed with `--quiet`).

## No-display / CI usage

```bash
export DISPLAY= WAYLAND_DISPLAY=
d3d-cli --backend cpu adapters --json     # lists llvmpipe/lavapipe (device_type=Cpu) in CI
d3d-cli --backend cpu render grid_net.nc -o out.png --width 800 --height 600 --json
d3d-cli self-check --json
```

Locally install `vulkan-swrast` (`sudo pacman -S vulkan-swrast`) to exercise `--backend cpu`;
CI installs `mesa-vulkan-drivers` (lavapipe) and asserts a `Cpu` adapter is enumerated.
