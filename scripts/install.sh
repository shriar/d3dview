#!/usr/bin/env bash
# Linux installer for d3dview + d3d-cli.
#
# Works either from a source checkout (builds with Cargo) or from an extracted release
# tarball / --tarball archive (installs prebuilt binaries; no Rust toolchain needed).
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/.." && pwd)"
PREFIX="${D3DVIEW_PREFIX:-${HOME}/.local}"
TARBALL=""
DO_DESKTOP=1
DO_SKILL_LINKS=1
DO_UNINSTALL=0

usage() {
  cat <<'USAGE'
d3dview Linux installer

Usage: ./install.sh [options]

Options:
  --prefix DIR     Install prefix (default: ~/.local)
  --system         Install to /usr/local (uses sudo when needed)
  --tarball FILE   Install from a release tarball
                   (d3dview-<version>-linux-x86_64.tar.gz) instead of building source
  --no-desktop     Do not install the desktop entry/icon
  --no-skill-links Do not symlink the agent skill into existing user agent skill dirs
  --uninstall      Remove installed binaries, desktop entry, icon, docs and skill links
  -h, --help       Show this help

Source mode installs build prerequisites check → `cargo build --release --workspace --bins`.
Prebuilt tarball mode needs only the runtime library libnetcdf plus a Vulkan/OpenGL driver.

Installed files (default prefix ~/.local):
  bin/d3dview, bin/d3d-cli
  share/applications/d3dview.desktop
  share/icons/hicolor/scalable/apps/d3dview.svg
  share/doc/d3dview/ (README, docs, LICENSE, example grid)
  share/doc/d3dview/skills/d3dview/SKILL.md (agent skill; for a default ~/.local user
      install it is symlinked into existing ~/.config/opencode/skills, ~/.agents/skills
      and ~/.claude/skills directories; disable with --no-skill-links)
USAGE
}

while [[ $# -gt 0 ]]; do
  case "$1" in
    --prefix)
      [[ $# -ge 2 ]] || { echo "error: --prefix requires a directory" >&2; exit 2; }
      PREFIX="$2"; shift 2 ;;
    --prefix=*)
      PREFIX="${1#*=}"; shift ;;
    --system)
      PREFIX="/usr/local"; shift ;;
    --tarball)
      [[ $# -ge 2 ]] || { echo "error: --tarball requires a file" >&2; exit 2; }
      TARBALL="$2"; shift 2 ;;
    --tarball=*)
      TARBALL="${1#*=}"; shift ;;
    --no-desktop)
      DO_DESKTOP=0; shift ;;
    --no-skill-links)
      DO_SKILL_LINKS=0; shift ;;
    --uninstall)
      DO_UNINSTALL=1; shift ;;
    -h|--help)
      usage; exit 0 ;;
    *)
      echo "error: unknown option: $1" >&2
      echo "Run with --help for usage." >&2
      exit 2 ;;
  esac
done

# Resolve relative paths before changing directory or extracting.
if [[ -z "${PREFIX}" ]]; then
  echo "error: --prefix must not be empty" >&2
  exit 2
fi
if [[ -n "${TARBALL}" ]]; then
  if [[ ! -f "${TARBALL}" ]]; then
    echo "error: tarball not found: ${TARBALL}" >&2
    exit 1
  fi
  TARBALL="$(cd "$(dirname "${TARBALL}")" && pwd)/$(basename "${TARBALL}")"
fi
if [[ "${PREFIX}" != /* ]]; then
  PREFIX="$(pwd)/${PREFIX}"
fi
PREFIX="${PREFIX%/}"
if [[ -z "${PREFIX}" ]]; then PREFIX="/"; fi

BIN_DIR="${PREFIX}/bin"
APP_DIR="${PREFIX}/share/applications"
ICON_DIR="${PREFIX}/share/icons/hicolor/scalable/apps"
DOC_DIR="${PREFIX}/share/doc/d3dview"
SKILL_TARGET="${DOC_DIR}/skills/d3dview"

SUDO=""
if [[ "$(id -u)" -ne 0 ]]; then
  case "${PREFIX}" in
    /usr/*|/opt/*) SUDO="sudo" ;;
  esac
fi

run_install() {
  # shellcheck disable=SC2086
  ${SUDO} install "$@"
}
run_cmd() {
  # shellcheck disable=SC2086
  ${SUDO} "$@"
}

remove_skill_links() {
  if [[ "$(id -u)" -eq 0 ]]; then
    return 0
  fi
  local link dest
  for link in \
    "${HOME}/.config/opencode/skills/d3dview" \
    "${HOME}/.agents/skills/d3dview" \
    "${HOME}/.claude/skills/d3dview"; do
    if [[ -L "${link}" ]]; then
      dest="$(readlink "${link}" 2>/dev/null || true)"
      if [[ "${dest}" == "${SKILL_TARGET}" || "${dest}" == "${DOC_DIR}"/* ]]; then
        rm -f "${link}" 2>/dev/null || true
      fi
    fi
  done
}

install_skill_links() {
  if [[ "${DO_SKILL_LINKS}" -ne 1 || ! -f "${SKILL_TARGET}/SKILL.md" ]]; then
    return 0
  fi
  if [[ "$(id -u)" -eq 0 || "${PREFIX}" != "${HOME}/.local" ]]; then
    return 0
  fi
  local base link dest
  local -a bases=() linked=() skipped=()
  if [[ -d "${HOME}/.config/opencode" ]]; then bases+=("${HOME}/.config/opencode/skills"); fi
  if [[ -d "${HOME}/.agents" ]]; then bases+=("${HOME}/.agents/skills"); fi
  if [[ -d "${HOME}/.claude" ]]; then bases+=("${HOME}/.claude/skills"); fi
  for base in "${bases[@]}"; do
    mkdir -p "${base}" 2>/dev/null || continue
    link="${base}/d3dview"
    if [[ -L "${link}" ]]; then
      dest="$(readlink "${link}" 2>/dev/null || true)"
      if [[ "${dest}" == "${SKILL_TARGET}" || "${dest}" == "${DOC_DIR}"/* ]]; then
        if ln -sfn "${SKILL_TARGET}" "${link}"; then linked+=("${link}"); fi
      else
        skipped+=("${link}")
      fi
    elif [[ -e "${link}" ]]; then
      skipped+=("${link}")
    elif ln -s "${SKILL_TARGET}" "${link}"; then
      linked+=("${link}")
    fi
  done
  if [[ "${#linked[@]}" -gt 0 ]]; then
    echo "    skill links: ${linked[*]}"
  fi
  if [[ "${#skipped[@]}" -gt 0 ]]; then
    echo "    skill:   kept existing non-installer skill at ${skipped[*]}"
  fi
}

print_runtime_deps() {
  cat >&2 <<'DEPS'
Runtime dependencies:
  - netCDF-C 4.x (libnetcdf):
      Arch:         sudo pacman -S netcdf
      Debian/Ubuntu: sudo apt-get install -y libnetcdf19   (libnetcdf19t64 on newer releases)
      Fedora:       sudo dnf install -y netcdf
  - Vulkan or OpenGL driver for the GUI (Wayland or X11 session).
    For CPU-only headless CLI rendering install Mesa lavapipe:
      Arch: vulkan-swrast   Debian/Ubuntu: mesa-vulkan-drivers   Fedora: mesa-vulkan-drivers
DEPS
}

print_build_deps() {
  cat >&2 <<'DEPS'
Build prerequisites (need Rust 1.85+ / edition 2024, C toolchain, pkg-config, libnetcdf headers):
  Arch:          sudo pacman -S --needed base-devel pkgconf netcdf rust cargo
  Debian/Ubuntu: sudo apt-get update && sudo apt-get install -y build-essential pkg-config libnetcdf-dev
                 # install Rust 1.85+ via rustup if the distro cargo is too old:
                 # curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y
  Fedora:        sudo dnf install -y gcc gcc-c++ make pkgconf-pkg-config netcdf-devel cargo rust
                 # or install Rust 1.85+ via https://rustup.rs
Alternatively download a prebuilt release tarball and run:
  ./install.sh --tarball d3dview-<version>-linux-x86_64.tar.gz
  (no Rust toolchain needed)
DEPS
}

if [[ "${DO_UNINSTALL}" -eq 1 ]]; then
  echo "==> Uninstalling d3dview from ${PREFIX}"
  remove_skill_links
  run_cmd rm -f "${BIN_DIR}/d3dview" "${BIN_DIR}/d3d-cli"
  run_cmd rm -f "${APP_DIR}/d3dview.desktop" "${ICON_DIR}/d3dview.svg"
  run_cmd rm -rf "${DOC_DIR}"
  if command -v update-desktop-database >/dev/null 2>&1 && [[ -d "${APP_DIR}" ]]; then
    ${SUDO} update-desktop-database "${APP_DIR}" >/dev/null 2>&1 || true
  fi
  echo "Removed d3dview, d3d-cli, desktop entry, icon, docs and agent-skill links."
  echo "User configuration/data (e.g. ~/.config/d3dview, ~/.local/share/d3dview) were kept."
  exit 0
fi

WORK_TMP=""
DESKTOP_TMP=""
cleanup() {
  if [[ -n "${DESKTOP_TMP}" && -f "${DESKTOP_TMP}" ]]; then
    rm -f "${DESKTOP_TMP}"
  fi
  if [[ -n "${WORK_TMP}" && -d "${WORK_TMP}" ]]; then
    rm -rf "${WORK_TMP}"
  fi
}
trap cleanup EXIT

SOURCE_ROOT=""
if [[ -n "${TARBALL}" ]]; then
  echo "==> Extracting release tarball ${TARBALL}"
  WORK_TMP="$(mktemp -d "${TMPDIR:-/tmp}/d3dview-install-XXXXXX")"
  tar -C "${WORK_TMP}" -xzf "${TARBALL}"
  SOURCE_ROOT="$(find "${WORK_TMP}" -maxdepth 3 -type f -path '*/bin/d3dview' -printf '%h\n' | head -n1 | xargs -r dirname)"
  if [[ -z "${SOURCE_ROOT}" || ! -x "${SOURCE_ROOT}/bin/d3dview" ]]; then
    echo "error: tarball does not contain bin/d3dview: ${TARBALL}" >&2
    exit 1
  fi
elif [[ -x "${SCRIPT_DIR}/bin/d3dview" && -x "${SCRIPT_DIR}/bin/d3d-cli" ]]; then
  echo "==> Installing prebuilt package at ${SCRIPT_DIR}"
  SOURCE_ROOT="${SCRIPT_DIR}"
else
  echo "==> Building d3dview + d3d-cli from source (${REPO_ROOT})"
  if [[ ! -f "${REPO_ROOT}/Cargo.toml" ]]; then
    echo "error: neither a release package (bin/d3dview) nor a source checkout (Cargo.toml) found." >&2
    echo "Run from the repository or pass --tarball d3dview-<version>-linux-x86_64.tar.gz." >&2
    print_runtime_deps
    exit 1
  fi
  if ! command -v cargo >/dev/null 2>&1; then
    echo "error: cargo not found. Install Rust 1.85+ (https://rustup.rs) or use a release tarball." >&2
    print_build_deps
    exit 1
  fi
  echo "    $(cargo --version), $(rustc --version 2>/dev/null || echo 'rustc unknown')"
  if command -v pkg-config >/dev/null 2>&1 && ! pkg-config --exists netcdf 2>/dev/null; then
    echo "error: libnetcdf development package not found by pkg-config." >&2
    print_build_deps
    exit 1
  fi
  if ! (cd "${REPO_ROOT}" && cargo build --release --workspace --bins); then
    echo "error: cargo build failed." >&2
    print_build_deps
    exit 1
  fi
  SOURCE_ROOT="${REPO_ROOT}"
fi

D3DVIEW_SRC="${SOURCE_ROOT}/bin/d3dview"
CLI_SRC="${SOURCE_ROOT}/bin/d3d-cli"
if [[ -z "${TARBALL}" && -f "${SOURCE_ROOT}/target/release/d3dview" ]]; then
  D3DVIEW_SRC="${SOURCE_ROOT}/target/release/d3dview"
  CLI_SRC="${SOURCE_ROOT}/target/release/d3d-cli"
fi
if [[ ! -f "${D3DVIEW_SRC}" || ! -f "${CLI_SRC}" ]]; then
  echo "error: d3dview / d3d-cli binaries not found under ${SOURCE_ROOT}" >&2
  exit 1
fi

echo "==> Installing to ${PREFIX}"
run_install -d "${BIN_DIR}" "${PREFIX}/share"
run_install -m 0755 "${D3DVIEW_SRC}" "${BIN_DIR}/d3dview"
run_install -m 0755 "${CLI_SRC}" "${BIN_DIR}/d3d-cli"

if [[ "${DO_DESKTOP}" -eq 1 ]]; then
  ICON_SRC=""
  DESKTOP_SRC=""
  for cand in \
    "${SOURCE_ROOT}/share/icons/hicolor/scalable/apps/d3dview.svg" \
    "${SOURCE_ROOT}/assets/d3dview.svg" \
    "${REPO_ROOT}/assets/d3dview.svg"; do
    if [[ -f "${cand}" ]]; then ICON_SRC="${cand}"; break; fi
  done
  for cand in \
    "${SOURCE_ROOT}/share/applications/d3dview.desktop" \
    "${SOURCE_ROOT}/packaging/d3dview.desktop" \
    "${REPO_ROOT}/packaging/d3dview.desktop"; do
    if [[ -f "${cand}" ]]; then DESKTOP_SRC="${cand}"; break; fi
  done
  run_install -d "${APP_DIR}" "${ICON_DIR}"
  if [[ -n "${ICON_SRC}" ]]; then
    run_install -m 0644 "${ICON_SRC}" "${ICON_DIR}/d3dview.svg"
  fi
  if [[ -n "${DESKTOP_SRC}" ]]; then
    # Point launcher Exec/TryExec at the installed binary so custom prefixes work even when
    # the prefix bin dir is not on PATH.
    DESKTOP_TMP="$(mktemp "${TMPDIR:-/tmp}/d3dview-desktop-XXXXXX.desktop")"
    sed -e "s|^Exec=.*|Exec=${BIN_DIR}/d3dview %F|"         -e "s|^TryExec=.*|TryExec=${BIN_DIR}/d3dview|"         "${DESKTOP_SRC}" > "${DESKTOP_TMP}"
    run_install -m 0644 "${DESKTOP_TMP}" "${APP_DIR}/d3dview.desktop"
    rm -f "${DESKTOP_TMP}"
    DESKTOP_TMP=""
    if command -v update-desktop-database >/dev/null 2>&1; then
      ${SUDO} update-desktop-database "${APP_DIR}" >/dev/null 2>&1 || true
    fi
  fi
fi

# Install documentation when available.
DOC_SRC=""
for cand in "${SOURCE_ROOT}/share/doc/d3dview" "${REPO_ROOT}"; do
  if [[ -f "${cand}/README.md" ]]; then DOC_SRC="${cand}"; break; fi
done
if [[ -n "${DOC_SRC}" ]]; then
  run_install -d "${DOC_DIR}"
  run_install -m 0644 "${DOC_SRC}/README.md" "${DOC_DIR}/README.md"
  for extra in LICENSE AGENTS.md RUNTIME-DEPS.md; do
    if [[ -f "${DOC_SRC}/${extra}" ]]; then
      run_install -m 0644 "${DOC_SRC}/${extra}" "${DOC_DIR}/${extra}"
    fi
  done
  if [[ -d "${DOC_SRC}/docs" ]]; then
    run_cmd rm -rf "${DOC_DIR}/docs"
    run_cmd cp -r "${DOC_SRC}/docs" "${DOC_DIR}/docs"
  fi
  if [[ -d "${DOC_SRC}/examples" ]]; then
    run_install -d "${DOC_DIR}/examples"
    run_cmd cp -r "${DOC_SRC}/examples/." "${DOC_DIR}/examples/"
  elif [[ -d "${DOC_SRC}/share/doc/d3dview/examples" ]]; then
    run_install -d "${DOC_DIR}/examples"
    run_cmd cp -r "${DOC_SRC}/share/doc/d3dview/examples/." "${DOC_DIR}/examples/"
  elif [[ -f "${REPO_ROOT}/crates/d3d-cli/tests/fixtures/tiny_grid.nc" ]]; then
    run_install -d "${DOC_DIR}/examples"
    run_install -m 0644 "${REPO_ROOT}/crates/d3d-cli/tests/fixtures/tiny_grid.nc" "${DOC_DIR}/examples/tiny_grid.nc"
  fi
fi

# Install the agent skill folder when available (release package or source checkout).
SKILL_SRC=""
for cand in \
  "${SOURCE_ROOT}/share/doc/d3dview/skills/d3dview" \
  "${SOURCE_ROOT}/skills/d3dview" \
  "${REPO_ROOT}/skills/d3dview"; do
  if [[ -f "${cand}/SKILL.md" ]]; then SKILL_SRC="${cand}"; break; fi
done
if [[ -n "${SKILL_SRC}" ]]; then
  run_cmd rm -rf "${SKILL_TARGET}"
  run_install -d "${SKILL_TARGET}"
  run_cmd cp -r "${SKILL_SRC}/." "${SKILL_TARGET}/"
  run_cmd chmod -R a+rX "${DOC_DIR}/skills"
fi

echo "==> Installed:"
"${BIN_DIR}/d3dview" --version || true
"${BIN_DIR}/d3d-cli" --version || true
echo "    binary:  ${BIN_DIR}/d3dview"
echo "    CLI:     ${BIN_DIR}/d3d-cli"
if [[ "${DO_DESKTOP}" -eq 1 ]]; then
  echo "    launcher: ${APP_DIR}/d3dview.desktop (app menu entry 'd3dview')"
fi
if [[ -f "${SKILL_TARGET}/SKILL.md" ]]; then
  echo "    skill:   ${SKILL_TARGET}/SKILL.md"
  if [[ "${PREFIX}" != "${HOME}/.local" ]] && [[ "$(id -u)" -ne 0 ]]; then
    echo "             copy or symlink that folder into your agent's skills directory to enable it"
  fi
  install_skill_links
fi

if [[ ":${PATH}:" != *":${BIN_DIR}:"* ]]; then
  echo
  echo "Note: ${BIN_DIR} is not on your PATH."
  echo "Add this line to your shell profile (~/.bashrc / ~/.zshrc / ~/.config/fish/config.fish):"
  echo "  export PATH=\"${BIN_DIR}:\$PATH\""
  echo "or run ${BIN_DIR}/d3dview directly."
fi
print_runtime_deps >/dev/null
echo
echo "Done. Run 'd3dview --help' or open 'd3dview' from your app launcher."
echo "Uninstall later with: $0 --prefix ${PREFIX} --uninstall"
