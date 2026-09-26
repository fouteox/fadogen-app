# Reset application data (dev only by default)
# Usage: .\scripts\reset.ps1

$AppDataDir = "$env:LOCALAPPDATA\app.fadogen.app.dev"

if (Test-Path $AppDataDir) {
    Write-Host "Deleting application data..." -ForegroundColor Yellow
    Remove-Item $AppDataDir -Recurse -Force
    Write-Host "Application data deleted: $AppDataDir" -ForegroundColor Green
} else {
    Write-Host "No application data found at: $AppDataDir" -ForegroundColor Yellow
}
