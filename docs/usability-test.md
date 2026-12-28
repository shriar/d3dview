# Usability test — M6 (task116)

Goal: a first-time user can complete a scripted Delft3D grid-viewer session with no help.

## Setup

- Fresh user profile: `XDG_CONFIG_HOME=$(mktemp -d)` (no saved layout/recents).
- Build: `cargo build --release --workspace --bins`.
- Launch options:
  - GUI: `./target/release/d3dview` or `./target/release/d3dview path/to/grid_net.nc`
  - Headless CLI: `./target/release/d3d-cli ...`
- Sample data: `/mnt/Job/Extra/002 - Research - focus/003 - MSc_Thesis/023 - Grid/test_grid_output/test_water_grid_net.nc`
  (99 MB, 1,046,218 faces) and `crates/d3d-cli/tests/fixtures/tiny_grid.nc`.

## Scripted task list (no assistance)

| # | Task | Pass criterion |
|---|---|---|
| 1 | Launch `d3dview`, open a grid via the Open button (or drag-drop / CLI arg) | Grid appears within ~1 s (99 MB), progress shown and non-blocking, Cancel visible if slow |
| 2 | Toggle layer visibility on/off | Checkbox hides/shows immediately, no hitch |
| 3 | Change colormap / stretch / range | Canvas + colorbar update instantly (no geometry re-upload; HUD counter unchanged) |
| 4 | Read a cell's depth | Hover tooltip / status bar shows lon, lat, z, face id; click selects + outlines; `Esc` clears |
| 5 | Hide/show panels | `×`, View menu, `L`, `P`, `Tab` canvas-only, Reset layout all work |
| 6 | Save workspace, restart, reopen | Layers, styles, visibility, order, camera restored; corrupt config/workspace gives friendly recovery, never crashes |
| 7 | Export screenshot (`Ctrl+Shift+S`) | PNG saved with colorbar; same pixels as `d3d-cli render` for equivalent settings |
| 8 | Use `d3d-cli` headless (no display, `--backend cpu`) | `inspect`/`stats`/`query`/`render`/`workspace`/`batch` return single-object JSON with documented exit codes |

### Phase 2c addendum — station history explorer & unload file (task132)

| # | Task | Pass criterion |
|---|---|---|
| 9 | Open `FlowFM_his.nc`, click a station marker, use the Station tab | 5 cyan markers + names; click auto-selects Station tab with counts; variable filter; station/static/model-wide selection; plot + hover readout + min/max/mean/last/finite stats; All/First half/Second half, From/To, Start/End sliders update plot/stats/ISO range; 019 (12 steps) and 016 (145 steps) both work |
| 10 | Remove a file from the app (group `✕` or right-click → Remove file from app) | All layers/GPU cache/markers for that file disappear, other files/layers intact, file still exists with same SHA-256 and toast says disk untouched; last file shows Welcome; per-layer Remove still undoable; Ctrl+Z cannot restore an unloaded file (reopen from disk/Recents) |
| 11 | Save/reopen a workspace containing a `stations` layer; use `d3d-cli stations`/`series` | Workspace reopens with station markers/click working; `stations` metadata and `series` station/static/global/time-range responses match schema; invalid args/files return documented non-zero JSON errors |

## Recorded agent walkthrough (2026-12-28)

Automated/agent-executed checks (a human first-time run on a clean profile is still recommended):

- GUI smoke on a fresh profile (`D3D_SMOKE_SECS=5`, `tiny_grid.nc` and CLI-created `v4 + .pli` workspace):
  opens, auto-fits CLI-created default-view workspaces, renders offscreen, exits 0; idle offscreen
  renders stay flat after load; window title shows `d3dview 0.1.0 — <file>`; window icon loaded;
  F1 / `?` shortcut sheet verified via synthetic key input + screenshot; `Esc` closes it.
- Zoom to any layer: verified in code/tests (`SourceEntry::world_bounds` for mesh/polyline/evicted
  layers) and visible UI (per-row zoom icon in Layers tree, Inspector "Zoom to layer", double-click,
  right-click menu); status bar adapts without overlap at tiled 984×588 window sizes.
- `d3dview --help` / `--version` / invalid `--quality`/`--backend`/unknown flag → exit 2;
  `--backend cpu` requires a Cpu adapter.
- Workspace round-trip: CLI-created `v4 + .pli` workspace opens in `d3dview` (auto-fit, both layers
  visible, PLI overlay drawn); GUI save/load shares `d3d_core::Workspace` schema.
- Headless CLI contract tests: `crates/d3d-cli/tests/cli_agents.rs` (12 tests) and `cli_m0.rs` (2) —
  inspect/stats/validate/query/render/workspace/batch/describe + exit codes 2/3/5/7/8, non-UTF-8
  paths, closed stdout, deterministic render.
- Performance gate: `python3 scripts/perf_gate.py` → `docs/m5_gate.md` (cold start, 99 MB load
  timings, idle CPU, GTX 1650 + Intel UHD 630 1440p bench matrix, CLI timings/RSS).
- Phase 2c station history explorer & file unload (task132, interactive agent QA on fresh
  release profile with synthetic pointer/keyboard + 1920×1080 screenshots/OCR):
  - Real 019 `FlowFM_his.nc` (5 stations, 12 steps, 18 station vars, static `bedlevel`, 37
    model-wide) and 016 `FlowFM_his.nc` (145 steps, 8 station vars): open as `FlowFM_his.nc —
    stations` (`stn` layer); 5 cyan markers with names; click `sagarhooghli` at logical
    (614,194) on 019 auto-switches right panel to **Station**; counts `18 station var(s) · 1
    static · 37 model-wide · 12 timestep(s)` (016: 145 steps, 8 station vars).
  - Variable filter (`waterlevel`, `bedlevel`, `vel`, `water`), static `bedlevel` value
    `-6.8250 m` at sagarhooghli, station `waterlevel` plot (019 12 points, stats `0.0000 /
    0.0484`, mean/last `0.0245 / 0.0484`, finite `12/12`; 016 145/145 finite, min/max `-1.5032
    / 1.7065`), hover readout; All/First half/Second half (`0..5`/`6..11` for 019, `0..72`/
    `72..144` for 016), From/To DragValues and Start/End sliders with live stats/plot/ISO
    bounds.
  - Workspace overlay (Whole_BoB_v4 mesh + `.ldb`/`.geojson`/`.pli` + `stations` kind) saved
    by GUI, reopened on fresh profile: `kind:"stations"` preserved, markers/click restored;
    clicking marker at logical (718,214) selected sagarhooghli with overlays active.
  - File unload via group header `✕` and right-click menu `Remove file from app (disk file
    untouched)` (plus group `Zoom to file`): verified `.nc` (2 layers), `.his.nc`, `.pli`,
    `.ldb`, `.geojson`. Other layers remained; all files existed with unchanged SHA-256; last
    removal showed `No layers loaded` Welcome card/recents; toast `Removed <file> from app: N
    layer(s) unloaded (file on disk untouched)`. Per-layer Remove + Ctrl+Z restored layers
    (`BoB v4 edges`, `Domain LDB`); Ctrl+Z after unload did not restore (undo/redo cleared by
    design — documented).
  - CLI (`./target/debug/d3d-cli`): 019/016 `stations` exit 0; `series` station
    (`sagarhooghli`/`waterlevel`/`0:5`: 6 values, min 0, max 0.0233, mean 0.0096), static
    (`bedlevel`: kind `static`, value `-49.5549` at station 2 / `-6.8250` at sagarhooghli),
    global (`water_balance_Gravitational_Input`: kind `global`, 12 values) exit 0; missing
    `--station` for per-station var, model-wide with `--station`, bad/reversed/out-of-range
    `--time-range` exit 2; unknown station/var exit 7; `stations` on `tiny_grid.nc` exit 3;
    missing file exit 5; `--timeout 0` exits 0 (CPU-only). `workspace add-layer --kind
    stations` + `validate` exit 0.
  - QA bug found/fixed: x-axis start/end labels overlapped on the narrow Station panel; t1z
    shortened labels/removed center `N steps` in the 15:24 release rebuild. Screenshot
    `docs/screenshots/station-series.png` (1920×1080) captured after relaunching the rebuilt
    binary with 019 map markers, Station tab filtered variable list, `waterlevel` plot/stats
    and active `First half` range filter; no toasts/tooltips/overlays.
- Findings/fixes during M4–M6: negative `--range-min/-30` clap parsing; batch render `input`/`file`;
  CLI-created workspace default view now auto-fits instead of showing origin; status-bar overlap on
  narrow/tiled windows; unstyled workspace layers opacity=0.05 default; `.pli` huge-count overflow
  panic; non-UTF-8 argv panics; broken-pipe panics; meaningless colorbar on all-fill `z` flat fallback.

## Packaging / clean-environment verification (v0.1.0)

- `bash scripts/package_linux.sh 0.1.0` → `dist/d3dview-0.1.0-linux-x86_64.tar.gz` (14 MB, both
  binaries stripped, docs, screenshots, `examples/tiny_grid.nc`, `.desktop` entry, SVG icon,
  `RUNTIME-DEPS.md`) + `.sha256`.
- `bash scripts/clean_env_test.sh` (PASS): extracts the tarball to a temp dir and runs with
  `env -i`, `PATH=/usr/bin:/bin` (asserts `cargo` not visible), fresh HOME/config/data/runtime:
  `d3d-cli --version/--help/self-check/inspect`, deterministic `--backend cpu` render with no
  display on llvmpipe, workspace create→style→render round-trip, `batch`, `d3dview
  --version/--help`, and GUI smoke (`smoke: elapsed=2.05s offscreen_renders=3 target_resizes=3`).
- Runtime dynamic deps: standard system libs + `libnetcdf` (linked dynamically); GUI also needs
  a Vulkan/OpenGL driver and Wayland/X11 session.

## Known accepted gaps for v0.1.0

- Human first-time usability session on a clean profile (steps 1–7 timing/confusions) not yet run;
  agent walkthrough above covers functionality, not human discoverability.
- Collapse animation, north arrow, metadata shimmer, reduced-motion handling and an edge-color
  picker are deferred polish (layer drag-and-drop reorder + right-click Move up/down work).
- `*_his.nc` has no UGRID mesh topology: the GUI Station explorer and `d3d-cli
  stations`/`series`/`times` handle metadata/series, but 2D rendering/playback/animation
  remain unsupported (`render`/`animate` exit `3`). Station names are hidden above 40
  stations. Unloading a file clears undo/redo by design — reopen it from disk/Recents.
- Windows port deferred (`task122`); Linux-only acceptance for v0.1.0.
