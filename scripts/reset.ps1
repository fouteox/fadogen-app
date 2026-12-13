# Reset application data and the credential entry (dev only by default)
# Usage: .\scripts\reset.ps1

$AppDataDir = "$env:LOCALAPPDATA\app.fadogen.app.dev"

if (Test-Path $AppDataDir) {
    Write-Host "Deleting application data..." -ForegroundColor Yellow
    Remove-Item $AppDataDir -Recurse -Force
    Write-Host "Application data deleted: $AppDataDir" -ForegroundColor Green
} else {
    Write-Host "No application data found at: $AppDataDir" -ForegroundColor Yellow
}

# The app keeps every credential in one generic credential, account
# "credentials" and service app.fadogen.app.dev, which the Windows store names
# "credentials.app.fadogen.app.dev". It outlives the data directory.
$CredentialTarget = "credentials.app.fadogen.app.dev"

# The listing echoes the queried name even when nothing matches; a stored
# generic credential shows as "LegacyGeneric:target=<name>", in any locale.
$Listing = (cmdkey /list:$CredentialTarget) -join "`n"
if ($Listing -match ("target=" + [regex]::Escape($CredentialTarget))) {
    cmdkey /delete:$CredentialTarget | Out-Null
    Write-Host "Credential deleted: $CredentialTarget" -ForegroundColor Green
} else {
    Write-Host "No credential found: $CredentialTarget" -ForegroundColor Yellow
}
