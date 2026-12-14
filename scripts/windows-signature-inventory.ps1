#Requires -Version 7
<#
.SYNOPSIS
Lists the Authenticode status of every Windows executable Fadogen ships or runs.

.DESCRIPTION
Smart App Control refuses to load an executable or a DLL that is neither
signed nor known to Microsoft's cloud reputation, wherever the file came
from. This script reports which files would meet that refusal, so the
signing work can be sized before a certificate is bought.

Two sources are read. The bundled resources under src-tauri/resources, which
scripts/setup-binaries.ts sets up for the installer: Caddy, Mailpit,
cloudflared and the PHP the app starts with. And every Windows archive that
binaries.fadogen.app publishes for the requested architecture: PHP,
FrankenPHP, the databases, Redis and vp. Each archive is checked against the
SHA-256 of its metadata before it is opened, as the app does.

Only .exe and .dll files are listed: they are what Smart App Control
evaluates on load. The report goes to the console and, when a path is given,
to a Markdown file, which the workflow appends to the job summary.

.PARAMETER Arch
arm64 or x86_64, the architecture names of binaries.fadogen.app. Defaults to
the architecture of the operating system, not of the PowerShell process,
which may run under emulation.

.PARAMETER ResourcesDir
The bundled resources to scan. Skipped when the directory does not exist.

.PARAMETER WorkDir
Where the archives are downloaded and extracted. Emptied first.

.PARAMETER ReportPath
Optional Markdown report.

.PARAMETER Strict
Exit with code 1 when any listed file is not validly signed.
#>
param(
    [ValidateSet('arm64', 'x86_64')]
    [string] $Arch = $(if ([System.Runtime.InteropServices.RuntimeInformation]::OSArchitecture -eq 'Arm64') { 'arm64' } else { 'x86_64' }),
    [string] $ResourcesDir = 'src-tauri/resources',
    [string] $WorkDir = (Join-Path ([System.IO.Path]::GetTempPath()) 'fadogen-signature-inventory'),
    [string] $ReportPath,
    [switch] $Strict
)

Set-StrictMode -Version Latest
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'

if (-not $IsWindows) {
    throw 'Get-AuthenticodeSignature only exists on Windows.'
}

$BinariesBaseUrl = 'https://binaries.fadogen.app'
# The metadata files the app reads on Windows, as infra::paths names them.
$MetadataNames = @('php', 'frankenphp', 'services', 'vp')

# Every object of a metadata document that names an archive and its digest,
# at any depth: the services document nests them per service and major.
function Get-Archives($node) {
    if ($null -eq $node) { return }
    if ($node -is [System.Collections.IEnumerable] -and $node -isnot [string]) {
        foreach ($item in $node) { Get-Archives $item }
        return
    }
    if ($node -isnot [System.Management.Automation.PSCustomObject]) { return }
    $names = $node.PSObject.Properties.Name
    if ($names -contains 'filename' -and $names -contains 'sha256') {
        [PSCustomObject]@{ Filename = $node.filename; Sha256 = $node.sha256 }
    }
    foreach ($property in $node.PSObject.Properties) {
        Get-Archives $property.Value
    }
}

function Get-Signatures([string] $Root, [string] $Source) {
    Get-ChildItem -LiteralPath $Root -Recurse -File -Include '*.exe', '*.dll' |
        Sort-Object FullName |
        ForEach-Object {
            $signature = Get-AuthenticodeSignature -LiteralPath $_.FullName
            $signer = if ($signature.SignerCertificate) {
                $signature.SignerCertificate.GetNameInfo([System.Security.Cryptography.X509Certificates.X509NameType]::SimpleName, $false)
            } else { '' }
            [PSCustomObject]@{
                Source = $Source
                File   = [System.IO.Path]::GetRelativePath($Root, $_.FullName)
                Status = [string] $signature.Status
                Signer = $signer
            }
        }
}

if (Test-Path -LiteralPath $WorkDir) {
    Remove-Item -LiteralPath $WorkDir -Recurse -Force
}
New-Item -ItemType Directory -Path $WorkDir | Out-Null

$results = [System.Collections.Generic.List[object]]::new()

if (Test-Path -LiteralPath $ResourcesDir) {
    Write-Host "Scanning bundled resources in $ResourcesDir"
    Get-Signatures (Resolve-Path -LiteralPath $ResourcesDir).Path 'installer resources' |
        ForEach-Object { $results.Add($_) }
} else {
    Write-Host "No $ResourcesDir, bundled resources skipped"
}

foreach ($name in $MetadataNames) {
    $metadataUrl = "$BinariesBaseUrl/metadata-$name-windows-$Arch.json"
    Write-Host "Reading $metadataUrl"
    $metadata = Invoke-RestMethod -Uri $metadataUrl
    foreach ($archive in Get-Archives $metadata) {
        $archivePath = Join-Path $WorkDir $archive.Filename
        Write-Host "  $($archive.Filename)"
        Invoke-WebRequest -Uri "$BinariesBaseUrl/$($archive.Filename)" -OutFile $archivePath
        $digest = (Get-FileHash -LiteralPath $archivePath -Algorithm SHA256).Hash.ToLowerInvariant()
        if ($digest -ne $archive.Sha256.ToLowerInvariant()) {
            throw "SHA-256 mismatch for $($archive.Filename): metadata $($archive.Sha256), downloaded $digest"
        }
        $extracted = Join-Path $WorkDir ([System.IO.Path]::GetFileNameWithoutExtension($archive.Filename))
        Expand-Archive -LiteralPath $archivePath -DestinationPath $extracted
        Remove-Item -LiteralPath $archivePath
        # The digest makes the filename long and says nothing to a reader:
        # the source column keeps the name and version only.
        $source = $archive.Filename -replace '-[0-9a-f]{64}-windows-.*$', ''
        Get-Signatures $extracted $source | ForEach-Object { $results.Add($_) }
        Remove-Item -LiteralPath $extracted -Recurse -Force
    }
}

$unsigned = @($results | Where-Object Status -ne 'Valid')

$results | Format-Table -AutoSize | Out-String -Width 400 | Write-Host
Write-Host "$($results.Count) files, $($results.Count - $unsigned.Count) validly signed, $($unsigned.Count) not."

if ($ReportPath) {
    $lines = [System.Collections.Generic.List[string]]::new()
    $lines.Add("## Authenticode inventory, Windows $Arch")
    $lines.Add('')
    $lines.Add("$($results.Count) files, $($results.Count - $unsigned.Count) validly signed, $($unsigned.Count) not.")
    $lines.Add('')
    $lines.Add('| Source | Files | Signed | Not signed | Signers |')
    $lines.Add('| --- | ---: | ---: | ---: | --- |')
    foreach ($group in $results | Group-Object Source) {
        $signed = @($group.Group | Where-Object Status -eq 'Valid')
        $signers = ($signed | Select-Object -ExpandProperty Signer -Unique) -join ', '
        $lines.Add("| $($group.Name) | $($group.Count) | $($signed.Count) | $($group.Count - $signed.Count) | $signers |")
    }
    $lines.Add('')
    $lines.Add('<details><summary>Every file not validly signed</summary>')
    $lines.Add('')
    $lines.Add('| Source | File | Status |')
    $lines.Add('| --- | --- | --- |')
    foreach ($file in $unsigned) {
        $lines.Add("| $($file.Source) | ``$($file.File)`` | $($file.Status) |")
    }
    $lines.Add('')
    $lines.Add('</details>')
    $lines | Set-Content -LiteralPath $ReportPath -Encoding utf8
}

if ($Strict -and $unsigned.Count -gt 0) {
    exit 1
}
