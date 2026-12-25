use std::env;
use std::fs;
use std::process::{exit, Command};

fn zig_path() -> String {
    if let Ok(p) = env::var("ZIG_EXE") {
        if !p.is_empty() {
            return p;
        }
    }
    "D:\\\u{73AF}\u{5883}\\C++ \u{7F16}\u{8BD1}\u{5668}\\ziglang\\zig.exe".to_string()
}

fn expand_args(args: impl Iterator<Item = String>) -> Vec<String> {
    let mut out = Vec::new();
    for arg in args {
        if let Some(rsp_path) = arg.strip_prefix('@') {
            if let Ok(contents) = fs::read_to_string(rsp_path) {
                for line in contents.lines() {
                    let trimmed = line.trim();
                    if trimmed.is_empty() {
                        continue;
                    }
                    let unquoted = trimmed
                        .strip_prefix('"')
                        .and_then(|s| s.strip_suffix('"'))
                        .unwrap_or(trimmed);
                    out.push(unquoted.to_string());
                }
                continue;
            }
        }
        out.push(arg);
    }
    out
}

fn is_rustc_link_step(args: &[String]) -> bool {
    args.iter().any(|a| a == "-nostartfiles" || a == "-nodefaultlibs")
}

fn main() {
    let args = expand_args(env::args().skip(1));
    let mut cmd = Command::new(zig_path());

    if is_rustc_link_step(&args) {
        // Invoke zig's bundled lld directly so rustc's self-contained musl CRT
        // objects (rcrt1.o, crti.o, crtbeginS.o, crtendS.o, crtn.o) are linked
        // cleanly without zig cc injecting a duplicate crt1.o.
        cmd.arg("ld.lld");
        let mut skip_next = false;
        for arg in args {
            if skip_next {
                skip_next = false;
                continue;
            }
            if arg == "--target" || arg == "-target" {
                skip_next = true;
                continue;
            }
            if arg.starts_with("--target=") || arg.starts_with("-target=") {
                continue;
            }
            if arg == "-m64"
                || arg == "-nostartfiles"
                || arg == "-nodefaultlibs"
                || arg == "-nostdlib"
            {
                continue;
            }
            if arg == "-static-pie" {
                cmd.args(["-static", "-pie", "--no-dynamic-linker", "-z", "text", "-Bsymbolic"]);
                continue;
            }
            if let Some(wl) = arg.strip_prefix("-Wl,") {
                for part in wl.split(',') {
                    if !part.is_empty() {
                        cmd.arg(part);
                    }
                }
                continue;
            }
            cmd.arg(arg);
        }
    } else {
        cmd.arg("cc").arg("-target").arg("x86_64-linux-musl");
        let mut skip_next = false;
        for arg in args {
            if skip_next {
                skip_next = false;
                continue;
            }
            if arg == "--target" || arg == "-target" {
                skip_next = true;
                continue;
            }
            if arg.starts_with("--target=") || arg.starts_with("-target=") {
                continue;
            }
            cmd.arg(arg);
        }
    }

    let status = cmd
        .status()
        .expect("failed to execute zig toolchain for x86_64-linux-musl");
    exit(status.code().unwrap_or(1));
}
