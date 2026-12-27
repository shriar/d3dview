# M5 speed/smoothness gate (task115)

## Headless CLI — tiny fixture (`--backend cpu`, no display)

| Measurement | Result |
|---|---|
| exit / ok | `0` / `True` |
| wall (median of 2) | 476 ms |
| pixel hash (2 runs equal?) | `82d77d19063e8b2a` / `True` |
| adapter | llvmpipe (LLVM 23.1.5, 256 bits) [Cpu] |
| PNG bytes | 56562 |
| RSS | 228 MB |

## Headless CLI — real grids (median of 3; RSS per run)

| Command | Grid | Wall | Max RSS | Details |
|---|---|---|---|---|
| test_water inspect | 103.2 MB | 41 ms | 44 MB | counts={'edges': 2148907, 'faces': 1046218, 'nodes': 1102405} |
| test_water stats --var z | 103.2 MB | 225 ms | 170 MB | n=1102405 |
| test_water query --lon 90.8 --lat 22.6 | 103.2 MB | 266 ms | 170 MB | hit=True face=351956 |
| test_water render 1280×800 (GPU) | 103.2 MB | 1150 ms | 1222 MB | adapter=NVIDIA GeForce GTX 1650; tiles=205; vram=215790292 B; hash=cc09bc83a846e24e |
| test_water render 1280×800 (lavapipe, no display) | 103.2 MB | 1211 ms | 1173 MB | adapter=llvmpipe (LLVM 23.1.5, 256 bits); sample_count=4 |
| v4 inspect | 5.9 MB | 31 ms | 34 MB | counts={'edges': 147681, 'faces': 74308, 'nodes': 73371} |
| v4 stats --var z | 5.9 MB | 36 ms | 38 MB | n=73371 |
| v4 query --lon 90.0 --lat 15.0 | 5.9 MB | 41 ms | 39 MB | hit=True face=4273 |
| v4 render 1280×800 (GPU) | 5.9 MB | 444 ms | 337 MB | adapter=NVIDIA GeForce GTX 1650; tiles=13; vram=18628032 B; hash=5dcffd0497d63bae |
| v5 inspect | 17.9 MB | 26 ms | 32 MB | counts={'edges': 144404, 'faces': 72697, 'nodes': 71706} |
| v5 stats --var z | 17.9 MB | 31 ms | 35 MB | n=0 |
| v5 query --lon 88.0 --lat 19.0 | 17.9 MB | 41 ms | 37 MB | hit=True face=3464 |
| v5 render 1280×800 (GPU) | 17.9 MB | 404 ms | 332 MB | adapter=NVIDIA GeForce GTX 1650; tiles=16; vram=17401776 B; hash=d43abca0dd07ddb3 |

## GUI cold start + 99 MB load timing (window 2560x1440)

| Measurement | Result |
|---|---|
| cold start (startup_ms, process start → app ready) | 260 ms |
| cold start wall (spawn → process exit incl. 1 s smoke) | 1363 ms |
| GUI peak RSS (99 MB grid, VmHWM) | 1270 MB |
| startup_ms (process start → app ready) | 301.1 ms |
| 99 MB metadata pass (warm) | 12.5 ms |
| 99 MB read_ugrid (background) | 168.7 ms |
| build_tiles (parallel) | 430.9 ms (205 tiles) |
| first GPU upload slice | 24.7 ms |
| total GPU upload (all tiles) | 143.9 ms |
| first interactive frame (process start → rendered) | 953.6 ms |
| open → first interactive frame (first_frame − startup) | 652 ms |

## GUI idle audit (v4 5.7 MB, fresh profile, real run without smoke timer)

| Measurement | Result |
|---|---|
| RSS peak (VmHWM) | 468 MB |
| idle CPU (settled from t=6s; 9 × 1 s buckets) | mean 0.11% · median 0.00% · max 0.99% of one core |
| idle CPU buckets (%) | 0.00, 0.99, 0.00, 0.00, 0.00, 0.00, 0.00, 0.00, 0.00 |

## GUI bench — GTX 1650 (default) @ 2560x1440 (120 frames)

| Scenario | Description | layers | avg ms | p95 ms | fps | UI avg ms | UI max ms | offscr avg ms | pick p95 ms | size |
|---|---|---|---|---|---|---|---|---|---|---|
| fit | mesh fill 1M faces @1440p | 1 | 1.49 | 3.71 | 669 | 0.71 | 1.23 | 0.52 | 0.00 | 2560x1440 |
| pan | continuous pan | 1 | 1.40 | 3.64 | 715 | 0.63 | 0.95 | 0.47 | 0.00 | 2560x1440 |
| zoom | continuous zoom | 1 | 1.55 | 6.64 | 647 | 0.60 | 0.98 | 0.44 | 0.00 | 2560x1440 |
| pick | pan + hover picking | 1 | 1.95 | 5.82 | 512 | 0.75 | 2.37 | 0.56 | 5.89 | 2560x1440 |
| layers5 | 5 layers (z/area/edge/dup) | 5 | 3.57 | 6.75 | 280 | 2.07 | 3.04 | 1.85 | 0.00 | 2560x1440 |
| upload_while_pan | pan while 2nd 99 MB uploads | 2 | 2.85 | 7.51 | 351 | 1.50 | 9.51 | 0.88 | 0.00 | 2560x1440 |
| ab_toggle | A/B hide/show 2 grids | 2 | 1.56 | 5.77 | 642 | 0.65 | 1.31 | 0.46 | 0.00 | 2560x1440 |

## GUI bench — Intel UHD 630 @ 2560x1440 (120 frames)

| Scenario | Description | layers | avg ms | p95 ms | fps | UI avg ms | UI max ms | offscr avg ms | pick p95 ms | size |
|---|---|---|---|---|---|---|---|---|---|---|
| fit | mesh fill 1M faces @1440p | 1 | 4.51 | 7.45 | 222 | 1.76 | 5.88 | 1.44 | 0.00 | 2560x1440 |
| pan | continuous pan | 1 | 4.29 | 6.21 | 233 | 1.69 | 5.71 | 1.41 | 0.00 | 2560x1440 |
| zoom | continuous zoom | 1 | 5.15 | 10.80 | 194 | 1.60 | 3.68 | 1.30 | 0.00 | 2560x1440 |
| pick | pan + hover picking | 1 | 4.75 | 6.56 | 211 | 1.55 | 5.51 | 1.26 | 14.32 | 2560x1440 |
| layers5 | 5 layers (z/area/edge/dup) | 5 | 17.45 | 19.14 | 57 | 6.04 | 18.17 | 5.62 | 0.00 | 2560x1440 |
| upload_while_pan | pan while 2nd 99 MB uploads | 2 | 7.29 | 14.24 | 137 | 4.70 | 109.28 | 3.54 | 0.00 | 2560x1440 |
| ab_toggle | A/B hide/show 2 grids | 2 | 4.32 | 7.47 | 232 | 1.34 | 5.29 | 1.11 | 0.00 | 2560x1440 |

## GUI idle bench — no input, 120 ticks @ 50 ms

| Measurement | Result |
|---|---|
| frames | 40 |
| offscreen renders delta | 0 |
| offscreen renders total | 6 |
| UI max block ms | 1.07 |

## Gate result

**PASS**
