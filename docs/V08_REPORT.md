# OpenDST v0.8 E2E Verification Report (Round 4 | 2026-12-26 05:10)

- **Verdict**: **PASS**
- **Scenario**: `v08_raid_coop` (1 server + 2 concurrent real UDP/Vulkan clients + cold-restart reconnect)
- **World Digest (pre / post)**: `280f86af595c17b29c621820906e682e` / `280f86af595c17b29c621820906e682e` (match=`True`)
- **Oracle Stage 4 Tuning**: `55/55` matched (`mismatches=0`, `missing_in_oracle=0`)
- **Boss Co-op DPS**: P1=`1428.0`, P2=`2572.0`
- **Revival**: count=`1`, method=`resurrectionstone`
- **Shared Chest CAS**: arbitrated=`1`, duplicated=`0`, conservation_ok=`True`
- **Charlie Hits**: P1=`0`, P2=`0`
- **Screenshots**: `6/6` valid, `6` distinct SHA-256
- **Preview**: `C:\Users\Administrator\.gemini\antigravity\scratch\opendst\docs\screenshots\opendst_v08_preview.png` (`1910452` bytes / max `2097152` bytes)

## Gate Checks

| Check | Result |
|---|---|
| `both_clients_ok_and_concurrent` | PASS |
| `v08_coop_milestones_ok` | PASS |
| `charlie_zero_hits_both_ok` | PASS |
| `save_atomic_and_ack_ok` | PASS |
| `reconnect_client_ok` | PASS |
| `cold_restart_digest_and_state_parity_ok` | PASS |
| `screenshots_6_valid_distinct_ok` | PASS |
| `preview_under_2mib_ok` | PASS |
| `oracle_55_stage4_tuning_ok` | PASS |

## Honest Parity Ledger

| Subsystem | Scope | Status |
|---|---|---|
| `hound_wave_scheduler` | Deterministic periodic warning/spawn/active wave + elemental firehound/icehound | 已测(v0.8子集) |
| `boss_deerclops_coop` | Deerclops multi-phase StateGraph, 4000 HP, AoE ice swipe, sanity aura, co-op kill & eyeball loot | 已测(v0.8子集) |
| `boss_bearger_stategraph` | Bearger 6000 HP Forage/Disgruntled/Groundpound/Yawn/Hibernate | 未测 |
| `multiplayer_coop_and_cas_chest` | 2+ concurrent UDP clients, peer sync, shared treasurechest CAS conflict arbitration (zero dup) | 已测(v0.8子集) |
| `ghost_and_revival` | Ghost state drain + reviver (Telltale Heart) / resurrectionstone revival | 已测(v0.8子集) |
| `stage4_oracle_tuning` | 55 official Steam DST Stage 4 constants | 已测(v0.8子集) |
| `save_v6_cold_restart_parity` | RequestSave/SaveAck + Schema v6 atomic save + cold restart + reconnect | 已测(v0.8子集) |
| `caves_and_shards` | Live dual-shard Forest<->Caves sinkhole migration, cave darkness/lantern/worms | 未测 |
| `ocean_and_sailing` | Boats, waves, sea stacks, lunar island, water physics | 未测 |
| `full_multicharacter_roster` | Willow/Wolfgang/Wendy/WX-78/Wickerbottom perks & stat packs | 未测 |
| `alchemy_magic_and_ruins` | Alchemy Engine, Shadow Manipulator, Ancient Pseudoscience & ruins reset | 未测 |
| `worldgen_full_scale_70k` | Full-production-path 70k dense_zone scale re-audit | 未测 |
| `workshop_sidecar_isolation` | Physically isolated Workshop Mod sidecar repo (v1.1) | 未测 |
