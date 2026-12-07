# Answers Yes to the Security Warning Windows shows when a certificate
# authority is added to the Root store of the current user, the consent a user
# gives when Fadogen trusts its local authority. The end-to-end workflow starts
# it in the background before the app launches, and the runner ends it with the
# job. Each approval is written to standard output, which the workflow keeps.
# The dialog is found through Win32 rather than UI Automation: when the app
# adds its authority, the dialog is owned by the app's window, and UI
# Automation lists an owned window under its owner, never under the desktop.
# EnumWindows lists every top-level window, owned or not. Its buttons are
# panes that offer no Invoke pattern, so they are pressed through Win32 as
# well: BM_CLICK on the Yes button window, else the Y key sent to the dialog
# in the foreground.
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
  [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr hwnd);
  static string Class(IntPtr hwnd) { var name = new StringBuilder(256); GetClassName(hwnd, name, 256); return name.ToString(); }
  static string Text(IntPtr hwnd) { var text = new StringBuilder(512); GetWindowText(hwnd, text, 512); return text.ToString(); }
  public static List<IntPtr> Warnings() {
    var found = new List<IntPtr>();
    EnumWindows((hwnd, _) => {
      if (IsWindowVisible(hwnd) && Class(hwnd) == "#32770" && Text(hwnd) == "Security Warning") found.Add(hwnd);
      return true;
    }, IntPtr.Zero);
    return found;
  }
  public static List<string> Children(IntPtr parent, out IntPtr yes) {
    var found = new List<string>();
    IntPtr button = IntPtr.Zero;
    EnumChildWindows(parent, (hwnd, _) => {
      found.Add(Class(hwnd) + " '" + Text(hwnd) + "'");
      if (Class(hwnd) == "Button" && Text(hwnd).Replace("&", "") == "Yes") button = hwnd;
      return true;
    }, IntPtr.Zero);
    yes = button;
    return found;
  }
}
'@
Add-Type -AssemblyName System.Windows.Forms

$described = $false
Write-Output "$(Get-Date -Format o) watching for a Security Warning"
while ($true) {
  foreach ($hwnd in [Dialog]::Warnings()) {
    $yes = [IntPtr]::Zero
    $children = [Dialog]::Children($hwnd, [ref]$yes)
    $process = [uint32]0
    [Dialog]::GetWindowThreadProcessId($hwnd, [ref]$process) | Out-Null
    if (-not $described) {
      # The dialog's layout, once, so a change of Windows shows in the log.
      Write-Output "dialog of process $process"
      $children | ForEach-Object { Write-Output "  $_" }
      $described = $true
    }
    if ($yes -ne [IntPtr]::Zero) {
      [Dialog]::SendMessage($yes, 0x00F5, [IntPtr]::Zero, [IntPtr]::Zero) | Out-Null
      Write-Output "$(Get-Date -Format o) pressed the Yes button of the Security Warning of process $process"
    } else {
      [Dialog]::SetForegroundWindow($hwnd) | Out-Null
      [System.Windows.Forms.SendKeys]::SendWait('y')
      Write-Output "$(Get-Date -Format o) sent Y to the Security Warning of process $process"
    }
  }
  Start-Sleep -Milliseconds 500
}
