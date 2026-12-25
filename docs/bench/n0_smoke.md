# OpenDST v0.4 Performance Benchmark Report

- **Overall (Digest Gate)**: `PASS`
- **Host**: `Windows-10-10.0.19045-SP0` | CPU: `12th Gen Intel(R) Core(TM) i7-12700KF` (20 logical cores) | RAM: `31.79 GB`
- **Binary SHA-256**: `432efe7e72a96fc58abfa4945cb4a6fd63fb8a0ea9ee22f617b745853c450ca0`
- **Timestamp (UTC)**: `2026-12-25T14:54:04.845977+00:00`
- **Protocol**: warmup=1, rounds=3 interleaved, ticks=20, seed=1337

## Scenario `dense_zone` -- `2000` entities

- Fastest: **4T** (10.812 ms, 2.07x vs 1T)
- Default (1T): 22.371 ms

| Threads | Digest | Median ms | p95 ms | p99 ms | Max ms | CV% | Speedup | Raw rounds ms |
|---:|---|---:|---:|---:|---:|---:|---:|---|
| 1 | OK | 22.371 | 22.664 | 22.690 | 22.696 | 1.2% | 1.00x | [22.70, 22.14, 22.37] |
| 4 | OK | 10.812 | 11.040 | 11.060 | 11.065 | 6.6% | 2.07x | [11.06, 9.76, 10.81] |

