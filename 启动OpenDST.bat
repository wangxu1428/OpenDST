@echo off
chcp 65001 >nul
cd /d "%~dp0"
if exist "target\release\opendst-viewer.exe" (
    "target\release\opendst-viewer.exe" --play --new-world %*
) else (
    echo [OpenDST] 未找到 release 可执行文件，请先运行 tools\cargo_run.ps1 build -p opendst-viewer --release
    pause
)
