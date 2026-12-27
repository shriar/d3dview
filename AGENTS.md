# AGENTS.md — how an agent drives d3dview / d3d-cli

This project ships two binaries with one shared engine (`d3d-core` + `d3d-render`):

- `d3dview` — GUI (eframe/egui + wgpu; fixed collapsible panels)
- `d3d-cli` — headless CLI for agents, CI and scripting (zero GUI dependencies)

No display is needed for `d3d-cli`. Use `--backend cpu` when no hardware GPU is available
(software Vulkan via llvmpipe/lavapipe; on CI `mesa-vulkan-drivers` provides it).
For `render` (and `self-check` adapter selection), `--backend cpu` requires a Cpu adapter and
exits `6` if none is found — it never silently uses a hardware GPU. (`adapters` just lists all
adapters for the selected backend(s); an unknown `--backend` also exits `6`.)

## Quick agent recipes

```bash
# 1. Discover capabilities and health
d3d-cli --describe --json
d3d-cli --json self-check
d3d-cli --json adapters                     # lists all adapters; Cpu = software fallback

# 2. Inspect a grid without loading the full mesh (~20 ms on 99 MB)
d3d-cli --json --no-timing inspect grid_net.nc | jq '{counts,crs,bbox,data_variables}'
d3d-cli --json --no-timing inspect grid_net.nc --all-vars   # include Aux/Index/GridMapping

# 3. Statistics
d3d-cli --json stats grid_net.nc --var z
d3d-cli --json stats grid_net.nc --var area          # geodesic WGS84 face areas (m2)
d3d-cli --json stats grid_net.nc --var edge_length

# 4. Validate (exit 7 with --strict if issues)
d3d-cli --json validate grid_net.nc
d3d-cli --json validate grid_net.nc --strict

# 5. CPU spatial queries (no GPU)
d3d-cli --json query grid_net.nc --lon 90.0 --lat 21.0
d3d-cli --json query grid_net.nc --points "[[90.0,21.0],[90.1,21.1]]"
d3d-cli --json query grid_net.nc --face 1234
d3d-cli --json query grid_net.nc --node 0

# 6. Deterministic headless render (same renderer/overlays as GUI screenshots)
d3d-cli --json --backend cpu render grid_net.nc -o out.png --width 1280 --height 800 \
  --colormap bathymetry --stretch linear --colorbar

# 7. Build a workspace for the GUI / reuse in CLI render
d3d-cli --json workspace create model.d3dv.json
d3d-cli --json workspace add-layer model.d3dv.json --id bathy --source grid_net.nc \
  --kind mesh_fill --scalar z
d3d-cli --json workspace validate model.d3dv.json
d3d-cli --json render model.d3dv.json -o model.png

# 8. Batch many ops with a single file load
d3d-cli --json batch script.json      # or: cat script.json | d3d-cli --json batch -
```

## Contract every agent can rely on

- With `--json`, stdout is **exactly one JSON object** (success or
  `{schema_version, ok:false, error:{code,kind,message}}`) — except `batch`, which prints a
  JSON array of per-op results. Logs/progress never touch stdout.
- Exit codes: `0` ok, `1` IO/runtime, `2` bad args, `3` missing mesh topology/unsupported
  (`--time`, unknown `stats` column), `4` CRS mismatch (reserved; no CLI command currently
  emits it — CRS compatibility is checked in the GUI), `5` missing file/non-NetCDF/corrupt
  workspace, `6` no adapter/GPU, `7` validation failed (also out-of-range query ids and
  duplicate/unknown workspace layer ids), `8` timeout/cancelled (`--timeout SECS`, checked at
  mesh-read checkpoints; `inspect`/`probe`/`workspace` do not watch it).
- Face/node indices are **0-based**. Face `z` = mean of finite corner z; `null` if none.
- Deterministic render: same args + same backend/adapter → identical PNG bytes
  (`pixel_hash` is FNV-1a 64 of RGBA). Cross-adapter comparisons should use tolerance.
- Inputs are opened read-only; never modified. Workspace writes are atomic.
- `validate` non-strict always exits `0` (`report.valid`/`report.issues`); `--strict` exits `7`
  when invalid. `workspace validate` also always exits `0` and reports `valid:false` for
  invalid/missing/corrupt workspaces (`list`/`inspect`/layer edits exit `5` on those).
- `render` defaults: `1280x800`, `bathymetry`, `linear`, `auto` quality/edges/nodes; `--fit` is
  the default view; `--theme` is echoed in `style.theme` but not applied in Phase 1; `--layers
  id1,id2` filters workspace layers; `--time` exits `3` (Phase 2).
- `--no-timing` removes the non-deterministic `timing` field from `inspect`/`stats`/`render`
  (and batch results).
- `--describe --json` is the authoritative machine-readable command/schema reference (also
  printed when no command is given).
- `d3d-cli` never opens a window/surface; no `DISPLAY`/`WAYLAND_DISPLAY` needed.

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
