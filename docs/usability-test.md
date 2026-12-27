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
- Pointer drag-reorder in Layers tree (right-click Move up/down works), collapse animation, north
  arrow, metadata shimmer, reduced-motion handling and an edge-color picker are deferred polish.
- Windows port deferred (`task122`); Linux-only acceptance for v0.1.0.
