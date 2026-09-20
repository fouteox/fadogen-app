# Container mode bench under Windows (issue #148): whether the WSL machine of
# Podman starts on this host at all, what a container reaches of the host from
# inside it, and what a project costs through the mount.
#
# Usage: bench.ps1 -LogDir <directory>
# Reads PODMAN_VERSION, USER_MODE_NETWORKING and IDLE_SECONDS from the environment.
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

# WSL stops an instance nothing holds from Windows. The stretch is longer than
# its idle timeouts, and `wsl --list --running` reads the state without waking
# anything. A systemd that restarted would show a new start time for PID 1.
$idleSeconds = [int] $env:IDLE_SECONDS
$witness = 'ps -o lstart= -p 1; systemctl --user show fadogen-bench148-pod.service -p ActiveState -p ActiveEnterTimestamp; podman pod ps'

Measure-Step "the pod across $idleSeconds s of idle" {
    Invoke-InMachine $witness
    "idle for $idleSeconds s, nothing from the bench touches the machine"
    Start-Sleep -Seconds $idleSeconds
    Invoke-Wsl --list --running
    Invoke-InMachine $witness
}

# The Proxy local renders a container project to the port its pod publishes
# on the loopback of the host (ADR 0014): Typesense answers from there.
Measure-Step 'typesense image, and a published port from the host' {
    podman run -d --name fadogen-bench148-typesense -p 127.0.0.1:18108:8108 -v fadogen-bench148-typesense:/data docker.io/typesense/typesense:30.1 --data-dir /data --api-key=bench148
    foreach ($attempt in 1..30) {
        try {
            $health = Invoke-WebRequest 'http://127.0.0.1:18108/health' -UseBasicParsing -TimeoutSec 2
            "attempt ${attempt}: $($health.StatusCode) $($health.Content)"
            break
        } catch {
            "attempt ${attempt}: $($_.Exception.Message)"
            Start-Sleep -Seconds 1
        }
    }
    podman logs --tail 5 fadogen-bench148-typesense
}

Measure-Step 'garage image, initialized by volume' {
    Invoke-InMachine (Get-Content -Raw (Join-Path $PSScriptRoot 'garage.sh'))
    $s3 = Invoke-WebRequest 'http://127.0.0.1:13900/' -UseBasicParsing -SkipHttpErrorCheck -TimeoutSec 5
    "s3 api from the host: $($s3.StatusCode)"
}

# A real Laravel, vendor included, read through the mount and then from a copy
# on the filesystem of the machine, by the same container.
Measure-Step 'a laravel project on the host' {
    php --version
    composer --version
    # The PHP of the runner lacks fileinfo, and it only fetches the tree: the
    # PHP that reads it is the one of the container.
    composer create-project laravel/laravel (Join-Path $work 'laravel') --no-interaction --prefer-dist --no-scripts --no-progress --ignore-platform-req=ext-fileinfo
}

Measure-Step 'reading a whole project through the mount' {
    $laravel = Join-Path $work 'laravel'
    Copy-Item (Join-Path $PSScriptRoot 'read-project.php') $laravel
    "files on the host: $((Get-ChildItem $laravel -Recurse -File).Count)"
    $read = @'
cd /app
for round in 1 2 3; do php read-project.php /app; done
for round in 1 2 3; do time php artisan --version; done
cp -a /app /local
# What each side lists, by find and not by PHP: run 35441151462 counted fewer
# files through the mount than in its own copy.
(cd /app && find . -type f | sort) >/tmp/mount.list
(cd /local && find . -type f | sort) >/tmp/local.list
wc -l /tmp/mount.list /tmp/local.list
(cd /app && find . | wc -l; find . -type d | wc -l; find . -type l | wc -l)
(cd /local && find . | wc -l; find . -type d | wc -l; find . -type l | wc -l)
diff /tmp/mount.list /tmp/local.list | head -40
diff /tmp/mount.list /tmp/local.list | grep -c '^[<>]'
cd /local
for round in 1 2 3; do php read-project.php /local; done
for round in 1 2 3; do time php artisan --version; done
'@
    podman run --rm -v "${laravel}:/app" docker.io/library/php:8.4-cli-alpine sh -c (ConvertTo-Piped $read 'sh')
}

# The write probe of ADR 0014 as the app plays it: the token on the standard
# input of `podman machine ssh`, tee as the entrypoint, the file read back on
# the host. Windows loses the identity of path, so both sides of the volume
# are the path as the machine names it.
Measure-Step 'write probe of ADR 0014' {
    $project = Join-Path $work 'project'
    $translated = '/mnt/' + $project.Substring(0, 1).ToLower() + $project.Substring(2).Replace('\', '/')
    $token = "fadogen-write-probe-$([DateTimeOffset]::UtcNow.ToUnixTimeMilliseconds())"
    $token | podman machine ssh "podman run --rm -i --volume '${translated}:${translated}' --entrypoint tee docker.io/library/alpine:3.22 '$translated/$token'"
    $written = [string] (Get-Content -Raw (Join-Path $project $token))
    "token sent $($token.Length) characters, read back $($written.Length)"
    "same once trimmed: $($written.Trim() -eq $token)"
    "bytes read back: $([BitConverter]::ToString([Text.Encoding]::UTF8.GetBytes($written)))"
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
