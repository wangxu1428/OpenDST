$ErrorActionPreference = "Stop"
$repoRoot = (Resolve-Path "$PSScriptRoot\..").Path
$cargoBin = Join-Path $env:USERPROFILE ".cargo\bin"
$toolsBin = Join-Path $repoRoot "tools\bin"
if (-not (Test-Path $toolsBin)) { New-Item -ItemType Directory -Force -Path $toolsBin | Out-Null }

$zigCcExe     = Join-Path $repoRoot "tools\zig_cc.exe"
$zigArExe     = Join-Path $repoRoot "tools\zig_ar.exe"
$dlltoolExe   = Join-Path $toolsBin "dlltool.exe"
$lldLinkerExe = Join-Path $toolsBin "lld_linker.exe"
$arExe        = Join-Path $toolsBin "ar.exe"
$stripExe     = Join-Path $toolsBin "strip.exe"
$makeExe      = Join-Path $toolsBin "make.exe"

function Ensure-ToolExe($src, $exe) {
    $needsBuild = -not (Test-Path $exe)
    if (-not $needsBuild) {
        $needsBuild = (Get-Item $src).LastWriteTimeUtc -gt (Get-Item $exe).LastWriteTimeUtc
    }
    if ($needsBuild) {
        & (Join-Path $cargoBin "rustc.exe") -O $src -o $exe
        if ($LASTEXITCODE -ne 0) { throw "Failed to compile $exe" }
    }
}

function Ensure-InlineToolExe($srcPath, $code, $exe) {
    $utf8NoBom = [System.Text.UTF8Encoding]::new($false)
    $existing = if (Test-Path $srcPath) { [System.IO.File]::ReadAllText($srcPath, $utf8NoBom) } else { $null }
    if ($existing -ne $code) {
        [System.IO.File]::WriteAllText($srcPath, $code, $utf8NoBom)
    }
    Ensure-ToolExe $srcPath $exe
}

Ensure-ToolExe (Join-Path $repoRoot "tools\zig_cc.rs")     $zigCcExe
Ensure-ToolExe (Join-Path $repoRoot "tools\zig_ar.rs")     $zigArExe
Ensure-ToolExe (Join-Path $repoRoot "tools\dlltool.rs")    $dlltoolExe
Ensure-ToolExe (Join-Path $repoRoot "tools\lld_linker.rs") $lldLinkerExe
Ensure-ToolExe (Join-Path $repoRoot "tools\zig_ar.rs")     $arExe

$stripShimSrc = @'
fn main() {}
'@
Ensure-InlineToolExe (Join-Path $toolsBin "strip_shim.rs") $stripShimSrc $stripExe

$luajitMakeSrc = @'
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, exit};

fn run(cmd: &mut Command, label: &str) {
    let status = cmd.status().unwrap_or_else(|e| {
        eprintln!("luajit-make: failed to spawn {label}: {e}");
        exit(1);
    });
    if !status.success() {
        eprintln!("luajit-make: {label} failed with status {:?}", status.code());
        exit(status.code().unwrap_or(1));
    }
}

fn resolve_tool(env_key: &str, sibling_name: &str, fallback_parent_name: &str) -> PathBuf {
    if let Ok(val) = env::var(env_key) {
        let trimmed = val.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed);
        }
    }
    if let Ok(exe) = env::current_exe() {
        if let Some(bin_dir) = exe.parent() {
            let cand = bin_dir.join(sibling_name);
            if cand.is_file() {
                return cand;
            }
            if let Some(tools_dir) = bin_dir.parent() {
                let cand2 = tools_dir.join(fallback_parent_name);
                if cand2.is_file() {
                    return cand2;
                }
            }
        }
    }
    PathBuf::from(sibling_name)
}

fn main() {
    if !Path::new("lj_arch.h").is_file() || !Path::new("vm_x64.dasc").is_file() {
        eprintln!("luajit-make: unsupported directory (expected LuaJIT src/ with lj_arch.h and vm_x64.dasc)");
        exit(2);
    }

    let cc = resolve_tool("CC", "zig_cc.exe", "zig_cc.exe");
    let ar = resolve_tool("AR", "ar.exe", "zig_ar.exe");

    let mut extra_cflags: Vec<String> = Vec::new();
    if let Ok(xc) = env::var("XCFLAGS") {
        for tok in xc.split_whitespace() {
            if tok != "-fPIC" && tok != "-fpic" {
                extra_cflags.push(tok.to_string());
            }
        }
    }

    // 1. Build host/minilua.exe
    let mut c1 = Command::new(&cc);
    c1.args(["-O2", "-I.", "host/minilua.c", "-o", "host/minilua.exe", "-lm"]);
    run(&mut c1, "build minilua");

    // 2. Generate host/buildvm_arch.h via DynASM (Windows x64 GC64)
    let mut c2 = Command::new("host/minilua.exe");
    c2.args([
        "../dynasm/dynasm.lua",
        "-LN",
        "-D", "ENDIAN_LE",
        "-D", "P64",
        "-D", "JIT",
        "-D", "FFI",
        "-D", "FPU",
        "-D", "HFABI",
        "-D", "WIN",
        "-o", "host/buildvm_arch.h",
        "vm_x64.dasc",
    ]);
    run(&mut c2, "dynasm buildvm_arch.h");

    // 3. Generate luajit.h from ../.relver + host/genversion.lua
    if Path::new("../.relver").is_file() {
        fs::copy("../.relver", "luajit_relver.txt").expect("copy ../.relver");
    } else if !Path::new("luajit_relver.txt").is_file() {
        fs::write("luajit_relver.txt", "0\n").expect("write fallback luajit_relver.txt");
    }
    let mut c3 = Command::new("host/minilua.exe");
    c3.arg("host/genversion.lua");
    run(&mut c3, "genversion luajit.h");

    // 4. Build host/buildvm.exe
    let mut c4 = Command::new(&cc);
    c4.args([
        "-O2",
        "-I.",
        "-I../dynasm",
        "-DLUAJIT_TARGET=LUAJIT_ARCH_x64",
        "-DLJ_ARCH_HASFPU=1",
        "-DLJ_ABI_SOFTFP=0",
        "host/buildvm.c",
        "host/buildvm_asm.c",
        "host/buildvm_peobj.c",
        "host/buildvm_lib.c",
        "host/buildvm_fold.c",
        "-o", "host/buildvm.exe",
    ]);
    c4.args(&extra_cflags);
    run(&mut c4, "build buildvm");

    // 5. Generate lj_vm.o and generated headers via buildvm
    let ljlib_c = [
        "lib_base.c", "lib_math.c", "lib_bit.c", "lib_string.c", "lib_table.c",
        "lib_io.c", "lib_os.c", "lib_package.c", "lib_debug.c", "lib_jit.c",
        "lib_ffi.c", "lib_buffer.c",
    ];
    let mut c5_vm = Command::new("host/buildvm.exe");
    c5_vm.args(["-m", "peobj", "-o", "lj_vm.o"]);
    run(&mut c5_vm, "buildvm peobj");

    for (mode, out) in [
        ("bcdef", "lj_bcdef.h"),
        ("ffdef", "lj_ffdef.h"),
        ("libdef", "lj_libdef.h"),
        ("recdef", "lj_recdef.h"),
        ("vmdef", "jit/vmdef.lua"),
    ] {
        let mut cmd = Command::new("host/buildvm.exe");
        cmd.args(["-m", mode, "-o", out]).args(&ljlib_c);
        run(&mut cmd, mode);
    }
    let mut c5_fold = Command::new("host/buildvm.exe");
    c5_fold.args(["-m", "folddef", "-o", "lj_folddef.h", "lj_opt_fold.c"]);
    run(&mut c5_fold, "buildvm folddef");

    // 6. Compile amalgamated LuaJIT core + standard libs
    let mut c6 = Command::new(&cc);
    c6.args([
        "-O2",
        "-fomit-frame-pointer",
        "-I.",
        "-D_FILE_OFFSET_BITS=64",
        "-D_LARGEFILE_SOURCE",
        "-U_FORTIFY_SOURCE",
        "-DLUAJIT_TARGET=LUAJIT_ARCH_x64",
        "-DLJ_ARCH_HASFPU=1",
        "-DLJ_ABI_SOFTFP=0",
        "-Dfseeko64=_fseeki64",
        "-Dftello64=_ftelli64",
        "-c",
        "-o", "ljamalg.o",
        "ljamalg.c",
    ]);
    c6.args(&extra_cflags);
    run(&mut c6, "compile ljamalg.c");

    // 7. Archive libluajit.a
    let _ = fs::remove_file("libluajit.a");
    let mut c7 = Command::new(&ar);
    c7.args(["rcus", "libluajit.a", "lj_vm.o", "ljamalg.o"]);
    run(&mut c7, "archive libluajit.a");
}
'@
Ensure-InlineToolExe (Join-Path $toolsBin "luajit_make.rs") $luajitMakeSrc $makeExe

$env:PATH = "$toolsBin;$cargoBin;$env:PATH"
if (-not $env:HTTP_PROXY)  { $env:HTTP_PROXY  = "http://127.0.0.1:7897" }
if (-not $env:HTTPS_PROXY) { $env:HTTPS_PROXY = "http://127.0.0.1:7897" }
$env:CARGO_HTTP_PROXY = $env:HTTPS_PROXY
$env:CARGO_HTTP_CHECK_REVOKE = "false"
$env:CARGO_HTTP_MULTIPLEXING = "false"
$env:CARGO_HTTP_TIMEOUT = "60"

$env:CC_x86_64_pc_windows_gnu = $zigCcExe
$env:AR_x86_64_pc_windows_gnu = $zigArExe
$env:CC = $zigCcExe
$env:AR = $zigArExe
$env:CARGO_TARGET_X86_64_PC_WINDOWS_GNU_LINKER = $lldLinkerExe

if (-not $env:ZIG_GLOBAL_CACHE_DIR) {
    $env:ZIG_GLOBAL_CACHE_DIR = Join-Path $repoRoot "target\zig-global-cache"
    $env:ZIG_LOCAL_CACHE_DIR  = Join-Path $repoRoot "target\zig-local-cache"
}

$cargoArgs = $args
Push-Location $repoRoot
try {
    & (Join-Path $cargoBin "cargo.exe") @cargoArgs
    exit $LASTEXITCODE
} finally {
    Pop-Location
}
