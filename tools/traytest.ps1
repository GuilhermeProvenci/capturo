# Developer check of the tray behaviour: starts Capturo, clicks the tray icon, closes the
# window (it should go to the tray), reopens it, then ends the process.
param([string]$Exe = "D:\capturo-build\target\debug\capturo.exe", [switch]$Hidden)
Add-Type @"
using System; using System.Runtime.InteropServices; using System.Text;
public static class W5 {
 [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern IntPtr FindWindow(string c, string t);
 [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
 [DllImport("user32.dll")] public static extern IntPtr SendMessage(IntPtr h, uint m, IntPtr w, IntPtr l);
 [DllImport("user32.dll")] public static extern bool PostMessage(IntPtr h, uint m, IntPtr w, IntPtr l);
 [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out RECT r);
 public struct RECT { public int L, T, R, B; }
}
"@
$args2 = @(); if ($Hidden) { $args2 = @("--tray") }
$p = if ($args2.Count) { Start-Process $Exe -ArgumentList $args2 -PassThru } else { Start-Process $Exe -PassThru }
$th = [IntPtr]::Zero; $main = [IntPtr]::Zero
for ($i = 0; $i -lt 40 -and ($th -eq [IntPtr]::Zero -or $main -eq [IntPtr]::Zero); $i++) {
  Start-Sleep -Milliseconds 250
  $th = [W5]::FindWindow("CapturoTrayWindow", [NullString]::Value); $main = [W5]::FindWindow([NullString]::Value, "Capturo")
}
function State($label) { $r = New-Object W5+RECT; [W5]::GetWindowRect($main, [ref]$r) | Out-Null; "$label visible=$([W5]::IsWindowVisible($main)) pos=$($r.L),$($r.T) alive=$(!$p.HasExited)" }
"tray=$th main=$main"
State "start:"
[W5]::SendMessage($th, 0x8001, [IntPtr]1, [IntPtr]0x0202) | Out-Null; Start-Sleep -Seconds 2
State "tray click:"
[W5]::PostMessage($main, 0x0010, [IntPtr]0, [IntPtr]0) | Out-Null; Start-Sleep -Seconds 2
State "close:"
[W5]::SendMessage($th, 0x8001, [IntPtr]1, [IntPtr]0x0202) | Out-Null; Start-Sleep -Seconds 2
State "tray click:"
[W5]::PostMessage($main, 0x0010, [IntPtr]0, [IntPtr]0) | Out-Null; Start-Sleep -Seconds 2
State "close again:"
Stop-Process -Id $p.Id -Force
