$ErrorActionPreference = "Stop"
$repoRoot = (Resolve-Path "$PSScriptRoot\..").Path
$cargoBin = Join-Path $env:USERPROFILE ".cargo\bin"
$toolsBin = Join-Path $repoRoot "tools\bin"
if (-not (Test-Path $toolsBin)) { New-Item -ItemType Directory -Force -Path $toolsBin | Out-Null }

$zigCcExe     = Join-Path $repoRoot "tools\zig_cc.exe"
$zigArExe     = Join-Path $repoRoot "tools\zig_ar.exe"
$dlltoolExe   = Join-Path $toolsBin "dlltool.exe"
$lldLinkerExe = Join-Path $toolsBin "lld_linker.exe"

if (-not (Test-Path $zigCcExe)) {
    & (Join-Path $cargoBin "rustc.exe") -O (Join-Path $repoRoot "tools\zig_cc.rs") -o $zigCcExe
    if ($LASTEXITCODE -ne 0) { throw "Failed to compile zig_cc.exe" }
}
if (-not (Test-Path $zigArExe)) {
    & (Join-Path $cargoBin "rustc.exe") -O (Join-Path $repoRoot "tools\zig_ar.rs") -o $zigArExe
    if ($LASTEXITCODE -ne 0) { throw "Failed to compile zig_ar.exe" }
}
if (-not (Test-Path $dlltoolExe)) {
    & (Join-Path $cargoBin "rustc.exe") -O (Join-Path $repoRoot "tools\dlltool.rs") -o $dlltoolExe
    if ($LASTEXITCODE -ne 0) { throw "Failed to compile dlltool.exe" }
}
if (-not (Test-Path $lldLinkerExe)) {
    & (Join-Path $cargoBin "rustc.exe") -O (Join-Path $repoRoot "tools\lld_linker.rs") -o $lldLinkerExe
    if ($LASTEXITCODE -ne 0) { throw "Failed to compile lld_linker.exe" }
}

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
