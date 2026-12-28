#!/usr/bin/env bash
# Build and package Linux release artifacts for d3dview + d3d-cli (v0.1.0).
set -euo pipefail
cd "$(dirname "$0")/.."
VERSION="${1:-0.1.0}"
NAME="d3dview-${VERSION}-linux-x86_64"
DIST="dist"
STAGE="${DIST}/${NAME}"

echo "[package] cargo build --release (bins)"
cargo build --release --workspace --bins

rm -rf "${STAGE}" "${DIST}/${NAME}.tar.gz"
mkdir -p "${STAGE}/bin" "${STAGE}/share/doc/d3dview" "${STAGE}/share/doc/d3dview/examples" \
         "${STAGE}/share/applications" "${STAGE}/share/icons/hicolor/scalable/apps"

cp target/release/d3dview "${STAGE}/bin/d3dview"
cp target/release/d3d-cli "${STAGE}/bin/d3d-cli"
strip "${STAGE}/bin/d3dview" "${STAGE}/bin/d3d-cli" 2>/dev/null || true
cp README.md AGENTS.md LICENSE "${STAGE}/share/doc/d3dview/"
cp -r docs "${STAGE}/share/doc/d3dview/"
cp -r skills "${STAGE}/share/doc/d3dview/"
cp assets/d3dview.svg "${STAGE}/share/icons/hicolor/scalable/apps/d3dview.svg"
cp packaging/d3dview.desktop "${STAGE}/share/applications/d3dview.desktop"
cp scripts/install.sh "${STAGE}/install.sh"
chmod 0755 "${STAGE}/install.sh"
cp crates/d3d-cli/tests/fixtures/tiny_grid.nc "${STAGE}/share/doc/d3dview/examples/tiny_grid.nc"

cat > "${STAGE}/share/doc/d3dview/RUNTIME-DEPS.md" <<'EOT'
Runtime dependency on Linux: libnetcdf (netCDF-C 4.x, built with HDF5 for NETCDF4).
  Arch:   sudo pacman -S netcdf
  Debian: sudo apt-get install libnetcdf19   (or libnetcdf19t64 on newer releases)
Vulkan drivers are needed for GPU rendering; for headless/CPU use install Mesa lavapipe
  (Arch: vulkan-swrast, Debian/Ubuntu: mesa-vulkan-drivers) and pass --backend cpu.
d3dview also needs a Wayland or X11 session with a Vulkan or OpenGL driver.
Install everything into ~/.local (or --system for /usr/local):
  ./install.sh
  ./install.sh --prefix /some/prefix
  ./install.sh --uninstall

Quick headless smoke (requires Mesa lavapipe / vulkan-swrast):
  bin/d3d-cli --json --backend cpu render share/doc/d3dview/examples/tiny_grid.nc \
    -o /tmp/d3dview-tiny.png --width 320 --height 240 --colorbar
EOT

tar -C "${DIST}" -czf "${DIST}/${NAME}.tar.gz" "${NAME}"
(cd "${DIST}" && sha256sum "${NAME}.tar.gz" > "${NAME}.tar.gz.sha256")
echo "[package] wrote ${DIST}/${NAME}.tar.gz"
ls -lh "${DIST}/${NAME}.tar.gz" "${DIST}/${NAME}.tar.gz.sha256"
