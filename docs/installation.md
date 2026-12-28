# Installing d3dview on Linux

`d3dview` (GUI) and `d3d-cli` (headless) target Linux x86_64. Two installation paths are
supported: a prebuilt release tarball (no Rust toolchain) or building from source with the
one-command installer.

## 1. Prebuilt release tarball (recommended for users)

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

If `~/.local/bin` is not on your `PATH`, the installer prints the `export PATH=...` line to add
to your shell profile. You can also launch the GUI from your desktop application menu.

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

## 2. Build and install from source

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
`cargo build --release --workspace --bins`, installs both binaries plus desktop entry/icon/docs,
and prints the installed versions. It is safe to re-run (overwrites the installed binaries).
Manual build without installing:

```bash
cargo build --release --workspace --bins
./target/release/d3dview --help
./target/release/d3d-cli --help
```

## 3. Uninstalling

Use the same prefix/system option you installed with:

```bash
./install.sh --prefix "$HOME/.local" --uninstall   # default prefix
./install.sh --prefix /opt/d3dview --uninstall     # custom prefix
./install.sh --system --uninstall                  # /usr/local install
```

Removes `d3dview`, `d3d-cli`, the desktop entry, icon and installed documentation from that
prefix. User settings/data (`~/.config/d3dview`, `~/.local/share/d3dview`) are intentionally kept.

## 4. Troubleshooting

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
