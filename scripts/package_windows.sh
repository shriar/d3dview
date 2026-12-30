#!/usr/bin/env bash
# Package the Windows x86_64 release (d3dview.exe + d3d-cli.exe + bundled netcdf/HDF5 DLLs).
#
# Inputs:
#   WIN_TARGET_DIR   directory containing the built exes (default: target/x86_64-pc-windows-msvc/release)
#   WIN_NETCDF_ROOT  Windows conda-forge netcdf env root (contains Library/bin/netcdf.dll,
#                    Library/bin/hdf5.dll, DLLs in root; e.g. created with
#                    `micromamba create -p <root> -c conda-forge --platform win-64 libnetcdf`)
#   VERSION          optional version override (default: 0.1.0; first positional arg)
set -euo pipefail
cd "$(dirname "$0")/.."
VERSION="${1:-0.1.0}"
NAME="d3dview-${VERSION}-windows-x86_64"
DIST="dist"
STAGE="${DIST}/${NAME}"
TARGET_DIR="${WIN_TARGET_DIR:-target/x86_64-pc-windows-msvc/release}"
NETCDF_ROOT="${WIN_NETCDF_ROOT:-${NETCDF_DIR:-}}"

if [[ ! -f "${TARGET_DIR}/d3dview.exe" || ! -f "${TARGET_DIR}/d3d-cli.exe" ]]; then
  echo "error: Windows binaries not found in ${TARGET_DIR} (need d3dview.exe and d3d-cli.exe)." >&2
  echo "Build them first, e.g. on Linux with cargo-xwin + conda-forge win-64 libnetcdf:" >&2
  echo "  cargo-xwin build --release --target x86_64-pc-windows-msvc -p d3d-app -p d3d-cli" >&2
  exit 1
fi
if [[ -z "${NETCDF_ROOT}" || ! -d "${NETCDF_ROOT}" ]]; then
  echo "error: WIN_NETCDF_ROOT (or NETCDF_DIR) must point to a Windows libnetcdf environment root." >&2
  exit 1
fi
# Accept either the conda env root (containing Library/) or its Library/ folder.
if [[ -d "${NETCDF_ROOT}/Library/bin" ]]; then
  :
elif [[ -f "${NETCDF_ROOT}/bin/netcdf.dll" && -d "${NETCDF_ROOT}/lib" ]]; then
  NETCDF_ROOT="$(cd "${NETCDF_ROOT}/.." && pwd)"
else
  echo "error: cannot locate Library/bin/netcdf.dll under ${NETCDF_ROOT}" >&2
  exit 1
fi

echo "[windows-package] staging ${STAGE}"
rm -rf "${STAGE}" "${DIST}/${NAME}.zip" "${DIST}/${NAME}.zip.sha256" "${DIST}/d3dview.exe"
mkdir -p "${STAGE}/examples"
cp "${TARGET_DIR}/d3dview.exe" "${STAGE}/d3dview.exe"
cp "${TARGET_DIR}/d3d-cli.exe" "${STAGE}/d3d-cli.exe"
cp crates/d3d-cli/tests/fixtures/tiny_grid.nc "${STAGE}/examples/tiny_grid.nc" 2>/dev/null || true
cp -r skills "${STAGE}/"
cp README.md LICENSE docs/installation.md docs/mcp.md "${STAGE}/" 2>/dev/null || true

python3 - "${STAGE}" "${NETCDF_ROOT}" <<'PY'
import pathlib, re, shutil, subprocess, sys

stage = pathlib.Path(sys.argv[1])
root = pathlib.Path(sys.argv[2])
dll_dirs = [root, root / "Library" / "bin"]
dll_dir = {}
for d in dll_dirs:
    if not d.is_dir():
        continue
    for f in sorted(d.glob("*.dll")):
        dll_dir.setdefault(f.name.lower(), f)

SYSTEM_DLLS = {
    "kernel32.dll", "kernelbase.dll", "advapi32.dll", "user32.dll", "gdi32.dll",
    "shell32.dll", "shlwapi.dll", "ole32.dll", "oleaut32.dll", "ws2_32.dll",
    "crypt32.dll", "bcrypt.dll", "ncrypt.dll", "ntdll.dll", "rpcrt4.dll", "secur32.dll",
    "wldap32.dll", "version.dll", "winmm.dll", "uxtheme.dll", "dwmapi.dll", "comdlg32.dll",
    "comctl32.dll", "imm32.dll", "msimg32.dll", "d3d12.dll", "dxgi.dll", "d3d11.dll",
    "d3dcompiler_47.dll", "vulkan-1.dll", "opengl32.dll", "netapi32.dll", "userenv.dll",
    "wtsapi32.dll", "psapi.dll", "iphlpapi.dll", "dnsapi.dll", "normaliz.dll", "winhttp.dll",
    "wininet.dll", "mswsock.dll", "sspicli.dll", "dbghelp.dll", "powrprof.dll", "setupapi.dll",
    "cfgmgr32.dll", "propsys.dll", "oleacc.dll", "uiautomationcore.dll", "shcore.dll",
    "windows.storage.dll", "sfc_os.dll", "winspool.drv", "dxcore.dll", "dbgcore.dll",
    "combase.dll", "bcryptprimitives.dll", "dwrite.dll",
}
SYSTEM_PREFIXES = (
    "api-ms-win-core", "api-ms-win-security", "api-ms-win-service", "api-ms-win-shcore",
    "ext-ms-win",
)

def imports(path):
    try:
        out = subprocess.run(["objdump", "-p", str(path)], capture_output=True, text=True).stdout
    except FileNotFoundError:
        out = subprocess.run(["llvm-objdump", "-p", str(path)], capture_output=True, text=True).stdout
    return [m.group(1) for m in re.finditer(r"DLL Name:\s*(\S+)", out)]

for exe in ("d3dview.exe", "d3d-cli.exe"):
    exe_path = stage / exe
    if not exe_path.is_file():
        raise SystemExit(f"missing {exe}")
    with open(exe_path, "rb") as fh:
        if fh.read(2) != b"MZ":
            raise SystemExit(f"{exe} is not a Windows PE executable")

if "netcdf.dll" not in dll_dir:
    raise SystemExit("netcdf.dll missing from Windows netcdf runtime root")

seen = set()
queue = ["netcdf.dll"]
queue += [d for exe in ("d3dview.exe", "d3d-cli.exe") for d in imports(stage / exe)]
missing_optional = set()
while queue:
    name = queue.pop()
    low = name.lower()
    if low in seen:
        continue
    if low in SYSTEM_DLLS or low.startswith(SYSTEM_PREFIXES):
        continue
    if low not in dll_dir:
        # Not a system DLL and not in the runtime environment; record (vc runtime etc.)
        missing_optional.add(name)
        continue
    seen.add(low)
    queue.extend(imports(dll_dir[low]))

# Always include the VC runtime bits shipped by conda-forge (for clean Windows installs).
for extra in dll_dir:
    if extra.startswith("vcruntime140") or extra.startswith("msvcp140") or extra.startswith("concrt140"):
        seen.add(extra)
        queue.extend(imports(dll_dir[extra]))

while queue:
    name = queue.pop()
    low = name.lower()
    if low in seen or low in SYSTEM_DLLS or low.startswith(SYSTEM_PREFIXES):
        continue
    if low in dll_dir:
        seen.add(low)
        queue.extend(imports(dll_dir[low]))

for low in sorted(seen):
    shutil.copy2(dll_dir[low], stage / dll_dir[low].name)

print(f"copied {len(seen)} DLLs ({sum((stage / dll_dir[n].name).stat().st_size for n in seen)/1e6:.1f} MB)")
if missing_optional:
    print("note: non-bundled imports (expected Windows/optional system DLLs):", ", ".join(sorted(missing_optional)))
PY

cat > "${STAGE}/README-WINDOWS.txt" <<'EOT'
d3dview / d3d-cli for Windows x86_64
====================================

Extract this entire folder and run:

  d3dview.exe                      GUI (double-click or run from a terminal)
  d3dview.exe path\to\FlowFM_his.nc
  d3d-cli.exe --help              headless CLI (PowerShell/cmd)
  d3d-cli.exe --json --no-timing inspect examples\tiny_grid.nc

Keep the bundled DLL files (netcdf.dll, hdf5.dll, ...) in the same folder as the exes.
No separate NetCDF installation is required when using this zip.

Agent skill:
  skills\d3dview\SKILL.md teaches coding agents to drive d3dview.exe / d3d-cli.exe.
  Copy or symlink the skills\d3dview folder into your agent's skills directory, e.g.
    %USERPROFILE%\.config\opencode\skills\d3dview
    %USERPROFILE%\.agents\skills\d3dview
  and the agent will load it when a Delft3D / NetCDF task matches.

MCP server (for agents):
  d3d-cli.exe mcp
  Built-in stdio Model Context Protocol server (tools, resources, prompts; see mcp.md).
  Example OpenCode config entry under "mcp": {"servers": {...}} in opencode.json:
    "d3dview": {
      "type": "local",
      "command": ["C:\\path\\to\\d3dview-0.1.0-windows-x86_64\\d3d-cli.exe", "mcp"],
      "protocol": "legacy"
    }
  Use the full path to the folder where you extracted this zip.

Requirements:
  - 64-bit Windows 10/11.
  - A Vulkan or DirectX 12 capable GPU driver for the GUI (d3dview.exe).
  - d3d-cli.exe works without a display; for software rendering use `--backend cpu`
    with a Vulkan software driver (Mesa lavapipe / SwiftShader) if no GPU is present.

Uninstall: simply delete this folder (user settings/logs live in %APPDATA%\d3dview\d3dview).
Source, Linux packages and docs: https://github.com/shriar/d3dview
EOT

rm -f "${DIST}/${NAME}.zip"
(cd "${DIST}" && zip -qr "${NAME}.zip" "${NAME}")
(cd "${DIST}" && sha256sum "${NAME}.zip" > "${NAME}.zip.sha256")
# Keep a standalone copy of the GUI exe for direct download (zip is the runnable bundle).
cp "${STAGE}/d3dview.exe" "${DIST}/d3dview.exe"
(cd "${DIST}" && sha256sum "d3dview.exe" > "d3dview.exe.sha256")
echo "[windows-package] wrote dist/${NAME}.zip"
ls -lh "${DIST}/${NAME}.zip" "${DIST}/${NAME}.zip.sha256" "${DIST}/d3dview.exe"
