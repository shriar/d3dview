# d3dview — UX Specification (M0.5 / `task110`)

> **Status:** Approved by lead (`t1z`) for M0.5 shell implementation — ready for any user visual tweaks during review/M3/M6.
> **Scope:** Phase 1 Linux desktop GUI (`d3dview`, `eframe`/`egui` 0.38.1 + `wgpu` 30.0) and its shared visual contract with the headless CLI (`d3d-cli`, `d3d-render`).
> **Locked decisions:** FM UGRID `*_net.nc` + `.pli` only · **fixed collapsible `egui::Panel`s** (no `egui_dock`/`egui_tiles`) · Linux-only Phase 1 (Windows port deferred to `task122`).

---

## 1. Design Principles

1. **Smoothness before ornament.** Pan/zoom reacts in ≤ 2 frames at 60 Hz with zero dropped frames; **idle emits 0 GPU frames** and ~0% CPU. Heavy parsing, tiling, stats, and file I/O never block the UI thread > 16 ms.
2. **Map-first, calm chrome.** The offscreen map canvas is the star; panels stay quiet, collapsible, and narrow by default so 1M-cell grids have room to breathe.
3. **Zero dead ends, zero surprise popups.** Every unsupported/corrupt/missing file gives a clear, actionable error with **Copy diagnostics**. Warnings never auto-open the Log panel — they raise a toast with a **View log** link.
4. **Scientific honesty.** Defaults suit real Delft3D coastal/estuary bathymetry (`p2–p98` stretch + `0 m`-anchored ramp, dynamic UTM zone, Web Mercator conformal display, geodesic WGS84 metrics). Hidden geometry (like edges auto-hidden at overview zoom) explains itself clearly.
5. **Pixel parity with headless CLI.** Map overlays (colorbar, ticks, scale bar, graticule, title, timestamp, NaN swatch) are rendered by `d3d-render`'s own glyph/overlay layer using the single embedded `Inter-Regular.ttf` (`d3d_core::INTER_REGULAR`), so the GUI canvas, `Ctrl+Shift+S` screenshots, `d3d-cli render`, and Phase 2 animation frames match.
6. **Accessible & consistent.** Every action has a tooltip showing its shortcut, keyboard-accessible controls, ≥ 4.5:1 text contrast, tabular numerals for numbers, and clean scaling at 100–200%.

---

## 2. Implementation Notes (`egui 0.38.1`)

- Use `egui::Panel::top`, `Panel::bottom`, `Panel::left`, `Panel::right` (the 0.38 API replacing `TopBottomPanel`/`SidePanel`).
- Use `.default_size(...)` (not `.default_width(...)`) and the root-UI `.show(ui, |ui| { ... })` API inside `eframe::App::ui`.
- Keep all panel visibility/size state in a persisted `UiLayoutState` struct (`schema_version: 1`) saved via `directories` (`d3d_core::logging::config_dir()`).
- **No `egui_dock` or `egui_tiles` dependencies.** Panel layout changes never destroy or recreate GPU resources; `OffscreenTarget`s (1× and 4× preallocated) recreate only when the canvas physical pixel size actually changes.
- Guard all single-key shortcuts (`L`, `P`, `F`, `Tab`, future `Space`/`←`/`→`/`Shift+L`) with `!ctx.egui_wants_keyboard_input()`.

---

## 3. Layout Wireframes

### 3.1 Default Workspace (1280×800+ logical px)

```text
┌──────────────────────────────────────────────────────────────────────────────┐
│ [Open] [Fit] [Box] │ View ▾ │ Layers │ Props │ Quality: Auto ▾ │ ◐ │ ?      │  Top toolbar (40 px)
├──────────────────┬───────────────────────────────────────┬───────────────────┤
│ [Layers][Vars] × │                                       │ [Insp.][Stats] ×  │  Panel tab header (30 px)
│──────────────────│                                       │───────────────────│
│ ▾ BoB_v5_net.nc  │           Map Canvas                  │ Layer: z (node)   │
│   ☑ Bathymetry   │       (offscreen wgpu texture)        │ Scalar:   [z ▾]   │
│   ☑ Edges (LOD)  │                                       │ Palette:  [Bathy] │
│   ☐ Nodes        │  ┌──────────────────────┐             │ Stretch:  [Lin ▾] │
│ ▾ BoB_v5.pli     │  │ [F3] Perf HUD (opt.) │             │ Range:  p2–p98    │
│   ☑ Open bnd (2) │  └──────────────────────┘             │  [min] ─── [max]  │
│                  │                                       │  [Reset] [Sym 0]  │
│                  │                           ┌─────────┐ │ Opacity:  [100%]  │
│                  │                           │ z (m)   │ │ ☐ NaN gray        │
│                  │                           │ █ +10   │ │                   │
│                  │                           │ █   0   │ │ Edge color/width  │
│                  │                           │ █ -20   │ │ Node size         │
│                  │                           └─────────┘ │                   │
│                  │  ─── 10 km ───            ▲ N         │                   │
├──────────────────┴───────────────────────────────────────┴───────────────────┤
│ [Log] (closed by default; opens via View → Log or toast "View log")          │  Bottom drawer (0 / 180 px)
├──────────────────────────────────────────────────────────────────────────────┤
│ (Reserved Phase 2 Time Bar slot — 0 px / hidden when no time-varying layer)  │  Time bar (0 / 44 px)
├──────────────────────────────────────────────────────────────────────────────┤
│ 90.4125°E, 22.8312°N · UTM 46N │ EPSG:4326 │ GPU: GTX 1650 │ 120 MB │ Ready │  Status bar (26 px)
└──────────────────────────────────────────────────────────────────────────────┘
       Left: 260 px (min 180, max 480)             Right: 280 px (min 220, max 480)
```

> **Note:** On opening a static grid, the Phase 2 time-bar slot has height `0 px` and takes no space. Notice the **Layers** edge-scalar hint pill appears centered near the top of the canvas only when an explicit `MeshEdges` scalar layer is auto-hidden by zoom LOD: `[ Edges hidden at this zoom — Zoom in | Show anyway ]`.

### 3.2 Canvas-Only Mode (`Tab`)

```text
┌──────────────────────────────────────────────────────────────────────────────┐
│                                                                              │
│                               Map Canvas                                     │
│                         (colorbar + scale bar +                              │
│                          graticule remain visible)                           │
│                                                                              │
│                                 ┌──────────────────────────────────────────┐ │
│                                 │ Subtle corner chip: "Tab to show panels" │ │  (fades after 2 s)
│                                 └──────────────────────────────────────────┘ │
└──────────────────────────────────────────────────────────────────────────────┘
```

### 3.3 Welcome / Empty State (no files open)

```text
┌──────────────────────────────────────────────────────────────────────────────┐
│ [Open] [Fit] [Box] │ View ▾ │ Layers │ Props │ Quality: Auto ▾ │ ◐ │ ?      │
├──────────────────────────────────────────────────────────────────────────────┤
│                                                                              │
│            ┌──────────────────────────────────────────────┐                  │
│            │              [grid icon]                     │                  │
│            │      Drop a Delft3D grid file here           │                  │
│            │         or click Open (Ctrl+O)               │                  │
│            │                                              │                  │
│            │   Supports FM UGRID *_net.nc (v3/v4) & .pli  │                  │
│            │         [  Open File…  ]  [  Open Workspace ]│                  │
│            └──────────────────────────────────────────────┘                  │
│                                                                              │
│            Recent                                                            │
│            • test_water_grid_net.nc   (99 MB · 1.05M faces)                  │
│            • Whole_BoB_v5_net.nc      (18 MB · 72.7k faces)                  │
│            • Whole_BoB_v4.pli         (1 bnd · 617 pts)                      │
│                                                                              │
├──────────────────────────────────────────────────────────────────────────────┤
│ Ready · No file loaded · Drag & drop anywhere to open                        │
└──────────────────────────────────────────────────────────────────────────────┘
```

### 3.4 Reserved Phase 2 Time-Bar Slot (`task117` / `task120`, hidden in Phase 1)

```text
├──────────────────────────────────────────────────────────────────────────────┤
│ [|<] [▶] [>|] 2025-07-15 12:00 UTC │ [●━━━|━━━▓━━━●] │ [1× ▾] [Loop ▾] [● Rec]│
│                                     ▲cached   ▲in/out                        │
└──────────────────────────────────────────────────────────────────────────────┘
```

---

## 4. Component Inventory & Panel Behavior

| Region / Control | Contents & Behavior | Default |
|---|---|---|
| **Top toolbar** (`40 px`) | `Open` (`Ctrl+O`), `Fit` (`F`), `Zoom box` toggle (`Shift+drag` anytime), `Back`/`Forward` view history (`Alt+←/→`), `View ▾` menu (panel checkboxes, `Graticule`, `Scale bar`, `Colorbar`, `Reset layout`, `Canvas-only`), `Layers` (`L`), `Props` (`P`), **Plot** (line-chart comparison toggle + series-count badge), **Quality** selector (`Auto`/`High`/`Balanced`/`Fast`), **Theme** toggle (System / Dark / Light), `Help` (`?` / `F1`). All icons have tooltips with shortcuts. | Visible |
| **Left panel** (`260 px`, `180–480 px`) | Tab 1: **Layers** — file-grouped tree (group checkbox toggles children, expand/collapse), per-layer eye checkbox, drag-reorder, `Shift`-click range toggle, double-click zoom-to-layer, right-click menu (`Zoom to layer`, `Duplicate`, `Remove`), active layer highlight. Tab 2: **Variables** — CF-classified data vars only (`mesh2d_node_z`, derived `area`/`edge_length`, etc.) with `+ Add as layer`; hides `Index`/`Aux`/`GridMapping` vars by default (optional `"Show all variables"` debug toggle). Header has `×` close button. | Visible (`Layers`) |
| **Right panel** (`280 px`, `220–480 px`) | Tab 1: **Inspector** — styles active layer in place: scalar selector, colormap preset + reverse, stretch (`Linear`/`Symlog`/`Power`), data range vs visual stretch (`p2–p98` default, manual min/max, dual slider, `Reset`, `Symmetric 0`, clip toggle), NaN swatch toggle, edge color/width, node size, opacity. Instant uniform-only updates. Tab 2: **Statistics** — async counts, `z` min/p5/median/p95/max/mean, fill/NaN count, edge min/median/p95/max, total geodesic area, CRS, load ms, plus **Point time series** card for clicked grid cells with `+ Add to comparison plot`. Tab 3: **Station** — `*_his.nc` station summary, variable filter/lists, series plot/stats, time-range filter and `+ Add to comparison plot` for station/model-wide series. Header has `×` close button. | Visible (`Inspector`) |
| **Bottom Log panel** (`180 px`, `100–360 px`) | Timestamped tracing/event entries with level filter (`Info`/`Warn`/`Error`), `Copy log`, `Clear`, `Open log file`. **Never auto-pops** on warning/error — raises a toast with `"View log"` action. | **Closed** |
| **Bottom Time bar** (`44 px` Phase 2) | **Reserved slot** above status bar. Height `0 px` (hidden) whenever no time-varying layer exists (always hidden in Phase 1). | **Hidden** |
| **Status bar** (`26 px`) | Cursor readout (`lon/lat` + **auto UTM zone** from longitude, N/S hemisphere; selectable secondary CRS), workspace CRS badge (`EPSG:4326`), active GPU adapter + Quality status dot (shows subtle amber dot if `Auto` governor stepped down), **Memory/GPU cache** indicator (e.g. `120 MB / 1.5 GB`), **loading progress bar + Cancel** when active, otherwise `Ready`. | Visible |
| **Canvas overlays** (`d3d-render`) | Colorbar (gradient, 5–7 rounded ticks, variable + units, NaN swatch; **clicking min/max opens inline range popover** in M4a), scale bar, optional lat/lon graticule, subtle north arrow, Phase 2 reserved `title` & `timestamp` slots. | Colorbar + Scale bar on when grid loaded |
| **Perf HUD** (`F3`) | Floating non-blocking corner card: FPS, total frame ms (CPU + GPU timestamps), visible/total tiles, tris/lines, geometry-upload counter (verifies 0 on style change), adapter/backend, Quality level. | Off |
| **Welcome screen** | Centered drop-zone card + Open File / Open Workspace buttons + up to 8 recent files (missing recents dimmed with remove icon). Full-window drag-and-drop works both empty and with files open. | Shown when 0 files open |
| **Toasts** | Bottom-right stack (max 3 visible, above status bar), non-blocking, dismissible, action button (e.g. `"View log"`, `"Undo"`, `"Open folder"`). | Transient |
| **Modal error dialog** | Reserved for blocking open/parse failures (unsupported, corrupt, CRS mismatch). Plain-language explanation + suggested fix + **Copy diagnostics** (app version, adapter/backend, log path, file path, error code). | On error only |
| **Shortcut sheet** (`F1`) | Clean two-column modal grouping active Phase 1 keys and clearly marked Phase 2 reserved keys. `Esc` closes. | On `F1` / `?` |

**Phase 2d/2e comparison plot:** the toolbar line-chart **Plot** button toggles the centered,
resizable `Time-series comparison` pop-up (~860×590 logical, min 640×420, stable across
repaints, dark/light themed). Series can be added from the Station tab (`+ Add to comparison
plot`; static values have no Add), the Statistics point-series card, or right-clicking a grid
cell on the active time-varying map layer (`Add to plot: <var> · face/node #N` + `Cancel`;
hover-pick tooltip suppressed while menu open). One integrated chart frame holds plot left +
**Legend** panel right: derived title (`<station> — <var>, <var>` for same-station series,
else `Time-series comparison`), subtitle (`N series · start → end UTC`, `normalized 0–1` when
enabled), y-axis label (`Value [unit]`, `Normalized value (0–1)`, `Value (mixed units)`),
x-axis `Time (UTC)`, nice y ticks and span-adapted time ticks. Legend rows have line swatch,
label, subtitle, 3 stat lines (`min/max`, `mean <unit>`, `last · finite/total`) and remove `×`;
duplicates show an `already in comparison plot` toast. `Normalize (0–1)` appears with ≥2
series; hover draws crosshair/markers and a compact readout box inside the plot (timestamp +
colored values; no floating tooltip over chrome). Header controls: `Clear all`, `Export PNG…`
(1600×1000 CPU-rendered PNG with title/subtitle/axes/ticks/units/grid/series/legend/footer;
native save dialog default `comparison-time-series.png`; toast/log success/error; Cancel no-op),
`Maximize`/`Restore` (exact saved size/position, series preserved), and header `×`; title-bar
`×` also closes retaining series in session memory. At min size title/subtitle/y label
ellipsize and legend text truncates with full hover text while remove `×` stays visible.
Station markers/labels stay behind the opaque pop-up. Comparison state is in-memory only (not
workspace-saved), stores full-series snapshots (not cropped by the Station range filter), and
PNG is the only export format (no CSV/SVG).

### Panel Hide/Show Rules
- Every panel hides via its **`×`** button, the **View ▾** menu checkbox, or its shortcut (`L` left, `P` right).
- **`Tab`** enters/exits canvas-only mode (hides top toolbar, left/right panels, bottom Log drawer, and status bar so the map fills the window; restores exact previous panel visibility state on second `Tab`).
- **Reset layout** restores default sizes, visibility, tab selection, and theme mode without closing open files.
- **Collapse animation:** 150 ms ease-out; visibility flag toggles in < 1 frame (no frame hitch; repaint stops immediately once settled).
- **Config persistence:** saved atomically to `config_dir()/ui_layout.json` with `schema_version: 1` (panel open flags, widths/heights, active tabs, theme mode, UI scale, quality mode, secondary CRS readout, recent files). Missing or corrupt config falls back to defaults and shows one non-blocking toast (`"Layout config reset to defaults — View log"`).

---

## 5. Design Tokens

### 5.1 Color Palette (Dark Default & Light)

All body text meets **≥ 4.5:1 WCAG AA contrast** against its surface. `d3d-render` linear/sRGB alignment is finalized in M3 (`task113`).

| Token | Dark (default) | Light | Usage |
|---|---|---|---|
| `bg.canvas` | `#0F141B` | `#E8EDF2` | Map canvas clear background |
| `bg.panel` | `#161C24` | `#F7F9FB` | Left/right/bottom panels, toolbar |
| `bg.elevated` | `#1E2630` | `#FFFFFF` | Cards, popovers, modals, inputs |
| `bg.hover` | `#26303D` | `#EBF0F5` | Row/button hover fill |
| `bg.selected` | `#1F3A52` | `#DCEBFA` | Active layer / selected tab tint |
| `border.subtle` | `#26303B` | `#D7DEE6` | Splitters, dividers, card borders |
| `border.strong` | `#3A4858` | `#B2BFC9` | Input outlines, focused containers |
| `text.primary` | `#E6ECF2` | `#161E27` | Headings, layer names, primary values |
| `text.secondary` | `#9AA7B5` | `#4E5D6C` | Labels, units, metadata, hints |
| `text.disabled` | `#5F6B78` | `#8F9CA8` | Disabled controls, missing recents |
| `accent.primary` | `#3B9AD9` | `#1A73B8` | Primary buttons, focus rings, sliders |
| `accent.hover` | `#52ACE6` | `#155E98` | Hovered primary action |
| `status.ok` | `#3FB984` | `#1E8258` | Ready, valid, checkmarks |
| `status.warn` | `#E0A63E` | `#9E6A0A` | Quality stepped down, warning toast |
| `status.error` | `#E0615A` | `#C0352E` | Error toast, modal alert, Cancel hover |
| `map.nan_swatch` | `#555E68` | `#B8C0C8` | Optional NaN / dry-cell fill color |
| `map.selection` | `#FFB84D` | `#D97706` | Selected face outline on canvas |
| `map.graticule` | `#FFFFFF` @ 14% | `#000000` @ 12% | Optional lat/lon gridlines |

### 5.2 Typography (`Inter`, embedded once via `d3d_core::INTER_REGULAR`)

- **Family:** `Inter` Regular (shared static TTF bytes for both `egui` and `d3d-render`'s glyph atlas). Fallback monospace for logs/JSON/diagnostics.
- **Tabular numerals** enabled for coordinates, colorbar ticks, statistics, and perf HUD so numbers never jitter horizontally while panning/updating.

| Role | Size (logical px) | Line height | Usage |
|---|---|---|---|
| `title` | 18 | 24 | Welcome card title, modal headings |
| `section` | 13 | 18 | Panel headers, inspector group labels (medium emphasis) |
| `body` | 13 | 18 | Layer rows, labels, buttons, menu items |
| `small` | 11.5 | 16 | Status bar, metadata chips, tooltips, perf HUD |
| `canvas.label` | 13 (scaled by output px) | 17 | Colorbar title, timestamp badge (`d3d-render`) |
| `canvas.tick` | 11 (scaled by output px) | 14 | Colorbar ticks, scale bar, graticule labels |

### 5.3 Spacing, Sizing & Radii

- **Base grid:** `4 px` unit (`4, 8, 12, 16, 24, 32`).
- **Panel inner padding:** `10 px` horizontal, `8 px` vertical.
- **Control height:** `26 px` compact rows (layer tree, inspector), `30 px` primary buttons/toolbar icons.
- **Corner radius:** `4 px` inputs/chips/rows, `6 px` cards/toasts/buttons, `8 px` modals/welcome card.
- **Icon sizes:** `16 px` inline/tree/status, `18 px` toolbar buttons (with `30×30 px` hit target).
- **Splitter grab area:** `6 px` invisible hit zone over a `1 px` visible border line (`col-resize` / `row-resize` cursor).

---

## 6. UI Scale & Accessibility

- **UI Scale setting** (View menu + persisted): `Auto (system)` · `100%` · `125%` · `150%` · `200%`. Multiplies egui `zoom_factor` cleanly on top of Wayland/HiDPI `pixels_per_point`; `d3d-render` canvas stays at native physical pixels.
- **Contrast:** Every text/background pair ≥ 4.5:1; large headings and active UI borders ≥ 3:1; focus rings (`2 px` `accent.primary`) clearly visible in both themes.
- **Keyboard navigation:** All toolbar items, layer rows, tabs, and modal dialogs are reachable with `Tab`/`Shift+Tab`, arrows, `Enter`/`Space`, and `Esc`.
- **Colorblind consideration:** Offer **Viridis** and **Grayscale** alongside the `0 m`-anchored bathymetry preset and **Turbo**; never rely on color alone for status (pair icons/labels with status dots).
- **Reduced motion (optional respect):** If animations are disabled/reduced, panel toggles and fit snap cleanly in 1 frame.

---

## 7. Application States Matrix

| State | Visual Presentation | User Actions / Recovery |
|---|---|---|
| **Empty (Welcome)** | Centered drop-zone card + `Open File` / `Open Workspace` + recents | Click Open, drag-drop anywhere, click recent, `Ctrl+O` |
| **Metadata preview** (`< 50 ms`) | File + placeholder layer group immediately in tree with bbox/counts + `"Loading…"` shimmer | Can cancel immediately; existing layers stay interactive |
| **Loading** (progress ≥ 10 Hz) | Status bar shows stage (`Reading topology` → `Building tiles` → `Uploading GPU`), `%`, and **`Cancel`** button | `Cancel` or `Esc` aborts in ≤ 100 ms with zero GPU leak; panning existing layers stays ≥ 60 fps |
| **Ready / Interactive** | Map rendered with smart defaults (`Fit`, `p2–p98` bathymetry ramp, LOD edges auto, `.pli` visible) | Full pan/zoom/pick/style/layer management; **idle = 0 GPU frames** |
| **Unsupported file** (e.g. `gtsm_bob_subset.nc`) | Modal dialog explaining *"No UGRID 2D mesh topology (`cf_role=mesh_topology`) found"* + supported formats list + **Copy diagnostics** | Dismiss; existing workspace unchanged (CLI exit code `3`) |
| **Missing / moved file** (workspace restore) | Friendly row/dialog listing missing paths with **`Locate…`**, **`Skip layer`**, **`Remove`** | Relinking updates path and keeps layer style/order/visibility |
| **CRS mismatch** (Phase 1) | Modal dialog: *"This file is EPSG:XXXX; workspace is EPSG:YYYY. Phase 1 supports one CRS per workspace (reprojection arrives in Phase 2)."* | Dismiss or open in a new workspace (CLI exit code `4`) |
| **Corrupt config / workspace** | Non-blocking toast on layout config fallback; modal error on corrupt `.d3dv.json` with **Copy diagnostics** | Defaults restored; never crashes or blocks launch |
| **Quality auto-step-down** | Subtle amber dot beside Quality chip in status bar; tooltip explains reason (e.g. *"MSAA lowered to 1× to hold 60 fps"*) | User can lock `High`/`Balanced`/`Fast` anytime |

---

## 8. Micro-Interaction & Smoothness Timings

| Interaction | Timing / Curve | Notes |
|---|---|---|
| Hover highlight | `80 ms` ease-out | Rows, buttons, toolbar icons |
| Press / active feedback | `40 ms` | Crisp tactile response |
| Panel collapse / expand | `150 ms` ease-out | Toggle state updates in < 1 frame; stops repainting when settled |
| Tooltip appearance | `300 ms` delay | Includes shortcut in dimmed text; map pick tooltip also 300 ms |
| Cursor-anchored wheel zoom | `120–180 ms` ease-out | Cursor world coordinate stays fixed (sub-pixel) |
| Animated `Fit` / `Zoom to layer` / `Alt+←/→` | `180–250 ms` ease-out | Interrupted immediately by any manual pan/zoom |
| Progressive tile upload (2nd+ grid) | `2–4 ms/frame` budget | Never freezes panning on an already-open grid |
| Toast auto-dismiss | `4 s` info · `7 s` warning · sticky error | Pauses timer while hovered |
| Idle (no input, no animation, no async work) | **0 GPU frames / ~0% CPU** | Render-on-demand only; no background repaint timer |

---

## 9. Quality Mode Control

Available in the **top toolbar** and persisted in `ui_layout.json` (default: **`Auto`**). Matches `d3d-cli --quality` enum (`d3d_core::Quality`).

| Mode | Behavior |
|---|---|
| **`Auto`** *(default)* | Total-frame governor (egui + map) with hysteresis. Targets 60 fps (≤ 8 ms map budget on dGPU, ≤ 16 ms total frame). Uses 4× MSAA when edges are visible & budget allows; switches to preallocated 1× target (never reallocates mid-pan!) and raises LOD threshold if sustained over budget; restores only after stable headroom for several seconds. |
| **`High`** | Forces 4× MSAA + sharper LOD thresholds + full preview crossfade. May run below 60 fps on iGPU. |
| **`Balanced`** | 1× MSAA at wide zoom / 4× when zoomed in if affordable; balanced LOD thresholds (good Intel UHD 630 default). |
| **`Fast`** | Forces 1× MSAA, aggressive edge/node LOD, prefers preview raster at overview zoom for maximum smoothness on integrated GPUs. |

---

## 10. Keyboard Shortcut Map

All single-key shortcuts are **ignored whenever a text input has focus** (`!ctx.egui_wants_keyboard_input()`).

### 10.1 Phase 1 Active Shortcuts

| Shortcut | Action | Scope |
|---|---|---|
| `Ctrl+O` | Open file(s) (`*_net.nc`, `.pli`, `.d3dv.json`) | Global |
| `Ctrl+S` | Save workspace (`.d3dv.json`) | Global |
| `Ctrl+Shift+S` | Export canvas screenshot PNG (`render_to_image` + `OverlayConfig`) | Global |
| `Ctrl+Z` / `Ctrl+Shift+Z` | Undo / Redo metadata-only workspace changes | Global |
| `F` | Animated zoom to fit visible workspace | Global (not typing) |
| `Shift+drag` | Rubber-band zoom box | Canvas |
| `Alt+←` / `Alt+→` | View history Back / Forward | Global |
| `L` | Toggle left panel (**Layers / Variables**) | Global (not typing) |
| `P` | Toggle right panel (**Inspector / Statistics**) | Global (not typing) |
| `Tab` | Toggle canvas-only mode (hide/restore panels) | Global (not typing) |
| `Esc` | Cancel zoom box / close dialog / clear selection / cancel load | Global |
| `F1` | Open keyboard shortcut sheet | Global |
| `F3` | Toggle Perf HUD (FPS, ms, tiles, uploads, adapter, quality) | Global |
| Mouse wheel / pinch | Cursor-anchored zoom | Canvas |
| Drag / two-finger pan | Pan map | Canvas |
| Double-click layer | Zoom to layer | Layer tree |
| `Shift+click` checkbox | Range-toggle visibility | Layer tree |

### 10.2 Phase 2 Reserved Shortcuts (documented now to prevent conflicts)

| Shortcut | Future Action | Focus Scoping |
|---|---|---|
| `Space` | Play / Pause time animation | **Only when canvas or time bar has focus** — never in text fields or layer tree |
| `←` / `→` | Step −1 / +1 timestep | **Only when canvas or time bar has focus** |
| `Home` / `End` | Jump to first / last timestep (or in/out trim) | **Only when canvas or time bar has focus** |
| `Shift+L` | Cycle Loop mode (`Off` / `Loop` / `Ping-pong`) | Global (not typing) — **never `L`, which stays Layers** |

---

## 11. Supported-Format Matrix

| Format | Extension / Container | Phase | Notes |
|---|---|---|---|
| Delft3D FM UGRID mesh | `*_net.nc` (NETCDF3_CLASSIC & NETCDF4/HDF5) | **Phase 1** | Attribute-driven (`cf_role`); `mesh2d_*` & `nmesh2d_*`; int32/int64/float64 connectivity; `start_index` 0/1; `_FillValue` incl. NaN/`-1`/`-999`/`1e20`; tri/quad/n-gon; derives edges if absent |
| Boundary polylines | `.pli` | **Phase 1** | CRLF/LF, single & multi-block, 2 or 3 columns, comments/blanks (`v4` 1/617, `v5` 2/495) |
| Saved workspace | `.d3dv.json` | **Phase 1** | `schema_version: 1`, shared with `d3d-cli workspace` |
| Classic Delft3D grids | `.grd`, `.enc`, `.dep` | Deferred | Explicitly outside Phase 1 scope (user-locked) |
| Time-varying map outputs | `*_map.nc` | Phase 2 (`task117`, `task120`) | Lazy slices, playback, MP4/WebM/GIF/PNG animation export |
| Station history outputs | `*_his.nc` | Phase 2 (station explorer) | Map station markers, Station tab variable list/filter, series plot + time-range filter, static/model-wide values; CLI `times`/`stations`/`series`; no mesh rendering/playback (`render`/`animate` exit `3`) |
| Model folders | `.mdu` | Phase 2 (`task117`) | Auto-load mesh, bathy, boundaries |
| Non-UGRID NetCDF | e.g. `gtsm_bob_subset.nc` | Rejected cleanly | Typed `MissingMeshTopology` modal (CLI exit `3`) |
| MeshKernel editing | UGRID export | Phase 3 (`task118`) | Linux `libMeshKernelApi.so` primary |

---

## 12. Map & Bathymetry UX Defaults

- **Smart initial styling:** `node_z` opens with a **`0 m`-anchored bathymetry colormap** (deep ocean → continental shelf → shallow water → shoreline `0 m` → land) and **`p2–p98` percentile stretch** by default, because real Bay of Bengal grids span `−3,957 m` to `+10 m` with a median near `−2.4 m` (linear min/max hides 99% of the estuary).
- **Separate data range vs visual stretch:** Users switch `Linear` / `Symlog` / `Power` without losing their explicit numeric `min`/`max` bounds.
- **Clickable colorbar:** Clicking the min or max tick on the canvas colorbar edits the range inline (M4a).
- **Dynamic UTM readout:** Secondary status-bar coordinate computes UTM zone automatically from cursor longitude (`floor((lon + 180) / 6) + 1`, N/S hemisphere) — never hardcoded `UTM 46N`.
- **Edge-scalar LOD hint pill:** When a user explicitly adds/selects a `MeshEdges` scalar layer (e.g. `edge_length`) and per-tile `p90` LOD hides edges at overview zoom, show a non-blocking canvas pill: **`Edges hidden at this zoom — [Zoom in] [Show anyway]`**.
- **GPU cache UX:** Toggling a layer off does **not** immediately evict its GPU buffers (LRU cache + grace period under soft VRAM budget), so A/B comparison of two grids stays instant.
- **CLI parity:** Launching `d3dview path/to/file_net.nc` opens directly to the fitted map (skipping Welcome). Same `.d3dv.json` workspaces work identically in `d3d-cli`.

---

## 13. Sign-Off & QA Checklist (reused in M6 usability test)

### User Sign-Off Items (before `task110` UI coding starts)
- [ ] Layout wireframes feel right (toolbar, left Layers/Vars, right Inspector/Stats, closed Log, hidden Phase 2 time-bar slot, status bar).
- [ ] Dark default + Light theme tokens, `Inter` typography, and density look good.
- [ ] Fixed collapsible `egui::Panel` behavior (`×`, View menu, `L`/`P`, `Tab`, `Reset layout`, Log never auto-pops) matches expectations.
- [ ] Shortcut map (including reserved Phase 2 keys with `Shift+L` loop and focus-scoped `Space`/`←`/`→`) feels natural.
- [ ] Quality mode selector (`Auto`/`High`/`Balanced`/`Fast`) and smart bathymetry defaults (`p2–p98`, `0 m` anchor, dynamic UTM) match your workflow.

### M6 First-Time-User Scripted Acceptance
- [ ] Open a grid via Welcome drop zone or `Ctrl+O` → fitted bathymetry renders with readable estuary detail.
- [ ] Toggle individual layers and file-group checkbox; reorder layers; inspect a cell's depth on hover.
- [ ] Switch colormap, adjust range, reverse, reset; verify instant update.
- [ ] Hide/restore each panel via `×`, `L`/`P`, View menu, and `Tab`; restart app and confirm layout/theme/scale persisted.
- [ ] Save `.d3dv.json` workspace, reopen it, and export a screenshot PNG (`Ctrl+Shift+S`).
- [ ] Trigger an unsupported file (`gtsm_bob_subset.nc`) and confirm friendly error + **Copy diagnostics** without crashing or auto-popping Log.
