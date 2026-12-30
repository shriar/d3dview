# Installing d3dview

`d3dview` (GUI) and `d3d-cli` (headless) ship for **Linux x86_64** and **Windows x86_64**.
Linux has two installation paths: a prebuilt release tarball (no Rust toolchain) or building
from source with the one-command installer. Windows uses a portable release zip with the
required netCDF/HDF5 DLLs bundled — see [Windows x86_64](#windows-x86_64).

## 1. Linux — prebuilt release tarball (recommended for users)

1. Download the latest `d3dview-<version>-linux-x86_64.tar.gz` and matching
   `d3dview-<version>-linux-x86_64.tar.gz.sha256` from
   <https://github.com/shriar/d3dview/releases>.
2. Verify and extract:

```bash
sha256sum -c d3dview-0.1.0-linux-x86_64.tar.gz.sha256
tar xzf d3dview-0.1.0-linux-x86_64.tar.gz
cd d3dview-0.1.0-linux-x86_64
```

3. Install (user prefix by default; no sudo needed):

```bash
./install.sh
# optional:
./install.sh --prefix "$HOME/.local"
./install.sh --system             # installs to /usr/local, uses sudo if needed
./install.sh --no-desktop         # skip desktop entry/icon
./install.sh --no-skill-links     # do not symlink the agent skill into user skill dirs
./install.sh --uninstall          # remove default ~/.local install later
```

The installer writes:

| Path | Contents |
|---|---|
| `~/.local/bin/d3dview` | GUI binary |
| `~/.local/bin/d3d-cli` | headless CLI |
| `~/.local/share/applications/d3dview.desktop` | app-launcher entry `d3dview` |
| `~/.local/share/icons/hicolor/scalable/apps/d3dview.svg` | scalable icon |
| `~/.local/share/doc/d3dview/` | README, AGENTS.md, LICENSE, RUNTIME-DEPS.md (tarball), docs/, example grid |
| `~/.local/share/doc/d3dview/skills/d3dview/SKILL.md` | Agent Skill for coding agents (also see [Agent skill](#agent-skill)) |

For the default `~/.local` user install, the installer also creates symlinks
`~/.config/opencode/skills/d3dview`, `~/.agents/skills/d3dview` and/or
`~/.claude/skills/d3dview` when the corresponding parent directory already exists, so
skill-aware agents pick up the d3dview skill automatically. Existing non-installer skill
entries are left untouched; `--no-skill-links` disables linking; `--uninstall` removes links
it owns. System (`--system`) and custom-prefix installs install the skill under that prefix
only and print the path to link/copy into your agent's skills directory.

If `~/.local/bin` is not on your `PATH`, the installer prints the `export PATH=...` line to add
to your shell profile. You can also launch the GUI from your desktop application menu.

### Agent skill

`skills/d3dview/SKILL.md` teaches coding agents to use `d3d-cli`/`d3dview` (JSON contract,
exit codes, headless `--backend cpu`, inspect/times/stations/series/stats/validate/query/
render/animate/workspace/batch recipes). To enable it manually after any install:

```bash
mkdir -p ~/.config/opencode/skills
ln -sfn ~/.local/share/doc/d3dview/skills/d3dview ~/.config/opencode/skills/d3dview
# or for a shared agents directory:
mkdir -p ~/.agents/skills
ln -sfn ~/.local/share/doc/d3dview/skills/d3dview ~/.agents/skills/d3dview
```

Agents load it when a Delft3D/NetCDF task matches; the skill points to
`d3d-cli --describe --json` and `docs/cli.md` for the full CLI reference.

### MCP server for agents

The installed `d3d-cli` also runs a built-in **Model Context Protocol** stdio server, so
MCP-aware agents get d3dview as native tools (`inspect`, `times`, `stations`, `series`,
`stats`, `validate`, `query`, `render` with PNG image content, `screenshot` full-window GUI
capture via `d3dview --screenshot` with PNG image content, `animate`, `workspace`, `batch`),
resources (`d3dview://docs/skill`, `d3dview://docs/cli`, `d3dview://describe`) and workflow
prompts (`inspect_grid`, `extract_series`, `render_preview`, `animate_map`):

```bash
opencode mcp add d3dview --global -- d3d-cli mcp
opencode mcp list        # ✓ d3dview connected
# or manual opencode.json: mcp.servers.d3dview = {"type":"local","command":["d3d-cli","mcp"]}
```

No extra packages or daemons are required; any stdio MCP client can launch `d3d-cli mcp`
(full tool/argument list and client examples: [`docs/mcp.md`](mcp.md)).

### Runtime dependencies

The GUI needs:

- **netCDF-C 4.x** (`libnetcdf`) — NETCDF3_CLASSIC and NETCDF4/HDF5 files.
- A **Vulkan or OpenGL driver** and a Wayland or X11 session. Software Vulkan (lavapipe) is
  optional for `d3d-cli --backend cpu` or GPU-less machines.

| Distro | Command |
|---|---|
| Arch Linux | `sudo pacman -S netcdf` (optional CPU renderer: `vulkan-swrast`) |
| Debian / Ubuntu | `sudo apt-get install -y libnetcdf19` (`libnetcdf19t64` on newer releases; optional: `mesa-vulkan-drivers`) |
| Fedora | `sudo dnf install -y netcdf` (optional: `mesa-vulkan-drivers`) |

Quick check after installing:

```bash
d3dview --version
d3d-cli --version
d3d-cli --json --no-timing inspect ~/.local/share/doc/d3dview/examples/tiny_grid.nc
d3dview path/to/FlowFM_his.nc
```

## 2. Linux — build and install from source

Prerequisites: **Rust 1.85 or newer** (the workspace uses edition 2024), a C compiler,
`pkg-config`, and netCDF development headers. On distributions with an older system Rust
(for example Ubuntu 24.04), install Rust via <https://rustup.rs> and reopen your shell.

| Distro | Build prerequisites |
|---|---|
| Arch Linux | `sudo pacman -S --needed base-devel pkgconf netcdf rust cargo` |
| Debian / Ubuntu | `sudo apt-get update && sudo apt-get install -y build-essential pkg-config libnetcdf-dev` + Rust 1.85+ via rustup if needed |
| Fedora | `sudo dnf install -y gcc gcc-c++ make pkgconf-pkg-config netcdf-devel cargo rust` + Rust 1.85+ via rustup if needed |

```bash
git clone https://github.com/shriar/d3dview.git
cd d3dview
./scripts/install.sh                # builds release binaries + installs to ~/.local
# ./scripts/install.sh --prefix /opt/d3dview --no-desktop
```

The script checks for `cargo`/`pkg-config netcdf`, runs
`cargo build --release --workspace --bins`, installs both binaries plus desktop entry/icon/
docs/agent skill, and prints the installed versions. It is safe to re-run (overwrites the
installed binaries; `--no-skill-links` skips user skill-dir symlinks).
Manual build without installing:

```bash
cargo build --release --workspace --bins
./target/release/d3dview --help
./target/release/d3d-cli --help
```

## 3. Linux — uninstalling

Use the same prefix/system option you installed with:

```bash
./install.sh --prefix "$HOME/.local" --uninstall   # default prefix
./install.sh --prefix /opt/d3dview --uninstall     # custom prefix
./install.sh --system --uninstall                  # /usr/local install
```

Removes `d3dview`, `d3d-cli`, the desktop entry, icon, installed documentation/agent skill from
that prefix, and any `d3dview` skill symlinks in `~/.config/opencode/skills`,
`~/.agents/skills` and `~/.claude/skills` that point into the removed docs directory. User
settings/data (`~/.config/d3dview`, `~/.local/share/d3dview`) are intentionally kept.

## 4. Linux — troubleshooting

- **`error while loading shared libraries: libnetcdf.so...`** — install the runtime package
  listed above for your distribution.
- **`error: cargo not found` / package requires rustc 1.85+** — use the release tarball, or
  install Rust 1.85+ from <https://rustup.rs>.
- **`libnetcdf` not found by pkg-config during build** — install `libnetcdf-dev`
  (Debian/Ubuntu), `netcdf` (Arch) or `netcdf-devel` (Fedora).
- **GUI won’t start / no GPU adapter** — ensure a Vulkan or OpenGL driver is installed and run
  in a Wayland/X11 session; check `d3d-cli --json adapters` and `D3D_ADAPTER=<name|index>`.
- **Headless rendering** — `d3d-cli --backend cpu ...` requires Mesa lavapipe
  (`mesa-vulkan-drivers` on Debian/Ubuntu/Fedora, `vulkan-swrast` on Arch), and exits `6` if
  no CPU adapter is present rather than silently using a hardware GPU.
- **App launcher entry not visible** — log out/in or run
  `update-desktop-database ~/.local/share/applications`. The installer rewrites `Exec=` and
  `TryExec=` to the absolute installed binary path, so custom prefixes work even if their
  `bin` directory is not on `PATH`; for CLI use, add the prefix `bin` directory to `PATH`.
- **Agent skill not discovered** — check that `~/.local/share/doc/d3dview/skills/d3dview/SKILL.md`
  exists (or use the source path `skills/d3dview/SKILL.md`) and symlink/copy that folder into
  your agent's skills directory (for example `~/.config/opencode/skills/d3dview`). Custom
  prefix/system installs do not create user symlinks automatically; use `--no-skill-links`
  only if you want to suppress them for default `~/.local` installs.

## Windows x86_64

Windows 10/11 (64-bit) builds are distributed as a **portable zip** — no installer, no admin
rights and no separate NetCDF install required. `d3dview.exe` is a windowed GUI executable
(no console window); `d3d-cli.exe` is the console CLI.

### 1. Download and verify

From <https://github.com/shriar/d3dview/releases/latest>:

| Asset | Purpose |
|---|---|
| `d3dview-0.1.0-windows-x86_64.zip` | **Recommended** portable bundle: both exes, all required DLLs, docs, agent skill and `examples/tiny_grid.nc` |
| `d3dview-0.1.0-windows-x86_64.zip.sha256` | SHA-256 checksum for the zip |
| `d3dview.exe` + `d3dview.exe.sha256` | Standalone GUI executable (same binary as in the zip; still needs the bundled DLLs next to it) |

Verify in PowerShell:

```powershell
$expected = (Get-Content .\d3dview-0.1.0-windows-x86_64.zip.sha256).Split()[0]
(Get-FileHash .\d3dview-0.1.0-windows-x86_64.zip -Algorithm SHA256).Hash.ToLower() -eq $expected
# True
```

Or in Git Bash / WSL: `sha256sum -c d3dview-0.1.0-windows-x86_64.zip.sha256`.
For the standalone exe use `Get-FileHash .\d3dview.exe -Algorithm SHA256` or
`sha256sum -c d3dview.exe.sha256`.

### 2. Extract and run

PowerShell (Windows 10/11 includes `Expand-Archive`):

```powershell
Expand-Archive .\d3dview-0.1.0-windows-x86_64.zip -DestinationPath .
cd .\d3dview-0.1.0-windows-x86_64
.\d3dview.exe                                      # GUI; or double-click d3dview.exe
.\d3dview.exe C:\data\FlowFM_his.nc              # open a grid/map/station file directly
.\d3d-cli.exe --help
.\d3d-cli.exe --json --no-timing inspect examples\tiny_grid.nc
```

In Explorer: right-click the zip → **Extract All…**, open the extracted folder and double-click
`d3dview.exe` (or drag a `*_net.nc` / `*_map.nc` / `*_his.nc` / `.mdu` / `.d3dv.json` file onto
it). Keep the entire extracted folder together — `d3dview.exe` and `d3d-cli.exe` load the
bundled `netcdf.dll`, HDF5, curl/OpenSSL, ICU, zlib and VC-runtime DLLs from their own folder.

The zip contains:

| Path | Contents |
|---|---|
| `d3dview.exe` | GUI binary (windowed subsystem) |
| `d3d-cli.exe` | headless CLI |
| `*.dll` | minimal dependency closure (`netcdf.dll`, `hdf5.dll`, `hdf5_hl.dll`, `libcurl.dll`, `libcrypto-3-x64.dll`, ICU, zlib, `vcruntime140*.dll`, `msvcp140*.dll`, …) |
| `README-WINDOWS.txt` | quick start, requirements, agent skill/MCP, uninstall |
| `README.md`, `installation.md`, `mcp.md`, `LICENSE` | documentation |
| `skills\d3dview\SKILL.md` | Agent Skill for coding agents |
| `examples/tiny_grid.nc` | example UGRID grid for smoke tests |

**Agent skill on Windows:** there is no installer, so register the bundled
`skills\d3dview\SKILL.md` by copying the `skills\d3dview` folder into your agent's skills
directory — for example `%USERPROFILE%\.config\opencode\skills\d3dview` (OpenCode) or
`%USERPROFILE%\.agents\skills\d3dview` (shared agents directory) — and skill-aware agents will
load it when a Delft3D/NetCDF task matches. You can also point your agent directly at the
extracted `skills\d3dview\SKILL.md`.

**MCP server on Windows:** the same `d3d-cli.exe` includes the built-in MCP stdio server; run
it as `d3d-cli.exe mcp` from the extracted folder (or configure its full path in your MCP
client, e.g. OpenCode `opencode.json`: `"command": ["C:\\path\\to\\d3dview-0.1.0-windows-x86_64\\d3d-cli.exe", "mcp"]`).
The zip includes [`mcp.md`](mcp.md) with tools/resources/prompts and config examples. Keep the
bundled DLLs beside the exe, just like the CLI/GUI.

### 3. Requirements

- **64-bit Windows 10 or 11** (x86_64).
- **GUI**: a Vulkan or DirectX 12 capable GPU driver (wgpu selects DX12/Vulkan on Windows).
  On machines without a suitable GPU, `d3d-cli.exe` metadata commands still work; rendering
  needs an adapter (or `--backend cpu` with a software Vulkan driver such as Mesa lavapipe /
  SwiftShader, which is not bundled).
- **CLI**: no display or GPU needed for `inspect`, `times`, `stations`, `series`, `stats`,
  `query`, `validate`, `workspace`; `render`/`animate` need a GPU adapter.
- No administrator rights or installer; the folder is self-contained.

### 4. Uninstall / reset

Delete the extracted folder. User settings and logs live under `%APPDATA%\d3dview\d3dview\`
(`config\` for layout/settings, `data\logs\` for logs, via Rust's `directories` crate); remove
that folder to reset all settings.

### 5. Building the Windows release from source

Official binaries are cross-compiled on Linux with the MSVC target and `cargo-xwin`:

```bash
# Prerequisites: Rust 1.85+, Python 3, zip, clang/lld/llvm-rc, cargo-xwin
rustup target add x86_64-pc-windows-msvc
cargo install cargo-xwin          # or download a release binary from rust-cross/cargo-xwin
# Windows netCDF/HDF5 runtime + import libs/headers (conda-forge win-64):
micromamba create -y -p /tmp/netcdf-win -c conda-forge --platform win-64 libnetcdf
WIN_NETCDF_ROOT=/tmp/netcdf-win bash scripts/build_windows_cross.sh 0.1.0
```

This builds `d3dview.exe` + `d3d-cli.exe`, stages a headers-only copy with LF line endings
(conda-forge Windows `H5pubconf.h` is CRLF, which `hdf5-metno-sys`'s build script does not
parse; `H5_VERSION` is aligned with the host `pkg-config --modversion hdf5` so the build
script's cross-compile runtime check passes), and runs `scripts/package_windows.sh`, which
computes the transitive DLL closure from PE imports, bundles `skills/d3dview/SKILL.md`,
`mcp.md` and docs, and writes `dist/d3dview-0.1.0-windows-x86_64.zip` (+ `.sha256`) and
`dist/d3dview.exe` (+ `.sha256`). With binaries already built:

```bash
WIN_TARGET_DIR=target/x86_64-pc-windows-msvc/release WIN_NETCDF_ROOT=/tmp/netcdf-win \
  bash scripts/package_windows.sh 0.1.0
```

Building natively on Windows is possible with the Rust MSVC toolchain, Visual Studio Build
Tools and a conda-forge `libnetcdf` environment (`NETCDF_DIR=C:\netcdf-win\Library`,
`HDF5_DIR` pointing to LF-normalized headers if needed): run
`cargo build --release --workspace --bins` and copy the DLLs from the environment next to the
exes (`scripts/package_windows.sh` can assemble the bundle from Git Bash/WSL).
