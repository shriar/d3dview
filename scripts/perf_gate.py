#!/usr/bin/env python3
"""M5 speed/smoothness gate runner (task115).

Builds release binaries (unless --no-build), then measures headless CLI + GUI smoke/bench
on the current machine and writes a markdown report (default docs/m5_gate.md).
Exit code is non-zero when a hard gate fails.
"""
from __future__ import annotations

import argparse
import json
import os
import re
import shutil
import subprocess
import sys
import tempfile
import time
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
TINY = ROOT / "crates/d3d-cli/tests/fixtures/tiny_grid.nc"
DEFAULT_GRID = Path(
    "/mnt/Job/Extra/002 - Research - focus/003 - MSc_Thesis/023 - Grid/test_grid_output/test_water_grid_net.nc"
)


def run(cmd: list[str], timeout: float = 300.0, env: dict | None = None) -> tuple[int, str, str, float]:
    t0 = time.perf_counter()
    p = subprocess.run(cmd, cwd=ROOT, text=True, capture_output=True, timeout=timeout, env=env)
    return p.returncode, p.stdout, p.stderr, time.perf_counter() - t0


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--no-build", action="store_true")
    ap.add_argument("--grid", default=os.environ.get("D3D_BENCH_GRID", str(DEFAULT_GRID)))
    ap.add_argument("--out", default=str(ROOT / "docs/m5_gate.md"))
    args = ap.parse_args()
    grid = Path(args.grid)
    rows: list[str] = []
    failures: list[str] = []

    if not args.no_build:
        rc, out, err, _ = run(["cargo", "build", "--release", "--workspace", "--bins", "--examples"], timeout=900)
        if rc != 0:
            print(out[-2000:], err[-4000:], file=sys.stderr)
            failures.append("release build failed")
            return 1

    cli = ROOT / "target/release/d3d-cli"
    gui = ROOT / "target/release/d3dview"
    for b in (cli, gui):
        if not b.exists():
            failures.append(f"missing binary {b}")
    if failures:
        print(failures, file=sys.stderr)
        return 1

    def section(title: str) -> None:
        rows.append("")
        rows.append(f"## {title}")
        rows.append("")

    def table(lines: list[str]) -> None:
        rows.append("| Measurement | Result |")
        rows.append("|---|---|")
        rows.extend(lines)

    # --- headless CLI fixture (software CPU, no display) ---
    section("Headless CLI — tiny fixture via `--backend cpu` (no display)")
    tmp = Path(tempfile.mkdtemp(prefix="d3d-m5-"))
    try:
        out_png = tmp / "tiny.png"
        env = dict(os.environ)
        env["DISPLAY"] = ""
        env["WAYLAND_DISPLAY"] = ""
        rc, out, err, wall = run([
            str(cli), "--json", "--no-timing", "--backend", "cpu", "render", str(TINY),
            "-o", str(out_png), "--width", "320", "--height", "240", "--colorbar",
        ], env=env)
        ok = rc == 0 and out_png.exists() and out_png.stat().st_size > 0
        if not ok:
            failures.append(f"CLI cpu render tiny failed rc={rc} {err[:300]}")
        d = json.loads(out) if out.strip().startswith("{") else {}
        table([
            f"exit / ok | `{rc}` / `{d.get('ok')}`",
            f"wall | {wall*1000:.0f} ms",
            f"pixel hash | `{d.get('pixel_hash')}` ({d.get('png_bytes')} PNG bytes)",
            f"adapter | {d.get('adapter', {}).get('name')} [{d.get('adapter', {}).get('device_type')}]",
            f"stats | tiles={d.get('stats', {}).get('total_tiles')} tris={d.get('stats', {}).get('triangles_submitted')} lines={d.get('stats', {}).get('lines_submitted')} sample_count={d.get('stats', {}).get('sample_count')}",
        ])

        # --- real 99 MB grid ---
        if grid.exists():
            section(f"Headless CLI — {grid.name} ({grid.stat().st_size/1e6:.1f} MB)")
            lines = []
            for label, cmd in [
                ("inspect (metadata-only)", [str(cli), "--json", "--no-timing", "inspect", str(grid)]),
                ("stats z (load + stats)", [str(cli), "--json", "--no-timing", "stats", str(grid), "--var", "z"]),
            ]:
                rc, out, err, wall = run(cmd, timeout=120)
                d = json.loads(out) if out.strip().startswith("{") else {}
                if rc != 0 or not d.get("ok"):
                    failures.append(f"{label} failed rc={rc}: {err[:200]} {out[:200]}")
                lines.append(f"{label} | {wall*1000:.0f} ms, ok={d.get('ok')} counts={d.get('counts', {})}")
            # hardware + CPU render at 1280x800
            for label, extra in [("render GPU default", []), ("render --backend cpu", ["--backend", "cpu"])]:
                out_png = tmp / (label.replace(" ", "_") + ".png")
                rc, out, err, wall = run([
                    str(cli), "--json", "--no-timing", *extra, "render", str(grid), "-o", str(out_png),
                    "--width", "1280", "--height", "800", "--colorbar",
                ], timeout=300)
                d = json.loads(out) if out.strip().startswith("{") else {}
                if rc != 0 or not d.get("ok"):
                    failures.append(f"{label} failed rc={rc}: {err[:200]} {out[:200]}")
                ad = d.get("adapter", {})
                lines.append(
                    f"{label} | {wall*1000:.0f} ms, ok={d.get('ok')}, adapter={ad.get('name')} [{ad.get('device_type')}], hash={d.get('pixel_hash')}, tiles={d.get('stats', {}).get('total_tiles')}, sample_count={d.get('stats', {}).get('sample_count')}"
                )
            table(lines)
        else:
            section("Headless CLI — real grid skipped (not present)")
            rows.append(f"- `{grid}` not found; pass `--grid` or set `D3D_BENCH_GRID`.")

        # --- GUI smoke (no interaction: offscreen renders must stay stable) ---
        section("GUI `d3dview` smoke (fresh config, tiny fixture)")
        cfg = tmp / "cfg"
        env = dict(os.environ)
        env["XDG_CONFIG_HOME"] = str(cfg)
        env["D3D_SMOKE_SECS"] = "3"
        rc, out, err, wall = run([str(gui), str(TINY)], timeout=30, env=env)
        m = re.search(r"smoke: elapsed=([\d.]+)s offscreen_renders=(\d+) target_resizes=(\d+)", err)
        renders = int(m.group(2)) if m else -1
        table([
            f"exit | `{rc}`",
            f"elapsed | {wall:.2f} s",
            f"offscreen_renders | {renders if m else '?'}",
            f"target_resizes | {m.group(3) if m else '?'}",
        ])
        if rc != 0:
            failures.append(f"GUI smoke exit {rc}: {err[-300:]}")
        # Note: when a real grid is loaded the app may render during progressive upload; idle
        # requirement is checked by inspecting the log/render counter stability in M5 report.
        if m and renders > 10:
            rows.append(f"- NOTE: offscreen_renders={renders} during smoke — check idle render-on-demand (M5 gate).")

        # --- GUI bench driver (if supported) ---
        if grid.exists():
            section("GUI `d3dview` bench (`D3D_BENCH_FRAMES=120`, real grid, full window)")
            env = dict(os.environ)
            env["XDG_CONFIG_HOME"] = str(tmp / "cfg2")
            env["D3D_BENCH_FRAMES"] = "120"
            rc, out, err, wall = run([str(gui), str(grid)], timeout=60, env=env)
            bench_line = next((l for l in err.splitlines() if l.startswith("bench:")), None)
            table([
                f"exit | `{rc}`",
                f"bench output | `{bench_line or 'not emitted'}`",
            ])
            if rc != 0:
                failures.append(f"GUI bench exit {rc}")
    finally:
        shutil.rmtree(tmp, ignore_errors=True)

    rows.append("")
    rows.append("## Gate result")
    rows.append("")
    rows.append("PASS" if not failures else "FAIL")
    for f in failures:
        rows.append(f"- FAIL: {f}")
    report = "# M5 performance/smoothness gate\n" + "\n".join(rows) + "\n"
    Path(args.out).write_text(report)
    print(report)
    return 0 if not failures else 1


if __name__ == "__main__":
    raise SystemExit(main())
