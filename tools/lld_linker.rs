use std::collections::HashSet;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio, exit};

fn rustlib_dir() -> PathBuf {
    let profile = env::var("USERPROFILE").expect("USERPROFILE not set");
    PathBuf::from(profile)
        .join(".rustup/toolchains/stable-x86_64-pc-windows-gnu/lib/rustlib/x86_64-pc-windows-gnu")
}

fn zig_path() -> PathBuf {
    if let Ok(p) = env::var("ZIG_EXE") {
        if !p.is_empty() {
            return PathBuf::from(p);
        }
    }
    PathBuf::from("D:\\\u{73AF}\u{5883}\\C++ \u{7F16}\u{8BD1}\u{5668}\\ziglang\\zig.exe")
}

fn import_lib_cache_dir() -> PathBuf {
    if let Ok(exe) = env::current_exe() {
        if let Some(dir) = exe.parent() {
            return dir.join("mingw-import-libs");
        }
    }
    env::temp_dir().join("opendst-mingw-import-libs")
}

fn lib_exists_in_dirs(name: &str, dirs: &[PathBuf]) -> bool {
    let candidates = [
        format!("lib{name}.a"),
        format!("lib{name}.dll.a"),
        format!("{name}.lib"),
        format!("{name}.a"),
    ];
    for dir in dirs {
        for cand in &candidates {
            if dir.join(cand).is_file() {
                return true;
            }
        }
    }
    false
}

fn ensure_mingw_import_lib(name: &str, cache_dir: &Path, zig: &Path) -> bool {
    let out_lib = cache_dir.join(format!("lib{name}.a"));
    if out_lib.is_file() {
        return true;
    }
    let Some(zig_dir) = zig.parent() else {
        return false;
    };
    let mingw = zig_dir.join("lib/libc/mingw");
    let def_dirs = [mingw.join("lib64"), mingw.join("lib-common")];

    let mut plain_def: Option<PathBuf> = None;
    let mut template_def: Option<PathBuf> = None;
    for dir in &def_dirs {
        let p = dir.join(format!("{name}.def"));
        if p.is_file() {
            plain_def = Some(p);
            break;
        }
        let pin = dir.join(format!("{name}.def.in"));
        if pin.is_file() && template_def.is_none() {
            template_def = Some(pin);
        }
    }

    let _ = fs::create_dir_all(cache_dir);
    let pid = std::process::id();
    let mut temp_def: Option<PathBuf> = None;
    let def_to_use = if let Some(p) = plain_def {
        p
    } else if let Some(pin) = template_def {
        let def_inc = mingw.join("def-include");
        let output = Command::new(zig)
            .args(["cc", "-E", "-P", "-x", "c", "-DDEF_X64", "-D_X86_64_"])
            .arg("-I")
            .arg(&def_inc)
            .arg(&pin)
            .stderr(Stdio::null())
            .output();
        let Ok(out) = output else {
            return false;
        };
        if !out.status.success() {
            return false;
        }
        let tmp_def_path = cache_dir.join(format!("{name}.{pid}.tmp.def"));
        if fs::write(&tmp_def_path, &out.stdout).is_err() {
            return false;
        }
        temp_def = Some(tmp_def_path.clone());
        tmp_def_path
    } else {
        return false;
    };

    let tmp_lib = cache_dir.join(format!("lib{name}.{pid}.tmp.a"));
    let ok = Command::new(zig)
        .args(["dlltool", "-m", "i386:x86-64", "-d"])
        .arg(&def_to_use)
        .arg("-l")
        .arg(&tmp_lib)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false);

    if let Some(td) = temp_def {
        let _ = fs::remove_file(td);
    }
    if ok && tmp_lib.is_file() {
        if fs::rename(&tmp_lib, &out_lib).is_err() {
            let _ = fs::remove_file(&tmp_lib);
        }
        out_lib.is_file()
    } else {
        let _ = fs::remove_file(&tmp_lib);
        false
    }
}

fn main() {
    let base = rustlib_dir();
    let ld_lld = base.join("bin/gcc-ld/ld.lld.exe");
    let sc_lib = base.join("lib/self-contained");
    let base_lib = base.join("lib");
    let import_cache = import_lib_cache_dir();

    let raw_args: Vec<String> = env::args().skip(1).collect();
    // Expand @response-file if rustc passed one
    let mut expanded = Vec::new();
    for a in raw_args {
        if let Some(rf) = a.strip_prefix('@') {
            if let Ok(text) = fs::read_to_string(rf) {
                let mut cur = String::new();
                let mut in_q = false;
                for ch in text.chars() {
                    match ch {
                        '"' => in_q = !in_q,
                        c if c.is_whitespace() && !in_q => {
                            if !cur.is_empty() {
                                expanded.push(std::mem::take(&mut cur));
                            }
                        }
                        c => cur.push(c),
                    }
                }
                if !cur.is_empty() {
                    expanded.push(cur);
                }
                continue;
            }
        }
        expanded.push(a);
    }

    let is_dll = expanded.iter().any(|a| a == "-shared" || a == "--shared");
    let mut out_args: Vec<String> = vec!["-m".into(), "i386pep".into()];
    if is_dll {
        out_args.push("--shared".into());
        if !expanded.iter().any(|a| a.ends_with("dllcrt2.o")) {
            out_args.push(sc_lib.join("dllcrt2.o").to_string_lossy().into_owned());
        }
    } else if !expanded.iter().any(|a| a.ends_with("crt2.o")) {
        out_args.push(sc_lib.join("crt2.o").to_string_lossy().into_owned());
    }
    out_args.push("-L".into());
    out_args.push(sc_lib.to_string_lossy().into_owned());
    out_args.push("-L".into());
    out_args.push(base_lib.to_string_lossy().into_owned());

    for a in expanded {
        match a.as_str() {
            "-fno-use-linker-plugin" | "-m64" | "-nodefaultlibs" | "-nostdlib" | "-shared" | "--shared" | "-s" => {
                if a == "-s" {
                    out_args.push("-s".into());
                }
            }
            s if s.starts_with("-Wl,") => {
                for part in s[4..].split(',') {
                    if !part.is_empty() {
                        out_args.push(part.to_string());
                    }
                }
            }
            _ => out_args.push(a),
        }
    }

    // Collect all library search directories and requested -l<name> libs.
    let mut search_dirs: Vec<PathBuf> = vec![sc_lib, base_lib];
    let mut requested_libs: Vec<String> = Vec::new();
    let mut i = 0;
    while i < out_args.len() {
        let arg = &out_args[i];
        if arg == "-L" {
            if let Some(next) = out_args.get(i + 1) {
                search_dirs.push(PathBuf::from(next));
                i += 2;
                continue;
            }
        } else if let Some(dir) = arg.strip_prefix("-L") {
            if !dir.is_empty() {
                search_dirs.push(PathBuf::from(dir));
            }
        } else if arg == "-l" {
            if let Some(next) = out_args.get(i + 1) {
                if !next.starts_with(':') {
                    requested_libs.push(next.clone());
                }
                i += 2;
                continue;
            }
        } else if let Some(lib) = arg.strip_prefix("-l") {
            if !lib.is_empty() && !lib.starts_with(':') {
                requested_libs.push(lib.to_string());
            }
        }
        i += 1;
    }

    // Auto-generate any missing Windows import libraries (e.g. -lktmw32) from Zig's mingw-w64 .def files.
    let mut seen = HashSet::new();
    let mut used_cache = import_cache.is_dir();
    let zig = zig_path();
    for lib in requested_libs {
        let lower = lib.to_ascii_lowercase();
        if !seen.insert(lower) {
            continue;
        }
        if !lib_exists_in_dirs(&lib, &search_dirs) {
            if ensure_mingw_import_lib(&lib, &import_cache, &zig) {
                used_cache = true;
            }
        }
    }
    if used_cache {
        out_args.push("-L".into());
        out_args.push(import_cache.to_string_lossy().into_owned());
    }

    // Use a temporary response file when command-line length could approach Windows' 32 KiB limit.
    let total_len: usize = out_args.iter().map(|s| s.len() + 3).sum();
    let status = if total_len > 8000 {
        let rsp_path = env::temp_dir().join(format!("opendst_lld_{}.rsp", std::process::id()));
        let mut rsp = String::with_capacity(total_len);
        for arg in &out_args {
            rsp.push('"');
            for ch in arg.chars() {
                match ch {
                    '\\' => rsp.push_str("\\\\"),
                    '"' => rsp.push_str("\\\""),
                    c => rsp.push(c),
                }
            }
            rsp.push_str("\"\n");
        }
        fs::write(&rsp_path, rsp).expect("failed to write lld response file");
        let st = Command::new(&ld_lld)
            .arg(format!("@{}", rsp_path.to_string_lossy()))
            .status()
            .expect("failed to execute rustup ld.lld.exe");
        let _ = fs::remove_file(&rsp_path);
        st
    } else {
        Command::new(&ld_lld)
            .args(&out_args)
            .status()
            .expect("failed to execute rustup ld.lld.exe")
    };
    exit(status.code().unwrap_or(1));
}
