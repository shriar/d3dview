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
    lines = [l for l in err.splitlines() if l.startswith("load_timing:")]
    if not lines:
        return None
    d: dict[str, object] = {"raw": lines[-1]}
    # Two lines are emitted (first-frame line, then upload-done line); merge them.
    for line in lines:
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
            # query a point known to fall inside a wet cell of each grid
            qlon, qlat = {"test_water": (90.8, 22.6), "v4": (90.0, 15.0), "v5": (88.0, 19.0)}[name]
            ts, rss = [], []
            for _ in range(3):
                r = run_measured(
                    [str(cli), "--json", "--no-timing", "query", str(grid), "--lon", str(qlon), "--lat", str(qlat)],
                    timeout=180,
                )
                ts.append(r["wall_ms"])
                rss.append(r["rss_mb"])
                if r["rc"] != 0:
                    failures.append(f"query {name} failed rc={r['rc']}: {r['out'][:200]}")
            dq = json.loads(r["out"]) if r["out"].strip().startswith("{") else {}
            res = dq.get("result", {}) if isinstance(dq.get("result"), dict) else {}
            body.append([
                f"{name} query --lon {qlon} --lat {qlat}", f"{grid.stat().st_size / 1e6:.1f} MB",
                f"{median(ts):.0f} ms", f"{max(rss):.0f} MB",
                f"hit={res.get('hit')} face={(res.get('face') or {}).get('face_id')}",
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
        # cold start: fresh profile, no file; startup_ms = process start → app ready/first frame
        cold_ms = None
        cold_wall_ms = None
        for attempt in range(2):
            cfg = tmp / f"cold-cfg-{attempt}"
            data = tmp / f"cold-data-{attempt}"
            env = base_env({
                "XDG_CONFIG_HOME": str(cfg),
                "XDG_DATA_HOME": str(data),
                "D3D_SMOKE_SECS": "1",
            })
            r = run_measured([str(gui)], env=env, timeout=20)
            sm = re.search(r"startup_ms=([\d.]+)", r["err"])
            if sm:
                cold_ms = float(sm.group(1))
                cold_wall_ms = r["wall_ms"]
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
            if load:
                sm = re.search(r"startup_ms=([\d.]+)", r["err"])
                if sm:
                    load["startup_ms"] = float(sm.group(1))
            load_rss = max(load_rss, r["rss_mb"])
            if r["rc"] != 0:
                failures.append(f"GUI load smoke failed rc={r['rc']}: {r['err'][-300:]}")
        lt_rows = []
        if cold_ms is not None:
            lt_rows.append(["cold start (startup_ms, process start → app ready)", f"{cold_ms:.0f} ms"])
            if cold_wall_ms is not None:
                lt_rows.append(["cold start wall (spawn → process exit incl. 1 s smoke)", f"{cold_wall_ms:.0f} ms"])
            if cold_ms > 500:
                failures.append(f"cold start {cold_ms:.0f} ms > 500 ms")
        else:
            lt_rows.append(["cold start", "could not measure (startup_ms missing)"])
            notes.append("Cold start not measured automatically; check GUI stderr manually.")
        if load:
            startup = load.get("startup_ms")
            ff = load.get("first_frame_ms")
            open_ms = None
            if isinstance(ff, float) and isinstance(startup, float):
                open_ms = ff - startup
            lt_rows += [
                ["GUI peak RSS (99 MB grid, VmHWM)", f"{load_rss:.0f} MB"],
                ["startup_ms (process start → app ready)", f"{load.get('startup_ms', '?')} ms"],
                ["99 MB metadata pass (warm)", f"{load.get('meta_ms', '?')} ms"],
                ["99 MB read_ugrid (background)", f"{load.get('read_ms', '?')} ms"],
                ["build_tiles (parallel)", f"{load.get('tiles_ms', '?')} ms ({load.get('tiles', '?')} tiles)"],
                ["first GPU upload slice", f"{load.get('first_upload_ms', '?')} ms"],
                ["total GPU upload (all tiles)", f"{load.get('total_upload_ms', '?')} ms"],
                ["first interactive frame (process start → rendered)", f"{ff} ms" if ff is not None else "?"],
                ["open → first interactive frame (first_frame − startup)", f"{open_ms:.0f} ms" if open_ms is not None else "?"],
            ]
            if load_rss > 1536.0:
                failures.append(f"GUI RSS {load_rss:.0f} MB > 1536 MB budget")
            meta = load.get("meta_ms")
            if isinstance(meta, float) and meta > 50:
                failures.append(f"metadata preview {meta:.0f} ms > 50 ms")
            if isinstance(ff, float):
                if ff > 1500:
                    failures.append(f"first interactive frame {ff:.0f} ms > 1500 ms hard limit")
                if open_ms is not None and open_ms > 1000:
                    failures.append(f"open→first frame {open_ms:.0f} ms > 1000 ms target")
        table(["Measurement", "Result"], lt_rows)

        # ------------------------------------------------------------------ idle smoke + CPU
        section("GUI idle audit (v4 5.7 MB, fresh profile, real run without smoke timer)")
        v4 = GRIDS["v4"]
        idle_cpu = None
        if v4.exists():
            cfg = tmp / "idle-cfg"
            data = tmp / "idle-data"
            env = base_env({
                "XDG_CONFIG_HOME": str(cfg),
                "XDG_DATA_HOME": str(data),
            })
            p = subprocess.Popen(
                [str(gui), str(v4)], cwd=ROOT, env=env,
                stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
            )
            cpu_ticks = None
            t_ticks = None
            rss_mb = 0.0
            start = time.time()
            buckets: list[float] = []
            hz = os.sysconf(os.sysconf_names["SC_CLK_TCK"])
            try:
                while time.time() - start < 18.0 and p.poll() is None:
                    try:
                        stat = Path(f"/proc/{p.pid}/stat").read_text().split()
                        status = Path(f"/proc/{p.pid}/status").read_text()
                        vm = re.search(r"VmHWM:\s+(\d+)", status)
                        if vm:
                            rss_mb = max(rss_mb, int(vm.group(1)) / 1024.0)
                        el = time.time() - start
                        if el >= 6.0:
                            cur = int(stat[13]) + int(stat[14])
                            if cpu_ticks is None:
                                cpu_ticks, t_ticks = cur, time.time()
                            else:
                                dt = time.time() - t_ticks
                                if dt >= 1.0:
                                    buckets.append((cur - cpu_ticks) / hz / dt * 100.0)
                                    cpu_ticks, t_ticks = cur, time.time()
                                    if len(buckets) >= 9:
                                        break
                    except (OSError, IndexError, KeyError):
                        pass
                    time.sleep(0.1)
            finally:
                if p.poll() is None:
                    p.terminate()
                    try:
                        p.wait(timeout=5)
                    except subprocess.TimeoutExpired:
                        p.kill()
            idle_rows = [["RSS peak (VmHWM)", f"{rss_mb:.0f} MB"]]
            if buckets:
                srt = sorted(buckets)
                mean_cpu = sum(buckets) / len(buckets)
                med_cpu = srt[len(srt) // 2]
                max_cpu = max(buckets)
                idle_cpu = mean_cpu
                idle_rows.append([
                    "idle CPU (settled from t=6s; 9 × 1 s buckets)",
                    f"mean {mean_cpu:.2f}% · median {med_cpu:.2f}% · max {max_cpu:.2f}% of one core",
                ])
                idle_rows.append(["idle CPU buckets (%)", ", ".join(f"{b:.2f}" for b in buckets)])
                # Idle must be ~0%: a single transient OS/compositor wake-up (one bucket) is
                # reported but does not fail the gate; sustained activity fails.
                high_buckets = sum(1 for b in buckets if b >= 5.0)
                if med_cpu > 0.5 or mean_cpu > 1.0 or high_buckets > 1:
                    failures.append(
                        f"idle CPU not ~0% (mean {mean_cpu:.2f}%, median {med_cpu:.2f}%, max {max_cpu:.2f}%, high buckets {high_buckets})"
                    )
            else:
                notes.append("Idle CPU buckets could not be measured")
            table(["Measurement", "Result"], idle_rows)
        else:
            notes.append("v4 grid missing — idle audit skipped")

        # ------------------------------------------------------------------ GUI bench matrix
        if not args.quick and grid.exists():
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
                ("layers5", "5 layers (z/area/edge/dup)", 8.0, grid),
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
                        "D3D_BENCH_CANVAS": args.size,
                    })
                    # X11/XWayland (when available) is not frame-paced by the Wayland compositor,
                    # so AutoNoVsync measures true total frame time at the forced canvas size.
                    if os.environ.get("DISPLAY"):
                        env.pop("WAYLAND_DISPLAY", None)
                    if hint:
                        env["D3D_ADAPTER"] = hint
                    if scen in ("upload_while_pan", "ab_toggle"):
                        env["D3D_BENCH_SECOND"] = str(second)
                    r = run_measured([str(gui), str(src)], env=env, timeout=90)
                    b = parse_bench(r["err"])
                    if r["rc"] != 0 or not b:
                        failures.append(f"bench {label} {scen} failed rc={r['rc']}: {r['err'][-300:]}")
                        body.append([scen, desc, "", "FAILED", "", "", "", "", "", "", "", ""])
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
                        f"{b.get('layers', '?')}",
                        f"{avg:.2f}",
                        f"{p95:.2f}",
                        f"{b.get('fps', 0.0):.0f}",
                        f"{b.get('ui_exec_ms_avg', 0.0):.2f}",
                        f"{uimax:.2f}",
                        f"{offavg:.2f}",
                        f"{pickp95:.2f}",
                        f"{size}",
                    ])
                    if scen == "upload_while_pan" and str(b.get("concurrent_second_loaded", "")).lower() != "true":
                        failures.append(
                            f"{label} upload_while_pan did not observe 2nd grid load completing (concurrent_second_loaded={b.get('concurrent_second_loaded')})"
                        )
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
                    ["Scenario", "Description", "layers", "avg ms", "p95 ms", "fps", "UI avg ms", "UI max ms", "offscr avg ms", "pick p95 ms", "size"],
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
                "D3D_BENCH_CANVAS": args.size,
            })
            if os.environ.get("DISPLAY"):
                env.pop("WAYLAND_DISPLAY", None)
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
