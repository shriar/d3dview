# d3dview MCP server (`d3d-cli mcp`)

`d3d-cli` has a built-in **Model Context Protocol (MCP)** server over stdio, so MCP-aware
coding agents (OpenCode, Claude Code/Desktop, Codex, and other MCP clients) can call d3dview
natively as tools instead of shelling out blindly. No extra installation or runtime is needed
beyond `d3d-cli` (`d3d-cli.exe` on Windows).

```bash
d3d-cli mcp          # speaks newline-delimited JSON-RPC 2.0 on stdin/stdout
```

The server exposes the same JSON contract as the CLI (`schema_version`, `ok`, `error{code,kind,
message}`), embeds the agent skill and CLI docs as MCP resources, ships guided workflow prompts,
and injects concise usage **instructions** into the client's system prompt.

## Register in OpenCode

```bash
opencode mcp add d3dview --global -- d3d-cli mcp
opencode mcp list        # should show: ✓ d3dview connected
```

Or add it manually to `~/.config/opencode/opencode.json` (project configs use the same shape):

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

- Use the full path to `d3d-cli` if it is not on `PATH` (e.g. `~/.local/bin/d3d-cli` on Linux,
  or `C:\path\to\d3dview-0.1.0-windows-x86_64\d3d-cli.exe` on Windows).
- `"protocol": "legacy"` is optional: the server declines the newer `server/discover` probe
  with `-32601`, so OpenCode's default `auto` mode falls back to the `initialize` handshake
  too. Setting `legacy` skips the short-lived probe process at startup.
- Config changes apply live; use `/reload` if a new server does not appear.
- MCP tools appear in OpenCode as `d3dview_<tool>` (Code Mode namespace `d3dview`), and prompts
  as `/d3dview:<prompt>` commands.

### Other MCP clients

Any client that supports local **stdio** MCP servers can launch:

```json
{
  "command": "d3d-cli",
  "args": ["mcp"]
}
```

On Windows use `"command": "d3d-cli.exe"` (with the bundled DLLs beside it). No environment
variables or arguments are required.

## Tools

All tools return a text block containing the CLI JSON result (success or error). On a CLI
failure, `isError` is `true` and the CLI error JSON is returned. `inspect`, `stats` and
`render` use `--no-timing` for stable output. Paths are resolved in the server's working
directory (OpenCode starts local servers in the workspace directory by default). Static ASCII
`.xyz` point clouds (`x y z`) are accepted by `inspect` (`container:"XYZ"`,
`geometry:"points"`, `counts:{points}` + `xyz` point/z stats), `probe`, `times` (static),
`stats` (`z`/`x`/`y` point stats), `validate`, `query` (nearest raw point for `--lon/--lat`
or `--points`), `render` and workspace `points` layers (auto-detected for `.xyz` sources).
Points stay raw — no binning/mesh — and are rendered as GPU sprites colored by z; clicking
a point in the GUI shows its index, z and coordinates.

| Tool | Purpose / key arguments |
|---|---|
| `describe` | Machine-readable CLI command/flag/exit-code reference (`--describe --json`) |
| `self_check` | Version, adapters, selected adapter, ffmpeg, netcdf linkage, log/config paths (`backend?`, `adapter?`) |
| `adapters` | List wgpu adapters (`backend?`; Cpu = software fallback) |
| `inspect` | Grid/map metadata: counts, CRS, bbox, fill values, time axis, variables (`file`, `all_vars?`) |
| `probe` | Raw NetCDF dims/vars/attrs (`file`, `all_vars?`) |
| `times` | CF time axis + time-varying variables (`file`) |
| `stations` | Station-history metadata: stations, variables, CRS, time axis (`file`) |
| `series` | Station/global time series or static values (`file`, `var`, `station?`, `time_range?`) |
| `stats` | Statistics for `z`, `area`, `edge_length` or a numeric variable (`file`, `var?`) |
| `validate` | Mesh validation report (`file`, `strict?`) |
| `query` | Point/face/node/many-point CPU spatial query (`file`, `lon`+`lat`/`face`/`node`/`points`) |
| `render` | Deterministic PNG render of grid/map slice/workspace (`input`, `out?`, `width?`, `height?`, `time?`, `var?`, `colormap?`, `stretch?`, `range?`, `auto_percentile?`, `bbox?`, `layers?`, `colorbar?`, `scale_bar?`, `graticule?`, `edges?`, `nodes?`, `theme?`, `quality?`, `save_workspace?`, `include_image?`, `backend?`, `adapter?`, `timeout?`) |
| `screenshot` | Full-window **d3dview GUI** screenshot (toolbar, panels, canvas, status bar) by launching `d3dview --screenshot` (`out?`, `inputs?` array of files/folders/workspaces, `width?`, `height?`, `delay?`, `timeout?`, `quality?`, `backend?`, `include_image?`). Needs a desktop display; returns JSON + PNG image content; screenshot mode hides transient toasts and does not save layout/recent changes. Use `render` for headless map-only images. |
| `animate` | Deterministic animation (`input`, `out`, `width?`, `height?`, `fps?`, `format?`, `crf?`, `time_range?`, `stride?`, `var?`, `colormap?`, `stretch?`, `range?`, `auto_percentile?`, `colorbar?`, `scale_bar?`, `graticule?`, `title?`, `no_timestamp?`, `edges?`, `nodes?`, `quality?`, `layers?`, `backend?`, `adapter?`, `timeout?`) |
| `workspace` | `.d3dv.json` workspace ops (`action`: `create`, `add_layer`, `set_style`, `remove_layer`, `list`, `validate`, `inspect`; `workspace`; action-specific fields `id`, `source`, `name`, `kind`, `scalar`, `color` hex `#RRGGBB` for boundary/polyline layers, `colormap`, `range_min`, `range_max`, `stretch`, `reverse`, `opacity`, `edge_width`, `point_size`, `clip`, `show_nan_swatch`, `hidden`, `force`). New polyline layers default to distinct palette colors. |
| `batch` | Many ops with one file load: `ops` array (inspect/stats/validate/query/render) or `script` path |

### Image content (`render` and `screenshot`)

`render` and `screenshot` return two MCP content blocks on success when `include_image` is not
`false`:

1. `text`: the CLI JSON (`render`: `out`, `png_bytes`, `pixel_hash`, `adapter`, `style`,
   `scalar`, `time`, ...; `screenshot`: `command:"screenshot"`, `out`, `width`, `height`,
   `png_bytes`, `pixel_hash`, `adapter`, `files`, `delay_s`).
2. `image`: base64 `image/png` data (up to 8 MiB) so the agent can visually inspect the map or
   the full GUI window.

If `out` is omitted, the server writes to a unique temporary path under
`<system-temp>/d3dview-mcp/` and reports it in `out` (the file is left for the user/agent).

**`screenshot`** wraps `d3dview --screenshot` (the GUI binary must be next to `d3d-cli` or on
`PATH`, or set `D3DVIEW_BIN`). It opens the real app with the supplied `inputs`, waits for
loading/upload/first render plus `delay` (default 0.75 s), captures the whole window via
egui/wgpu, and closes. It needs a desktop display (Wayland/X11) — on headless machines run the
MCP server under a compositor/Xvfb or use `render` for map-only PNGs. Screenshot mode hides
transient toasts and never persists layout/recent-file changes. The actual captured pixel size
is reported in `width`/`height` (window managers may clamp/resize the requested window).

Rendering/animation/screenshot needs a GPU adapter; on headless or CI machines pass `"backend":
"cpu"` for `render`/`animate`/`screenshot` (requires a `Cpu` software adapter such as Mesa
llvmpipe/lavapipe; the call fails with an error rather than silently using a GPU if none
exists).

## Resources

Agents read these with the client's resource tools (in OpenCode:
`list_mcp_resources` / `read_mcp_resource`):

| URI | Contents |
|---|---|
| `d3dview://docs/skill` | `skills/d3dview/SKILL.md` — concise agent skill (recipes, contract, limits) |
| `d3dview://docs/cli` | `docs/cli.md` — full CLI reference |
| `d3dview://describe` | Live `d3d-cli --describe --json` output (commands, flags, exit codes, MCP tool/resource/prompt names) |

## Prompts

Workflow prompts (OpenCode exposes each as `/d3dview:<name>`):

| Prompt | Arguments | Purpose |
|---|---|---|
| `inspect_grid` | `file` | Inspect a grid/map/history file, validate mesh, summarize counts/CRS/bbox/time/variables |
| `extract_series` | `file`, `station?`, `var?`, `time_range?` | Discover stations/variables then extract and summarize time series |
| `render_preview` | `input`, `time?`, `var?`, `out?` | Choose a map slice/variable, render a PNG, inspect the image and report metadata |
| `animate_map` | `input`, `var?`, `time_range?`, `out?` | Check the time axis, animate a map (or handle PNG-sequence fallback) and report results |

## Protocol details

- **Transport:** newline-delimited JSON-RPC 2.0 on stdin/stdout. stdout is reserved for
  protocol messages; logs go to the d3dview log file and diagnostics to stderr.
- **Handshake:** legacy MCP `initialize` handshake supporting protocol revisions
  `2024-11-05`, `2025-03-26`, `2025-06-18`, `2025-11-25` (responds with the client's version
  when supported, otherwise `2025-11-25`).
- **Capabilities:** `tools`, `resources`, `prompts` (no list-change notifications).
- **Modern probe:** a `server/discover` request returns JSON-RPC error `-32601` so clients that
  probe for the `2026-07-28` revision fall back to the legacy handshake automatically.
- **Other methods:** `ping` → `{}`; `logging/setLevel` → `{}`; unknown request methods return
  `-32601`; unknown tools/resources/prompts return `-32602` (resource not found `-32002`);
  malformed JSON returns `-32700`.
- **Tool execution:** each tool invokes the current `d3d-cli` executable with `--json` and the
  matching command/flags, returning stdout JSON text and a non-zero exit as `isError: true`.
  Tool argument errors are returned as `isError: true` with
  `{"ok":false,"error":{"code":2,"kind":"invalid_arguments","message":...}}`.

## Testing

```bash
cargo test -p d3d-cli --test mcp          # handshake, discover fallback, tools, resources, prompts, render image
```

`d3d-cli --describe --json` includes a `commands.mcp` entry listing the tool, resource and
prompt names.
