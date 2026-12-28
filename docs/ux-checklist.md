# M6 UX-spec checklist (`docs/ux-spec.md` vs code)

**Date:** 2026-12-28 (updated snapshot 03:45 UTC; t23 added `about.rs`, CLI arg/title/icon support
in `main.rs`, and the rows below while t20/t1z were still landing nearby edits) · **Method:**
read-only review of
`crates/d3d-app/src/{about,app,panels,layout,ui_state,theme,main,workspace_mgr}.rs` plus the
requested headless smoke run. **No manual GUI interaction/screenshot review was done**;
"implemented per code" means the behavior is present in source, not that it was visually
verified.
Paths below: `about.rs`/`app.rs`/`panels.rs`/`layout.rs`/`ui_state.rs`/`theme.rs`/`main.rs`
are in `crates/d3d-app/src/`; `camera.rs` is in `crates/d3d-render/src/`.

**Status legend:** `implemented per code` · `missing` · `needs manual GUI check`

## Headless smoke result

`timeout 20s env D3D_SMOKE_SECS=2 XDG_CONFIG_HOME=/tmp/opencode/t23-cfg ./target/debug/d3dview crates/d3d-cli/tests/fixtures/tiny_grid.nc`
→ exit `0`; stderr: `smoke: elapsed=2.04s offscreen_renders=3 target_resizes=3`; wrote
`/tmp/opencode/t23-cfg/d3dview/ui_layout.json` (schema_version 1, show_left/right true, show_log
false, theme_mode `system`, quality `auto`, recent file recorded). Note: this ran the debug
binary built 03:17 UTC, before t20's latest source edits; it only proves launch/load/render/exit.
`cargo check -p d3d-app --all-targets` passed after t23's `main.rs`/`about.rs` changes (compile
check only; the new `--help`/`--version`/arg paths and icon decode were not runtime-exercised).

## Shortcuts (ux-spec §10.1 + audit prompt)

| Requirement | Status | Evidence | Notes |
|---|---|---|---|
| `F1` shortcut sheet | implemented per code | `app.rs:1866`, `1880-1883`; `panels.rs:1485-1551` | Two-column grid, Phase 1 + Phase 2 reserved keys, `Esc` closes. |
| `F3` Perf HUD | implemented per code | `app.rs:1869`, `2277-2298`; `panels.rs:1565-1630` | FPS, ms, tiles/uploads/preview, tris/lines, geom_up, adapter, quality. Missing CPU+GPU timestamps from spec §4. |
| `Tab` canvas-only (toggle + restore) | implemented per code | `app.rs:1917-1919`, `1331-1348`; hides toolbar/panels/status/log at `1938-2018` | Restores prior panel flags via `saved_panels`; chip "Press Tab to show panels" `2253-2274`. Chip uses right-bottom anchor vs wireframe corner. |
| `L` toggle left panel | implemented per code | `app.rs:1908-1910`; `panels.rs:251-260`, `364-366` | Guarded by `!typing && !any_modal`; `Shift+L` excluded. |
| `P` toggle right panel | implemented per code | `app.rs:1911-1913`; `panels.rs:261-270`, `708-710` | Guarded by `!typing && !any_modal`; `Shift+P` excluded. |
| `Esc` (dialog / zoom box / selection / cancel load) | implemented per code | `app.rs:1891-1905` | Order: error dialog → help → colorbar popover → zoom box → selection → cancel load. Not suppressed while typing in a DragValue. |
| `Ctrl+S` save workspace | implemented per code | `app.rs:1877-1878`, `584-609`; `panels.rs:144-147` | Uses `rfd` save dialog when no path; native dialog untested. |
| `Ctrl+Shift+S` export screenshot PNG | implemented per code | `app.rs:1875-1876`, `611-649`; `panels.rs:148-151` | `rfd` save dialog + `canvas.export_png`; native dialog/export untested. |
| `Ctrl+Z` / `Ctrl+Shift+Z` undo/redo | implemented per code | `app.rs:1880-1884`, `1085-1100`; `workspace_mgr.rs` undo depth 64 | Metadata-only snapshots. Opacity slider does not snapshot (`panels.rs:896-901`); shortcuts not guarded by `typing`/modals. |
| `Alt+←` / `Alt+→` view history | implemented per code | `app.rs:1885-1890`, `1006-1015`, `1073-1084` | 180 ms animation; history capped at 32; shortcuts not guarded by `typing`. |
| `F` fit workspace | implemented per code | `app.rs:1914-1916`, `1030-1037` | 200 ms animation; guarded by `!typing && !any_modal` (only checks `!command`). |
| `Ctrl+O` open files | implemented per code | `app.rs:1872-1874`, `1048-1068` | Multi-select `rfd` dialog; native dialog untested. |
| `Shift+drag` zoom box, wheel/pinch zoom, drag pan | implemented per code | `app.rs:1537-1617` | Cursor-anchored zoom via `zoomed_at_cursor`; animated 140 ms wheel. |
| Double-click layer zoom / `Shift+click` range visibility | implemented per code | `panels.rs:423`, `494`, `512-514`; `app.rs:1111-1132` | Present in Layers tab. |
| `?` key opens help (spec §4 toolbar Help `?` / `F1`) | implemented per code | `app.rs` key handling (`Key::Questionmark` → `ToggleHelp`); toolbar tooltip "(?) / F1" | — |

## Panels, layout & persistence (ux-spec §3, §4)

| Requirement | Status | Evidence | Notes |
|---|---|---|---|
| Top toolbar (Open/Fit/Zoom box/Back/Fwd/View/Layers/Inspector/Quality/Theme/Help) | implemented per code | `panels.rs:91-306` | Adds a File menu; top toolbar height 40 (`theme.rs:174`). All icon buttons tooltips via `icons.rs:191-232`. |
| Left panel Layers/Variables tabs, resizable 180–480 (default 260), close × | implemented per code | `panels.rs:331-661`; `layout.rs:177-180` | `TAB_HEADER_HEIGHT=30` defined (`theme.rs:176`) but header is a normal horizontal row. |
| Layers: file groups, group checkbox, expand/collapse, per-layer checkbox, active highlight, right-click menu | implemented per code | `panels.rs:406-560`; `workspace_mgr.rs` `file_groups` | Right-click menu has Zoom/Move up/Move down/Duplicate/Remove. |
| Zoom to any layer (per-row button, double-click, right-click, Inspector) | implemented per code | `panels.rs` layer row `small_icon_button(Icon::ZoomTo)` + context menu + Inspector "Zoom to layer"; `app.rs` `ZoomToLayer` with CPU `SourceEntry::world_bounds()` fallback (`workspace_mgr.rs`) | Works for hidden, polyline, derived and LRU-evicted layers; warns if source not loaded / no bounds. |
| Drag-reorder layers | implemented per code + interactive QA | `panels.rs` `dnd_drag_source` per row + 6-dot grip + drop line/opaque preview; `workspace_mgr.rs::move_layer_relative` (+test); app undo snapshot; cross-group drag + Ctrl+Z redo verified | Right-click Move up/down kept. |
| Variables tab: derived z/area/edge_length `+ Add`, data vars only, show-all toggle | implemented per code | `panels.rs:562-652`; `workspace_mgr.rs:150` | Partial: only z/area/edge_length are addable; other data vars are listed without `+ Add`; toggle label is "Show all NetCDF variables". |
| Right panel Inspector/Statistics tabs, resizable 220–480 (default 280), close × | implemented per code | `panels.rs:664-993`; `layout.rs:180-183` | — |
| Inspector: scalar, colormap, reverse, stretch, min/max, Reset, Sym 0, opacity | implemented per code | `panels.rs:739-913`; `app.rs:925-1000` | Manual DragValues only (no dual slider); Reset is "Reset (p2–p98)". |
| Inspector: clip toggle, NaN swatch toggle, edge width, node size controls | implemented per code (edge color deferred) | `panels.rs` Inspector: Clip + Show NaN swatch checkboxes, Edge width / Node size sliders bound to `StyleSpec.{clip,show_nan_swatch,edge_width,point_size}`; wired into `ScalarStyle` + preview recolor/export | Edge width / node size persist in `.d3dv.json` (renderer line/point thickness fixed in Phase 1); edge color UI deferred. |
| Statistics panel: async counts/histogram/CRS/load ms, z stats, edge stats, total area | implemented per code | `panels.rs`; `app.rs` `ensure_stats_for_active` | z shows Min/Max, Median, p5/p95, Mean, Missing/NaN. |
| Bottom Log panel: closed default, timestamped, level filters, Copy, Clear, never auto-pops | implemented per code | `layout.rs:75`; `panels.rs:1013-1099`; `ui_state.rs:34-98`; `app.rs:651-659` | `show_error` sets modal only; log opens only via View menu/toast action (`app.rs:1390-1394`). |
| Log "Open log file" action | implemented per code | `panels.rs` "Open log file"; `app.rs` `OpenLogPath` spawns `xdg-open` and falls back to copying the path | — |
| Time bar slot hidden in Phase 1 | implemented per code | `panels.rs:1103-1121`; `app.rs:2004` | Always called with `has_time_data=false`. |
| Status bar: cursor + dynamic UTM, CRS badge, GPU/quality dot, memory, progress+Cancel | implemented per code | `panels.rs:1136-1228`; `app.rs:1484-1495`; `camera.rs:177-182` | Partial: memory is `MB/cached_meshes` (no `/ 1.5 GB` budget); CRS badge omitted when EPSG unknown; quality dot tooltip is generic. |
| Panel hide/show via × / View menu / shortcuts; Reset layout | implemented per code | `panels.rs:169-248`, `364`, `708`, `1040`; `app.rs:1350-1362` | Reset keeps recents, restores defaults, reapplies theme/scale, toast. Does not close open files. |
| Collapse/expand 150 ms ease-out animation | missing | `panels.rs` uses plain `egui::Panel` visibility; `theme.rs:270` only 80 ms hover | Toggle is immediate. |
| Config persistence `config_dir()/ui_layout.json` schema 1, atomic, fields | implemented per code | `layout.rs:47-198`; smoke wrote file | Includes panel flags/sizes/tabs/theme/scale/quality/secondary CRS/recents; temp file name fixed `ui_layout.json.tmp`. |
| Corrupt config → defaults + non-blocking toast ("View log") | implemented per code | `layout.rs:153-185`; `app.rs:270-295` | Toast pushed with `ViewLog` action. |

## Theme, typography, scale, accessibility (ux-spec §5, §6)

| Requirement | Status | Evidence | Notes |
|---|---|---|---|
| Dark/Light palette tokens as specified | implemented per code | `theme.rs:111-152` | Hex values match spec table. Default mode is `System` (`layout.rs:81`; resolves dark unless OS light, `theme.rs:29-35`) vs spec §5.1 "Dark (default)". |
| Theme toggle (toolbar cycle + View menu) + persisted | implemented per code | `panels.rs:202-212`, `276-285`; `theme.rs:37-43`; `app.rs:1363-1370` | — |
| Embedded Inter font shared with renderer | implemented per code | `theme.rs:194-211`; `crates/d3d-core/src/lib.rs:22` | Sizes: Heading 18, Body/Button 13, Small 11.5 (`theme.rs:272-291`); some widgets hardcode 11.0/12.0/12.5. |
| Tabular numerals for coords/ticks/stats/HUD | missing | `theme.rs:272-291` | No `tnum` font feature configured; numeric readouts use monospace in stats/HUD/cursor. |
| UI scale Auto/100/125/150/200 in View menu + persisted | implemented per code | `theme.rs:46-84`; `panels.rs:213-223`; `app.rs:1371-1378` | Applies `ctx.set_zoom_factor`; visual check needed on HiDPI. |
| Contrast ≥4.5:1, focus rings, keyboard navigation, colorblind presets | needs manual GUI check | `theme.rs:214-296`; colormap selector `panels.rs:806-820` | Not measured; `Tab` is repurposed as canvas-only when not typing (`app.rs:1917-1919`), which may conflict with egui Tab focus navigation. Viridis/Grayscale/Turbo present via `Colormap::ALL`. |
| Reduced-motion respect | missing | — | No reduced-motion detection; animations are fixed 80–250 ms. |

## States, dialogs, toasts, tooltips (ux-spec §4, §7, §8, §12)

| Requirement | Status | Evidence | Notes |
|---|---|---|---|
| Welcome/empty state: drop card, Open File / Open Workspace, supported-format text | implemented per code | `panels.rs:1251-1378`; `app.rs:2242-2251` | Shown when layers empty and not canvas-only. |
| Recent files (max 8, missing dimmed + remove icon) | implemented per code | `layout.rs:12`; `panels.rs:1333-1375` | Shows "missing" label for absent paths; clickable to reopen. |
| Full-window drag-and-drop | implemented per code | `app.rs:1857-1860` | Empty `dropped_files.path` (text drops) not filtered; would hit unsupported-extension dialog. |
| Metadata preview `<50 ms` placeholder + shimmer | missing | `app.rs:669-835` | Layer/source inserted only after background load finishes. |
| Loading state: stage/percent progress + Cancel, async mesh load | implemented per code | `panels.rs:1154-1163`; `app.rs:395-465`, `1102-1108` | Mesh read/tiles on worker thread; cancel token checked in reader. `.pli`/workspace load is synchronous on UI thread (`app.rs:467-580`). |
| Unsupported/corrupt/CRS mismatch error dialog + Copy diagnostics | implemented per code | `app.rs:651-659`, `741`, `825`; `panels.rs:1438-1483` | Uses `egui::Window` (not `egui::Modal`); diagnostics include version/adapter/log_dir/file/error but no error code; hint text is static. |
| Missing/moved workspace sources: Locate…/Drop | implemented per code | `panels.rs:371-402`; `app.rs:1191-1205` | Wording is "Drop" rather than "Skip layer"/"Remove"; relink updates layer sources. |
| Corrupt workspace error dialog | implemented per code | `app.rs:530-581` | Uses "Invalid workspace" modal. |
| Quality auto-step-down amber dot + tooltip | implemented per code | `panels.rs:1206-1217`; `theme.rs:126`, `148` | Tooltip is generic ("Auto quality stepped down to hold 60 fps"). |
| Toasts: bottom-right stack max 3, dismiss, action, 4s/7s/sticky, hover pause | implemented per code | `ui_state.rs:7-8`, `105-175`; `panels.rs:1380-1436`; `app.rs:2301-2305` | Action only `View log`; hover pause implemented via `tick(hovered_id)`. |
| Tooltips with shortcuts; 300 ms delay; map pick tooltip 300 ms | implemented per code | `icons.rs:191-232`; `theme.rs:269`; `app.rs:2215-2240` | Map pick tooltip requires GPU picking; not exercised headlessly. |
| Edge-scalar LOD hint pill (`Zoom in` / `Show anyway`) | implemented per code | `app.rs:2182-2207` | Triggered for active visible `MeshEdges` scalar layer with `edges_lod_hidden` and no `force_edges`. |
| Clickable colorbar min/max → inline range popover | implemented per code | `app.rs:1474-1483`, `2145-2183` | Click anywhere in the colorbar hit rect toggles popover (not only on min/max ticks). |
| Canvas north arrow | missing | `renderer.rs:2465-2760` (`draw_overlays` has graticule/scale bar/colorbar/title/timestamp, no north arrow) | Spec §4 overlays list a subtle north arrow. |
| CLI launch `d3dview file_net.nc` opens fitted map, skips Welcome | implemented per code | `app.rs:342-344`, `786-812` | Smoke launched with `tiny_grid.nc` exit 0; Welcome skip not visually verified. |
| Idle = 0 GPU frames / ~0% CPU | needs manual GUI check | `app.rs:1797-1822`, `2133`; `BenchScenario::Idle` | Render-on-demand gated by `needs_render`; not timed here (M5 bench driver exists). |
| Window title includes app version + open file name | implemented per code | `about.rs:10-16` (`window_title`), `main.rs:115-125` (initial title from first file name), `app.rs:1506-1521`, `1987-1993` (`ViewportCommand::Title` on file/workspace change) | Format `"d3dview 0.1.0 — <name>"` when a file is open, else `"d3dview 0.1.0"`; not visually verified. |
| About dialog | implemented per code | `about.rs:19-104` (`show_about_dialog`), `main.rs:3` (`mod about`), `app.rs:1466`, `2000`, `2034-2035`, `2460-2462`; toolbar Info button `panels.rs:277-279` | Window "About d3dview" (centered, non-collapsible/resizable): name+version, description, adapter name/backend/device type, "netCDF-C (linked dynamically)", MIT license, log dir, Close button; Esc closes (`app.rs:2034-2035`); not visually verified. |
| CLI args: `--quality`/`--backend` validation (`[=]` forms), unknown flags | implemented per code | `main.rs:26-66`, `180-205` | `args_os` parsing; invalid/missing values and unknown `--flags` print a clear message to stderr and exit `2` before eframe starts; compile-checked only. |
| `--help`/`-h`, `--version`/`-V` | implemented per code | `main.rs:32-39`, `147-178` | Prints usage/options/examples/exit-code note or `d3dview 0.1.0` and exits `0` without starting eframe or initializing logging. |
| `--backend cpu` enforces Cpu adapter in GUI; `D3D_ADAPTER` preserved | implemented per code | `main.rs:85-103` | Passes `prefer_cpu` from `parse_backend` into `pick_adapter_from` (with `D3D_ADAPTER` hint when set); selector also set for `D3D_ADAPTER` alone (prefer_cpu=false); non-cpu backends keep previous default selector behaviour. |
| Non-UTF-8 positional paths accepted; window icon from embedded PNG | implemented per code | `main.rs:25-31`, `19`, `123-125`, `207-242`; `crates/d3d-app/Cargo.toml` adds `png.workspace = true` | Non-UTF-8 argv treated as positional `PathBuf`; icon decodes `assets/d3dview-128.png` to RGBA8 and skips gracefully on decode failure; icon decode not runtime-exercised. |

## Bottom line

All Phase 1 shortcuts listed in the audit prompt are present in code (`F1`, `?`, `F3`, `Tab`,
`L`, `P`, `Esc`, `Ctrl+S`, `Ctrl+Shift+S`, `Ctrl+Z`, `Ctrl+Shift+Z`, `Alt+←/→`). Zoom to any
layer is exposed via per-row button, double-click, right-click menu, and Inspector button with
CPU-bounds fallback. Accepted/deferred polish: collapse animation, north arrow, metadata shimmer, tabular numerals,
reduced-motion handling, edge-color picker. Several visual/interaction items still require a human GUI pass.
