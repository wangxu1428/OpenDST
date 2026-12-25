# OpenDST v0.4 N0 依赖图与隔离验证报告

## 1. 9-Crate 工作区依赖拓扑（`version = "0.4.0"`，`LicenseRef-Freeware-Non-Commercial`）

```text
opendst-formats ◄─────────────────────────────────────────┐
opendst-vfs ◄───────────────────────────────────────┐     │
                                                    │     │
opendst-world ──► opendst-formats                   │     │
      ▲                                             │     │
      ├── opendst-sim ──► rayon, rustc-hash         │     │
      │        ▲                                    │     │
      │        ├── opendst-persistence ──► crc32fast│     │
      │        │        ▲                           │     │
      │        ├── opendst-bench                    │     │
      │        └── opendst-server ──────────────────┴─────┤ (无 wgpu/winit/GUI/音频)
      │                 └──► opendst-net (无 ModManifest) │
      └── opendst-client ──► wgpu v24, winit ─────────────┴──► opendst-vfs, opendst-formats
```

## 2. 零 Lua / 零工坊依赖统计（实测自 `docs/verify_report_n0.json`）

- Workspace `Cargo.toml` 数量：10（1 根 + 9 子 crate），全部声明 `LicenseRef-Freeware-Non-Commercial`（0 MIT）。
- `Cargo.lock` 总包数：301，全图及 `cargo tree --workspace --all-features` 中：`mlua` / `rlua` / `hlua` / `luajit` / `lua-src` / `opendst-lua` / `workshop` 命中数 = **0**。
- 源码与构建脚本扫描：38 个文件，`DirtyHookTracker` / `lua_hook_mask` / `lua_fallback` / `discover_workshop_mods` / `mount_mod_root` / `ModListManifest` / `luajit_make` 命中数 = **0**。
- 版权资产洁净度：仓库内 Klei 受版权保护二进制资产（`.tex`/`.ktex`/`.fev`/`.fsb`/`.scml`/`.ksh`/`.zip`/`.bin`）= **0**。

## 3. 产物二进制导入表审计（Windows PE32+ & Linux ELF64）

| 目标产物 | 格式 | 大小 | SHA-256 | 导入表 / 共享库 | 违禁项 |
|---|---|---|---|---|---|
| `target/release/opendst-server.exe` | PE32+ x64 | 6,646,784 B | `e59d8b4537bdfe750fed599ba37ebd45def580c1e0cb653e28835457126f7484` | 仅 Windows 系统 DLL (`KERNEL32`, `msvcrt`, `ntdll`, `WS2_32`, `USERENV`, `bcryptprimitives`) | **0** |
| `target/release/opendst-bench.exe` | PE32+ x64 | 3,831,296 B | `432efe7e72a96fc58abfa4945cb4a6fd63fb8a0ea9ee22f617b745853c450ca0` | 仅 Windows 系统 DLL | **0** |
| `target/release/opendst-client.exe` | PE32+ x64 | 20,631,552 B | `a0197ce90248452bed0ea1561b89a7bca141007a913743e24f732054107f1464` | 仅 Windows 系统/图形 DLL，0 Lua/LuaJIT | **0** |
| `target/x86_64-unknown-linux-musl/release/opendst-server` | ELF64 static-pie x86-64 | 3,300,920 B | `f8733f584a0583eecff6de86c147cd9dcd2f69a205c23a6976bd095c677e6681` | `PT_INTERP=null`, `DT_NEEDED=[]`, `ldd: statically linked` | **0 Lua / 0 GPU / 0 X11 / 0 Wayland / 0 ALSA** |
| `target/x86_64-unknown-linux-musl/release/opendst-bench` | ELF64 static-pie x86-64 | 1,625,728 B | `cc37b2ae33d9cf7dbee2cdac23351d89a9c1faf948b7557269b1914be5f1051c` | `PT_INTERP=null`, `DT_NEEDED=[]`, `is_static_musl=true` | **0 Lua / 0 GPU / 0 X11 / 0 Wayland / 0 ALSA** |

## 4. 无独显 Linux 实机启动与跨 OS 逐位一致验证（云机单列）

- **测试环境（云端纯 CPU Linux，与本机数据严格单列）**：`Linux 6.6.159+ x86_64`，`Intel(R) Xeon(R) CPU @ 2.20GHz`（2 vCPU），`DISPLAY=null`，`nvidia-smi=false`。
- **实测命令与结果**（原始 JSON 见 `docs/n0_linux_headless_proof.json`）：
  - `ldd /content/opendst-server` -> `statically linked`
  - `/content/opendst-server --version` -> `opendst-server 0.4.0`
  - `/content/opendst-server --check-boot --ticks 10` -> exit 0：
    - Master 摘要 `308642cdc84c34844e486cce3e152437`（与 Windows i7-12700KF **逐位一致**）
    - Caves 摘要 `135336b6688dcb2c60e843003d1036fa`（与 Windows i7-12700KF **逐位一致**）
  - `/content/opendst-server --check-boot --ticks 5 --threads 2` -> exit 0：
    - Master 摘要 `28672a9535237e84273e8a33647ad76f`（与 Windows 20 线程 **逐位一致**）
    - Caves 摘要 `cba237cd44857c746e8e504e200bbfc5`（与 Windows 20 线程 **逐位一致**）
