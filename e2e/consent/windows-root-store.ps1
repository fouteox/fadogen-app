# Answers Yes to the Security Warning Windows shows when a certificate
# authority is added to the Root store of the current user, the consent a user
# gives when Fadogen trusts its local authority. The end-to-end workflow runs
# it in the background, once for its preflight and once for the suite, and
# stops it when that step ends. Everything it sees goes to standard output,
# which the workflow keeps.
#
# It answers only what the suite asks for: a Security Warning raised by one of
# the processes named in -Processes, whose text names an authority starting
# with "Fadogen". Any other dialog is described and left alone.
#
# The dialog is found through Win32 rather than UI Automation: when the app
# adds its authority, the dialog is owned by the app's window, and UI
# Automation lists an owned window under its owner, never under the desktop.
# EnumWindows lists every top-level window, owned or not. Its buttons are
# panes that offer no Invoke pattern, so the Yes button window is pressed
# through BM_CLICK.
#
# A heartbeat every 30 seconds, and the visible top-level windows each time
# they change, say whether the watcher still ran and what was on screen when
# a step waited; each Security Warning met is captured to -Captures.
param(
  [Parameter(Mandatory)][string[]]$Processes,
  [Parameter(Mandatory)][string]$Captures
)

Add-Type @'
using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;
using System.Text;
public static class Dialog {
  delegate bool EnumProc(IntPtr hwnd, IntPtr lParam);
  [DllImport("user32.dll")] static extern bool EnumWindows(EnumProc proc, IntPtr lParam);
  [DllImport("user32.dll")] static extern bool EnumChildWindows(IntPtr parent, EnumProc proc, IntPtr lParam);
  [DllImport("user32.dll")] static extern bool IsWindowVisible(IntPtr hwnd);
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetClassName(IntPtr hwnd, StringBuilder name, int max);
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetWindowText(IntPtr hwnd, StringBuilder text, int max);
  [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr hwnd, out uint process);
  [DllImport("user32.dll")] public static extern IntPtr SendMessage(IntPtr hwnd, uint msg, IntPtr w, IntPtr l);
  public static string Class(IntPtr hwnd) { var name = new StringBuilder(256); GetClassName(hwnd, name, 256); return name.ToString(); }
  public static string Text(IntPtr hwnd) { var text = new StringBuilder(2048); GetWindowText(hwnd, text, 2048); return text.ToString(); }
  public static List<IntPtr> Visible() {
    var found = new List<IntPtr>();
    EnumWindows((hwnd, _) => {
      if (IsWindowVisible(hwnd)) found.Add(hwnd);
      return true;
    }, IntPtr.Zero);
    return found;
  }
  public static List<IntPtr> Children(IntPtr parent) {
    var found = new List<IntPtr>();
    EnumChildWindows(parent, (hwnd, _) => { found.Add(hwnd); return true; }, IntPtr.Zero);
    return found;
  }
}
'@

$capture = Join-Path $PSScriptRoot '..\capture-desktop.ps1'
New-Item -ItemType Directory -Force $Captures | Out-Null

function Get-ProcessName([uint32]$id) {
  $process = Get-Process -Id $id -ErrorAction SilentlyContinue
  if ($process) { $process.ProcessName } else { "unknown" }
}

function Get-Owner([IntPtr]$hwnd) {
  $id = [uint32]0
  [Dialog]::GetWindowThreadProcessId($hwnd, [ref]$id) | Out-Null
  [pscustomobject]@{ Id = $id; Name = Get-ProcessName $id }
}

# Why a Security Warning is left alone, or $null when it is one to answer.
function Get-Refusal([pscustomobject]$owner, [string]$text, $yes) {
  if ($Processes -notcontains $owner.Name) { return "$($owner.Name) is not one of $($Processes -join ', ')" }
  if ($text -notmatch 'claiming to represent:\s+Fadogen') { return 'the authority it names is not a Fadogen one' }
  if ($null -eq $yes) { return 'it has no Yes button' }
  return $null
}

# The state of each Security Warning met, by window handle: what was last
# written about it, so the log says each thing once.
$state = @{}
$windows = ''
$beat = [DateTime]::MinValue
Write-Output "$(Get-Date -Format o) watching for a Security Warning from $($Processes -join ', ')"
while ($true) {
  $visible = @([Dialog]::Visible() | Where-Object { [Dialog]::Text($_) -ne '' })
  $listing = ($visible | ForEach-Object {
      $owner = Get-Owner $_
      "  $($owner.Name) $($owner.Id) $([Dialog]::Class($_)) '$([Dialog]::Text($_))'"
    }) -join "`n"
  if ((Get-Date) - $beat -ge [TimeSpan]::FromSeconds(30)) {
    Write-Output "$(Get-Date -Format o) alive, $($visible.Count) titled windows"
    $beat = Get-Date
  }
  if ($listing -ne $windows) {
    Write-Output "$(Get-Date -Format o) visible windows:"
    Write-Output $listing
    $windows = $listing
  }

  foreach ($hwnd in $visible) {
    if ([Dialog]::Class($hwnd) -ne '#32770' -or [Dialog]::Text($hwnd) -ne 'Security Warning') { continue }
    $key = "$hwnd"
    $owner = Get-Owner $hwnd
    $children = @([Dialog]::Children($hwnd))
    $text = ($children | ForEach-Object { [Dialog]::Text($_) }) -join "`n"
    $yes = $children | Where-Object {
      [Dialog]::Class($_) -eq 'Button' -and [Dialog]::Text($_).Replace('&', '') -eq 'Yes'
    } | Select-Object -First 1
    if (-not $state.ContainsKey($key)) {
      $file = Join-Path $Captures ("security-warning-{0:yyyyMMdd-HHmmss-fff}.png" -f (Get-Date))
      try {
        & $capture -Path $file
        Write-Output "$(Get-Date -Format o) Security Warning of $($owner.Name) $($owner.Id), captured to $file"
      } catch {
        Write-Output "$(Get-Date -Format o) Security Warning of $($owner.Name) $($owner.Id), not captured: $_"
      }
      $children | ForEach-Object { Write-Output "  $([Dialog]::Class($_)) '$([Dialog]::Text($_))'" }
      $state[$key] = 'met'
    }
    $refusal = Get-Refusal $owner $text $yes
    if ($null -ne $refusal) {
      if ($state[$key] -ne 'left') {
        Write-Output "  left alone: $refusal"
        $state[$key] = 'left'
      }
      continue
    }
    [Dialog]::SendMessage([IntPtr]$yes, 0x00F5, [IntPtr]::Zero, [IntPtr]::Zero) | Out-Null
    if ($state[$key] -ne 'pressed') {
      Write-Output "$(Get-Date -Format o) pressed Yes on the Security Warning of $($owner.Name) $($owner.Id)"
      $state[$key] = 'pressed'
    }
  }
  Start-Sleep -Milliseconds 500
}
