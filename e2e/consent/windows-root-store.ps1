# Answers Yes to the Security Warning Windows shows when a certificate
# authority is added to the Root store of the current user, the consent a user
# gives when Fadogen trusts its local authority. The end-to-end workflow starts
# it in the background before the app launches, and the runner ends it with the
# job. Each approval is written to standard output, which the workflow keeps.
Add-Type -AssemblyName UIAutomationClient
Add-Type -AssemblyName UIAutomationTypes

$automation = [System.Windows.Automation.AutomationElement]
$named = {
  param($name)
  New-Object System.Windows.Automation.PropertyCondition($automation::NameProperty, $name)
}
$warning = & $named 'Security Warning'
$all = [System.Windows.Automation.Condition]::TrueCondition
$described = $false

# The dialog draws its buttons as panes that offer no Invoke pattern, so they
# are pressed through Win32: BM_CLICK on a Yes button window, else the Y key
# sent to the dialog in the foreground.
Add-Type @'
using System;
using System.Collections.Generic;
using System.Runtime.InteropServices;
using System.Text;
public static class Dialog {
  delegate bool EnumProc(IntPtr hwnd, IntPtr lParam);
  [DllImport("user32.dll")] static extern bool EnumChildWindows(IntPtr parent, EnumProc proc, IntPtr lParam);
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetClassName(IntPtr hwnd, StringBuilder name, int max);
  [DllImport("user32.dll", CharSet = CharSet.Unicode)] static extern int GetWindowText(IntPtr hwnd, StringBuilder text, int max);
  [DllImport("user32.dll")] public static extern IntPtr SendMessage(IntPtr hwnd, uint msg, IntPtr w, IntPtr l);
  [DllImport("user32.dll")] public static extern bool SetForegroundWindow(IntPtr hwnd);
  public static List<string> Children(IntPtr parent, out IntPtr yes) {
    var found = new List<string>();
    IntPtr button = IntPtr.Zero;
    EnumChildWindows(parent, (hwnd, _) => {
      var cls = new StringBuilder(256); GetClassName(hwnd, cls, 256);
      var text = new StringBuilder(512); GetWindowText(hwnd, text, 512);
      found.Add(cls + " '" + text + "'");
      if (cls.ToString() == "Button" && text.ToString().Replace("&", "") == "Yes") button = hwnd;
      return true;
    }, IntPtr.Zero);
    yes = button;
    return found;
  }
}
'@

while ($true) {
  $dialog = $automation::RootElement.FindFirst([System.Windows.Automation.TreeScope]::Children, $warning)
  if ($dialog) {
    $hwnd = [IntPtr]$dialog.Current.NativeWindowHandle
    $yes = [IntPtr]::Zero
    $children = [Dialog]::Children($hwnd, [ref]$yes)
    if (-not $described) {
      # The dialog's layout, once, so a change of Windows shows in the log.
      Write-Output "dialog $($dialog.Current.ClassName) from process $($dialog.Current.ProcessId)"
      $children | ForEach-Object { Write-Output "  $_" }
      $described = $true
    }
    if ($yes -ne [IntPtr]::Zero) {
      [Dialog]::SendMessage($yes, 0x00F5, [IntPtr]::Zero, [IntPtr]::Zero) | Out-Null
      Write-Output "$(Get-Date -Format o) pressed the Yes button of a Security Warning"
    } else {
      [Dialog]::SetForegroundWindow($hwnd) | Out-Null
      Add-Type -AssemblyName System.Windows.Forms
      [System.Windows.Forms.SendKeys]::SendWait('y')
      Write-Output "$(Get-Date -Format o) sent Y to a Security Warning"
    }
  }
  Start-Sleep -Milliseconds 500
}
