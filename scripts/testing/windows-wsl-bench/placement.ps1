# Where a project lives under Windows, issue #225. Three placements of the
# same Laravel, created on C: under the profile of the user:
#
#   A  the tree on C:, mounted into the pod through the 9p mount of the drive;
#   B  the same, vendor alone in a volume of the machine;
#   C  the whole tree in the filesystem of the machine.
#
# Each placement plays the two measures of the bench of #148 and serves the
# project over HTTP from the image of the PHP member, OPcache off as the app
# renders it today and on. The Windows side of each tree is measured too: the
# native PHP of the Native mode, an editor reading the tree, git, and the
# native file watchers of ADR 0018. Placement A is played again with the
# real-time protection of a desktop, and over the virtiofs transport WSL
# offers for the drives.
#
# Usage: placement.ps1 -LogDir <directory>
# Reads PODMAN_VERSION from the environment.
#
# Every measure logs its command, its output and its exit code, and the script
# goes on: a refusal is a result, and must not hide the measures after it.
# A timed round prints `RESULT <placement> <measure> <seconds> <note>`, a
# watcher `WATCH <placement> <case> ...`, and the summary is built from them.
param(
    [Parameter(Mandatory)] [string] $LogDir
)

$ErrorActionPreference = 'Continue'
$version = $env:PODMAN_VERSION
$work = Join-Path $env:RUNNER_TEMP 'bench225'
New-Item -ItemType Directory -Force -Path $LogDir, $work | Out-Null
$log = Join-Path $LogDir 'bench.log'
$summary = Join-Path $LogDir 'summary.md'
$rows = [System.Collections.Generic.List[string]]::new()

. (Join-Path $PSScriptRoot 'common.ps1')

$invariant = [Globalization.CultureInfo]::InvariantCulture
$cliImage = 'docker.io/library/php:8.4-cli-alpine'
$alpineImage = 'docker.io/library/alpine:3.22'
# The image the catalog renders for PHP 8.4, src-tauri/src/domain/units/catalog/images.rs.
$memberImage = 'docker.io/serversideup/php:8.4.28-frankenphp-v5.2.4'
$distribution = 'podman-machine-default'
$project = Join-Path $env:USERPROFILE 'bench225\laravel'
$mountedProject = ConvertTo-MachinePath $project
$benchDir = ConvertTo-MachinePath $PSScriptRoot

# Times one round of a measure taken from Windows.
function Measure-Round([string] $placement, [string] $measure, [scriptblock] $body) {
    $clock = [System.Diagnostics.Stopwatch]::StartNew()
    $global:LASTEXITCODE = 0
    & $body
    "RESULT $placement $measure $($clock.Elapsed.TotalSeconds.ToString('f3', $invariant)) exit=$LASTEXITCODE"
}

# Docker Hub resets a download from the runners now and then.
function Invoke-Pull([string] $image) {
    foreach ($attempt in 1..5) {
        podman pull --quiet $image
        if ($LASTEXITCODE -eq 0) { return }
        "pull of $image failed at attempt $attempt"
        Start-Sleep -Seconds 15
    }
}

# A static file answers once Caddy listens, before PHP has run once.
function Wait-Http([int] $port) {
    foreach ($attempt in 1..90) {
        $status = curl.exe --silent --output NUL --max-time 2 --write-out '%{http_code}' "http://127.0.0.1:$port/robots.txt"
        if ($status -eq '200') {
            "port $port answers from Windows after $attempt attempts"
            return
        }
        Start-Sleep -Seconds 1
    }
    "port $port does not answer from Windows after 90 attempts"
}

function Invoke-Request([string] $label, [string] $measure, [int] $port) {
    $out = curl.exe --silent --show-error --max-time 300 --output NUL --write-out '%{http_code} %{time_total}' "http://127.0.0.1:$port/"
    $status, $seconds = "$out".Split(' ')
    "RESULT $label $measure $seconds status=$status"
}

# Serves the placement from the PHP member as the catalog renders it, then
# times one cold request, ten back to back, ten spaced past the revalidation
# period of OPcache, and five from inside the machine, which leaves out the
# forwarding of the port to Windows. The compiled views go first, so the
# cold request compiles them as a first request after a switch does.
function Measure-Http([hashtable] $placement, [int] $opcache, [string] $label, [int] $port) {
    $container = "bench225-$($label.ToLower())"
    $root = $placement.Root
    Invoke-InMachine @"
rm -f '$root'/storage/framework/views/*.php
podman run -d --name $container -p 127.0.0.1:${port}:8080 $($placement.User) $($placement.Mounts) -e APP_BASE_DIR='$root' -e 'CADDY_SERVER_ROOT="$root/public"' -e PHP_OPCACHE_VALIDATE_TIMESTAMPS=1 -e PHP_OPCACHE_ENABLE=$opcache $memberImage
"@
    Wait-Http $port
    Invoke-Request $label http-cold $port
    foreach ($round in 1..10) { Invoke-Request $label http-warm $port }
    foreach ($round in 1..10) {
        Start-Sleep -Seconds 3
        Invoke-Request $label http-spaced $port
    }
    Invoke-InMachine @"
for round in 1 2 3 4 5; do
  curl -s -o /dev/null --max-time 300 -w 'RESULT $label http-machine %{time_total} status=%{http_code}\n' http://127.0.0.1:$port/
done
"@
    curl.exe --silent --max-time 60 "http://127.0.0.1:$port/bench225-opcache.php"
    Invoke-InMachine "podman logs --tail 20 $container 2>&1; podman rm --force $container"
}

# Reads every file of a tree from Windows, as an editor indexing it would.
function Read-Tree([string] $root) {
    $files = 0
    $bytes = 0L
    foreach ($file in [IO.Directory]::EnumerateFiles($root, '*', [IO.SearchOption]::AllDirectories)) {
        $files++
        $bytes += [IO.File]::ReadAllBytes($file).LongLength
    }
    "${root}: $files files, $bytes bytes"
}

# Whether a native watcher on Windows, ReadDirectoryChangesW under
# FileSystemWatcher, hears a write to the tree, and how soon after the write
# started. A write from the machine includes the round trip of `podman machine ssh`.
function Test-Watcher([string] $placement, [string] $case, [string] $root, [scriptblock] $write) {
    $source = "bench225-$placement-$case"
    try {
        $watcher = [IO.FileSystemWatcher]::new($root)
        $watcher.IncludeSubdirectories = $true
        $watcher.NotifyFilter = [IO.NotifyFilters]'FileName, LastWrite, Size'
        Register-ObjectEvent -InputObject $watcher -EventName Changed -SourceIdentifier $source | Out-Null
        $watcher.EnableRaisingEvents = $true
        $clock = [System.Diagnostics.Stopwatch]::StartNew()
        & $write
        $heard = Wait-Event -SourceIdentifier $source -Timeout 15
        if ($heard) {
            "event $($heard.SourceEventArgs.ChangeType) $($heard.SourceEventArgs.FullPath)"
            "WATCH $placement $case seen=true after=$($clock.Elapsed.TotalSeconds.ToString('f3', $invariant))"
        } else {
            "WATCH $placement $case seen=false within=15"
        }
    } catch {
        "WATCH $placement $case seen=error $($_.Exception.GetType().Name): $($_.Exception.Message)"
    } finally {
        Unregister-Event -SourceIdentifier $source -ErrorAction SilentlyContinue
        Get-Event -SourceIdentifier $source -ErrorAction SilentlyContinue | Remove-Event
        if ($watcher) { $watcher.Dispose() }
    }
}

Measure-Step 'host' {
    Get-ComputerInfo -Property OsName, OsVersion, OsBuildNumber, CsNumberOfLogicalProcessors, CsTotalPhysicalMemory | Format-List
    Get-Volume -DriveLetter C, D | Format-Table DriveLetter, FileSystemType, Size, SizeRemaining
    Get-PhysicalDisk | Format-Table FriendlyName, MediaType, BusType, Size
    "USERPROFILE $env:USERPROFILE"
    Invoke-Wsl --version
    php --version
    git --version
    curl.exe --version
}

# A desktop scans every file opened on C: in real time, which a runner may
# not: the state is read here, and played on at the end if it is off.
Measure-Step 'defender' {
    Get-MpComputerStatus | Format-List AMServiceEnabled, AntivirusEnabled, RealTimeProtectionEnabled, OnAccessProtectionEnabled, IsTamperProtected
    Get-MpPreference | Format-List DisableRealtimeMonitoring, ExclusionPath, ExclusionProcess, ExclusionExtension
}

Measure-Step "podman $version from the release archive" {
    Install-Podman $version $work
}

# The machine of the app under Windows is created in user-mode networking
# by the amendment of ADR 0025 at the implementation of #226.
Measure-Step 'machine init' {
    podman machine init --user-mode-networking
}

Measure-Step 'machine start' {
    podman machine start
}

Measure-Step 'machine resources' {
    podman machine inspect
    Invoke-InMachine 'id; echo "HOME=$HOME"; nproc; free -m; uname -r; df -h "$HOME" /mnt/c; mount | grep -E " on (/|/mnt/c) "'
    Invoke-Wsl --list --verbose
}

$machineHome = "$(Invoke-InMachine 'printf "%s\n" "$HOME"' | Select-Object -Last 1)".Trim()
if ($machineHome -notmatch '^/') { $machineHome = '/home/user' }
$machineProject = "$machineHome/bench225/laravel"
Write-Log "machine home $machineHome, project in the machine $machineProject"

$placements = @(
    @{ Name = 'A'; Root = $mountedProject; User = ''; Mounts = "-v '${mountedProject}:${mountedProject}'" }
    @{ Name = 'B'; Root = $mountedProject; User = ''; Mounts = "-v '${mountedProject}:${mountedProject}' -v 'bench225-vendor:${mountedProject}/vendor'" }
    # Rootless, the user of the image maps to a subordinate uid that owns
    # nothing of a tree the machine user owns: the member runs as root of the
    # container, the user of the machine, as under Linux by ADR 0014.
    @{ Name = 'C'; Root = $machineProject; User = '--user 0:0'; Mounts = "-v '${machineProject}:${machineProject}'" }
)

Measure-Step 'images' {
    foreach ($image in $cliImage, $alpineImage, $memberImage) { Invoke-Pull $image }
}

Measure-Step 'a laravel project on C:' {
    New-Item -ItemType Directory -Force -Path (Split-Path $project) | Out-Null
    # The PHP of the runner lacks fileinfo, and it only fetches the tree: the
    # PHP that reads it is the one of the container.
    composer create-project laravel/laravel $project --no-interaction --prefer-dist --no-scripts --no-progress --ignore-platform-req=ext-fileinfo
    # No database: sessions and cache on files, which a request writes.
    $settings = @{
        APP_KEY = 'base64:' + [Convert]::ToBase64String([Security.Cryptography.RandomNumberGenerator]::GetBytes(32))
        APP_ENV = 'local'
        APP_DEBUG = 'true'
        SESSION_DRIVER = 'file'
        CACHE_STORE = 'file'
        QUEUE_CONNECTION = 'sync'
    }
    $lines = foreach ($line in Get-Content (Join-Path $project '.env.example')) {
        foreach ($key in $settings.Keys) {
            if ($line -match "^$key=") { $line = "$key=$($settings[$key])" }
        }
        $line
    }
    [IO.File]::WriteAllText((Join-Path $project '.env'), ($lines -join "`n") + "`n")
    Copy-Item (Join-Path $PSScriptRoot 'opcache-status.php') (Join-Path $project 'public\bench225-opcache.php')
    git -C $project init --quiet
    git -C $project config core.autocrlf false
    git -C $project add --all
    git -C $project -c user.name=bench225 -c user.email=bench225@localhost commit --quiet -m 'Laravel of the placement bench'
    "files on the host: $((Get-ChildItem $project -Recurse -File -Force).Count)"
    "mounted as $mountedProject"
}

Measure-Step 'placement A, the measures of #148' {
    Invoke-InMachine "podman run --rm $($placements[0].Mounts) -v '${benchDir}:/bench:ro' $cliImage sh /bench/placement-cli.sh A '$mountedProject'"
}

# The volume is filled from the tree on C: once, as a switch would fill it.
Measure-Step 'placement B, vendor into a volume' {
    Invoke-InMachine 'podman volume create bench225-vendor'
    Measure-Round B fill-vendor {
        Invoke-InMachine "podman run --rm -v '${mountedProject}:${mountedProject}' -v bench225-vendor:/vendor $alpineImage cp -a '$mountedProject/vendor/.' /vendor/"
    }
    Invoke-InMachine "podman run --rm -v bench225-vendor:/vendor $alpineImage sh -c 'find /vendor -type f | wc -l'"
}

Measure-Step 'placement B, the measures of #148' {
    Invoke-InMachine "podman run --rm $($placements[1].Mounts) -v '${benchDir}:/bench:ro' $cliImage sh /bench/placement-cli.sh B '$mountedProject'"
}

# The copy keeps the modes WSL gives every file of a drive, rwxrwxrwx: they
# are brought back to those of a clone, so the tree is one a user would have.
Measure-Step 'placement C, the tree into the machine' {
    Measure-Round C copy-in {
        Invoke-InMachine "mkdir -p '$machineHome/bench225' && cp -a '$mountedProject' '$machineHome/bench225/' && chmod -R u=rwX,go=rX '$machineProject'"
    }
    Invoke-InMachine "find '$machineProject' -type f | wc -l; stat -c '%U:%G %a %n' '$machineProject' '$machineProject/storage' '$machineProject/artisan'"
}

Measure-Step 'placement C, the measures of #148' {
    Invoke-InMachine "podman run --rm $($placements[2].Mounts) -v '${benchDir}:/bench:ro' $cliImage sh /bench/placement-cli.sh C '$machineProject'"
}

# What C costs the member as the app renders it on the Machine channel, with
# the user of the image.
Measure-Step 'placement C, the user of the image' {
    Invoke-InMachine @"
rm -f '$machineProject'/storage/framework/views/*.php
podman run -d --name bench225-c-image-user -p 127.0.0.1:18299:8080 $($placements[2].Mounts) -e APP_BASE_DIR='$machineProject' -e 'CADDY_SERVER_ROOT="$machineProject/public"' -e PHP_OPCACHE_VALIDATE_TIMESTAMPS=1 $memberImage
"@
    Wait-Http 18299
    curl.exe --silent --max-time 120 --output (Join-Path $LogDir 'c-image-user.html') --write-out "status %{http_code}`n" 'http://127.0.0.1:18299/'
    Select-String -Path (Join-Path $LogDir 'c-image-user.html') -Pattern 'Permission denied|failed to open stream' | Select-Object -First 3 | ForEach-Object { $_.Line.Trim() } | ForEach-Object { $_.Substring(0, [Math]::Min(300, $_.Length)) }
    Invoke-InMachine 'podman logs --tail 20 bench225-c-image-user 2>&1; podman rm --force bench225-c-image-user'
}

$port = 18225
foreach ($placement in $placements) {
    foreach ($opcache in 0, 1) {
        $label = "$($placement.Name)-opcache-$(if ($opcache) { 'on' } else { 'off' })"
        Measure-Step "placement $label, http" {
            Measure-Http $placement $opcache $label $port
        }
        $port++
    }
}

$uncProject = $null
foreach ($prefix in "\\wsl.localhost\$distribution", "\\wsl$\$distribution") {
    $candidate = $prefix + $machineProject.Replace('/', '\')
    if (Test-Path -LiteralPath $candidate) {
        $uncProject = $candidate
        break
    }
}
Write-Log "the tree of C from Windows: $uncProject"
$windowsTrees = [System.Collections.Generic.List[hashtable]]::new()
$windowsTrees.Add(@{ Name = 'A'; Path = $project })
if ($uncProject) { $windowsTrees.Add(@{ Name = 'C'; Path = $uncProject }) }

# The Native mode of a project is the PHP of Windows reading its tree. B
# shares the tree of A on this side.
foreach ($tree in $windowsTrees) {
    Measure-Step "placement $($tree.Name), from Windows" {
        foreach ($round in 1..3) {
            Measure-Round $tree.Name native-read-tree { php (Join-Path $PSScriptRoot 'read-project.php') $tree.Path }
        }
        foreach ($round in 1..3) {
            Measure-Round $tree.Name native-artisan-version { php (Join-Path $tree.Path 'artisan') --version }
        }
        foreach ($round in 1..3) {
            Measure-Round $tree.Name editor-read-tree { Read-Tree $tree.Path }
        }
        foreach ($round in 1..3) {
            Measure-Round $tree.Name git-status { git -c safe.directory=* -C $tree.Path status --porcelain }
        }
    }
}

Measure-Step 'native watchers' {
    $routes = 'routes/web.php'
    Test-Watcher A from-windows $project { Add-Content -Path (Join-Path $project $routes) -Value '// bench225' }
    Test-Watcher A from-machine $project { Invoke-InMachine "echo '// bench225' >> '$mountedProject/$routes'" }
    if ($uncProject) {
        Test-Watcher C from-windows $uncProject { Add-Content -Path (Join-Path $uncProject $routes) -Value '// bench225' }
        Test-Watcher C from-machine $uncProject { Invoke-InMachine "echo '// bench225' >> '$machineProject/$routes'" }
    }
}

# The runner excludes C:\ and D:\ from Microsoft Defender and turns its
# real-time protection off, which a desktop does not. Both are undone for
# placement A, which a desktop scans at every file the member opens.
function Set-RealTimeProtection([bool] $on) {
    if ($on) {
        Remove-MpPreference -ExclusionPath 'C:\'
        Set-MpPreference -DisableRealtimeMonitoring $false
    } else {
        Set-MpPreference -DisableRealtimeMonitoring $true
        Add-MpPreference -ExclusionPath 'C:\'
    }
    Start-Sleep -Seconds 10
    Get-MpComputerStatus | Format-List RealTimeProtectionEnabled, OnAccessProtectionEnabled
    Get-MpPreference | Format-List DisableRealtimeMonitoring, ExclusionPath
}

# Placement A again, the label saying what differs from the first round.
function Measure-PlacementA([string] $label, [int] $port) {
    Invoke-InMachine "findmnt --noheadings --output FSTYPE,OPTIONS /mnt/c"
    Invoke-InMachine "podman run --rm $($placements[0].Mounts) -v '${benchDir}:/bench:ro' $cliImage sh /bench/placement-cli.sh $label '$mountedProject'"
    Measure-Http $placements[0] 0 "$label-opcache-off" $port
    Measure-Http $placements[0] 1 "$label-opcache-on" ($port + 1)
    foreach ($round in 1..3) {
        Measure-Round $label native-artisan-version { php (Join-Path $project 'artisan') --version }
    }
}

$protected = $false
Measure-Step 'placement A with real-time protection on' {
    Set-RealTimeProtection $true
    $script:protected = (Get-MpComputerStatus).RealTimeProtectionEnabled
    if ($protected) {
        Measure-PlacementA 'A-defender' 18240
    } else {
        'real-time protection stays off: nothing measured'
    }
}

# WSL can serve the drives over virtiofs rather than 9p, a setting of
# .wslconfig that the documentation calls experimental and that holds for
# every distribution of the user. It takes effect at the next start of WSL.
$wslConfig = Join-Path $env:USERPROFILE '.wslconfig'
Measure-Step 'virtiofs for the drives' {
    if (Test-Path $wslConfig) { "existing .wslconfig:"; Get-Content $wslConfig }
    Add-Content -Path $wslConfig -Value "`n[wsl2]`nvirtiofs=true"
    Get-Content $wslConfig
    podman machine stop
    Invoke-Wsl --shutdown
    podman machine start
    Invoke-InMachine 'findmnt --noheadings --output TARGET,SOURCE,FSTYPE,OPTIONS /mnt/c'
}

$transport = "$(Invoke-InMachine 'findmnt --noheadings --output FSTYPE /mnt/c' | Select-Object -Last 1)".Trim()
Write-Log "the drives are served over $transport"
if ($transport -and $transport -ne '9p') {
    if ($protected) {
        Measure-Step "placement A over $transport, real-time protection on" {
            Measure-PlacementA "A-$transport-defender" 18250
        }
        Measure-Step 'real-time protection back off' {
            Set-RealTimeProtection $false
        }
    }
    Measure-Step "placement A over $transport" {
        Measure-PlacementA "A-$transport" 18260
        Test-Watcher "A-$transport" from-windows $project { Add-Content -Path (Join-Path $project 'routes\web.php') -Value '// bench225' }
        Test-Watcher "A-$transport" from-machine $project { Invoke-InMachine "echo '// bench225' >> '$mountedProject/routes/web.php'" }
    }
}

Measure-Step 'machine removal' {
    podman machine stop
    podman machine rm --force
}

$results = foreach ($line in Get-Content $log) {
    if ($line -match '^RESULT (\S+) (\S+) ([0-9.]+)(?: (.*))?$') {
        [pscustomobject]@{
            Placement = $Matches[1]
            Measure = $Matches[2]
            Seconds = [double]::Parse($Matches[3], $invariant)
            Note = $Matches[4]
        }
    }
}
$table = foreach ($group in $results | Group-Object Placement, Measure) {
    $values = @($group.Group.Seconds | Sort-Object)
    $count = $values.Count
    $median = if ($count % 2) { $values[($count - 1) / 2] } else { ($values[$count / 2 - 1] + $values[$count / 2]) / 2 }
    $notes = ($group.Group.Note | Where-Object { $_ } | Sort-Object -Unique) -join ', '
    $first = $group.Group[0]
    '| {0} | {1} | {2} | {3} | {4} | {5} | {6} |' -f $first.Placement, $first.Measure, $count,
        $values[0].ToString('f3', $invariant), $median.ToString('f3', $invariant), $values[-1].ToString('f3', $invariant), $notes
}
$watches = Get-Content $log | Where-Object { $_ -match '^WATCH ' } | ForEach-Object { "- $_" }

@(
    "## Windows placement bench, Podman $version"
    ''
    '| Placement | Measure | Rounds | Min s | Median s | Max s | Notes |'
    '| --------- | ------- | ------ | ----- | -------- | ----- | ----- |'
) + $table + @(
    ''
    '### Native watchers'
    ''
) + $watches + @(
    ''
    '### Steps'
    ''
    '| Measure | Exit | Time |'
    '| ------- | ---- | ---- |'
) + $rows | Set-Content $summary
Get-Content $summary

# The bench measures and never judges: its exit code only says it ran through.
exit 0
