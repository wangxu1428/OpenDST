//! OpenDST 零运行时驻留开销的创意工坊 Mod 尝试性兼容沙盒（Tier-A/B/C 分级）。
#![allow(dead_code)]

pub mod audit;
pub mod modinfo;
pub mod sandbox;

pub use audit::{audit_local_workshop_mods, write_audit_json, WorkshopAuditSummary};
pub use modinfo::{parse_modinfo, ModInfo};
pub use sandbox::{ModHost, ModLoadReport, ModTier};

pub fn modcompat_version() -> &'static str {
    "0.2.0"
}

#[cfg(test)]
mod tests {
    use super::*;
    use opendst_sim::{
        ecs::EcsWorld,
        gameplay::RecipeRegistry,
        tuning::OfficialTuning,
    };
    use opendst_vfs::{DstInstallation, VirtualFs};
    use std::{fs, path::PathBuf, sync::Arc};

    struct TestInstall(PathBuf);

    impl TestInstall {
        fn new() -> Self {
            let root = std::env::temp_dir().join(format!(
                "opendst-modcompat-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|duration| duration.as_nanos())
                    .unwrap_or_default()
            ));
            let bundles = root.join("data/databundles");
            fs::create_dir_all(&bundles).expect("create test installation");
            // A valid empty ZIP archive is enough for VirtualFs indexing.
            fs::write(
                bundles.join("scripts.zip"),
                [80, 75, 5, 6, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
            )
            .expect("write empty scripts archive");
            Self(root)
        }

        fn vfs(&self) -> Arc<VirtualFs> {
            let install = DstInstallation::from_root(&self.0).expect("test install is valid");
            Arc::new(VirtualFs::open(install).expect("open test VFS"))
        }

        fn mod_dir(&self, name: &str, source: &str) -> PathBuf {
            let path = self.0.join(name);
            fs::create_dir_all(&path).expect("create test mod directory");
            fs::write(path.join("modmain.lua"), source).expect("write test modmain");
            path
        }
    }

    impl Drop for TestInstall {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn info(path: PathBuf, id: &str) -> ModInfo {
        ModInfo {
            workshop_id: id.to_owned(),
            path,
            name: id.to_owned(),
            ..ModInfo::default()
        }
    }

    #[test]
    fn tier_a_mod_mutates_tuning_and_adds_recipe_zero_tick() {
        let install = TestInstall::new();
        let path = install.mod_dir(
            "tier-a",
            r#"
                TUNING.WILSON_HEALTH = 200
                AddRecipe2("super_axe", { Ingredient("twigs", 1) }, TECH.NONE)
            "#,
        );
        let mut host = ModHost::new(install.vfs(), &OfficialTuning::default_cleanroom())
            .expect("create sandbox host");
        let report = host.load_mod(&info(path.clone(), "tier-a"), &path);
        assert_eq!(report.tier, ModTier::TierA_ZeroTickDataMod);
        assert_eq!(host.tuning_overrides.get("WILSON_HEALTH"), Some(&200.0));
        assert_eq!(host.recipes.len(), 1);
        assert_eq!(host.recipes[0].name, "super_axe");

        let mut world = EcsWorld::new(OfficialTuning::default_cleanroom());
        let mut recipes = RecipeRegistry::new_default();
        host.apply_to_world(&mut world, &mut recipes);
        assert_eq!(world.tuning.core.wilson_health, 200.0);
        assert!(recipes.get("super_axe").is_some());
        assert_eq!(world.step_parallel(1.0 / 30.0).hook_events, 0);
    }

    #[test]
    fn tier_b_mod_fires_lua_hook_on_death_only() {
        let install = TestInstall::new();
        let path = install.mod_dir(
            "tier-b",
            r#"
                AddPrefabPostInit("spider", function(inst)
                    inst:ListenForEvent("death", function() end)
                end)
            "#,
        );
        let mut host = ModHost::new(install.vfs(), &OfficialTuning::default_cleanroom())
            .expect("create sandbox host");
        let report = host.load_mod(&info(path.clone(), "tier-b"), &path);
        assert_eq!(report.tier, ModTier::TierB_EventHookedGameplayMod);

        let mut world = EcsWorld::new(OfficialTuning::default_cleanroom());
        let spider_id = world.spawn_prefab("spider", 0.0, 0.0);
        let player_id = world.spawn_prefab("wilson", 100.0, 100.0);
        host.apply_to_world(&mut world, &mut RecipeRegistry::new_default());
        let spider_slot = world.slot_of(spider_id).expect("spider slot");
        let player_slot = world.slot_of(player_id).expect("player slot");
        assert_ne!(world.lua_hook_mask[spider_slot], 0);
        assert_eq!(world.lua_hook_mask[player_slot], 0);

        world.hp[spider_slot] = 0.0;
        world.hp[player_slot] = 0.0;
        let summary = world.step_parallel(1.0 / 30.0);
        assert_eq!(summary.hook_events, 1);
        let events = world.drain_hook_events();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].entity_id, spider_id);
        assert_eq!(host.dispatch_hook_events(&mut world, &events), 1);
    }

    #[test]
    fn tier_c_bad_mod_is_isolated_without_panic() {
        let install = TestInstall::new();
        let vfs = install.vfs();
        let invalid_path = install.mod_dir("syntax-error", "this is not valid Lua !!!");
        let evil_path = install.mod_dir(
            "deep-patch",
            r#"
                debug.setupvalue(function() end, 1, "forced")
            "#,
        );

        let mut invalid_host =
            ModHost::new(Arc::clone(&vfs), &OfficialTuning::default_cleanroom()).unwrap();
        let invalid = invalid_host.load_mod(&info(invalid_path.clone(), "syntax-error"), &invalid_path);
        assert_eq!(invalid.tier, ModTier::TierC_UnsupportedDeepPatch);
        assert!(invalid.error.is_some());

        let mut evil_host = ModHost::new(vfs, &OfficialTuning::default_cleanroom()).unwrap();
        let evil = evil_host.load_mod(&info(evil_path.clone(), "deep-patch"), &evil_path);
        assert_eq!(evil.tier, ModTier::TierC_UnsupportedDeepPatch);
    }

    #[test]
    fn audit_real_local_workshop_mods_if_installed() {
        let Ok(install) = DstInstallation::discover() else {
            return;
        };
        let summary = audit_local_workshop_mods(&install).expect("audit local workshop mods");
        assert_eq!(summary.rust_panics, 0);
        if summary.total_discovered > 0 {
            assert!(summary.modinfo_parsed_ok * 100 / summary.total_discovered >= 90);
        }
        assert!(summary.runtime_overhead_pct < 15.0);
    }
}
