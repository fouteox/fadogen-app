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
$StoredPattern = "target=" + [regex]::Escape($CredentialTarget)
function Test-CredentialStored {
    ((cmdkey /list:$CredentialTarget) -join "`n") -match $StoredPattern
}

if (Test-CredentialStored) {
    cmdkey /delete:$CredentialTarget | Out-Null
    # A native command's failure is only an exit code: check it, then that
    # the credential is really gone, before reporting the reset done.
    if ($LASTEXITCODE -ne 0 -or (Test-CredentialStored)) {
        Write-Host "Credential not deleted: $CredentialTarget" -ForegroundColor Red
        exit 1
    }
    Write-Host "Credential deleted: $CredentialTarget" -ForegroundColor Green
} else {
    Write-Host "No credential found: $CredentialTarget" -ForegroundColor Yellow
}
