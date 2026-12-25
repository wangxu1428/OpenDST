Round 1 | 2026-12-25 16:30

# OpenDST v0.4 N3 Report -- Vulkan Client Presentation (Independent Timing)

- **N3 Engine Verdict**: **PASS**
- **160 Hz New-World-Frame Candidate**: **PASS** (585.1670327403355 Hz vs >= 160.0 Hz)
- **240 Hz Present Candidate**: **PASS** (585.1670327403355 Hz / 1.709 ms vs >= 240.0 Hz / <= 4.17 ms)
- **Vanilla Gameplay Parity**: **未测** (NOT VERIFIED -- N3 evaluates client rendering pipeline only)
- **Scene**: renderer=NVIDIA GeForce RTX 4060 (Vulkan), resolution=1280x720, entities=20794, frames=10000, fixed_camera=True

> **Timing Independence Rule**: CPU submit and GPU pass overlap in Vulkan pipelining and MUST NOT be summed as frame time.

## 1. Independent Frame Rate & Latency Metrics

| Metric | Value |
|---|---|
| `world_sim_hz` | 30.0 Hz |
| `new_world_frame_hz` | 585.1670327403355 Hz |
| `present_hz` | 585.1670327403355 Hz |
| `interpolation_frames` | 9999 |
| `repeated_present_frames` | 0 |
| `input_latency_ms` | 1.6410644499999878 ms |
| `vram_peak_mb` | 233.84242248535156 MB |

## 2. Separate CPU Submit vs GPU Pass Percentiles (ms)

| Stage (Independent -- Do Not Sum) | p50 | p95 | p99 | max |
|---|---|---|---|---|
| CPU submit | 0.6679 | 1.4054 | 1.8839 | 42.529900000000005 |
| GPU pass | 0.454656 | 1.28512 | 1.9445759999999999 | 3.110912 |

## 3. Gate Summary

| Check | Status | Detail |
|---|---|---|
| `bench_frames` | **PASS** | completed=10000, required>=10000, fixed_camera=True |
| `independent_metrics` | **PASS** | sim_hz=30.0, new_world_frame_hz=585.1670327403355, present_hz=585.1670327403355, latency_ms=1.6410644499999878, vram_mb=233.84242248535156 |
| `cpu_submit_timing` | **PASS** | p50=0.668, p95=1.405, p99=1.884, max=42.530 |
| `gpu_pass_timing` | **PASS** | p50=0.455, p95=1.285, p99=1.945, max=3.111 |
| `screenshots_3x_png` | **PASS** | start, mid, end valid PNGs |
| `preview_png_size` | **PASS** | method=pillow, size=2093433B (max=2097152B), valid=True |

## 4. Screenshots & Preview

- Preview PNG: `C:\Users\Administrator\.gemini\antigravity\scratch\opendst\docs\screenshots\opendst_N3_preview.png` (2093433 B, 2888x540, method=`pillow`)
- Raw JSON: `docs/bench/n3_vulkan.json`
- Report: `docs/N3_REPORT.md`
