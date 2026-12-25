$ErrorActionPreference = 'Stop'
$desktop = [Environment]::GetFolderPath('Desktop')
$shortcutPath = Join-Path $desktop 'OpenDST.lnk'
$targetDir = 'C:\Users\Administrator\.gemini\antigravity\scratch\opendst'
$targetBat = Join-Path $targetDir '启动OpenDST.bat'

$shell = New-Object -ComObject WScript.Shell
$sc = $shell.CreateShortcut($shortcutPath)
$sc.TargetPath = $targetBat
$sc.WorkingDirectory = $targetDir
$sc.Description = 'OpenDST v0.2 (Rust ECS + Vulkan Native Prototype)'
$sc.Save()

Write-Output "CREATED_SHORTCUT: $shortcutPath -> $targetBat"
