# Clean development data (database + blobs cache)
# Usage: .\scripts\clean.ps1

$AppDataDir = "$env:APPDATA\app.fadogen.app"

# Remove SQLite database and WAL files
Remove-Item "$AppDataDir\data\fadogen.db" -Force -ErrorAction SilentlyContinue
Remove-Item "$AppDataDir\data\fadogen.db-shm" -Force -ErrorAction SilentlyContinue
Remove-Item "$AppDataDir\data\fadogen.db-wal" -Force -ErrorAction SilentlyContinue

# Remove blobs cache
Remove-Item "$AppDataDir\cache\blobs" -Recurse -Force -ErrorAction SilentlyContinue

Write-Host "Database and blobs deleted" -ForegroundColor Green
