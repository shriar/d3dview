# M6 UX-spec checklist (`docs/ux-spec.md` vs code)

**Date:** 2026-12-28 (updated snapshot; t23 added `about.rs`, CLI arg/title/icon support
in `main.rs`, and the rows below while t20/t1z were still landing nearby edits; Phase 2c
station-explorer/file-unload, Phase 2d comparison-plot, and Phase 2e proper-plot/PNG-export
interactive QA addenda appended below) · **Method:**
read-only review of
`crates/d3d-app/src/{about,app,panels,layout,ui_state,theme,main,workspace_mgr}.rs` plus the
requested headless smoke run. The original M6 pass below was code/smoke review without manual
GUI interaction/screenshot review; the Phase 2c/2d addenda record later interactive agent QA
(synthetic pointer/keyboard input + screenshots/OCR). "Implemented per code" means the
behavior is present in source, not that it was visually verified.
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
| `Ctrl+Z` / `Ctrl+Shift+Z` undo/redo | implemented per code + interactive QA | `app.rs` key handling + `workspace_mgr.rs` undo depth 64; `unload_source` clears both stacks | Metadata-only snapshots. Opacity slider does not snapshot; shortcuts not guarded by `typing`/modals. Unloading a file clears undo/redo by design (`Ctrl+Z` cannot restore it; reopen from disk/recents). Per-layer Remove + Ctrl+Z verified. |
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
| Layers: file groups, group checkbox, expand/collapse, per-layer checkbox, active highlight, right-click menu, file unload | implemented per code + interactive QA | `panels.rs` Layers tree; `workspace_mgr.rs` `file_groups`, `unload_source` (+tests); app `UnloadSource` handler releases canvas/slice/cache resources and clears station/selection state | Per-layer right-click menu has Zoom/Move up/Move down/Duplicate/Remove (undoable). File-group header has `✕` (tooltip "Remove file from app (file on disk untouched)") and right-click menu `Remove file from app (disk file untouched)` + `Zoom to file`. Verified unload for `.nc`/`.his.nc`/`.pli`/`.ldb`/`.geojson`: all layers/markers for that file go, others stay, disk file exists and SHA-256 unchanged, last file shows Welcome; undo/redo cleared. |
| Zoom to any layer (per-row button, double-click, right-click, Inspector) | implemented per code | `panels.rs` layer row `small_icon_button(Icon::ZoomTo)` + context menu + Inspector "Zoom to layer"; `app.rs` `ZoomToLayer` with CPU `SourceEntry::world_bounds()` fallback (`workspace_mgr.rs`) | Works for hidden, polyline, derived and LRU-evicted layers; warns if source not loaded / no bounds. |
| Drag-reorder layers | implemented per code + interactive QA | `panels.rs` `dnd_drag_source` per row + 6-dot grip + drop line/opaque preview; `workspace_mgr.rs::move_layer_relative` (+test); app undo snapshot; cross-group drag + Ctrl+Z redo verified | Right-click Move up/down kept. |
| Variables tab: derived z/area/edge_length `+ Add`, data vars only, show-all toggle | implemented per code | `panels.rs:562-652`; `workspace_mgr.rs:150` | Partial: only z/area/edge_length are addable; other data vars are listed without `+ Add`; toggle label is "Show all NetCDF variables". |
| Right panel Inspector/Statistics tabs, resizable 220–480 (default 280), close × | implemented per code | `panels.rs:664-993`; `layout.rs:180-183` | Adds a third **Station** tab for `*_his.nc` station history (variable list/filter, series plot/stats, time-range filter); marker click auto-switches to it. |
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

## Phase 2c — Station history explorer & file unload (interactive QA 2026-12-28)

**Method:** fresh release `d3dview` (15:24 build with x-axis label fix), Hyprland fullscreen
1920×1080 (1536×864 logical @ 1.25), fresh `XDG_CONFIG_HOME`/`XDG_DATA_HOME`/`XDG_CACHE_HOME`/
`XDG_STATE_HOME` per run; synthetic pointer/keyboard input (`wlr-virtual-pointer` + `wtype`)
with screenshots + OCR. Real thesis files: 019 `FlowFM_his.nc` (5 stations, 12 steps, 18
station vars, 1 static, 37 model-wide) and 016 `FlowFM_his.nc` (145 steps, 8 station vars).
CLI checked with `./target/debug/d3d-cli`.

| Requirement | Status | Evidence | QA notes |
|---|---|---|---|
| Open `*_his.nc` (CLI arg/Open/drop) | implemented + interactive QA | `app.rs` `is_station_file` / `load_station_file`; `d3d_core::stations::inspect_station_file` | 019 and 016 open as `FlowFM_his.nc — stations` layer (`stn` tag) with 5 cyan map markers + name labels and load toast `Loaded FlowFM_his.nc: 5 station(s), N timestep(s), M station variable(s)` (019 12/18; 016 145/8). |
| Click station marker → Station tab | implemented + interactive QA | `app.rs` `paint_station_markers`, `station_hit_at`; `panels.rs` right tabs; `station_ui.rs` | Clicking `sagarhooghli` at logical (614,194) in 019 (and 016) auto-switched right panel to **Station**; header `Station: sagarhooghli`, coords `88.04100°E, 21.64460°N`, counts line `18 station var(s) · 1 static · 37 model-wide · 12 timestep(s)` (016: `8 station var(s) · 1 static · 37 model-wide · 145 timestep(s)`). `Clear` clears selection. |
| Workspace overlay + `stations` kind save/load | implemented + interactive QA | `workspace_mgr.rs` `add_station_layer` (`{display} — stations`, `LayerKind::Stations`, point_size 5.0); `app.rs` restore path; CLI `parse_kind` (`stations`/`station`) | CLI-built `.d3dv.json` with mesh_fill + mesh_edges + `stations` + `.ldb`/`.geojson`/`.pli` layers validated and opened in GUI; clicked station with grid overlays active → Station tab works. GUI save kept `kind:"stations"`; closing and reopening the workspace on fresh profile restored markers and station clicking. |
| Variable filter + categories | implemented + interactive QA | `station_ui.rs` `show_station_panel` (`Station variables`, `Static`, `Model-wide time series`; `var_matches`) | Typed `waterlevel` → `Station variables (1)`; `bedlevel` → `Static (1)`; `water` → station `waterlevel` + 37 model-wide water-balance rows; `vel` → 7 station matches + static `bedlevel`. Selected row outlined, group counts update. |
| Station series plot + hover + stats | implemented + interactive QA | `station_ui.rs` `paint_series_plot` / `filtered_stats`; async `read_station_series` | 019 `sagarhooghli`/`waterlevel`: 12 steps 00:00–01:50, min/max `0.0000 / 0.0484 m`, mean/last `0.0245 / 0.0484`, finite `12/12`; hover readout showed `t[6] 2025-07-15T01:00:00Z: 0.0290 m` (within plot). 016 `waterlevel`: 145/145 finite, min/max `-1.5032 / 1.7065`; hover `t[74]` value. x-axis start/end labels initially overlapped at narrow panel width; t1z fixed label shortening at 15:24 and screenshot recaptured (`docs/screenshots/station-series.png`). |
| Time-range filter | implemented + interactive QA | `station_ui.rs` buttons `All`/`First half`/`Second half`, `DragValue` From/To, `Slider` Start/End, ISO bounds + `Showing ...` | 019: First half → `From 0 to 5`, 6/6 finite, plot 00:00–00:50; Second half → `6..11`, 6/6, 01:00–01:50; All → 0..11; dragging From/To and Start/End yielded e.g. `From 2 to 9`, `From 4 to 9`, `From 4 to 6`, with stats/plot/bounds updating; Start drag alone → `2..11`, 10/10. 016 halves → `0..72` and `72..144` (73 each). 2-step custom ranges clamp correctly. |
| Static value + model-wide series | implemented + interactive QA | `read_station_static_values` / `read_global_series`; `station_ui.rs` static branch | 019 `bedlevel` at `sagarhooghli` → static `-6.8250 m` (matches CLI `-6.8250`); model-wide global plot/data accessible via Station tab when filtered; CLI/global values verified (`water_balance_Gravitational_Input`, 12 steps). |
| File unload methods + disk safety | implemented + interactive QA | `panels.rs` group `✕` + `header.container_context_menu`; `app.rs` `UnloadSource`; `workspace_mgr.rs::unload_source`; `canvas.rs::remove_source` | Verified header `✕` on 019 `.his.nc` and header `✕` on `.geojson` + `.ldb`; right-click group menu `Remove file from app (disk file untouched)` on `.nc` (2 layers) and `.pli`; group context also offers `Zoom to file`. Each toast reported `Removed <file> from app: N layer(s) unloaded (file on disk untouched)`; other files/layers stayed; removed station markers/selection cleared; `sha256sum` and existence unchanged for every source (`.his.nc`, `.nc`, `.pli`, `.geojson`, `.ldb`). Removing last file showed Welcome (`No layers loaded` + drop card/recents). |
| Per-layer Remove / undo vs unload undo clear | implemented + interactive QA | `RemoveLayer` snapshot; `unload_source` clears `undo_stack`/`redo_stack`; `file_groups` orphan fallback | Right-click layer Remove works (`BoB v4 edges` and `Domain LDB` rows removed; Ctrl+Z restored layer). After unload Ctrl+Z does nothing (nothing reappears); later layer Remove + Ctrl+Z works again (new undo entry). Documented limitation: reopen unloaded file from disk/Recents/drag-drop; unload never modifies disk. |
| CLI `stations` / `series` valid + error cases | implemented + interactive QA | `crates/d3d-cli/src/main.rs` `cmd_stations`/`cmd_series`/`resolve_time_range`; `crates/d3d-cli/tests/phase2c_stations.rs` | 019/016 `stations` exit 0; `series` 019 station/global/static/time-range outputs match schema; missing `--station` for per-station var, model-wide + `--station`, invalid/out-of-range/reversed `--time-range` exit `2`; unknown station/var exit `7`; `stations` on `tiny_grid.nc` exit `3`; missing file exit `5`; `--timeout 0` still exits `0` (CPU-only, no timeout watch). Workspace `--kind stations` add-layer/validate exit 0. |
| Screenshot | completed after t1z plot-label fix (see note) | `docs/screenshots/station-series.png` | Target 1920×1080 fullscreen: 019 map with 5 station markers/labels (sagarhooghli selected), Station tab with filtered variable list (`water`), `waterlevel` plot + stats + active First-half range filter; pointer parked on blank left panel; no toast/tooltip/notification. Captured after relaunching 15:24 release build (see final QA note). |

**Known accepted limits:** unload clears undo/redo (reopen from disk); station names hidden
above 40 stations; `*_his.nc` remains non-mesh (no 2D rendering/playback/animation; CLI
`render`/`animate` exit `3` and skip `stations` workspace layers); human first-time
discoverability session remains separate.

## Phase 2d — Multi-series comparison plot (interactive QA 2026-12-28)

**Method:** final release `d3dview` (19:28 build, after all comparison-window fixes), isolated
Wayland headless compositor, 1920×1080 logical at scale 1 (ppp 1.00), fresh
`XDG_CONFIG_HOME`/`XDG_DATA_HOME`/`XDG_CACHE_HOME`/`XDG_STATE_HOME` per run; synthetic
pointer/keyboard (`wlr-virtual-pointer` + `wtype`) with screenshots + OCR; output resized to
1280×800 and 1536×864 for toolbar checks. Data: 019 `FlowFM_his.nc` (5 stations, 12 steps) and
`crates/d3d-core/tests/fixtures/phase2/tiny_map.nc` (4 faces, 10 steps, `mesh2d_s1`).
Unit check: `cargo test -p d3d-app --bin d3dview plot_window` → 4 passed, including
`window_height_stays_stable_across_frames` (height/width/max/restore assertions).

| Requirement | Status | Evidence | QA notes |
|---|---|---|---|
| Toolbar Plot button + badge + empty state + close/reopen | implemented + interactive QA | `panels.rs` `show_toolbar` Icon::Plot + count badge; `icons.rs` `Icon::Plot`; `plot_window.rs` empty state `show_empty_state` | Fresh 019 launch: line-chart button at (381,18) (tooltip `Time-series comparison plot (N series)`); no series → centered `Time-series comparison` popup `0 series`, `No time series yet` + all three entry-point instructions; title-bar `×` at (1349,282) closes; toolbar reopens; after adding series the toolbar shows active highlight + badge count `1` / `2` (and returns to no badge after Clear all). |
| Station add, auto-open, 1 cyan line, legend, hover; 2nd series + Normalize; duplicate toast | implemented + interactive QA | `station_ui.rs` `+ Add to comparison plot`; `app.rs` `add_station_series_to_plot`/`add_comparison_series`; `plot_window.rs` `show_plot`/legend | 019 `sagarhooghli` marker at (753,209), filter/select `waterlevel`, click `+ Add to comparison plot` → window auto-opens, 1 cyan line; legend card `waterlevel @ sagarhooghli`, subtitle `FlowFM_his.nc · sagarhooghli`, `min 0.0000 · max 0.0484 · mean 0.0245 m`, `finite 12/12 · last 0.0484`. Hover crosshair + tooltip showed timestamp and value (e.g. `waterlevel @ sagarhooghli: 0.0052 m`; later mixed hover `0.0290 m`). Adding `velocity_magnitude @ sagarhooghli` → 2 lines (cyan + orange), second legend card (`min 0.0000 · max 0.0271 · mean 0.0202 m s-1`, `finite 12/12 · last 0.0242`), `Normalize (0–1)` checkbox appeared; checking it rescaled plot y-axis to `0.0000–1.0000`. Re-clicking Add for velocity → toast `velocity_magnitude @ sagarhooghli is already in the comparison plot`, count stayed 2. |
| Static no Add; model-wide add | implemented + interactive QA | `station_ui.rs` static branch returns before Add; `add_station_series_to_plot` Global label path | `bedlevel` at `sagarhooghli` showed static `-6.8250 m` + `Static value at this station (no time dimension).` and **no** `+ Add to comparison plot` button (right-panel OCR had zero Add occurrences). Model-wide `water_balance_Gravitational_Input` loaded and Add → auto-opened 1-series popup with label `water_balance_Gravitational_Input · model-wide`, 12/12 finite stats. |
| Grid right-click menu Add/Cancel + hover-pick suppression + grid series + duplicate | implemented + interactive QA | `app.rs` `open_grid_context_menu`/`show_grid_context_menu`; `poll_async_hover_pick` clears when menu open; hover tooltip guarded by `grid_menu.is_none()` | `tiny_map.nc`: right-click face at (756,323) → `Add to plot: mesh2d_s1 · face #2` + `Cancel`; hovering stationary over the cell with menu open showed no pick tooltip; `Cancel` closed menu and normal hover then showed `tiny_map.nc — mesh2d_s1` / `Face #2`. Right-click face at (1144,323) → `Add to plot: mesh2d_s1 · face #3`; clicking added asynchronously, auto-opened popup with 1 series (palette slot 0 cyan; second series on a reused session is orange), legend `mesh2d_s1 · face #3`, subtitle `tiny_map.nc · 90.1500°E, 22.1500°N`, stats `min 0.368 · max 1.774 m` / `finite 10/10 · last 1.7000`. Duplicate same face via point card showed `mesh2d_s1 · face #3 is already in the comparison plot`, count stayed 1. |
| Point-series card Add (Statistics tab) same entry | implemented + interactive QA | `series.rs` `+ Add to comparison plot` → `ShellAction::AddPointSeriesToPlot`; IDs `grid:<source>:<var>:<entity>` shared with context menu | `tiny_map.nc`: left-click face #3 → Statistics **Point time series** card `mesh2d_s1 · face #3 (90.1500°E, 22.1500°N)`; clicking `+ Add to comparison plot` shared the same ID as right-click (duplicate toast when already added); after `Clear all`, clicking the point-card Add added the grid series back (1 series). |
| Mixed station + grid; hover tooltip both; remove legend X; Clear all; close/reopen cleared | implemented + interactive QA | `plot_window.rs` legend cards/per-card close button, `clear_all`; series state lives in `app.rs` `plot_window` | Launched 019 + `tiny_map.nc` together; added station `waterlevel @ sagarhooghli` + right-click grid `mesh2d_s1 · face #2`; popup `2 series`, both legend cards, cyan+orange lines; hover tooltip below plot listed timestamp + both: `waterlevel @ sagarhooghli: 0.0484 m` and `mesh2d_s1 · face #2: 1.0000 m`. Clicking first legend `×` left `1 series` (`mesh2d_s1 · face #2`); `Clear all` → `0 series` + `No time series yet`; close X + toolbar reopen retained cleared empty state. |
| Maximize/Restore size/position/series; default ~820×560 stable; themes; markers behind popup | implemented + interactive QA | `plot_window.rs` `default_outer`, `maximized`, `pending_restore`; regression test | Default popup outer ~820×560 centered (title background bbox `x=551..1368`, `y=261..302`), stayed unchanged across hover/repaint with empty state and with 2 series (width stable after width-spacing fix). `Maximize` filled content area (title bbox `11..1908, 11..52`, button `Restore`) preserving 2 series + Normalize; `Restore` returned exactly to `551..1368, 261..302` with series/Normalize preserved. Close X works. Dark and light themes verified legible (light bg `247,249,251`, dark `22,28,36`); maximized popup had no station marker labels painting over it; normal popup also hides markers under its opaque body. |
| Toolbar 1280/1536 logical + map click/face selection/Station tab regression | implemented + interactive QA | `panels.rs` toolbar layout; `app.rs` canvas hit-testing/Station tab | Nested output resized to 1280×800 and 1536×864; top toolbar showed File/View, Layers, Inspector, line-chart Plot button and right-side Quality/Theme/Info/Help without clipping. Map hover/click face selection, Statistics point card, right-click menu, and Station marker click/Station tab all still worked. |
| Screenshot | completed (final release) | `docs/screenshots/comparison-plot.png` | 1920×1080: 019 `FlowFM_his.nc`, Station tab `sagarhooghli`, comparison popup centered ~820×560 with `2 series`, `Normalize (0–1)` checked, cyan `waterlevel @ sagarhooghli` + orange `velocity_magnitude @ sagarhooghli` lines, both legend cards/stats visible, no toasts/tooltips/hover/other windows. SHA-256 `94b67566568e6ae494bc5ff2c9a23d09f1451c4165978d537ccee84eca203cc4`. |

**QA-found bugs (all fixed by t1z before final release 19:28, then re-verified):**
1. **Window grew vertically every frame** (empty and non-empty) from double-counting
   `ui.set_min_size(inner_h)` + allocating `inner_h`; first subtraction fix still grew
   +24px/frame; replaced with `ui.available_size()` after header/separator + regression test.
2. **Window grew horizontally during repaints when a series was loaded** after the
   `available_size()` change (plot/legend row exceeded available width by ~10px/frame);
   fixed by reserving 40px for separator+spacing; width test asserts 820 across 8 frames.
3. **Restore jumped to top-left (20,20)** instead of saved centered position because the
   first un-maximized frame constrained with the maximized size; fixed with
   `.constrain(false)` on restore + exact position/size test.
- Minor accepted nuance: if `Normalize (0–1)` was checked, `Clear all` returns to the empty
  state but leaves the checked Normalize checkbox visible until unchecked/restart (series are
  cleared; close/reopen still retains the cleared empty state).

**Known accepted limits:** comparison state is session-memory only (not persisted in
workspaces/app restart), snapshots not cropped by Station range filter or updated by playback,
no CSV/plot export, static variables have no Add, grid-cell add requires the active
time-varying map layer (edge time layers cannot add from a clicked cell).

## Phase 2e — Proper comparison plot, PNG export, header X (interactive QA 2026-12-28)

**Method:** final release `d3dview` built 20:29:54 (min-size/ellipsis fix + polish), isolated
Wayland headless compositor 1920×1080 at scale 1 (ppp 1.00), fresh XDG profile, synthetic
pointer/keyboard + OCR/screenshots. 15-day multi-day data: `019 - Integrated Model - Grid cut
out/runs/019-coupled-15d-fric020/dflowfm/output/FlowFM_his.nc` — 5 stations, **2161 steps**
(`2025-07-15T00:00:00Z` → `2025-07-30T00:00:00Z`), 18 station variables including
`x_velocity`/`y_velocity` (`m s-1`). Native export dialog exercised with a private D-Bus
session whose `XDG_RUNTIME_DIR`/`WAYLAND_DISPLAY`/`XDG_CURRENT_DESKTOP=sway` matched the
isolated compositor, allowing xdg-desktop-portal-gtk to open in that sway instance.

| Requirement | Status | Evidence | QA notes |
|---|---|---|---|
| Multi-day 2161-step plot: title, axes/ticks/units, clarity, integrated legend, no floating tooltip, hover readout | implemented + interactive QA | `plot_window.rs` `chart_title`/`chart_subtitle`/`y_axis_label`/`value_ticks_for`/`time_ticks`, `show_plot`/`show_legend`; `app.rs` `add_station_series_to_plot` | Added `x_velocity @ sagarhooghli` + `y_velocity @ sagarhooghli`; derived title `sagarhooghli — x_velocity, y_velocity`, subtitle `2 series · 2025-07-15 00:00 → 2025-07-30 00:00 UTC`, y-axis `Value [m s-1]`, x-axis `Time (UTC)`, y ticks `-0.50..0.75`, span-adapted x ticks `07-15, 07-19, 07-23, 07-27` (4-day step), grid+ticks; integrated `Legend` panel right (`2 series`) with line swatches, labels/subtitles, 3 stat lines (`min -0.2706 · max 0.1533`, `mean 0.0274 m s-1`, `last 0.1178 · finite 2161/2161`; y_velocity `min -0.3598 · max 0.4771`, `mean 0.0182 m s-1`, `last -0.2448 · finite 2161/2161`). Hover readout box **inside plot** at `2025-07-21 02:29:36.606 UTC`: cyan `x_velocity @ sagarhooghli: -0.0250 m s-1`, orange `y_velocity @ sagarhooghli: 0.0357 m s-1`; crosshair + markers; no floating tooltip over chrome. |
| Normalize / 1 vs 2 titles / mixed units | implemented + interactive QA | `plot_window.rs` `chart_title`, `y_axis_label`, subtitle unit note; `ComparisonPlotState::normalize` | 2 same-station series derive `<station> — var1, var2`; 1 series title is `x_velocity @ sagarhooghli`; Normalize checked → subtitle adds ` · normalized 0–1`, y-axis `Normalized value (0–1)`, y ticks `0.00, 0.25, 0.50, 0.75, 1.00`. Added `waterlevel` (`m`) to `x_velocity` (`m s-1`) → title `sagarhooghli — x_velocity, waterlevel`, y-axis `Value (mixed units)`. |
| Default/min size, Maximize/Restore, header X + titlebar X, themes, no growth | implemented + interactive QA | `plot_window.rs` `default_outer` (500..860 × 340..590; min 640×420), header `close_button`, titlebar `open`, `maximized`/`pending_restore`; layout ellipsize + `.truncate()` legend | Default stable ~860×590 centered (`x530..1389`, title bg `531..1388, 246..287`) across hover/repaints; Maximize fills content area (`11..1908, 11..52`, button `Restore`), Restore returns exact `531..1388, 246..287` preserving 2 series+normalize. Header `×` (row right at ~1365,312) and titlebar `×` (~1368,267) both close; toolbar Plot reopen retains series/normalize; toolbar count badge stays `2`. After min fix, drag corner to min gives 640×420 (`title bbox 531..1168, 246..287`): title/subtitle/y label ellipsized or fit, legend rows show ellipsis (`finite 216...`) with remove `×` visible on both rows; no clipping. Dark (bg `22,28,36`) and light (bg `247,249,251`) legible. |
| Export PNG… success | implemented + interactive QA | `app.rs` `export_comparison_png` (rfd save dialog, default `comparison-time-series.png`, `.png` extension normalization, toast+log); `plot_window.rs` `export_comparison_png`/`render_comparison_rgba` (1600×1000 fontdue+png) | Isolated-sway portal dialog opened (`xdg-desktop-portal-gtk` tiled right 960×1080); saved `/tmp/opencode/qa-t141-export.png` (1600×1000, 618752 B, SHA-256 `5111c1757371c30c2834143d7f25ffac1ef28fbe45c967805e0dbbb22b86ec51`; identical hash on 20:09 and 20:29 runs). Visual check: title `sagarhooghli — x_velocity, y_velocity`, subtitle `2 series · 2025-07-15 00:00 → 2025-07-30 00:00 UTC`, y label `Value [m s-1]`, y ticks -0.50..0.75, x ticks `07-17, 07-20, 07-23, 07-26, 07-29`, `Time (UTC)`, both series, Legend with FlowFM_his.nc/sagarhooghli subtitles + stats, footer `d3dview · time-series comparison`; no clipping. Success toast `Exported comparison plot PNG: /tmp/omp-shell-snapshots-1000/qa-t141-export.png` (dialog export copied to `/tmp/opencode/qa-t141-export.png` for QA) and log path. |
| Export Cancel / failure path | implemented + interactive QA | `app.rs` `if let Some(mut path) = rfd::FileDialog…save_file() else { return; }`; `std::fs::write` error branch pushes error toast + log | Clicking dialog Cancel closed it, returned to unchanged 2-series plot with no toast/log error. Save to unwritable root `/qa-t141-fail.png.png` closed dialog and showed error toast `Failed to write comparison plot PNG '/qa-t141-fail.png.png': Permission denied (os error 13)` (plot/series retained). Export button is present/enabled with series (disabled in code when empty). |
| Screenshot | completed (final release 20:29) | `docs/screenshots/comparison-plot.png` + exported sample `docs/screenshots/comparison-plot-export.png` | `comparison-plot.png` 1920×1080 clean fullscreen: 15-day 019, Station tab `sagarhooghli`, default 860×590 popup showing derived title, subtitle, axes/ticks/units, integrated Legend 3-line stats, no toast/tooltip; SHA-256 `719556385cdb1108f588213bc52dd7022439b5e4e0cd6ff11fbbaf4a5ed84b36`. Exported sample 1600×1000 SHA-256 above. |

**QA-found bug (fixed in 20:29:54 release, re-verified):**
- At the old 480×340 minimum popup size the chart title was clipped (`agarhooghli —
  x_velocity, waterleve`), subtitle clipped, legend labels and last stats clipped and legend
  remove `×` not visible. Repro on 20:09/20:20 builds: fresh 15d `FlowFM_his.nc`, add
  `x_velocity` + `y_velocity` at sagarhooghli, drag bottom-right corner to minimum; screenshot
  `/tmp/opencode/qa-t141/41_small_window.png` (20:09) and `55_small_polish.png`/`56_...` (20:20).
  Reported with exact repro; t1z raised min size to 640×420, ellipsized title/subtitle/y label
  and fixed-width truncated legend rows with reserved remove `×` + hover full text; final
  `61_new_min.png` verified 640×420 layout with no clipping/X visible.

**Known accepted limits:** comparison state is session-memory only; snapshots not cropped by
Station range filter; static values no Add; grid-cell add requires active time-varying map
layer; PNG is only export format; Clear all leaves checked Normalize visible if enabled;
exported PNG uses the deterministic fixed 1600×1000 CPU layout (independent of window size;
uses the current dark/light palette), while the interactive plot is the live themed view.

## Bottom line

All Phase 1 shortcuts listed in the audit prompt are present in code (`F1`, `?`, `F3`, `Tab`,
`L`, `P`, `Esc`, `Ctrl+S`, `Ctrl+Shift+S`, `Ctrl+Z`, `Ctrl+Shift+Z`, `Alt+←/→`). Zoom to any
layer is exposed via per-row button, double-click, right-click menu, and Inspector button with
CPU-bounds fallback. Accepted/deferred polish: collapse animation, north arrow, metadata shimmer, tabular numerals,
reduced-motion handling, edge-color picker. Several visual/interaction items still require a human GUI pass.

Phase 2c station history explorer (`*_his.nc`) and unload-file were interactively
verified on 2026-12-28 (see addendum above); one QA-found issue (overlapping plot x-axis
endpoint labels) was fixed by t1z before final screenshot recapture.

Phase 2d multi-series comparison plot was interactively verified on 2026-12-28 (final release
19:28); three QA-found popup sizing/restore issues were fixed by t1z with regression tests and
re-verified before capturing `docs/screenshots/comparison-plot.png`.

Phase 2e proper comparison chart, header X, and PNG export were interactively verified on
2026-12-28 on the 20:29 release; one QA-found min-window clipping issue was fixed by raising
the minimum to 640×420 with ellipsis/truncated legend rows and re-verified; exported 1600×1000
PNG visually checked and saved as `docs/screenshots/comparison-plot-export.png`.
