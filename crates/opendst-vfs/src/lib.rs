use std::collections::{BTreeSet, HashMap};
use std::fs::{self, File};
use std::io::{self, Read};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use thiserror::Error;
use zip::ZipArchive;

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
}

impl DstInstallation {
    pub fn from_root(root: impl Into<PathBuf>) -> Result<Self, VfsError> {
        let root = root.into();
        if !root.join("data/databundles/images.zip").is_file()
            || !root.join("data/databundles/anim_dynamic.zip").is_file()
        {
            return Err(VfsError::InstallationNotFound);
        }
        Ok(Self {
            data_dir: root.join("data"),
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

#[derive(Clone)]
struct EntrySource {
    archive: PathBuf,
    name: String,
}

pub struct VirtualFs {
    install: DstInstallation,
    entries: HashMap<String, Vec<EntrySource>>,
}

impl VirtualFs {
    pub fn open(install: DstInstallation) -> Result<Self, VfsError> {
        let mut entries: HashMap<String, Vec<EntrySource>> = HashMap::new();
        for bundle in ["images", "anim_dynamic", "shaders", "fonts"] {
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
                    entries.entry(rel.to_ascii_lowercase()).or_default().push(EntrySource { archive: path.clone(), name: String::new() });
                }
            }
        }
        Ok(Self { install, entries })
    }

    pub fn entry_count(&self) -> usize {
        self.entries.len()
    }

    pub fn install(&self) -> &DstInstallation { &self.install }

    pub fn read_file(&self, rel_path: &str) -> Result<Vec<u8>, VfsError> {
        let norm = normalize(rel_path);
        if !is_safe_relative(&norm) {
            return Err(VfsError::NotFound(rel_path.to_owned()));
        }
        let disk = self.install.data_dir.join(&norm);
        if disk.is_file() { return fs::read(disk).map_err(VfsError::Io); }
        if let Some(found) = find_case_insensitive(&self.install.data_dir, &norm) {
            if found.is_file() { return fs::read(found).map_err(VfsError::Io); }
        }
        let key = norm.to_ascii_lowercase();
        let source = self.entries.get(&key).and_then(|v| v.first())
            .or_else(|| self.entries.iter().find(|(k, _)| k.ends_with(&format!("/{key}"))).and_then(|(_, v)| v.first()));
        if let Some(source) = source {
            if source.name.is_empty() { return fs::read(&source.archive).map_err(VfsError::Io); }
            return read_zip_entry(&source.archive, &source.name);
        }
        Err(VfsError::NotFound(rel_path.to_owned()))
    }

    pub fn exists(&self, rel_path: &str) -> bool { self.read_file(rel_path).is_ok() }

    pub fn read_anim_zip(&self, anim_name: &str) -> Result<Vec<u8>, VfsError> {
        let mut norm = normalize(anim_name);
        if norm.to_ascii_lowercase().starts_with("data/") { norm = norm[5..].to_string(); }
        if !norm.to_ascii_lowercase().starts_with("anim/") { norm = format!("anim/{norm}"); }
        if !norm.to_ascii_lowercase().ends_with(".zip") { norm.push_str(".zip"); }
        self.read_file(&norm)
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
                if source.name.to_ascii_lowercase().ends_with(".zip") {
                    let name = Path::new(&source.name).file_stem().and_then(|s| s.to_str())
                        .or_else(|| Path::new(key).file_stem().and_then(|s| s.to_str()));
                    if let Some(stem) = name { names.insert(stem.to_owned()); }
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

fn index_archive(path: &Path, entries: &mut HashMap<String, Vec<EntrySource>>) -> Result<(), VfsError> {
    let file = File::open(path)?;
    let mut archive = ZipArchive::new(file).map_err(|e| VfsError::Zip(e.to_string()))?;
    for i in 0..archive.len() {
        let entry = archive.by_index(i).map_err(|e| VfsError::Zip(e.to_string()))?;
        let name = entry.name().replace('\\', "/");
        if !entry.is_dir() {
            entries.entry(name.to_ascii_lowercase()).or_default().push(EntrySource { archive: path.to_path_buf(), name });
        }
    }
    Ok(())
}

fn read_zip_entry(path: &Path, name: &str) -> Result<Vec<u8>, VfsError> {
    let file = File::open(path)?;
    let mut archive = ZipArchive::new(file).map_err(|e| VfsError::Zip(e.to_string()))?;
    let mut entry = archive.by_name(name).map_err(|e| VfsError::Zip(e.to_string()))?;
    let mut bytes = Vec::new();
    entry.read_to_end(&mut bytes)?;
    Ok(bytes)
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

fn find_case_insensitive(root: &Path, rel: &str) -> Option<PathBuf> {
    let mut current = root.to_path_buf();
    for part in Path::new(rel).components() {
        let wanted = part.as_os_str().to_string_lossy();
        let found = fs::read_dir(&current).ok()?.filter_map(Result::ok).find(|e| e.file_name().to_string_lossy().eq_ignore_ascii_case(&wanted))?;
        current = found.path();
    }
    Some(current)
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
        fs::write(root.join("data/scattered.txt"), b"disk").unwrap();
        let vfs = VirtualFs::open(DstInstallation::from_root(&root).unwrap()).unwrap();
        assert_eq!(vfs.read_file("./\\scattered.txt").unwrap(), b"disk");
        assert_eq!(vfs.read_file("levels/tiles/grass.tex").unwrap(), b"KTEXmock");
        assert!(vfs.exists("levels/tiles/grass.tex"));
        assert_eq!(vfs.list_tile_textures(), vec!["levels/tiles/grass.tex"]);
        assert!(matches!(vfs.read_file("../outside.txt"), Err(VfsError::NotFound(_))));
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
        {
            eprintln!("本机正版 DST 未安装，集成验证跳过");
            return;
        }
        let install = DstInstallation::discover().expect("应发现本机正版 DST");
        assert_eq!(install.root, expected);
        let vfs = VirtualFs::open(install).unwrap();
        assert!(vfs.entry_count() > 0);
        assert!(!vfs.read_anim_zip("wilson").unwrap().is_empty());
        assert!(!vfs.read_anim_zip("firepit.zip").unwrap().is_empty());
        assert!(!vfs.read_anim_zip("evergreen_new").unwrap().is_empty());
        let tiles = vfs.list_tile_textures();
        assert!(tiles.len() >= 20);
        assert_eq!(&vfs.read_file("levels/tiles/grass.tex").unwrap()[..4], b"KTEX");
        let saves = discover_local_saves();
        assert!(saves.iter().any(|s| s.master_save.is_some()), "应发现至少一个含主世界存档的 Cluster");
        eprintln!(
            "实测统计: entries={}, anims={}, tiles={}, saves={}, master_saves={}",
            vfs.entry_count(),
            vfs.list_anim_zips().len(),
            tiles.len(),
            saves.len(),
            saves.iter().filter(|s| s.master_save.is_some()).count()
        );
    }
}
