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

### Phase 2d addendum — multi-series comparison plot (task137)

| # | Task | Pass criterion |
|---|---|---|
| 12 | Open 019 `FlowFM_his.nc`, select `sagarhooghli`, add `waterlevel` and `velocity_magnitude` to the comparison plot | Toolbar Plot button opens empty state then shows count badge; Add auto-opens centered ~820×560 popup; 1 cyan line + legend card stats; second series orange, 2 legend cards, `Normalize (0–1)` appears/works; hover crosshair + tooltip; duplicate Add shows `already in comparison plot` toast without adding |
| 13 | Static/global station variables; grid map right-click + point card | Static `bedlevel` shows `-6.8250 m` with no Add; model-wide `water_balance_Gravitational_Input` adds; `tiny_map.nc` right-click cell shows `Add to plot: mesh2d_s1 · face #N` + `Cancel`, hover tooltip suppressed while menu open; Add fetches series; different face adds second; duplicate face/point-card add does not duplicate |
| 14 | Mixed station + grid comparison, remove one, Clear all, close/reopen | Legend lists both entries/colors/stats; hover tooltip lists both values in original units; legend `×` removes one; `Clear all` shows empty state; close/reopen retains cleared state |
| 15 | Maximize/Restore/close/themes; toolbar widths; screenshot | Default popup stable ~820×560 centered through hover/repaints; Maximize fills content area (`Restore`), Restore returns exact size/position with series preserved; close X hides/reopens; dark/light legible; markers never paint over popup; toolbar not clipped at 1280×800 or 1536×864; `docs/screenshots/comparison-plot.png` clean |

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
- Phase 2d multi-series comparison plot (task137, final release `d3dview` 19:28 build,
  isolated headless Wayland compositor 1920×1080 at scale 1/ppp 1.00, fresh XDG profile,
  synthetic pointer/keyboard + screenshots/OCR):
  - Toolbar line-chart Plot button at (381,18) (active highlight + series count badge; tooltip
    `Time-series comparison plot (N series)`) opens centered empty state with all three
    entry-point instructions; title-bar X at (1349,282) closes and toolbar reopens.
  - 019 `FlowFM_his.nc`: clicked `sagarhooghli` marker (753,209), filtered/selected
    `waterlevel`, clicked `+ Add to comparison plot` → auto-opened centered ~820×560 popup
    (title background `x551..1368, y261..302`, stable across hover/repaint), 1 cyan line,
    legend `waterlevel @ sagarhooghli` / `FlowFM_his.nc · sagarhooghli` / `min 0.0000 · max
    0.0484 · mean 0.0245 m` / `finite 12/12 · last 0.0484`. Hover crosshair + tooltip showed
    timestamp/value (e.g. `waterlevel @ sagarhooghli: 0.0052 m`). Added
    `velocity_magnitude @ sagarhooghli` → 2 lines cyan+orange, legend card (`min 0.0000 · max
    0.0271 · mean 0.0202 m s-1`, `finite 12/12 · last 0.0242`), `Normalize (0–1)` checkbox
    appeared; checking it rescaled y-axis `0.0000–1.0000`. Duplicate Add showed
    `velocity_magnitude @ sagarhooghli is already in the comparison plot`; count stayed 2.
  - Static `bedlevel` at sagarhooghli showed `-6.8250 m` + `Static value at this station (no
    time dimension).` and no Add button; model-wide `water_balance_Gravitational_Input` added
    as `... · model-wide` (12/12 finite).
  - `tiny_map.nc` (4 faces, 10 steps, `mesh2d_s1`): right-click face at (756,323) showed
    `Add to plot: mesh2d_s1 · face #2` + `Cancel`; hover held stationary over cell with menu
    open produced no pick tooltip (normal hover after Cancel showed `tiny_map.nc — mesh2d_s1`
    / `Face #2`); Cancel closed menu. Right-click face #3 at (1144,323) added via async fetch
    (fresh palette slot 0 cyan; second series orange), legend `mesh2d_s1 · face #3` /
    `tiny_map.nc · 90.1500°E, 22.1500°N` / `min 0.368 · max 1.774 m` / `finite 10/10 · last
    1.7000`. Left-click face #3 → Statistics **Point time series** card; its Add shared the
    same grid ID (duplicate toast when already present; added after Clear all).
  - Mixed 019 + `tiny_map.nc`: added station `waterlevel @ sagarhooghli` + grid
    `mesh2d_s1 · face #2`; 2 series/legend cards cyan+orange; hover tooltip listed timestamp
    + both values (`waterlevel @ sagarhooghli: 0.0484 m`, `mesh2d_s1 · face #2: 1.0000 m`).
    Legend X removed waterlevel (`1 series`); `Clear all` → `0 series` + `No time series yet`;
    close X + toolbar reopen retained cleared state.
  - Maximize/Restore/close: Maximize filled content area (title bbox `11..1908, 11..52`,
    button `Restore`) preserving 2 series + Normalize; Restore returned exactly to
    `551..1368, 261..302` preserving series/Normalize; close X works. Dark/light themes
    verified legible (`247,249,251` light bg vs `22,28,36` dark); maximized popup had no
    station labels over it. Toolbar visible/unclipped at 1280×800 and 1536×864; map
    click/face selection/Station tab regression passed.
  - Unit test: `cargo test -p d3d-app --bin d3dview plot_window` → 4 passed including
    `window_height_stays_stable_across_frames` (height/width/max/restore assertions).
  - QA bugs found and fixed by t1z before final release (all re-verified): vertical window
    growth (~28px/frame, first subtraction insufficient) → `ui.available_size()` fix; width
    growth when series plotted → reserve 40px separator/spacing; Restore to top-left (20,20)
    → `.constrain(false)` on restore frame. Minor accepted nuance: Clear all leaves a checked
    `Normalize (0–1)` visible if it was enabled.
  - Screenshot `docs/screenshots/comparison-plot.png` (1920×1080): 019, Station tab
    `sagarhooghli`, centered ~820×560 popup, `2 series`, Normalize checked, cyan `waterlevel`
    + orange `velocity_magnitude` lines, both legend cards/stats, no toasts/tooltips/hover.
    SHA-256 `94b67566568e6ae494bc5ff2c9a23d09f1451c4165978d537ccee84eca203cc4`.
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
- Comparison plot state is in-memory only (not saved in workspaces or across app restarts),
  snapshots are not cropped by the Station range filter or updated by playback, static station
  variables have no Add, grid-cell add requires the active time-varying map layer (edge time
  layers cannot add from a clicked cell), and no CSV/plot export exists. Clear all keeps a
  checked Normalize checkbox visible if it was enabled.
- Windows port deferred (`task122`); Linux-only acceptance for v0.1.0.
