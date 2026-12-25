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
    let status = Command::new(zig_path())
        .arg("ar")
        .args(env::args().skip(1))
        .status()
        .expect("failed to execute zig ar");
    exit(status.code().unwrap_or(1));
}
