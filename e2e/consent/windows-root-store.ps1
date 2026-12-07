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
$yes = & $named 'Yes'

while ($true) {
  $dialog = $automation::RootElement.FindFirst([System.Windows.Automation.TreeScope]::Children, $warning)
  if ($dialog) {
    $button = $dialog.FindFirst([System.Windows.Automation.TreeScope]::Descendants, $yes)
    if ($button) {
      $button.GetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern).Invoke()
      Write-Output "$(Get-Date -Format o) answered Yes to a Security Warning"
    }
  }
  Start-Sleep -Milliseconds 250
}
