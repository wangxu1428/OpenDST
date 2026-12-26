# OpenDST v1.1 Specification — Workshop Mod Sidecar Physical-Isolation Architecture (v0.4 §5 Decision 2A)

- **Baseline**: Stage 6 (`v1.0-vanilla-parity-release`) + `docs/ROADMAP.md` (Stage 7 `v1.1-workshop-sidecar`)
- **Authoritative Policy Source**: `G:\我的云端硬盘\01_Projects\OpenDST\docs\opendst_v04_native_rust_scope_corrected.md` §5 & Decision 2A (*Separate Repo + Separate OS Process*)
- **License**: `LicenseRef-Freeware-Non-Commercial` (mainline `opendst` remains 100% ZERO Lua/LuaJIT, ZERO Workshop/Mod hooks, ZERO MIT, ZERO Klei assets)

---

## 1. Physical Isolation Architecture (Decision 2A)

`opendst-workshop-sidecar` lives in a **completely separate directory, private git repository, build graph, artifact pipeline, and release cycle**.

```text
+--------------------------------------+          Public ODST v1 UDP          +----------------------------------------+
|  opendst (Mainline Pure-Rust Repo)   | <----------------------------------> |  opendst-workshop-sidecar (Separate)   |
|  - ZERO Lua / LuaJIT                 |     127.0.0.1:<port> (1400B MTU)     |  - Separate git repo & Cargo.toml      |
|  - ZERO mod discovery / hooks        |     NO shared mem / NO FFI / NO DLL  |  - Separate OS process (Job / cgroup)  |
|  - ZERO compat struct fields/threads |     NO private world save access     |  - Optional Lua/WASM sandbox runtime   |
|  - Independent CI & release tags     |                                      |  - Own state DB: sidecar_data/         |
+--------------------------------------+                                      +----------------------------------------+
```

### Hard Non-Coupling Rules
1. **Zero Mainline Dependency**: `opendst/Cargo.toml`, `build.rs`, `crates/*`, and mainline CI MUST NEVER reference `opendst-workshop-sidecar` (not even as an optional feature, dev-dependency, workspace member, or path dependency).
2. **Zero Mainline Lifecycle Responsibility**: `opendst-server` does NOT discover, spawn, supervise, upgrade, query, or wait for any sidecar process. Deleting or halting `opendst-workshop-sidecar` leaves `opendst` 100% functional.
3. **Directory Separation**: Sidecar private metadata, caches, and imported assets reside strictly under `sidecar_data/`. Read-write access to `opendst`'s live `--save-dir` is **prohibited**.
4. **Honest "Zero-Overhead" Definition (per v0.4 §5)**:
   - *Absent*: Mainline contains zero compat code, threads, directory scans, branches, or struct fields.
   - *Running*: Because an external OS process still shares host CPU, RAM, and loopback network bandwidth, physical zero-impact is **NOT** claimed. The sidecar enforces self-limits and publishes measured host delta in its own annex report.

---

## 2. Public-Boundary IPC Protocol & Rejection Matrix

The sidecar communicates **exclusively** as an ordinary external peer over the existing frozen public `ODST` v1 UDP protocol (`crates/opendst-net/src/protocol.rs`):
- Framing: 16-byte `ODST` header (`PROTO_MAGIC = b"ODST"`, `PROTO_VERSION = 1`, CRC32, `MAX_UDP_PACKET = 1400`).
- Permitted Packet Kinds: `ClientHello (1)`, `ServerWelcome (2)`, `ClientInput (4)`, `AoiDeltaSnapshot (5)`, `Ping (6)`, `Pong (7)`, `ClientReconnect (8)`, `ServerReconnectAck (9)`, `ClientCommand (10)`, `AoiEntityDelta (11)`, `Disconnect (12)`, `PlayerHudSnapshot (13)`, `SaveAck (14)`.
- Rejected Packet Kind: `PacketKind = 3` remains strictly rejected (legacy/untrusted).
- **Command Validation**: Every command emitted by the sidecar passes through the exact same server-side authority checks, rate limits, inventory checks, and anti-cheat validation as any normal human client.

### v0.4 §5 Compatibility Rejection Matrix

| Sidecar / Mod Request | Mainline Verdict |
|---|---|
| Synchronous intercept callback on every entity tick/update | **REJECT** — core exposes zero synchronous mod callbacks |
| Raw internal ECS/component pointer read or direct world mutation | **REJECT** — only public `ODST` commands & published snapshots |
| Mod-only field injected into `PlayerHudSnapshot` or `ODSV` save | **REJECT** — sidecar stores custom state in `sidecar_data/`; if parity cannot be guaranteed, mark mod unsupported |
| Freeze/delay mainline protocol or release schedule for legacy mods | **REJECT** — sidecar pins supported protocol version and upgrades independently |
| Sidecar compat suite required to pass before mainline release | **REJECT** — compat results govern only sidecar's support matrix |
| Sidecar stalls, crashes, or floods requests | **ISOLATE** — server rate-limits/disconnects like any ordinary client; authoritative tick never waits |

### Sidecar State Store Contract
- Custom mod variables live solely in `sidecar_data/state.sqlite` (or append-only JSONL) keyed by `(world_seed, server_tick, entity_id)`.
- Sidecar MUST NOT claim atomic rollback parity with `opendst` `ODSV` snapshots unless it independently reconciles against `SaveAck (14)` `world_digest`.

---

## 3. Sandboxing & Strict Resource Quotas

The sidecar launcher wraps its worker process inside OS-enforced containment before loading any third-party Workshop mod code:

| Resource | Hard Cap | Enforcement Mechanism | Exceedance Action |
|---|---|---|---|
| **CPU** | `<= 1` logical core (`<= 10%` host share on 10+ core host) | Windows Job Object CPU rate control / Linux `cgroup v2` `cpu.max` | Throttle sidecar mod ticks; degrade non-essential mods |
| **Memory (RSS)** | `<= 256 MiB` hard ceiling | Windows Job Object `JOB_OBJECT_LIMIT_PROCESS_MEMORY` / Linux `cgroup v2` `memory.max` | OOM-kill sidecar ONLY; `opendst-server` unaffected |
| **Per-Mod Tick Budget** | `<= 2.0 ms` wall clock per tick | Sidecar monotonic timer + VM instruction hook | Circuit-breaker disables offending mod after 3 consecutive overruns |
| **IPC Queues** | Bounded TX/RX `<= 64` packets; `<= 1 MiB/s` loopback | Sidecar bounded channel (drop oldest read snapshots) | Coalesce stale snapshots; never block UDP recv loop |
| **Filesystem** | Read-only Workshop mod dir; RW only `sidecar_data/` | OS ACL / Linux mount namespace / `seccomp` | Deny any write to `opendst` `--save-dir` or binaries |
| **Network** | Loopback `127.0.0.1` only (no outbound WAN from mod sandbox) | OS firewall / namespace / sandbox API omission | Reject external sockets inside mod runtime |

---

## 4. Fault-Isolation Verification Suite (Lives in Sidecar Repo)

All tests below run inside `opendst-workshop-sidecar/tests/fault_isolation/` (NOT in mainline CI; mainline never depends on them):

| ID | Fault Scenario | Injection Method | Required Pass Criterion |
|---|---|---|---|
| `T1` | **Slow reader / stall** | Sidecar stops draining UDP socket for 30 s while server emits snapshots | `opendst-server` bounded queue coalesces/drops stale frames; authoritative tick p99 stays within `<= +5%` of no-sidecar baseline and `< 33.3 ms` (30 Hz); zero unbounded server RSS growth |
| `T2` | **Packet flood & backpressure** | Sidecar sends 10x rate-limit `ClientCommand`, bad CRC32, oversized (>1400B), and forbidden `PacketKind=3` | Server drops/rate-limits/disconnects peer cleanly; no panic; `world_digest` matches clean native replay |
| `T3` | **Crash / panic mid-tick** | Sidecar triggers unhandled panic / `SIGABRT` while in-world | Server handles peer timeout/disconnect identically to a normal player leaving; zero stall/cascade; peer #2 remains smooth |
| `T4` | **Hard kill (`SIGKILL` / `TerminateProcess`)** | Kill sidecar forcibly during live combat and active `RequestSave` | Mainline atomic `ODSV` save succeeds with zero `.tmp` residue; cold restart `world_digest` is bit-exact |
| `T5` | **CPU / memory runaway** | Sidecar allocates > 256 MiB and spins hot loop | OS Job Object / `cgroup v2` kills/throttles ONLY sidecar; mainline server tick budget & RSS remain flat |
| `T6` | **Absent-sidecar mainline audit** | Fresh checkout of `opendst` alone (zero sidecar repo/binary) | `tools/n0_isolation_audit.py` **5/5 PASS** (Windows PE + static Linux `musl` ELF); zero Lua/Workshop/MIT symbols; zero wait/warning/degradation; identical boot/replay/save/reconnect benchmarks |

> **Core Defect Escalation Rule (v0.4 §5)**: If any fault test (`T1`–`T5`) exposes a bug reproducible by a normal untrusted `opendst` UDP client, reproduce it using pure native commands (zero sidecar code) and fix it in mainline as a core stability bug.

---

## 5. Exit Gates (Independent Stage 7 Sign-Off)

1. Separate private repository `opendst-workshop-sidecar` exists outside `opendst` workspace & dependency graph.
2. `opendst-workshop-sidecar` connects strictly via existing public `ODST` v1 UDP protocol with zero mainline API changes.
3. Resource caps (CPU, 256 MiB RSS, 2 ms mod budget, FS confinement) verified enforced by OS containment.
4. Fault-isolation suite `T1`–`T6` **6/6 PASS** with raw JSON timing/RSS evidence published in sidecar repo's own report (clearly disclosing host contention overhead when active).
5. Mainline `opendst` re-verified with `tools/n0_isolation_audit.py` **5/5 PASS** (confirming zero Lua/Workshop backflow) before checking `[x]` Stage 7 in `docs/ROADMAP.md`.
