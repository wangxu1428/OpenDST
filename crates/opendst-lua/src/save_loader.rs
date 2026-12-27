//! Isolated per-world persistent string & save-file staging store for OpenDST M2.
//!
//! Strictly in-memory by default with optional **read-only** import helpers for
//! M1-generated `.lua` world files and local Steam DST `Cluster_*` directories.
//! Never writes to real Steam user save directories.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use crate::LuaError;

/// Normalize a DST persistent string key to lowercase forward-slash form.
pub fn normalize_save_key(raw: &str) -> String {
    let mut s = raw.trim().replace('\\', "/");
    while s.starts_with("./") {
        s = s[2..].to_string();
    }
    while s.contains("//") {
        s = s.replace("//", "/");
    }
    s.to_ascii_lowercase()
}

/// Format a cluster-slot persistent key consistently across `TheSim` and `TheNet`.
pub fn format_cluster_slot_key(slot: i64, shard: &str, name: &str) -> String {
    let shard_norm = shard.trim().replace('\\', "/").to_ascii_lowercase();
    let name_norm = normalize_save_key(name);
    if shard_norm.is_empty() {
        format!("cluster_{slot}/{name_norm}")
    } else {
        format!("cluster_{slot}/{shard_norm}/{name_norm}")
    }
}

/// Information describing a read-only staged world save inside a [`PersistentStore`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StagedWorldSave {
    /// Key under which the world save payload is stored in [`PersistentStore`].
    pub save_key: String,
    /// Session identifier extracted from the path (or supplied explicitly).
    pub session_id: String,
    /// Shard directory name (e.g. `"Master"` or `"Caves"`).
    pub shard_name: String,
    /// Original source path on disk, if imported from a file.
    pub source_path: Option<PathBuf>,
    /// Byte length of the staged save payload.
    pub byte_len: usize,
}

#[derive(Debug, Default)]
struct PersistentStoreInner {
    /// Exact normalized key -> raw payload bytes as UTF-8 string (plain Lua or Klei encoded).
    entries: BTreeMap<String, String>,
    /// Original-cased key lookup for `GetSaveFiles` reporting.
    display_names: BTreeMap<String, String>,
}

/// Thread-safe, per-world isolated persistent string store (`Send + Sync`, zero globals).
#[derive(Debug, Clone, Default)]
pub struct PersistentStore {
    inner: Arc<Mutex<PersistentStoreInner>>,
}

impl PersistentStore {
    /// Create an empty in-memory persistent store.
    pub fn new() -> Self {
        Self::default()
    }

    /// Return the stored value for an exact normalized key.
    pub fn get(&self, name: &str) -> Option<String> {
        let key = normalize_save_key(name);
        let guard = self.inner.lock().ok()?;
        guard.entries.get(&key).cloned()
    }

    /// Return the stored value for `name` scoped strictly under `prefix`
    /// (exact key match first, then suffix match strictly within `prefix/`).
    pub fn get_with_suffix_in_prefix(&self, prefix: &str, name: &str) -> Option<String> {
        let prefix_norm = normalize_save_key(prefix).trim_end_matches('/').to_string();
        let name_norm = normalize_save_key(name);
        if prefix_norm.is_empty() || name_norm.is_empty() {
            return None;
        }
        let exact = format!("{prefix_norm}/{name_norm}");
        let guard = self.inner.lock().ok()?;
        if let Some(val) = guard.entries.get(&exact) {
            return Some(val.clone());
        }
        let scoped_prefix = format!("{prefix_norm}/");
        let suffix = format!("/{name_norm}");
        guard
            .entries
            .iter()
            .find(|(k, _)| k.starts_with(&scoped_prefix) && k.ends_with(&suffix))
            .map(|(_, v)| v.clone())
    }

    /// Return the stored value for a `(slot, shard, name)` cluster-slot lookup.
    ///
    /// Never falls back to unscoped keys or other slots/shards.
    pub fn get_in_cluster_slot(&self, slot: i64, shard: &str, name: &str) -> Option<String> {
        let key = format_cluster_slot_key(slot, shard, name);
        if let Some(val) = self.get(&key) {
            return Some(val);
        }
        let shard_norm = shard
            .trim()
            .replace('\\', "/")
            .trim_matches('/')
            .to_ascii_lowercase();
        if shard_norm.is_empty() {
            return None;
        }
        let prefix = format!("cluster_{slot}/{shard_norm}");
        self.get_with_suffix_in_prefix(&prefix, name)
    }

    /// Store `data` under `name` strictly in memory.
    pub fn set(&self, name: &str, data: impl Into<String>, _encode: bool) {
        let key = normalize_save_key(name);
        if let Ok(mut guard) = self.inner.lock() {
            guard.display_names.insert(key.clone(), name.to_string());
            guard.entries.insert(key, data.into());
        }
    }

    /// Store `data` under a `(slot, shard, name)` cluster-slot key strictly in memory.
    pub fn set_in_cluster_slot(
        &self,
        slot: i64,
        shard: &str,
        name: &str,
        data: impl Into<String>,
        encode: bool,
    ) {
        let key = format_cluster_slot_key(slot, shard, name);
        self.set(&key, data, encode);
    }

    /// Check whether `name` exists in the in-memory store.
    pub fn exists(&self, name: &str) -> bool {
        self.get(name).is_some()
    }

    /// Erase `name` from the in-memory store. Returns `true` if an entry was removed.
    pub fn erase(&self, name: &str) -> bool {
        let key = normalize_save_key(name);
        if let Ok(mut guard) = self.inner.lock() {
            guard.display_names.remove(&key);
            return guard.entries.remove(&key).is_some();
        }
        false
    }

    /// List stored keys matching an optional case-insensitive substring or prefix filter.
    pub fn list_files(&self, pattern: Option<&str>) -> Vec<String> {
        let Ok(guard) = self.inner.lock() else {
            return Vec::new();
        };
        let pat_norm = pattern
            .map(|p| normalize_save_key(p).replace('*', ""))
            .filter(|p| !p.is_empty());
        guard
            .entries
            .keys()
            .filter(|k| match &pat_norm {
                Some(p) => k.contains(p.as_str()),
                None => true,
            })
            .map(|k| guard.display_names.get(k).cloned().unwrap_or_else(|| k.clone()))
            .collect()
    }

    /// Number of stored entries.
    pub fn len(&self) -> usize {
        self.inner.lock().map(|g| g.entries.len()).unwrap_or(0)
    }

    /// Whether the store is empty.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Stage an in-memory Lua world save string under `save_key` (Mode A: `RESET_ACTION.LOAD_FILE`).
    pub fn stage_world_lua_string(
        &self,
        save_key: &str,
        session_id: &str,
        shard_name: &str,
        world_save_lua: impl Into<String>,
    ) -> StagedWorldSave {
        let payload = world_save_lua.into();
        let byte_len = payload.len();
        self.set(save_key, payload, false);
        StagedWorldSave {
            save_key: save_key.to_string(),
            session_id: session_id.to_string(),
            shard_name: shard_name.to_string(),
            source_path: None,
            byte_len,
        }
    }

    /// Read-only import of an M1-generated `.lua` world file into memory.
    pub fn stage_world_lua_file(
        &self,
        path: &Path,
        save_key: &str,
        session_id: &str,
        shard_name: &str,
    ) -> Result<StagedWorldSave, LuaError> {
        let payload = fs::read_to_string(path).map_err(|e| {
            LuaError::Provider(format!("failed to read world save '{}': {e}", path.display()))
        })?;
        let byte_len = payload.len();
        self.set(save_key, payload, false);
        Ok(StagedWorldSave {
            save_key: save_key.to_string(),
            session_id: session_id.to_string(),
            shard_name: shard_name.to_string(),
            source_path: Some(path.to_path_buf()),
            byte_len,
        })
    }

    /// Read-only mirror of a local Steam DST cluster shard (`<cluster_dir>/<shard_dir_name>`).
    ///
    /// Locates the latest numeric snapshot file under `save/session/<session_id>/` and stages it
    /// (plus `shardindex`, `leveldataoverride.lua`, `server.ini` when present) strictly in memory.
    /// Never writes to `cluster_dir`.
    pub fn stage_steam_cluster_shard(
        &self,
        cluster_dir: &Path,
        slot: i64,
        shard_dir_name: &str,
    ) -> Result<StagedWorldSave, LuaError> {
        let shard_dir = cluster_dir.join(shard_dir_name);
        if !shard_dir.is_dir() {
            return Err(LuaError::Provider(format!(
                "cluster shard directory not found: {}",
                shard_dir.display()
            )));
        }

        // Optional metadata files imported read-only if present.
        for meta in ["shardindex", "leveldataoverride.lua", "server.ini", "modoverrides.lua"] {
            let p = shard_dir.join(meta);
            if p.is_file() {
                let raw = fs::read_to_string(&p).map_err(|e| {
                    LuaError::Provider(format!(
                        "failed to read metadata file '{}': {e}",
                        p.display()
                    ))
                })?;
                let content = strip_trailing_nul(raw);
                self.set_in_cluster_slot(slot, shard_dir_name, meta, content, false);
            }
        }

        let session_root = shard_dir.join("save").join("session");
        let (session_id, snapshot_path) = find_latest_session_snapshot(&session_root)?;
        let raw_payload = fs::read_to_string(&snapshot_path).map_err(|e| {
            LuaError::Provider(format!(
                "failed to read snapshot '{}': {e}",
                snapshot_path.display()
            ))
        })?;
        let payload = strip_trailing_nul(raw_payload);
        let byte_len = payload.len();
        let snap_name = snapshot_path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("0000000001");
        let rel_key = format!("session/{session_id}/{snap_name}");
        let save_key = format_cluster_slot_key(slot, shard_dir_name, &rel_key);
        self.set(&save_key, payload, false);

        Ok(StagedWorldSave {
            save_key,
            session_id,
            shard_name: shard_dir_name.to_string(),
            source_path: Some(snapshot_path),
            byte_len,
        })
    }
}

/// Strip trailing NUL (`\0`) bytes commonly appended by Klei DST writers.
fn strip_trailing_nul(mut s: String) -> String {
    let trimmed_len = s.trim_end_matches('\0').len();
    s.truncate(trimmed_len);
    s
}

/// Strictly read-only lookup of `cluster_name` from `<cluster_dir>/cluster.ini`,
/// falling back to the directory name when absent or empty.
pub fn read_cluster_name(cluster_dir: &Path) -> String {
    let fallback = || {
        cluster_dir
            .file_name()
            .and_then(|s| s.to_str())
            .filter(|s| !s.is_empty())
            .unwrap_or("Cluster")
            .to_string()
    };

    let ini_path = cluster_dir.join("cluster.ini");
    let Ok(raw) = fs::read_to_string(&ini_path) else {
        return fallback();
    };
    let text = strip_trailing_nul(raw);
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with(';') || trimmed.starts_with('[') {
            continue;
        }
        let Some((k, v)) = trimmed.split_once('=') else {
            continue;
        };
        if k.trim().eq_ignore_ascii_case("cluster_name") {
            let name = v.trim().trim_end_matches('\0').trim();
            if !name.is_empty() {
                return name.to_string();
            }
        }
    }
    fallback()
}

/// Strictly read-only lookup of the most recent valid player character prefab from
/// `<cluster_dir>/<shard_dir_name>/save/session/<session_id>/*/*.meta`.
///
/// Klei player metadata files typically look like `return {character="wendy"}\0`.
pub fn detect_latest_player_prefab(
    cluster_dir: &Path,
    shard_dir_name: &str,
    session_id: &str,
) -> Option<String> {
    if session_id.is_empty() {
        return None;
    }
    let session_dir = cluster_dir
        .join(shard_dir_name)
        .join("save")
        .join("session")
        .join(session_id);
    if !session_dir.is_dir() {
        return None;
    }

    let mut best: Option<(u64, std::time::SystemTime, PathBuf)> = None;
    let user_entries = fs::read_dir(&session_dir).ok()?;
    for entry in user_entries.flatten() {
        let udir = entry.path();
        if !udir.is_dir() {
            continue;
        }
        let Ok(files) = fs::read_dir(&udir) else {
            continue;
        };
        for fentry in files.flatten() {
            let fpath = fentry.path();
            if !fpath.is_file() {
                continue;
            }
            if fpath.extension().and_then(|e| e.to_str()) != Some("meta") {
                continue;
            }
            let stem_num = fpath
                .file_stem()
                .and_then(|s| s.to_str())
                .and_then(|s| s.parse::<u64>().ok())
                .unwrap_or(0);
            let mtime = fpath
                .metadata()
                .and_then(|m| m.modified())
                .unwrap_or(std::time::SystemTime::UNIX_EPOCH);
            let replace = match &best {
                None => true,
                Some((bn, bt, _)) => (stem_num, mtime) > (*bn, *bt),
            };
            if replace {
                best = Some((stem_num, mtime, fpath));
            }
        }
    }

    let (_, _, meta_path) = best?;
    let raw = fs::read_to_string(&meta_path).ok()?;
    let text = strip_trailing_nul(raw);
    parse_character_from_meta(&text)
}

fn parse_character_from_meta(text: &str) -> Option<String> {
    let idx = text.find("character")?;
    let mut rest = text[idx + "character".len()..].trim_start();
    // Ensure we matched the key `character`, not a suffix/prefix identifier.
    if idx > 0 {
        let prev = text[..idx].chars().next_back()?;
        if prev.is_ascii_alphanumeric() || prev == '_' {
            return None;
        }
    }
    rest = rest.strip_prefix('=')?.trim_start();
    let quote = rest.chars().next()?;
    if quote != '"' && quote != '\'' {
        return None;
    }
    let after_quote = &rest[quote.len_utf8()..];
    let end = after_quote.find(quote)?;
    let prefab = after_quote[..end].trim();
    if is_valid_prefab_name(prefab) {
        Some(prefab.to_string())
    } else {
        None
    }
}

fn is_valid_prefab_name(s: &str) -> bool {
    let mut chars = s.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    first.is_ascii_alphabetic() && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// Find the latest numeric snapshot file under `<shard>/save/session/<session_id>/`.
fn find_latest_session_snapshot(session_root: &Path) -> Result<(String, PathBuf), LuaError> {
    if !session_root.is_dir() {
        return Err(LuaError::Provider(format!(
            "session directory not found: {}",
            session_root.display()
        )));
    }
    let mut best: Option<(u64, String, PathBuf)> = None;
    let session_entries = fs::read_dir(session_root).map_err(|e| {
        LuaError::Provider(format!(
            "failed to list session dir '{}': {e}",
            session_root.display()
        ))
    })?;
    for entry in session_entries.flatten() {
        let sdir = entry.path();
        if !sdir.is_dir() {
            continue;
        }
        let Some(session_id) = sdir.file_name().and_then(|s| s.to_str()).map(str::to_string) else {
            continue;
        };
        let Ok(files) = fs::read_dir(&sdir) else {
            continue;
        };
        for fentry in files.flatten() {
            let fpath = fentry.path();
            if !fpath.is_file() {
                continue;
            }
            let Some(fname) = fpath.file_name().and_then(|s| s.to_str()) else {
                continue;
            };
            // Official DST world snapshots are strictly zero-padded decimal numbers (e.g. "0000000042").
            if fname.is_empty() || !fname.bytes().all(|b| b.is_ascii_digit()) {
                continue;
            }
            let Ok(num) = fname.parse::<u64>() else {
                continue;
            };
            if fname == "0000000000" || num == 0 {
                continue;
            }
            let Ok(meta) = fpath.metadata() else {
                continue;
            };
            if meta.len() == 0 {
                continue;
            }
            if best.as_ref().map(|(bn, _, _)| num > *bn).unwrap_or(true) {
                best = Some((num, session_id.clone(), fpath));
            }
        }
    }
    best.map(|(_, sid, path)| (sid, path)).ok_or_else(|| {
        LuaError::Provider(format!(
            "no numeric DST world snapshot found under '{}'",
            session_root.display()
        ))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn memory_crud_and_cluster_slot_isolation() {
        let s1 = PersistentStore::new();
        let s2 = PersistentStore::new();

        s1.set("world_a.lua", "return { map = {} }", false);
        assert!(s1.exists("WORLD_A.LUA"));
        assert!(!s2.exists("world_a.lua"));
        assert_eq!(s1.get("world_a.lua").as_deref(), Some("return { map = {} }"));

        s1.set_in_cluster_slot(1, "Master", "session/ABC/0000000001", "snap", false);
        assert_eq!(
            s1.get_in_cluster_slot(1, "Master", "session/ABC/0000000001")
                .as_deref(),
            Some("snap")
        );
        assert_eq!(s1.list_files(Some("cluster_1")).len(), 1);
        assert!(s1.erase("world_a.lua"));
        assert!(!s1.exists("world_a.lua"));
    }

    #[test]
    fn cluster_slot_lookup_never_leaks_across_slots_or_shards() {
        let store = PersistentStore::new();
        store.set("server.ini", "unscoped", false);
        store.set_in_cluster_slot(1, "Master", "server.ini", "slot1-master", false);
        store.set_in_cluster_slot(1, "Master", "session/S1/0000000007", "snap7", false);

        assert_eq!(store.get("server.ini").as_deref(), Some("unscoped"));
        assert_eq!(
            store.get_in_cluster_slot(1, "Master", "server.ini").as_deref(),
            Some("slot1-master")
        );
        assert_eq!(store.get_in_cluster_slot(2, "Caves", "server.ini"), None);
        assert_eq!(store.get_in_cluster_slot(1, "Caves", "server.ini"), None);
        assert_eq!(store.get_in_cluster_slot(2, "Master", "server.ini"), None);
        assert_eq!(
            store.get_in_cluster_slot(1, "Master", "0000000007").as_deref(),
            Some("snap7")
        );
        assert_eq!(store.get_in_cluster_slot(2, "Caves", "0000000007"), None);
        assert_eq!(store.get("0000000007"), None);
    }

    #[test]
    fn snapshot_skips_zero_and_empty_and_metadata_propagates_read_error() {
        let base = std::env::temp_dir().join(format!(
            "opendst-save-loader-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let sess_dir = base.join("Master/save/session/ABC");
        fs::create_dir_all(&sess_dir).unwrap();
        fs::write(sess_dir.join("0000000000"), b"zero-snap").unwrap();
        fs::write(sess_dir.join("0000000002"), b"").unwrap();
        fs::write(sess_dir.join("0000000001"), b"return { ok = true }").unwrap();

        let store = PersistentStore::new();
        let staged = store.stage_steam_cluster_shard(&base, 1, "Master").unwrap();
        assert!(staged.save_key.ends_with("0000000001"));

        fs::write(base.join("Master/server.ini"), [0xff, 0xfe, 0x80]).unwrap();
        let err = store.stage_steam_cluster_shard(&base, 1, "Master").unwrap_err();
        assert!(
            err.to_string().contains("server.ini"),
            "expected metadata read error for server.ini, got: {err}"
        );

        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn strips_trailing_nul_and_reads_cluster_name_and_player_prefab() {
        let base = std::env::temp_dir().join(format!(
            "opendst-save-meta-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let sess_dir = base.join("Master/save/session/SESS1");
        let player_dir = sess_dir.join("KU_PLAYER");
        fs::create_dir_all(&player_dir).unwrap();

        fs::write(
            base.join("cluster.ini"),
            "[NETWORK]\ncluster_name = 哈基米存档\0\n",
        )
        .unwrap();
        fs::write(base.join("Master/server.ini"), "[SHARD]\nis_master = true\0\0").unwrap();
        fs::write(sess_dir.join("0000000010"), b"return { ok = true }\0\0").unwrap();
        fs::write(
            player_dir.join("0000000009.meta"),
            b"return {character=\"wilson\"}\0",
        )
        .unwrap();
        fs::write(
            player_dir.join("0000000010.meta"),
            b"return {character=\"wendy\"}\0",
        )
        .unwrap();

        let store = PersistentStore::new();
        let staged = store.stage_steam_cluster_shard(&base, 1, "Master").unwrap();
        assert_eq!(
            store.get(&staged.save_key).as_deref(),
            Some("return { ok = true }")
        );
        assert_eq!(staged.byte_len, "return { ok = true }".len());
        assert_eq!(
            store.get_in_cluster_slot(1, "Master", "server.ini").as_deref(),
            Some("[SHARD]\nis_master = true")
        );
        assert_eq!(read_cluster_name(&base), "哈基米存档");
        assert_eq!(
            detect_latest_player_prefab(&base, "Master", "SESS1").as_deref(),
            Some("wendy")
        );

        // Invalid/empty character values are ignored.
        fs::write(
            player_dir.join("0000000011.meta"),
            b"return {character=\"\"}\0",
        )
        .unwrap();
        assert_eq!(detect_latest_player_prefab(&base, "Master", "SESS1"), None);

        fs::write(
            player_dir.join("0000000012.meta"),
            b"return {character=\"123bad!\"}\0",
        )
        .unwrap();
        assert_eq!(detect_latest_player_prefab(&base, "Master", "SESS1"), None);

        // Fallback to directory name when cluster.ini is missing.
        let _ = fs::remove_file(base.join("cluster.ini"));
        assert_eq!(
            read_cluster_name(&base),
            base.file_name().unwrap().to_str().unwrap()
        );

        let _ = fs::remove_dir_all(&base);
    }
}
