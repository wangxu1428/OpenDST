// License: LicenseRef-Freeware-Non-Commercial
//! Stage M4.4 E2E tests: synthetic Workshop mod sandbox/priority/hook execution
//! plus real local Steam Workshop mods running against unmodified official `scripts.zip`.

use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use opendst_lua::{
    DedicatedServerConfig, LuaRuntime, ModConfigOverride, ModConfigValue, ModdedSimHost,
    ScriptProvider, WorldGenConfig, WorkshopModRuntime,
};
use opendst_vfs::{discover_workshop_root, DstInstallation, VirtualFs};
use opendst_world::world::ShardKind;

fn unique_temp_dir(label: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let dir = std::env::temp_dir().join(format!(
        "opendst-m44-{label}-{}-{nanos}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create tempdir");
    dir
}

fn crc32_ieee(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &b in data {
        crc ^= b as u32;
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320u32 & mask);
        }
    }
    !crc
}

fn write_stored_zip(path: &Path, entries: &[(&str, &[u8])]) {
    let mut out = Vec::new();
    let mut central = Vec::new();
    for (name, data) in entries {
        let name_bytes = name.as_bytes();
        let offset = out.len() as u32;
        let len = data.len() as u32;
        let crc = crc32_ieee(data);
        // Local file header (method 0 = stored).
        out.extend_from_slice(&0x04034b50u32.to_le_bytes());
        out.extend_from_slice(&20u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&crc.to_le_bytes());
        out.extend_from_slice(&len.to_le_bytes());
        out.extend_from_slice(&len.to_le_bytes());
        out.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(name_bytes);
        out.extend_from_slice(data);
        // Central directory header.
        central.extend_from_slice(&0x02014b50u32.to_le_bytes());
        central.extend_from_slice(&20u16.to_le_bytes());
        central.extend_from_slice(&20u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&crc.to_le_bytes());
        central.extend_from_slice(&len.to_le_bytes());
        central.extend_from_slice(&len.to_le_bytes());
        central.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u32.to_le_bytes());
        central.extend_from_slice(&offset.to_le_bytes());
        central.extend_from_slice(name_bytes);
    }
    let cd_offset = out.len() as u32;
    let cd_size = central.len() as u32;
    out.extend_from_slice(&central);
    out.extend_from_slice(&0x06054b50u32.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
    out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
    out.extend_from_slice(&cd_size.to_le_bytes());
    out.extend_from_slice(&cd_offset.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    let mut f = File::create(path).expect("create zip");
    f.write_all(&out).expect("write zip");
}

fn make_minimal_install(root: &Path) -> DstInstallation {
    let bundles = root.join("data/databundles");
    fs::create_dir_all(&bundles).expect("create databundles dir");
    for bundle in ["scripts", "images", "anim_dynamic"] {
        let p = bundles.join(format!("{bundle}.zip"));
        if bundle == "scripts" {
            write_stored_zip(
                &p,
                &[
                    ("scripts/empty.lua", b""),
                    ("scripts/main.lua", b"return true\n"),
                ],
            );
        } else {
            write_stored_zip(&p, &[]);
        }
    }
    DstInstallation::from_root(root).expect("open minimal DstInstallation")
}

#[test]
fn synthetic_workshop_mods_config_modimport_priority_hooks_and_sandbox() {
    let root = unique_temp_dir("synth");
    let workshop_dir = root.join("workshop/content/322330");
    fs::create_dir_all(&workshop_dir).unwrap();

    // Mod A: high priority (+10), config override, modimport, Assets, all postinit hooks.
    let mod_a = workshop_dir.join("100001");
    fs::create_dir_all(mod_a.join("scripts")).unwrap();
    fs::write(
        mod_a.join("modinfo.lua"),
        r#"
name = "Synthetic High Priority Mod"
author = "OpenDST-Test"
version = "1.2.3"
api_version = 10
api_version_dst = 10
dst_compatible = true
client_only_mod = false
all_clients_require_mod = true
priority = 10
configuration_options = {
    { name = "DAMAGE_MULT", default = 1 },
    { name = "GREETING", default = "default_hi" },
    { name = "ENABLED", default = true },
}
"#,
    )
    .unwrap();
    fs::write(
        mod_a.join("scripts/helper_sub.lua"),
        r#"
HELPER_MARKER = "imported_ok"
function MakeTag(cfg)
    return "A:" .. tostring(cfg)
end
"#,
    )
    .unwrap();
    fs::write(
        mod_a.join("modmain.lua"),
        r#"
Assets = { Asset("ATLAS", "images/fake.xml") }
PrefabFiles = { "synth_item" }
modimport("scripts/helper_sub")
GLOBAL.MOD_ORDER = GLOBAL.MOD_ORDER or {}
table.insert(GLOBAL.MOD_ORDER, "high:" .. tostring(HELPER_MARKER))
local mult = GetModConfigData("DAMAGE_MULT")
local greet = GetModConfigData("GREETING")
local flag = GetModConfigData("ENABLED")
GLOBAL.SYNTH_CFG = { mult = mult, greet = greet, flag = flag }

AddPrefabPostInit("wilson", function(inst)
    inst.mod_a_prefab_hit = MakeTag(mult)
end)
AddComponentPostInit("health", function(self)
    self.mod_a_comp_hit = true
end)
AddClassPostConstruct("widgets/badge", function(self)
    self.mod_a_class_hit = true
end)
AddSimPostInit(function(wilson)
    GLOBAL.MOD_A_SIM_HIT = (wilson ~= nil and wilson.prefab == "wilson")
end)
"#,
    )
    .unwrap();

    // Mod B: low priority (-5).
    let mod_b = workshop_dir.join("100002");
    fs::create_dir_all(&mod_b).unwrap();
    fs::write(
        mod_b.join("modinfo.lua"),
        r#"
name = "Synthetic Low Priority Mod"
version = "0.1"
api_version_dst = 10
dst_compatible = true
priority = -5
"#,
    )
    .unwrap();
    fs::write(
        mod_b.join("modmain.lua"),
        r#"
GLOBAL.MOD_ORDER = GLOBAL.MOD_ORDER or {}
table.insert(GLOBAL.MOD_ORDER, "low")
AddPrefabPostInit("wilson", function(inst)
    inst.mod_b_prefab_hit = true
end)
"#,
    )
    .unwrap();

    // Mod C: malicious `modinfo.lua` attempting `os.execute` escape.
    let mod_c = workshop_dir.join("100003");
    fs::create_dir_all(&mod_c).unwrap();
    fs::write(
        mod_c.join("modinfo.lua"),
        r#"
name = "Evil Os Escape"
priority = 1
os.execute("echo HACKED")
"#,
    )
    .unwrap();

    // Mod D: malicious `modinfo.lua` with infinite loop (wrapped in `pcall`!).
    let mod_d = workshop_dir.join("100004");
    fs::create_dir_all(&mod_d).unwrap();
    fs::write(
        mod_d.join("modinfo.lua"),
        r#"
name = "Evil Infinite Loop"
priority = 1
if pcall then pcall(function() while true do end end) else while true do end end
"#,
    )
    .unwrap();

    // Mod E: malicious `modmain.lua` probing `GLOBAL.os.execute`, `GLOBAL.io.open`,
    // `GLOBAL.package.loadlib`, `GLOBAL.package.searchpath`, `GLOBAL.package.cpath`,
    // binary `load`/`loadstring`, `loadfile` traversal, partial hook scrub, and `AddAction` undo.
    let mod_e = workshop_dir.join("100005");
    fs::create_dir_all(&mod_e).unwrap();
    fs::write(
        mod_e.join("modinfo.lua"),
        r#"
name = "Evil Modmain Escape"
version = "1.0"
api_version_dst = 10
dst_compatible = true
priority = 0
"#,
    )
    .unwrap();
    fs::write(
        mod_e.join("modmain.lua"),
        r#"
assert(GLOBAL.os.execute == nil, "GLOBAL.os.execute must be nil")
assert(GLOBAL.os.remove == nil, "GLOBAL.os.remove must be nil")
assert(GLOBAL.io == nil, "GLOBAL.io must be nil")
assert(GLOBAL.package.loadlib == nil, "GLOBAL.package.loadlib must be nil")
assert(GLOBAL.package.searchpath == nil, "GLOBAL.package.searchpath must be nil")
assert(GLOBAL.package.cpath == "", "GLOBAL.package.cpath must be empty")
local bf, berr = GLOBAL.load("\27LJ\1\0")
assert(bf == nil and berr ~= nil, "binary load must be rejected")
local lf, lerr = GLOBAL.loadstring("\27LuaQ\0")
assert(lf == nil and lerr ~= nil, "binary loadstring must be rejected")
local hf, herr = GLOBAL.loadfile("../secret.lua")
assert(hf == nil and herr ~= nil, "host loadfile traversal must be rejected")
-- Register a hook and an action, then fail: staged rollback must scrub both immediately!
AddAction("EVIL_ACTION", "Evil", function() return true end)
AddPrefabPostInit("wilson", function(inst)
    inst.evil_partial_hook_fired = true
end)
error("intentional modmain failure")
"#,
    )
    .unwrap();

    // Mod F: `GetModConfigData` honoring `get_local_config`, non-contiguous table, & sparse `options`.
    let mod_f = workshop_dir.join("100006");
    fs::create_dir_all(&mod_f).unwrap();
    fs::write(
        mod_f.join("modinfo.lua"),
        r#"
name = "NonContiguous Config Mod"
version = "1.0"
api_version_dst = 10
dst_compatible = true
priority = -1
configuration_options = {
    [1] = {
        name = "OPT_A",
        default = "def_a",
        saved_server = "srv_a",
        saved_client = "cli_a",
        options = {
            [1] = { description = "First", data = "first" },
            [5] = { description = "Fifth", data = "fifth" },
        },
    },
    [4] = { name = "OPT_B", default = true, saved = false },
}
"#,
    )
    .unwrap();
    fs::write(
        mod_f.join("modmain.lua"),
        r#"
local opt_a = modinfo.configuration_options[1]
assert(#opt_a.options == 2, "sparse options must be compacted deterministically")
assert(opt_a.options[1].data == "first" and opt_a.options[2].data == "fifth", "sparse option order broken")
assert(not GLOBAL.KnownModIndex:IsModEnabled("workshop-100005"), "failed mod E must already be rolled back before mod F")
GLOBAL.CFG_F = {
    srv = GetModConfigData("OPT_A", false),
    cli = GetModConfigData("OPT_A", true),
    b_saved = GetModConfigData("OPT_B", false),
}
"#,
    )
    .unwrap();

    let install = make_minimal_install(&root);
    let mut vfs = VirtualFs::open(install).unwrap();

    let mut mod_rt = WorkshopModRuntime::from_workshop_dir(&workshop_dir, None)
        .expect("scan synthetic mods")
        .with_config_override(
            "100001",
            ModConfigOverride::new()
                .with_int("DAMAGE_MULT", 5)
                .with_bool("ENABLED", false),
        )
        .with_modinfo_max_ops(50_000);

    mod_rt.mount_into_vfs(&mut vfs).expect("mount mods in VFS");
    let vfs = Arc::new(vfs);
    let provider: Arc<dyn ScriptProvider> = Arc::clone(&vfs) as Arc<dyn ScriptProvider>;
    let lua_rt = LuaRuntime::new(provider).expect("create LuaRuntime");
    lua_rt.lua().globals().raw_set("ACTIONS", lua_rt.lua().create_table().unwrap()).unwrap();
    lua_rt
        .lua()
        .load(
            r#"
            TheNet = {
                IsDedicated = function() return true end,
                GetServerIsDedicated = function() return true end,
                GetIsServer = function() return true end,
                GetIsServerAdmin = function() return false end,
                GetIsMasterSimulation = function() return true end,
            }
            "#,
        )
        .exec()
        .unwrap();

    let report = mod_rt
        .load_into_lua(lua_rt.lua(), vfs)
        .expect("load synthetic mods without crashing host")
        .clone();

    let rep_a = report.find("100001").expect("mod A report");
    assert!(rep_a.modinfo_loaded && rep_a.modmain_loaded && rep_a.error.is_none(), "{rep_a:?}");
    assert_eq!(rep_a.assets_registered, 1);
    // P2-07: declared `PrefabFiles` are NOT pre-counted before validated registration in `RegisterPrefabs`.
    assert_eq!(rep_a.prefab_files_registered, 0);
    assert_eq!(rep_a.prefab_postinits, 1);
    assert_eq!(rep_a.component_postinits, 1);
    assert_eq!(rep_a.class_postconstructs, 1);
    assert_eq!(rep_a.sim_postinits, 1);

    let rep_b = report.find("100002").expect("mod B report");
    assert!(rep_b.modinfo_loaded && rep_b.modmain_loaded && rep_b.error.is_none(), "{rep_b:?}");

    let rep_c = report.find("100003").expect("mod C report");
    assert!(!rep_c.modinfo_loaded);
    assert!(rep_c.error.as_deref().is_some(), "expected os.execute blocked error");

    let rep_d = report.find("100004").expect("mod D report");
    assert!(!rep_d.modinfo_loaded);
    assert!(
        rep_d
            .error
            .as_deref()
            .is_some_and(|e| e.to_lowercase().contains("infinite loop")),
        "expected infinite loop termination error, got {:?}",
        rep_d.error
    );

    // Mod E passed security assertions then failed intentionally -> excluded & scrubbed!
    let rep_e = report.find("100005").expect("mod E report");
    assert!(rep_e.modinfo_loaded);
    assert!(!rep_e.modmain_loaded);
    assert!(
        rep_e
            .error
            .as_deref()
            .is_some_and(|e| e.contains("intentional modmain failure")),
        "expected intentional failure (meaning all sandbox asserts passed!), got {:?}",
        rep_e.error
    );
    assert!(!report.enabled_mod_names.iter().any(|n| n == "workshop-100005"));

    let rep_f = report.find("100006").expect("mod F report");
    assert!(rep_f.modinfo_loaded && rep_f.modmain_loaded && rep_f.error.is_none(), "{rep_f:?}");

    // Fire registered postinits against synthetic wilson/health/badge instances.
    let wilson_tbl = lua_rt.lua().create_table().unwrap();
    wilson_tbl.raw_set("prefab", "wilson").unwrap();
    mod_rt
        .fire_post_inits(lua_rt.lua(), Some(mlua::Value::Table(wilson_tbl.clone())))
        .expect("fire postinits");

    let ok: bool = lua_rt
        .lua()
        .load(
            r#"
            local wilson = ...
            assert(MOD_ORDER[1] == "high:imported_ok", "high priority must run first")
            assert(MOD_ORDER[2] == "low", "low priority must run second")
            assert(SYNTH_CFG.mult == 5, "override DAMAGE_MULT failed")
            assert(SYNTH_CFG.greet == "default_hi", "default GREETING failed")
            assert(SYNTH_CFG.flag == false, "override ENABLED=false failed")
            assert(CFG_F.srv == "srv_a", "saved_server config failed")
            assert(CFG_F.cli == "cli_a", "saved_client config failed")
            assert(CFG_F.b_saved == false, "non-contiguous false config failed")
            assert(MOD_A_SIM_HIT == true, "AddSimPostInit did not fire")
            for _, fn in ipairs(ModManager:GetPostInitFns("PrefabPostInit", "wilson")) do fn(wilson) end
            assert(wilson.mod_a_prefab_hit == "A:5", "mod A prefab postinit mutation missing")
            assert(wilson.mod_b_prefab_hit == true, "mod B prefab postinit mutation missing")
            assert(wilson.evil_partial_hook_fired == nil, "failed mod E partial hook leaked!")
            assert(ACTIONS.EVIL_ACTION == nil, "failed mod E AddAction must be rolled back!")
            assert(not KnownModIndex:IsModEnabled("workshop-100005"), "failed mod E must not be enabled")
            assert(TheNet:IsDedicated() == true, "load_into_lua must restore TheNet:IsDedicated")
            assert(TheNet:GetServerIsDedicated() == true, "load_into_lua must restore TheNet:GetServerIsDedicated")
            assert(TheNet:GetIsServerAdmin() == false, "load_into_lua must restore TheNet:GetIsServerAdmin")
            assert(KnownModIndex:GetModConfigurationOption("workshop-100001", "DAMAGE_MULT", false) == 5, "KMI config override mismatch")
            assert(KnownModIndex:GetModConfigurationOption("workshop-100001", "ENABLED", false) == false, "KMI bool false override mismatch")
            local hp = {}
            for _, fn in ipairs(ModManager:GetPostInitFns("ComponentPostInit", "health")) do fn(hp) end
            assert(hp.mod_a_comp_hit == true, "component postinit mutation missing")
            local badge = {}
            for _, fn in ipairs(ModManager:GetPostInitFns("ClassPostConstruct", "widgets/badge")) do fn(badge) end
            assert(badge.mod_a_class_hit == true, "class postconstruct mutation missing")
            return true
            "#,
        )
        .call(wilson_tbl)
        .expect("verify synthetic hooks mutated live instances");
    assert!(ok);

    let _ = fs::remove_dir_all(root);
}



#[test]
fn nested_modimport_preserves_budget_and_pcall_cannot_swallow_cancel() {
    let root = unique_temp_dir("budget");
    let workshop_dir = root.join("workshop/content/322330");
    let mod_a = workshop_dir.join("200001");
    fs::create_dir_all(&mod_a).unwrap();
    fs::write(
        mod_a.join("modinfo.lua"),
        "name = 'Budget Test'\nversion = '1'\napi_version_dst = 10\ndst_compatible = true\n",
    )
    .unwrap();
    fs::write(mod_a.join("child.lua"), "local x = 0; for i = 1, 100 do x = x + i end\n").unwrap();
    fs::write(
        mod_a.join("modmain.lua"),
        r#"
modimport("child")
pcall(function()
    while true do end
end)
GLOBAL.SHOULD_NEVER_REACH = true
"#,
    )
    .unwrap();

    let install = make_minimal_install(&root);
    let mut vfs = VirtualFs::open(install).unwrap();
    let mut mod_rt = WorkshopModRuntime::from_workshop_dir(&workshop_dir, None)
        .unwrap()
        .with_modmain_max_ops(25_000);
    mod_rt.mount_into_vfs(&mut vfs).unwrap();
    let vfs = Arc::new(vfs);
    let provider: Arc<dyn ScriptProvider> = Arc::clone(&vfs) as Arc<dyn ScriptProvider>;
    let lua_rt = LuaRuntime::new(provider).unwrap();
    let report = mod_rt.load_into_lua(lua_rt.lua(), vfs).unwrap().clone();
    let rep = report.find("200001").expect("budget mod report");
    assert!(!rep.modmain_loaded);
    assert!(
        rep.error
            .as_deref()
            .is_some_and(|e| e.to_lowercase().contains("budget")),
        "expected budget exceeded error, got {:?}",
        rep.error
    );
    let reached: mlua::Value = lua_rt.lua().globals().raw_get("SHOULD_NEVER_REACH").unwrap();
    assert!(reached.is_nil(), "mod must not continue after sticky cancellation!");
    let _ = fs::remove_dir_all(root);
}



#[test]
fn r3_regression_callback_errors_ctor_rollback_action_rollback_client_exclusion_and_resolvefilepath() {
    let root = unique_temp_dir("r3_reg");
    let workshop_dir = root.join("workshop/content/322330");

    // 1. Failing mod registering AddClassPostConstruct, AddAction, AddComponentAction -> MUST rollback all!
    let fail_mod = workshop_dir.join("300001");
    fs::create_dir_all(&fail_mod).unwrap();
    fs::write(
        fail_mod.join("modinfo.lua"),
        "name='Fail Rollback'\nversion='1'\napi_version_dst=10\ndst_compatible=true\npriority=10\n",
    )
    .unwrap();
    fs::write(
        fail_mod.join("modmain.lua"),
        r#"
AddClassPostConstruct("fake_cls", function(self)
    GLOBAL.FAILED_CTOR_FIRED = true
end)
AddAction("FAIL_ACT", "Fail Action", function() return true end)
AddComponentAction("SCENE", "inspectable", function()
    GLOBAL.FAILED_CA_FIRED = true
end)
error("boom_after_registrations")
"#,
    )
    .unwrap();

    // 2. Healthy mod whose callback throws -> MUST show up immediately in `runtime.report()`!
    let cb_err_mod = workshop_dir.join("300002");
    fs::create_dir_all(&cb_err_mod).unwrap();
    fs::write(
        cb_err_mod.join("modinfo.lua"),
        "name='Callback Err Mod'\nversion='1'\napi_version_dst=10\ndst_compatible=true\npriority=5\n",
    )
    .unwrap();
    fs::write(
        cb_err_mod.join("modmain.lua"),
        r#"
AddClassPostConstruct("fake_cls", function(self)
    self.surviving_ctor_ok = true
end)
AddSimPostInit(function()
    error("live_callback_boom")
end)
"#,
    )
    .unwrap();

    // 3. Client-only mod -> excluded when `with_client_only_mods(false)`.
    let client_mod = workshop_dir.join("300003");
    fs::create_dir_all(&client_mod).unwrap();
    fs::write(
        client_mod.join("modinfo.lua"),
        "name='Client Only Mod'\nversion='1'\napi_version_dst=10\ndst_compatible=true\nclient_only_mod=true\npriority=1\n",
    )
    .unwrap();
    fs::write(
        client_mod.join("modmain.lua"),
        "GLOBAL.CLIENT_MOD_RAN = true\n",
    )
    .unwrap();

    let install = make_minimal_install(&root);
    let mut vfs = VirtualFs::open(install).unwrap();
    let mut mod_rt = WorkshopModRuntime::from_workshop_dir(&workshop_dir, None)
        .unwrap()
        .with_client_only_mods(false);
    mod_rt.mount_into_vfs(&mut vfs).unwrap();
    let vfs = Arc::new(vfs);
    let provider: Arc<dyn ScriptProvider> = Arc::clone(&vfs) as Arc<dyn ScriptProvider>;
    let lua_rt = LuaRuntime::new(provider).unwrap();
    let lua = lua_rt.lua();

    // Seed fake class table, official-like `modutil` marker, action registries, and AddComponentAction recorder.
    lua.load(
        r#"
        ACTIONS = {}
        ACTION_MOD_IDS = {}
        MOD_ACTIONS_BY_ACTION_CODE = {}
        STRINGS = { ACTIONS = {} }
        COMMITTED_COMP_ACTIONS = {}
        function AddComponentAction(atype, comp, fn, mn)
            table.insert(COMMITTED_COMP_ACTIONS, { atype = atype, comp = comp, mn = mn })
        end
        FAKE_CLS = { _ctor = function(self) self.base_init = true end }
        package.loaded.fake_cls = FAKE_CLS
        package.loaded.modutil = { InsertPostInitFunctions = function(env)
            env.postinitfns = { GamePostInit = {}, SimPostInit = {}, PrefabPostInit = {}, PrefabPostInitAny = {}, ComponentPostInit = {}, ClassPostConstruct = {} }
            env.postinitdata = {}
            env.AddAction = function(id, str, fn)
                ACTIONS[id] = { id = id, str = str, fn = fn, mod_name = env.modname }
                ACTION_MOD_IDS[env.modname] = { id }
                MOD_ACTIONS_BY_ACTION_CODE[env.modname] = { [1] = ACTIONS[id] }
                STRINGS.ACTIONS[id] = str
            end
            env.AddClassPostConstruct = function() end
            env.AddGlobalClassPostConstruct = function() end
            env.AddPrefabPostInit = function() end
            env.AddPrefabPostInitAny = function() end
            env.AddPlayerPostInit = function() end
            env.AddComponentPostInit = function() end
            env.AddSimPostInit = function(fn) table.insert(env.postinitfns.SimPostInit, fn) end
            env.AddGamePostInit = function(fn) table.insert(env.postinitfns.GamePostInit, fn) end
        end }
        "#,
    )
    .exec()
    .unwrap();

    mod_rt.load_into_lua(lua, vfs).unwrap();
    let _ = mod_rt.fire_post_inits(lua, None);

    // P1-02: live callback error MUST be present in `mod_rt.report()`.
    let rep_cb = mod_rt.report().find("300002").expect("cb err mod report");
    assert!(
        rep_cb.callback_errors.iter().any(|e| e.contains("live_callback_boom")),
        "expected live_callback_boom in report(), got {rep_cb:?}"
    );
    assert!(mod_rt.report().total_errors >= 2);

    // P1-03, P1-04, P2-04, P2-05 assertions.
    let ok: bool = lua
        .load(
            r#"
            -- Instantiate FAKE_CLS: failed mod ctor MUST NOT fire, surviving mod MUST fire!
            local inst = {}
            FAKE_CLS._ctor(inst)
            assert(inst.base_init == true)
            assert(inst.surviving_ctor_ok == true)
            assert(FAILED_CTOR_FIRED == nil, "failed mod ctor hook leaked!")

            -- ALL action & component-action registries rolled back!
            assert(ACTIONS.FAIL_ACT == nil, "ACTIONS.FAIL_ACT leaked!")
            assert(STRINGS.ACTIONS.FAIL_ACT == nil, "STRINGS.ACTIONS.FAIL_ACT leaked!")
            assert(ACTION_MOD_IDS["workshop-300001"] == nil, "ACTION_MOD_IDS leaked!")
            assert(MOD_ACTIONS_BY_ACTION_CODE["workshop-300001"] == nil, "MOD_ACTIONS_BY_ACTION_CODE leaked!")
            assert(#COMMITTED_COMP_ACTIONS == 0, "failed mod AddComponentAction leaked!")

            -- Client-only mod excluded!
            assert(CLIENT_MOD_RAN == nil, "client-only mod must not run when disabled!")
            assert(#ModManager:GetServerModsNames() == 1 and ModManager:GetServerModsNames()[1] == "workshop-300002")

            -- resolvefilepath must NOT fabricate missing paths!
            local r_ok, r_err = pcall(function() resolvefilepath("does/not/exist.tex") end)
            assert(not r_ok and tostring(r_err):find("Could not find", 1), "resolvefilepath fabricated fake path!")
            assert(softresolvefilepath("does/not/exist.tex") == nil)
            return true
            "#,
        )
        .eval()
        .unwrap();
    assert!(ok);
    let _ = fs::remove_dir_all(root);
}



#[test]
fn real_steam_workshop_five_popular_mods_e2e() {
    let require_steam = std::env::var("OPENDST_REQUIRE_STEAM_MODS").as_deref() == Ok("1");
    let Ok(install) = DstInstallation::discover() else {
        if require_steam {
            panic!("OPENDST_REQUIRE_STEAM_MODS=1 but Steam DST installation not found");
        }
        eprintln!("SKIP: Steam Don't Starve Together installation not found");
        return;
    };
    let Some(workshop_root) = discover_workshop_root(&install) else {
        if require_steam {
            panic!("OPENDST_REQUIRE_STEAM_MODS=1 but Steam Workshop 322330 directory not found");
        }
        eprintln!("SKIP: Steam Workshop 322330 directory not found");
        return;
    };

    // P2-08: require Show Me (New) (`2287303119`) explicitly (no fallback to Origin).
    let show_me_id = "2287303119";
    let target_ids = [
        "1185229307", // Epic Healthbar
        "376333686",  // Combined Status
        "351325790",  // Geometric Placement
        show_me_id,   // Show Me (New)
        "1365141672", // Too Many Items Plus
    ];
    for id in target_ids {
        if !workshop_root.join(id).join("modinfo.lua").is_file() {
            if require_steam {
                panic!(
                    "OPENDST_REQUIRE_STEAM_MODS=1 but target workshop mod {id} missing under {}",
                    workshop_root.display()
                );
            }
            eprintln!("SKIP: target workshop mod {id} missing under {}", workshop_root.display());
            return;
        }
    }

    let mut vfs = VirtualFs::open(install).expect("open read-only Steam VFS");
    let mut mod_rt = WorkshopModRuntime::from_workshop_dir(&workshop_root, Some(&target_ids))
        .expect("scan 5 target real Workshop mods")
        .with_client_only_mods(true)
        // Official documented option in 351325790/modinfo.lua:270 — avoids `GetPlayer().HUD`
        // access in `PlacerPostInit` (`modmain.lua:1194`) on headless servers without a client HUD.
        .with_config_override(
            "351325790",
            ModConfigOverride::new().with_bool("CONTROLLEROFFSET", true),
        );
    assert_eq!(mod_rt.mods().len(), 5, "expected all 5 target mods discovered");
    mod_rt.mount_into_vfs(&mut vfs).expect("mount 5 mods in VFS");
    let vfs = Arc::new(vfs);

    let wg_cfg = WorldGenConfig::forest(20261226);
    let srv_cfg = DedicatedServerConfig {
        shard_kind: ShardKind::Master,
        shard_id: "1".to_string(),
        session_id: "M44_WORKSHOP_E2E".to_string(),
        world_save_lua: "m44_e2e_forest.lua".to_string(),
        world_name: "M44-Workshop-E2E".to_string(),
        seed: 20261226,
    };

    let mut host = ModdedSimHost::boot_from_worldgen(vfs, &wg_cfg, &srv_cfg, mod_rt)
        .expect("boot official Steam scripts.zip with 5 real Workshop mods");

    let report = host.mod_report().clone();
    println!(
        "M44_MOD_RUNTIME_REPORT={}",
        serde_json::to_string_pretty(&report).unwrap()
    );

    assert_eq!(report.mods.len(), 5);
    for m in &report.mods {
        println!(
            "MOD {} ({}) prio={} ver={} modinfo={} modmain={} prefab_pi={} comp_pi={} class_pc={} sim_pi={} game_pi={} player_pi={} assets={} keys={} err={:?}",
            m.workshop_id,
            m.title,
            m.priority,
            m.version,
            m.modinfo_loaded,
            m.modmain_loaded,
            m.prefab_postinits,
            m.component_postinits,
            m.class_postconstructs,
            m.sim_postinits,
            m.game_postinits,
            m.player_postinits,
            m.assets_registered,
            m.key_handlers_added,
            m.error
        );
        assert!(m.modinfo_loaded, "modinfo failed for {}: {:?}", m.workshop_id, m.error);
        assert!(m.modmain_loaded, "modmain failed for {}: {:?}", m.workshop_id, m.error);
        assert!(m.error.is_none(), "mod {} had error: {:?}", m.workshop_id, m.error);
    }

    let total_hooks = report.total_prefab_postinits
        + report.total_component_postinits
        + report.total_class_postconstructs
        + report.total_sim_postinits
        + report.total_game_postinits
        + report.total_player_postinits;
    assert!(total_hooks > 0, "expected real workshop mod hooks registered, got 0");
    assert_eq!(report.total_errors, 0, "expected 0 total errors: {:?}", report.postinit_errors);

    // Explicit per-mod hook/asset regression assertions.
    let eh = report.find("1185229307").expect("Epic Healthbar");
    assert!(eh.prefab_postinits >= 4 && eh.component_postinits >= 4 && eh.assets_registered >= 2 && eh.prefab_files_registered >= 1, "{eh:?}");
    let sm = report.find(show_me_id).expect("Show Me");
    assert!(sm.prefab_postinits >= 100 && sm.component_postinits >= 3 && sm.class_postconstructs >= 9 && sm.sim_postinits >= 1, "{sm:?}");
    let cs = report.find("376333686").expect("Combined Status");
    assert!(cs.class_postconstructs >= 10 && cs.assets_registered >= 5, "{cs:?}");
    let gp = report.find("351325790").expect("Geometric Placement");
    assert!(gp.prefab_postinits >= 4 && gp.component_postinits >= 2 && gp.class_postconstructs >= 2 && gp.assets_registered >= 28 && gp.key_handlers_added >= 3, "{gp:?}");
    let tm = report.find("1365141672").expect("Too Many Items Plus");
    assert!(tm.class_postconstructs >= 1 && tm.assets_registered >= 8, "{tm:?}");

    // P1-01 & P2-08: verify AND actually spawn all 5 real Workshop prefabs.
    let mod_prefabs_ok: String = host
        .runtime()
        .lua()
        .load(
            r#"
            local names = { "epichealth_proxy", "buildgridplacer", "till_actiongridplacer", "lhr_range_indicator", "ocep_range_indicator" }
            local missing = {}
            for _, name in ipairs(names) do
                if Prefabs[name] == nil then
                    table.insert(missing, name)
                end
            end
            if #missing > 0 then
                return "missing:" .. table.concat(missing, ",")
            end
            for _, name in ipairs(names) do
                local inst = SpawnPrefab(name)
                if inst == nil or not inst:IsValid() then
                    return "spawn_failed:" .. name
                end
                if name == "till_actiongridplacer" then
                    if inst.components == nil or inst.components.placer == nil or inst.components.placer.placertype ~= "buildgridplacer" then
                        return "placer_postinit_not_applied"
                    end
                end
                inst:Remove()
            end
            return "ok"
            "#,
        )
        .eval()
        .expect("check and spawn registered Workshop prefabs");
    assert_eq!(mod_prefabs_ok, "ok", "Workshop prefab check failed: {mod_prefabs_ok}");

    // P2-03: verify `ms_playerspawn` is emitted strictly ONCE during official `spawn_player`.
    host.runtime()
        .lua()
        .load(
            r#"
            _G._M44_SPAWN_COUNT = 0
            TheWorld:ListenForEvent("ms_playerspawn", function(_src, _data)
                _G._M44_SPAWN_COUNT = _G._M44_SPAWN_COUNT + 1
            end)
            "#,
        )
        .exec()
        .expect("install ms_playerspawn counter");

    // Spawn Wilson + a boss entity (deerclops) to exercise real prefab/component/player postinits.
    let wilson_guid = host
        .spawn_player("wilson", "KU_M44_WILSON", "Wilson")
        .expect("spawn Wilson with 5 mods active");
    let spawn_count: i64 = host
        .runtime()
        .lua()
        .load("return _G._M44_SPAWN_COUNT")
        .eval()
        .expect("read _M44_SPAWN_COUNT");
    assert_eq!(spawn_count, 1, "ms_playerspawn must fire strictly once, got {spawn_count}");

    // P1-03 & P1-05: force a mid-constructor failure AFTER creating a native netvar, inserting
    // into `AllPlayers`, and deleting `Ents[guid]` — verify Lua, native entity, NumEnts, AND netvar rollback!
    let (pre_all, pre_ents, pre_num_ents): (i64, i64, i64) = host
        .runtime()
        .lua()
        .load(
            r#"
            RegisterPrefabs(Prefab("m44_fail_player", function()
                local inst = CreateEntity()
                inst.entity:AddTransform()
                inst._m44_nv = net_int(inst.GUID, "m44.fail_nv", "m44_fail_nv_dirty")
                inst._m44_nv:set(42)
                table.insert(AllPlayers, inst)
                rawset(_G, "_M44_FAIL_GUID", inst.GUID)
                Ents[inst.GUID] = nil
                error("m44_mid_ctor_boom")
            end))
            local n = 0; for _ in pairs(Ents) do n = n + 1 end
            return #AllPlayers, n, rawget(_G, "NumEnts") or 0
            "#,
        )
        .eval()
        .expect("register m44_fail_player");
    let pre_clients = host.bridge().state.lock().unwrap().connected_clients.len();
    let pre_native_live = host.bridge().entities.lock().unwrap().live_count();
    let pre_netvars = host.bridge().netvars.lock().unwrap().len();
    let fail_res = host.spawn_player("m44_fail_player", "KU_M44_FAIL", "FailPlayer");
    let fail_err = fail_res.expect_err("expected mid-constructor spawn failure").to_string();
    assert!(fail_err.contains("m44_mid_ctor_boom"), "unexpected fail error: {fail_err}");
    let (post_all, post_ents, post_num_ents, fail_guid): (i64, i64, i64, i64) = host
        .runtime()
        .lua()
        .load("local n = 0; for _ in pairs(Ents) do n = n + 1 end; return #AllPlayers, n, rawget(_G, 'NumEnts') or 0, rawget(_G, '_M44_FAIL_GUID') or 0")
        .eval()
        .expect("read post-rollback counts");
    let post_clients = host.bridge().state.lock().unwrap().connected_clients.len();
    let post_native_live = host.bridge().entities.lock().unwrap().live_count();
    let post_netvars = host.bridge().netvars.lock().unwrap().len();
    let fail_guid_live = host
        .bridge()
        .entities
        .lock()
        .unwrap()
        .is_valid(fail_guid as u32);
    assert!(fail_guid > 0 && !fail_guid_live, "failed GUID {fail_guid} still live in native EntityStore");
    let update_clean: bool = host
        .runtime()
        .lua()
        .load(
            r#"
            local g = rawget(_G, "_M44_FAIL_GUID") or 0
            for _, tname in ipairs({ "UpdatingEnts", "NewUpdatingEnts", "WallUpdatingEnts", "NewWallUpdatingEnts", "StaticUpdatingEnts", "NewStaticUpdatingEnts" }) do
                local t = rawget(_G, tname)
                if type(t) == "table" and t[g] ~= nil then return false end
            end
            return Ents[g] == nil
            "#,
        )
        .eval()
        .expect("check update tables after rollback");
    assert!(update_clean, "failed GUID leaked into Ents or update registries");
    assert_eq!(
        (post_all, post_ents, post_num_ents, post_clients, post_native_live, post_netvars),
        (pre_all, pre_ents, pre_num_ents, pre_clients, pre_native_live, pre_netvars),
        "orphaned player/entity/NumEnts/netvar left after mid-constructor failure!"
    );

    // R8 P2-4: force `ent:Remove()` to run `OnRemoveEntity(guid)` (decrementing `NumEnts` and
    // clearing `Ents[guid]`) and THEN throw before native retire — assert zero double-decrement!
    let pre_num2: i64 = host
        .runtime()
        .lua()
        .load(
            r#"
            RegisterPrefabs(Prefab("m44_fail_throw_remove", function()
                local inst = CreateEntity()
                inst.entity:AddTransform()
                rawset(_G, "_M44_THROW_RM_GUID", inst.GUID)
                inst.Remove = function(self)
                    OnRemoveEntity(self.GUID)
                    Ents[self.GUID] = nil
                    error("m44_remove_threw")
                end
                error("m44_ctor_then_throw_remove")
            end))
            return rawget(_G, "NumEnts") or 0
            "#,
        )
        .eval()
        .expect("register m44_fail_throw_remove");
    let fail_res2 = host.spawn_player("m44_fail_throw_remove", "KU_M44_RM", "FailRm");
    assert!(fail_res2.is_err(), "expected spawn failure when ctor throws");
    let (post_num2, rm_guid): (i64, i64) = host
        .runtime()
        .lua()
        .load("return rawget(_G, 'NumEnts') or 0, rawget(_G, '_M44_THROW_RM_GUID') or 0")
        .eval()
        .expect("read NumEnts after throwing Remove");
    assert_eq!(post_num2, pre_num2, "NumEnts double-decremented when ent:Remove() threw!");
    assert!(
        rm_guid > 0 && !host.bridge().entities.lock().unwrap().is_valid(rm_guid as u32),
        "entity {rm_guid} stayed live after throwing Remove"
    );

    // P2-09: verify compatible `RunInSandboxSafeCatchInfiniteLoops` stays installed after `util.lua`.
    let (sb_ok, sb_val): (bool, i64) = host
        .runtime()
        .lua()
        .load(r#"return RunInSandboxSafeCatchInfiniteLoops("return 42")"#)
        .eval()
        .expect("RunInSandboxSafeCatchInfiniteLoops return 42");
    assert!(sb_ok && sb_val == 42, "sandbox returned ({sb_ok}, {sb_val})");
    let (loop_ok, loop_err): (bool, String) = host
        .runtime()
        .lua()
        .load(r#"return RunInSandboxSafeCatchInfiniteLoops("while true do end", nil, 5000)"#)
        .eval()
        .expect("RunInSandboxSafeCatchInfiniteLoops loop abort");
    assert!(!loop_ok && !loop_err.is_empty(), "infinite loop must abort cleanly: ({loop_ok}, {loop_err})");

    // P1-01 hard E2E proof: spawn real `deerclops` and verify Epic Healthbar's hook actually
    // ran under LuaJIT 2.1 (no `unpack(arg)` crash) and attached `epichealth_proxy`!
    let boss_status: String = host
        .runtime()
        .lua()
        .load(
            r#"
            local b = SpawnPrefab("deerclops")
            if b == nil or not b:IsValid() then return "boss_spawn_failed" end
            if b.epichealth == nil then return "missing_epichealth:is_epic=" .. tostring(b:HasTag("epic")) .. ":IsEpic=" .. tostring(b.IsEpic) end
            if not b.epichealth:IsValid() then return "invalid_epichealth" end
            if b.epichealth.prefab ~= "epichealth_proxy" then return "wrong_prefab:" .. tostring(b.epichealth.prefab) end
            return "ok"
            "#,
        )
        .eval()
        .expect("spawn deerclops with 5 mods active");
    assert_eq!(boss_status, "ok", "Epic Healthbar live Deerclops hook failed: {boss_status}");

    // Tick 30 frames (1 full second) with zero Lua runtime errors.
    let tel = host
        .step_ticks(30, Some(wilson_guid))
        .unwrap_or_else(|e| panic!("step 30 ticks with 5 real Workshop mods failed: {e:?}"));
    // P1-02: re-check live report AFTER boot + spawn + ticks!
    let live_after = host.mod_report();
    assert_eq!(live_after.total_errors, 0, "callback errors after ticks: {live_after:?}");
    for m in &live_after.mods {
        assert!(m.callback_errors.is_empty(), "mod {} callback_errors: {:?}", m.workshop_id, m.callback_errors);
    }
    println!(
        "M44_SIM_TELEMETRY ticks={} ents={} rust_ents={} phase={} season={}",
        tel.ticks_executed, tel.num_ents_lua, tel.live_entities_rust, tel.world_phase, tel.world_season
    );
    assert_eq!(tel.ticks_executed, 30);
    assert!(tel.num_ents_lua > 500);
}

#[test]
fn r4_regression_brain_rpc_action_deep_comp_flush_err_cap_server_mods_and_subdir_resolve() {
    let root = unique_temp_dir("r4_reg");
    let install = make_minimal_install(&root);

    // Mod 1: failing mod registering preloaded brain hook, RPC handlers, in-place Action mutation.
    let fail_dir = root.join("workshop/810001");
    fs::create_dir_all(&fail_dir).unwrap();
    fs::write(
        fail_dir.join("modinfo.lua"),
        r#"
name = "FailBrainRpc"
version = "1.0"
author = "Test"
priority = 10
api_version = 10
dst_compatible = true
all_clients_require_mod = true
"#,
    )
    .unwrap();
    fs::write(
        fail_dir.join("modmain.lua"),
        r#"
AddBrainPostInit("m44_testbrain", function() _G.BAD_BRAIN_FIRED = true end)
AddModRPCHandler("M44NS", "ServerOp", function() _G.BAD_RPC_FIRED = true return 123 end)
AddClientModRPCHandler("M44NS", "ClientOp", function() _G.BAD_CRPC_FIRED = true end)
AddShardModRPCHandler("M44NS", "ShardOp", function() _G.BAD_SRPC_FIRED = true end)
-- P2-01: mutate existing action table in place, then fail.
local ex = GLOBAL.ACTIONS.EXISTING
ex.str = "MUTATED"
ex.fn = function() _G.BAD_ACTION_FIRED = true end
AddAction(ex)
error("r4_fail_after_hooks")
"#,
    )
    .unwrap();

    // Mod 2: client-only mod verifying P2-05 (excluded from TheNet:GetServerModNames) + P2-06 subdir resolve.
    let cli_dir = root.join("workshop/810002");
    fs::create_dir_all(cli_dir.join("anim")).unwrap();
    write_stored_zip(&cli_dir.join("anim/buildgridplacer.zip"), &[]);
    fs::write(
        cli_dir.join("modinfo.lua"),
        r#"
name = "ClientOnlyMod"
version = "1.0"
author = "Test"
priority = 5
api_version = 10
dst_compatible = true
client_only_mod = true
"#,
    )
    .unwrap();
    fs::write(cli_dir.join("modmain.lua"), "return true\n").unwrap();

    // Mod 3: failing AddComponentAction flush (P2-02: 2nd call throws, 1st partial write must roll back!).
    let ca_dir = root.join("workshop/810003");
    fs::create_dir_all(&ca_dir).unwrap();
    fs::write(
        ca_dir.join("modinfo.lua"),
        r#"
name = "FailCompAction"
version = "1.0"
author = "Test"
priority = 2
api_version = 10
dst_compatible = true
all_clients_require_mod = true
"#,
    )
    .unwrap();
    fs::write(
        ca_dir.join("modmain.lua"),
        r#"
AddComponentAction("SCENE", "comp_ok", function() end)
AddComponentAction("SCENE", "comp_boom", function() end)
"#,
    )
    .unwrap();

    // Mod 4: server mod verifying P2-02 immediate post-commit AddComponentAction + P2-03 >32 error cap!
    let srv_dir = root.join("workshop/810004");
    fs::create_dir_all(&srv_dir).unwrap();
    fs::write(
        srv_dir.join("modinfo.lua"),
        r#"
name = "ServerCapMod"
version = "1.0"
author = "Test"
priority = 1
api_version = 10
dst_compatible = true
all_clients_require_mod = true
"#,
    )
    .unwrap();
    fs::write(
        srv_dir.join("modmain.lua"),
        r#"
AddPrefabPostInit("spam_err", function() error("spam_boom") end)
AddSimPostInit(function()
    AddComponentAction("SCENE", "post_commit_comp", function() _G.POST_COMMIT_CA_OK = true end)
end)
"#,
    )
    .unwrap();

    let mut vfs = VirtualFs::open(install).unwrap();
    let mut mod_rt = WorkshopModRuntime::from_workshop_dir(&root.join("workshop"), None)
        .unwrap()
        .with_client_only_mods(true);
    mod_rt.mount_into_vfs(&mut vfs).unwrap();
    let vfs = Arc::new(vfs);
    let lua_rt = LuaRuntime::new(Arc::clone(&vfs) as Arc<dyn ScriptProvider>).unwrap();
    let lua = lua_rt.lua();

    lua.load(
        r#"
        _G.ACTIONS = { EXISTING = { id = "EXISTING", str = "Original", fn = function() return "orig" end } }
        _G.STRINGS = { ACTIONS = { EXISTING = "Original" } }
        _G.ACTION_MOD_IDS = {}
        _G.MOD_ACTIONS_BY_ACTION_CODE = {}
        _G.MOD_COMPONENT_ACTIONS = {}
        _G.MOD_ACTION_COMPONENT_NAMES = {}
        _G.MOD_ACTION_COMPONENT_IDS = {}
        _G.MOD_RPC = {}; _G.MOD_RPC_HANDLERS = {}
        _G.CLIENT_MOD_RPC = {}; _G.CLIENT_MOD_RPC_HANDLERS = {}
        _G.SHARD_MOD_RPC = {}; _G.SHARD_MOD_RPC_HANDLERS = {}
        _G.TheNet = { GetServerModNames = function() return {} end }
        _G.TheSim = { GetModDirectoryNames = function() return {} end }
        local brain = { modpostinitfns = {} }
        package.loaded["brains/m44_testbrain"] = brain
        _G.TEST_BRAIN = brain
        function AddComponentAction(atype, comp, fn, mn)
            if comp == "comp_boom" then error("ca_flush_boom") end
            if MOD_COMPONENT_ACTIONS[mn] == nil then
                MOD_COMPONENT_ACTIONS[mn] = { [atype] = {} }
                MOD_ACTION_COMPONENT_NAMES[mn] = {}
                MOD_ACTION_COMPONENT_IDS[mn] = {}
            end
            MOD_COMPONENT_ACTIONS[mn][atype][comp] = fn
            table.insert(MOD_ACTION_COMPONENT_NAMES[mn], comp)
            MOD_ACTION_COMPONENT_IDS[mn][comp] = #MOD_ACTION_COMPONENT_NAMES[mn]
        end
        function AddModRPCHandler(ns, name, fn)
            MOD_RPC[ns] = MOD_RPC[ns] or {}; MOD_RPC_HANDLERS[ns] = MOD_RPC_HANDLERS[ns] or {}
            table.insert(MOD_RPC_HANDLERS[ns], fn)
            MOD_RPC[ns][name] = { namespace = ns, id = #MOD_RPC_HANDLERS[ns] }
        end
        function AddClientModRPCHandler(ns, name, fn)
            CLIENT_MOD_RPC[ns] = CLIENT_MOD_RPC[ns] or {}; CLIENT_MOD_RPC_HANDLERS[ns] = CLIENT_MOD_RPC_HANDLERS[ns] or {}
            table.insert(CLIENT_MOD_RPC_HANDLERS[ns], fn)
            CLIENT_MOD_RPC[ns][name] = { namespace = ns, id = #CLIENT_MOD_RPC_HANDLERS[ns] }
        end
        function AddShardModRPCHandler(ns, name, fn)
            SHARD_MOD_RPC[ns] = SHARD_MOD_RPC[ns] or {}; SHARD_MOD_RPC_HANDLERS[ns] = SHARD_MOD_RPC_HANDLERS[ns] or {}
            table.insert(SHARD_MOD_RPC_HANDLERS[ns], fn)
            SHARD_MOD_RPC[ns][name] = { namespace = ns, id = #SHARD_MOD_RPC_HANDLERS[ns] }
        end
        "#,
    )
    .exec()
    .unwrap();

    mod_rt.load_into_lua(lua, Arc::clone(&vfs)).unwrap();
    mod_rt.fire_post_inits(lua, None).unwrap();

    // P1-02 & P2-01 & P2-02 & P2-05 & P2-06 assertions.
    let ok: bool = lua
        .load(
            r#"
            assert(#_G.TEST_BRAIN.modpostinitfns == 0, "preloaded brain hook leaked!")
            assert(MOD_RPC.M44NS == nil or MOD_RPC.M44NS.ServerOp == nil, "MOD_RPC leaked!")
            assert(CLIENT_MOD_RPC.M44NS == nil or CLIENT_MOD_RPC.M44NS.ClientOp == nil, "CLIENT_MOD_RPC leaked!")
            assert(SHARD_MOD_RPC.M44NS == nil or SHARD_MOD_RPC.M44NS.ShardOp == nil, "SHARD_MOD_RPC leaked!")
            assert(ACTIONS.EXISTING.str == "Original", "deep action snapshot did not restore str: " .. tostring(ACTIONS.EXISTING.str))
            assert(ACTIONS.EXISTING.fn() == "orig", "deep action snapshot did not restore fn!")
            assert(MOD_COMPONENT_ACTIONS["workshop-810003"] == nil, "partial component action flush leaked!")
            assert(MOD_COMPONENT_ACTIONS["workshop-810004"] ~= nil and MOD_COMPONENT_ACTIONS["workshop-810004"].SCENE.post_commit_comp ~= nil, "post-commit AddComponentAction did not register immediately!")
            -- P2-05: TheNet:GetServerModNames excludes client_only_mod 810002.
            local srv = TheNet:GetServerModNames()
            assert(#srv == 1 and srv[1] == "workshop-810004", "GetServerModNames leaked client mod!")
            local all = TheSim:GetModDirectoryNames()
            assert(#all == 2, "GetModDirectoryNames should include both committed mods!")
            -- P2-06: subdir search_first_path resolution + reject script alias lookup.
            local rp = resolvefilepath("buildgridplacer.zip", false, "mods/workshop-810002/anim/")
            assert(rp == "mods/workshop-810002/anim/buildgridplacer.zip", "unexpected resolved path: " .. tostring(rp))
            local alias_ok = pcall(function() return resolvefilepath("empty") end)
            assert(not alias_ok, "resolvefilepath should reject nonexistent asset alias!")
            -- P2-03: trigger 40 callback errors and verify total_errors counts all 40!
            local spam_fns = ModManager:GetPostInitFns("PrefabPostInit", "spam_err")
            assert(#spam_fns == 1)
            for i = 1, 40 do spam_fns[1]() end
            return true
            "#,
        )
        .eval()
        .unwrap();
    assert!(ok);

    let live = mod_rt.sync_report();
    let cap_mod = live.find("810004").expect("ServerCapMod");
    assert_eq!(cap_mod.callback_errors.len(), 32);
    assert_eq!(cap_mod.total_callback_errors, 40);
    assert!(cap_mod.errors_truncated);
    assert!(live.errors_truncated);
    assert!(live.total_errors >= 42, "expected 2 load errors + 40 callback errors, got {}", live.total_errors);
    assert!(live.find("810003").unwrap().error.is_some());

    let _ = fs::remove_dir_all(root);
}

#[test]
fn r5_regression_local_ca_mixed_rpc_input_prefab_isolation_exact_exists_and_authoritative_modinfo() {
    let root = unique_temp_dir("r5_reg");
    let install = make_minimal_install(&root);
    let workshop = root.join("workshop");

    // Mod 1 (P1-02 / P2-01 / P2-08): faithful modutil fixture, verifies preloaded brain &
    // mixed-case RPC EXIST before throwing, mutates shared nested action ref, then fails!
    let m1 = workshop.join("910001");
    fs::create_dir_all(&m1).unwrap();
    fs::write(
        m1.join("modinfo.lua"),
        "name='FailR5'\nversion='1'\napi_version_dst=10\ndst_compatible=true\npriority=10\n",
    )
    .unwrap();
    fs::write(
        m1.join("modmain.lua"),
        r#"
AddBrainPostInit("r5_brain", function() GLOBAL.BAD_BRAIN = true end)
GLOBAL.PRE_BRAIN_COUNT = #GLOBAL.package.loaded["brains/r5_brain"].modpostinitfns
AddModRPCHandler("ShowMe", "MixedCaseRpc", function() GLOBAL.BAD_RPC = true end)
GLOBAL.PRE_RPC_PRESENT = (GLOBAL.MOD_RPC.showme ~= nil and GLOBAL.MOD_RPC.showme.mixedcaserpc ~= nil)
AddClientModRPCHandler("ShowMe", "MixedClient", function() end)
AddShardModRPCHandler("ShowMe", "MixedShard", function() end)
-- P2-08: mutate a shared nested table held by a surviving external reference.
GLOBAL.ACTIONS.SHARED_ACT.shared.tag = "mutated"
GLOBAL.ACTIONS.SHARED_ACT.cycle.self_ref = nil
error("r5_fail_after_verified_install")
"#,
    )
    .unwrap();

    // Mod 2 (P1-01): fails on 2nd AddComponentAction flush inside REAL local-upvalue registry!
    let m2 = workshop.join("910002");
    fs::create_dir_all(&m2).unwrap();
    fs::write(
        m2.join("modinfo.lua"),
        "name='FailLocalCA'\nversion='1'\napi_version_dst=10\ndst_compatible=true\npriority=8\n",
    )
    .unwrap();
    fs::write(
        m2.join("modmain.lua"),
        r#"
AddComponentAction("SCENE", "ok_first", function() end)
AddComponentAction("SCENE", "boom_second", function() end)
"#,
    )
    .unwrap();

    // Mod 3 (P1-03 + P2-07): dead conditional branch in modinfo MUST NOT retain static scanner flags!
    let m3 = workshop.join("910003");
    fs::create_dir_all(&m3).unwrap();
    fs::write(
        m3.join("modinfo.lua"),
        r#"
name = "AuthModInfo"
if false then
    client_only_mod = true
    dst_compatible = false
    priority = 999
end
"#,
    )
    .unwrap();
    fs::write(
        m3.join("modmain.lua"),
        r#"
AddSimPostInit(function()
    GLOBAL.TheInput:AddTextInputHandler(function() error("r5_text_input_boom") end)
    GLOBAL.TheInput:AddMouseButtonHandler(function() end)
    GLOBAL.TheInput:AddMoveHandler(function() end)
    GLOBAL.TheInput:AddControlMappingHandler(function() end)
    GLOBAL.TheInput:AddGestureHandler("swipe", function() end)
end)
"#,
    )
    .unwrap();

    // Verify P2-07 authoritative modinfo evaluation (static scanner sees dead branch, Lua wins!).
    let mut rt_auth = WorkshopModRuntime::from_workshop_dir(&workshop, Some(&["910003"])).unwrap();
    rt_auth.evaluate_and_sort_modinfos();
    let m3_meta = &rt_auth.mods()[0];
    assert!(!m3_meta.client_only_mod, "dead branch leaked client_only_mod=true");
    assert!(!m3_meta.dst_compatible, "dead branch leaked dst_compatible=true or missed default false");
    assert_eq!(m3_meta.priority, 0.0, "dead branch leaked priority=999");

    // Run Mods 1, 2, 3 together with faithful `package.loaded.modutil`, local-upvalue
    // `AddComponentAction`, and case-normalizing RPC metatables matching official DST!
    let mut vfs = VirtualFs::open(install).unwrap();
    let mut mod_rt = WorkshopModRuntime::from_workshop_dir(&workshop, None)
        .unwrap()
        .with_client_only_mods(true);
    mod_rt.mount_into_vfs(&mut vfs).unwrap();
    let vfs = Arc::new(vfs);
    let lua_rt = LuaRuntime::new(Arc::clone(&vfs) as Arc<dyn ScriptProvider>).unwrap();
    let lua = lua_rt.lua();

    lua.load(
        r#"
        local shared = { tag = "orig" }
        local cyc = {}
        cyc.self_ref = cyc
        _G.EXT_SHARED_REF = shared
        _G.EXT_CYCLE_REF = cyc
        _G.ACTIONS = { SHARED_ACT = { id = "SHARED_ACT", shared = shared, cycle = cyc } }
        _G.STRINGS = { ACTIONS = {} }
        _G.ACTION_MOD_IDS = {}
        _G.MOD_ACTIONS_BY_ACTION_CODE = {}
        -- P1-01 (R6): official local-upvalue RPC rate limiter topology (NOT globals!).
        local RPC_QUEUE_RATE_LIMIT = 20
        local RPC_QUEUE_RATE_LIMIT_PER_MOD = 5
        _G.GET_LOCAL_RPC_LIMIT = function() return RPC_QUEUE_RATE_LIMIT end
        local function __index_lower(t, k) return rawget(t, string.lower(k)) end
        local function __newindex_lower(t, k, v) rawset(t, string.lower(k), v) end
        local function setmetadata(tab) setmetatable(tab, { __index = __index_lower, __newindex = __newindex_lower }) end
        _G.MOD_RPC = {}; _G.MOD_RPC_HANDLERS = {}
        _G.CLIENT_MOD_RPC = {}; _G.CLIENT_MOD_RPC_HANDLERS = {}
        _G.SHARD_MOD_RPC = {}; _G.SHARD_MOD_RPC_HANDLERS = {}
        setmetadata(MOD_RPC); setmetadata(MOD_RPC_HANDLERS)
        setmetadata(CLIENT_MOD_RPC); setmetadata(CLIENT_MOD_RPC_HANDLERS)
        setmetadata(SHARD_MOD_RPC); setmetadata(SHARD_MOD_RPC_HANDLERS)
        function AddModRPCHandler(ns, name, fn)
            if MOD_RPC[ns] == nil then
                MOD_RPC[ns] = {}; MOD_RPC_HANDLERS[ns] = {}
                setmetadata(MOD_RPC[ns]); setmetadata(MOD_RPC_HANDLERS[ns])
            end
            table.insert(MOD_RPC_HANDLERS[ns], fn)
            MOD_RPC[ns][name] = { namespace = ns, id = #MOD_RPC_HANDLERS[ns] }
            setmetadata(MOD_RPC[ns][name])
            RPC_QUEUE_RATE_LIMIT = RPC_QUEUE_RATE_LIMIT + RPC_QUEUE_RATE_LIMIT_PER_MOD
        end
        function AddClientModRPCHandler(ns, name, fn)
            if CLIENT_MOD_RPC[ns] == nil then
                CLIENT_MOD_RPC[ns] = {}; CLIENT_MOD_RPC_HANDLERS[ns] = {}
                setmetadata(CLIENT_MOD_RPC[ns]); setmetadata(CLIENT_MOD_RPC_HANDLERS[ns])
            end
            table.insert(CLIENT_MOD_RPC_HANDLERS[ns], fn)
            CLIENT_MOD_RPC[ns][name] = { namespace = ns, id = #CLIENT_MOD_RPC_HANDLERS[ns] }
            setmetadata(CLIENT_MOD_RPC[ns][name])
        end
        function AddShardModRPCHandler(ns, name, fn)
            if SHARD_MOD_RPC[ns] == nil then
                SHARD_MOD_RPC[ns] = {}; SHARD_MOD_RPC_HANDLERS[ns] = {}
                setmetadata(SHARD_MOD_RPC[ns]); setmetadata(SHARD_MOD_RPC_HANDLERS[ns])
            end
            table.insert(SHARD_MOD_RPC_HANDLERS[ns], fn)
            SHARD_MOD_RPC[ns][name] = { namespace = ns, id = #SHARD_MOD_RPC_HANDLERS[ns] }
            setmetadata(SHARD_MOD_RPC[ns][name])
        end

        -- P1-01: official local-upvalue registry topology (NOT globals!).
        local MOD_COMPONENT_ACTIONS = {}
        local MOD_ACTION_COMPONENT_NAMES = {}
        local MOD_ACTION_COMPONENT_IDS = {}
        _G.INSPECT_LOCAL_CA = function(mn) return MOD_COMPONENT_ACTIONS[mn] end
        function AddComponentAction(atype, comp, fn, mn)
            if comp == "boom_second" then error("local_ca_flush_boom") end
            if MOD_COMPONENT_ACTIONS[mn] == nil then
                MOD_COMPONENT_ACTIONS[mn] = { [atype] = {} }
                MOD_ACTION_COMPONENT_NAMES[mn] = {}
                MOD_ACTION_COMPONENT_IDS[mn] = {}
            end
            MOD_COMPONENT_ACTIONS[mn][atype][comp] = fn
            table.insert(MOD_ACTION_COMPONENT_NAMES[mn], comp)
            MOD_ACTION_COMPONENT_IDS[mn][comp] = #MOD_ACTION_COMPONENT_NAMES[mn]
        end

        -- P1-03: record all 5 newly intercepted `TheInput` handlers.
        _G.INPUT_CBS = {}
        local function rec_input(name)
            return function(_self, ...)
                local args = { ... }
                local cb = args[#args]
                _G.INPUT_CBS[name] = cb
                return { Remove = function() _G.INPUT_CBS[name] = nil end }
            end
        end
        _G.TheInput = {
            AddTextInputHandler = rec_input("text"),
            AddMouseButtonHandler = rec_input("mouse"),
            AddMoveHandler = rec_input("move"),
            AddControlMappingHandler = rec_input("map"),
            AddGestureHandler = rec_input("gesture"),
            AddKeyUpHandler = rec_input("ku"),
            AddKeyDownHandler = rec_input("kd"),
            AddKeyHandler = rec_input("k"),
            AddControlHandler = rec_input("ctrl"),
            AddGeneralControlHandler = rec_input("gctrl"),
        }

        local brain = { modpostinitfns = {} }
        package.loaded["brains/r5_brain"] = brain
        _G.R5_BRAIN = brain
        package.loaded.modutil = {
            InsertPostInitFunctions = function(env)
                env.postinitfns = { GamePostInit = {}, SimPostInit = {}, PrefabPostInit = {}, PrefabPostInitAny = {}, ComponentPostInit = {}, ClassPostConstruct = {} }
                env.postinitdata = {}
                env.AddBrainPostInit = function(b, fn) table.insert(package.loaded["brains/" .. b].modpostinitfns, fn) end
                env.AddModRPCHandler = AddModRPCHandler
                env.AddClientModRPCHandler = AddClientModRPCHandler
                env.AddShardModRPCHandler = AddShardModRPCHandler
                env.AddComponentAction = function(a, c, f) AddComponentAction(a, c, f, env.modname) end
                env.AddSimPostInit = function(fn) table.insert(env.postinitfns.SimPostInit, fn) end
                env.AddPrefabPostInit = function() end
                env.AddPrefabPostInitAny = function() end
                env.AddPlayerPostInit = function() end
                env.AddComponentPostInit = function() end
                env.AddGamePostInit = function() end
                env.AddClassPostConstruct = function() end
                env.AddGlobalClassPostConstruct = function() end
                env.AddAction = function() end
            end
        }
        "#,
    )
    .exec()
    .unwrap();

    mod_rt.load_into_lua(lua, Arc::clone(&vfs)).unwrap();
    mod_rt.fire_post_inits(lua, None).unwrap();

    let ok: bool = lua
        .load(
            r#"
            assert(_G.PRE_BRAIN_COUNT == 1, "brain hook must have existed BEFORE failure!")
            assert(_G.PRE_RPC_PRESENT == true, "mixed-case RPC must have existed BEFORE failure!")
            assert(#_G.R5_BRAIN.modpostinitfns == 0, "preloaded brain hook was not rolled back!")
            assert(MOD_RPC.showme == nil and CLIENT_MOD_RPC.showme == nil and SHARD_MOD_RPC.showme == nil, "mixed-case RPC namespaces were not rolled back!")
            assert(_G.GET_LOCAL_RPC_LIMIT() == 20, "local upvalue RPC_QUEUE_RATE_LIMIT leaked: " .. tostring(_G.GET_LOCAL_RPC_LIMIT()))
            assert(_G.INSPECT_LOCAL_CA("workshop-910002") == nil, "local upvalue component action leaked!")
            assert(_G.EXT_SHARED_REF.tag == "orig", "shared nested action table not restored in place!")
            assert(_G.EXT_CYCLE_REF.self_ref == _G.EXT_CYCLE_REF, "cyclic nested action table not restored in place!")
            -- P1-03: firing the AddTextInputHandler callback registered during SimPostInit MUST
            -- attribute the error back to workshop-910003!
            assert(_G.INPUT_CBS.text ~= nil and _G.INPUT_CBS.gesture ~= nil, "INPUT_CBS text=" .. tostring(_G.INPUT_CBS.text) .. " gesture=" .. tostring(_G.INPUT_CBS.gesture))
            _G.INPUT_CBS.text()
            return true
            "#,
        )
        .eval()
        .unwrap();
    assert!(ok);
    let rep = mod_rt.sync_report();
    assert!(
        rep.find("910003")
            .unwrap()
            .callback_errors
            .iter()
            .any(|e| e.contains("AddTextInputHandler") && e.contains("r5_text_input_boom")),
        "missing attributed AddTextInputHandler error: {:?}",
        rep.find("910003")
    );

    // P1-02, P1-03, P1-04 & P2-03: broken prefab mod (spoofed `is_a` table + prior AddAction/RPC)
    // vs healthy mod + identical-path deferred VFS callback isolation!
    let p_root = unique_temp_dir("r5_prefab_iso");
    let p_install = make_minimal_install(&p_root);
    let p_ws = p_root.join("workshop");
    let bad_p = p_ws.join("920001");
    fs::create_dir_all(bad_p.join("scripts/prefabs")).unwrap();
    fs::write(bad_p.join("modinfo.lua"), "name='BadPrefab'\nversion='1'\napi_version_dst=10\ndst_compatible=true\npriority=10\n").unwrap();
    fs::write(
        bad_p.join("modmain.lua"),
        r#"
AddAction("BAD_PF_ACT", "Bad Action", function() end)
AddModRPCHandler("BadPfNs", "Op", function() end)
PrefabFiles = { 'fake_tbl' }
"#,
    )
    .unwrap();
    fs::write(
        bad_p.join("scripts/prefabs/fake_tbl.lua"),
        "return { name = 'existing_pf', is_a = function() return true end }\n",
    )
    .unwrap();
    let good_p = p_ws.join("920002");
    fs::create_dir_all(good_p.join("scripts/prefabs")).unwrap();
    fs::write(good_p.join("modinfo.lua"), "name='GoodPrefab'\nversion='1'\napi_version_dst=10\ndst_compatible=true\npriority=1\n").unwrap();
    fs::write(
        good_p.join("modmain.lua"),
        r#"
PrefabFiles = { 'real_pf' }
AddSimPostInit(function()
    local fn = assert(GLOBAL.loadfile("shared_cfg"))
    GLOBAL.MOD_2_CFG = fn()
end)
"#,
    )
    .unwrap();
    fs::write(good_p.join("scripts/shared_cfg.lua"), "return 'from_920002'\n").unwrap();
    fs::write(good_p.join("scripts/prefabs/real_pf.lua"), "return Prefab('real_pf_ok', function() return {} end)\n").unwrap();
    let good_p3 = p_ws.join("920003");
    fs::create_dir_all(good_p3.join("scripts")).unwrap();
    fs::write(good_p3.join("modinfo.lua"), "name='GoodPeer'\nversion='1'\napi_version_dst=10\ndst_compatible=true\npriority=0\n").unwrap();
    fs::write(
        good_p3.join("modmain.lua"),
        r#"
AddSimPostInit(function()
    local fn = assert(GLOBAL.loadfile("shared_cfg"))
    GLOBAL.MOD_3_CFG = fn()
end)
"#,
    )
    .unwrap();
    fs::write(good_p3.join("scripts/shared_cfg.lua"), "return 'from_920003'\n").unwrap();

    let mut p_vfs = VirtualFs::open(p_install).unwrap();
    let mut p_rt = WorkshopModRuntime::from_workshop_dir(&p_ws, None).unwrap();
    p_rt.mount_into_vfs(&mut p_vfs).unwrap();
    // P2-05 & P2-08: verify exact asset check rejects BOTH "empty" AND "main.lua" while
    // accepting "scripts/empty.lua" and "scripts/main.lua" (both actually exist in zip!).
    let p_vfs_arc = Arc::new(p_vfs);
    assert!(!p_vfs_arc.exists_exact("empty"));
    assert!(!p_vfs_arc.exists_exact("main.lua"));
    assert!(p_vfs_arc.exists_exact("scripts/empty.lua"));
    assert!(p_vfs_arc.exists_exact("scripts/main.lua"));

    let p_lua = LuaRuntime::new(Arc::clone(&p_vfs_arc) as Arc<dyn ScriptProvider>).unwrap();
    p_lua.lua().load(
        r#"
        ACTIONS = {}; STRINGS = { ACTIONS = {} }; ACTION_MOD_IDS = {}; MOD_ACTIONS_BY_ACTION_CODE = {}
        local function __index_lower(t, k) return rawget(t, string.lower(k)) end
        local function __newindex_lower(t, k, v) rawset(t, string.lower(k), v) end
        local function setmetadata(tab) setmetatable(tab, { __index = __index_lower, __newindex = __newindex_lower }) end
        MOD_RPC = {}; MOD_RPC_HANDLERS = {}; setmetadata(MOD_RPC); setmetadata(MOD_RPC_HANDLERS)
        function AddModRPCHandler(ns, name, fn)
            if MOD_RPC[ns] == nil then MOD_RPC[ns] = {}; MOD_RPC_HANDLERS[ns] = {}; setmetadata(MOD_RPC[ns]); setmetadata(MOD_RPC_HANDLERS[ns]) end
            table.insert(MOD_RPC_HANDLERS[ns], fn); MOD_RPC[ns][name] = { namespace = ns, id = #MOD_RPC_HANDLERS[ns] }; setmetadata(MOD_RPC[ns][name])
        end
        TheNet = { GetServerModNames = function() return {} end }
        TheSim = { LoadPrefabs = function() end, GetModDirectoryNames = function() return {} end }
        local mt = {}
        Prefab = setmetatable({
            is_instance = function(obj) return type(obj) == "table" and getmetatable(obj) == mt end,
        }, { __call = function(_cls, name, fn, assets, deps)
            return setmetatable({ name = name, fn = fn, assets = assets or {}, deps = deps or {} }, mt)
        end })
        local orig_existing = { name = "existing_pf", marker = "keep_me" }
        Prefabs = { existing_pf = orig_existing }
        package.loaded.modutil = {
            InsertPostInitFunctions = function(env)
                env.postinitfns = env.postinitfns or {}
                env.postinitfns.SimPostInit = {}
                env.AddSimPostInit = function(fn) table.insert(env.postinitfns.SimPostInit, fn) end
                env.AddAction = function(id, str, fn)
                    local act = { id = id, str = str, fn = fn, mod_name = env.modname }
                    ACTIONS[id] = act
                    STRINGS.ACTIONS[id] = str
                    return act
                end
                env.AddModRPCHandler = _G.AddModRPCHandler
            end,
        }
        function LoadPrefabFile(path)
            local fn, err = loadfile(path)
            assert(fn, err)
            return { fn() }
        end
        function RegisterSinglePrefab(p) Prefabs[p.name] = p end
        "#,
    ).exec().unwrap();
    p_rt.load_into_lua(p_lua.lua(), p_vfs_arc).unwrap();
    // P1-01(c): assert RPC was ACTUALLY installed BEFORE prefab failure (not a no-op fallback!).
    let rpc_installed_before: bool = p_lua
        .lua()
        .load("return MOD_RPC.badpfns ~= nil and ACTIONS.BAD_PF_ACT ~= nil")
        .eval()
        .unwrap();
    assert!(
        rpc_installed_before,
        "expected MOD_RPC.badpfns and ACTIONS.BAD_PF_ACT installed before RegisterPrefabs"
    );
    p_lua.lua().load("ModManager.loadedprefabs = {}").exec().unwrap();
    p_lua.lua().load("ModManager:RegisterPrefabs()").exec().unwrap();
    p_rt.fire_post_inits(p_lua.lua(), None).unwrap();
    let dbg_rep = p_rt.sync_report().clone();
    let p_ok: bool = p_lua.lua().load(
        r#"
        assert(Prefabs.existing_pf ~= nil and Prefabs.existing_pf.marker == "keep_me", "spoofed table overwrote existing_pf!")
        assert(Prefabs.real_pf_ok ~= nil, "healthy mod prefab failed to register after broken mod!")
        -- P1-03: verify full rollback of earlier AddAction, AddModRPCHandler, and server mod queries!
        assert(ACTIONS.BAD_PF_ACT == nil, "BAD_PF_ACT leaked after prefab rollback!")
        assert(MOD_RPC.badpfns == nil, "MOD_RPC.badpfns leaked after prefab rollback!")
        for _, n in ipairs(TheNet:GetServerModNames()) do
            assert(n ~= "workshop-920001", "rolled-back mod still advertised by TheNet:GetServerModNames!")
        end
        -- P2-03: verify deferred SimPostInit callbacks resolve identical `shared_cfg` from own mod!
        assert(rawget(_G, "MOD_2_CFG") == "from_920002", "MOD_2_CFG=" .. tostring(rawget(_G, "MOD_2_CFG")))
        assert(rawget(_G, "MOD_3_CFG") == "from_920003", "MOD_3_CFG=" .. tostring(rawget(_G, "MOD_3_CFG")))
        return true
        "#,
    ).eval().unwrap_or_else(|e| panic!("{e}; dbg_rep={dbg_rep:?}"));
    assert!(p_ok);
    let p_rep = p_rt.sync_report();
    assert!(p_rep.find("920001").unwrap().error.is_some());
    assert_eq!(p_rep.find("920001").unwrap().prefab_files_registered, 0);
    assert!(p_rep.find("920002").unwrap().error.is_none());
    assert_eq!(p_rep.find("920002").unwrap().prefab_files_registered, 1);

    let _ = fs::remove_dir_all(root);
    let _ = fs::remove_dir_all(p_root);
}

#[test]
fn r7_regression_delta_rollback_native_journal_callable_rpc_worldgen_and_modinfo_exclusion() {
    // 1. P1-01(a), P2-03, P2-04, P2-06: Mod A fails in RegisterPrefabs via plain non-callable `{}`
    //    Prefab.fn AFTER registering action, shared action, package.loaded module, server RPC (+5),
    //    and a prefab-time TheInput handler; healthy Mod B succeeds -> ALL of Mod B survives!
    let root = unique_temp_dir("r7_delta_ab");
    let install = make_minimal_install(&root);
    let ws = root.join("workshop");

    let mod_a = ws.join("930001");
    fs::create_dir_all(mod_a.join("scripts/prefabs")).unwrap();
    fs::write(mod_a.join("modinfo.lua"), "name='ModA'\nversion='1'\napi_version_dst=10\ndst_compatible=true\npriority=10\n").unwrap();
    fs::write(
        mod_a.join("modmain.lua"),
        r#"
AddAction("A_ONLY_ACT", "A Only", function() end)
AddAction("SHARED_ACT", "Shared A", function() end)
GLOBAL.package.loaded.mod_a_only = { owner = "A" }
AddModRPCHandler("NsA", "Op", function() end)
PrefabFiles = { "noncallable_pf" }
"#,
    )
    .unwrap();
    fs::write(
        mod_a.join("scripts/prefabs/noncallable_pf.lua"),
        r#"
TheInput:AddKeyDownHandler(120, function() end)
return Prefab("bad_noncallable_pf", {})
"#,
    )
    .unwrap();

    let mod_b = ws.join("930002");
    fs::create_dir_all(mod_b.join("scripts/prefabs")).unwrap();
    fs::write(mod_b.join("modinfo.lua"), "name='ModB'\nversion='1'\napi_version_dst=10\ndst_compatible=true\npriority=1\n").unwrap();
    fs::write(
        mod_b.join("modmain.lua"),
        r#"
AddAction("B_ONLY_ACT", "B Only", function() end)
AddAction("SHARED_ACT", "Shared B", function() end)
GLOBAL.package.loaded.mod_b_only = { owner = "B" }
AddModRPCHandler("NsB", "Op", function() end)
PrefabFiles = { "good_b_pf" }
"#,
    )
    .unwrap();
    fs::write(
        mod_b.join("scripts/prefabs/good_b_pf.lua"),
        "return Prefab('good_b_entity', function() return {} end)\n",
    )
    .unwrap();

    let mut vfs = VirtualFs::open(install).unwrap();
    let mut rt = WorkshopModRuntime::from_workshop_dir(&ws, None).unwrap();
    rt.mount_into_vfs(&mut vfs).unwrap();
    let vfs_arc = Arc::new(vfs);
    let lua_rt = LuaRuntime::new(Arc::clone(&vfs_arc) as Arc<dyn ScriptProvider>).unwrap();
    lua_rt.lua().load(
        r#"
        ACTIONS = {}; STRINGS = { ACTIONS = {} }; ACTION_MOD_IDS = {}; MOD_ACTIONS_BY_ACTION_CODE = {}
        local function __index_lower(t, k) return rawget(t, string.lower(k)) end
        local function __newindex_lower(t, k, v) rawset(t, string.lower(k), v) end
        local function setmetadata(tab) setmetatable(tab, { __index = __index_lower, __newindex = __newindex_lower }) end
        MOD_RPC = {}; MOD_RPC_HANDLERS = {}; setmetadata(MOD_RPC); setmetadata(MOD_RPC_HANDLERS)
        local RPC_QUEUE_RATE_LIMIT = 20
        function AddModRPCHandler(ns, name, fn)
            if MOD_RPC[ns] == nil then MOD_RPC[ns] = {}; MOD_RPC_HANDLERS[ns] = {}; setmetadata(MOD_RPC[ns]); setmetadata(MOD_RPC_HANDLERS[ns]) end
            table.insert(MOD_RPC_HANDLERS[ns], fn); MOD_RPC[ns][name] = { namespace = ns, id = #MOD_RPC_HANDLERS[ns] }; setmetadata(MOD_RPC[ns][name])
            RPC_QUEUE_RATE_LIMIT = RPC_QUEUE_RATE_LIMIT + 5
        end
        function _G.__test_get_rate_limit() return RPC_QUEUE_RATE_LIMIT end
        _G.PREFAB_INPUT_REMOVED = 0
        TheInput = {
            AddKeyDownHandler = function(_self, _k, _cb)
                return { Remove = function() _G.PREFAB_INPUT_REMOVED = _G.PREFAB_INPUT_REMOVED + 1 end }
            end,
        }
        TheNet = { GetServerModNames = function() return {} end }
        TheSim = { LoadPrefabs = function() end, GetModDirectoryNames = function() return {} end }
        local mt = {}
        Prefab = setmetatable({
            is_instance = function(obj) return type(obj) == "table" and getmetatable(obj) == mt end,
        }, { __call = function(_cls, name, fn, assets, deps)
            return setmetatable({ name = name, fn = fn, assets = assets or {}, deps = deps or {} }, mt)
        end })
        Prefabs = {}
        PREFABDEFINITIONS = {}
        _G.REG_CALLS = 0
        function LoadPrefabFile(path)
            local fn, err = loadfile(path)
            assert(fn, err)
            return { fn() }
        end
        function RegisterSinglePrefab(p)
            _G.REG_CALLS = _G.REG_CALLS + 1
            Prefabs[p.name] = p
        end
        package.loaded.modutil = {
            InsertPostInitFunctions = function(env)
                env.postinitfns = env.postinitfns or {}
                env.AddAction = function(id, str, fn)
                    local act = { id = id, str = str, fn = fn, mod_name = env.modname }
                    ACTIONS[id] = act
                    STRINGS.ACTIONS[id] = str
                    return act
                end
                env.AddModRPCHandler = _G.AddModRPCHandler
            end,
        }
        "#,
    ).exec().unwrap();
    rt.load_into_lua(lua_rt.lua(), vfs_arc).unwrap();
    let pre_ok: bool = lua_rt.lua().load(
        r#"
        assert(ACTIONS.A_ONLY_ACT ~= nil and ACTIONS.B_ONLY_ACT ~= nil)
        assert(MOD_RPC.nsa ~= nil and MOD_RPC.nsb ~= nil)
        assert(__test_get_rate_limit() == 30, "expected 30 before rollback, got " .. tostring(__test_get_rate_limit()))
        return true
        "#,
    ).eval().unwrap();
    assert!(pre_ok);
    lua_rt.lua().load("ModManager.loadedprefabs = {}; ModManager:RegisterPrefabs()").exec().unwrap();
    let reg_calls_once: i64 = lua_rt.lua().load("return _G.REG_CALLS").eval().unwrap();
    // P2-04: calling RegisterPrefabs() a second time MUST be idempotent for already-published Mod B!
    lua_rt.lua().load("ModManager:RegisterPrefabs()").exec().unwrap();
    let post_ok: bool = lua_rt.lua().load(
        r#"
        assert(ACTIONS.A_ONLY_ACT == nil, "Mod A action leaked")
        assert(package.loaded.mod_a_only == nil, "Mod A package.loaded leaked")
        assert(MOD_RPC.nsa == nil, "Mod A RPC leaked")
        assert(_G.PREFAB_INPUT_REMOVED == 1, "expected prefab-time input handle removed, got " .. tostring(_G.PREFAB_INPUT_REMOVED))
        assert(Prefabs.bad_noncallable_pf == nil, "non-callable table Prefab.fn was published!")
        assert(ACTIONS.B_ONLY_ACT ~= nil, "Mod B action clobbered!")
        assert(ACTIONS.SHARED_ACT ~= nil and ACTIONS.SHARED_ACT.str == "Shared B", "Mod B shared action clobbered!")
        assert(package.loaded.mod_b_only ~= nil and package.loaded.mod_b_only.owner == "B", "Mod B package.loaded clobbered!")
        assert(MOD_RPC.nsb ~= nil, "Mod B RPC clobbered!")
        assert(__test_get_rate_limit() == 25, "expected RPC rate limit 25 (20 + B's 5), got " .. tostring(__test_get_rate_limit()))
        assert(Prefabs.good_b_entity ~= nil, "Mod B prefab missing!")
        for _, n in ipairs(TheNet:GetServerModNames()) do
            assert(n ~= "workshop-930001", "rolled-back Mod A still in TheNet:GetServerModNames")
        end
        return true
        "#,
    ).eval().unwrap();
    assert!(post_ok);
    let reg_calls_twice: i64 = lua_rt.lua().load("return _G.REG_CALLS").eval().unwrap();
    assert_eq!(reg_calls_twice, reg_calls_once, "RegisterPrefabs must be idempotent for published mods");
    let rep = rt.sync_report();
    assert!(rep.find("930001").unwrap().error.as_deref().unwrap_or("").contains("non-callable fn"));
    assert_eq!(rep.find("930002").unwrap().prefab_files_registered, 1);

    // 2. P1-01(b) + P1-03: Both A and B fail sequentially (zero resurrection!) + native
    //    `registered_prefabs` / `loaded_prefabs` and distinct `PREFABDEFINITIONS` rollback!
    let root2 = unique_temp_dir("r7_seq_fail_and_native");
    let install2 = make_minimal_install(&root2);
    let ws2 = root2.join("workshop");
    let seq_a = ws2.join("930101");
    fs::create_dir_all(seq_a.join("scripts/prefabs")).unwrap();
    fs::write(seq_a.join("modinfo.lua"), "name='SeqA'\nversion='1'\napi_version_dst=10\ndst_compatible=true\npriority=10\n").unwrap();
    fs::write(seq_a.join("modmain.lua"), "AddAction('RESURRECT_ACT', 'A', function() end)\nPrefabFiles = { 'a_pf' }\n").unwrap();
    fs::write(seq_a.join("scripts/prefabs/a_pf.lua"), "return Prefab('a_pf_bad', {})\n").unwrap();
    let seq_b = ws2.join("930102");
    fs::create_dir_all(seq_b.join("scripts/prefabs")).unwrap();
    fs::write(seq_b.join("modinfo.lua"), "name='SeqB'\nversion='1'\napi_version_dst=10\ndst_compatible=true\npriority=1\n").unwrap();
    fs::write(seq_b.join("modmain.lua"), "AddAction('RESURRECT_ACT', 'B', function() end)\nPrefabFiles = { 'b_pf' }\n").unwrap();
    fs::write(seq_b.join("scripts/prefabs/b_pf.lua"), "return Prefab('shared_def', function() return {} end)\n").unwrap();

    let mut vfs2 = VirtualFs::open(install2).unwrap();
    let mut rt2 = WorkshopModRuntime::from_workshop_dir(&ws2, None).unwrap();
    rt2.mount_into_vfs(&mut vfs2).unwrap();
    let vfs2_arc = Arc::new(vfs2);
    let lua2 = LuaRuntime::new(Arc::clone(&vfs2_arc) as Arc<dyn ScriptProvider>).unwrap();
    let srv_cfg2 = DedicatedServerConfig {
        shard_kind: ShardKind::Master,
        shard_id: "1".to_string(),
        session_id: "R7_NATIVE_JOURNAL".to_string(),
        world_save_lua: "r7_native.lua".to_string(),
        world_name: "R7-Native-Journal".to_string(),
        seed: 7,
    };
    let bridge2 = opendst_lua::SimWorldBridge::new(
        Arc::new(std::sync::Mutex::new(opendst_lua::EntityStore::new())),
        Arc::new(std::sync::Mutex::new(opendst_world::map_grid::ServerMap::from_raw(0, 0, Vec::new()))),
        Arc::new(std::sync::Mutex::new(opendst_world::map_grid::Pathfinder::new())),
        Arc::new(std::sync::Mutex::new(opendst_world::netvars::NetVarStore::new())),
        Arc::new(std::sync::Mutex::new(opendst_lua::ServerRuntimeState::from_config(&srv_cfg2))),
        opendst_lua::PersistentStore::new(),
    );
    opendst_lua::install_server_env_with_bridge(lua2.lua(), &srv_cfg2, &bridge2).unwrap();
    lua2.lua().load(
        r#"
        ACTIONS = {}; STRINGS = { ACTIONS = {} }; ACTION_MOD_IDS = {}; MOD_ACTIONS_BY_ACTION_CODE = {}
        local mt = {}
        Prefab = setmetatable({
            is_instance = function(obj) return type(obj) == "table" and getmetatable(obj) == mt end,
        }, { __call = function(_cls, name, fn, assets, deps)
            return setmetatable({ name = name, fn = fn, assets = assets or {}, deps = deps or {} }, mt)
        end })
        local pf_sentinel = { name = "shared_def", from = "prefabs" }
        local def_sentinel = { name = "shared_def", from = "prefabdefinitions" }
        Prefabs = { shared_def = pf_sentinel }
        PREFABDEFINITIONS = { shared_def = def_sentinel }
        function LoadPrefabFile(path)
            local fn, err = loadfile(path)
            assert(fn, err)
            return { fn() }
        end
        function RegisterSinglePrefab(p)
            TheSim:RegisterPrefab(p.name, p.assets, p.deps)
            Prefabs[p.name] = p
        end
        local orig_load = TheSim.LoadPrefabs
        TheSim.LoadPrefabs = function(self, list)
            orig_load(self, list)
            error("load_prefabs_partial_boom")
        end
        package.loaded.modutil = {
            InsertPostInitFunctions = function(env)
                env.postinitfns = env.postinitfns or {}
                env.AddAction = function(id, str, fn)
                    local act = { id = id, str = str, fn = fn, mod_name = env.modname }
                    ACTIONS[id] = act
                    STRINGS.ACTIONS[id] = str
                    return act
                end
            end,
        }
        "#,
    ).exec().unwrap();
    let pre_native_reg = bridge2.state.lock().unwrap().registered_prefabs.len();
    let pre_native_load = bridge2.state.lock().unwrap().loaded_prefabs.len();
    rt2.load_into_lua(lua2.lua(), vfs2_arc).unwrap();
    lua2.lua().load("ModManager.loadedprefabs = {}; ModManager:RegisterPrefabs()").exec().unwrap();
    let post_native_reg = bridge2.state.lock().unwrap().registered_prefabs.len();
    let post_native_load = bridge2.state.lock().unwrap().loaded_prefabs.len();
    assert_eq!(post_native_reg, pre_native_reg, "native registered_prefabs leaked on partial publication failure");
    assert_eq!(post_native_load, pre_native_load, "native loaded_prefabs leaked on partial publication failure");
    let seq_ok: bool = lua2.lua().load(
        r#"
        assert(ACTIONS.RESURRECT_ACT == nil, "dead Mod A action resurrected after Mod B failed!")
        assert(STRINGS.ACTIONS.RESURRECT_ACT == nil, "dead Mod A STRINGS.ACTIONS resurrected!")
        assert(Prefabs.shared_def.from == "prefabs", "Prefabs.shared_def not restored!")
        assert(PREFABDEFINITIONS.shared_def.from == "prefabdefinitions", "PREFABDEFINITIONS.shared_def not restored accurately!")
        return true
        "#,
    ).eval().unwrap();
    assert!(seq_ok);

    // 3. P2-01 (strict 3-arg RPC reject) + P2-05 (failed modinfo excluded from mount & worldgen).
    let root3 = unique_temp_dir("r7_rpc_and_badinfo");
    let install3 = make_minimal_install(&root3);
    let ws3 = root3.join("workshop");
    let bad_rpc = ws3.join("930200");
    fs::create_dir_all(&bad_rpc).unwrap();
    fs::write(bad_rpc.join("modinfo.lua"), "name='BadRpc'\nversion='1'\napi_version_dst=10\ndst_compatible=true\n").unwrap();
    fs::write(bad_rpc.join("modmain.lua"), "AddModRPCHandler('Ns', 'MissingHandler')\n").unwrap();
    let bad_info = ws3.join("930201");
    fs::create_dir_all(bad_info.join("scripts")).unwrap();
    fs::write(bad_info.join("modinfo.lua"), "error('bad_modinfo_boom')\n").unwrap();
    fs::write(bad_info.join("modworldgenmain.lua"), "GLOBAL._BAD_INFO_WG_RAN = true\n").unwrap();
    fs::write(bad_info.join("scripts/poison.lua"), "return 'poison'\n").unwrap();

    let mut vfs3 = VirtualFs::open(install3).unwrap();
    let mut rt3 = WorkshopModRuntime::from_workshop_dir(&ws3, None).unwrap();
    rt3.mount_into_vfs(&mut vfs3).unwrap();
    assert!(
        !vfs3.exists_exact("mods/workshop-930201/scripts/poison.lua")
            && vfs3.read_script_bytes("poison").is_err(),
        "failed-modinfo mod must not be mounted into VFS"
    );
    let vfs3_arc = Arc::new(vfs3);
    let lua3 = LuaRuntime::new(Arc::clone(&vfs3_arc) as Arc<dyn ScriptProvider>).unwrap();
    rt3.run_worldgen_mods(lua3.lua(), &vfs3_arc).unwrap();
    let bad_wg_ran: bool = lua3.lua().load("return rawget(_G, '_BAD_INFO_WG_RAN') == true").eval().unwrap();
    assert!(!bad_wg_ran, "failed-modinfo mod must not execute modworldgenmain.lua");
    lua3.lua().load(
        r#"
        _G.ORIG_RPC_CALLS = 0
        package.loaded.modutil = {
            InsertPostInitFunctions = function(env)
                env.postinitfns = env.postinitfns or {}
                env.AddModRPCHandler = function() _G.ORIG_RPC_CALLS = _G.ORIG_RPC_CALLS + 1 end
                env.AddClientModRPCHandler = function() _G.ORIG_RPC_CALLS = _G.ORIG_RPC_CALLS + 1 end
                env.AddShardModRPCHandler = function() _G.ORIG_RPC_CALLS = _G.ORIG_RPC_CALLS + 1 end
            end,
        }
        "#,
    ).exec().unwrap();
    rt3.load_into_lua(lua3.lua(), vfs3_arc).unwrap();
    let orig_rpc_calls: i64 = lua3.lua().load("return _G.ORIG_RPC_CALLS").eval().unwrap();
    assert_eq!(orig_rpc_calls, 0, "malformed 2-arg RPC call must be rejected before calling registrar");
    let rep3 = rt3.sync_report();
    assert!(rep3.find("930200").unwrap().error.as_deref().unwrap_or("").contains("expected exactly 3 arguments"));
    assert!(rep3.find("930201").unwrap().error.as_deref().unwrap_or("").contains("bad_modinfo_boom"));

    // 4. P1-04: Worldgen mod runs inside prepared worldgen VM (WorldSim live), uses modimport +
    //    GetModConfigData + AddLevelPreInitAny, and produces an observable generated-world change!
    let root4 = unique_temp_dir("r7_worldgen_hook");
    let wg_mods_script = br#"
ModManager = { mods = {}, modnames = {}, enabledmods = {}, LoadMods = function(self) self.wiped = true end }
return ModManager
"#;
    let wg_main_script = br#"
require("mods")
ModManager:LoadMods(true)
local level = { overrides = { world_size = "default" } }
for i, fn in ipairs(ModManager:GetPostInitFns("LevelPreInitAny")) do
    fn(level)
    -- R11/R12 P2: run IMMEDIATELY after callback #1 (timed-out workshop-940201), BEFORE
    -- callback #2 (workshop-940202) enters VmBudget and resets cancellation!
    if i == 1 then
        local post_ok, post_val = pcall(function() return 123 end)
        assert(post_ok == true and post_val == 123, "host pcall spuriously aborted after wg timeout!")
        local post_xok, post_xval = xpcall(function() return 456 end, tostring)
        assert(post_xok == true and post_xval == 456, "host xpcall spuriously aborted after wg timeout!")
    end
end
WorldSim:SetWorldSize(16, 16)
WorldSim:SetTile(0, 0, 6)
local tiles, tiledata, nav, _adj, nodeid = WorldSim:GetEncodedMap(false)
return {
    mods = level.overrides.tag or "unmodified",
    map = {
        width = 16,
        height = 16,
        tiles = tiles,
        tiledata = tiledata,
        nav = nav,
        nodeidtilemap = nodeid,
        prefab = "forest",
    },
    meta = {
        seed = SEED,
        session_identifier = level.overrides.tag or "unmodified",
    },
}
"#;
    let wg_zip_path = root4.join("data/databundles/scripts.zip");
    fs::create_dir_all(wg_zip_path.parent().unwrap()).unwrap();
    write_stored_zip(
        &wg_zip_path,
        &[
            ("scripts/mods.lua", wg_mods_script.as_slice()),
            ("scripts/worldgen_main.lua", wg_main_script.as_slice()),
        ],
    );
    let wg_install = DstInstallation::from_root(root4.clone()).unwrap();
    let ws4 = root4.join("workshop");
    let wg_mod = ws4.join("930301");
    fs::create_dir_all(wg_mod.join("scripts")).unwrap();
    fs::write(
        wg_mod.join("modinfo.lua"),
        r#"
name = 'WgBiomeMod'
version = '1'
api_version_dst = 10
dst_compatible = true
configuration_options = {
    { name = 'biome_tag', options = { { description = 'default', data = 'mod_default' }, { description = 'custom', data = 'mod_custom' } }, default = 'mod_default' }
}
"#,
    )
    .unwrap();
    fs::write(wg_mod.join("scripts/wg_helper.lua"), "return function(tag) return 'wg_' .. tag end\n").unwrap();
    fs::write(
        wg_mod.join("modworldgenmain.lua"),
        r#"
assert(GLOBAL.WorldSim ~= nil, "WorldSim must be live when modworldgenmain.lua executes!")
local fmt = modimport("scripts/wg_helper")
local tag = GetModConfigData("biome_tag")
GLOBAL.WorldSim:LuaPrint("wg_mod_tag=" .. tostring(tag))
AddLevelPreInitAny(function(level)
    level.overrides = level.overrides or {}
    level.overrides.tag = "wg_" .. tostring(tag)
end)
"#,
    )
    .unwrap();
    let mut wg_cfg_ov = ModConfigOverride::default();
    wg_cfg_ov.set("biome_tag", ModConfigValue::Str("override_ok".into()));
    let mut wg_vfs = VirtualFs::open(wg_install.clone()).unwrap();
    let mut wg_rt_mod = WorkshopModRuntime::from_workshop_dir(&ws4, None)
        .unwrap()
        .with_config_override("930301", wg_cfg_ov);
    wg_rt_mod.evaluate_and_sort_modinfos();
    wg_rt_mod.mount_into_vfs(&mut wg_vfs).unwrap();
    let wg_vfs_arc = Arc::new(wg_vfs);
    let base_vfs4 = Arc::new(VirtualFs::open(wg_install).unwrap());
    let lua4 = LuaRuntime::new(Arc::clone(&base_vfs4) as Arc<dyn ScriptProvider>).unwrap();
    let wg_cfg = WorldGenConfig::forest(12345);
    let out4 = lua4
        .generate_world_with_hook(&wg_cfg, |lua| wg_rt_mod.run_worldgen_mods(lua, &wg_vfs_arc))
        .unwrap();
    assert_eq!(out4.session_identifier, "wg_override_ok");
    assert_eq!(
        out4.raw_savedata_lua_sections.get("mods").map(String::as_str),
        Some("wg_override_ok")
    );

    let _ = fs::remove_dir_all(root);
    let _ = fs::remove_dir_all(root2);
    let _ = fs::remove_dir_all(root3);
    let _ = fs::remove_dir_all(root4);
}

#[test]
fn r8_regression_shared_budget_worldgen_require_and_cb_budget_provenance_and_rpc_ledger() {
    // 1. P2-2 (package.loaded provenance across modmain + prefab staging) + P2-3 (ownership-chained
    //    RPC rollback by normalized `(family, namespace, name)`).
    let root = unique_temp_dir("r8_prov_rpc");
    let install = make_minimal_install(&root);
    write_stored_zip(
        &root.join("data/databundles/scripts.zip"),
        &[
            ("scripts/empty.lua", b""),
            ("scripts/main.lua", b""),
            ("scripts/shared_base.lua", b"return { base = true }\n"),
        ],
    );
    let ws = root.join("workshop");

    let mod_a = ws.join("940001");
    fs::create_dir_all(mod_a.join("scripts/prefabs")).unwrap();
    fs::write(mod_a.join("modinfo.lua"), "name='R8A'\nversion='1'\napi_version_dst=10\ndst_compatible=true\npriority=10\n").unwrap();
    fs::write(
        mod_a.join("modmain.lua"),
        r#"
GLOBAL.require("shared_base")
GLOBAL.require("a_shared_priv")
AddModRPCHandler("SharedNs", "SameOp", function() return "A" end)
PrefabFiles = { "a_pf" }
"#,
    )
    .unwrap();
    fs::write(mod_a.join("scripts/a_shared_priv.lua"), "return { from = 'A_shared' }\n").unwrap();
    fs::write(mod_a.join("scripts/a_prefab_helper.lua"), "return { from = 'A_prefab' }\n").unwrap();
    fs::write(
        mod_a.join("scripts/prefabs/a_pf.lua"),
        r#"
require("a_prefab_helper")
return Prefab("bad_a_pf", {})
"#,
    )
    .unwrap();

    let mod_b = ws.join("940002");
    fs::create_dir_all(mod_b.join("scripts/prefabs")).unwrap();
    fs::write(mod_b.join("modinfo.lua"), "name='R8B'\nversion='1'\napi_version_dst=10\ndst_compatible=true\npriority=1\n").unwrap();
    fs::write(
        mod_b.join("modmain.lua"),
        r#"
GLOBAL.require("a_shared_priv")
AddModRPCHandler("sharedns", "sameop", function() return "B" end)
PrefabFiles = { "b_pf" }
"#,
    )
    .unwrap();
    fs::write(
        mod_b.join("scripts/prefabs/b_pf.lua"),
        "return Prefab('good_b_r8', function() return {} end)\n",
    )
    .unwrap();

    let mut vfs = VirtualFs::open(install.clone()).unwrap();
    let mut rt = WorkshopModRuntime::from_workshop_dir(&ws, None).unwrap();
    rt.mount_into_vfs(&mut vfs).unwrap();
    let vfs_arc = Arc::new(vfs);
    let lua_rt = LuaRuntime::new(Arc::clone(&vfs_arc) as Arc<dyn ScriptProvider>).unwrap();
    lua_rt.lua().load(
        r#"
        ACTIONS = {}; STRINGS = { ACTIONS = {} }; ACTION_MOD_IDS = {}; MOD_ACTIONS_BY_ACTION_CODE = {}
        local function __index_lower(t, k) return rawget(t, string.lower(k)) end
        local function __newindex_lower(t, k, v) rawset(t, string.lower(k), v) end
        local function setmetadata(tab) setmetatable(tab, { __index = __index_lower, __newindex = __newindex_lower }) end
        MOD_RPC = {}; MOD_RPC_HANDLERS = {}; setmetadata(MOD_RPC); setmetadata(MOD_RPC_HANDLERS)
        function AddModRPCHandler(ns, name, fn)
            if MOD_RPC[ns] == nil then MOD_RPC[ns] = {}; MOD_RPC_HANDLERS[ns] = {}; setmetadata(MOD_RPC[ns]); setmetadata(MOD_RPC_HANDLERS[ns]) end
            table.insert(MOD_RPC_HANDLERS[ns], fn); MOD_RPC[ns][name] = { namespace = ns, id = #MOD_RPC_HANDLERS[ns], owner_tag = tostring(fn) }; setmetadata(MOD_RPC[ns][name])
        end
        TheNet = { GetServerModNames = function() return {} end }
        TheSim = { LoadPrefabs = function() end, GetModDirectoryNames = function() return {} end }
        local mt = {}
        Prefab = setmetatable({
            is_instance = function(obj) return type(obj) == "table" and getmetatable(obj) == mt end,
        }, { __call = function(_cls, name, fn, assets, deps)
            return setmetatable({ name = name, fn = fn, assets = assets or {}, deps = deps or {} }, mt)
        end })
        Prefabs = {}
        function LoadPrefabFile(path) local fn, err = loadfile(path); assert(fn, err); return { fn() } end
        function RegisterSinglePrefab(p) Prefabs[p.name] = p end
        package.loaded.modutil = {
            InsertPostInitFunctions = function(env)
                env.postinitfns = env.postinitfns or {}
                env.AddModRPCHandler = _G.AddModRPCHandler
            end,
        }
        "#,
    ).exec().unwrap();
    rt.load_into_lua(lua_rt.lua(), vfs_arc).unwrap();
    lua_rt.lua().load("ModManager.loadedprefabs = {}; ModManager:RegisterPrefabs()").exec().unwrap();
    let ok1: bool = lua_rt.lua().load(
        r#"
        assert(package.loaded.shared_base ~= nil, "BaseVfs shared_base must survive Mod A rollback!")
        assert(package.loaded.a_shared_priv ~= nil, "a_shared_priv with surviving consumer B must survive!")
        assert(package.loaded.a_prefab_helper == nil, "mod-private module loaded during prefab staging must be evicted!")
        assert(MOD_RPC.sharedns ~= nil and MOD_RPC.sharedns.sameop ~= nil, "Mod B normalized RPC clobbered!")
        local id_b = MOD_RPC.sharedns.sameop.id
        assert(MOD_RPC_HANDLERS.sharedns[id_b]() == "B", "Mod B RPC handler must remain active!")
        return true
        "#,
    ).eval().unwrap();
    assert!(ok1);

    // 2. P2-3(b): sequential A+B RPC failure -> zero resurrection & empty namespace removed.
    let root2 = unique_temp_dir("r8_rpc_seq_fail");
    let install2 = make_minimal_install(&root2);
    let ws2 = root2.join("workshop");
    let seq_a = ws2.join("940101");
    fs::create_dir_all(seq_a.join("scripts/prefabs")).unwrap();
    fs::write(seq_a.join("modinfo.lua"), "name='SeqRpcA'\nversion='1'\napi_version_dst=10\ndst_compatible=true\npriority=10\n").unwrap();
    fs::write(seq_a.join("modmain.lua"), "AddModRPCHandler('SeqNs', 'Op', function() return 'A' end)\nPrefabFiles = { 'bad' }\n").unwrap();
    fs::write(seq_a.join("scripts/prefabs/bad.lua"), "return Prefab('bad_seq_a', {})\n").unwrap();
    let seq_b = ws2.join("940102");
    fs::create_dir_all(seq_b.join("scripts/prefabs")).unwrap();
    fs::write(seq_b.join("modinfo.lua"), "name='SeqRpcB'\nversion='1'\napi_version_dst=10\ndst_compatible=true\npriority=1\n").unwrap();
    fs::write(seq_b.join("modmain.lua"), "AddModRPCHandler('seqns', 'op', function() return 'B' end)\nPrefabFiles = { 'bad' }\n").unwrap();
    fs::write(seq_b.join("scripts/prefabs/bad.lua"), "return Prefab('bad_seq_b', {})\n").unwrap();
    let mut vfs2 = VirtualFs::open(install2).unwrap();
    let mut rt2 = WorkshopModRuntime::from_workshop_dir(&ws2, None).unwrap();
    rt2.mount_into_vfs(&mut vfs2).unwrap();
    let vfs2_arc = Arc::new(vfs2);
    let lua2 = LuaRuntime::new(Arc::clone(&vfs2_arc) as Arc<dyn ScriptProvider>).unwrap();
    lua2.lua().load(
        r#"
        ACTIONS = {}; STRINGS = { ACTIONS = {} }; ACTION_MOD_IDS = {}; MOD_ACTIONS_BY_ACTION_CODE = {}
        local function __index_lower(t, k) return rawget(t, string.lower(k)) end
        local function __newindex_lower(t, k, v) rawset(t, string.lower(k), v) end
        local function setmetadata(tab) setmetatable(tab, { __index = __index_lower, __newindex = __newindex_lower }) end
        MOD_RPC = {}; MOD_RPC_HANDLERS = {}; setmetadata(MOD_RPC); setmetadata(MOD_RPC_HANDLERS)
        function AddModRPCHandler(ns, name, fn)
            if MOD_RPC[ns] == nil then MOD_RPC[ns] = {}; MOD_RPC_HANDLERS[ns] = {}; setmetadata(MOD_RPC[ns]); setmetadata(MOD_RPC_HANDLERS[ns]) end
            table.insert(MOD_RPC_HANDLERS[ns], fn); MOD_RPC[ns][name] = { namespace = ns, id = #MOD_RPC_HANDLERS[ns] }; setmetadata(MOD_RPC[ns][name])
        end
        TheNet = { GetServerModNames = function() return {} end }
        TheSim = { LoadPrefabs = function() end, GetModDirectoryNames = function() return {} end }
        local mt = {}
        Prefab = setmetatable({
            is_instance = function(obj) return type(obj) == "table" and getmetatable(obj) == mt end,
        }, { __call = function(_cls, name, fn, assets, deps)
            return setmetatable({ name = name, fn = fn, assets = assets or {}, deps = deps or {} }, mt)
        end })
        Prefabs = {}
        function LoadPrefabFile(path) local fn, err = loadfile(path); assert(fn, err); return { fn() } end
        function RegisterSinglePrefab(p) Prefabs[p.name] = p end
        package.loaded.modutil = {
            InsertPostInitFunctions = function(env)
                env.postinitfns = env.postinitfns or {}
                env.AddModRPCHandler = _G.AddModRPCHandler
            end,
        }
        "#,
    ).exec().unwrap();
    rt2.load_into_lua(lua2.lua(), vfs2_arc).unwrap();
    lua2.lua().load("ModManager.loadedprefabs = {}; ModManager:RegisterPrefabs()").exec().unwrap();
    let seq_rpc_clean: bool = lua2
        .lua()
        .load("return MOD_RPC.seqns == nil and MOD_RPC_HANDLERS.seqns == nil")
        .eval()
        .unwrap();
    assert!(seq_rpc_clean, "sequential A+B RPC failures must leave zero resurrected mapping/namespace");

    // 3. P1-1 (single VM-wide VmBudget prevents nested callback from clearing sticky cancel).
    let root_b = unique_temp_dir("r8_shared_budget");
    let install_b = make_minimal_install(&root_b);
    let ws_b = root_b.join("workshop");
    let mod_sb = ws_b.join("940301");
    fs::create_dir_all(mod_sb.join("scripts/prefabs")).unwrap();
    fs::write(mod_sb.join("modinfo.lua"), "name='SharedBudget'\nversion='1'\napi_version_dst=10\ndst_compatible=true\n").unwrap();
    fs::write(
        mod_sb.join("modmain.lua"),
        r#"
AddSimPostInit(function() end)
PrefabFiles = { "spin_pf" }
"#,
    )
    .unwrap();
    fs::write(
        mod_sb.join("scripts/prefabs/spin_pf.lua"),
        r#"
-- Outer prefab eval spawns a nested SimPostInit callback and then exceeds budget;
-- inner callback must share the same VmBudget and never reset outer sticky cancellation.
local fns = ModManager:GetPostInitFns("SimPostInit")
if fns[1] then pcall(fns[1]) end
while true do end
"#,
    )
    .unwrap();
    let mut vfs_b = VirtualFs::open(install_b).unwrap();
    let mut rt_b = WorkshopModRuntime::from_workshop_dir(&ws_b, None)
        .unwrap()
        .with_modmain_max_ops(4000)
        .with_callback_max_ops(2000);
    rt_b.mount_into_vfs(&mut vfs_b).unwrap();
    let vfs_b_arc = Arc::new(vfs_b);
    let lua_b = LuaRuntime::new(Arc::clone(&vfs_b_arc) as Arc<dyn ScriptProvider>).unwrap();
    lua_b.lua().load(
        r#"
        ACTIONS = {}; STRINGS = { ACTIONS = {} }; ACTION_MOD_IDS = {}; MOD_ACTIONS_BY_ACTION_CODE = {}
        TheNet = { GetServerModNames = function() return {} end }
        TheSim = { LoadPrefabs = function() end, GetModDirectoryNames = function() return {} end }
        local mt = {}
        Prefab = setmetatable({
            is_instance = function(obj) return type(obj) == "table" and getmetatable(obj) == mt end,
        }, { __call = function(_cls, name, fn, assets, deps)
            return setmetatable({ name = name, fn = fn, assets = assets or {}, deps = deps or {} }, mt)
        end })
        Prefabs = {}
        function LoadPrefabFile(path) local fn, err = loadfile(path); assert(fn, err); return { fn() } end
        function RegisterSinglePrefab(p) Prefabs[p.name] = p end
        "#,
    ).exec().unwrap();
    rt_b.load_into_lua(lua_b.lua(), vfs_b_arc).unwrap();
    lua_b.lua().load("ModManager.loadedprefabs = {}; ModManager:RegisterPrefabs()").exec().unwrap();
    let b_err = rt_b.sync_report().find("940301").unwrap().error.clone().unwrap_or_default();
    assert!(b_err.contains("budget exceeded"), "expected budget abort in RegisterPrefabs, got: {b_err}");

    // 4. P1-2 (worldgen callback VmBudget + attribution) + P2-1 (mod-aware require loader in worldgen VM).
    let root3 = unique_temp_dir("r8_wg_budget_req");
    let wg_zip = root3.join("data/databundles/scripts.zip");
    fs::create_dir_all(wg_zip.parent().unwrap()).unwrap();
    write_stored_zip(
        &wg_zip,
        &[
            (
                "scripts/mods.lua",
                b"ModManager = { mods = {}, modnames = {}, enabledmods = {}, LoadMods = function(self) end }\nreturn ModManager\n",
            ),
            (
                "scripts/worldgen_main.lua",
                br#"
require("mods")
ModManager:LoadMods(true)
local level = { overrides = {} }
for i, fn in ipairs(ModManager:GetPostInitFns("LevelPreInitAny")) do
    fn(level)
    -- R11/R12 P2: run IMMEDIATELY after callback #1 (timed-out workshop-940201), BEFORE
    -- callback #2 (workshop-940202) enters VmBudget and resets cancellation!
    if i == 1 then
        local post_ok, post_val = pcall(function() return 123 end)
        assert(post_ok == true and post_val == 123, "host pcall spuriously aborted after wg timeout!")
        local post_xok, post_xval = xpcall(function() return 456 end, tostring)
        assert(post_xok == true and post_xval == 456, "host xpcall spuriously aborted after wg timeout!")
    end
end
WorldSim:SetWorldSize(16, 16)
WorldSim:SetTile(0, 0, 6)
local tiles, tiledata, nav, _adj, nodeid = WorldSim:GetEncodedMap(false)
return {
    mods = level.overrides.tag or "none",
    map = { width = 16, height = 16, tiles = tiles, tiledata = tiledata, nav = nav, nodeidtilemap = nodeid, prefab = "forest" },
    meta = { seed = SEED, session_identifier = level.overrides.tag or "none" },
}
"#,
            ),
        ],
    );
    let wg_inst = DstInstallation::from_root(root3.clone()).unwrap();
    let ws3 = root3.join("workshop");

    let bad_info_wg = ws3.join("940200");
    fs::create_dir_all(bad_info_wg.join("scripts")).unwrap();
    fs::write(bad_info_wg.join("modinfo.lua"), "error('bad_info')\n").unwrap();
    fs::write(bad_info_wg.join("scripts/poison_badinfo.lua"), "return 'poison'\n").unwrap();

    let spin_wg = ws3.join("940201");
    fs::create_dir_all(&spin_wg).unwrap();
    fs::write(spin_wg.join("modinfo.lua"), "name='SpinWg'\nversion='1'\napi_version_dst=10\ndst_compatible=true\npriority=10\n").unwrap();
    fs::write(
        spin_wg.join("modworldgenmain.lua"),
        "AddLevelPreInitAny(function() GLOBAL.pcall(function() while true do end end) end)\n",
    )
    .unwrap();

    let fail_wg = ws3.join("940203");
    fs::create_dir_all(fail_wg.join("scripts")).unwrap();
    fs::write(fail_wg.join("modinfo.lua"), "name='FailWg'\nversion='1'\napi_version_dst=10\ndst_compatible=true\npriority=5\n").unwrap();
    fs::write(fail_wg.join("scripts/fail_wg_priv.lua"), "return { secret = 'fail' }\n").unwrap();
    fs::write(
        fail_wg.join("modworldgenmain.lua"),
        "GLOBAL.require('fail_wg_priv')\nerror('fail_wg_boom')\n",
    )
    .unwrap();

    let good_wg = ws3.join("940202");
    fs::create_dir_all(good_wg.join("scripts")).unwrap();
    fs::write(good_wg.join("modinfo.lua"), "name='GoodWg'\nversion='1'\napi_version_dst=10\ndst_compatible=true\npriority=1\n").unwrap();
    fs::write(good_wg.join("scripts/wg_req_helper.lua"), "return 'req_ok'\n").unwrap();
    fs::write(
        good_wg.join("modworldgenmain.lua"),
        r#"
local helper = GLOBAL.require("wg_req_helper")
assert(helper == "req_ok", "worldgen mod-aware require failed!")
local ok_poison = pcall(GLOBAL.require, "poison_badinfo")
assert(not ok_poison, "failed-modinfo module must not be require-able in worldgen VM!")
local ok_failed_wg = pcall(GLOBAL.require, "fail_wg_priv")
assert(not ok_failed_wg, "failed worldgen mod must be removed from committed_wg and evicted!")
AddLevelPreInitAny(function(level)
    level.overrides.tag = "wg_" .. helper
end)
"#,
    )
    .unwrap();

    let mut wg_vfs3 = VirtualFs::open(wg_inst.clone()).unwrap();
    let mut wg_rt3 = WorkshopModRuntime::from_workshop_dir(&ws3, None)
        .unwrap()
        .with_callback_max_ops(2000);
    wg_rt3.evaluate_and_sort_modinfos();
    wg_rt3.mount_into_vfs(&mut wg_vfs3).unwrap();
    let wg_vfs3_arc = Arc::new(wg_vfs3);
    let base_vfs3 = Arc::new(VirtualFs::open(wg_inst).unwrap());
    let lua3 = LuaRuntime::new(Arc::clone(&base_vfs3) as Arc<dyn ScriptProvider>).unwrap();
    let out3 = lua3
        .generate_world_with_hook(&WorldGenConfig::forest(42), |lua| {
            wg_rt3.run_worldgen_mods(lua, &wg_vfs3_arc)
        })
        .unwrap();
    assert_eq!(out3.session_identifier, "wg_req_ok");
    let wg_errs = wg_rt3.worldgen_callback_errors();
    assert!(
        wg_errs
            .iter()
            .any(|e| e.contains("workshop-940201") && e.contains("budget exceeded")),
        "expected attributed worldgen budget error for workshop-940201, got: {wg_errs:?}"
    );

    // 5. R9 P2-2 & P2-3: immediate modmain failure keeps BaseVfs module, treats failed consumers
    //    as dead, and evicts ModPrivate module once its final live consumer also fails.
    let root4 = unique_temp_dir("r9_orphan_and_base");
    let install4 = make_minimal_install(&root4);
    write_stored_zip(
        &root4.join("data/databundles/scripts.zip"),
        &[
            ("scripts/empty.lua", b""),
            ("scripts/main.lua", b""),
            ("scripts/base_keep.lua", b"return { kept = true }\n"),
            ("scripts/base_boom.lua", b"error('base_boom')\n"),
        ],
    );
    let ws4 = root4.join("workshop");
    let m_base = ws4.join("950001");
    fs::create_dir_all(m_base.join("scripts")).unwrap();
    fs::write(m_base.join("modinfo.lua"), "name='BaseKeep'\nversion='1'\napi_version_dst=10\ndst_compatible=true\npriority=20\n").unwrap();
    fs::write(m_base.join("modmain.lua"), "GLOBAL.require('base_keep')\nGLOBAL.require('base_boom')\n").unwrap();
    let m_own = ws4.join("950002");
    fs::create_dir_all(m_own.join("scripts/prefabs")).unwrap();
    fs::write(m_own.join("modinfo.lua"), "name='PrivOwner'\nversion='1'\napi_version_dst=10\ndst_compatible=true\npriority=10\n").unwrap();
    fs::write(m_own.join("scripts/shared_priv_r9.lua"), "return { priv = 1 }\n").unwrap();
    fs::write(m_own.join("modmain.lua"), "GLOBAL.require('shared_priv_r9')\nPrefabFiles = { 'bad' }\n").unwrap();
    fs::write(m_own.join("scripts/prefabs/bad.lua"), "return Prefab('bad_r9_a', {})\n").unwrap();
    let m_cons = ws4.join("950003");
    fs::create_dir_all(m_cons.join("scripts/prefabs")).unwrap();
    fs::write(m_cons.join("modinfo.lua"), "name='PrivConsumer'\nversion='1'\napi_version_dst=10\ndst_compatible=true\npriority=5\n").unwrap();
    fs::write(m_cons.join("modmain.lua"), "GLOBAL.require('shared_priv_r9')\nPrefabFiles = { 'bad' }\n").unwrap();
    fs::write(m_cons.join("scripts/prefabs/bad.lua"), "return Prefab('bad_r9_b', {})\n").unwrap();
    let m_dead_cons = ws4.join("950004");
    fs::create_dir_all(m_dead_cons.join("scripts")).unwrap();
    fs::write(m_dead_cons.join("modinfo.lua"), "name='DeadConsumer'\nversion='1'\napi_version_dst=10\ndst_compatible=true\npriority=1\n").unwrap();
    fs::write(m_dead_cons.join("modmain.lua"), "GLOBAL.require('shared_priv_r9')\nerror('dead_consumer_boom')\n").unwrap();

    let mut vfs4 = VirtualFs::open(install4).unwrap();
    let mut rt4 = WorkshopModRuntime::from_workshop_dir(&ws4, None).unwrap();
    rt4.mount_into_vfs(&mut vfs4).unwrap();
    let vfs4_arc = Arc::new(vfs4);
    let lua4 = LuaRuntime::new(Arc::clone(&vfs4_arc) as Arc<dyn ScriptProvider>).unwrap();
    lua4.lua().load(
        r#"
        ACTIONS = {}; STRINGS = { ACTIONS = {} }; ACTION_MOD_IDS = {}; MOD_ACTIONS_BY_ACTION_CODE = {}
        TheNet = { GetServerModNames = function() return {} end }
        TheSim = { LoadPrefabs = function() end, GetModDirectoryNames = function() return {} end }
        local mt = {}
        Prefab = setmetatable({
            is_instance = function(obj) return type(obj) == "table" and getmetatable(obj) == mt end,
        }, { __call = function(_cls, name, fn, assets, deps)
            return setmetatable({ name = name, fn = fn, assets = assets or {}, deps = deps or {} }, mt)
        end })
        Prefabs = {}
        function LoadPrefabFile(path) local fn, err = loadfile(path); assert(fn, err); return { fn() } end
        function RegisterSinglePrefab(p) Prefabs[p.name] = p end
        "#,
    ).exec().unwrap();
    rt4.load_into_lua(lua4.lua(), vfs4_arc).unwrap();
    lua4.lua().load("ModManager.loadedprefabs = {}; ModManager:RegisterPrefabs()").exec().unwrap();
    let r9_ok: bool = lua4.lua().load(
        r#"
        assert(package.loaded.base_keep ~= nil, "immediate modmain rollback must never evict initialized BaseVfs module!")
        assert(package.loaded.base_boom == nil, "failed BaseVfs load sentinel must be evicted on rollback!")
        assert(package.loaded.shared_priv_r9 == nil, "ModPrivate module must be evicted once owner & all consumers die (incl. failed modmain consumer)!")
        return true
        "#,
    ).eval().unwrap();
    assert!(r9_ok);

    let _ = fs::remove_dir_all(root);
    let _ = fs::remove_dir_all(root2);
    let _ = fs::remove_dir_all(root_b);
    let _ = fs::remove_dir_all(root3);
    let _ = fs::remove_dir_all(root4);
}
