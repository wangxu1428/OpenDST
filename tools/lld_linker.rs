use std::env;
use std::path::PathBuf;
use std::process::{Command, exit};

fn rustlib_dir() -> PathBuf {
    let profile = env::var("USERPROFILE").expect("USERPROFILE not set");
    PathBuf::from(profile)
        .join(".rustup/toolchains/stable-x86_64-pc-windows-gnu/lib/rustlib/x86_64-pc-windows-gnu")
}

fn main() {
    let base = rustlib_dir();
    let ld_lld = base.join("bin/gcc-ld/ld.lld.exe");
    let sc_lib = base.join("lib/self-contained");

    let raw_args: Vec<String> = env::args().skip(1).collect();
    // Expand @response-file if rustc passed one
    let mut expanded = Vec::new();
    for a in raw_args {
        if let Some(rf) = a.strip_prefix('@') {
            if let Ok(text) = std::fs::read_to_string(rf) {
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
    out_args.push(base.join("lib").to_string_lossy().into_owned());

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

    let status = Command::new(&ld_lld)
        .args(&out_args)
        .status()
        .expect("failed to execute rustup ld.lld.exe");
    exit(status.code().unwrap_or(1));
}
