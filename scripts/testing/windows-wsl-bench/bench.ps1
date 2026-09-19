# First pass of the Container mode bench under Windows (issue #148): whether
# the WSL machine of Podman starts on this host at all, and what a container
# reaches of the host from inside it.
#
# Usage: bench.ps1 -LogDir <directory>
# Reads PODMAN_VERSION and USER_MODE_NETWORKING from the environment.
#
# Every measure logs its command, its output and its exit code, and the script
# goes on: a refusal is a result, and must not hide the measures after it.
param(
    [Parameter(Mandatory)] [string] $LogDir
)

$ErrorActionPreference = 'Continue'
$version = $env:PODMAN_VERSION
$userModeNetworking = $env:USER_MODE_NETWORKING -eq 'true'
$work = Join-Path $env:RUNNER_TEMP 'bench148'
New-Item -ItemType Directory -Force -Path $LogDir, $work | Out-Null
$log = Join-Path $LogDir 'bench.log'
$summary = Join-Path $LogDir 'summary.md'
$rows = [System.Collections.Generic.List[string]]::new()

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

Measure-Step 'host' {
    Get-ComputerInfo -Property OsName, OsVersion, OsBuildNumber | Format-List
    Invoke-Wsl --version
    Invoke-Wsl --status
    Invoke-Wsl --list --verbose
}

Measure-Step "podman $version from the release archive" {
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

Measure-Step 'machine init' {
    if ($userModeNetworking) {
        podman machine init --user-mode-networking
    } else {
        podman machine init
    }
}

Measure-Step 'machine start' {
    podman machine start
}

Measure-Step 'machine and engine' {
    podman machine list
    podman machine inspect
    podman info
    Invoke-Wsl --list --verbose
}

Measure-Step 'inside the machine' {
    Invoke-InMachine (Get-Content -Raw (Join-Path $PSScriptRoot 'machine.sh'))
}

# Two listeners on the host: what a container reaches of the loopback is the
# question, and the listener on every interface tells a loopback that is out
# of reach from a host that is.
$served = Join-Path $work 'served'
New-Item -ItemType Directory -Force -Path $served | Out-Null
'fadogen-bench148' | Set-Content (Join-Path $served 'probe.txt')
$listeners = @(
    Start-Process python -ArgumentList '-m', 'http.server', '18080', '--bind', '127.0.0.1', '--directory', $served -PassThru -WindowStyle Hidden
    Start-Process python -ArgumentList '-m', 'http.server', '18081', '--bind', '0.0.0.0', '--directory', $served -PassThru -WindowStyle Hidden
)
Start-Sleep -Seconds 2

Measure-Step 'listeners, from the host' {
    (Invoke-WebRequest 'http://127.0.0.1:18080/probe.txt' -UseBasicParsing).Content
    (Invoke-WebRequest 'http://127.0.0.1:18081/probe.txt' -UseBasicParsing).Content
}

$probe = @'
echo "-- resolv.conf"; cat /etc/resolv.conf
echo "-- hosts"; cat /etc/hosts
echo "-- host.containers.internal"; getent hosts host.containers.internal
echo "-- default route"; ip route
for target in 192.168.127.254 192.168.127.1 host.containers.internal; do
  for port in 18080 18081; do
    printf -- '-- %s:%s ' "$target" "$port"
    wget -T 5 -qO- "http://$target:$port/probe.txt" 2>&1 || echo "unreachable, rc=$?"
  done
done
'@

Measure-Step 'host gateway, from a container' {
    Invoke-InAlpine @() $probe
}

Measure-Step 'host gateway, from the pod of the machine' {
    Invoke-InAlpine @('--pod', 'fadogen-bench148') $probe
}

Measure-Step 'project mount' {
    $project = Join-Path $work 'project'
    New-Item -ItemType Directory -Force -Path $project | Out-Null
    'from windows' | Set-Content (Join-Path $project 'host.txt')
    "mounting $project"
    Invoke-InAlpine @('-v', "${project}:/app") 'mount | grep " /app "; ls -la /app; cat /app/host.txt; echo from-container > /app/container.txt; id'
    # The user of the PHP member, which the Linux bench found unable to write.
    Invoke-InAlpine @('--user', '33:33', '-v', "${project}:/app") 'id; echo from-uid-33 > /app/uid33.txt; ls -ln /app'
    # The same directory as the machine names it, where a Quadlet would point.
    $translated = '/mnt/' + $project.Substring(0, 1).ToLower() + $project.Substring(2).Replace('\', '/')
    Invoke-InMachine "ls -ln '$translated'"
    Get-ChildItem $project
    Get-Content (Join-Path $project 'container.txt'), (Join-Path $project 'uid33.txt')
}

Measure-Step 'the pod across a machine restart' {
    podman machine stop
    podman machine start
    Invoke-InMachine 'systemctl --user show fadogen-bench148-pod.service -p ActiveState -p ActiveEnterTimestamp; podman pod ps; loginctl show-user "$(id -un)" -p State -p Linger'
}

$listeners | Stop-Process -Force -ErrorAction SilentlyContinue

Measure-Step 'machine removal' {
    podman machine stop
    podman machine rm --force
}

@(
    "## Windows WSL bench, Podman $version, user-mode networking $userModeNetworking"
    ''
    '| Measure | Exit | Time |'
    '| ------- | ---- | ---- |'
) + $rows | Set-Content $summary
Get-Content $summary

# The bench measures and never judges: its exit code only says it ran through.
exit 0
