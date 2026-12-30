# d3dview — fast Delft3D grid viewer (Rust)

Fast, GPU-accelerated Delft3D **UGRID / D-Flow FM** grid viewer with a GIS-style layer
workspace and a headless CLI for agents, CI and scripting. One shared engine
(`d3d-core` + `d3d-render`) drives both binaries, so GUI screenshots and `d3d-cli render`
output share the same renderer and overlay code.

![d3dview — multi-layer workspace with scalar bathymetry, colorbar and Inspector](docs/screenshots/overview.png)

> Supported platforms: **Linux x86_64** (release tarball or source build) and **Windows x86_64**
> (portable release zip with bundled netCDF/HDF5 DLLs + standalone `d3dview.exe`).
> Scope: FM UGRID `*_net.nc` / time-varying `*_map.nc` / station-history `*_his.nc`
> (NETCDF3_CLASSIC + NETCDF4/HDF5), ASCII `.xyz` point clouds (raw scatter points colored by
> z), `.pli` / `.ldb` / `.geojson` overlays, `.mdu` / model folders, and `.d3dv.json`
> workspaces.

## Features

### Phase 1

- **Fast tiled renderer** — sparse occupancy tiles, BVH culling, per-tile edge/node LOD,
  premultiplied preview raster, adaptive quality governor, progressive GPU upload, LRU
  VRAM cache with grace period, render-on-demand idle.
- **Scalar coloring** — node `z`, face `area`, edge `edge_length` scalars; colormaps
  `bathymetry`, `viridis`, `turbo`, `inferno`, `grayscale`; `linear` / `symlog` / `power`
  stretch; smart p2–p98 + 0 m-anchored default range; reverse, clip, opacity; colorbar
  with ticks and NaN swatch.
- **GIS layer workspace** — multi-file Open/drag-drop (`.nc`, `.his.nc`, `.pli`, `.ldb`,
  `.geojson`, `.d3dv.json`), file-grouped Layers tree (visibility, drag-and-drop reorder +
  right-click Move up/Down, duplicate, per-layer remove, **zoom to any layer** via row button /
  double-click / right-click / Inspector, and **unload a file from the app** via the group
  header `✕` or right-click → "Remove file from app (disk file untouched)" — all its layers,
  GPU/cache resources and selection state go, other files/layers stay, disk file untouched),
  Variables browser (derived layers, **grid layers** — flat fill+edges / edges / nodes — and
  hidden index/aux vars), Inspector bound to the active
  layer, metadata-only undo/redo (`Ctrl+Z` / `Ctrl+Shift+Z`; unload clears undo/redo so
  reopen from disk/recents to restore), single workspace CRS with
  built-in reprojection for EPSG:4326/3857/UTM grids and overlays (unsupported CRS pairs are
  refused clearly).
- **Map tools** — hover tooltip (lon/lat, z, face id, nearest node), click face selection
  + outline (`Esc` clears), dynamic UTM / decimal-degrees coordinate readout, view history
  (`Alt+←/→`), graticule, scale bar, animated zoom-to-fit, zoom box (`Shift+drag`).
- **Statistics & export** — asynchronous mesh statistics (counts/histogram, z
  min/median/p5/p95/max/mean + missing, edge min/median/p95/max, total geodesic area, CRS,
  load time), screenshot export (`Ctrl+Shift+S`) with colorbar/overlays to PNG.
- **Workspace persistence** — atomic `.d3dv.json` (shared GUI/CLI schema, `schema_version: 1`),
  missing-source detection & `Locate…` / `Drop`, recent files, persisted UI layout
  (`ui_layout.json`).
- **Desktop feel** — fixed collapsible panels, light/dark/system theme, UI scaling,
  welcome screen, toasts + Log drawer, error dialogs, F1 / `?` shortcut sheet, About dialog,
  F3 perf HUD, `Tab` canvas-only mode, version + open-file window title and app icon.
- **Headless CLI** — zero GUI dependencies, deterministic PNG output, one JSON object on
  stdout (except `batch`, which returns a JSON array), documented exit codes (`docs/cli.md`),
  no display needed (`--backend cpu` strictly requires llvmpipe/lavapipe), workspaces and
  single-load `batch` for agents and CI.

### Phase 2

- **Map-file playback & time bar** — opens time-varying `*_map.nc` with CF time axes; the
  bottom time bar provides transport (start/step/play/end), loop mode (`Once` / `Loop` /
  `Ping-pong`), speed presets (`0.25×`–`4×`), trim `in`/`out`, ISO UTC timestamp + `[i/N]` and
  active variable, a timeline with cached-slice ticks, `Lerp` interpolation (`Interpolated`
  badge), `Per-frame range` toggle (default locked global p2–p98 range) and `Export…`; time
  slices are cached (LRU) with directional prefetch and time-varying variables can be added
  from the Variables browser.
- **Model folders & vector overlays** — `File → Open model folder… (.mdu)` (or opening a
  `.mdu` / dropping a folder) queues the `.mdu` `NetFile` mesh (or `*_map.nc` output fallback),
  `.ext` boundary `locationFile`/`FILENAME` overlays and sibling `.pli`/`.ldb`/`.geojson`
  files; `.ldb` land boundaries and GeoJSON vectors (`Point`, `MultiPoint`, `LineString`,
  `MultiLineString`, `Polygon`, `MultiPolygon`, `GeometryCollection`; polygon rings drawn as
  outlines, holes preserved) load as overlay layers.
- **Point time series** — clicking a cell on an active time-varying map layer plots that
  variable's series for the clicked face/node in the right panel's Statistics tab (min/max,
  NaN/dry breaks, current playhead marker + value; for the active time-varying layer's scalar
  variable). The card's `+ Add to comparison plot` button sends that grid series to the
  multi-series comparison window.
- **Multi-series comparison plot** — the toolbar line-chart **Plot** button (active highlight,
  count badge when series are loaded) toggles a centered `Time-series comparison` pop-up
  (~860×590 logical, resizable down to 640×420, dark/light themes). Add series from:
  - **Station** tab `+ Add to comparison plot` (station or model-wide series; static values
    show their value only and have no Add button);
  - **Statistics** point-series card `+ Add to comparison plot` (left-clicked grid face/node);
  - right-click a grid cell on the **active time-varying map layer** → `Add to plot:
    <var> · face/node #N` (or `Cancel`; the hover-pick tooltip is suppressed while the menu
    is open).

  The popup is one integrated chart frame: plot on the left and a **Legend** panel on the
  right. The plot draws a derived title (e.g. `sagarhooghli — x_velocity, y_velocity` for
  same-station series, else `Time-series comparison`), subtitle (`N series · start → end
  UTC`, plus `normalized 0–1` when enabled), y-axis label (`Value [unit]`,
  `Normalized value (0–1)`, or `Value (mixed units)`), x-axis label `Time (UTC)`, nice
  y-axis ticks/values, span-adapted time ticks (minutes/hours/days), grid and tick marks.
  Hovering shows a crosshair, per-series markers and a compact readout box inside the plot
  (timestamp + colored nearest values); there is no floating tooltip over the title bar/chrome.
  Each legend row has a line swatch, label, subtitle, stats (`min/max`, `mean <unit>`,
  `last · finite/total`) and a remove `×`; the panel heading shows the series count. Adding
  the same series again shows an `already in comparison plot` toast and does not duplicate
  it. With ≥2 series a `Normalize (0–1)` checkbox scales each series independently for
  mixed units. Header controls (right side) are `Clear all` (empty state), `Export PNG…`,
  `Maximize`/`Restore` (fills the app content area / returns to the exact saved
  size/position, preserving series) and a header `×`; the title-bar `×` also closes the
  popup while keeping series in session memory. At the 640×420 minimum, title/subtitle/y
  label are ellipsized and legend labels/stats truncate with hovering showing full text
  while the remove `×` stays visible.
- **Comparison PNG export** — `Export PNG…` (enabled when series exist) opens the native
  save dialog with default name `comparison-time-series.png` and writes a deterministic
  **1600×1000** PNG via the CPU renderer (fontdue text + PNG): derived title/subtitle,
  axes, ticks, units, grid, series lines/markers, Legend panel with stats, and footer
  `d3dview · time-series comparison`. Success shows a toast and logs the path; Cancel does
  nothing; render/write failures show an error toast and log message (the app adds `.png`
  if the chosen name lacks that extension).
- **Station history explorer (`*_his.nc`)** — opens D-Flow FM station/history output as cyan
  map markers with station names (names drawn when there are ≤40 stations); clicking a marker
  auto-switches the right panel to the **Station** tab with station counts, a variable filter,
  `Station variables` / `Static` / `Model-wide time series` lists, and a series plot with
  hover readout and min/max/mean/last/finite stats. Static variables show their value at the
  station; model-wide variables plot without a station. The time-range filter provides
  `All` / `First half` / `Second half` presets, `From`/`To` `DragValue`s, `Start`/`End`
  sliders and ISO UTC bounds. Station layers save/load in workspaces with layer kind
  `stations`.
- **Unload files cleanly** — group header `✕` or right-click → **Remove file from app (disk
  file untouched)** removes every layer, source, GPU/cache resource, selected feature/station
  and active time context for that file while leaving other files/layers intact and the file
  on disk byte-identical; removing the last file returns the Welcome screen. Undo/redo
  history is cleared by design (reopen from disk via `Ctrl+O`, drag-drop or Recents; `Ctrl+Z`
  cannot restore an unloaded file), while per-layer Remove remains undoable.
- **Animation export** — the time bar `Export…` dialog renders deterministic frames off the
  UI thread to MP4 (H.264), WebM (VP9), GIF (via ffmpeg) or a PNG sequence (always available;
  auto-selected when ffmpeg is missing); range/stride/FPS/resolution/CRF/title; ffmpeg is
  probed on open; progress/ETA, cancel, and cleanup of partial output.
- **Headless CLI Phase 2** — `times` (CF time axis + variables for map/his/static NetCDF),
  `stations` (`*_his.nc` stations/coords/CRS/time/variable metadata), `series` (station,
  static or model-wide series with `--station <idx|name>`, `--var <name>`,
  `--time-range a:b`), `render --time <idx|ISO> --var <name>` (locked global p2–p98 range,
  node-slice preview bypass), `animate` (MP4/WebM/GIF/PNG sequence, locked or per-frame
  range, colorbar/scale-bar/graticule/title burn-in, progress JSONL, timeout cancel, PNG
  fallback when ffmpeg is missing), and workspace `set-style --clip/--show-nan-swatch`.

![Phase 2 — map-file playback in d3dview: time bar, Variables browser, NaN dry face, colorbar and Inspector](docs/screenshots/phase2.png)

![Station history explorer — 019 FlowFM_his.nc map markers, Station tab variable filter/list, waterlevel series plot and active First half time-range filter](docs/screenshots/station-series.png)

![Multi-series comparison plot — sagarhooghli x_velocity and y_velocity over 2161 steps with derived title, axes/ticks, integrated Legend panel and stats](docs/screenshots/comparison-plot.png)

![Exported comparison plot PNG (1600×1000) — title, subtitle, axes, ticks, series and Legend with stats](docs/screenshots/comparison-plot-export.png)

## Binaries

| Binary | Purpose |
|---|---|
| `d3dview` | Desktop GUI (eframe/egui 0.38 + wgpu 30) |
| `d3d-cli` | Headless agent/CI CLI: `inspect` `times` `stations` `series` `stats` `validate` `query` `render` `animate` `workspace` `batch` `adapters` `self-check` `probe` `describe` |

## Workspace crates

| Crate | Role |
|---|---|
| `crates/d3d-core` | GUI-free, wgpu-free: UGRID/PLI/`.ldb`/GeoJSON readers, CF time-axis parser, map/his metadata + time-slice/series readers, station/history metadata + station/static/model-wide series readers, canonical `Mesh`, CRS, basic CRS transforms (`EPSG:4326`/`3857`/UTM `326xx`/`327xx`), geodesic metrics (WGS84 via `geographiclib-rs`), Web Mercator helpers, derived scalars (node z / face area / edge length), animation encoder engine (ffmpeg MP4/WebM/GIF + PNG fallback), stats, CPU spatial query index, workspace types/ops, logging + crash hook, embedded Inter font |
| `crates/d3d-render` | Window-free, egui-free wgpu renderer: sparse occupancy tiles + BVH, per-tile edge/node LOD, premultiplied preview raster, scalar LUT colormaps + stretch, vector overlay resources (lines/polygons/points), colorbar/overlay text with its own glyph layer, `RG32Uint` picking, f64 camera, quality governor, `render_layers_to_image` / `render_to_image` |
| `crates/d3d-app` | GUI `d3dview`: theme/light+dark, persisted layout (`schema_version:1`), panels, welcome screen, toasts, shortcuts, perf HUD, workspace manager (including file unload), `.mdu`/model-folder loader, time bar/playback cache, point series card, station history explorer, multi-series comparison plot window, animation export dialog/worker |
| `crates/d3d-cli` | Headless CLI `d3d-cli` (clap) |

Dependency direction: `d3d-core` ← `d3d-render` ← `d3d-cli`; `d3d-app` = core + render + egui/eframe.
`scripts/check_deps.sh` enforces that `d3d-render` and `d3d-cli` contain no GUI toolkit crates
(wgpu-hal's internal `raw-window-handle` + `wayland-sys` transitivity is explicitly allowed).

## Install on Linux

Full distro prerequisites, release-asset verification, troubleshooting and uninstall details:
[`docs/installation.md`](docs/installation.md).

### Option A — release tarball (no Rust toolchain needed)

Download the latest `d3dview-<version>-linux-x86_64.tar.gz` and `.sha256` from
[GitHub Releases](https://github.com/shriar/d3dview/releases/latest), verify, extract and run
the bundled installer:

```bash
sha256sum -c d3dview-0.1.0-linux-x86_64.tar.gz.sha256
tar xzf d3dview-0.1.0-linux-x86_64.tar.gz
cd d3dview-0.1.0-linux-x86_64
./install.sh                 # installs d3dview + d3d-cli to ~/.local/bin, launcher + icon + docs
./install.sh --system        # or install to /usr/local (uses sudo)
./install.sh --uninstall     # removes installed binaries/launcher/icon/docs (repeat --prefix/--system if used)
```

Only `libnetcdf` and a Vulkan/OpenGL driver are needed at runtime (`vulkan-swrast` /
`mesa-vulkan-drivers` for CPU-only `--backend cpu`). On Arch, Debian/Ubuntu and Fedora:

```bash
sudo pacman -S netcdf                               # Arch
sudo apt-get install -y libnetcdf19   # Debian/Ubuntu (libnetcdf19t64 on newer releases)
sudo dnf install -y netcdf                          # Fedora
```

### Option B — build and install from source

Requires **Rust 1.85+** (edition 2024), a C toolchain, `pkg-config` and the netCDF headers:

```bash
# Arch
sudo pacman -S --needed base-devel pkgconf netcdf rust cargo
# Debian/Ubuntu (use https://rustup.rs if distro rustc is older than 1.85)
sudo apt-get install -y build-essential pkg-config libnetcdf-dev
# Fedora (or install Rust 1.85+ via https://rustup.rs)
sudo dnf install -y gcc gcc-c++ make pkgconf-pkg-config netcdf-devel cargo rust

git clone https://github.com/shriar/d3dview.git
cd d3dview
./scripts/install.sh                 # builds release binaries then installs to ~/.local
# or: ./scripts/install.sh --prefix /some/prefix
# or manually:
cargo build --release --workspace --bins --examples
```

The installer verifies prerequisites, builds `d3dview` + `d3d-cli`, installs them to
`~/.local/bin` (or `--prefix DIR` / `--system` `/usr/local`), installs the desktop entry
(`d3dview.desktop`), scalable icon, docs and the agent skill, prints a `PATH` hint if needed,
and reports the installed versions. `--no-desktop` skips the launcher/icon; default `~/.local`
user installs also symlink the skill into existing agent skill dirs (see
[Agent skill](#agent-skill)). `--no-skill-links` disables that linking. The GUI needs a
Wayland or X11 session with a Vulkan or OpenGL driver; `d3d-cli` works headless (use
`--backend cpu` with Mesa lavapipe / `vulkan-swrast`).

## Install on Windows

Prebuilt **64-bit Windows 10/11** packages from
[GitHub Releases](https://github.com/shriar/d3dview/releases/latest):

- `d3dview-0.1.0-windows-x86_64.zip` — **recommended**: portable folder with `d3dview.exe`,
  `d3d-cli.exe`, all required netCDF/HDF5/VC-runtime DLLs, `skills\d3dview\SKILL.md`,
  `mcp.md`, `README-WINDOWS.txt`, docs and example grid. No installer and no separate NetCDF
  installation needed.
- `d3dview.exe` + `.sha256` — standalone GUI executable (same binary as in the zip; it needs
  the DLLs from the zip in its folder to run, so most users should download the zip).
- `d3dview-0.1.0-windows-x86_64.zip.sha256` — SHA-256 checksum.

PowerShell:

```powershell
# Optional: verify the download
Get-FileHash .\d3dview-0.1.0-windows-x86_64.zip -Algorithm SHA256
# (compare with the hash in d3dview-0.1.0-windows-x86_64.zip.sha256)

Expand-Archive .\d3dview-0.1.0-windows-x86_64.zip -DestinationPath .
cd .\d3dview-0.1.0-windows-x86_64
.\d3dview.exe                                              # GUI (or double-click d3dview.exe)
.\d3dview.exe C:\path\to\FlowFM_his.nc                   # open a file directly
.\d3d-cli.exe --help
.\d3d-cli.exe --json --no-timing inspect examples\tiny_grid.nc
```

Keep all bundled DLL files next to `d3dview.exe` / `d3d-cli.exe` (extract the whole folder;
don't copy just the exe out). Requirements: 64-bit Windows 10/11; a Vulkan or DirectX 12 GPU
driver for the GUI; `d3d-cli` metadata commands (`inspect`, `times`, `stations`, `series`,
`stats`, `query`, `validate`) work without a GPU, while `render`/`animate` need a GPU adapter
(or a software Vulkan driver with `--backend cpu`). Uninstall by deleting the folder.

Full Windows details, checksum commands and cross-compilation from source:
[`docs/installation.md`](docs/installation.md#windows-x86_64).

## Agent skill

[`skills/d3dview/SKILL.md`](skills/d3dview/SKILL.md) is a portable Agent Skill that teaches
coding agents (OpenCode, Claude Code, Codex, and other skill-aware harnesses) to drive
`d3d-cli`/`d3dview` — inspect, validate, query, render, animate, station series, workspaces
and batch jobs — using the CLI's JSON contract and exit codes.

- **Linux release tarball / source install**: `install.sh` installs the skill to
  `~/.local/share/doc/d3dview/skills/d3dview/SKILL.md`. For the default `~/.local` user
  install it also symlinks that folder into existing agent skill directories
  (`~/.config/opencode/skills/d3dview`, `~/.agents/skills/d3dview`,
  `~/.claude/skills/d3dview`); `--uninstall` removes those links, and `--no-skill-links`
  skips linking. System/custom-prefix installs install the skill under the prefix and print
  its path; link or copy it into your agent's skills directory manually.
- **Windows release zip**: the skill is included at `skills\d3dview\SKILL.md`. Copy the
  `skills\d3dview` folder to `%USERPROFILE%\.config\opencode\skills\d3dview` (OpenCode) or
  `%USERPROFILE%\.agents\skills\d3dview` (shared agents directory) to enable it.
- **Repo checkout**: point your agent at `skills/d3dview` (or copy it to your global skills
  directory). The skill is concise and links to `docs/cli.md` and `d3d-cli --describe --json`
  for the full reference.

## MCP server (for agents)

`d3d-cli mcp` is a built-in **Model Context Protocol** stdio server (like the QGIS/RustGIS MCP
integrations): MCP-aware coding agents get d3dview as native tools, resources and workflow
prompts, with concise server instructions injected automatically.

```bash
# OpenCode (recommended; writes mcp.servers.d3dview to the global config)
opencode mcp add d3dview --global -- d3d-cli mcp
opencode mcp list        # ✓ d3dview connected
```

Manual config (`~/.config/opencode/opencode.json` or a project config):

```jsonc
{
  "$schema": "https://opencode.ai/config.json",
  "mcp": {
    "servers": {
      "d3dview": {
        "type": "local",
        "command": ["d3d-cli", "mcp"],
        "protocol": "legacy"
      }
    }
  }
}
```

- **Tools**: `describe`, `self_check`, `adapters`, `inspect`, `probe`, `times`, `stations`,
  `series`, `stats`, `validate`, `query`, `render` (returns render JSON **plus the PNG image**
  for the agent to look at; `out` optional), `screenshot` (full d3dview GUI window capture via
  `d3dview --screenshot`; returns JSON + PNG image; needs a desktop display; `out` optional),
  `animate`, `workspace`, `batch`.
- **Resources**: `d3dview://docs/skill`, `d3dview://docs/cli`, `d3dview://describe`.
- **Prompts**: `inspect_grid`, `extract_series`, `render_preview`, `animate_map` (OpenCode:
  `/d3dview:<prompt>`).
- Works on Linux (`d3d-cli mcp`) and Windows (`d3d-cli.exe mcp`, keep the bundled DLLs beside
  the exe); any stdio MCP client can launch it with no extra dependencies. `protocol` can be
  omitted — the server declines OpenCode's 2026-07-28 probe so `auto` falls back to the legacy
  handshake; `legacy` just skips the probe process.
- Full tool/argument list, resources, prompts, protocol details and client examples:
  [`docs/mcp.md`](docs/mcp.md).

## Quick start

GUI:

```bash
./target/release/d3dview path/to/grid_net.nc      # or open via button / drag-drop / Ctrl+O
./target/release/d3dview path/to/FlowFM_map.nc    # time-varying map (time bar + playback)
./target/release/d3dview path/to/FlowFM_his.nc    # station history (Station tab explorer)
./target/release/d3dview path/to/bathymetry.xyz   # ASCII x y z point cloud (raw z-colored points; click a point for its value)
./target/release/d3dview path/to/FlowFM.mdu       # .mdu / model folder discovery
./target/release/d3dview model.d3dv.json          # open a workspace
./target/release/d3dview --quality fast --backend cpu path/to/grid_net.nc
./target/release/d3dview --help                   # CLI options, examples, exit codes
./target/release/d3dview --version                # d3dview 0.1.0
# full-window UI screenshot for agents/QA (needs a display):
./target/release/d3dview --screenshot shot.png --window-size 1280x800 path/to/grid_net.nc
./target/release/d3dview --screenshot shot.png --screenshot-delay 1.0 model.d3dv.json
# optional smoke/bench drivers:
D3D_SMOKE_SECS=3 ./target/release/d3dview
D3D_BENCH_FRAMES=120 D3D_BENCH_SCENARIO=pan D3D_BENCH_SIZE=2560x1440 ./target/release/d3dview grid_net.nc
D3D_ADAPTER=Intel ./target/release/d3dview grid_net.nc   # force adapter by name substring/index
```

`d3dview` validates `--quality` (`auto|high|balanced|fast`) and `--backend`
(`auto|vulkan|gl|dx12|cpu`, comma-separated lists allowed); invalid values or unknown flags
print a message and exit `2`. `--backend cpu` enforces a Cpu software adapter.

**Full-window screenshots (`--screenshot OUT.png`)** launch the app with the given files,
wait for loading/GPU upload/first render plus a settle delay (`--screenshot-delay SECS`,
default `0.75`), capture the whole window (toolbar, panels, canvas, status bar) through
egui/wgpu, write the PNG, print a JSON summary (`ok`, `out`, `width`, `height`, `png_bytes`,
`pixel_hash`, `adapter`, `files`, `delay_s`) and exit `0`. Use `--window-size WxH` for the
initial window size and `--screenshot-timeout SECS` (default `60`) to bound loading. Screenshot
mode hides transient toasts and does not save layout/recent changes. It needs a desktop display
(Wayland/X11); on headless machines run under a compositor/Xvfb. Agents can also call the MCP
`screenshot` tool, which returns the JSON plus the PNG image content.

Headless CLI (no display; works via software Vulkan with `--backend cpu`):

```bash
./target/release/d3d-cli --json --no-timing inspect path/to/grid_net.nc
./target/release/d3d-cli --json --no-timing times path/to/FlowFM_map.nc
./target/release/d3d-cli --json --no-timing stations path/to/FlowFM_his.nc
./target/release/d3d-cli --json --no-timing series path/to/FlowFM_his.nc \
  --station sagarhooghli --var waterlevel --time-range 0:5
./target/release/d3d-cli --json stats path/to/grid_net.nc --var z
./target/release/d3d-cli --json query path/to/grid_net.nc --lon 90.0 --lat 21.0
./target/release/d3d-cli --json --backend cpu render path/to/grid_net.nc -o out.png \
  --width 1280 --height 800 --colormap bathymetry --stretch linear --colorbar
./target/release/d3d-cli --json --backend cpu render path/to/FlowFM_map.nc -o t0.png \
  --width 1280 --height 800 --time 0 --var mesh2d_s1
./target/release/d3d-cli --json --backend cpu animate path/to/FlowFM_map.nc -o anim.mp4 \
  --width 1280 --height 720 --fps 15 --time-range 0:9
./target/release/d3d-cli --describe --json
```

Full CLI contract, exit codes, workspace/batch recipes: [`docs/cli.md`](docs/cli.md) and [`AGENTS.md`](AGENTS.md).

## Keyboard shortcuts

| Shortcut | Action |
|---|---|
| `Ctrl+O` | Open file(s) or workspace |
| `Ctrl+S` | Save workspace (`.d3dv.json`) |
| `Ctrl+Shift+S` | Export canvas screenshot PNG (map only; use `--screenshot` / MCP `screenshot` for the full window) |
| `Ctrl+Z` / `Ctrl+Shift+Z` | Undo / Redo layer edits |
| `F` | Zoom to fit |
| `Shift+drag` | Zoom box |
| `Alt+←` / `Alt+→` | View history Back / Forward |
| `Space` | Play / Pause (time-varying layer active) |
| `←` / `→` | Step −1 / +1 timestep (time-varying layer active) |
| `Home` / `End` | Jump to start / end timestep (time-varying layer active) |
| `Shift+L` | Cycle loop mode `Once` / `Loop` / `Ping-pong` (`L` stays Layers) |
| `L` | Toggle Layers / Variables panel |
| `P` | Toggle Inspector / Statistics panel |
| `Tab` | Canvas-only mode |
| `Esc` | Close dialog / clear selection / cancel |
| `F1` / `?` | Show keyboard shortcut sheet |
| `F3` | Toggle Perf HUD |
| `Double-click layer` | Zoom to layer (also per-row zoom button / right-click) |
| `Inspector` | Zoom to layer (active layer) |

Single-key shortcuts (`L`, `P`, `F`, `Tab`, `?`) are ignored while typing or while a dialog is
open. The playback shortcuts (`Space`, `←/→`, `Home/End`, `Shift+L`) require an active
time-varying map layer and playback focus (canvas or time bar); `L` alone remains Layers.

## Screenshots

| Overview (v4 BoB grid + `.pli`, scalar bathymetry) | Multi-layer Inspect (bathymetry + `edge_length` Turbo + PLI) |
|---|---|
| ![overview](docs/screenshots/overview.png) | ![layers](docs/screenshots/layers.png) |

## Supported input

- D-Flow FM UGRID NetCDF grids: `*_net.nc` and time-varying `*_map.nc` in **NETCDF4/HDF5**
  and **NETCDF3_CLASSIC**; attribute-driven discovery (`cf_role=mesh_topology`,
  `face_node_connectivity`, `edge_node_connectivity`, `node_coordinates`), `start_index` 0/1,
  int32/int64/float64 connectivity, `_FillValue`/NaN/-999/-1 handling, mixed
  triangles/quads/n-gons, missing edge connectivity derived from faces, CRS from
  grid-mapping attrs / units (EPSG:4326 supported).
- Map time axes: CF `time` coordinates/units/calendars and time-varying face/node/edge
  variables (`mesh2d_s1`, `mesh2d_node_s1`, `mesh2d_ucx`, etc.); `d3d-cli times` lists the
  axis and variables for any map/static file.
- `*_his.nc` station/history files: GUI **Station** explorer (map markers with names, variable
  filter/lists, station/static/model-wide series plot, hover readout, time-range filter) and
  `d3d-cli stations` / `series` / `times` (metadata and series, CPU-only; no mesh topology, so
  `render`/`animate` exit `3`). Station names are drawn when the file has ≤40 stations.
- Delft3D `.pli` polylines (multi-block, CRLF/LF, 2–3 columns), `.ldb` land boundaries and
  GeoJSON vectors (Point/MultiPoint/LineString/MultiLineString/Polygon/MultiPolygon/
  GeometryCollection) as overlay layers.
- Delft3D-FM `.mdu` files and model folders (GUI): resolves `NetFile`, `MapFile`/output map
  fallback, `.ext` boundary `locationFile`/`FILENAME` overlays and nearby `.pli`/`.ldb`/
  `.geojson` files.
- `.d3dv.json` workspaces (`schema_version: 1`, shared between GUI and CLI; layers include
  style `clip`/`show_nan_swatch`, optional time-layer metadata, `stations` layers for
  `*_his.nc` station histories, and `points` layers for `.xyz` point clouds).
- **Boundary/polyline styling**: `.pli` / `.ldb` / `.geojson` overlay layers get **distinct
  default colors** from a 12-color palette (shown as line swatches in the Layers panel);
  select a boundary layer and change its **Line color** in the Inspector (color picker,
  hex value, or palette swatches). Colors are undoable and persisted per layer in
  `.d3dv.json` (`style.color` hex `#RRGGBB`), also settable from the CLI/MCP via
  `workspace add-layer`/`set-style --color`.
- **ASCII XYZ point clouds (`.xyz`)**: `x y z` lines (whitespace/comma/semicolon separated,
  optional `#`/`%` comments and header, extra columns ignored, malformed lines skipped) are
  kept as **raw scatter points** and drawn as GPU point sprites — no binning or synthetic
  mesh. Points are **colored by their z value** through the same colormaps/stretch/range
  controls as grids (colormap, reverse, stretch, range, clip, opacity, point size in the
  Inspector). **Click any point** to select it and show its value (index, z, and lon/lat or
  x/y coordinates) in the canvas callout, Inspector, log and toast; a selected-point ring
  stays on the map until the next click or Escape. Open in the GUI by drag-drop / `Ctrl+O` /
  `d3dview file.xyz`; workspace save/load and full-window `--screenshot` work too. CLI
  `inspect`, `probe`, `times` (static), `stats` (`x`/`y`/`z` point stats), `validate`,
  `query` (nearest raw point for `--lon/--lat` or `--points`), `render` and workspaces
  support `.xyz`; CRS is auto-detected as EPSG:4326 when bounds fit lon/lat, otherwise
  Unknown. XYZ is static (no CF time axis; `animate` exits `3`).
- Out of scope: classic structured `.grd/.enc/.dep`, grid editing via MeshKernel (Phase 3,
  `task118`).

## Known limits (Phase 2)

- Linux desktop (Wayland; X11/XWayland works) and Windows 10/11 x86_64. macOS/ARM builds are
  not provided. On Windows the GUI is built as a windowed executable (no console window) and
  all netCDF/HDF5 DLLs are bundled in the release zip; the standalone `d3dview.exe` asset still
  needs those DLLs beside it.
- CRS handling: built-in reprojection supports `EPSG:4326` (WGS84 lon/lat), `EPSG:3857`
  (Web Mercator) and UTM `EPSG:326xx`/`327xx` (WGS84). Adding a mesh/overlay in one of these
  CRSs to a workspace in another supported CRS reprojects it into the workspace CRS; arbitrary
  EPSG codes are not supported and are refused with a clear message.
- `*_his.nc` files have no UGRID mesh topology: the GUI station explorer plots station
  variables, static values and model-wide series, and `d3d-cli stations` / `series` / `times`
  read their metadata/data, but 2D grid rendering/playback/animation remain unsupported
  (`render`/`animate` exit `3`; CLI render/animate skip `stations` workspace layers). Station
  markers are point overlays only and their names are hidden above 40 stations. The GUI map
  point time-series card separately plots only the active time-varying map layer's scalar
  variable for a clicked cell (face variables use the face; node variables use the first node
  of the clicked face; edge time layers have no point series), not multiple variables at once.
- Unloading a file from the app (group `✕` / right-click **Remove file from app**) clears
  undo/redo history because snapshots may reference the unloaded source; `Ctrl+Z` cannot
  restore it — reopen the file from disk, Recents or drag-drop. Per-layer Remove stays
  undoable while the source remains loaded. Unload never modifies the file on disk.
- Comparison plot limits: series/window state is session memory only (not persisted in
  `.d3dv.json` or across app restarts; closing via header/title-bar `×` or toolbar toggle and
  reopening within a session keeps the current series or cleared state). Series are
  snapshots taken when added (not live-updated by playback or the Station tab range filter).
  Grid-cell add via right-click requires the active time-varying map layer; face/node
  variables use the clicked face's face or first node, edge time layers cannot be added from
  a clicked cell, and clicking when another layer is active shows a hint instead of adding.
  Static station variables have no Add button. If `Normalize (0–1)` was checked, `Clear all`
  leaves the checkbox visible/checked in the empty state until unchecked or the app restarts.
  PNG export is the only export format (no CSV/SVG); the exported PNG is fixed 1600×1000.
  At the 640×420 minimum popup size, long chart titles/labels and legend stats are truncated
  with ellipsis (full legend text in hover tooltips) rather than wrapping/clipping.
- Animation export formats MP4/WebM/GIF require `ffmpeg` with libx264/libvpx-vp9/gif; the GUI
  falls back to PNG sequence (CLI `animate` also falls back to PNG sequence with
  `used_fallback:true`). GeoJSON polygons render as outlines (not filled).
- Layer reorder supports drag-and-drop (with drop-line indicator and opaque drag preview) as
  well as right-click **Move up / Move down**. Accepted polish gaps (see `docs/ux-checklist.md`):
  panel collapse animation, canvas north arrow, metadata preview shimmer, tabular numerals,
  reduced-motion handling and edge-color picker.
- `Whole_BoB_v5_net.nc` has `mesh2d_node_z` entirely `_FillValue` (`-999`) in the source data,
  so no depths are invented: `d3d-cli stats --var z` reports `count: 0`, `missing: 71706` and
  `null` quantiles, and `d3d-cli render` falls back to flat fill with `scalar: null` (colorbar
  suppressed). The GUI loads the layer with all-NaN z, showing the NaN/missing swatch and
  reporting 71706 missing values in Statistics.
- Deterministic render bytes are guaranteed on the same adapter; cross-adapter comparisons
  should use visual/perceptual tolerance. `animate` frame hashes are identical across
  MP4/WebM/GIF/PNG sequence for the same args/backend/adapter, while encoded container bytes
  differ.

## Docs

- [`docs/ux-spec.md`](docs/ux-spec.md) — UX contract (layout, tokens, shortcuts, states)
- [`docs/cli.md`](docs/cli.md) + [`AGENTS.md`](AGENTS.md) — headless CLI / agent guide
- [`docs/mcp.md`](docs/mcp.md) — built-in MCP stdio server (`d3d-cli mcp`): tools, resources, prompts and client config
- [`docs/benchmarks.md`](docs/benchmarks.md) — measured performance (M0/M2/M3/M5)
- [`docs/adr/0001-panels.md`](docs/adr/0001-panels.md) — fixed collapsible panels decision
- [`docs/usability-test.md`](docs/usability-test.md) — M6 usability test script & recorded walkthrough
- [`docs/ux-checklist.md`](docs/ux-checklist.md) — UX spec implementation checklist
- [`docs/cross-platform-audit.md`](docs/cross-platform-audit.md) — Linux/cross-platform audit

## Testing

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
bash scripts/check_deps.sh
# performance / smoothness gate (release build, CLI + GUI, writes docs/m5_gate.md):
python3 scripts/perf_gate.py
# heavy parity test (1M-face geodesic metrics):
cargo test -p d3d-core --test m1_readers --release real_grids_heavy_metrics -- --ignored
```

Real thesis grids live under `/mnt/Job/Extra/002 - Research - focus/003 - MSc_Thesis`
(override with `D3D_THESIS_DATA`); fixture parity JSONs are generated directly from `.nc` with
`scripts/make_m1_fixtures.py` (never from stale `*_grid_stats.json`).

## Packaging (v0.1.0)

Linux:

```bash
bash scripts/package_linux.sh 0.1.0       # dist/d3dview-0.1.0-linux-x86_64.tar.gz (+ .sha256)
bash scripts/clean_env_test.sh            # extract tarball, run clean-env CLI/GUI smoke
```

Windows x86_64 (cross-compiled on Linux with `cargo-xwin` + a conda-forge win-64 `libnetcdf`
environment; see `docs/installation.md#windows-x86_64`):

```bash
WIN_NETCDF_ROOT=/path/to/netcdf-win bash scripts/build_windows_cross.sh 0.1.0
# or, with binaries already built:
WIN_TARGET_DIR=... WIN_NETCDF_ROOT=... bash scripts/package_windows.sh 0.1.0
```

`scripts/package_windows.sh` stages `d3dview.exe`, `d3d-cli.exe`, the minimal transitive
netcdf/HDF5/VC-runtime DLL closure (computed from PE imports), `README-WINDOWS.txt`,
`examples/tiny_grid.nc`, `skills/d3dview/SKILL.md`, `mcp.md` and docs, then writes
`dist/d3dview-<version>-windows-x86_64.zip` + `.sha256` and the standalone
`dist/d3dview.exe` + `.sha256`. The zip + standalone exe/checksums are attached to
[GitHub Releases](https://github.com/shriar/d3dview/releases/latest).

The tarball (`dist/d3dview-0.1.0-linux-x86_64.tar.gz` by default) contains `install.sh`,
`bin/d3dview`, `bin/d3d-cli`, `share/doc/d3dview/{README.md, AGENTS.md, LICENSE,
RUNTIME-DEPS.md, docs/, skills/d3dview/SKILL.md, examples/tiny_grid.nc}`,
`share/applications/d3dview.desktop`, and the scalable icon
`share/icons/hicolor/scalable/apps/d3dview.svg` (source: [`assets/d3dview.svg`](assets/d3dview.svg)).
The verified tarball + `.sha256` are attached to
[GitHub Releases](https://github.com/shriar/d3dview/releases/latest).
`bash scripts/clean_env_test.sh [tarball]` accepts an optional tarball path (defaults to
`dist/d3dview-0.1.0-linux-x86_64.tar.gz`).

## License

MIT — see [`LICENSE`](LICENSE).
