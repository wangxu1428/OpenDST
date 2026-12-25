//! 零运行时驻留开销的创意工坊 `modmain.lua` 执行沙盒（Tier-A / Tier-B / Tier-C 三级隔离）。

use crate::modinfo::ModInfo;
use mlua::{HookTriggers, Lua, MultiValue, RegistryKey, Table, Value};
use opendst_sim::ecs::{
    EcsWorld, ModHookEvent, HOOK_ON_ATTACK, HOOK_ON_BUILT, HOOK_ON_DEATH, HOOK_ON_EAT,
    HOOK_ON_EQUIP, HOOK_ON_HIT, HOOK_ON_PERISH, HOOK_ON_PICKED, HOOK_ON_SPAWN,
    HOOK_ON_STATE_CHANGE, HOOK_ON_WORKED,
};
use opendst_sim::gameplay::{RecipeDef, RecipeRegistry};
use opendst_sim::tuning::OfficialTuning;
use opendst_vfs::VirtualFs;
use rustc_hash::FxHashMap;
use serde::{Deserialize, Serialize};
use std::cell::RefCell;
use std::fs;
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;

#[allow(non_camel_case_types)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ModTier {
    ClientOnlySkipped,
    TierA_ZeroTickDataMod,
    TierB_EventHookedGameplayMod,
    TierC_UnsupportedDeepPatch,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModLoadReport {
    pub workshop_id: String,
    pub name: String,
    pub tier: ModTier,
    pub tuning_writes: usize,
    pub recipes_added: usize,
    pub ingredients_added: usize,
    pub prefab_postinits: usize,
    pub event_hooks_registered: usize,
    pub asset_count: usize,
    pub error: Option<String>,
}

#[derive(Default)]
struct SandboxCapture {
    tuning_overrides: FxHashMap<String, f64>,
    recipes: Vec<RecipeDef>,
    ingredients: Vec<(String, Vec<(String, f32)>)>,
    prefab_postinits: FxHashMap<String, Vec<RegistryKey>>,
    any_postinits: Vec<RegistryKey>,
    sim_postinits: Vec<RegistryKey>,
    custom_prefabs: Vec<String>,
    entity_listeners: FxHashMap<(u32, u64), Vec<RegistryKey>>,
    tuning_writes: usize,
    recipes_added: usize,
    ingredients_added: usize,
    prefab_postinits_count: usize,
    event_hooks_registered: usize,
    asset_count: usize,
    deep_patch_attempted: bool,
    hook_errors: usize,
}

pub fn event_name_to_hook_bit(name: &str) -> u64 {
    match name.trim().to_ascii_lowercase().as_str() {
        "onspawn" | "spawn" => HOOK_ON_SPAWN,
        "onattackother" | "attack" | "onattack" => HOOK_ON_ATTACK,
        "attacked" | "onhit" | "hit" => HOOK_ON_HIT,
        "death" | "ondeath" => HOOK_ON_DEATH,
        "oneat" | "eat" => HOOK_ON_EAT,
        "worked" | "onworked" | "onfinishwork" => HOOK_ON_WORKED,
        "picked" | "onpicked" => HOOK_ON_PICKED,
        "onbuilt" | "built" => HOOK_ON_BUILT,
        "equipped" | "onequip" => HOOK_ON_EQUIP,
        "perished" | "onperish" => HOOK_ON_PERISH,
        "newstate" | "statechange" => HOOK_ON_STATE_CHANGE,
        _ => HOOK_ON_STATE_CHANGE,
    }
}

fn make_noop_proxy(lua: &Lua) -> mlua::Result<Table> {
    let t = lua.create_table()?;
    let mt = lua.create_table()?;
    mt.set(
        "__index",
        lua.create_function(|lua, (_self, _key): (Value, Value)| -> mlua::Result<Value> {
            Ok(Value::Table(make_noop_proxy(lua)?))
        })?,
    )?;
    mt.set(
        "__newindex",
        lua.create_function(|_, (_self, _k, _v): (Value, Value, Value)| Ok(()))?,
    )?;
    mt.set(
        "__call",
        lua.create_function(|lua, _args: MultiValue| -> mlua::Result<Value> {
            Ok(Value::Table(make_noop_proxy(lua)?))
        })?,
    )?;
    mt.set("__tostring", lua.create_function(|_, _: Value| Ok("OpenDSTProxy"))?)?;
    mt.set("__add", lua.create_function(|_, _: MultiValue| Ok(0.0f64))?)?;
    mt.set("__sub", lua.create_function(|_, _: MultiValue| Ok(0.0f64))?)?;
    mt.set("__mul", lua.create_function(|_, _: MultiValue| Ok(1.0f64))?)?;
    mt.set("__div", lua.create_function(|_, _: MultiValue| Ok(1.0f64))?)?;
    mt.set("__concat", lua.create_function(|_, _: MultiValue| Ok(""))?)?;
    mt.set("__len", lua.create_function(|_, _: Value| Ok(0usize))?)?;
    t.set_metatable(Some(mt));
    Ok(t)
}

fn make_tuning_proxy(
    lua: &Lua,
    base: &FxHashMap<String, f64>,
    capture: Rc<RefCell<SandboxCapture>>,
) -> mlua::Result<Table> {
    let backing = lua.create_table()?;
    for (k, &v) in base {
        if !k.contains('.') {
            backing.raw_set(k.as_str(), v)?;
        }
    }
    let proxy = lua.create_table()?;
    let mt = lua.create_table()?;
    let backing_get = backing.clone();
    mt.set(
        "__index",
        lua.create_function(move |lua, (_self, key): (Value, Value)| -> mlua::Result<Value> {
            let v: Value = backing_get.raw_get(key.clone())?;
            if !v.is_nil() {
                return Ok(v);
            }
            Ok(Value::Table(make_noop_proxy(lua)?))
        })?,
    )?;
    let backing_set = backing;
    mt.set(
        "__newindex",
        lua.create_function(move |_, (_self, key, val): (Value, Value, Value)| {
            backing_set.raw_set(key.clone(), val.clone())?;
            if let Value::String(s) = key {
                if let Ok(ks) = s.to_str() {
                    let num = match val {
                        Value::Number(n) => Some(n),
                        Value::Integer(i) => Some(i as f64),
                        Value::Boolean(b) => Some(if b { 1.0 } else { 0.0 }),
                        _ => None,
                    };
                    if let Some(n) = num {
                        let mut cap = capture.borrow_mut();
                        cap.tuning_overrides.insert(ks.to_owned(), n);
                        cap.tuning_writes += 1;
                    }
                }
            }
            Ok(())
        })?,
    )?;
    proxy.set_metatable(Some(mt));
    Ok(proxy)
}

pub struct ModHost {
    lua: Lua,
    vfs: Arc<VirtualFs>,
    capture: Rc<RefCell<SandboxCapture>>,
    pub tuning_overrides: FxHashMap<String, f64>,
    pub recipes: Vec<RecipeDef>,
    pub ingredient_overrides: Vec<(String, Vec<(String, f32)>)>,
    pub reports: Vec<ModLoadReport>,
    pub custom_prefabs: Vec<String>,
}

impl ModHost {
    pub fn new(vfs: Arc<VirtualFs>, base_tuning: &OfficialTuning) -> Result<Self, String> {
        let lua = unsafe { Lua::unsafe_new() };
        lua.set_hook(HookTriggers::new().every_nth_instruction(250_000), |_, _| {
            Err(mlua::Error::RuntimeError("modmain instruction limit exceeded".into()))
        });
        let capture = Rc::new(RefCell::new(SandboxCapture::default()));
        let globals = lua.globals();

        globals.set("GLOBAL", globals.clone()).map_err(|e| e.to_string())?;
        globals.set("PLATFORM", "WIN32_STEAM").map_err(|e| e.to_string())?;
        globals.set("BRANCH", "release").map_err(|e| e.to_string())?;
        globals.set("CONFIGURATION", "PRODUCTION").map_err(|e| e.to_string())?;
        globals.set("print", lua.create_function(|_, _: MultiValue| Ok(())).map_err(|e| e.to_string())?)
            .map_err(|e| e.to_string())?;
        globals.set("nolineprint", lua.create_function(|_, _: MultiValue| Ok(())).map_err(|e| e.to_string())?)
            .map_err(|e| e.to_string())?;

        // 严格遵守净室红线：CheckOwnership 恒返 false
        let inv = lua.create_table().map_err(|e| e.to_string())?;
        inv.set("CheckOwnership", lua.create_function(|_, _: MultiValue| Ok(false)).map_err(|e| e.to_string())?)
            .map_err(|e| e.to_string())?;
        globals.set("TheInventory", inv).map_err(|e| e.to_string())?;

        let net = lua.create_table().map_err(|e| e.to_string())?;
        net.set("GetIsServer", lua.create_function(|_, _: MultiValue| Ok(true)).map_err(|e| e.to_string())?)
            .map_err(|e| e.to_string())?;
        net.set("GetIsMasterSimulation", lua.create_function(|_, _: MultiValue| Ok(true)).map_err(|e| e.to_string())?)
            .map_err(|e| e.to_string())?;
        net.set("GetIsClient", lua.create_function(|_, _: MultiValue| Ok(false)).map_err(|e| e.to_string())?)
            .map_err(|e| e.to_string())?;
        net.set("IsDedicated", lua.create_function(|_, _: MultiValue| Ok(true)).map_err(|e| e.to_string())?)
            .map_err(|e| e.to_string())?;
        globals.set("TheNet", net).map_err(|e| e.to_string())?;

        for name in [
            "TheSim", "TheShard", "TheWorld", "STRINGS", "TECH", "RECIPETABS", "ACTIONS",
            "EQUIPSLOTS", "CHARACTER_INGREDIENT", "RPC", "WORLD_TILES", "GROUND",
        ] {
            globals.set(name, make_noop_proxy(&lua).map_err(|e| e.to_string())?)
                .map_err(|e| e.to_string())?;
        }
        globals.set("ThePlayer", Value::Nil).map_err(|e| e.to_string())?;
        globals.set(
            "Ingredient",
            lua.create_function(|lua, (name, count): (String, Option<u16>)| {
                let t = lua.create_table()?;
                t.set("type", name)?;
                t.set("amount", count.unwrap_or(1))?;
                Ok(t)
            })
            .map_err(|e| e.to_string())?,
        )
        .map_err(|e| e.to_string())?;

        let tuning_tbl = make_tuning_proxy(&lua, &base_tuning.raw_numbers, Rc::clone(&capture))
            .map_err(|e| e.to_string())?;
        globals.set("TUNING", tuning_tbl).map_err(|e| e.to_string())?;

        let dbg = lua.create_table().map_err(|e| e.to_string())?;
        let cap_dbg = Rc::clone(&capture);
        dbg.set(
            "setupvalue",
            lua.create_function(move |_, _: MultiValue| -> mlua::Result<Value> {
                cap_dbg.borrow_mut().deep_patch_attempted = true;
                Ok(Value::Nil)
            })
            .map_err(|e| e.to_string())?,
        )
        .map_err(|e| e.to_string())?;
        let cap_dbg2 = Rc::clone(&capture);
        dbg.set(
            "getupvalue",
            lua.create_function(move |_, _: MultiValue| -> mlua::Result<(Value, Value)> {
                cap_dbg2.borrow_mut().deep_patch_attempted = true;
                Ok((Value::Nil, Value::Nil))
            })
            .map_err(|e| e.to_string())?,
        )
        .map_err(|e| e.to_string())?;
        dbg.set("getinfo", lua.create_function(|lua, _: MultiValue| Ok(lua.create_table()?)).map_err(|e| e.to_string())?)
            .map_err(|e| e.to_string())?;
        globals.set("debug", dbg).map_err(|e| e.to_string())?;

        Ok(Self {
            lua,
            vfs,
            capture,
            tuning_overrides: FxHashMap::default(),
            recipes: Vec::new(),
            ingredient_overrides: Vec::new(),
            reports: Vec::new(),
            custom_prefabs: Vec::new(),
        })
    }

    pub fn load_mod(&mut self, info: &ModInfo, mod_dir: &Path) -> ModLoadReport {
        if info.client_only_mod && !info.all_clients_require_mod && !info.server_only_mod {
            let report = ModLoadReport {
                workshop_id: info.workshop_id.clone(),
                name: info.name.clone(),
                tier: ModTier::ClientOnlySkipped,
                tuning_writes: 0,
                recipes_added: 0,
                ingredients_added: 0,
                prefab_postinits: 0,
                event_hooks_registered: 0,
                asset_count: 0,
                error: None,
            };
            self.reports.push(report.clone());
            return report;
        }

        let modmain_path = mod_dir.join("modmain.lua");
        let Ok(source) = fs::read_to_string(&modmain_path) else {
            let report = ModLoadReport {
                workshop_id: info.workshop_id.clone(),
                name: info.name.clone(),
                tier: ModTier::TierC_UnsupportedDeepPatch,
                tuning_writes: 0,
                recipes_added: 0,
                ingredients_added: 0,
                prefab_postinits: 0,
                event_hooks_registered: 0,
                asset_count: 0,
                error: Some("missing modmain.lua".into()),
            };
            self.reports.push(report.clone());
            return report;
        };

        let before = {
            let c = self.capture.borrow();
            (
                c.tuning_writes,
                c.recipes_added,
                c.ingredients_added,
                c.prefab_postinits_count,
                c.event_hooks_registered,
                c.asset_count,
                c.deep_patch_attempted,
            )
        };

        let env_res = self.build_mod_env(info, mod_dir);
        let exec_err = match env_res {
            Ok(env) => self
                .lua
                .load(&source)
                .set_name(format!("@{}", modmain_path.display()))
                .set_environment(env)
                .exec()
                .err()
                .map(|e| e.to_string()),
            Err(e) => Some(e.to_string()),
        };

        let after = {
            let c = self.capture.borrow();
            (
                c.tuning_writes - before.0,
                c.recipes_added - before.1,
                c.ingredients_added - before.2,
                c.prefab_postinits_count - before.3,
                c.event_hooks_registered - before.4,
                c.asset_count - before.5,
                c.deep_patch_attempted && !before.6,
            )
        };

        {
            let c = self.capture.borrow();
            self.tuning_overrides = c.tuning_overrides.clone();
            self.recipes = c.recipes.clone();
            self.ingredient_overrides = c.ingredients.clone();
            self.custom_prefabs = c.custom_prefabs.clone();
        }

        let tier = if exec_err.is_some() || after.6 {
            ModTier::TierC_UnsupportedDeepPatch
        } else if after.4 > 0 || after.3 > 0 {
            ModTier::TierB_EventHookedGameplayMod
        } else {
            ModTier::TierA_ZeroTickDataMod
        };

        let report = ModLoadReport {
            workshop_id: info.workshop_id.clone(),
            name: info.name.clone(),
            tier,
            tuning_writes: after.0,
            recipes_added: after.1,
            ingredients_added: after.2,
            prefab_postinits: after.3,
            event_hooks_registered: after.4,
            asset_count: after.5,
            error: exec_err,
        };
        self.reports.push(report.clone());
        report
    }

    fn build_mod_env(&self, info: &ModInfo, mod_dir: &Path) -> mlua::Result<Table> {
        let lua = &self.lua;
        let globals = lua.globals();
        let env = lua.create_table()?;
        let mt = lua.create_table()?;
        let g_clone = globals.clone();
        mt.set(
            "__index",
            lua.create_function(move |_, (_t, k): (Value, Value)| -> mlua::Result<Value> {
                g_clone.get(k)
            })?,
        )?;
        env.set_metatable(Some(mt));

        env.set("GLOBAL", globals)?;
        env.set("env", env.clone())?;
        env.set("ENV", env.clone())?;
        env.set("modname", format!("workshop-{}", info.workshop_id))?;
        env.set("MODROOT", format!("{}/", mod_dir.display()))?;
        env.set("Assets", lua.create_table()?)?;
        env.set("PrefabFiles", lua.create_table()?)?;

        let cfg_tbl = lua.create_table()?;
        for (k, v) in &info.configuration_defaults {
            match v {
                serde_json::Value::Bool(b) => cfg_tbl.set(k.as_str(), *b)?,
                serde_json::Value::Number(n) => {
                    if let Some(f) = n.as_f64() {
                        cfg_tbl.set(k.as_str(), f)?;
                    }
                }
                serde_json::Value::String(s) => cfg_tbl.set(k.as_str(), s.as_str())?,
                _ => {}
            }
        }
        env.set(
            "GetModConfigData",
            lua.create_function(move |_, key: String| -> mlua::Result<Value> {
                cfg_tbl.get(key)
            })?,
        )?;

        let cap_asset = Rc::clone(&self.capture);
        env.set(
            "Asset",
            lua.create_function(move |lua, (atype, file): (String, String)| {
                cap_asset.borrow_mut().asset_count += 1;
                let t = lua.create_table()?;
                t.set("type", atype)?;
                t.set("file", file)?;
                Ok(t)
            })?,
        )?;

        let cap_prefab = Rc::clone(&self.capture);
        env.set(
            "Prefab",
            lua.create_function(move |lua, (name, _fn): (String, Value)| {
                cap_prefab.borrow_mut().custom_prefabs.push(name.clone());
                let t = lua.create_table()?;
                t.set("name", name)?;
                Ok(t)
            })?,
        )?;

        for rec_fn in ["AddRecipe", "AddRecipe2"] {
            let cap_rec = Rc::clone(&self.capture);
            env.set(
                rec_fn,
                lua.create_function(move |_, (name, ings): (String, Option<Table>)| {
                    let mut parsed_ings = Vec::new();
                    if let Some(tbl) = ings {
                        for val in tbl.sequence_values::<Table>().flatten() {
                            let t: String = val.get("type").unwrap_or_default();
                            let a: u16 = val.get("amount").unwrap_or(1);
                            if !t.is_empty() {
                                parsed_ings.push((t, a));
                            }
                        }
                    }
                    let mut cap = cap_rec.borrow_mut();
                    cap.recipes.push(RecipeDef {
                        name,
                        ingredients: parsed_ings,
                        tech_tier: 0,
                        is_structure: false,
                        output_count: 1,
                    });
                    cap.recipes_added += 1;
                    Ok(())
                })?,
            )?;
        }

        let cap_ing = Rc::clone(&self.capture);
        env.set(
            "AddIngredientValues",
            lua.create_function(move |_, (names, tags): (Table, Table)| {
                let mut tag_vec = Vec::new();
                for pair in tags.pairs::<String, f32>().flatten() {
                    tag_vec.push(pair);
                }
                let mut cap = cap_ing.borrow_mut();
                for n in names.sequence_values::<String>().flatten() {
                    cap.ingredients.push((n, tag_vec.clone()));
                    cap.ingredients_added += 1;
                }
                Ok(())
            })?,
        )?;

        let cap_ppi = Rc::clone(&self.capture);
        env.set(
            "AddPrefabPostInit",
            lua.create_function(move |lua, (prefab, cb): (String, mlua::Function)| {
                let key = lua.create_registry_value(cb)?;
                let mut cap = cap_ppi.borrow_mut();
                cap.prefab_postinits.entry(prefab).or_default().push(key);
                cap.prefab_postinits_count += 1;
                Ok(())
            })?,
        )?;

        let cap_any = Rc::clone(&self.capture);
        env.set(
            "AddPrefabPostInitAny",
            lua.create_function(move |lua, cb: mlua::Function| {
                let key = lua.create_registry_value(cb)?;
                let mut cap = cap_any.borrow_mut();
                cap.any_postinits.push(key);
                cap.prefab_postinits_count += 1;
                Ok(())
            })?,
        )?;

        let cap_sim = Rc::clone(&self.capture);
        env.set(
            "AddSimPostInit",
            lua.create_function(move |lua, cb: mlua::Function| {
                let key = lua.create_registry_value(cb)?;
                cap_sim.borrow_mut().sim_postinits.push(key);
                Ok(())
            })?,
        )?;

        // 常见 Mod 全局辅助表与函数，避免大型内容 Mod 在第 1~10 行提前退出
        for tbl_name in [
            "env", "TUNING", "STRINGS", "TECH", "RECIPETABS", "ACTIONS", "EQUIPSLOTS",
            "CHARACTER_INGREDIENT", "RPC", "WORLD_TILES", "GROUND", "FOODTYPE", "FOODGROUP",
            "FUELTYPE", "MATERIALS", "SEASONS", "COLLISION", "GLOBAL_POSITIONS",
        ] {
            if !env.contains_key(tbl_name)? && tbl_name != "env" && tbl_name != "TUNING" {
                env.set(tbl_name, make_noop_proxy(lua)?)?;
            }
        }
        env.set("known_assert", lua.create_function(|_, _: MultiValue| Ok(true))?)?;
        env.set("GetTime", lua.create_function(|_, ()| Ok(0.0f64))?)?;
        env.set("GetTick", lua.create_function(|_, ()| Ok(0u64))?)?;
        env.set("GetTickTime", lua.create_function(|_, ()| Ok(1.0f64 / 30.0))?)?;
        env.set("TheNet", env.get::<Table>("GLOBAL")?.get::<Table>("TheNet")?)?;
        env.set("TheInventory", env.get::<Table>("GLOBAL")?.get::<Table>("TheInventory")?)?;
        env.set("FRAMES", 1.0f64 / 30.0)?;
        env.set("TOTAL_DAY_TIME", 480.0f64)?;
        env.set("SEG_TIME", 30.0f64)?;

        for stub_fn in [
            "AddComponentPostInit",
            "AddPlayerPostInit",
            "AddClassPostConstruct",
            "AddStategraphPostInit",
            "AddBrainPostInit",
            "AddAction",
            "AddComponentAction",
            "AddModRPCHandler",
            "AddClientModRPCHandler",
            "AddShardModRPCHandler",
            "AddModCharacter",
            "AddMinimapAtlas",
            "AddReplicableComponent",
            "AddTile",
            "AddGlobalClassPostConstruct",
        ] {
            env.set(stub_fn, lua.create_function(|_, _: MultiValue| Ok(()))?)?;
        }

        let mod_root = mod_dir.to_path_buf();
        let env_for_import = env.clone();
        env.set(
            "modimport",
            lua.create_function(move |lua, rel: String| {
                let clean = rel.replace('\\', "/");
                if clean.contains("..") {
                    return Ok(());
                }
                let p = mod_root.join(&clean);
                if p.is_file() {
                    if let Ok(code) = fs::read_to_string(&p) {
                        lua.load(&code)
                            .set_name(format!("@{}", p.display()))
                            .set_environment(env_for_import.clone())
                            .exec()?;
                    }
                }
                Ok(())
            })?,
        )?;

        let mod_root_req = mod_dir.to_path_buf();
        let vfs_req = Arc::clone(&self.vfs);
        env.set(
            "require",
            lua.create_function(move |lua, modpath: String| -> mlua::Result<Value> {
                let low = modpath.to_ascii_lowercase();
                if low.starts_with("widgets/") || low.starts_with("screens/") || low.contains("widgets.") {
                    return Ok(Value::Table(make_noop_proxy(lua)?));
                }
                let rel = modpath.replace('.', "/") + ".lua";
                let local = mod_root_req.join("scripts").join(&rel);
                if local.is_file() {
                    if let Ok(code) = fs::read_to_string(&local) {
                        return lua.load(&code).eval::<Value>();
                    }
                }
                let _ = vfs_req.exists(&format!("scripts/{rel}"));
                Ok(Value::Table(make_noop_proxy(lua)?))
            })?,
        )?;

        Ok(env)
    }

    pub fn apply_to_world(&mut self, world: &mut EcsWorld, recipes: &mut RecipeRegistry) {
        for (k, &v) in &self.tuning_overrides {
            world.tuning.set_number(k, v);
        }
        world.tuning.refresh_core_from_raw();
        for r in &self.recipes {
            recipes.register(r.clone());
        }

        let slots_len = world.ids.len();
        for slot in 0..slots_len {
            if world.alive[slot] == 0 {
                continue;
            }
            let prefab = world.prefab_name(slot).to_owned();
            let eid = world.ids[slot];
            let has_specific = self.capture.borrow().prefab_postinits.contains_key(&prefab);
            if !has_specific && self.capture.borrow().any_postinits.is_empty() {
                continue;
            }
            let inst = match self.make_entity_proxy(eid, &prefab) {
                Ok(t) => t,
                Err(_) => continue,
            };
            let cap_ref = Rc::clone(&self.capture);
            let _ = inst.set(
                "ListenForEvent",
                self.lua
                    .create_function(move |lua, (_self, ev_name, cb): (Value, String, mlua::Function)| {
                        let bit = event_name_to_hook_bit(&ev_name);
                        if let Ok(key) = lua.create_registry_value(cb) {
                            let mut cap = cap_ref.borrow_mut();
                            cap.entity_listeners.entry((eid, bit)).or_default().push(key);
                            cap.event_hooks_registered += 1;
                        }
                        Ok(())
                    })
                    .unwrap(),
            );
            let keys_to_call: Vec<mlua::Function> = {
                let cap = self.capture.borrow();
                let mut fns = Vec::new();
                if let Some(list) = cap.prefab_postinits.get(&prefab) {
                    for k in list {
                        if let Ok(f) = self.lua.registry_value::<mlua::Function>(k) {
                            fns.push(f);
                        }
                    }
                }
                for k in &cap.any_postinits {
                    if let Ok(f) = self.lua.registry_value::<mlua::Function>(k) {
                        fns.push(f);
                    }
                }
                fns
            };
            for f in keys_to_call {
                let _ = f.call::<()>(inst.clone());
            }
            let mut hook_bits_added = 0u64;
            for ((id, bit), _) in &self.capture.borrow().entity_listeners {
                if *id == eid {
                    hook_bits_added |= *bit;
                }
            }
            if hook_bits_added != 0 {
                world.lua_hook_mask[slot] |= hook_bits_added;
            }
        }
    }

    fn make_entity_proxy(&self, entity_id: u32, prefab: &str) -> mlua::Result<Table> {
        let inst = self.lua.create_table()?;
        inst.set("GUID", entity_id)?;
        inst.set("prefab", prefab)?;
        inst.set("Transform", make_noop_proxy(&self.lua)?)?;
        inst.set("AnimState", make_noop_proxy(&self.lua)?)?;
        inst.set("Network", make_noop_proxy(&self.lua)?)?;
        inst.set("components", make_noop_proxy(&self.lua)?)?;
        inst.set("AddTag", self.lua.create_function(|_, _: MultiValue| Ok(()))?)?;
        inst.set("HasTag", self.lua.create_function(|_, _: MultiValue| Ok(false))?)?;
        inst.set("DoTaskInTime", self.lua.create_function(|_, _: MultiValue| Ok(()))?)?;
        inst.set("DoPeriodicTask", self.lua.create_function(|_, _: MultiValue| Ok(()))?)?;
        Ok(inst)
    }

    pub fn dispatch_hook_events(&mut self, world: &mut EcsWorld, events: &[ModHookEvent]) -> usize {
        if events.is_empty() {
            return 0;
        }
        let mut fired = 0usize;
        for ev in events {
            let fns: Vec<mlua::Function> = {
                let cap = self.capture.borrow();
                let Some(keys) = cap.entity_listeners.get(&(ev.entity_id, ev.hook_bit)) else {
                    continue;
                };
                keys.iter()
                    .filter_map(|k| self.lua.registry_value::<mlua::Function>(k).ok())
                    .collect()
            };
            if fns.is_empty() {
                continue;
            }
            let prefab = world.prefab_name(ev.slot as usize).to_owned();
            let inst = match self.make_entity_proxy(ev.entity_id, &prefab) {
                Ok(t) => t,
                Err(_) => continue,
            };
            for f in fns {
                match f.call::<()>(inst.clone()) {
                    Ok(()) => fired += 1,
                    Err(_) => {
                        self.capture.borrow_mut().hook_errors += 1;
                    }
                }
            }
        }
        fired
    }
}
