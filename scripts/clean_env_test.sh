#!/usr/bin/env bash
# M6 clean-environment acceptance test: extract the release tarball into a temp dir and run
# both binaries with a minimal environment (no Cargo/dev tools in PATH, fresh profile).
# Usage: scripts/clean_env_test.sh [dist/d3dview-0.1.0-linux-x86_64.tar.gz]
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
TARBALL="${1:-${ROOT}/dist/d3dview-0.1.0-linux-x86_64.tar.gz}"
if [[ ! -f "${TARBALL}" ]]; then
  echo "missing tarball: ${TARBALL}" >&2
  exit 1
fi

WORK="$(mktemp -d /tmp/d3d-clean-XXXXXX)"
trap 'rm -rf "${WORK}"' EXIT
tar -C "${WORK}" -xzf "${TARBALL}"
NAME="$(basename "${TARBALL}" .tar.gz)"
PKG="${WORK}/${NAME}"
GUI="${PKG}/bin/d3dview"
CLI="${PKG}/bin/d3d-cli"
TINY="${PKG}/share/doc/d3dview/examples/tiny_grid.nc"

echo "== clean-env test: ${PKG}"
test -x "${GUI}" || { echo "missing GUI binary" >&2; exit 1; }
test -x "${CLI}" || { echo "missing CLI binary" >&2; exit 1; }
test -f "${TINY}" || { echo "missing tiny fixture" >&2; exit 1; }
test -f "${PKG}/share/applications/d3dview.desktop" || { echo "missing desktop entry" >&2; exit 1; }
test -f "${PKG}/share/icons/hicolor/scalable/apps/d3dview.svg" || { echo "missing icon" >&2; exit 1; }
test -f "${PKG}/share/doc/d3dview/README.md" || { echo "missing README" >&2; exit 1; }

echo "-- ldd (d3d-cli)"
ldd "${CLI}" || true
echo "-- ldd (d3dview)"
ldd "${GUI}" || true

mkdir -p "${WORK}/home" "${WORK}/cfg" "${WORK}/data" "${WORK}/out" "${WORK}/run"
chmod 700 "${WORK}/run"
# CLI checks run with a truly headless minimal environment (no display, no Cargo in PATH).
CLI_ENV=(env -i "HOME=${WORK}/home" "PATH=/usr/bin:/bin" "XDG_CONFIG_HOME=${WORK}/cfg"
  "XDG_DATA_HOME=${WORK}/data" "XDG_RUNTIME_DIR=${WORK}/run" "DISPLAY=" "WAYLAND_DISPLAY=")

echo "-- clean environment check: no cargo/dev tools on PATH"
if "${CLI_ENV[@]}" sh -c 'command -v cargo >/dev/null 2>&1'; then
  echo "unexpected: cargo visible in clean PATH" >&2; exit 1
fi

echo "-- version / help"
"${CLI_ENV[@]}" "${CLI}" --version
"${CLI_ENV[@]}" "${CLI}" --help >/dev/null
"${CLI_ENV[@]}" "${CLI}" --json self-check | python3 -c "import sys,json; d=json.load(sys.stdin); assert d['ok'], d; print('self-check ok, netcdf:', d.get('netcdf'))"

echo "-- headless inspect"
"${CLI_ENV[@]}" "${CLI}" --json --no-timing inspect "${TINY}" \
  | python3 -c "import sys,json; d=json.load(sys.stdin); assert d['ok'] and d['counts']['faces']==4, d; print('inspect ok:', d['counts'])"

echo "-- headless CPU render (no display)"
"${CLI_ENV[@]}" "${CLI}" --json --no-timing --backend cpu render "${TINY}" \
  -o "${WORK}/out/tiny1.png" --width 320 --height 240 --colorbar > "${WORK}/out/r1.json"
"${CLI_ENV[@]}" "${CLI}" --json --no-timing --backend cpu render "${TINY}" \
  -o "${WORK}/out/tiny2.png" --width 320 --height 240 --colorbar > "${WORK}/out/r2.json"
python3 - "${WORK}/out" <<'PY'
import json, sys, pathlib
out = pathlib.Path(sys.argv[1])
a = json.loads((out / "r1.json").read_text())
b = json.loads((out / "r2.json").read_text())
assert a["ok"] and b["ok"], (a, b)
assert a["pixel_hash"] == b["pixel_hash"], (a["pixel_hash"], b["pixel_hash"])
assert (out / "tiny1.png").read_bytes() == (out / "tiny2.png").read_bytes()
print("render deterministic:", a["pixel_hash"], "adapter:", a["adapter"]["name"])
PY

echo "-- workspace create → render round-trip"
"${CLI_ENV[@]}" "${CLI}" --json workspace create "${WORK}/out/demo.d3dv.json" >/dev/null
"${CLI_ENV[@]}" "${CLI}" --json workspace add-layer "${WORK}/out/demo.d3dv.json" \
  --id bathy --name Bathymetry --source "${TINY}" --kind mesh_fill --scalar z >/dev/null
"${CLI_ENV[@]}" "${CLI}" --json workspace set-style "${WORK}/out/demo.d3dv.json" \
  --id bathy --colormap viridis --stretch symlog >/dev/null
"${CLI_ENV[@]}" "${CLI}" --json --no-timing --backend cpu render "${WORK}/out/demo.d3dv.json" \
  -o "${WORK}/out/ws.png" --width 320 --height 240 > "${WORK}/out/ws.json"
python3 -c "import json; d=json.load(open('${WORK}/out/ws.json')); assert d['ok'] and d['scalar']['colormap']=='viridis', d; print('workspace render ok')"

echo "-- batch"
cat > "${WORK}/out/batch.json" <<EOF
{"ops":[{"op":"inspect","file":"${TINY}"},{"op":"query","file":"${TINY}","lon":0.5,"lat":0.5}]}
EOF
"${CLI_ENV[@]}" "${CLI}" --json batch "${WORK}/out/batch.json" \
  | python3 -c "import sys,json; d=json.load(sys.stdin); assert isinstance(d,list) and d[0]['ok'], d; print('batch ok:', len(d), 'ops')"

if [[ (-n "${WAYLAND_DISPLAY:-}" && -n "${XDG_RUNTIME_DIR:-}") || -n "${DISPLAY:-}" ]]; then
  echo "-- GUI smoke (display available) + --version/--help"
  GUI_ENV=(env -i "HOME=${WORK}/home" "PATH=/usr/bin:/bin" "XDG_CONFIG_HOME=${WORK}/cfg"
    "XDG_DATA_HOME=${WORK}/data" "D3D_SMOKE_SECS=2")
  if [[ -n "${WAYLAND_DISPLAY:-}" && -n "${XDG_RUNTIME_DIR:-}" ]]; then
    GUI_ENV+=("XDG_RUNTIME_DIR=${XDG_RUNTIME_DIR}" "WAYLAND_DISPLAY=${WAYLAND_DISPLAY}")
  fi
  if [[ -n "${DISPLAY:-}" ]]; then
    GUI_ENV+=("DISPLAY=${DISPLAY}")
  fi
  "${GUI_ENV[@]}" "${GUI}" --version | grep -q "^d3dview "
  "${GUI_ENV[@]}" "${GUI}" --help >/dev/null
  GUI_LOG="${WORK}/out/gui_smoke.log"
  if timeout 20s "${GUI_ENV[@]}" "${GUI}" "${TINY}" >"${GUI_LOG}" 2>&1; then
    grep -E "^smoke:" "${GUI_LOG}"
    grep -q "^smoke:" "${GUI_LOG}" || { echo "GUI smoke exited without smoke line" >&2; exit 1; }
  else
    echo "GUI smoke failed:" >&2; cat "${GUI_LOG}" >&2; exit 1
  fi
else
  echo "-- GUI smoke skipped (no display in clean env)"
fi

echo "PASS: clean-env test ${NAME}"
