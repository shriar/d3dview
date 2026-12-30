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

WORK="$(mktemp -d "${TMPDIR:-/tmp}/d3d-clean-XXXXXX")"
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
test -f "${PKG}/share/doc/d3dview/skills/d3dview/SKILL.md" || { echo "missing agent skill in tarball" >&2; exit 1; }
grep -q "^name: d3dview$" "${PKG}/share/doc/d3dview/skills/d3dview/SKILL.md" || { echo "invalid skill frontmatter" >&2; exit 1; }
test -f "${PKG}/share/doc/d3dview/docs/mcp.md" || { echo "missing MCP docs in tarball" >&2; exit 1; }

echo "-- ldd (d3d-cli)"
ldd "${CLI}" || true
echo "-- ldd (d3dview)"
ldd "${GUI}" || true

echo "-- tarball checksum + installer into isolated prefix"
if [[ -f "${TARBALL}.sha256" ]]; then
  (cd "$(dirname "${TARBALL}")" && sha256sum -c "$(basename "${TARBALL}.sha256")") || { echo "checksum failed" >&2; exit 1; }
fi
test -x "${PKG}/install.sh" || { echo "missing install.sh in tarball" >&2; exit 1; }
INSTALL_PREFIX="${WORK}/prefix"
bash "${PKG}/install.sh" --prefix "${INSTALL_PREFIX}" --tarball "${TARBALL}" >/dev/null
test -x "${INSTALL_PREFIX}/bin/d3dview" || { echo "installer missing d3dview" >&2; exit 1; }
test -x "${INSTALL_PREFIX}/bin/d3d-cli" || { echo "installer missing d3d-cli" >&2; exit 1; }
test -f "${INSTALL_PREFIX}/share/applications/d3dview.desktop" || { echo "installer missing desktop entry" >&2; exit 1; }
test -f "${INSTALL_PREFIX}/share/icons/hicolor/scalable/apps/d3dview.svg" || { echo "installer missing icon" >&2; exit 1; }
test -f "${INSTALL_PREFIX}/share/doc/d3dview/README.md" || { echo "installer missing docs" >&2; exit 1; }
test -f "${INSTALL_PREFIX}/share/doc/d3dview/examples/tiny_grid.nc" || { echo "installer missing examples/tiny_grid.nc" >&2; exit 1; }
test -f "${INSTALL_PREFIX}/share/doc/d3dview/AGENTS.md" || { echo "installer missing AGENTS.md doc" >&2; exit 1; }
test -f "${INSTALL_PREFIX}/share/doc/d3dview/skills/d3dview/SKILL.md" || { echo "installer missing agent skill" >&2; exit 1; }
test -f "${INSTALL_PREFIX}/share/doc/d3dview/docs/mcp.md" || { echo "installer missing MCP docs" >&2; exit 1; }
grep -q "^Exec=${INSTALL_PREFIX}/bin/d3dview %F$" "${INSTALL_PREFIX}/share/applications/d3dview.desktop" || { echo "desktop Exec not rewritten" >&2; exit 1; }
grep -q "^TryExec=${INSTALL_PREFIX}/bin/d3dview$" "${INSTALL_PREFIX}/share/applications/d3dview.desktop" || { echo "desktop TryExec not rewritten" >&2; exit 1; }
"${INSTALL_PREFIX}/bin/d3d-cli" --version
bash "${PKG}/install.sh" --prefix "${INSTALL_PREFIX}" --uninstall >/dev/null
test ! -e "${INSTALL_PREFIX}/bin/d3dview" || { echo "uninstall left d3dview" >&2; exit 1; }
test ! -e "${INSTALL_PREFIX}/bin/d3d-cli" || { echo "uninstall left d3d-cli" >&2; exit 1; }
test ! -e "${INSTALL_PREFIX}/share/applications/d3dview.desktop" || { echo "uninstall left desktop entry" >&2; exit 1; }
test ! -e "${INSTALL_PREFIX}/share/icons/hicolor/scalable/apps/d3dview.svg" || { echo "uninstall left icon" >&2; exit 1; }
test ! -e "${INSTALL_PREFIX}/share/doc/d3dview" || { echo "uninstall left docs" >&2; exit 1; }
# Also verify the documented extracted-package installer path (no --tarball).
INSTALL_PREFIX2="${WORK}/prefix2"
bash "${PKG}/install.sh" --prefix "${INSTALL_PREFIX2}" >/dev/null
test -x "${INSTALL_PREFIX2}/bin/d3dview" || { echo "prebuilt installer missing d3dview" >&2; exit 1; }
test -f "${INSTALL_PREFIX2}/share/doc/d3dview/examples/tiny_grid.nc" || { echo "prebuilt installer missing examples" >&2; exit 1; }
bash "${PKG}/install.sh" --prefix "${INSTALL_PREFIX2}" --uninstall >/dev/null
echo "installer + checksum + uninstall ok"

echo "-- default user install auto-links agent skill"
SKILL_HOME="${WORK}/skill_home"
mkdir -p "${SKILL_HOME}/.config/opencode" "${SKILL_HOME}/.agents" "${SKILL_HOME}/.claude"
HOME="${SKILL_HOME}" bash "${PKG}/install.sh" --tarball "${TARBALL}" >/dev/null
test -f "${SKILL_HOME}/.local/share/doc/d3dview/skills/d3dview/SKILL.md" || { echo "default install missing skill" >&2; exit 1; }
for base in ".config/opencode/skills" ".agents/skills" ".claude/skills"; do
  test -L "${SKILL_HOME}/${base}/d3dview" || { echo "missing skill link ${base}/d3dview" >&2; exit 1; }
  test -f "${SKILL_HOME}/${base}/d3dview/SKILL.md" || { echo "broken skill link ${base}/d3dview" >&2; exit 1; }
done
HOME="${SKILL_HOME}" bash "${PKG}/install.sh" --tarball "${TARBALL}" --uninstall >/dev/null
for base in ".config/opencode/skills" ".agents/skills" ".claude/skills"; do
  test ! -L "${SKILL_HOME}/${base}/d3dview" || { echo "uninstall left skill link ${base}/d3dview" >&2; exit 1; }
done
test ! -e "${SKILL_HOME}/.local/share/doc/d3dview/skills/d3dview" || { echo "uninstall left installed skill" >&2; exit 1; }
# --no-skill-links leaves existing skill dirs untouched
SKILL_HOME2="${WORK}/skill_home_nolink"
mkdir -p "${SKILL_HOME2}/.config/opencode"
HOME="${SKILL_HOME2}" bash "${PKG}/install.sh" --tarball "${TARBALL}" --no-skill-links >/dev/null
test -f "${SKILL_HOME2}/.local/share/doc/d3dview/skills/d3dview/SKILL.md" || { echo "no-link install missing skill" >&2; exit 1; }
test ! -L "${SKILL_HOME2}/.config/opencode/skills/d3dview" || { echo "--no-skill-links still created a link" >&2; exit 1; }
HOME="${SKILL_HOME2}" bash "${PKG}/install.sh" --tarball "${TARBALL}" --uninstall >/dev/null
# An existing user-owned skill directory is never overwritten or removed by install/uninstall.
SKILL_HOME3="${WORK}/skill_home_existing"
mkdir -p "${SKILL_HOME3}/.config/opencode/skills/d3dview"
echo "custom user skill" > "${SKILL_HOME3}/.config/opencode/skills/d3dview/SKILL.md"
HOME="${SKILL_HOME3}" bash "${PKG}/install.sh" --tarball "${TARBALL}" >/dev/null
test ! -L "${SKILL_HOME3}/.config/opencode/skills/d3dview" || { echo "installer replaced existing user skill with symlink" >&2; exit 1; }
grep -q "^custom user skill$" "${SKILL_HOME3}/.config/opencode/skills/d3dview/SKILL.md" || { echo "installer overwrote existing user skill" >&2; exit 1; }
HOME="${SKILL_HOME3}" bash "${PKG}/install.sh" --tarball "${TARBALL}" --uninstall >/dev/null
grep -q "^custom user skill$" "${SKILL_HOME3}/.config/opencode/skills/d3dview/SKILL.md" || { echo "uninstaller removed existing user skill" >&2; exit 1; }
echo "agent skill install/link/uninstall ok"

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
"${CLI_ENV[@]}" "${CLI}" --json self-check | python3 -c "import sys,json; d=json.load(sys.stdin); assert d['ok'], d; print('self-check ok, netcdf:', d.get('netcdf_c_linked'))"

echo "-- headless inspect"
"${CLI_ENV[@]}" "${CLI}" --json --no-timing inspect "${TINY}" \
  | python3 -c "import sys,json; d=json.load(sys.stdin); assert d['ok'] and d['counts']['faces']==4, d; print('inspect ok:', d['counts'])"

echo "-- ASCII XYZ point file inspect"
cat > "${WORK}/out/tiny.xyz" <<'EOF'
x y z
# tiny bathymetry grid
0 0 10
1 0 20
0 1 30
1 1 40
0.5 0.5 25
EOF
"${CLI_ENV[@]}" "${CLI}" --json --no-timing inspect "${WORK}/out/tiny.xyz" \
  | python3 -c "import sys,json; d=json.load(sys.stdin); assert d['ok'] and d['container']=='XYZ' and d['geometry']=='points' and d['xyz']['points']==5 and d['counts']=={'points': 5}, d; print('xyz inspect ok:', d['counts'])"

echo "-- ASCII XYZ point render (CPU)"
"${CLI_ENV[@]}" "${CLI}" --json --no-timing --backend cpu render "${WORK}/out/tiny.xyz" \
  -o "${WORK}/out/tiny_xyz.png" --width 320 --height 240 --colorbar > "${WORK}/out/xyz_render.json"
python3 - "${WORK}/out" <<'PY'
import json, sys, pathlib
out = pathlib.Path(sys.argv[1])
r = json.loads((out / "xyz_render.json").read_text())
assert r["ok"] and r["geometry"] == "points" and r["stats"]["points_submitted"] == 5, r
assert (out / "tiny_xyz.png").read_bytes()[:8] == b"\x89PNG\r\n\x1a\n"
print("xyz render ok:", r["points"], "points, hash:", r["pixel_hash"])
PY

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

echo "-- MCP stdio server (headless)"
printf '%s\n' \
  '{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-06-18","capabilities":{},"clientInfo":{"name":"clean-env","version":"1"}}}' \
  | "${CLI_ENV[@]}" "${CLI}" mcp | python3 -c "import sys,json; d=json.loads(sys.stdin.readline()); assert d['result']['serverInfo']['name']=='d3dview' and d['result']['protocolVersion']=='2025-06-18', d; print('mcp initialize ok:', d['result']['serverInfo'])"
python3 - "${CLI}" "${TINY}" <<'PY'
import json, os, subprocess, sys

cli, tiny = sys.argv[1], sys.argv[2]
env = dict(os.environ)
for key in ("DISPLAY", "WAYLAND_DISPLAY"):
    env.pop(key, None)
p = subprocess.Popen(
    [cli, "mcp"], stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL, text=True, env=env
)
def call(mid, method, params=None):
    msg = {"jsonrpc": "2.0", "id": mid, "method": method}
    if params is not None:
        msg["params"] = params
    p.stdin.write(json.dumps(msg) + "\n")
    p.stdin.flush()
    return json.loads(p.stdout.readline())

assert call(1, "initialize", {"protocolVersion": "2025-06-18"})["result"]["serverInfo"]["name"] == "d3dview"
p.stdin.write(json.dumps({"jsonrpc": "2.0", "method": "notifications/initialized"}) + "\n")
tools = call(2, "tools/list")["result"]["tools"]
assert any(t["name"] == "inspect" for t in tools) and any(t["name"] == "render" for t in tools), tools
res = call(3, "tools/call", {"name": "inspect", "arguments": {"file": tiny}})
assert res["result"]["isError"] is False, res
out = json.loads(res["result"]["content"][0]["text"])
assert out["ok"] and out["counts"]["faces"] == 4, out
err = call(4, "tools/call", {"name": "inspect", "arguments": {"file": "/tmp/does-not-exist.nc"}})
assert err["result"]["isError"] is True, err
p.stdin.close()
assert p.wait(timeout=10) == 0
print("mcp tools/errors ok:", len(tools), "tools")
PY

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

  echo "-- full-window GUI screenshot (--screenshot)"
  SHOT_ENV=(env -i "HOME=${WORK}/home" "PATH=/usr/bin:/bin" "XDG_CONFIG_HOME=${WORK}/cfg"
    "XDG_DATA_HOME=${WORK}/data")
  if [[ -n "${WAYLAND_DISPLAY:-}" && -n "${XDG_RUNTIME_DIR:-}" ]]; then
    SHOT_ENV+=("XDG_RUNTIME_DIR=${XDG_RUNTIME_DIR}" "WAYLAND_DISPLAY=${WAYLAND_DISPLAY}")
  fi
  if [[ -n "${DISPLAY:-}" ]]; then
    SHOT_ENV+=("DISPLAY=${DISPLAY}")
  fi
  SHOT_JSON="${WORK}/out/gui_shot.json"
  SHOT_PNG="${WORK}/out/gui_shot.png"
  if timeout 30s "${SHOT_ENV[@]}" "${GUI}" --screenshot "${SHOT_PNG}" \
      --window-size 960x640 --screenshot-delay 0.3 --screenshot-timeout 20 \
      --backend cpu "${TINY}" >"${SHOT_JSON}" 2>"${WORK}/out/gui_shot.err"; then
    python3 - "${SHOT_JSON}" "${SHOT_PNG}" <<'PY'
import json, pathlib, struct, sys
data = json.loads(pathlib.Path(sys.argv[1]).read_text())
assert data["ok"] and data["command"] == "screenshot", data
png = pathlib.Path(sys.argv[2]).read_bytes()
assert png[:8] == b"\x89PNG\r\n\x1a\n", "not a PNG"
w, h = struct.unpack(">II", png[16:24])
assert (w, h) == (data["width"], data["height"]), (w, h, data)
assert len(png) == data["png_bytes"], (len(png), data["png_bytes"])
assert len(data["pixel_hash"]) == 16, data["pixel_hash"]
print(f"screenshot ok: {w}x{h} {data['png_bytes']} bytes hash {data['pixel_hash']}")
PY
  else
    echo "GUI screenshot failed:" >&2; cat "${SHOT_JSON}" "${WORK}/out/gui_shot.err" >&2; exit 1
  fi
else
  echo "-- GUI smoke skipped (no display in clean env)"
fi

echo "PASS: clean-env test ${NAME}"
