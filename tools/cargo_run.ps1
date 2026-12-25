$ErrorActionPreference = "Stop"
$repoRoot = (Resolve-Path "$PSScriptRoot\..").Path
$cargoBin = Join-Path $env:USERPROFILE ".cargo\bin"
$toolsBin = Join-Path $repoRoot "tools\bin"
if (-not (Test-Path $toolsBin)) { New-Item -ItemType Directory -Force -Path $toolsBin | Out-Null }

$zigCcExe      = Join-Path $repoRoot "tools\zig_cc.exe"
$zigCcLinuxExe = Join-Path $repoRoot "tools\zig_cc_linux.exe"
$zigArExe      = Join-Path $repoRoot "tools\zig_ar.exe"
$dlltoolExe    = Join-Path $toolsBin "dlltool.exe"
$lldLinkerExe  = Join-Path $toolsBin "lld_linker.exe"
$arExe         = Join-Path $toolsBin "ar.exe"
$stripExe      = Join-Path $toolsBin "strip.exe"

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

Ensure-ToolExe (Join-Path $repoRoot "tools\zig_cc.rs")       $zigCcExe
Ensure-ToolExe (Join-Path $repoRoot "tools\zig_cc_linux.rs") $zigCcLinuxExe
Ensure-ToolExe (Join-Path $repoRoot "tools\zig_ar.rs")       $zigArExe
Ensure-ToolExe (Join-Path $repoRoot "tools\dlltool.rs")      $dlltoolExe
Ensure-ToolExe (Join-Path $repoRoot "tools\lld_linker.rs")   $lldLinkerExe
Ensure-ToolExe (Join-Path $repoRoot "tools\zig_ar.rs")       $arExe

$stripShimSrc = @'
fn main() {}
'@
Ensure-InlineToolExe (Join-Path $toolsBin "strip_shim.rs") $stripShimSrc $stripExe

$env:PATH = "$toolsBin;$cargoBin;$env:PATH"
if (-not $env:HTTP_PROXY)  { $env:HTTP_PROXY  = "http://127.0.0.1:7897" }
if (-not $env:HTTPS_PROXY) { $env:HTTPS_PROXY = "http://127.0.0.1:7897" }
$env:CARGO_HTTP_PROXY = $env:HTTPS_PROXY
$env:CARGO_HTTP_CHECK_REVOKE = "false"
$env:CARGO_HTTP_MULTIPLEXING = "false"
$env:CARGO_HTTP_TIMEOUT = "60"

# Windows GNU target toolchain
$env:CC_x86_64_pc_windows_gnu = $zigCcExe
$env:AR_x86_64_pc_windows_gnu = $zigArExe
$env:CC = $zigCcExe
$env:AR = $zigArExe
$env:CARGO_TARGET_X86_64_PC_WINDOWS_GNU_LINKER = $lldLinkerExe

# Linux musl static cross-compilation toolchain
$env:CC_x86_64_unknown_linux_musl = $zigCcLinuxExe
$env:AR_x86_64_unknown_linux_musl = $zigArExe
$env:CARGO_TARGET_X86_64_UNKNOWN_LINUX_MUSL_LINKER = $zigCcLinuxExe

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
