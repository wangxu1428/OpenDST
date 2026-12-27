use std::collections::{BTreeSet, HashMap, VecDeque};
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};
use thiserror::Error;
use zip::ZipArchive;

pub mod workshop;

pub use workshop::{
    discover_workshop_root, parse_modinfo_metadata, ParsedModInfo, WorkshopModInfo,
    WorkshopModRegistry, MAX_MODINFO_BYTES,
};

#[derive(Debug, Error)]
pub enum VfsError {
    #[error("未找到正版饥荒联机版安装目录")]
    InstallationNotFound,
    #[error("资源不存在: {0}")]
    NotFound(String),
    #[error("IO 错误: {0}")]
    Io(#[from] io::Error),
    #[error("Zip 读取错误: {0}")]
    Zip(String),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DstInstallation {
    pub root: PathBuf,
    pub data_dir: PathBuf,
    pub mods_dir: PathBuf,
}

impl DstInstallation {
    pub fn from_root(root: impl Into<PathBuf>) -> Result<Self, VfsError> {
        let root = root.into();
        let has_assets = root.join("data/databundles/images.zip").is_file()
            && root.join("data/databundles/anim_dynamic.zip").is_file();
        let has_scripts = root.join("data/databundles/scripts.zip").is_file();
        if !has_assets && !has_scripts {
            return Err(VfsError::InstallationNotFound);
        }
        Ok(Self {
            data_dir: root.join("data"),
            mods_dir: root.join("mods"),
            root,
        })
    }

    pub fn discover() -> Result<Self, VfsError> {
        let mut candidates = Vec::new();
        if let Some(root) = std::env::var_os("OPENDST_DST_ROOT") {
            candidates.push(PathBuf::from(root));
        }
        candidates.extend([
            PathBuf::from(r"D:\steam\steamapps\common\Don't Starve Together"),
            PathBuf::from(r"C:\Program Files (x86)\Steam\steamapps\common\Don't Starve Together"),
            PathBuf::from(r"D:\SteamLibrary\steamapps\common\Don't Starve Together"),
            PathBuf::from(r"E:\SteamLibrary\steamapps\common\Don't Starve Together"),
        ]);
        for library in steam_libraries() {
            candidates.push(library.join("steamapps/common/Don't Starve Together"));
        }
        for candidate in candidates {
            if let Ok(install) = Self::from_root(candidate) {
                return Ok(install);
            }
        }
        Err(VfsError::InstallationNotFound)
    }
}

fn steam_libraries() -> Vec<PathBuf> {
    let mut vdf_paths = Vec::new();
    if let Some(program_files) = std::env::var_os("ProgramFiles(x86)") {
        vdf_paths.push(PathBuf::from(program_files).join("Steam/steamapps/libraryfolders.vdf"));
    }
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        vdf_paths.push(PathBuf::from(local).join("Steam/steamapps/libraryfolders.vdf"));
    }
    let mut out = Vec::new();
    for file in vdf_paths {
        let Ok(text) = fs::read_to_string(file) else { continue };
        for line in text.lines() {
            let Some((_, value)) = line.split_once('"').and_then(|(_, s)| s.split_once('"')) else { continue };
            let Some((_, path)) = value.split_once('"').and_then(|(_, s)| s.split_once('"')) else { continue };
            if path.contains(':') || path.starts_with("\\\\") {
                out.push(PathBuf::from(path.replace("\\\\", "\\")));
            }
        }
    }
    out
}

/// Maximum bytes read from a single Workshop mod Lua script (16 MiB).
pub const MAX_MOD_SCRIPT_BYTES: usize = 16 * 1024 * 1024;
/// Maximum bytes read from a single zip archive entry (64 MiB).
pub const MAX_ZIP_ENTRY_BYTES: usize = 64 * 1024 * 1024;

#[derive(Clone)]
struct EntrySource {
    archive: PathBuf,
    name: String,
    owner_root: Option<PathBuf>,
    workshop_id: Option<String>,
    priority: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MountedWorkshopMod {
    pub workshop_id: String,
    pub mod_dir_name: String,
    pub priority: f64,
    pub root_path: PathBuf,
}

/// Maximum number of non-pinned `ZipArchive<File>` handles retained in `VirtualFs`.
const MAX_CACHED_ZIP_ARCHIVES: usize = 32;

#[derive(Default)]
struct ZipArchiveCache {
    pinned: HashMap<PathBuf, Arc<Mutex<ZipArchive<File>>>>,
    lru_order: VecDeque<PathBuf>,
    lru: HashMap<PathBuf, Arc<Mutex<ZipArchive<File>>>>,
}

impl ZipArchiveCache {
    fn get_or_open(&mut self, path: &Path, pin: bool) -> Result<Arc<Mutex<ZipArchive<File>>>, VfsError> {
        if let Some(arc) = self.pinned.get(path) {
            return Ok(Arc::clone(arc));
        }
        if let Some(arc) = self.lru.get(path) {
            let arc = Arc::clone(arc);
            self.touch(path);
            return Ok(arc);
        }
        let file = File::open(path)?;
        let archive = ZipArchive::new(file).map_err(|e| VfsError::Zip(e.to_string()))?;
        let arc = Arc::new(Mutex::new(archive));
        let key = path.to_path_buf();
        if pin {
            self.pinned.insert(key, Arc::clone(&arc));
        } else {
            while self.lru_order.len() >= MAX_CACHED_ZIP_ARCHIVES {
                if let Some(old) = self.lru_order.pop_front() {
                    self.lru.remove(&old);
                }
            }
            self.lru_order.push_back(key.clone());
            self.lru.insert(key, Arc::clone(&arc));
        }
        Ok(arc)
    }

    fn touch(&mut self, path: &Path) {
        if let Some(pos) = self.lru_order.iter().position(|p| p == path) {
            if let Some(p) = self.lru_order.remove(pos) {
                self.lru_order.push_back(p);
            }
        }
    }
}

pub struct VirtualFs {
    install: DstInstallation,
    databundles_dir: PathBuf,
    entries: HashMap<String, Vec<EntrySource>>,
    mod_roots: Vec<PathBuf>,
    workshop_mods: Vec<MountedWorkshopMod>,
    zip_cache: Mutex<ZipArchiveCache>,
}

impl VirtualFs {
    pub fn open(install: DstInstallation) -> Result<Self, VfsError> {
        let mut entries: HashMap<String, Vec<EntrySource>> = HashMap::new();
        for bundle in [
            "scripts",
            "images",
            "anim_dynamic",
            "shaders",
            "fonts",
            "klump",
            "bigportraits",
        ] {
            let archive = install.data_dir.join(format!("databundles/{bundle}.zip"));
            if archive.is_file() {
                index_archive(&archive, &mut entries)?;
            }
        }
        let anim_dir = install.data_dir.join("anim");
        if anim_dir.is_dir() {
            for path in walk_files(&anim_dir)? {
                if path.extension().is_some_and(|e| e.eq_ignore_ascii_case("zip")) {
                    let rel = path.strip_prefix(&install.data_dir).unwrap_or(&path).to_string_lossy().replace('\\', "/");
                    entries.entry(rel.to_ascii_lowercase()).or_default().push(EntrySource {
                        archive: path.clone(),
                        name: String::new(),
                        owner_root: Some(fs::canonicalize(&install.data_dir).unwrap_or_else(|_| install.data_dir.clone())),
                        workshop_id: None,
                        priority: f64::NEG_INFINITY,
                    });
                }
            }
        }
        let databundles_dir = install.data_dir.join("databundles");
        Ok(Self {
            install,
            databundles_dir,
            entries,
            mod_roots: Vec::new(),
            workshop_mods: Vec::new(),
            zip_cache: Mutex::new(ZipArchiveCache::default()),
        })
    }

    pub fn entry_count(&self) -> usize {
        self.entries.len()
    }

    /// 挂载创意工坊或本地 Mod 目录为只读覆盖源，使 Mod 的 `anim/*.zip` 与 `images/*` 透明可读。
    pub fn mount_mod_root(&mut self, mod_path: &Path) -> Result<(), VfsError> {
        if !mod_path.is_dir() {
            return Err(VfsError::NotFound(mod_path.display().to_string()));
        }
        let canonical = fs::canonicalize(mod_path)?;
        if !self.mod_roots.iter().any(|p| p == &canonical) {
            self.mod_roots.push(canonical.clone());
        }
        let anim_dir = canonical.join("anim");
        if anim_dir.is_dir() && is_within_root(&canonical, &anim_dir) {
            for path in walk_files(&anim_dir)? {
                if path.extension().is_some_and(|e| e.eq_ignore_ascii_case("zip"))
                    && is_within_root(&canonical, &path)
                {
                    let rel = path.strip_prefix(&canonical).unwrap_or(&path).to_string_lossy().replace('\\', "/");
                    let slot = self.entries.entry(rel.to_ascii_lowercase()).or_default();
                    slot.retain(|s| s.archive != path);
                    slot.insert(0, EntrySource {
                        archive: path,
                        name: String::new(),
                        owner_root: Some(canonical.clone()),
                        workshop_id: None,
                        priority: f64::INFINITY,
                    });
                }
            }
        }
        Ok(())
    }

    pub fn mounted_mod_roots(&self) -> &[PathBuf] {
        &self.mod_roots
    }

    pub fn mounted_workshop_mods(&self) -> &[MountedWorkshopMod] {
        &self.workshop_mods
    }

    /// Mounts a scanned Workshop mod as a read-only overlay ordered by `(priority desc, workshop_id asc)`.
    /// Builds and validates all archive entries BEFORE mutating VFS state so any error leaves
    /// existing mounts and entries completely untouched (atomic remount).
    pub fn mount_workshop_mod(&mut self, mod_info: &WorkshopModInfo) -> Result<(), VfsError> {
        if !mod_info.root_path.is_dir() {
            return Err(VfsError::NotFound(mod_info.root_path.display().to_string()));
        }
        let canonical = fs::canonicalize(&mod_info.root_path)?;
        let priority = if mod_info.priority.is_finite() {
            mod_info.priority
        } else {
            0.0
        };

        // Stage and validate all replacement anim archive entries before mutating `self`.
        let mut staged_entries: Vec<(String, EntrySource)> = Vec::new();
        let anim_dir = canonical.join("anim");
        if anim_dir.is_dir() && is_within_root(&canonical, &anim_dir) {
            for path in walk_files(&anim_dir)? {
                if path.extension().is_some_and(|e| e.eq_ignore_ascii_case("zip"))
                    && is_within_root(&canonical, &path)
                {
                    let canon_zip = fs::canonicalize(&path)?;
                    if !canon_zip.starts_with(&canonical) {
                        return Err(VfsError::Io(io::Error::new(
                            io::ErrorKind::PermissionDenied,
                            format!("workshop archive escapes mod root: {}", path.display()),
                        )));
                    }
                    // Validate archive header before committing mount swap.
                    let zf = File::open(&canon_zip)?;
                    let _ = ZipArchive::new(zf).map_err(|e| VfsError::Zip(e.to_string()))?;
                    let rel = path
                        .strip_prefix(&canonical)
                        .unwrap_or(&path)
                        .to_string_lossy()
                        .replace('\\', "/");
                    staged_entries.push((
                        rel.to_ascii_lowercase(),
                        EntrySource {
                            archive: canon_zip,
                            name: String::new(),
                            owner_root: Some(canonical.clone()),
                            workshop_id: Some(mod_info.workshop_id.clone()),
                            priority,
                        },
                    ));
                }
            }
        }

        // Commit atomically (infallible in-memory swap after all I/O validation passed).
        let removed_roots: Vec<PathBuf> = self
            .workshop_mods
            .iter()
            .filter(|m| m.workshop_id == mod_info.workshop_id || m.root_path == canonical)
            .map(|m| m.root_path.clone())
            .collect();
        self.workshop_mods
            .retain(|m| m.workshop_id != mod_info.workshop_id && m.root_path != canonical);
        for list in self.entries.values_mut() {
            list.retain(|src| {
                if src.workshop_id.as_deref() == Some(mod_info.workshop_id.as_str()) {
                    return false;
                }
                if let Some(ref owner) = src.owner_root {
                    if removed_roots.iter().any(|r| r == owner) {
                        return false;
                    }
                }
                true
            });
        }
        self.entries.retain(|_, list| !list.is_empty());

        self.workshop_mods.push(MountedWorkshopMod {
            workshop_id: mod_info.workshop_id.clone(),
            mod_dir_name: mod_info.mod_dir_name.clone(),
            priority,
            root_path: canonical,
        });
        self.workshop_mods.sort_by(|a, b| {
            b.priority
                .total_cmp(&a.priority)
                .then_with(|| a.workshop_id.cmp(&b.workshop_id))
        });

        for (key, entry) in staged_entries {
            let slot = self.entries.entry(key).or_default();
            if !slot.iter().any(|s| s.archive == entry.archive) {
                slot.push(entry);
                slot.sort_by(|a, b| {
                    b.priority
                        .total_cmp(&a.priority)
                        .then_with(|| a.workshop_id.cmp(&b.workshop_id))
                });
            }
        }
        Ok(())
    }

    /// Mounts multiple scanned Workshop mods in deterministic priority order.
    pub fn mount_workshop_mods(&mut self, mods: &[WorkshopModInfo]) -> Result<(), VfsError> {
        for mod_info in mods {
            self.mount_workshop_mod(mod_info)?;
        }
        Ok(())
    }

    /// Resolves a read-only file inside a specific mounted Workshop mod (`mod_name` accepts
    /// `mod_dir_name`, numeric `workshop_id`, or `workshop-<id>`).
    pub fn resolve_mod_file(&self, mod_name: &str, rel_path: &str) -> Result<Vec<u8>, VfsError> {
        self.resolve_mod_file_bounded(mod_name, rel_path, MAX_ZIP_ENTRY_BYTES)
    }

    /// Bounded variant of [`Self::resolve_mod_file`] enforcing `max_bytes` via `Read::take(max_bytes + 1)`.
    pub fn resolve_mod_file_bounded(
        &self,
        mod_name: &str,
        rel_path: &str,
        max_bytes: usize,
    ) -> Result<Vec<u8>, VfsError> {
        let norm = normalize(rel_path);
        if norm.is_empty() || norm.contains('\0') || !is_safe_relative(&norm) {
            return Err(VfsError::NotFound(format!("mods/{mod_name}/{rel_path}")));
        }
        let Some(mounted) = self.find_mounted_workshop_mod(mod_name) else {
            return Err(VfsError::NotFound(format!("mods/{mod_name}/{rel_path}")));
        };
        match read_within_root_bounded(&mounted.root_path, &norm, max_bytes)? {
            Some(bytes) => Ok(bytes),
            None => Err(VfsError::NotFound(format!("mods/{mod_name}/{rel_path}"))),
        }
    }

    fn find_mounted_workshop_mod(&self, mod_name: &str) -> Option<&MountedWorkshopMod> {
        let needle = mod_name.to_ascii_lowercase();
        self.workshop_mods.iter().find(|m| {
            m.mod_dir_name.eq_ignore_ascii_case(&needle)
                || m.workshop_id.eq_ignore_ascii_case(&needle)
                || format!("workshop-{}", m.workshop_id).eq_ignore_ascii_case(&needle)
        })
    }

    pub fn install(&self) -> &DstInstallation { &self.install }

    pub fn read_file(&self, rel_path: &str) -> Result<Vec<u8>, VfsError> {
        self.read_file_bounded(rel_path, MAX_ZIP_ENTRY_BYTES)
    }

    /// Reads a VFS file enforcing `max_bytes` strictly on both loose disk files
    /// and compressed archive entries before unbounded allocation occurs.
    pub fn read_file_bounded(&self, rel_path: &str, max_bytes: usize) -> Result<Vec<u8>, VfsError> {
        let effective_limit = max_bytes.min(MAX_ZIP_ENTRY_BYTES);
        let norm = normalize(rel_path);
        if !is_safe_relative(&norm) || norm.contains('\0') {
            return Err(VfsError::NotFound(rel_path.to_owned()));
        }
        if let Some(rest) = strip_mods_prefix(&norm) {
            if let Some((mod_name, inner)) = rest.split_once('/') {
                return self.resolve_mod_file_bounded(mod_name, inner, effective_limit);
            }
            return Err(VfsError::NotFound(rel_path.to_owned()));
        }
        // 优先查找高优先级已挂载的创意工坊 Mod 覆盖层（仅在真实 NotFound 时继续回退）
        for mod_entry in &self.workshop_mods {
            if let Some(bytes) =
                read_within_root_bounded(&mod_entry.root_path, &norm, effective_limit)?
            {
                return Ok(bytes);
            }
        }
        // 优先查找最新挂载的 Mod 覆盖层（后挂载优先）
        for mod_root in self.mod_roots.iter().rev() {
            if let Some(bytes) = read_within_root_bounded(mod_root, &norm, effective_limit)? {
                return Ok(bytes);
            }
        }
        let disk = self.install.data_dir.join(&norm);
        if disk.is_file() && is_within_root(&self.install.data_dir, &disk) {
            return read_file_bounded(&disk, effective_limit);
        }
        #[cfg(not(windows))]
        if let Some(found) = find_case_insensitive(&self.install.data_dir, &norm) {
            if found.is_file() && is_within_root(&self.install.data_dir, &found) {
                return read_file_bounded(&found, effective_limit);
            }
        }
        let key = norm.to_ascii_lowercase();
        let source = self.entries.get(&key).and_then(|v| v.first())
            .or_else(|| self.entries.iter().find(|(k, _)| k.ends_with(&format!("/{key}"))).and_then(|(_, v)| v.first()));
        if let Some(source) = source {
            if let Some(ref owner) = source.owner_root {
                if !is_within_root(owner, &source.archive) {
                    return Err(VfsError::Io(io::Error::new(
                        io::ErrorKind::PermissionDenied,
                        format!("archive escapes mounted root: {rel_path}"),
                    )));
                }
            }
            if source.name.is_empty() {
                return read_file_bounded(&source.archive, effective_limit);
            }
            return self.read_zip_entry_cached(&source.archive, &source.name, effective_limit as u64);
        }
        #[cfg(windows)]
        if let Some(found) = find_case_insensitive(&self.install.data_dir, &norm) {
            if found.is_file() && is_within_root(&self.install.data_dir, &found) {
                return read_file_bounded(&found, effective_limit);
            }
        }
        Err(VfsError::NotFound(rel_path.to_owned()))
    }

    fn read_zip_entry_cached(
        &self,
        path: &Path,
        name: &str,
        max_bytes: u64,
    ) -> Result<Vec<u8>, VfsError> {
        let pin = path.starts_with(&self.databundles_dir);
        let archive_arc = {
            let mut cache = self.zip_cache.lock().map_err(|_| {
                VfsError::Io(io::Error::new(io::ErrorKind::Other, "zip cache poisoned"))
            })?;
            cache.get_or_open(path, pin)?
        };
        let mut archive = archive_arc.lock().map_err(|_| {
            VfsError::Io(io::Error::new(io::ErrorKind::Other, "zip archive lock poisoned"))
        })?;
        read_from_open_zip_bounded(&mut archive, name, max_bytes)
    }

    pub fn exists(&self, rel_path: &str) -> bool {
        let norm = normalize(rel_path);
        if norm.is_empty() || !is_safe_relative(&norm) || norm.contains('\0') {
            return false;
        }
        if let Some(rest) = strip_mods_prefix(&norm) {
            let Some((mod_name, inner)) = rest.split_once('/') else {
                return false;
            };
            if inner.is_empty() || !is_safe_relative(inner) {
                return false;
            }
            return self
                .find_mounted_workshop_mod(mod_name)
                .is_some_and(|m| exists_within_root(&m.root_path, inner));
        }
        for mod_entry in &self.workshop_mods {
            if exists_within_root(&mod_entry.root_path, &norm) {
                return true;
            }
        }
        for mod_root in self.mod_roots.iter().rev() {
            if exists_within_root(mod_root, &norm) {
                return true;
            }
        }
        let key = norm.to_ascii_lowercase();
        if self.entries.contains_key(&key) {
            return true;
        }
        let disk = self.install.data_dir.join(&norm);
        if disk.is_file() && is_within_root(&self.install.data_dir, &disk) {
            return true;
        }
        let suffix = format!("/{key}");
        if self.entries.keys().any(|k| k.ends_with(&suffix)) {
            return true;
        }
        if let Some(found) = find_case_insensitive(&self.install.data_dir, &norm) {
            return found.is_file() && is_within_root(&self.install.data_dir, &found);
        }
        false
    }

    /// Exact normalized path existence check with NO suffix fallback (used by asset
    /// resolvers so `"main.lua"` / `"empty"` do not alias `"scripts/main.lua"`).
    pub fn exists_exact(&self, rel: &str) -> bool {
        let norm = normalize(rel);
        if norm.is_empty() || norm.contains('\0') {
            return false;
        }
        for mod_entry in &self.workshop_mods {
            if exists_within_root(&mod_entry.root_path, &norm) {
                return true;
            }
        }
        for mod_root in self.mod_roots.iter().rev() {
            if exists_within_root(mod_root, &norm) {
                return true;
            }
        }
        let key = norm.to_ascii_lowercase();
        if self.entries.contains_key(&key) {
            return true;
        }
        let disk = self.install.data_dir.join(&norm);
        if disk.is_file() && is_within_root(&self.install.data_dir, &disk) {
            return true;
        }
        if let Some(found) = find_case_insensitive(&self.install.data_dir, &norm) {
            return found.is_file() && is_within_root(&self.install.data_dir, &found);
        }
        false
    }

    /// Reads raw script bytes without inflating Latin-1 bytes (`0x80..=0xFF`) into
    /// multi-byte UTF-8. Strips a leading UTF-8 BOM if present and explicitly rejects
    /// compiled Lua bytecode (`\x1b`).
    pub fn read_script_bytes(&self, script_rel: &str) -> Result<Vec<u8>, VfsError> {
        let mut path = normalize(script_rel);
        if !path.to_ascii_lowercase().starts_with("scripts/") {
            path = format!("scripts/{path}");
        }
        if Path::new(&path).extension().is_none() {
            path.push_str(".lua");
        }
        let mut bytes = self.read_file(&path)?;
        if bytes.len() > MAX_MOD_SCRIPT_BYTES {
            return Err(VfsError::Io(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("script exceeds {MAX_MOD_SCRIPT_BYTES} byte limit: {path}"),
            )));
        }
        if bytes.starts_with(b"\xef\xbb\xbf") {
            bytes.drain(..3);
        }
        if bytes.first() == Some(&0x1b) {
            return Err(VfsError::Zip(format!(
                "compiled Lua bytecode is prohibited: {path}"
            )));
        }
        Ok(bytes)
    }

    pub fn read_script(&self, script_rel: &str) -> Result<String, VfsError> {
        let bytes = self.read_script_bytes(script_rel)?;
        String::from_utf8(bytes)
            .or_else(|e| Ok(String::from_utf8_lossy(e.as_bytes()).into_owned()))
    }

    pub fn list_scripts(&self) -> Vec<String> {
        sorted_entries(&self.entries, |s| s.name.to_ascii_lowercase().starts_with("scripts/") && !s.name.ends_with('/'))
    }

    pub fn read_anim_zip(&self, anim_name: &str) -> Result<Vec<u8>, VfsError> {
        let mut norm = normalize(anim_name);
        if norm.to_ascii_lowercase().starts_with("data/") { norm = norm[5..].to_string(); }
        if !norm.to_ascii_lowercase().starts_with("anim/") { norm = format!("anim/{norm}"); }
        if !norm.to_ascii_lowercase().ends_with(".zip") { norm.push_str(".zip"); }
        self.read_file(&norm)
    }

    /// Reads `anim/dynamic/<name>.zip` from mounted mod roots, loose disk, or `anim_dynamic.zip`.
    pub fn read_anim_dynamic_zip(&self, name: &str) -> Result<Vec<u8>, VfsError> {
        let mut norm = normalize(name);
        if !is_safe_relative(&norm) {
            return Err(VfsError::NotFound(name.to_owned()));
        }
        let lower = norm.to_ascii_lowercase();
        if lower.starts_with("data/") {
            norm = norm[5..].to_string();
        }
        let lower = norm.to_ascii_lowercase();
        if lower.starts_with("anim/dynamic/") {
            norm = norm["anim/dynamic/".len()..].to_string();
        } else if lower.starts_with("dynamic/") {
            norm = norm["dynamic/".len()..].to_string();
        }
        if norm.is_empty() || !is_safe_relative(&norm) {
            return Err(VfsError::NotFound(name.to_owned()));
        }
        if !norm.to_ascii_lowercase().ends_with(".zip") {
            norm.push_str(".zip");
        }
        self.read_file(&format!("anim/dynamic/{norm}"))
    }

    pub fn list_anim_zips(&self) -> Vec<String> {
        let mut names = BTreeSet::new();
        for path in walk_files(&self.install.data_dir.join("anim")).unwrap_or_default() {
            if path.extension().is_some_and(|e| e.eq_ignore_ascii_case("zip")) {
                if let Some(stem) = path.file_stem().and_then(|s| s.to_str()) { names.insert(stem.to_owned()); }
            }
        }
        for (key, sources) in &self.entries {
            for source in sources {
                let is_zip_entry = source.name.to_ascii_lowercase().ends_with(".zip")
                    || (source.name.is_empty()
                        && source
                            .archive
                            .extension()
                            .is_some_and(|e| e.eq_ignore_ascii_case("zip")));
                if is_zip_entry {
                    let name = if source.name.is_empty() {
                        source.archive.file_stem().and_then(|s| s.to_str())
                    } else {
                        Path::new(&source.name).file_stem().and_then(|s| s.to_str())
                    }
                    .or_else(|| Path::new(key).file_stem().and_then(|s| s.to_str()));
                    if let Some(stem) = name {
                        names.insert(stem.to_owned());
                    }
                }
            }
        }
        names.into_iter().collect()
    }

    pub fn list_tile_textures(&self) -> Vec<String> {
        let mut names = BTreeSet::new();
        for path in walk_files(&self.install.data_dir.join("levels/tiles")).unwrap_or_default() {
            if path.extension().is_some_and(|e| e.eq_ignore_ascii_case("tex")) {
                if let Ok(rel) = path.strip_prefix(&self.install.data_dir) { names.insert(rel.to_string_lossy().replace('\\', "/")); }
            }
        }
        for sources in self.entries.values() {
            for source in sources {
                let p = source.name.replace('\\', "/");
                if p.to_ascii_lowercase().starts_with("levels/tiles/") && p.to_ascii_lowercase().ends_with(".tex") { names.insert(p); }
            }
        }
        names.into_iter().collect()
    }
}

fn normalize(path: &str) -> String {
    let mut value = path.replace('\\', "/");
    while value.contains("//") { value = value.replace("//", "/"); }
    loop {
        if let Some(rest) = value.strip_prefix('/') {
            value = rest.to_owned();
        } else if let Some(rest) = value.strip_prefix("./") {
            value = rest.to_owned();
        } else {
            break;
        }
    }
    value
}

fn is_safe_relative(path: &str) -> bool {
    !Path::new(path).components().any(|part| {
        matches!(part, std::path::Component::ParentDir | std::path::Component::RootDir | std::path::Component::Prefix(_))
    }) && !path.as_bytes().get(1).is_some_and(|byte| *byte == b':')
}

pub const MAX_ZIP_ENTRIES: usize = 65_536;

fn index_archive(path: &Path, entries: &mut HashMap<String, Vec<EntrySource>>) -> Result<(), VfsError> {
    let file = File::open(path)?;
    let mut archive = ZipArchive::new(file).map_err(|e| VfsError::Zip(e.to_string()))?;
    if archive.len() > MAX_ZIP_ENTRIES {
        return Err(VfsError::Zip(format!(
            "zip archive '{}' entry count {} exceeds limit {MAX_ZIP_ENTRIES}",
            path.display(),
            archive.len()
        )));
    }
    for i in 0..archive.len() {
        let entry = archive.by_index(i).map_err(|e| VfsError::Zip(e.to_string()))?;
        let name = entry.name().replace('\\', "/");
        if !entry.is_dir() {
            entries.entry(name.to_ascii_lowercase()).or_default().push(EntrySource {
                archive: path.to_path_buf(),
                name,
                owner_root: None,
                workshop_id: None,
                priority: f64::NEG_INFINITY,
            });
        }
    }
    Ok(())
}

fn read_file_bounded(path: &Path, max_bytes: usize) -> Result<Vec<u8>, VfsError> {
    let limit = max_bytes as u64;
    let file = File::open(path)?;
    if let Ok(meta) = file.metadata() {
        if meta.len() > limit {
            return Err(VfsError::Io(io::Error::new(
                io::ErrorKind::InvalidData,
                format!(
                    "file '{}' size {} exceeds limit {limit}",
                    path.display(),
                    meta.len()
                ),
            )));
        }
    }
    let mut bytes = Vec::new();
    file.take(limit.saturating_add(1)).read_to_end(&mut bytes)?;
    if bytes.len() > max_bytes {
        return Err(VfsError::Io(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("file exceeds {max_bytes} byte limit: {}", path.display()),
        )));
    }
    Ok(bytes)
}

#[cfg(test)]
fn read_zip_entry(path: &Path, name: &str) -> Result<Vec<u8>, VfsError> {
    read_zip_entry_bounded(path, name, MAX_ZIP_ENTRY_BYTES as u64)
}

fn read_from_open_zip_bounded(
    archive: &mut ZipArchive<File>,
    name: &str,
    max_bytes: u64,
) -> Result<Vec<u8>, VfsError> {
    let limit = max_bytes.min(MAX_ZIP_ENTRY_BYTES as u64);
    let entry = archive.by_name(name).map_err(|e| VfsError::Zip(e.to_string()))?;
    if entry.size() > limit {
        return Err(VfsError::Zip(format!(
            "zip entry '{name}' declared size {} exceeds limit {limit}",
            entry.size()
        )));
    }
    let mut bytes = Vec::with_capacity(entry.size().min(limit) as usize);
    entry
        .take(limit.saturating_add(1))
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > limit {
        return Err(VfsError::Zip(format!(
            "zip entry '{name}' decompressed size exceeds limit {limit}"
        )));
    }
    Ok(bytes)
}

#[allow(dead_code)]
fn read_zip_entry_bounded(path: &Path, name: &str, max_bytes: u64) -> Result<Vec<u8>, VfsError> {
    let file = File::open(path)?;
    let mut archive = ZipArchive::new(file).map_err(|e| VfsError::Zip(e.to_string()))?;
    read_from_open_zip_bounded(&mut archive, name, max_bytes)
}

fn walk_files(root: &Path) -> io::Result<Vec<PathBuf>> {
    if !root.is_dir() { return Ok(Vec::new()); }
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for item in fs::read_dir(dir)? {
            let item = item?;
            let path = item.path();
            if item.file_type()?.is_dir() { stack.push(path); } else if item.file_type()?.is_file() { out.push(path); }
        }
    }
    Ok(out)
}

fn strip_mods_prefix(norm: &str) -> Option<&str> {
    let prefix = b"mods/";
    let bytes = norm.as_bytes();
    if bytes.len() >= prefix.len() && bytes[..prefix.len()].eq_ignore_ascii_case(prefix) {
        Some(&norm[prefix.len()..])
    } else {
        None
    }
}

fn read_within_root_bounded(
    root: &Path,
    norm: &str,
    max_bytes: usize,
) -> Result<Option<Vec<u8>>, VfsError> {
    let candidate = root.join(norm);
    if fs::symlink_metadata(&candidate).is_ok() {
        if !is_within_root(root, &candidate) {
            return Err(VfsError::Io(io::Error::new(
                io::ErrorKind::PermissionDenied,
                format!("path escapes mounted mod root: {norm}"),
            )));
        }
        if candidate.is_file() {
            return read_file_bounded(&candidate, max_bytes).map(Some);
        }
    }
    let Some(found) = find_case_insensitive_checked(root, norm)? else {
        return Ok(None);
    };
    if !is_within_root(root, &found) {
        return Err(VfsError::Io(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!("path escapes mounted mod root: {norm}"),
        )));
    }
    if found.is_file() {
        read_file_bounded(&found, max_bytes).map(Some)
    } else {
        Ok(None)
    }
}

fn exists_within_root(root: &Path, norm: &str) -> bool {
    let candidate = root.join(norm);
    if candidate.is_file() && is_within_root(root, &candidate) {
        return true;
    }
    find_case_insensitive(root, norm)
        .is_some_and(|found| found.is_file() && is_within_root(root, &found))
}

fn is_within_root(root: &Path, candidate: &Path) -> bool {
    let Ok(canon_root) = fs::canonicalize(root) else {
        return false;
    };
    let Ok(canon_candidate) = fs::canonicalize(candidate) else {
        return false;
    };
    canon_candidate.starts_with(&canon_root)
}

fn find_case_insensitive_checked(root: &Path, rel: &str) -> Result<Option<PathBuf>, VfsError> {
    let canon_root = fs::canonicalize(root)?;
    let mut current = canon_root.clone();
    for part in Path::new(rel).components() {
        let wanted = part.as_os_str().to_string_lossy();
        let found = fs::read_dir(&current)?
            .filter_map(Result::ok)
            .find(|e| e.file_name().to_string_lossy().eq_ignore_ascii_case(&wanted));
        let Some(entry) = found else {
            return Ok(None);
        };
        current = entry.path();
        let canon_cur = match fs::canonicalize(&current) {
            Ok(p) => p,
            Err(_) => {
                return Err(VfsError::Io(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    format!("unresolvable or escaping path inside mod root: {rel}"),
                )));
            }
        };
        if !canon_cur.starts_with(&canon_root) {
            return Err(VfsError::Io(io::Error::new(
                io::ErrorKind::PermissionDenied,
                format!("path escapes mounted mod root: {rel}"),
            )));
        }
        current = canon_cur;
    }
    Ok(Some(current))
}

fn find_case_insensitive(root: &Path, rel: &str) -> Option<PathBuf> {
    find_case_insensitive_checked(root, rel).ok().flatten()
}

fn sorted_entries(entries: &HashMap<String, Vec<EntrySource>>, pred: impl Fn(&EntrySource) -> bool) -> Vec<String> {
    let mut names = BTreeSet::new();
    for sources in entries.values() { for source in sources { if pred(source) { names.insert(source.name.clone()); } } }
    names.into_iter().collect()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkshopModDir {
    pub workshop_id: String,
    pub path: PathBuf,
}

/// 扫描 `<dst_root>/mods/workshop-*` 与所有 Steam 库 `steamapps/workshop/content/322330/*`（去重按 ID 排序）。
pub fn discover_workshop_mods(install: &DstInstallation) -> Vec<WorkshopModDir> {
    let mut by_id: std::collections::BTreeMap<String, PathBuf> = std::collections::BTreeMap::new();
    let mut register_dir = |id: String, path: PathBuf| {
        if path.is_dir() && path.join("modinfo.lua").is_file() {
            by_id.entry(id).or_insert(path);
        }
    };

    if install.mods_dir.is_dir() {
        if let Ok(entries) = fs::read_dir(&install.mods_dir) {
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().into_owned();
                if let Some(id) = name.strip_prefix("workshop-") {
                    if !id.is_empty() && id.chars().all(|c| c.is_ascii_digit()) {
                        register_dir(id.to_owned(), entry.path());
                    }
                }
            }
        }
    }

    let mut lib_roots = steam_libraries();
    if let Some(steam_lib) = install.root.parent().and_then(Path::parent).and_then(Path::parent) {
        let p = steam_lib.to_path_buf();
        if !lib_roots.iter().any(|x| x == &p) {
            lib_roots.push(p);
        }
    }
    for extra in [
        PathBuf::from(r"D:\steam"),
        PathBuf::from(r"C:\Program Files (x86)\Steam"),
        PathBuf::from(r"D:\SteamLibrary"),
        PathBuf::from(r"E:\SteamLibrary"),
    ] {
        if extra.is_dir() && !lib_roots.iter().any(|x| x == &extra) {
            lib_roots.push(extra);
        }
    }

    for lib in lib_roots {
        let content_dir = lib.join("steamapps/workshop/content/322330");
        if let Ok(entries) = fs::read_dir(content_dir) {
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().into_owned();
                if !name.is_empty() && name.chars().all(|c| c.is_ascii_digit()) {
                    register_dir(name, entry.path());
                }
            }
        }
    }

    by_id
        .into_iter()
        .map(|(workshop_id, path)| WorkshopModDir { workshop_id, path })
        .collect()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SaveClusterInfo {
    pub name: String,
    pub cluster_dir: PathBuf,
    pub master_save: Option<PathBuf>,
    pub caves_save: Option<PathBuf>,
}

pub fn discover_local_saves() -> Vec<SaveClusterInfo> {
    let mut roots = Vec::new();
    if let Some(profile) = std::env::var_os("USERPROFILE") { roots.push(PathBuf::from(profile).join("Documents/Klei/DoNotStarveTogether")); }
    if let Some(one_drive) = std::env::var_os("OneDrive") { roots.push(PathBuf::from(one_drive).join("Documents/Klei/DoNotStarveTogether")); }
    let mut results = Vec::new();
    for root in roots {
        let Ok(users) = fs::read_dir(root) else { continue };
        for user in users.flatten() {
            let Ok(clusters) = fs::read_dir(user.path()) else { continue };
            for cluster in clusters.flatten().filter(|e| e.file_name().to_string_lossy().starts_with("Cluster_")) {
                let dir = cluster.path();
                let ini = fs::read_to_string(dir.join("cluster.ini")).unwrap_or_default();
                let name = ini.lines().find_map(|l| l.trim().strip_prefix("cluster_name").and_then(|s| s.trim_start().strip_prefix('='))).map(str::trim).filter(|s| !s.is_empty()).map(str::to_owned).unwrap_or_else(|| cluster.file_name().to_string_lossy().into_owned());
                let master_save = latest_save(&dir.join("Master/save/session"));
                let caves_save = latest_save(&dir.join("Caves/save/session"));
                results.push(SaveClusterInfo { name, cluster_dir: dir, master_save, caves_save });
            }
        }
    }
    results.sort_by(|a, b| cluster_latest(b).cmp(&cluster_latest(a)));
    results
}

fn latest_save(root: &Path) -> Option<PathBuf> {
    let mut files = Vec::new();
    for session in fs::read_dir(root).ok()?.flatten() {
        if !session.path().is_dir() { continue; }
        for item in fs::read_dir(session.path()).ok()?.flatten() {
            let path = item.path();
            let name = item.file_name().to_string_lossy().into_owned();
            if !item.file_type().ok()?.is_file() || name == "0000000000" || name.ends_with(".meta") || !name.chars().all(|c| c.is_ascii_digit()) { continue; }
            if item.metadata().ok()?.len() == 0 { continue; }
            if let Ok(modified) = item.metadata().and_then(|m| m.modified()) { files.push((modified, path)); }
        }
    }
    files.into_iter().max_by_key(|(modified, _)| *modified).map(|(_, path)| path)
}

fn cluster_latest(cluster: &SaveClusterInfo) -> Option<std::time::SystemTime> {
    [cluster.master_save.as_ref(), cluster.caves_save.as_ref()].into_iter().flatten().filter_map(|p| fs::metadata(p).and_then(|m| m.modified()).ok()).max()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use zip::write::SimpleFileOptions;

    fn temp_root(tag: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!("opendst-vfs-test-{}-{}", std::process::id(), tag));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(path.join("data/databundles")).unwrap();
        path
    }

    fn make_zip(path: &Path, files: &[(&str, &[u8])]) {
        let file = File::create(path).unwrap();
        let mut zip = zip::ZipWriter::new(file);
        for (name, bytes) in files { zip.start_file(*name, SimpleFileOptions::default()).unwrap(); zip.write_all(bytes).unwrap(); }
        zip.finish().unwrap();
    }

    fn make_mock_install(root: &Path, image_files: &[(&str, &[u8])], anim_files: &[(&str, &[u8])]) {
        make_zip(&root.join("data/databundles/images.zip"), image_files);
        make_zip(&root.join("data/databundles/anim_dynamic.zip"), anim_files);
    }

    #[test]
    fn normalize_paths_and_read_mock_sources() {
        let root = temp_root("norm");
        make_mock_install(
            &root,
            &[("levels/tiles/grass.tex", b"KTEXmock")],
            &[("anim/dynamic/evergreen_new.zip", b"dynamic anim")],
        );
        make_zip(
            &root.join("data/databundles/scripts.zip"),
            &[
                ("scripts/constants.lua", b"return true"),
                ("scripts/map/forest_map.lua", b"return {}"),
            ],
        );
        fs::write(root.join("data/scattered.txt"), b"disk").unwrap();
        let vfs = VirtualFs::open(DstInstallation::from_root(&root).unwrap()).unwrap();
        assert_eq!(vfs.read_file("./\\scattered.txt").unwrap(), b"disk");
        assert_eq!(vfs.read_file("levels/tiles/grass.tex").unwrap(), b"KTEXmock");
        assert_eq!(vfs.read_script("constants.lua").unwrap(), "return true");
        assert_eq!(vfs.read_script("map/forest_map").unwrap(), "return {}");
        assert!(vfs.exists("levels/tiles/grass.tex"));
        assert!(vfs.exists("scripts/constants.lua"));
        assert_eq!(vfs.list_scripts().len(), 2);
        assert_eq!(vfs.list_tile_textures(), vec!["levels/tiles/grass.tex"]);
        assert!(matches!(vfs.read_file("../outside.txt"), Err(VfsError::NotFound(_))));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn reads_dynamic_anim_zip_and_mod_override() {
        let root = temp_root("modmount");
        let mod_dir = root.join("my_mod");
        fs::create_dir_all(mod_dir.join("anim/dynamic")).unwrap();
        fs::write(mod_dir.join("anim/custom_item.zip"), b"mod zip").unwrap();
        fs::write(mod_dir.join("anim/dynamic/wanda.zip"), b"mod wanda").unwrap();
        fs::write(mod_dir.join("modinfo.lua"), b"name = 'Test'").unwrap();
        make_mock_install(
            &root,
            &[],
            &[("anim/dynamic/wanda.zip", b"base wanda")],
        );
        let mut vfs = VirtualFs::open(DstInstallation::from_root(&root).unwrap()).unwrap();
        assert_eq!(vfs.read_anim_dynamic_zip("wanda").unwrap(), b"base wanda");
        assert_eq!(vfs.read_anim_dynamic_zip("wanda.zip").unwrap(), b"base wanda");
        assert_eq!(vfs.read_anim_dynamic_zip("anim/dynamic/wanda.zip").unwrap(), b"base wanda");
        assert!(matches!(vfs.read_anim_dynamic_zip("../evil"), Err(VfsError::NotFound(_))));
        vfs.mount_mod_root(&mod_dir).unwrap();
        assert_eq!(vfs.read_anim_zip("custom_item").unwrap(), b"mod zip");
        assert_eq!(vfs.read_anim_dynamic_zip("wanda").unwrap(), b"mod wanda");
        assert_eq!(vfs.mounted_mod_roots().len(), 1);
        let listed = vfs.list_anim_zips();
        assert!(listed.contains(&"custom_item".to_string()), "mod anim zip missing from list_anim_zips: {listed:?}");
        assert!(listed.contains(&"wanda".to_string()), "mod dynamic anim zip missing from list_anim_zips: {listed:?}");
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn blocks_symlink_escape_outside_mod_root() {
        let root = temp_root("symlink");
        let secret_dir = root.join("secret");
        let mod_dir = root.join("mod_evil");
        fs::create_dir_all(&secret_dir).unwrap();
        fs::create_dir_all(&mod_dir).unwrap();
        let secret_file = secret_dir.join("host_secret.txt");
        fs::write(&secret_file, b"TOP_SECRET").unwrap();
        make_mock_install(&root, &[], &[]);

        let link_path = mod_dir.join("escape.txt");
        #[cfg(unix)]
        let linked = std::os::unix::fs::symlink(&secret_file, &link_path).is_ok();
        #[cfg(windows)]
        let linked = std::os::windows::fs::symlink_file(&secret_file, &link_path).is_ok();

        let mut vfs = VirtualFs::open(DstInstallation::from_root(&root).unwrap()).unwrap();
        vfs.mount_mod_root(&mod_dir).unwrap();
        if linked {
            assert!(matches!(
                vfs.read_file("escape.txt"),
                Err(VfsError::NotFound(_) | VfsError::Io(_))
            ));
        } else {
            // Unprivileged Windows without symlink privilege: still verify helper rejects outside canonical path.
            assert!(!is_within_root(&mod_dir, &secret_file));
        }
        assert!(is_within_root(&secret_dir, &secret_file));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn reads_loose_anim_archives_and_indexes_dynamic_anim_names() {
        let root = temp_root("anim");
        fs::create_dir_all(root.join("data/anim")).unwrap();
        fs::write(root.join("data/anim/wilson.zip"), b"loose anim").unwrap();
        make_mock_install(
            &root,
            &[],
            &[("anim/dynamic/evergreen_new.zip", b"dynamic anim")],
        );
        let vfs = VirtualFs::open(DstInstallation::from_root(&root).unwrap()).unwrap();
        assert_eq!(vfs.read_anim_zip("wilson").unwrap(), b"loose anim");
        assert_eq!(vfs.read_anim_zip("anim/dynamic/evergreen_new.zip").unwrap(), b"dynamic anim");
        assert_eq!(vfs.list_anim_zips(), vec!["evergreen_new", "wilson"]);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn rejects_incomplete_install_without_asset_bundles() {
        let root = temp_root("incomplete");
        make_zip(&root.join("data/databundles/images.zip"), &[]);
        assert!(matches!(
            DstInstallation::from_root(&root),
            Err(VfsError::InstallationNotFound)
        ));
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn local_dst_integration_when_installed() {
        let expected = PathBuf::from(r"D:\steam\steamapps\common\Don't Starve Together");
        if !expected.join("data/databundles/images.zip").is_file()
            || !expected.join("data/databundles/anim_dynamic.zip").is_file()
            || !expected.join("data/databundles/scripts.zip").is_file()
        {
            eprintln!("本机正版 DST 未安装，集成验证跳过");
            return;
        }
        let install = DstInstallation::discover().expect("应发现本机正版 DST");
        assert_eq!(install.root, expected);
        let ws_mods = discover_workshop_mods(&install);
        let vfs = VirtualFs::open(install).unwrap();
        assert!(vfs.entry_count() > 0);
        let script_count = vfs.list_scripts().len();
        assert!(script_count >= 4000, "unexpected script count: {script_count}");
        assert!(!vfs.read_script("constants.lua").unwrap().is_empty());
        let wanda_zip = vfs.read_anim_dynamic_zip("wanda").unwrap();
        assert!(!wanda_zip.is_empty());
        assert!(!vfs.read_anim_zip("wilson").unwrap().is_empty());
        assert!(!vfs.read_anim_zip("firepit.zip").unwrap().is_empty());
        assert!(!vfs.read_anim_zip("evergreen_new").unwrap().is_empty());
        let tiles = vfs.list_tile_textures();
        assert!(tiles.len() >= 20);
        assert_eq!(&vfs.read_file("levels/tiles/grass.tex").unwrap()[..4], b"KTEX");
        let saves = discover_local_saves();
        assert!(saves.iter().any(|s| s.master_save.is_some()), "应发现至少一个含主世界存档的 Cluster");
        eprintln!(
            "实测统计: entries={}, scripts={}, wanda_bytes={}, mods={}, anims={}, tiles={}, saves={}, master_saves={}",
            vfs.entry_count(),
            script_count,
            wanda_zip.len(),
            ws_mods.len(),
            vfs.list_anim_zips().len(),
            tiles.len(),
            saves.len(),
            saves.iter().filter(|s| s.master_save.is_some()).count()
        );
    }

    #[test]
    fn vfs_exists_and_read_script_bytes_safety_and_raw_latin1() {
        let tmp = std::env::temp_dir().join(format!(
            "opendst_vfs_r1_{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&tmp);
        let scripts_dir = tmp.join("data/scripts");
        let bundles_dir = tmp.join("data/databundles");
        fs::create_dir_all(&scripts_dir).unwrap();
        fs::create_dir_all(&bundles_dir).unwrap();
        // Valid 22-byte empty Zip archive (EOCD) so VirtualFs::open accepts the temp root.
        let mut empty_zip = Vec::from(b"PK\x05\x06".as_slice());
        empty_zip.extend_from_slice(&[0u8; 18]);
        fs::write(bundles_dir.join("scripts.zip"), &empty_zip).unwrap();

        let latin1_script = b"\xef\xbb\xbflocal s = \"\xa9\"\nreturn string.byte(s)\n";
        fs::write(scripts_dir.join("latin1.lua"), latin1_script).unwrap();
        fs::write(scripts_dir.join("bad.lua"), b"\x1bLuaQ\x00\x01").unwrap();

        let install = DstInstallation::from_root(&tmp).unwrap();
        let vfs = VirtualFs::open(install).unwrap();

        // `exists("")` and directory path `exists("scripts")` must return false.
        assert!(!vfs.exists(""));
        assert!(!vfs.exists("scripts"));
        assert!(!vfs.exists("SCRIPTS"));
        assert!(vfs.exists("scripts/latin1.lua"));
        assert!(vfs.exists("SCRIPTS/LATIN1.LUA"));

        // `read_script_bytes` strips UTF-8 BOM and preserves raw byte 0xA9 (never C2 A9).
        let raw = vfs.read_script_bytes("latin1.lua").unwrap();
        assert_eq!(raw, b"local s = \"\xa9\"\nreturn string.byte(s)\n");
        assert!(raw.contains(&0xa9) && !raw.windows(2).any(|w| w == [0xc2, 0xa9]));

        // Compiled Lua bytecode must be explicitly rejected.
        let bc_err = vfs.read_script_bytes("bad.lua").unwrap_err();
        assert!(
            bc_err.to_string().contains("bytecode"),
            "unexpected bytecode error: {bc_err}"
        );

        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn read_zip_entry_rejects_oversized_entry() {
        use std::io::Write;
        let tmp = std::env::temp_dir().join(format!("opendst_vfs_zipbomb_{}", std::process::id()));
        let _ = fs::remove_dir_all(&tmp);
        fs::create_dir_all(&tmp).expect("create tmp dir");
        let zip_path = tmp.join("bomb.zip");
        {
            let file = File::create(&zip_path).expect("create zip");
            let mut zw = zip::ZipWriter::new(file);
            let opts = zip::write::SimpleFileOptions::default()
                .compression_method(zip::CompressionMethod::Deflated);
            zw.start_file("huge.bin", opts).expect("start_file");
            let chunk = vec![0u8; 64 * 1024];
            let target = MAX_ZIP_ENTRY_BYTES + 1;
            let mut written = 0usize;
            while written < target {
                let n = (target - written).min(chunk.len());
                zw.write_all(&chunk[..n]).expect("write chunk");
                written += n;
            }
            zw.finish().expect("finish zip");
        }
        let err = read_zip_entry(&zip_path, "huge.bin").expect_err("oversized entry must fail");
        assert!(matches!(err, VfsError::Zip(_)), "unexpected error: {err:?}");
        let _ = fs::remove_dir_all(&tmp);
    }

    #[test]
    fn utf8_multibyte_paths_bounded_reads_and_stale_workshop_remount_cleanup() {
        let tmp = temp_root("m44_vfs_audit");
        let mod_a = tmp.join("ws/100");
        let mod_b = tmp.join("ws/200");
        fs::create_dir_all(mod_a.join("anim")).unwrap();
        fs::create_dir_all(&mod_b).unwrap();
        let mut empty_zip = Vec::from(b"PK\x05\x06".as_slice());
        empty_zip.extend_from_slice(&[0u8; 18]);
        fs::write(mod_a.join("anim/stale.zip"), &empty_zip).unwrap();
        fs::write(mod_a.join("big.lua"), vec![b'a'; 128]).unwrap();
        fs::write(mod_b.join("中文.tex"), b"KTEXutf8").unwrap();
        make_mock_install(&tmp, &[], &[]);

        let mut vfs = VirtualFs::open(DstInstallation::from_root(&tmp).unwrap()).unwrap();
        // Must never panic on multibyte UTF-8 paths in `strip_mods_prefix`.
        assert!(matches!(vfs.read_file("中文/a.tex"), Err(VfsError::NotFound(_))));
        assert!(!vfs.exists("中文/a.tex"));

        let info_a = WorkshopModInfo {
            workshop_id: "100".to_string(),
            mod_dir_name: "100".to_string(),
            root_path: mod_a.clone(),
            name: "A".to_string(),
            author: String::new(),
            version: "1".to_string(),
            api_version: Some(10),
            dst_compatible: true,
            client_only_mod: false,
            all_clients_require_mod: true,
            priority: 1.0,
            has_modmain: false,
            has_modworldgenmain: false,
            has_scripts_dir: false,
            asset_files_count: 0,
        };
        let info_b = WorkshopModInfo {
            workshop_id: "200".to_string(),
            mod_dir_name: "200".to_string(),
            root_path: mod_b.clone(),
            priority: 5.0,
            ..info_a.clone()
        };
        vfs.mount_workshop_mods(&[info_a.clone(), info_b]).unwrap();
        assert!(vfs.exists("anim/stale.zip"));
        assert_eq!(vfs.resolve_mod_file("200", "中文.tex").unwrap(), b"KTEXutf8");

        // Bounded read rejects file exceeding limit.
        assert!(vfs.resolve_mod_file_bounded("100", "big.lua", 64).is_err());

        // Delete `anim/stale.zip` and remount mod 100 -> stale archive entry must be purged.
        fs::remove_file(mod_a.join("anim/stale.zip")).unwrap();
        vfs.mount_workshop_mod(&info_a).unwrap();
        assert!(!vfs.exists("anim/stale.zip"));

        let _ = fs::remove_dir_all(tmp);
    }
}
