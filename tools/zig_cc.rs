use std::env;
use std::process::{Command, exit};

fn zig_path() -> String {
    if let Ok(p) = env::var("ZIG_EXE") {
        if !p.is_empty() {
            return p;
        }
    }
    "D:\\\u{73AF}\u{5883}\\C++ \u{7F16}\u{8BD1}\u{5668}\\ziglang\\zig.exe".to_string()
}

fn main() {
    let mut cmd = Command::new(zig_path());
    cmd.arg("cc").arg("-target").arg("x86_64-windows-gnu");
    let mut skip_next = false;
    for arg in env::args().skip(1) {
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
    let status = cmd.status().expect("failed to execute zig cc");
    exit(status.code().unwrap_or(1));
}
