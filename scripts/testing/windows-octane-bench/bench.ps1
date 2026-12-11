# The native Octane of a project on a disposable hosted Windows runner, issue
# #487. The ignored tests of
# src-tauri/src/commands/services/native_octane_windows_bench_tests.rs play
# the gestures of the app under a real AppState: the native PHP and its
# FrankenPHP installed by the app, then a launch that starts the project's
# server and its watcher. This script owns what the app does not do itself:
# the Laravel tree on C:, its edits, the requests and the reads of the
# listeners and the processes.
#
# Usage: bench.ps1 -LogDir <directory>
#
# Every step logs its output and the script goes on: a failed check is
# recorded, the summary lists it, and the script exits 1 at the end.
param(
    [Parameter(Mandatory)] [string] $LogDir
)

$ErrorActionPreference = 'Continue'
$work = Join-Path $env:RUNNER_TEMP 'bench487'
New-Item -ItemType Directory -Force -Path $LogDir, $work | Out-Null
$log = Join-Path $LogDir 'bench.log'
$summary = Join-Path $LogDir 'summary.md'
$rows = [System.Collections.Generic.List[string]]::new()
$failures = [System.Collections.Generic.List[string]]::new()

. (Join-Path $PSScriptRoot '..\windows-wsl-bench\common.ps1')

$crate = (Resolve-Path (Join-Path $PSScriptRoot '..\..\..\src-tauri')).Path
$tests = 'commands::services::native_octane::windows_bench_tests'
$projectName = 'benchoctane'
$project = Join-Path $env:USERPROFILE "Sites\$projectName"
$data = Join-Path $work 'app'
$release = Join-Path $work 'release'
$env:FADOGEN_DISPOSABLE_WINDOWS_BENCH = '1'
$env:FADOGEN_WINDOWS_BENCH_DATA = $data
$env:FADOGEN_WINDOWS_BENCH_PROJECT = $project
$env:FADOGEN_WINDOWS_BENCH_NAME = $projectName
$env:FADOGEN_WINDOWS_BENCH_RELEASE = $release
$env:CARGO_PROFILE_DEV_DEBUG = '0'
$env:CARGO_PROFILE_TEST_DEBUG = '0'
$env:CARGO_INCREMENTAL = '0'

function Add-Failure([string] $what) {
    $failures.Add($what)
    "FAILED $what"
}

# Measure-Step of common.ps1, where a step that throws also fails the bench.
function Invoke-Step([string] $stepName, [scriptblock] $stepBody) {
    Measure-Step $stepName {
        try {
            & $stepBody
        } catch {
            Add-Failure "$stepName threw: $_"
        }
    }
}

# Runs one ignored test of the bench to its end, its whole output in files
# of its own, and returns the lines it printed for the bench.
function Invoke-BenchTest([string] $test, [int] $minutes = 20) {
    $out = Join-Path $LogDir "$test.log"
    $err = Join-Path $LogDir "$test.err"
    $process = Start-Process -FilePath cargo -WorkingDirectory $crate -NoNewWindow -PassThru `
        -RedirectStandardOutput $out -RedirectStandardError $err `
        -ArgumentList @('test', '--locked', '--lib', "${tests}::$test", '--', '--ignored', '--nocapture', '--exact')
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

# The value a test printed after `[bench] <key> `, from a log.
function Read-BenchValue([string] $file, [string] $key) {
    $line = Select-String -Path $file -Pattern "^\[bench\] $key (.*)$" | Select-Object -Last 1
    if ($line) { $line.Matches[0].Groups[1].Value.Trim() }
}

# Starts a test that holds the server, as the running app holds it, and
# waits until it says the server runs. Returns its log.
function Start-Holder([string] $name, [string] $test = 'windows_octane_bench_holds_native_octane') {
    Remove-Item $release -ErrorAction SilentlyContinue
    $holderLog = Join-Path $LogDir "$name.log"
    $script:holder = Start-Process -FilePath cargo -WorkingDirectory $crate -NoNewWindow -PassThru `
        -RedirectStandardOutput $holderLog -RedirectStandardError (Join-Path $LogDir "$name.err") `
        -ArgumentList @('test', '--locked', '--lib', "${tests}::$test", '--', '--ignored', '--nocapture', '--exact')
    foreach ($i in 1..240) {
        if (Select-String -Path $holderLog -Pattern 'native octane held|panicked|FAILED' -Quiet -ErrorAction SilentlyContinue) { break }
        Start-Sleep -Seconds 5
    }
    $holderLog
}

# The lines a holder printed for the bench.
function Show-Holder([string] $holderLog) {
    Get-Content $holderLog, ($holderLog -replace '\.log$', '.err') -ErrorAction SilentlyContinue |
        Where-Object { $_ -match '^\[bench\]|panicked|^test result' }
}

# The native PHP the app installed, with the environment its shim gives it.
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

# A request to the server: curl's status code, then its body.
function Invoke-Server([string] $path) {
    $body = Join-Path $work 'body'
    $status = curl.exe -s -m 30 -o $body -w '%{http_code}' "http://127.0.0.1:$script:port$path"
    [pscustomobject]@{ Status = "$status"; Body = (Get-Content $body -Raw -ErrorAction SilentlyContinue) }
}

# The processes of a server: the FrankenPHP and the native PHP of the app.
function Get-ServerProcesses {
    Get-CimInstance Win32_Process |
        Where-Object { $_.Name -in 'frankenphp.exe', 'php-cli.exe' -and "$($_.ExecutablePath)" -like "$data\*" }
}

function Get-Listeners {
    Get-NetTCPConnection -State Listen -LocalPort $script:port, $script:admin -ErrorAction SilentlyContinue
}

Invoke-Step 'a Laravel project with Octane on C:' {
    New-Item -ItemType Directory -Force -Path (Split-Path $project) | Out-Null
    # The PHP of the runner lacks fileinfo, and only fetches the tree: the
    # native PHP of the app runs it.
    composer create-project laravel/laravel $project --no-interaction --prefer-dist --no-scripts --no-progress --ignore-platform-req=ext-fileinfo
    if ($LASTEXITCODE -ne 0) { throw 'composer create-project failed' }
    composer require laravel/octane --working-dir=$project --no-interaction --no-scripts --no-progress --ignore-platform-req=ext-fileinfo
    if ($LASTEXITCODE -ne 0) { throw 'composer require of Octane failed' }
    $settings = [ordered]@{
        APP_NAME = $projectName
        APP_KEY = 'base64:' + [Convert]::ToBase64String([Security.Cryptography.RandomNumberGenerator]::GetBytes(32))
        APP_ENV = 'local'
        APP_DEBUG = 'true'
        SESSION_DRIVER = 'file'
        CACHE_STORE = 'file'
        QUEUE_CONNECTION = 'sync'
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
    Copy-Item (Join-Path $PSScriptRoot 'routes.php') (Join-Path $project 'routes\web.php') -Force
    Copy-Item (Join-Path $PSScriptRoot 'extensions.php') (Join-Path $project 'bench-extensions.php') -Force
    Push-Location $project
    try {
        composer show laravel/octane | Select-String '^versions'
        composer show laravel/framework | Select-String '^versions'
    } finally { Pop-Location }
}

Invoke-Step 'compile the bench' {
    Push-Location $crate
    try { cargo test --locked --lib --no-run 2>&1 | Select-Object -Last 3 } finally { Pop-Location }
    if ($LASTEXITCODE -ne 0) { Add-Failure 'compile the bench' }
}

Invoke-Step 'the native PHP and its FrankenPHP, installed by the app' {
    Invoke-BenchTest windows_octane_bench_installs_php_and_frankenphp
}
$installLog = Join-Path $LogDir 'windows_octane_bench_installs_php_and_frankenphp.log'
$script:phpBinary = Read-BenchValue $installLog 'php binary'
$script:phpConfig = Read-BenchValue $installLog 'php config'
$script:frankenphp = Read-BenchValue $installLog 'frankenphp'
Write-Log "native php $script:phpBinary, configuration $script:phpConfig, frankenphp $script:frankenphp"

Invoke-Step 'the FrankenPHP of the app' {
    & $script:frankenphp version
    & $script:frankenphp build-info | Select-String 'frankenphp|-tags'
    Get-ChildItem (Split-Path $script:frankenphp) | Select-Object -ExpandProperty Name
}

# What `php artisan octane:install` does once, with the FrankenPHP of the app
# first on the PATH, where Octane looks before it offers a download.
Invoke-Step 'octane:install with the FrankenPHP of the app' {
    $path = $env:PATH
    $env:PATH = "$(Split-Path $script:frankenphp);$path"
    try {
        Invoke-NativePhp @('artisan', 'octane:install', '--server=frankenphp', '--no-interaction')
        if ($LASTEXITCODE -ne 0) { Add-Failure 'octane:install' }
    } finally { $env:PATH = $path }
}

Invoke-Step 'a launch starts the server of the project' {
    $holderLog = Start-Holder 'holder'
    Show-Holder $holderLog
    $script:port = Read-BenchValue $holderLog 'native octane held on' | ForEach-Object { $_.Split(' ')[0] }
    $script:admin = Read-BenchValue $holderLog 'native octane held on' | ForEach-Object { $_.Split(' ')[2] }
    "server port $script:port, admin port $script:admin"
    if (-not $script:port) { Add-Failure 'a launch starts the server of the project' }
}

Invoke-Step 'the workers serve the project' {
    $root = Invoke-Server '/'
    "GET / $($root.Status) $($root.Body)"
    $first = Invoke-Server '/bench/worker'
    $second = Invoke-Server '/bench/worker'
    "GET /bench/worker $($first.Status) $($first.Body)"
    "GET /bench/worker $($second.Status) $($second.Body)"
    $a = $first.Body | ConvertFrom-Json -ErrorAction SilentlyContinue
    $b = $second.Body | ConvertFrom-Json -ErrorAction SilentlyContinue
    if ($root.Status -ne '200' -or $root.Body -ne 'home') { Add-Failure 'GET / answers home' }
    if (-not $a -or -not $b -or $a.sapi -ne 'frankenphp' -or $a.zts -ne 1 -or $b.hits -le $a.hits) {
        Add-Failure 'a worker of FrankenPHP answers both requests and keeps its count'
    }
    curl.exe -s -m 10 -D - -o NUL "http://127.0.0.1:$script:port/" | Select-String '^Server:'
}

Invoke-Step 'both ports listen on the loopback only' {
    $listeners = Get-Listeners
    $listeners | ForEach-Object {
        "listening $($_.LocalAddress):$($_.LocalPort) pid $($_.OwningProcess) $((Get-Process -Id $_.OwningProcess -ErrorAction SilentlyContinue).ProcessName)"
    }
    if (-not $listeners) { Add-Failure 'the server listens' }
    $outside = $listeners | Where-Object { $_.LocalAddress -notin '127.0.0.1', '::1' }
    if ($outside) { Add-Failure 'both ports listen on the loopback only' }
    foreach ($port in $script:port, $script:admin) {
        if (-not ($listeners | Where-Object { "$($_.LocalPort)" -eq "$port" })) { Add-Failure "port $port listens" }
    }
}

# The extensions FrankenPHP loads with the php.ini of the native PHP and the
# extension directory of its Caddyfile, against those of the native PHP.
Invoke-Step 'the extensions of the native PHP' {
    $served = (Invoke-Server '/bench/extensions').Body | ConvertFrom-Json -ErrorAction SilentlyContinue
    $native = (Invoke-NativePhp @('bench-extensions.php') | Out-String) | ConvertFrom-Json -ErrorAction SilentlyContinue
    if (-not $served -or -not $native) { Add-Failure 'the extensions read on both sides'; return }
    $servedSet = @($served.extensions + $served.zend | ForEach-Object { $_.ToLower() } | Sort-Object -Unique)
    $nativeSet = @($native.extensions + $native.zend | ForEach-Object { $_.ToLower() } | Sort-Object -Unique)
    "served ($($servedSet.Count)): $($servedSet -join ' ')"
    "native ($($nativeSet.Count)): $($nativeSet -join ' ')"
    $difference = Compare-Object $nativeSet $servedSet
    $difference | ForEach-Object { "$($_.SideIndicator) $($_.InputObject)" }
    # FrankenPHP is its own SAPI: what only it or only the CLI registers is
    # named, any other difference fails.
    $sapi = @('frankenphp')
    $unexpected = $difference | Where-Object { $_.InputObject -notin $sapi }
    if ($unexpected) { Add-Failure 'FrankenPHP loads the extensions of the native PHP' }
}

Invoke-Step 'an edit reloads the workers' {
    $before = Invoke-Server '/bench/edited'
    "before the edit GET /bench/edited $($before.Status)"
    Add-Content (Join-Path $project 'routes\web.php') "`nRoute::get('/bench/edited', fn () => 'edited');"
    $clock = [System.Diagnostics.Stopwatch]::StartNew()
    $after = $null
    foreach ($i in 1..60) {
        $after = Invoke-Server '/bench/edited'
        if ($after.Status -eq '200') { break }
        Start-Sleep -Seconds 1
    }
    "after the edit GET /bench/edited $($after.Status) $($after.Body) in $('{0:n1}' -f $clock.Elapsed.TotalSeconds) s"
    if ($before.Status -ne '404' -or $after.Status -ne '200' -or $after.Body -ne 'edited') {
        Add-Failure 'an edit reloads the workers'
    }
}

Invoke-Step 'the processes of the server' {
    Get-ServerProcesses | Format-Table ProcessId, ParentProcessId, Name, ExecutablePath -AutoSize -Wrap | Out-String -Width 240
    if (-not (Get-ServerProcesses | Where-Object Name -eq 'frankenphp.exe')) { Add-Failure 'the FrankenPHP of the app serves' }
}

Invoke-Step 'a stop leaves no process and frees both ports' {
    New-Item -ItemType File -Force -Path $release | Out-Null
    if ($script:holder) { $script:holder | Wait-Process -Timeout 120 -ErrorAction SilentlyContinue }
    Show-Holder (Join-Path $LogDir 'holder.log')
    Get-ServerProcesses | ForEach-Object { "left $($_.ProcessId) $($_.Name)" }
    if (Get-ServerProcesses) { Add-Failure 'a stop leaves no process' }
    if (Get-Listeners) { Add-Failure 'a stop frees both ports' }
}

# The app killed without its shutdown: the job of the server closes with
# it, and nothing of the server stays.
Invoke-Step 'a killed app leaves no server' {
    $holderLog = Start-Holder 'killed'
    Show-Holder $holderLog
    $testProcess = Read-BenchValue $holderLog 'pid'
    if (-not $testProcess) { Add-Failure 'the server starts again'; return }
    Get-ServerProcesses | ForEach-Object { "running $($_.ProcessId) $($_.Name)" }
    "killing the test process $testProcess alone"
    Stop-Process -Id $testProcess -Force
    foreach ($i in 1..20) {
        if (-not (Get-ServerProcesses) -and -not (Get-Listeners)) { break }
        Start-Sleep -Milliseconds 500
    }
    Get-ServerProcesses | ForEach-Object { "left $($_.ProcessId) $($_.Name)" }
    if (Get-ServerProcesses) { Add-Failure 'a killed app leaves no process' }
    if (Get-Listeners) { Add-Failure 'a killed app leaves no port held' }
    New-Item -ItemType File -Force -Path $release | Out-Null
    if ($script:holder) { $script:holder | Wait-Process -Timeout 60 -ErrorAction SilentlyContinue }
}

# The PHP version a server runs on, removed: Windows refuses to delete the
# FrankenPHP and the DLLs a running server holds, so the app stops the
# server first, then starts it again on the version its project moves to.
Invoke-Step 'removing the PHP of a running server' {
    $holderLog = Start-Holder 'removal' 'windows_octane_bench_removes_the_php_of_a_running_server'
    Show-Holder $holderLog
    $script:port = Read-BenchValue $holderLog 'native octane held on' | ForEach-Object { $_.Split(' ')[0] }
    if (-not $script:port) {
        Add-Failure 'the removal of the PHP version a server runs on'
    } else {
        $root = Invoke-Server '/'
        "GET / $($root.Status) $($root.Body)"
        if ($root.Status -ne '200' -or $root.Body -ne 'home') { Add-Failure 'the server answers again after the removal' }
        $servers = Get-ServerProcesses
        $servers | ForEach-Object { "running $($_.ProcessId) $($_.ExecutablePath)" }
        if (-not $servers) { Add-Failure 'a server runs again after the removal' }
        if ($servers | Where-Object { "$($_.ExecutablePath)" -like "$data\bin\php85*" }) {
            Add-Failure 'no server runs from the removed version'
        }
    }
    New-Item -ItemType File -Force -Path $release | Out-Null
    if ($script:holder) { $script:holder | Wait-Process -Timeout 120 -ErrorAction SilentlyContinue }
    Get-ServerProcesses | ForEach-Object { "left $($_.ProcessId) $($_.Name)" }
}

$lines = @('## Windows native Octane bench', '', '| Step | Exit | Time |', '| --- | --- | --- |') + $rows
$lines += ''
if ($failures.Count -eq 0) {
    $lines += 'Every check passed.'
} else {
    $lines += 'Failed:'
    $lines += $failures | ForEach-Object { "- $_" }
}
Set-Content -Path $summary -Value $lines
if ($failures.Count -ne 0) { exit 1 }
