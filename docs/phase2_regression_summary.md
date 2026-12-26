# OpenDST Phase 2 Full Regression Report

- **Overall**: `PASS`
- **Suite**: `all`
- **Repo Root**: `C:\Users\Administrator\.gemini\antigravity\scratch\opendst`
- **Build Jobs**: `4`
- **Timestamp (UTC)**: `2026-12-26T11:51:27.335993+00:00`
- **Total Duration**: `355.782s`

## Summary

| Metric | Count |
| --- | ---: |
| PASS | 15 |
| FAIL | 0 |
| SKIPPED | 0 |
| UNKNOWN | 0 |

## Gate Results

| Gate | Group | Status | Exit | Duration | Reason |
| --- | --- | --- | ---: | ---: | --- |
| `unit_workspace_tests` | unit | **PASS** | 0 | 23.938s | 418 passed, 0 failed, 0 warnings |
| `odsv_compat_v1_v9` | unit | **PASS** | 0 | 0.547s | ODSV v1..v9 verified (28 passed, 0 warnings) |
| `oracle_parity_summary` | unit | **PASS** | 0 | 0.094s | Oracle parity summary collected |
| `v05_e2e` | historical | **PASS** | 0 | 31.500s | PASS (8/8 gates) |
| `v06_e2e` | historical | **PASS** | 0 | 72.750s | PASS (9/9 gates) |
| `v07_e2e` | historical | **PASS** | 0 | 95.218s | PASS (10/10 gates) |
| `v08_e2e` | historical | **PASS** | 0 | 70.657s | PASS (9/9 gates) |
| `v09_e2e` | historical | **PASS** | 0 | 10.906s | PASS (13/13 gates) |
| `v10_e2e` | historical | **PASS** | 0 | 26.703s | PASS (10/10 gates) |
| `v20_e2e` | phase2 | **PASS** | 0 | 6.063s | PASS (15/15 gates) |
| `v21_v23_e2e` | phase2 | **PASS** | 0 | 14.078s | PASS (15/15 gates) |
| `linux_target_check` | linux | **PASS** | 0 | 0.172s | Exited 0 |
| `linux_musl_build` | linux | **PASS** | 0 | 0.390s | Build succeeded (0 warnings) |
| `linux_elf_audit` | linux | **PASS** | 0 | 0.063s | Static x86_64 ELF64 musl binary verified |
| `n0_isolation_audit` | n0 | **PASS** | 0 | 0.922s | All 5 N0 gates PASS |
