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
$walker = [System.Windows.Automation.TreeWalker]::ControlViewWalker
$all = [System.Windows.Automation.Condition]::TrueCondition
$described = $false

# The element of the dialog that answers Yes when invoked: the first one named
# Yes that supports the Invoke pattern, itself or the control that holds it.
function Find-Yes($dialog) {
  foreach ($element in $dialog.FindAll([System.Windows.Automation.TreeScope]::Descendants, $all)) {
    if ($element.Current.Name -ne 'Yes') { continue }
    foreach ($candidate in @($element, $walker.GetParent($element))) {
      $pattern = $null
      if ($candidate -and $candidate.TryGetCurrentPattern([System.Windows.Automation.InvokePattern]::Pattern, [ref]$pattern)) {
        return $pattern
      }
    }
  }
  return $null
}

while ($true) {
  $dialog = $automation::RootElement.FindFirst([System.Windows.Automation.TreeScope]::Children, $warning)
  if ($dialog) {
    if (-not $described) {
      # The dialog's layout, once, so a change of Windows shows in the log.
      foreach ($element in $dialog.FindAll([System.Windows.Automation.TreeScope]::Descendants, $all)) {
        Write-Output "  $($element.Current.ControlType.ProgrammaticName) '$($element.Current.Name)'"
      }
      $described = $true
    }
    $yes = Find-Yes $dialog
    if ($yes) {
      try {
        $yes.Invoke()
        Write-Output "$(Get-Date -Format o) answered Yes to a Security Warning"
      } catch {
        Write-Output "$(Get-Date -Format o) could not press Yes: $($_.Exception.Message)"
      }
    }
  }
  Start-Sleep -Milliseconds 250
}
