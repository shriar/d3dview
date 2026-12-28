#!/usr/bin/env bash
# Cross-compile the Windows x86_64 release from Linux and package it
# (dist/d3dview-<version>-windows-x86_64.zip + .sha256 + dist/d3dview.exe).
#
# Requirements (Linux):
#   - rustup target add x86_64-pc-windows-msvc
#   - cargo-xwin (https://github.com/rust-cross/cargo-xwin) + clang/lld/llvm-rc
#   - a conda-forge win-64 libnetcdf environment root (WIN_NETCDF_ROOT):
#       micromamba create -y -p /path/to/netcdf-win -c conda-forge \
#         --platform win-64 libnetcdf
#
# Usage:
#   WIN_NETCDF_ROOT=/path/to/netcdf-win scripts/build_windows_cross.sh [version]
#   # or put the env root in NETCDF_DIR
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "${ROOT}"
VERSION="${1:-0.1.0}"
NETCDF_ROOT="${WIN_NETCDF_ROOT:-${NETCDF_DIR:-}}"

if [[ -z "${NETCDF_ROOT}" || ! -d "${NETCDF_ROOT}" ]]; then
  echo "error: set WIN_NETCDF_ROOT (or NETCDF_DIR) to a conda-forge win-64 libnetcdf env root." >&2
  echo "  micromamba create -y -p /tmp/netcdf-win -c conda-forge --platform win-64 libnetcdf" >&2
  exit 1
fi
if [[ -d "${NETCDF_ROOT}/Library/bin" ]]; then
  ENV_ROOT="${NETCDF_ROOT}"
elif [[ -f "${NETCDF_ROOT}/bin/netcdf.dll" ]]; then
  ENV_ROOT="$(cd "${NETCDF_ROOT}/.." && pwd)"
else
  echo "error: cannot find Library/bin/netcdf.dll under ${NETCDF_ROOT}" >&2
  exit 1
fi

if ! command -v cargo-xwin >/dev/null 2>&1; then
  echo "error: cargo-xwin not found in PATH (https://github.com/rust-cross/cargo-xwin/releases)." >&2
  exit 1
fi
if ! rustup target list --installed 2>/dev/null | grep -qx "x86_64-pc-windows-msvc"; then
  echo "error: Rust target x86_64-pc-windows-msvc is not installed (run: rustup target add x86_64-pc-windows-msvc)." >&2
  exit 1
fi

CACHE="${D3D_WIN_CACHE:-${HOME}/.cache/d3dview-win}"
mkdir -p "${CACHE}"

# hdf5-metno-sys 0.12 parses H5pubconf.h with `$`-anchored regexes that do not match CRLF
# line endings. conda-forge's Windows HDF5 headers use CRLF, so stage a headers-only copy
# with LF endings for the build script (runtime DLLs still come from ENV_ROOT). During a
# cross-build its build script cannot load the Windows hdf5.dll and falls back to the host
# libhdf5 runtime version for validation; align H5_VERSION with the host HDF5 version when
# pkg-config knows it (HDF5 2.3.x patch versions are ABI-compatible for this build check).
HDF5_STUB="${CACHE}/hdf5-include"
HOST_H5_VERSION="$(pkg-config --modversion hdf5 2>/dev/null || true)"
rm -rf "${HDF5_STUB}"
mkdir -p "${HDF5_STUB}/include"
python3 - "${ENV_ROOT}/Library/include" "${HDF5_STUB}/include" "${HOST_H5_VERSION}" <<'PY'
import pathlib, re, sys
src, dst, host_version = pathlib.Path(sys.argv[1]), pathlib.Path(sys.argv[2]), sys.argv[3].strip()
for f in src.iterdir():
    if f.is_file() and f.suffix in (".h", ".hpp"):
        data = f.read_bytes().replace(b"\r\n", b"\n")
        if f.name == "H5pubconf.h" and host_version:
            data = re.sub(
                rb'#define H5_VERSION "[^"]+"',
                b'#define H5_VERSION "' + host_version.encode() + b'"',
                data,
            )
        (dst / f.name).write_bytes(data)
PY
ln -s "${ENV_ROOT}/Library/lib" "${HDF5_STUB}/lib"
ln -s "${ENV_ROOT}/Library/bin" "${HDF5_STUB}/bin"

export NETCDF_DIR="${ENV_ROOT}/Library"
export HDF5_DIR="${HDF5_STUB}"
export XWIN_CACHE_DIR="${XWIN_CACHE_DIR:-${CACHE}/xwin}"
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-${CACHE}/target}"

echo "[windows-cross] building d3dview.exe + d3d-cli.exe (x86_64-pc-windows-msvc)"
cargo-xwin build --release --target x86_64-pc-windows-msvc -p d3d-app -p d3d-cli

WIN_TARGET_DIR="${CARGO_TARGET_DIR}/x86_64-pc-windows-msvc/release" \
WIN_NETCDF_ROOT="${ENV_ROOT}" \
  bash scripts/package_windows.sh "${VERSION}"
