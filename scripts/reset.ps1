# Reset complet de l'application (supprime toutes les donnees)
# Usage: .\scripts\reset.ps1
#
# Supprime:
# - Base de donnees SQLite
# - Configurations PHP et Caddy
# - Binaires PHP, Caddy, Composer
# - Cache (blobs)
# - Fichiers PID

$AppDataDir = "$env:APPDATA\app.fadogen.app"

if (Test-Path $AppDataDir) {
    Write-Host "Deleting application data..." -ForegroundColor Yellow
    Remove-Item $AppDataDir -Recurse -Force
    Write-Host "Application data deleted: $AppDataDir" -ForegroundColor Green
} else {
    Write-Host "No application data found at: $AppDataDir" -ForegroundColor Yellow
}
