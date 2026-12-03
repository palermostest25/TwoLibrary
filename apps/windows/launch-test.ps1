# Launch the installed TwoLibrary.exe with a real OneLibrary sample stick
# mapped to a drive letter, check that it stays up with a window, and print a
# window screenshot as base64 between TL-SHOT markers.
param([string]$Exe = "$env:LOCALAPPDATA\Programs\TwoLibrary\TwoLibrary.exe")
$ErrorActionPreference = "Stop"
$work = Join-Path $env:RUNNER_TEMP "tl-launch"
New-Item -ItemType Directory -Force -Path $work | Out-Null
git clone -q --depth 1 https://github.com/v1vendi/onelibrary "$work\onelibrary"
$stick = Join-Path $work "DJSTICK"
New-Item -ItemType Directory -Force -Path $stick | Out-Null
Copy-Item -Recurse "$work\onelibrary\viewer\sample\Contents", "$work\onelibrary\viewer\sample\PIONEER" $stick
subst T: $stick
$env:TWOLIBRARY_HOME = Join-Path $work "data"
Add-Type -AssemblyName System.Drawing
Add-Type @"
using System; using System.Runtime.InteropServices;
public static class W { [StructLayout(LayoutKind.Sequential)] public struct R { public int L, T, Ri, B; }
  [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out R r);
  [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr h); }
"@
# Small demo rekordbox and djay libraries so the Sync page has content.
$cli = Join-Path (Split-Path $Exe) "twolibrary-cli.exe"
if (Test-Path $cli) { & $cli --data-dir $env:TWOLIBRARY_HOME demo (Join-Path $work "demo") }
foreach ($pane in @("usb", "sync")) {
  $env:TWOLIBRARY_START_PANE = $pane
  $p = Start-Process -FilePath $Exe -PassThru
  Start-Sleep -Seconds 30
  $p.Refresh()
  if ($p.HasExited) {
    Write-Host "::error::TwoLibrary exited with code $($p.ExitCode) ($pane)"
    $log = Join-Path $env:TWOLIBRARY_HOME "logs\app-errors.log"
    if (Test-Path $log) { Write-Host "---- app-errors.log ----"; Get-Content $log }
    Get-WinEvent -LogName Application -MaxEvents 30 | Where-Object { $_.Message -match 'TwoLibrary' } | Format-List TimeCreated, Message
    subst T: /d
    exit 1
  }
  $h = $p.MainWindowHandle
  Write-Host "TwoLibrary pid $($p.Id) ($pane), main window handle $h"
  if ($h -ne 0) {
    [W]::SetForegroundWindow($h) | Out-Null
    Start-Sleep -Seconds 2
    $r = New-Object W+R
    [W]::GetWindowRect($h, [ref]$r) | Out-Null
    $w = $r.Ri - $r.L; $ht = $r.B - $r.T
    if ($w -gt 0 -and $ht -gt 0) {
      $bmp = New-Object System.Drawing.Bitmap $w, $ht
      $g = [System.Drawing.Graphics]::FromImage($bmp)
      $g.CopyFromScreen($r.L, $r.T, 0, 0, $bmp.Size)
      $png = Join-Path $work "window-$pane.png"
      $bmp.Save($png, [System.Drawing.Imaging.ImageFormat]::Png)
      Write-Host "TL-SHOT-BEGIN $pane"
      $b64 = [Convert]::ToBase64String([IO.File]::ReadAllBytes($png))
      for ($i = 0; $i -lt $b64.Length; $i += 76) { Write-Host $b64.Substring($i, [Math]::Min(76, $b64.Length - $i)) }
      Write-Host "TL-SHOT-END"
    }
  }
  Stop-Process -Id $p.Id -Force
  Start-Sleep -Seconds 2
  if ($h -eq 0) { subst T: /d; Write-Host "::error::TwoLibrary is running but has no main window"; exit 1 }
}
subst T: /d
Write-Host "launch test passed"
