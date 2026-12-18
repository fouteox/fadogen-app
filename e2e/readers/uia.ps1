$ErrorActionPreference = 'Stop'
Add-Type -AssemblyName UIAutomationClient
Add-Type -AssemblyName UIAutomationTypes
$window = Get-Process -Name fadogen | Where-Object { $_.MainWindowHandle -ne 0 } | Select-Object -First 1
if (-not $window) {
    Write-Output 'no-window'
    exit
}
$root = [System.Windows.Automation.AutomationElement]::FromHandle($window.MainWindowHandle)
$button = $root.FindFirst(
    [System.Windows.Automation.TreeScope]::Descendants,
    [System.Windows.Automation.AndCondition]::new(
        [System.Windows.Automation.PropertyCondition]::new(
            [System.Windows.Automation.AutomationElement]::NameProperty, 'Manage processes'),
        [System.Windows.Automation.PropertyCondition]::new(
            [System.Windows.Automation.AutomationElement]::ControlTypeProperty,
            [System.Windows.Automation.ControlType]::Button)))
if (-not $button) { Write-Output 'no-match' }
elseif ($button.Current.HasKeyboardFocus) { Write-Output 'focused' }
else { Write-Output 'found' }
