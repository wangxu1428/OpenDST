$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName System.Windows.Forms
Add-Type -AssemblyName System.Drawing
Add-Type @"
using System;
using System.Text;
using System.Runtime.InteropServices;
public struct RECT { public int Left; public int Top; public int Right; public int Bottom; }
public static class Win32Find {
    public delegate bool EnumWindowsProc(IntPtr hWnd, IntPtr lParam);
    [DllImport("user32.dll")] public static extern bool EnumWindows(EnumWindowsProc lpEnumFunc, IntPtr lParam);
    [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr hWnd, out uint lpdwProcessId);
    [DllImport("user32.dll")] public static extern int GetWindowText(IntPtr hWnd, StringBuilder lpString, int nMaxCount);
    [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr hWnd);
    [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr hWnd, out RECT lpRect);
    [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr hWnd);
    [DllImport("user32.dll")] public static extern bool PostMessage(IntPtr hWnd, uint Msg, IntPtr wParam, IntPtr lParam);
    public static IntPtr FindByPidAndPrefix(uint pid, string prefix, out string foundTitle) {
        IntPtr found = IntPtr.Zero;
        string titleOut = "";
        EnumWindows((hWnd, lParam) => {
            if (!IsWindowVisible(hWnd)) return true;
            uint wp = 0;
            GetWindowThreadProcessId(hWnd, out wp);
            if (wp != pid) return true;
            var sb = new StringBuilder(512);
            GetWindowText(hWnd, sb, sb.Capacity);
            string t = sb.ToString();
            if (t.StartsWith(prefix)) {
                found = hWnd;
                titleOut = t;
                return false;
            }
            return true;
        }, IntPtr.Zero);
        foundTitle = titleOut;
        return found;
    }
}
"@

$workDir = 'C:\Users\Administrator\.gemini\antigravity\scratch\opendst'
$exe = Join-Path $workDir 'target\release\opendst-viewer.exe'
$outPng = Join-Path $workDir 'docs\screenshots\09_live_foreground_window.png'
$stderrLog = Join-Path $workDir 'docs\screenshots\live_window_stderr.log'
$stdoutLog = Join-Path $workDir 'docs\screenshots\live_window_stdout.log'

$p = Start-Process -FilePath $exe -ArgumentList '--play', '--new-world', '--vsync' -WorkingDirectory $workDir -RedirectStandardError $stderrLog -RedirectStandardOutput $stdoutLog -WindowStyle Normal -PassThru

$hwnd = [IntPtr]::Zero
$title = ''
for ($i = 0; $i -lt 80; $i++) {
    Start-Sleep -Milliseconds 250
    $p.Refresh()
    if ($p.HasExited) {
        Write-Output "EARLY_EXIT: code=$($p.ExitCode)"
        if (Test-Path $stderrLog) { Get-Content $stderrLog }
        exit 1
    }
    $t = ''
    $h = [Win32Find]::FindByPidAndPrefix([uint32]$p.Id, 'OpenDST', [ref]$t)
    if ($h -ne [IntPtr]::Zero) {
        $hwnd = $h
        $title = $t
        break
    }
}

if ($hwnd -eq [IntPtr]::Zero) {
    Write-Output "NO_OPENDST_WINDOW_AFTER_20S"
    Stop-Process -Id $p.Id -Force -ErrorAction SilentlyContinue
    if (Test-Path $stderrLog) { Get-Content $stderrLog }
    exit 2
}

[Win32Find]::SetForegroundWindow($hwnd) | Out-Null
Start-Sleep -Milliseconds 2000
$p.Refresh()
$responding = $p.Responding

$rect = New-Object RECT
[Win32Find]::GetWindowRect($hwnd, [ref]$rect) | Out-Null
$w = [Math]::Max(1, $rect.Right - $rect.Left)
$h = [Math]::Max(1, $rect.Bottom - $rect.Top)

$bmp = New-Object System.Drawing.Bitmap($w, $h)
$gfx = [System.Drawing.Graphics]::FromImage($bmp)
$gfx.CopyFromScreen($rect.Left, $rect.Top, 0, 0, (New-Object System.Drawing.Size($w, $h)))
$bmp.Save($outPng, [System.Drawing.Imaging.ImageFormat]::Png)
$gfx.Dispose()
$bmp.Dispose()

# WM_CLOSE = 0x0010
[Win32Find]::PostMessage($hwnd, 0x0010, [IntPtr]::Zero, [IntPtr]::Zero) | Out-Null
if (-not $p.WaitForExit(3000)) {
    Stop-Process -Id $p.Id -Force -ErrorAction SilentlyContinue
}

Write-Output "WINDOW_OK: title=$title | rect=${w}x${h} | responding=$responding | exitCode=$($p.ExitCode) | png=$outPng"
if (Test-Path $stderrLog) {
    Write-Output "--- STDERR ---"
    Get-Content $stderrLog
}
