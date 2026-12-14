param([string]$Out, [int]$MoveX = -1, [int]$MoveY = -1, [switch]$Ctrl, [switch]$Click, [string]$Type = "", [int]$NoFocus = 0, [int]$Wheel = 0, [int]$ProcId = 0)
Add-Type -AssemblyName System.Drawing
Add-Type -AssemblyName System.Windows.Forms
Add-Type @"
using System; using System.Runtime.InteropServices;
public class W {
  [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr h);
  [DllImport("user32.dll")] public static extern bool ShowWindow(IntPtr h, int c);
  [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out RECT r);
  [DllImport("user32.dll")] public static extern bool SetCursorPos(int x, int y);
  [DllImport("user32.dll")] public static extern void mouse_event(int f, int x, int y, int d, int e);
  [DllImport("user32.dll")] public static extern void keybd_event(byte k, byte s, int f, int e);
  public struct RECT { public int L, T, R, B; }
}
"@
if ($ProcId -gt 0) { $p = Get-Process -Id $ProcId } else { $p = Get-Process viewer_rs | Select-Object -First 1 }
$h = $p.MainWindowHandle
[W]::ShowWindow($h, 3) | Out-Null
[W]::SetForegroundWindow($h) | Out-Null
Start-Sleep -Milliseconds 400
$r = New-Object W+RECT
[W]::GetWindowRect($h, [ref]$r) | Out-Null
if ($MoveX -ge 0) {
  [W]::SetCursorPos($r.L + $MoveX, $r.T + $MoveY) | Out-Null
  Start-Sleep -Milliseconds 150
  [W]::SetCursorPos($r.L + $MoveX + 1, $r.T + $MoveY) | Out-Null
  if ($Ctrl) { [W]::keybd_event(0x11, 0, 0, 0) }
  Start-Sleep -Milliseconds 1200
  # mouse wheel at the cursor: positive = zoom in / scroll up, in notches
  if ($Wheel -ne 0) { for ($k = 0; $k -lt [Math]::Abs($Wheel); $k++) { [W]::mouse_event(0x0800, 0, 0, 120 * [Math]::Sign($Wheel), 0); Start-Sleep -Milliseconds 40 }; Start-Sleep -Milliseconds 500 }
  if ($Click) { [W]::mouse_event(2, 0, 0, 0, 0); Start-Sleep -Milliseconds 60; [W]::mouse_event(4, 0, 0, 0, 0); Start-Sleep -Milliseconds 900 }
}
if ($Type -ne "") {
  # one key at a time, like real typing; {..} groups are sent whole
  foreach ($m in [regex]::Matches($Type, '\{[^}]+\}|.')) { [System.Windows.Forms.SendKeys]::SendWait($m.Value); Start-Sleep -Milliseconds 90 }
  Start-Sleep -Milliseconds 700
}
$w = $r.R - $r.L; $hh = $r.B - $r.T
$bmp = New-Object System.Drawing.Bitmap $w, $hh
$g = [System.Drawing.Graphics]::FromImage($bmp)
$g.CopyFromScreen($r.L, $r.T, 0, 0, $bmp.Size)
$bmp.Save($Out)
if ($Ctrl) { [W]::keybd_event(0x11, 0, 2, 0) }
"$($r.L),$($r.T) $w x $hh"
