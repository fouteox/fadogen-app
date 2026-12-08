# Helpers shared by the Windows benches of the WSL machine of Podman. A bench
# dot-sources this file once it has set $log, the file every measure writes
# to, and $rows, the list that collects one summary row per measure.

function Write-Log([string] $text) {
    $text | Tee-Object -FilePath $log -Append
}

# Runs one measure and records how it ended, whatever it was.
function Measure-Step([string] $name, [scriptblock] $body) {
    Write-Log "== $name"
    $clock = [System.Diagnostics.Stopwatch]::StartNew()
    $global:LASTEXITCODE = 0
    try {
        & $body 2>&1 | Out-String -Stream | ForEach-Object { Write-Log $_ }
        $code = $LASTEXITCODE
    } catch {
        Write-Log "threw: $_"
        $code = 'threw'
    }
    $elapsed = '{0:n1} s' -f $clock.Elapsed.TotalSeconds
    Write-Log "-- exit $code in $elapsed"
    $rows.Add("| $name | $code | $elapsed |")
}

# wsl.exe writes UTF-16 unless WSL_UTF8 is set, which a UTF-8 log cannot hold.
# The variable lives for this one call: Podman decodes `wsl -l --quiet` as
# UTF-16, and one that inherits it no longer sees the distributions it installed.
function Invoke-Wsl {
    $env:WSL_UTF8 = '1'
    try { wsl @args } finally { Remove-Item Env:WSL_UTF8 }
}

# A script travels as base64: nothing of it meets the quoting of PowerShell,
# of OpenSSH and of the remote shell in turn.
function ConvertTo-Piped([string] $script, [string] $shell) {
    $encoded = [Convert]::ToBase64String([Text.Encoding]::UTF8.GetBytes($script.Replace("`r`n", "`n")))
    "echo $encoded | base64 -d | $shell"
}

function Invoke-InMachine([string] $script) {
    podman machine ssh (ConvertTo-Piped $script 'bash')
}

function Invoke-InAlpine([string[]] $options, [string] $script) {
    podman run --rm @options docker.io/library/alpine:3.22 sh -c (ConvertTo-Piped $script 'sh')
}

# The name WSL gives a Windows path inside the machine: the drive becomes
# /mnt/ and its lowercased letter, as the PathNaming of the app does.
function ConvertTo-MachinePath([string] $path) {
    '/mnt/' + $path.Substring(0, 1).ToLower() + $path.Substring(2).Replace('\', '/')
}

# Downloads the Windows client of a Podman release into $work, checks it
# against the checksums of the release, and puts it first on the PATH.
function Install-Podman([string] $version, [string] $work) {
    $base = "https://github.com/containers/podman/releases/download/v$version"
    $archive = Join-Path $work 'podman.zip'
    Invoke-WebRequest "$base/podman-remote-release-windows_amd64.zip" -OutFile $archive
    Invoke-WebRequest "$base/shasums" -OutFile (Join-Path $work 'shasums')
    $expected = (Select-String -Path (Join-Path $work 'shasums') -Pattern 'podman-remote-release-windows_amd64\.zip$').Line.Split(' ')[0]
    $actual = (Get-FileHash $archive -Algorithm SHA256).Hash.ToLower()
    "sha256 expected $expected"
    "sha256 actual   $actual"
    if ($expected -ne $actual) { throw 'the archive does not match the checksum of its release' }
    Expand-Archive $archive -DestinationPath $work -Force
    $bin = (Get-ChildItem $work -Recurse -Filter podman.exe | Select-Object -First 1).DirectoryName
    "bin $bin"
    Get-ChildItem $bin | Select-Object -ExpandProperty Name
    $env:PATH = "$bin;$env:PATH"
    podman --version
}
