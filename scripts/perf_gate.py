#!/usr/bin/env python3
"""M5 speed/smoothness gate runner (task115).

Builds release binaries (unless --no-build), then measures:
  - headless `d3d-cli` timings (inspect/stats/query/render; GPU + `--backend cpu`) and RSS
  - GUI cold start, 99 MB load timing (read/tiles/upload/first frame), idle CPU + renders
  - scripted GUI bench scenarios at 1440p on GTX 1650 and Intel UHD 630

Writes a markdown report (default docs/m5_gate.md) and exits non-zero if a hard gate fails.
Pass `--quick` to skip the longer GUI bench matrix / CPU renders.
"""
from __future__ import annotations

import argparse
import datetime as _dt
import json
import os
import re
import shutil
import signal
import subprocess
import sys
import tempfile
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
TINY = ROOT / "crates/d3d-cli/tests/fixtures/tiny_grid.nc"
THESIS = Path(
    os.environ.get(
        "D3D_THESIS_DATA",
        "/mnt/Job/Extra/002 - Research - focus/003 - MSc_Thesis",
    )
)
GRIDS = {
    "test_water": THESIS / "023 - Grid/test_grid_output/test_water_grid_net.nc",
    "v4": THESIS / "013 - Grid_auto_builder/Whole_BoB_v4_grid_output/Whole_BoB_v4_net.nc",
    "v5": THESIS / "013 - Grid_auto_builder/Whole_BoB_v5_grid_output/Whole_BoB_v5_net.nc",
}
PLI_V4 = THESIS / "013 - Grid_auto_builder/Whole_BoB_v4_grid_output/Whole_BoB_v4.pli"


def base_env(extra: dict[str, str] | None = None) -> dict[str, str]:
    env = dict(os.environ)
    env.pop("D3D_ADAPTER", None)
    for k in ("D3D_SMOKE_SECS", "D3D_BENCH_FRAMES", "D3D_BENCH_SCENARIO", "D3D_BENCH_SIZE", "D3D_BENCH_SECOND"):
        env.pop(k, None)
    if extra:
        env.update(extra)
    return env


def run_measured(
    cmd: list[str], env: dict[str, str] | None = None, timeout: float = 300.0
) -> dict:
    """Run a command capturing stdout/stderr and per-child max RSS via wait4."""
    out_f = tempfile.TemporaryFile()
    err_f = tempfile.TemporaryFile()
    t0 = time.perf_counter()
    proc = subprocess.Popen(
        cmd,
        cwd=ROOT,
        env=env or base_env(),
        stdout=out_f,
        stderr=err_f,
        start_new_session=True,
    )
    timed_out = False
    try:
        # poll for timeout
        deadline = t0 + timeout
        while True:
            pid, status, ru = os.wait4(proc.pid, os.WNOHANG)
            if pid != 0:
                break
            if time.perf_counter() > deadline:
                timed_out = True
                try:
                    os.killpg(proc.pid, signal.SIGKILL)
                except ProcessLookupError:
                    pass
                _, status, ru = os.wait4(proc.pid, 0)
                break
            time.sleep(0.005)
        rc = os.waitstatus_to_exitcode(status)
    except Exception:
        proc.kill()
        raise
    wall = time.perf_counter() - t0
    proc.returncode = rc
    out_f.seek(0)
    err_f.seek(0)
    out = out_f.read().decode("utf-8", "replace")
    err = err_f.read().decode("utf-8", "replace")
    out_f.close()
    err_f.close()
    return {
        "rc": rc,
        "out": out,
        "err": err,
        "wall_ms": wall * 1000.0,
        "rss_mb": ru.ru_maxrss / 1024.0,
        "timeout": timed_out,
    }


def run_text(cmd: list[str], env: dict[str, str] | None = None, timeout: float = 300.0) -> dict:
    t0 = time.perf_counter()
    p = subprocess.run(
        cmd, cwd=ROOT, env=env or base_env(), text=True, capture_output=True, timeout=timeout
    )
    return {
        "rc": p.returncode,
        "out": p.stdout,
        "err": p.stderr,
        "wall_ms": (time.perf_counter() - t0) * 1000.0,
    }


def parse_bench(err: str) -> dict | None:
    line = next((l for l in err.splitlines() if l.startswith("bench:")), None)
    if not line:
        return None
    d: dict[str, object] = {"raw": line}
    # key=value tokens; adapter quoted with spaces
    m = re.search(r'adapter="([^"]*)"', line)
    if m:
        d["adapter"] = m.group(1)
    for k, v in re.findall(r"(\w+)=([^\s\"]+)", line):
        if k in ("adapter",):
            continue
        try:
            d[k] = int(v) if re.fullmatch(r"-?\d+", v) else float(v)
        except ValueError:
            d[k] = v
    return d


def parse_load_timing(err: str) -> dict | None:
    line = next((l for l in err.splitlines() if l.startswith("load_timing:")), None)
    if not line:
        return None
    d: dict[str, object] = {"raw": line}
    for k, v in re.findall(r"(\w+)=([^\s]+)", line):
        try:
            d[k] = int(v) if re.fullmatch(r"-?\d+", v) else float(v)
        except ValueError:
            d[k] = v
    return d


def median(xs: list[float]) -> float:
    xs = sorted(xs)
    return xs[len(xs) // 2] if xs else float("nan")


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--no-build", action="store_true")
    ap.add_argument("--quick", action="store_true", help="skip GUI bench matrix + CPU renders")
    ap.add_argument("--out", default=str(ROOT / "docs/m5_gate.md"))
    ap.add_argument("--frames", type=int, default=120)
    ap.add_argument("--size", default="2560x1440")
    ap.add_argument("--skip-intel", action="store_true")
    args = ap.parse_args()

    rows: list[str] = []
    failures: list[str] = []
    notes: list[str] = []

    if not args.no_build:
        rb = run_text(["cargo", "build", "--release", "--workspace", "--bins", "--examples"], timeout=900)
        if rb["rc"] != 0:
            print("release build failed:\n" + rb["err"][-2000:], file=sys.stderr)
            return 1
    cli = ROOT / "target/release/d3d-cli"
    gui = ROOT / "target/release/d3dview"
    for b in (cli, gui):
        if not b.exists():
            print(f"missing binary {b}", file=sys.stderr)
            return 1

    def section(title: str) -> None:
        rows.append("")
        rows.append(f"## {title}")
        rows.append("")

    def table(header: list[str], body: list[list[str]]) -> None:
        rows.append("| " + " | ".join(header) + " |")
        rows.append("|" + "|".join(["---"] * len(header)) + "|")
        for r in body:
            rows.append("| " + " | ".join(str(c) for c in r) + " |")

    tmp = Path(tempfile.mkdtemp(prefix="d3d-m5-"))
    try:
        # ------------------------------------------------------------------ CLI tiny no-display
        section("Headless CLI — tiny fixture (`--backend cpu`, no display)")
        env_nd = base_env({"DISPLAY": "", "WAYLAND_DISPLAY": ""})
        out_png = tmp / "tiny.png"
        runs = [
            run_measured(
                [
                    str(cli), "--json", "--no-timing", "--backend", "cpu", "render", str(TINY),
                    "-o", str(out_png), "--width", "320", "--height", "240", "--colorbar",
                ],
                env=env_nd,
                timeout=120,
            )
            for _ in range(2)
        ]
        hashes = []
        for r in runs:
            d = json.loads(r["out"]) if r["out"].strip().startswith("{") else {}
            hashes.append(d.get("pixel_hash"))
            if r["rc"] != 0 or not d.get("ok"):
                failures.append(f"CLI cpu tiny render failed rc={r['rc']} err={r['err'][:200]}")
        if hashes[0] != hashes[1]:
            failures.append(f"CLI CPU render not deterministic across runs: {hashes}")
        d0 = json.loads(runs[0]["out"]) if runs[0]["out"].strip().startswith("{") else {}
        table(
            ["Measurement", "Result"],
            [
                ["exit / ok", f"`{runs[0]['rc']}` / `{d0.get('ok')}`"],
                ["wall (median of 2)", f"{median([r['wall_ms'] for r in runs]):.0f} ms"],
                ["pixel hash (2 runs equal?)", f"`{hashes[0]}` / `{hashes[0] == hashes[1]}`"],
                ["adapter", f"{d0.get('adapter', {}).get('name')} [{d0.get('adapter', {}).get('device_type')}]"],
                ["PNG bytes", d0.get("png_bytes")],
                ["RSS", f"{runs[0]['rss_mb']:.0f} MB"],
            ],
        )

        # ------------------------------------------------------------------ CLI real grids
        section("Headless CLI — real grids (median of 3; RSS per run)")
        body = []
        for name in ("test_water", "v4", "v5"):
            grid = GRIDS[name]
            if not grid.exists():
                notes.append(f"`{grid}` missing — skipped {name}")
                continue
            # inspect (metadata only)
            ts, rss = [], []
            for _ in range(3):
                r = run_measured([str(cli), "--json", "--no-timing", "inspect", str(grid)], timeout=120)
                ts.append(r["wall_ms"])
                rss.append(r["rss_mb"])
                if r["rc"] != 0:
                    failures.append(f"inspect {name} failed rc={r['rc']}")
            di = json.loads(r["out"]) if r["out"].strip().startswith("{") else {}
            body.append([
                f"{name} inspect", f"{grid.stat().st_size / 1e6:.1f} MB",
                f"{median(ts):.0f} ms", f"{max(rss):.0f} MB",
                f"counts={di.get('counts', {})}",
            ])
            # stats z
            ts, rss, ds = [], [], {}
            for _ in range(3):
                r = run_measured([str(cli), "--json", "--no-timing", "stats", str(grid), "--var", "z"], timeout=180)
                ts.append(r["wall_ms"])
                rss.append(r["rss_mb"])
                if r["rc"] != 0:
                    failures.append(f"stats {name} failed rc={r['rc']}: {r['out'][:200]}")
            ds = json.loads(r["out"]) if r["out"].strip().startswith("{") else {}
            body.append([
                f"{name} stats --var z", f"{grid.stat().st_size / 1e6:.1f} MB",
                f"{median(ts):.0f} ms", f"{max(rss):.0f} MB",
                f"n={ds.get('stats', {}).get('count') or ds.get('count')}",
            ])
            # query point (only test_water/v4 have lon/lat inside BoB)
            ts, rss = [], []
            for _ in range(3):
                r = run_measured(
                    [str(cli), "--json", "--no-timing", "query", str(grid), "--lon", "90.0", "--lat", "21.0"],
                    timeout=180,
                )
                ts.append(r["wall_ms"])
                rss.append(r["rss_mb"])
                if r["rc"] != 0:
                    failures.append(f"query {name} failed rc={r['rc']}: {r['out'][:200]}")
            dq = json.loads(r["out"]) if r["out"].strip().startswith("{") else {}
            body.append([
                f"{name} query --lon 90 --lat 21", f"{grid.stat().st_size / 1e6:.1f} MB",
                f"{median(ts):.0f} ms", f"{max(rss):.0f} MB",
                f"hit={dq.get('hit')} face={((dq.get('face') or {}).get('face_id'))}",
            ])
            # GPU render 1280x800
            ts, rss, dr = [], [], {}
            for i in range(2):
                png = tmp / f"{name}_gpu_{i}.png"
                r = run_measured(
                    [
                        str(cli), "--json", "--no-timing", "render", str(grid), "-o", str(png),
                        "--width", "1280", "--height", "800", "--colorbar",
                    ],
                    timeout=300,
                )
                ts.append(r["wall_ms"])
                rss.append(r["rss_mb"])
                dr = json.loads(r["out"]) if r["out"].strip().startswith("{") else {}
                if r["rc"] != 0:
                    failures.append(f"render GPU {name} failed rc={r['rc']}: {r['err'][:200]}")
            body.append([
                f"{name} render 1280×800 (GPU)", f"{grid.stat().st_size / 1e6:.1f} MB",
                f"{median(ts):.0f} ms", f"{max(rss):.0f} MB",
                f"adapter={dr.get('adapter', {}).get('name')}; tiles={dr.get('stats', {}).get('total_tiles')}; "
                f"vram={dr.get('stats', {}).get('gpu_bytes')} B; hash={dr.get('pixel_hash')}",
            ])
            if not args.quick and name == "test_water":
                png = tmp / f"{name}_cpu.png"
                r = run_measured(
                    [
                        str(cli), "--json", "--no-timing", "--backend", "cpu", "render", str(grid),
                        "-o", str(png), "--width", "1280", "--height", "800", "--colorbar",
                    ],
                    timeout=600,
                    env=env_nd,
                )
                dc = json.loads(r["out"]) if r["out"].strip().startswith("{") else {}
                if r["rc"] != 0:
                    failures.append(f"render CPU {name} failed rc={r['rc']}: {r['err'][:200]}")
                body.append([
                    f"{name} render 1280×800 (lavapipe, no display)", f"{grid.stat().st_size / 1e6:.1f} MB",
                    f"{r['wall_ms']:.0f} ms", f"{r['rss_mb']:.0f} MB",
                    f"adapter={dc.get('adapter', {}).get('name')}; sample_count={dc.get('stats', {}).get('sample_count')}",
                ])
        table(["Command", "Grid", "Wall", "Max RSS", "Details"], body)

        # ------------------------------------------------------------------ GUI cold start + load timings
        section(f"GUI cold start + 99 MB load timing (window {args.size})")
        grid = GRIDS["test_water"]
        # cold start: fresh profile, no file, measure spawn → first "d3dview ready" log line
        cold_ms = None
        for attempt in range(2):
            cfg = tmp / f"cold-cfg-{attempt}"
            data = tmp / f"cold-data-{attempt}"
            env = base_env({
                "XDG_CONFIG_HOME": str(cfg),
                "XDG_DATA_HOME": str(data),
                "D3D_SMOKE_SECS": "1",
            })
            t_start = _dt.datetime.now(_dt.timezone.utc)
            p = subprocess.Popen([str(gui)], cwd=ROOT, env=env, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
            log_file = data / "d3dview/logs/d3dview.log"
            ready_at = None
            deadline = time.time() + 10
            while time.time() < deadline:
                if log_file.exists():
                    try:
                        txt = log_file.read_text(errors="replace")
                    except OSError:
                        txt = ""
                    for line in txt.splitlines():
                        if "d3dview ready on" in line:
                            ts = line.split()[0].rstrip("Z")
                            try:
                                dt = _dt.datetime.fromisoformat(ts).replace(tzinfo=_dt.timezone.utc)
                                ready_at = dt
                            except Exception:
                                pass
                            break
                    if ready_at:
                        break
                if p.poll() is not None:
                    break
                time.sleep(0.002)
            try:
                p.wait(timeout=5)
            except subprocess.TimeoutExpired:
                p.kill()
            if ready_at:
                cold_ms = (ready_at - t_start).total_seconds() * 1000.0
                break
        load = None
        load_rss = 0.0
        for attempt in range(2):
            cfg = tmp / f"load-cfg-{attempt}"
            data = tmp / f"load-data-{attempt}"
            env = base_env({
                "XDG_CONFIG_HOME": str(cfg),
                "XDG_DATA_HOME": str(data),
                "D3D_SMOKE_SECS": "4",
                "D3D_BENCH_SIZE": args.size,
            })
            r = run_measured([str(gui), str(grid)], env=env, timeout=40)
            load = parse_load_timing(r["err"])
            load_rss = max(load_rss, r["rss_mb"])
            if r["rc"] != 0:
                failures.append(f"GUI load smoke failed rc={r['rc']}: {r['err'][-300:]}")
        lt_rows = []
        if cold_ms is not None:
            lt_rows.append(["cold start (spawn → app ready)", f"{cold_ms:.0f} ms"])
            if cold_ms > 500:
                failures.append(f"cold start {cold_ms:.0f} ms > 500 ms")
        else:
            lt_rows.append(["cold start", "could not measure (log timestamp parse)"])
            notes.append("Cold start not measured automatically; check GUI logs manually.")
        if load:
            lt_rows += [
                ["GUI peak RSS (99 MB grid, VmHWM)", f"{load_rss:.0f} MB"],
                ["99 MB read_ugrid (background)", f"{load.get('read_ms', '?')} ms"],
                ["build_tiles (parallel)", f"{load.get('tiles_ms', '?')} ms ({load.get('tiles', '?')} tiles)"],
                ["first GPU upload slice", f"{load.get('first_upload_ms', '?')} ms"],
                ["total GPU upload", f"{load.get('total_upload_ms', '?')} ms"],
                ["first interactive frame (app_start→uploaded+rendered)", f"{load.get('first_frame_ms', '?')} ms"],
            ]
            if load_rss > 1536.0:
                failures.append(f"GUI RSS {load_rss:.0f} MB > 1536 MB budget")
            ff = load.get("first_frame_ms")
            if isinstance(ff, float):
                if ff > 1000:
                    failures.append(f"first interactive frame {ff:.0f} ms > 1000 ms")
                if ff > 1500:
                    failures.append(f"first interactive frame {ff:.0f} ms > 1500 ms hard limit")
        table(["Measurement", "Result"], lt_rows)

        # ------------------------------------------------------------------ idle smoke + CPU
        section("GUI idle audit (v4 5.7 MB, fresh profile, D3D_SMOKE_SECS=8)")
        v4 = GRIDS["v4"]
        idle_cpu = None
        idle_renders = None
        if v4.exists():
            cfg = tmp / "idle-cfg"
            data = tmp / "idle-data"
            env = base_env({
                "XDG_CONFIG_HOME": str(cfg),
                "XDG_DATA_HOME": str(data),
                "D3D_SMOKE_SECS": "8",
            })
            out_f = tempfile.TemporaryFile()
            err_f = tempfile.TemporaryFile()
            p = subprocess.Popen(
                [str(gui), str(v4)], cwd=ROOT, env=env, stdout=out_f, stderr=err_f
            )
            cpu_ticks = None
            t_ticks = None
            rss_mb = 0.0
            start = time.time()
            while p.poll() is None:
                try:
                    stat = Path(f"/proc/{p.pid}/stat").read_text().split()
                    status = Path(f"/proc/{p.pid}/status").read_text()
                    vm = re.search(r"VmHWM:\s+(\d+)", status)
                    if vm:
                        rss_mb = max(rss_mb, int(vm.group(1)) / 1024.0)
                    el = time.time() - start
                    if el >= 2.0:
                        cur = int(stat[13]) + int(stat[14])
                        if cpu_ticks is None:
                            cpu_ticks, t_ticks = cur, time.time()
                        else:
                            dt = time.time() - t_ticks
                            if dt >= 4.0:
                                hz = os.sysconf(os.sysconf_names["SC_CLK_TCK"])
                                idle_cpu = (cur - cpu_ticks) / hz / dt * 100.0
                                cpu_ticks, t_ticks = cur, time.time()
                except (OSError, IndexError, KeyError):
                    pass
                time.sleep(0.2)
            out_f.seek(0)
            err_f.seek(0)
            err = err_f.read().decode("utf-8", "replace")
            m = re.search(r"smoke: elapsed=([\d.]+)s offscreen_renders=(\d+) target_resizes=(\d+)", err)
            if m:
                idle_renders = int(m.group(2))
            idle_rows = [["RSS peak (VmHWM)", f"{rss_mb:.0f} MB"]]
            if idle_cpu is not None:
                idle_rows.append(["idle CPU (t=2–8 s avg over ~4 s window)", f"{idle_cpu:.2f} % of one core"])
                if idle_cpu > 2.0:
                    notes.append(f"Idle CPU {idle_cpu:.2f}% (smoke timer repaints at 10 Hz)")
            if idle_renders is not None:
                idle_rows.append(["offscreen renders total during 8 s smoke", str(idle_renders)])
            table(["Measurement", "Result"], idle_rows)
        else:
            notes.append("v4 grid missing — idle audit skipped")

        # ------------------------------------------------------------------ GUI bench matrix
        if not args.quick and grid.exists():
            # 5-layer workspace: 2 base layers (mesh_fill z + v4 .pli overlay) + 3 derived added by scenario
            ws5 = tmp / "layers5.d3dv.json"
            r = run_text([str(cli), "--json", "workspace", "create", str(ws5), "--force"])
            if r["rc"] != 0:
                failures.append("workspace create for layers5 failed")
            r = run_text([
                str(cli), "--json", "workspace", "add-layer", str(ws5), "--id", "mesh",
                "--name", "Bathymetry", "--source", str(grid), "--kind", "mesh_fill", "--scalar", "z",
            ])
            if r["rc"] != 0:
                failures.append(f"layers5 add-layer mesh failed: {r['out'][:200]}")
            if PLI_V4.exists():
                r = run_text([
                    str(cli), "--json", "workspace", "add-layer", str(ws5), "--id", "lines",
                    "--name", "PLI", "--source", str(PLI_V4), "--kind", "polyline",
                ])
                if r["rc"] != 0:
                    failures.append(f"layers5 add-layer pli failed: {r['out'][:200]}")
            # second 99 MB copy for upload_while_pan / ab_toggle
            second = tmp / "second_water_grid_net.nc"
            shutil.copyfile(grid, second)

            adapters = [("GTX 1650 (default)", None)]
            if not args.skip_intel:
                adapters.append(("Intel UHD 630", "Intel"))
            scenario_specs = [
                ("fit", "mesh fill 1M faces @1440p", 8.0, grid),
                ("pan", "continuous pan", 8.0, grid),
                ("zoom", "continuous zoom", 8.0, grid),
                ("pick", "pan + hover picking", 8.0, grid),
                ("layers5", "5 layers (z/area/edge/z/pli)", 8.0, ws5),
                ("upload_while_pan", "pan while 2nd 99 MB uploads", 16.7, grid),
                ("ab_toggle", "A/B hide/show 2 grids", 16.7, grid),
            ]
            for label, hint in adapters:
                section(f"GUI bench — {label} @ {args.size} ({args.frames} frames)")
                body = []
                for scen, desc, gate_ms, src in scenario_specs:
                    env = base_env({
                        "XDG_CONFIG_HOME": str(tmp / f"bench-cfg-{scen}-{hint or 'gpu'}"),
                        "XDG_DATA_HOME": str(tmp / "bench-data"),
                        "D3D_BENCH_FRAMES": str(args.frames),
                        "D3D_BENCH_SCENARIO": scen,
                        "D3D_BENCH_SIZE": args.size,
                    })
                    if hint:
                        env["D3D_ADAPTER"] = hint
                    if scen in ("upload_while_pan", "ab_toggle"):
                        env["D3D_BENCH_SECOND"] = str(second)
                    r = run_measured([str(gui), str(src)], env=env, timeout=90)
                    b = parse_bench(r["err"])
                    if r["rc"] != 0 or not b:
                        failures.append(f"bench {label} {scen} failed rc={r['rc']}: {r['err'][-300:]}")
                        body.append([scen, desc, "FAILED", "", "", "", "", ""])
                        continue
                    is_gtx = hint is None
                    avg = b.get("avg_frame_ms", 999.0)
                    p95 = b.get("p95", 0.0)
                    uimax = b.get("ui_max_block_ms", 0.0)
                    offavg = b.get("offscreen_render_ms_avg", 0.0)
                    pickp95 = b.get("pick_ms_p95", 0.0)
                    size = f"{b.get('size', '?')}"
                    body.append([
                        scen,
                        desc,
                        f"{avg:.2f}",
                        f"{p95:.2f}",
                        f"{b.get('fps', 0.0):.0f}",
                        f"{uimax:.2f}",
                        f"{offavg:.2f}",
                        f"{size}",
                    ])
                    if is_gtx:
                        if avg > gate_ms:
                            failures.append(f"{label} {scen}: avg total frame {avg:.2f} ms > {gate_ms} ms")
                        if isinstance(uimax, (int, float)) and uimax >= 16.0:
                            failures.append(f"{label} {scen}: UI thread max block {uimax:.2f} ms >= 16 ms")
                        if scen == "pick" and isinstance(pickp95, (int, float)) and pickp95 > 33.4:
                            failures.append(f"{label} pick latency p95 {pickp95:.2f} ms > 2 frames (33.4 ms)")
                        if size not in (args.size,):
                            notes.append(f"{label} {scen}: reported window/canvas size {size} != requested {args.size} (Wayland clamp?)")
                table(
                    ["Scenario", "Description", "avg ms", "p95 ms", "fps", "UI max ms", "offscr avg ms", "size"],
                    body,
                )
                if hint is None:
                    # pick p95 line from stored last bench output
                    pass

            # idle scenario (stability of offscreen renders when no input)
            section(f"GUI idle bench — no input, {args.frames} ticks @ 50 ms")
            env = base_env({
                "XDG_CONFIG_HOME": str(tmp / "bench-cfg-idle"),
                "XDG_DATA_HOME": str(tmp / "bench-data"),
                "D3D_BENCH_FRAMES": "40",
                "D3D_BENCH_SCENARIO": "idle",
                "D3D_BENCH_SIZE": args.size,
            })
            r = run_measured([str(gui), str(grid)], env=env, timeout=60)
            b = parse_bench(r["err"])
            if r["rc"] != 0 or not b:
                failures.append(f"idle bench failed rc={r['rc']}: {r['err'][-300:]}")
            else:
                delta = b.get("idle_delta_renders", b.get("idle_delta_renders"))
                if isinstance(delta, (int, float)) and delta != 0:
                    failures.append(f"idle bench rendered {delta} offscreen frames (expected 0)")
                table(
                    ["Measurement", "Result"],
                    [
                        ["frames", b.get("frames")],
                        ["offscreen renders delta", delta],
                        ["offscreen renders total", b.get("offscreen_renders")],
                        ["UI max block ms", b.get("ui_max_block_ms")],
                    ],
                )
    finally:
        shutil.rmtree(tmp, ignore_errors=True)

    rows.append("")
    rows.append("## Gate result")
    rows.append("")
    rows.append("**PASS**" if not failures else "**FAIL**")
    if failures:
        rows.append("")
        for f in failures:
            rows.append(f"- FAIL: {f}")
    if notes:
        rows.append("")
        rows.append("### Notes")
        rows.append("")
        for n in notes:
            rows.append(f"- {n}")
    report = "# M5 speed/smoothness gate (task115)\n" + "\n".join(rows) + "\n"
    Path(args.out).write_text(report)
    print(report)
    return 0 if not failures else 1


if __name__ == "__main__":
    raise SystemExit(main())
