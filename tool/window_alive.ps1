# The window answers: starts a build out of sight (--offscreen: the real window, off-screen, no
# focus; no USB, no audio) and, for -Seconds, asks its window every 250 ms whether it still
# answers, while sending it what a pointer on the frame and a resize cause: hit tests on every
# edge, the bar and the window buttons, frame changes and new sizes (the window has no system
# title bar: GPUI answers WM_NCCALCSIZE and WM_NCHITTEST for it, the header's window-control areas
# as the caption and the OS's own buttons, so Windows 11's snap layouts open on maximize). Fails if
# an answer takes longer than 2 s, if the frame is not what the title bar needs (the caption and
# sizing styles kept, the client area up to the window's top, the edges, the bar and the buttons
# hit-tested as such), if the app ends by itself, or if it does not close on WM_CLOSE.
#
#   pwsh tool/window_alive.ps1 [-Exe "build\app\Striso Live\StrisoLive.exe"] [-Seconds 20]
# Exit status: 0 pass, 1 fail.
param([string]$Exe = 'build\app\Striso Live\StrisoLive.exe', [int]$Seconds = 20)
$ErrorActionPreference = 'Stop'
Add-Type @'
using System;
using System.Runtime.InteropServices;
public static class Alive {
  public delegate bool EnumProc(IntPtr h, IntPtr l);
  [StructLayout(LayoutKind.Sequential)] public struct RECT { public int L, T, R, B; }
  [StructLayout(LayoutKind.Sequential)] public struct POINT { public int X, Y; }
  [DllImport("user32.dll")] public static extern bool EnumWindows(EnumProc p, IntPtr l);
  [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr h, out uint pid);
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern IntPtr FindWindowExW(IntPtr p, IntPtr a, string cls, IntPtr t);
  [DllImport("user32.dll")] public static extern IntPtr SendMessageTimeoutW(IntPtr h, uint m, IntPtr w, IntPtr l, uint flags, uint ms, out IntPtr res);
  [DllImport("user32.dll")] public static extern bool PostMessageW(IntPtr h, uint m, IntPtr w, IntPtr l);
  [DllImport("user32.dll")] public static extern bool SetWindowPos(IntPtr h, IntPtr after, int x, int y, int cx, int cy, uint flags);
  [DllImport("user32.dll")] public static extern bool ShowWindow(IntPtr h, int cmd);
  [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out RECT r);
  [DllImport("user32.dll")] public static extern bool GetClientRect(IntPtr h, out RECT r);
  [DllImport("user32.dll")] public static extern bool ClientToScreen(IntPtr h, ref POINT p);
  [DllImport("user32.dll")] public static extern IntPtr GetWindowLongPtrW(IntPtr h, int i);
  [DllImport("user32.dll")] public static extern uint GetDpiForWindow(IntPtr h);
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] public static extern int GetClassNameW(IntPtr h, System.Text.StringBuilder s, int n);
  public static bool IsApp(IntPtr h) { var s = new System.Text.StringBuilder(64); GetClassNameW(h, s, 64); return s.ToString() == "GPUI::Window"; }
  public static IntPtr Find(uint pid) {
    IntPtr found = IntPtr.Zero;
    EnumWindows((h, l) => { uint p; GetWindowThreadProcessId(h, out p);
      if (p == pid && IsApp(h)) { found = h; return false; } return true; }, IntPtr.Zero);
    return found;
  }
  // The answer, or null after 2 s without one.
  public static long? Ask(IntPtr h, uint msg, IntPtr w, IntPtr l) {
    IntPtr res;
    return SendMessageTimeoutW(h, msg, w, l, 2 /* SMTO_ABORTIFHUNG */, 2000, out res) == IntPtr.Zero ? (long?)null : res.ToInt64();
  }
}
'@
$fails = [System.Collections.Generic.List[string]]::new()
function Fail([string]$what) { if ($fails.Count -lt 20) { $fails.Add($what) }; Write-Host "FAIL: $what" }
$env:STRISO_LIVE_HOME = Join-Path ([IO.Path]::GetTempPath()) "striso-live-alive-$PID"
$p = Start-Process -FilePath $Exe -ArgumentList '--offscreen', '--no-usb', '--no-audio' -PassThru
try {
  $h = [IntPtr]::Zero
  for ($i = 0; $i -lt 100 -and $h -eq [IntPtr]::Zero -and -not $p.HasExited; $i++) { Start-Sleep -Milliseconds 200; $h = [Alive]::Find([uint32]$p.Id) }
  if ($h -eq [IntPtr]::Zero) { throw 'no window within 20 s' }
  Start-Sleep -Seconds 2
  # out of sight but not minimized: a minimized window is not resized
  [void][Alive]::ShowWindow($h, 4)
  [void][Alive]::SetWindowPos($h, [IntPtr]::Zero, -32000, -32000, 0, 0, 0x0215)
  $scale = [Alive]::GetDpiForWindow($h) / 96.0
  function LParam([int]$x, [int]$y) { [IntPtr]::new((([long]($y -band 0xFFFF)) -shl 16) -bor ([long]($x -band 0xFFFF))) }
  # GPUI answers WM_NCHITTEST from its own hit test of the pointer's last place, made when it draws:
  # the pointer moves there first (WM_MOUSEMOVE, client coordinates), a frame passes, then the ask
  function Hit([int]$x, [int]$y) {
    $c0 = [Alive+POINT]::new(); [void][Alive]::ClientToScreen($h, [ref]$c0)
    for ($k = 0; $k -lt 3; $k++) { [void][Alive]::Ask($h, 0x200, [IntPtr]::Zero, (LParam ($x - $c0.X) ($y - $c0.Y))); Start-Sleep -Milliseconds 80 }
    [Alive]::Ask($h, 0x84, [IntPtr]::Zero, (LParam $x $y))
  }
  $end = (Get-Date).AddSeconds($Seconds); $n = 0; $framed = $false
  while ((Get-Date) -lt $end) {
    if ($p.HasExited) { Fail "the app ended by itself, exit code $($p.ExitCode)"; break }
    if ($null -eq [Alive]::Ask($h, 0, [IntPtr]::Zero, [IntPtr]::Zero)) { Fail "no answer from the window within 2 s (check $n)" }
    # a new size, then a frame change: WM_NCCALCSIZE, WM_SIZE, a new frame from the app
    $wide = [int]((1200 + 60 * ($n % 4)) * $scale); $tall = [int]((800 + 40 * ($n % 3)) * $scale)
    [void][Alive]::SetWindowPos($h, [IntPtr]::Zero, 0, 0, $wide, $tall, 0x0216)
    [void][Alive]::SetWindowPos($h, [IntPtr]::Zero, 0, 0, 0, 0, 0x0237)
    $r = [Alive+RECT]::new(); [void][Alive]::GetWindowRect($h, [ref]$r)
    $c = [Alive+RECT]::new(); [void][Alive]::GetClientRect($h, [ref]$c)
    $o = [Alive+POINT]::new(); [void][Alive]::ClientToScreen($h, [ref]$o)
    $bar = [int]($o.Y + 24 * $scale); $right = $o.X + $c.R; $midX = [int](($r.L + $r.R) / 2); $midY = [int](($r.T + $r.B) / 2)
    $hits = [ordered]@{
      'the top edge' = Hit $midX ($r.T + 1); 'the bar' = Hit ($o.X + [int](420 * $scale)) $bar
      'minimize' = Hit ($right - [int](115 * $scale)) $bar; 'maximize' = Hit ($right - [int](69 * $scale)) $bar; 'close' = Hit ($right - [int](23 * $scale)) $bar
      'the left edge' = Hit ($r.L + 2) $midY; 'the right edge' = Hit ($r.R - 3) $midY; 'the bottom edge' = Hit $midX ($r.B - 3); 'the content' = Hit $midX $midY
    }
    foreach ($k in $hits.Keys) { if ($null -eq $hits[$k]) { Fail "no answer to a hit test on $k within 2 s (check $n)" } }
    if (-not $framed -and $n -ge 4) {
      # once the app has drawn: the frame the title bar needs
      $framed = $true
      $style = [Alive]::GetWindowLongPtrW($h, -16).ToInt64()
      if (($style -band 0xC00000) -ne 0xC00000 -or -not ($style -band 0x40000) -or -not ($style -band 0x80000)) { Fail ('the window lost its caption, sizing or system-menu style: 0x{0:X}' -f $style) }
      # (GPUI keeps the frame's top pixel for the OS's border)
      if ($o.Y - $r.T -gt 1) { Fail "the client area starts $($o.Y - $r.T) px under the window's top: a system title bar is there" }
      # (the window's own width: a small screen caps the size asked for)
      if ($c.R -ne ($r.R - $r.L) - 2 * ($o.X - $r.L)) { Fail "the client area is $($c.R) px wide in a $($r.R - $r.L) px window" }
      # HTTOP, HTCAPTION, HTMINBUTTON, HTMAXBUTTON, HTCLOSE, HTLEFT, HTRIGHT, HTBOTTOM, HTCLIENT
      $want = [ordered]@{ 'the top edge' = 12; 'the bar' = 2; 'minimize' = 8; 'maximize' = 9; 'close' = 20; 'the left edge' = 10; 'the right edge' = 11; 'the bottom edge' = 15; 'the content' = 1 }
      foreach ($k in $want.Keys) { if ($hits[$k] -ne $want[$k]) { Fail "hit test on ${k}: $($hits[$k]), expected $($want[$k])" } }
      Write-Host "frame: window $($r.R - $r.L)x$($r.B - $r.T), client $($c.R)x$($c.B) from the top; hit tests $(($hits.Keys | ForEach-Object { "$_ $($hits[$_])" }) -join ', ')"
    }
    $n++
    Start-Sleep -Milliseconds 250
  }
  if (-not $p.HasExited) {
    Write-Host "answered $n rounds of checks in $Seconds s"
    [void][Alive]::PostMessageW($h, 0x10, [IntPtr]::Zero, [IntPtr]::Zero)
    if (-not $p.WaitForExit(20000)) { Fail 'did not close on WM_CLOSE within 20 s' }
    elseif ($p.ExitCode -ne 0) { Fail "closed with exit code $($p.ExitCode)" }
  }
} catch {
  Fail "$_"
} finally {
  if (-not $p.HasExited) { $p.Kill() }
}
if ($fails.Count) { Write-Host "window_alive: FAIL ($($fails.Count))"; exit 1 }
Write-Host 'window_alive: PASS'
exit 0
