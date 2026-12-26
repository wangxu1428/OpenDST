// License: LicenseRef-Freeware-Non-Commercial

use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use opendst_vfs::{
    discover_workshop_root, parse_modinfo_metadata, DstInstallation, VirtualFs,
    WorkshopModRegistry, MAX_MODINFO_BYTES,
};
use zip::write::SimpleFileOptions;
use zip::ZipWriter;

static TEST_COUNTER: AtomicU64 = AtomicU64::new(0);

fn temp_dir(label: &str) -> PathBuf {
    let id = TEST_COUNTER.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!(
        "opendst-vfs-ws-{label}-{}-{id}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn make_zip(path: &Path, entries: &[(&str, &[u8])]) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let file = File::create(path).unwrap();
    let mut writer = ZipWriter::new(file);
    for (name, bytes) in entries {
        writer
            .start_file(*name, SimpleFileOptions::default())
            .unwrap();
        writer.write_all(bytes).unwrap();
    }
    writer.finish().unwrap();
}

fn make_mock_install(root: &Path) -> DstInstallation {
    make_zip(
        &root.join("data/databundles/scripts.zip"),
        &[("scripts/base.lua", b"return 'base'")],
    );
    make_zip(
        &root.join("data/databundles/images.zip"),
        &[("images/shared.tex", b"BASE_TEX")],
    );
    make_zip(&root.join("data/databundles/anim_dynamic.zip"), &[]);
    DstInstallation::from_root(root).unwrap()
}

#[test]
fn parses_modinfo_comments_brackets_escapes_conditionals_and_latin1() {
    let src = b"\xef\xbb\xbf\
-- header comment\n\
local name = 'SHOULD_BE_IGNORED'\n\
local L = locale ~= \"zh\" and locale ~= \"zhr\"\n\
local function en_zh(en, zh) return en end\n\
name = L and \"Show Me (New)\" or \"Show Me (ZH)\"\n\
author = -- inline comment\n\
[=[\nCaf\xe9 Dev\n]=]\n\
version=\"1.2.3\"api_version = 6\n\
api_version_dst = 10\n\
dst_compatible = true\n\
client_only_mod = false\n\
all_clients_require_mod = true\n\
priority = -12.5\n\
function DoInit()\n\
  name = 'FUNC_LOCAL_IGNORE'\n\
  priority = 999\n\
end\n\
configuration_options = { { name = 'OPT_IGNORE', default = 1 } }\n\
env.name = 'MEMBER_IGNORE'\n\
if locale == \"zh\" then\n\
  name = \"OVERRIDE_IGNORE\"\n\
  version = \"9.9.9\"\n\
end\n\
";
    let parsed = parse_modinfo_metadata(src);
    assert_eq!(parsed.name.as_deref(), Some("Show Me (New)"));
    assert_eq!(parsed.author.as_deref(), Some("Café Dev\n"));
    assert_eq!(parsed.version.as_deref(), Some("1.2.3"));
    assert_eq!(parsed.api_version, Some(6));
    assert_eq!(parsed.api_version_dst, Some(10));
    assert_eq!(parsed.dst_compatible, Some(true));
    assert_eq!(parsed.client_only_mod, Some(false));
    assert_eq!(parsed.all_clients_require_mod, Some(true));
    assert_eq!(parsed.priority, Some(-12.5));

    // Helper call + escaped short string + string concat
    let helper_src = br#"
        name = en_zh("Combined Status", "ZH")
        author = "A\"B\tC" .. "!"
        version = '0.9' .. '.1'
        priority = +42
    "#;
    let p2 = parse_modinfo_metadata(helper_src);
    assert_eq!(p2.name.as_deref(), Some("Combined Status"));
    assert_eq!(p2.author.as_deref(), Some("A\"B\tC!"));
    assert_eq!(p2.version.as_deref(), Some("0.9.1"));
    assert_eq!(p2.priority, Some(42.0));

    // Oversized input (> 2 MiB) and unclosed delimiters never panic
    let mut huge = vec![b' '; MAX_MODINFO_BYTES + 1024];
    huge[..15].copy_from_slice(b"name = [[hello ");
    let p3 = parse_modinfo_metadata(&huge);
    assert!(p3.name.is_some());
}

#[test]
fn scans_sorts_by_priority_and_enforces_overlay_precedence_and_prefixed_paths() {
    let root = temp_dir("overlay");
    let install_root = root.join("steamapps/common/Don't Starve Together");
    let ws_root = root.join("steamapps/workshop/content/322330");
    fs::create_dir_all(&ws_root).unwrap();

    // Mod A: high priority (+100)
    let mod_a = ws_root.join("200002");
    fs::create_dir_all(mod_a.join("images")).unwrap();
    fs::create_dir_all(mod_a.join("scripts")).unwrap();
    fs::write(
        mod_a.join("modinfo.lua"),
        "name = \"Mod Alpha\"\nauthor = \"Alice\"\nversion = \"2.0\"\napi_version = 10\ndst_compatible = true\nclient_only_mod = false\nall_clients_require_mod = true\npriority = 100\n",
    )
    .unwrap();
    fs::write(mod_a.join("modmain.lua"), "return 'A_MAIN'").unwrap();
    fs::write(mod_a.join("scripts/mod_a.lua"), "return 'A_SCRIPT'").unwrap();
    fs::write(mod_a.join("images/shared.tex"), b"MOD_A_TEX").unwrap();

    // Mod B: low priority (-10), also has modmain + shared.tex + unique b_only.tex
    let mod_b = ws_root.join("workshop-100001");
    fs::create_dir_all(mod_b.join("images")).unwrap();
    fs::write(
        mod_b.join("modinfo.lua"),
        "name = \"Mod Beta\"\npriority = -10\ndst_compatible = true\n",
    )
    .unwrap();
    fs::write(mod_b.join("modmain.lua"), "return 'B_MAIN'").unwrap();
    fs::write(mod_b.join("modworldgenmain.lua"), "return 'B_WORLDGEN'").unwrap();
    fs::write(mod_b.join("images/shared.tex"), b"MOD_B_TEX").unwrap();
    fs::write(mod_b.join("images/b_only.tex"), b"MOD_B_ONLY").unwrap();

    // Mod C: same priority (-10) with larger ID -> comes after Mod B
    let mod_c = ws_root.join("300003");
    fs::create_dir_all(&mod_c).unwrap();
    fs::write(
        mod_c.join("modinfo.lua"),
        "name = \"Alpha Twin\"\npriority = -10\n",
    )
    .unwrap();

    // Non-mod directory without modinfo.lua should be ignored
    fs::create_dir_all(ws_root.join("999999")).unwrap();
    // Non-numeric directory should be ignored
    let junk = ws_root.join("not_a_mod");
    fs::create_dir_all(&junk).unwrap();
    fs::write(junk.join("modinfo.lua"), "name = \"Ignored\"").unwrap();

    let reg = WorkshopModRegistry::scan(&ws_root).unwrap();
    assert_eq!(reg.mods().len(), 3);
    assert_eq!(
        reg.mods().iter().map(|m| m.workshop_id.as_str()).collect::<Vec<_>>(),
        vec!["200002", "100001", "300003"]
    );
    let mod_a_info = reg.find_by_id("workshop-200002").unwrap();
    assert_eq!(mod_a_info.name, "Mod Alpha");
    assert_eq!(mod_a_info.author, "Alice");
    assert_eq!(mod_a_info.api_version, Some(10));
    assert!(mod_a_info.has_modmain);
    assert!(!mod_a_info.has_modworldgenmain);
    assert!(mod_a_info.has_scripts_dir);
    assert_eq!(mod_a_info.asset_files_count, 1);

    let mod_b_info = reg.find_by_id("100001").unwrap();
    assert!(mod_b_info.has_modmain);
    assert!(mod_b_info.has_modworldgenmain);
    assert!(!mod_b_info.has_scripts_dir);
    assert_eq!(mod_b_info.asset_files_count, 2);

    assert_eq!(reg.find_by_name_contains("alpha").len(), 2);

    // Mount in REVERSE priority order (high first, low second): priority must still win!
    let install = make_mock_install(&install_root);
    let mut vfs = VirtualFs::open(install).unwrap();
    vfs.mount_workshop_mod(mod_a_info).unwrap();
    vfs.mount_workshop_mod(mod_b_info).unwrap();

    assert_eq!(vfs.read_file("images/shared.tex").unwrap(), b"MOD_A_TEX");
    assert_eq!(vfs.read_file("images/b_only.tex").unwrap(), b"MOD_B_ONLY");
    assert_eq!(
        vfs.read_file("mods/workshop-200002/modmain.lua").unwrap(),
        b"return 'A_MAIN'"
    );
    assert_eq!(
        vfs.read_file("mods/workshop-200002/scripts/mod_a.lua").unwrap(),
        b"return 'A_SCRIPT'"
    );
    assert_eq!(
        vfs.read_file("mods/workshop-100001/modmain.lua").unwrap(),
        b"return 'B_MAIN'"
    );
    assert_eq!(
        vfs.resolve_mod_file("200002", "images/shared.tex").unwrap(),
        b"MOD_A_TEX"
    );
    assert_eq!(
        vfs.resolve_mod_file("workshop-100001", "images/shared.tex").unwrap(),
        b"MOD_B_TEX"
    );
    assert!(vfs.exists("mods/workshop-200002/modmain.lua"));
    assert!(!vfs.exists("mods/workshop-200002/missing.lua"));
    assert!(!vfs.exists("mods/workshop-999999/modmain.lua"));

    // Path traversal rejection
    assert!(vfs.read_file("mods/workshop-200002/../100001/modmain.lua").is_err());
    assert!(vfs.resolve_mod_file("200002", "../../secret.txt").is_err());
    assert!(!vfs.exists("mods/workshop-200002/../100001/modmain.lua"));

    // Discovery relative to install.root
    let discovered = discover_workshop_root(vfs.install());
    assert_eq!(discovered.as_deref(), Some(ws_root.as_path()));

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn rejects_symlink_escape_during_scan_and_resolve() {
    let root = temp_dir("symlink");
    let install_root = root.join("install");
    let ws_root = root.join("workshop");
    let outside = root.join("outside");
    fs::create_dir_all(&ws_root).unwrap();
    fs::create_dir_all(&outside).unwrap();
    fs::write(outside.join("secret.lua"), b"TOP_SECRET").unwrap();

    let outside_mod = outside.join("900009");
    fs::create_dir_all(&outside_mod).unwrap();
    fs::write(outside_mod.join("modinfo.lua"), "name = \"EscapedMod\"").unwrap();

    let valid_mod = ws_root.join("400004");
    fs::create_dir_all(&valid_mod).unwrap();
    fs::write(valid_mod.join("modinfo.lua"), "name = \"SafeMod\"").unwrap();
    fs::write(valid_mod.join("modmain.lua"), b"return 'SAFE'").unwrap();

    // Try creating symlink/junction escaping mod root and workshop root
    let link_file = valid_mod.join("escape.lua");
    let link_dir = ws_root.join("900009");
    #[cfg(unix)]
    {
        let _ = std::os::unix::fs::symlink(outside.join("secret.lua"), &link_file);
        let _ = std::os::unix::fs::symlink(&outside_mod, &link_dir);
    }
    #[cfg(windows)]
    {
        let _ = std::os::windows::fs::symlink_file(outside.join("secret.lua"), &link_file);
        let _ = std::os::windows::fs::symlink_dir(&outside_mod, &link_dir);
    }

    let reg = WorkshopModRegistry::scan(&ws_root).unwrap();
    assert!(reg.find_by_id("400004").is_some());
    if link_dir.exists() {
        assert!(reg.find_by_id("900009").is_none());
    }

    let install = make_mock_install(&install_root);
    let mut vfs = VirtualFs::open(install).unwrap();
    vfs.mount_workshop_mod(reg.find_by_id("400004").unwrap()).unwrap();
    assert_eq!(
        vfs.resolve_mod_file("400004", "modmain.lua").unwrap(),
        b"return 'SAFE'"
    );
    if link_file.exists() {
        assert!(vfs.resolve_mod_file("400004", "escape.lua").is_err());
        assert!(vfs.read_file("mods/workshop-400004/escape.lua").is_err());
    }

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn real_local_steam_workshop_scan_when_present() {
    let Ok(install) = DstInstallation::discover() else {
        eprintln!("[skip] DST installation not found");
        return;
    };
    let Some(ws_root) = discover_workshop_root(&install) else {
        eprintln!("[skip] Steam Workshop directory not found");
        return;
    };
    let registry = WorkshopModRegistry::scan(&ws_root).unwrap();
    assert!(!registry.mods().is_empty());

    println!(
        "[workshop] root={} mods_parsed={}",
        registry.workshop_root().display(),
        registry.mods().len()
    );
    for needle in [
        "Epic Healthbar",
        "Combined Status",
        "Geometric Placement",
        "Show Me",
        "Too Many Items Plus",
    ] {
        let hits = registry.find_by_name_contains(needle);
        println!(
            "[workshop] match {:?} -> {:?}",
            needle,
            hits.iter()
                .map(|m| format!("{} ({}, prio={})", m.name, m.workshop_id, m.priority))
                .collect::<Vec<_>>()
        );
    }

    let mut vfs = VirtualFs::open(install).unwrap();
    let sample_mods: Vec<_> = registry
        .mods()
        .iter()
        .filter(|m| m.has_modmain)
        .take(5)
        .cloned()
        .collect();
    assert!(!sample_mods.is_empty());
    vfs.mount_workshop_mods(&sample_mods).unwrap();
    for m in &sample_mods {
        let mi_path = format!("mods/workshop-{}/modinfo.lua", m.workshop_id);
        let mm_path = format!("mods/workshop-{}/modmain.lua", m.workshop_id);
        assert!(!vfs.read_file(&mi_path).unwrap().is_empty());
        assert!(vfs.exists(&mm_path));
        let _ = vfs.read_file(&mm_path).unwrap();
    }
    if let Some(epic) = registry.find_by_id("1185229307") {
        assert_eq!(epic.name, "Epic Healthbar");
    }
}
