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

Automated/agent-executed checks (to be supplemented by a human first-time run if available):

- GUI smoke (`D3D_SMOKE_SECS=3 ./target/debug/d3dview tiny_grid.nc` with fresh `XDG_CONFIG_HOME`) —
  opens, loads, renders offscreen, exits 0. Screenshot captured via `grim` to verify layout.
- `d3d-cli` headless contract tests: `crates/d3d-cli/tests/cli_agents.rs` (8 tests) and `cli_m0.rs` (2) —
  inspect/stats/validate/query/render/workspace/batch/describe + exit codes 2/3/5/7.
- Deterministic `render` bytes verified on the same adapter; tiny fixture render test in CI.
- Corrupt `ui_layout.json` smoke: app falls back to defaults with a toast, exit 0.
- Findings/fixes: negative `--range-min/-30` clap parsing fixed with `allow_hyphen_values`;
  batch `render` op accepts `input`/`file`; CLI workspace opening wired in M4a; Log panel never auto-pops.

## Open items for human validation

- Human first-time run of steps 1–7 on a clean profile (time to first grid, confusions, error text clarity).
- Windows port deferred (`task122`); Linux-only acceptance for v0.1.0.
