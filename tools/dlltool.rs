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
    cmd.arg("dlltool");
    for arg in env::args().skip(1) {
        cmd.arg(arg);
    }
    let status = cmd.status().expect("failed to execute zig dlltool");
    exit(status.code().unwrap_or(1));
}
