# Fadogen's own Container mode code on a disposable hosted Windows runner,
# issue #233. The ignored tests of
# src-tauri/src/commands/services/mode/windows_bench_tests.rs play the
# gestures of the app under a real AppState: the native services, the
# creation of the WSL Machine, the deposit of the Units over
# `podman machine ssh`, the write probe, the switch of a project into its pod
# and back with its data. This script owns what the app does not do itself:
# Podman, the Laravel tree on C:, the data on either side, the drive
# transport of WSL, and the reads it compares.
#
# The project is played over 9p, the default transport of WSL, then over
# virtiofs, which the user sets in %USERPROFILE%\.wslconfig.
#
# Usage: code.ps1 -LogDir <directory>
# Reads PODMAN_VERSION from the environment.
#
# Every step logs its output and the script goes on: a failed check is
# recorded, the summary lists it, and the script exits 1 at the end.
param(
    [Parameter(Mandatory)] [string] $LogDir
)

$ErrorActionPreference = 'Continue'
$work = Join-Path $env:RUNNER_TEMP 'bench233'
New-Item -ItemType Directory -Force -Path $LogDir, $work | Out-Null
$log = Join-Path $LogDir 'bench.log'
$summary = Join-Path $LogDir 'summary.md'
$rows = [System.Collections.Generic.List[string]]::new()
$failures = [System.Collections.Generic.List[string]]::new()

. (Join-Path $PSScriptRoot 'common.ps1')

$crate = (Resolve-Path (Join-Path $PSScriptRoot '..\..\..\src-tauri')).Path
$tests = 'commands::services::mode::windows_bench_tests'
$projectName = 'benchmaria'
$project = Join-Path $env:USERPROFILE "Sites\$projectName"
$data = Join-Path $work 'app'
$release = Join-Path $work 'release'
$env:FADOGEN_DISPOSABLE_WINDOWS_BENCH = '1'
$env:FADOGEN_WINDOWS_BENCH_DATA = $data
$env:FADOGEN_WINDOWS_BENCH_PROJECT = $project
$env:FADOGEN_WINDOWS_BENCH_NAME = $projectName
$env:FADOGEN_WINDOWS_BENCH_RELEASE = $release
# Valkey has no Windows build on binaries.fadogen.app.
$env:FADOGEN_WINDOWS_BENCH_NATIVES = 'mariadb:11:3306,redis:8:6379'
$env:CARGO_PROFILE_DEV_DEBUG = '0'
$env:CARGO_PROFILE_TEST_DEBUG = '0'
$env:CARGO_INCREMENTAL = '0'

function Add-Failure([string] $what) {
    $failures.Add($what)
    "FAILED $what"
}

# Measure-Step of common.ps1, where a step that throws also fails the bench:
# its checks after the throw never ran. The parameters do not reuse the names
# of Measure-Step's, which the body would otherwise see through dynamic scope.
function Invoke-Step([string] $stepName, [scriptblock] $stepBody) {
    Measure-Step $stepName {
        try {
            & $stepBody
        } catch {
            Add-Failure "$stepName threw: $_"
        }
    }
}

# The log of one test, suffixed with the transport of the round it runs in.
function Get-BenchLog([string] $test, [string] $stream = 'log') {
    $round = if ($env:FADOGEN_WINDOWS_BENCH_TRANSPORT) { "-$env:FADOGEN_WINDOWS_BENCH_TRANSPORT" } else { '' }
    Join-Path $LogDir "$test$round.$stream"
}

# The natives belong to the test that started them, as they belong to the
# running app: it holds them until the release file appears.
function Start-Natives {
    Remove-Item -Force -Path $release -ErrorAction SilentlyContinue
    $holderLog = Join-Path $LogDir 'holder.log'
    Remove-Item -Force -Path $holderLog -ErrorAction SilentlyContinue
    $script:holder = Start-Process -FilePath cargo -WorkingDirectory $crate -NoNewWindow -PassThru `
        -RedirectStandardOutput $holderLog -RedirectStandardError (Join-Path $LogDir 'holder.err') `
        -ArgumentList @('test', '--locked', '--lib', "${tests}::windows_bench_holds_the_native_services", '--', '--ignored', '--nocapture', '--exact')
    foreach ($i in 1..240) {
        if (Select-String -Path $holderLog -Pattern 'natives held|panicked|FAILED' -Quiet -ErrorAction SilentlyContinue) { break }
        Start-Sleep -Seconds 5
    }
    Get-Content $holderLog | Where-Object { $_ -match '^\[bench\]|panicked' }
    if (-not (Select-String -Path $holderLog -Pattern 'natives held' -Quiet)) { Add-Failure 'native services' }
}

function Stop-Natives {
    New-Item -ItemType File -Force -Path $release | Out-Null
    if ($script:holder) { $script:holder | Wait-Process -Timeout 120 -ErrorAction SilentlyContinue }
    Get-Content (Join-Path $LogDir 'holder.log') | Where-Object { $_ -match 'natives released|test result' }
}

# Runs one ignored test of the bench, keeps its whole output in files of its
# own, and returns the lines it printed for the bench. The test writes to the
# files directly: a process it leaves running, the native PHP or the Proxy
# local as the app leaves them, inherits its handles under Windows, and would
# hold a pipe of this script open forever. The wait is on the test process
# alone, bounded, and a test that outlives it is killed with its tree.
function Invoke-BenchTest([string] $test, [int] $minutes = 20) {
    $out = Get-BenchLog $test
    $err = Get-BenchLog $test 'err'
    $process = Start-Process -FilePath cargo -WorkingDirectory $crate -NoNewWindow -PassThru `
        -RedirectStandardOutput $out -RedirectStandardError $err `
        -ArgumentList @('test', '--locked', '--lib', "${tests}::$test", '--', '--ignored', '--nocapture', '--exact')
    # The exit code of a process started this way is only kept once its
    # handle has been read.
    $null = $process.Handle
    $finished = $process.WaitForExit($minutes * 60 * 1000)
    if (-not $finished) {
        taskkill.exe /T /F /PID $process.Id | Out-Null
    }
    Get-Content $out, $err -ErrorAction SilentlyContinue |
        Where-Object { $_ -match '^\[bench\]|^test result|panicked|^thread ''' }
    if (-not $finished) {
        Add-Failure "$test still running after $minutes min"
    } elseif ($process.ExitCode -ne 0) {
        Add-Failure $test
    }
}

# The value a test printed after `[bench] <key> `, from its log.
function Read-BenchValue([string] $test, [string] $key) {
    $line = Select-String -Path (Get-BenchLog $test) -Pattern "^\[bench\] $key (.*)$" | Select-Object -Last 1
    if ($line) { $line.Matches[0].Groups[1].Value.Trim() }
}

# A request from Windows, retried while a pod comes up: curl's status code
# and body, or nothing after the last attempt.
function Invoke-Request([string[]] $curlArgs, [int] $attempts = 30) {
    foreach ($attempt in 1..$attempts) {
        $body = curl.exe -s -m 30 @curlArgs
        if ($LASTEXITCODE -eq 0 -and "$body".StartsWith('{')) { return "$body" }
        Start-Sleep -Seconds 2
    }
}

# The native PHP the app installed, with the environment its shim gives it:
# the main php.ini through PHPRC, the extra files of conf.d through the scan
# directory. The configuration directory is read from what the holder test
# printed.
function Invoke-NativePhp([string[]] $phpArgs) {
    $env:PHPRC = $script:phpConfig
    $env:PHP_INI_SCAN_DIR = "$script:phpConfig\conf.d\"
    try {
        Push-Location $project
        & $script:phpBinary @phpArgs
    } finally {
        Pop-Location
        Remove-Item Env:PHPRC, Env:PHP_INI_SCAN_DIR
    }
}

# The labels earlier rounds gave the members, which the next round finds.
$script:memberRounds = @()

# Enters the Container mode, reads and writes from the pod, through the
# Proxy local, and returns with the data, over the current transport.
function Invoke-RoundTrip([string] $transport) {
    $env:FADOGEN_WINDOWS_BENCH_TRANSPORT = $transport
    Invoke-Step "enter over $transport" {
        Invoke-BenchTest windows_bench_enters_the_container_mode
    }
    Invoke-Step "the drive transport read over $transport" {
        Invoke-BenchTest windows_bench_reads_the_drive_transport
    }
    Invoke-Step "write probe over $transport" {
        Invoke-BenchTest windows_bench_probes_the_project_write
    }
    $port = (Read-BenchValue windows_bench_enters_the_container_mode 'port') -replace '\D', ''
    Write-Log "published port $port"
    Invoke-Step "read from the pod over $transport" {
        $clock = [System.Diagnostics.Stopwatch]::StartNew()
        $read = Invoke-Request @("http://127.0.0.1:$port/bench/read")
        "first answer after $($clock.Elapsed.TotalSeconds) s"
        if (-not $read) { Add-Failure "read from the pod over $transport"; return }
        $read
        $json = $read | ConvertFrom-Json -ErrorAction Stop
        # The peer the database of the pod sees, and the one the native
        # MariaDB sees when the pod reaches it through the host gateway: the
        # pod must arrive as localhost, the host its grants name.
        "db peer seen by the database of the pod: $($json.db_peer)"
        "peer seen by the native MariaDB: $($json.native_db_peer)"
        "remote address seen by the pod: $($json.remote_addr)"
        if ("$($json.native_db_peer)" -notmatch '^192\.168\.127\.254 sees localhost:\d+$') {
            Add-Failure "the pod reaches the native MariaDB through the host gateway over $transport"
        }
        if (-not "$($json.php)".StartsWith('8.4.')) { Add-Failure "PHP 8.4 in the pod over $transport" }
        foreach ($row in 'native-1', 'native-2') {
            if (@($json.rows) -notcontains $row) { Add-Failure "the native row $row copied into the pod over $transport" }
        }
        if ($json.cache -ne 'seeded-natively') { Add-Failure "the native cache key copied into the pod over $transport" }
        foreach ($round in 1..3) {
            $clock.Restart()
            $status = curl.exe -s -m 60 -o NUL -w '%{http_code}' "http://127.0.0.1:$port/bench/serve"
            if ($LASTEXITCODE -ne 0 -or $status -ne '200') {
                Add-Failure "warm request $round over $transport, curl exit $LASTEXITCODE, status $status"
            } else {
                "warm request $round in $($clock.Elapsed.TotalSeconds) s"
            }
        }
    }
    Invoke-Step "write from the pod over $transport" {
        $label = "pod$transport"
        $written = Invoke-Request @("http://127.0.0.1:$port/bench/write/$label") 3
        $written
        $file = Join-Path $project "storage\app\bench-$label.txt"
        if ((Test-Path $file) -and (Get-Content -Raw $file) -eq $label) {
            "the file the pod wrote reads $label on C:"
        } else {
            Add-Failure "a file written by the pod over $transport reaches C:"
        }
    }
    Invoke-Step "the members of the pod over $transport" {
        # Typesense indexes and finds, Garage stores and returns, each
        # through the client a Laravel project uses. What an earlier round
        # wrote is still there: the members keep their volumes across a
        # return to native and a new entry.
        $label = "pod$transport"
        $members = Invoke-Request @("http://127.0.0.1:$port/bench/members/$label") 3
        $members
        if (-not $members) { Add-Failure "the members answer over $transport"; return }
        $json = $members | ConvertFrom-Json -ErrorAction Stop
        if ($json.error) { Add-Failure "the members over ${transport}: $($json.error)"; return }
        if ($json.typesense_health -ne $true) { Add-Failure "the Typesense member is healthy over $transport" }
        if ($json.s3_read -ne $label) { Add-Failure "the Garage member returns the object written over $transport" }
        foreach ($round in $script:memberRounds + $label) {
            if (@($json.typesense_labels) -notcontains $round) { Add-Failure "the Typesense member finds $round over $transport" }
            if (@($json.s3_objects) -notcontains "bench-$round.txt") { Add-Failure "the Garage member lists bench-$round.txt over $transport" }
        }
        $script:memberRounds += $label
    }
    Invoke-Step "launch pass over $transport" {
        Invoke-BenchTest windows_bench_replays_the_launch_pass
    }
    Invoke-Step "through the Proxy local over $transport" {
        # A client that claims another address in either header the image
        # reads reaches PHP with the address of the Proxy local's own client,
        # as natively: issue #457.
        $served = Invoke-Request @('-k', '--resolve', "${projectName}.dev.localhost:443:127.0.0.1",
            '-H', 'CF-Connecting-IP: 203.0.113.7', '-H', 'X-Forwarded-For: 203.0.113.8',
            "https://${projectName}.dev.localhost/bench/read") 10
        $served
        if (-not $served) { Add-Failure "the Proxy local serves the pod over $transport"; return }
        $json = $served | ConvertFrom-Json -ErrorAction Stop
        "REMOTE_ADDR through the Proxy local: $($json.remote_addr)"
        if (-not "$($json.php)".StartsWith('8.4.')) { Add-Failure "PHP 8.4 through the Proxy local over $transport" }
        if ($json.remote_addr -ne '127.0.0.1') { Add-Failure "REMOTE_ADDR through the Proxy local over $transport" }
    }
    Invoke-Step "return over $transport" {
        # The gesture only writes to instances its own process runs, and
        # starts the ones it needs: the holder gives them up for it, then
        # holds them again for the native reads that follow.
        Stop-Natives
        Invoke-BenchTest windows_bench_returns_to_native
        Start-Natives
        # The plan announces both members, which do not come back native,
        # and does not block on them. The key names the plan's type, since
        # the line that times its landing also starts with `plan`.
        $plan = Read-BenchValue windows_bench_returns_to_native 'plan NativeSwitchPlan'
        foreach ($service in 'Typesense', 'Garage') {
            if ("$plan" -notmatch "SharedServiceUnavailable \{ service: $service \}") {
                Add-Failure "the return plan over $transport announces that $service stays in the pod"
            }
        }
    }
    Invoke-Step "read natively after $transport" {
        $native = Invoke-NativePhp @('bench-read.php', "pod$transport") | Out-String
        $native
        $answer = $native -split "`r?`n" | Where-Object { $_.StartsWith('{') } | Select-Object -Last 1
        $json = $answer | ConvertFrom-Json -ErrorAction Stop
        foreach ($row in 'native-1', 'native-2', "pod$transport") {
            if (@($json.rows) -notcontains $row) { Add-Failure "the row $row comes back after $transport" }
        }
        if ($json.native -ne 'seeded-natively') { Add-Failure "the native cache key stays after $transport" }
        if ($json.pod -ne "written-by-pod$transport") { Add-Failure "the cache key the pod wrote over $transport comes back" }
    }
}

Invoke-Step 'host' {
    Get-ComputerInfo -Property OsName, OsVersion, OsBuildNumber, CsNumberOfLogicalProcessors, CsTotalPhysicalMemory | Format-List
    "USERPROFILE $env:USERPROFILE"
    Invoke-Wsl --version
    cargo --version
    php --version
    composer --version
}

Invoke-Step "podman $env:PODMAN_VERSION from the release archive" {
    Install-Podman $env:PODMAN_VERSION $work
}

Invoke-Step 'compile the bench' {
    Push-Location $crate
    try { cargo test --locked --lib --no-run 2>&1 | Select-Object -Last 3 } finally { Pop-Location }
    if ($LASTEXITCODE -ne 0) { Add-Failure 'compile the bench' }
}

Invoke-Step 'the Engine is detected available' {
    Invoke-BenchTest windows_bench_detects_an_available_engine
}

Invoke-Step 'native services' {
    Start-Natives
}
$phpLine = Select-String -Path (Join-Path $LogDir 'holder.log') -Pattern '^\[bench\] php binary (.*)$' | Select-Object -First 1
$configLine = Select-String -Path (Join-Path $LogDir 'holder.log') -Pattern '^\[bench\] php config (.*)$' | Select-Object -First 1
$script:phpBinary = if ($phpLine) { $phpLine.Matches[0].Groups[1].Value.Trim() }
$script:phpConfig = if ($configLine) { $configLine.Matches[0].Groups[1].Value.Trim() }
Write-Log "native php $script:phpBinary, configuration $script:phpConfig"

# The Proxy local the app bundles, at the version of bundled-versions.json,
# checked against the sha512 checksums of its release, where the first launch
# of the app puts it.
Invoke-Step 'the binary of the Proxy local' {
    $version = (Get-Content (Join-Path $PSScriptRoot '..\..\..\bundled-versions.json') -Raw | ConvertFrom-Json).caddy
    $asset = "caddy_${version}_windows_amd64.zip"
    $base = "https://github.com/caddyserver/caddy/releases/download/v$version"
    $archive = Join-Path $work $asset
    $sums = Join-Path $work "caddy_${version}_checksums.txt"
    Invoke-WebRequest "$base/$asset" -OutFile $archive
    Invoke-WebRequest "$base/caddy_${version}_checksums.txt" -OutFile $sums
    $line = Select-String -Path $sums -Pattern "\s$([regex]::Escape($asset))$" | Select-Object -First 1
    $expected = if ($line) { $line.Line.Split(' ')[0] }
    $actual = (Get-FileHash $archive -Algorithm SHA512).Hash.ToLower()
    "sha512 expected $expected"
    "sha512 actual   $actual"
    if (-not $expected -or $expected -ne $actual) { throw "caddy $version does not match the checksum of its release" }
    $unpacked = Join-Path $work 'caddy'
    Expand-Archive $archive -DestinationPath $unpacked -Force
    $bin = Join-Path $data 'bin'
    New-Item -ItemType Directory -Force -Path $bin | Out-Null
    Copy-Item (Join-Path $unpacked 'caddy.exe') (Join-Path $bin 'caddy.exe') -Force
    & (Join-Path $bin 'caddy.exe') version
}

# What the app tells the user while IIS serves port 80 through HTTP.sys,
# before the next step stops it, issue #491: System holds the port, and IIS
# runs here.
Invoke-Step 'the error of a port IIS holds' {
    $w3svc = Get-Service -Name W3SVC -ErrorAction SilentlyContinue
    if (-not $w3svc -or $w3svc.Status -ne 'Running') {
        Add-Failure 'W3SVC runs on the runner, so the error of a port IIS holds is recorded'
        return
    }
    Invoke-BenchTest windows_bench_starts_the_proxy_local_on_a_held_port 10
    $json = Read-BenchValue windows_bench_starts_the_proxy_local_on_a_held_port 'error'
    $refusal = if ($json) { $json | ConvertFrom-Json -ErrorAction Stop }
    if (-not $refusal -or $refusal.kind -ne 'portHeldBySystemWithHttpSysClients' -or
        $refusal.args.port -ne 80 -or $refusal.args.programs -notmatch '\bIIS\b') {
        Add-Failure 'the error of port 80 says System holds it while IIS runs'
    }
}

# The Proxy local binds 80 and 443 on the host, as on a desktop.
Invoke-Step 'ports 80 and 443 for the Proxy local' {
    function Show-Listeners {
        Get-NetTCPConnection -State Listen -LocalPort 80, 443 -ErrorAction SilentlyContinue |
            ForEach-Object { "listening $($_.LocalAddress):$($_.LocalPort) pid $($_.OwningProcess) $((Get-Process -Id $_.OwningProcess -ErrorAction SilentlyContinue).ProcessName)" }
    }
    Show-Listeners
    # A port that System, PID 4, holds belongs to HTTP.sys: its request
    # queues name the process that registered each URL.
    netsh http show servicestate view=requestq verbose=no |
        Select-String -Pattern 'Request queue name|Process IDs|^\s+\d+\s*$|Registered URLs|HTTP://|HTTPS://' |
        ForEach-Object { $_.Line }
    Get-Service -Name W3SVC, WAS, IISADMIN, MsDepSvc, ReportServer, SSDPSRV, WinRM -ErrorAction SilentlyContinue |
        ForEach-Object { "service $($_.Name) $($_.Status)" }
    foreach ($service in 'W3SVC', 'WAS') {
        if (Get-Service -Name $service -ErrorAction SilentlyContinue) { Stop-Service -Name $service -Force }
    }
    if (Get-NetTCPConnection -State Listen -LocalPort 80, 443 -ErrorAction SilentlyContinue) {
        net stop http /y
    }
    Show-Listeners
    if (Get-NetTCPConnection -State Listen -LocalPort 80, 443 -ErrorAction SilentlyContinue) {
        Add-Failure 'ports 80 and 443 free for the Proxy local'
    }
}

Invoke-Step 'a Laravel project on C:' {
    New-Item -ItemType Directory -Force -Path (Split-Path $project) | Out-Null
    # The PHP of the runner lacks fileinfo, and only fetches the tree: the
    # native PHP of the app and the member of the pod read it.
    composer create-project laravel/laravel $project --no-interaction --prefer-dist --no-scripts --no-progress --ignore-platform-req=ext-fileinfo
    # The S3 driver of Laravel, the client a project stores on Garage with.
    Push-Location $project
    try {
        composer require league/flysystem-aws-s3-v3 --no-interaction --no-scripts --no-progress --ignore-platform-req=ext-fileinfo
        if ($LASTEXITCODE -ne 0) { throw 'composer require of the S3 driver failed' }
    } finally { Pop-Location }
    $settings = [ordered]@{
        APP_NAME = $projectName
        APP_KEY = 'base64:' + [Convert]::ToBase64String([Security.Cryptography.RandomNumberGenerator]::GetBytes(32))
        APP_ENV = 'local'
        APP_DEBUG = 'true'
        DB_CONNECTION = 'mariadb'
        DB_HOST = '127.0.0.1'
        DB_PORT = '3306'
        DB_DATABASE = $projectName
        DB_USERNAME = 'root'
        DB_PASSWORD = ''
        CACHE_STORE = 'redis'
        SESSION_DRIVER = 'file'
        QUEUE_CONNECTION = 'sync'
        REDIS_CLIENT = 'phpredis'
        REDIS_HOST = '127.0.0.1'
        REDIS_PORT = '6379'
        # Fadogen's Typesense and Garage, as the generation writes them:
        # Windows serves no native build of either, so the pod carries
        # both as members (ADR 0025).
        SCOUT_DRIVER = 'typesense'
        TYPESENSE_API_KEY = 'fadogen-typesense-key'
        TYPESENSE_HOST = '127.0.0.1'
        TYPESENSE_PORT = '8108'
        TYPESENSE_PROTOCOL = 'http'
        AWS_ACCESS_KEY_ID = 'GK6661646f67656e3067617261'
        AWS_SECRET_ACCESS_KEY = '6661646f67656e67617261676573656372657430303030303030303030303030'
        AWS_DEFAULT_REGION = 'garage'
        AWS_BUCKET = $projectName
        AWS_ENDPOINT = 'http://127.0.0.1:3900'
        AWS_USE_PATH_STYLE_ENDPOINT = 'true'
    }
    $seen = @{}
    $lines = foreach ($line in Get-Content (Join-Path $project '.env.example')) {
        foreach ($key in $settings.Keys) {
            if ($line -match "^#?\s?$key=") { $line = "$key=$($settings[$key])"; $seen[$key] = $true }
        }
        $line
    }
    $lines += foreach ($key in $settings.Keys) { if (-not $seen[$key]) { "$key=$($settings[$key])" } }
    [IO.File]::WriteAllText((Join-Path $project '.env'), ($lines -join "`n") + "`n")
    Copy-Item (Join-Path $PSScriptRoot 'code-routes.php') (Join-Path $project 'routes\web.php') -Force
    Copy-Item (Join-Path $PSScriptRoot 'code-seed.php') (Join-Path $project 'bench-seed.php')
    Copy-Item (Join-Path $PSScriptRoot 'code-read.php') (Join-Path $project 'bench-read.php')
    "files on the host: $((Get-ChildItem $project -Recurse -File -Force).Count)"
    Get-Content (Join-Path $project '.env') | Where-Object { $_ -match '^(DB_|REDIS_|CACHE_STORE)' }
}

# What the native PHP loads with the environment the app gives it: its main
# php.ini and the files of the scan directory, each once.
Invoke-Step 'the configuration of the native PHP' {
    $ini = Invoke-NativePhp @('--ini') 2>&1 | Out-String
    $ini
    if ($ini.Contains('already loaded')) { Add-Failure 'the native PHP loads each extension once' }
}

Invoke-Step 'seed natively' {
    $seed = Invoke-NativePhp @('bench-seed.php') | Out-String
    $seed
    if (-not $seed.Contains('rows=2')) { Add-Failure 'seed natively' }
}

Invoke-RoundTrip '9p'

# The setting #229 names, applied the way its warning tells the user.
Invoke-Step 'virtiofs for the drives' {
    $wslConfig = Join-Path $env:USERPROFILE '.wslconfig'
    if (Test-Path $wslConfig) { Get-Content $wslConfig }
    Add-Content -Path $wslConfig -Value "`n[wsl2]`nvirtiofs=true"
    Invoke-Wsl --shutdown
    podman machine start
    $transport = "$(Invoke-InMachine 'findmnt --noheadings --output FSTYPE /mnt/c' | Select-Object -Last 1)".Trim()
    "the drives are served over $transport"
    if ($transport -ne 'virtiofs') { Add-Failure 'virtiofs for the drives' }
}

Invoke-RoundTrip 'virtiofs'

Invoke-Step 'release the natives' {
    Stop-Natives
}

$lines = @('## Windows code bench', '', '| Step | Exit | Time |', '| --- | --- | --- |') + $rows
$lines += ''
if ($failures.Count -eq 0) {
    $lines += 'Every check passed.'
} else {
    $lines += 'Failed:'
    $lines += $failures | ForEach-Object { "- $_" }
}
Set-Content -Path $summary -Value $lines
if ($failures.Count -ne 0) { exit 1 }
