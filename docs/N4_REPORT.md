Round 1 | 2026-12-25 16:43

# OpenDST v0.4 N4 Report -- Native Multiplayer Verification

- **N4 Engine Verdict**: **PASS** (10/10 cells PASS)
- **Vanilla Gameplay Parity**: **未测** (NOT VERIFIED -- N4 evaluates transport/convergence/backpressure only)
- **Thresholds**: server tick p99 <= 16666.0 us, slow-client queue peak <= 256

## 1. Scenario Matrix (Convergence, Duplicate Commits & Tail Latency)

| Mode | Profile | Status | Clients | Duplicate Commits | Tick p50/p95/p99/max (us) | Avg BW (KB/s rx+tx) | Notes |
|---|---|---|---|---|---|---|---|
| `host_play_loopback` | `clean` | **PASS** | 4 | 0 | 2.0/3.0/16.0/24.0 | 29366.98 | - |
| `host_play_loopback` | `lossy_jitter` | **PASS** | 4 | 0 | 8.0/30.0/43.0/49.0 | 28.08 | - |
| `host_play_loopback` | `slow_client_backpressure` | **PASS** | 4 | 0 | 5.0/16.0/20.0/36.0 | 31172.46 | queue_peak=8, bounded=True |
| `host_play_loopback` | `disconnect_reconnect` | **PASS** | 4 | 0 | 2.0/4.0/5.0/16.0 | 31284.18 | reconnected=True |
| `host_play_loopback` | `concurrent_conflict` | **PASS** | 4 | 0 | 5.0/17.0/39.0/62.0 | 27654.12 | winners=1 |
| `dedicated_server` | `clean` | **PASS** | 4 | 0 | 2.0/3.0/19.0/60.0 | 10270.30 | - |
| `dedicated_server` | `lossy_jitter` | **PASS** | 4 | 0 | 2.0/3.0/5.0/14.0 | 11044.47 | - |
| `dedicated_server` | `slow_client_backpressure` | **PASS** | 4 | 0 | 6.0/16.0/17.0/33.0 | 14201.10 | queue_peak=8, bounded=True |
| `dedicated_server` | `disconnect_reconnect` | **PASS** | 4 | 0 | 2.0/3.0/3.0/15.0 | 7956.25 | reconnected=True |
| `dedicated_server` | `concurrent_conflict` | **PASS** | 4 | 0 | 6.0/17.0/29.0/35.0 | 14004.53 | winners=1 |

## 2. Evidence Index

- Raw JSON: `docs/bench/n4_net.json`
- Report: `docs/N4_REPORT.md`
