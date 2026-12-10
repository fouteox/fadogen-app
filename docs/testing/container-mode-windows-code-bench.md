# The Container mode code under Windows

Bench of 2026-12-08 and 2026-12-09 for issue [#233](https://github.com/fouteox/fadogen-app/issues/233). The bench of [#148](container-mode-windows-wsl-bench.md) played scripts, and no line of Fadogen ran under Windows. This one runs the app's own gestures under a real `AppState`, as [#192](https://github.com/fouteox/fadogen-app/issues/192) did for Linux in [the Linux code bench](container-mode-linux-code-bench.md): the Engine detection, the Machine created and started by the app, the Units deposited through `podman machine ssh`, a Laravel project on `C:` switched into its pod, the write probe, the data copies both ways, the launch pass, the Proxy local and the return to the Native mode. It plays them over 9p, the default transport of WSL, then again over virtiofs, the two transports [the placement bench](container-mode-windows-placement-bench.md) measured.

Each claim cites a line of run 10, as "l. 574". Its log is in [`windows-code-bench-runs/`](windows-code-bench-runs/) as the script wrote it, line endings aside.

## What it found

Read this first.

- **The Container mode code runs under Windows, over 9p and over virtiofs.** Every step of run 10 passed, with a pod that carries a database, a cache, a Typesense member and a Garage member: entry, probe, reads and writes from the pod, launch pass, Proxy local, return and native read, l. 558-805.
- **Four defects, each decided in its own issue and fixed.**
  - [#490](https://github.com/fouteox/fadogen-app/issues/490): the native PHP of Windows loaded its `php.ini` twice. Fixed by PR #492.
  - [#491](https://github.com/fouteox/fadogen-app/issues/491): a port held by the System process was blamed on HTTP.sys alone. Fixed by PR #493.
  - [#494](https://github.com/fouteox/fadogen-app/issues/494): Garage refused its second initialization. Fixed by PR #495.
  - [#496](https://github.com/fouteox/fadogen-app/issues/496): a Garage member that failed held back the data copy of the gesture. Fixed by PR #497.
- **The write probe of the code is byte exact over both transports, so the `0D-0A` of #148 came from PowerShell.** `probe.rs` accepts the file only when its content equals the token, and it passes over 9p, l. 594, and over virtiofs, l. 723. The two bytes the bench of #148 read after the token were the line ending PowerShell adds when it pipes a string to a native command, which the code never does.
- **The native MariaDB sees a pod as `localhost`, reached through `192.168.127.254`.** l. 602 and 731. A grant for `localhost` is what a pod needs, the same as a native client.
- **`REMOTE_ADDR` is the peer the server sees.** Straight to the published port, the pod sees `10.89.0.2`, l. 603 and 732. Through the Proxy local it sees `127.0.0.1`, l. 661 and 785.
- **The transport warning of #229 shows over 9p and only there.** The entry, the transport read and the launch pass report `DrivesOver9p` with the `.wslconfig` setting and the commands to run, l. 584, 590 and 656. Over virtiofs they report nothing, l. 714, 719 and 780, and the warning clears once no project is left in the Container mode, l. 674.
- **virtiofs divides the first request by four and the warm ones by four to ten.** Measured with OPcache on, as every pod runs since #481. See the timings below.

## Running the bench

The workflow is `.github/workflows/windows-code-bench.yml`, on dispatch only, with `podman_version` as its one input, 6.1.2 by default:

```
gh api -X POST repos/fouteox/fadogen-app/actions/workflows/windows-code-bench.yml/dispatches -f ref=main -f 'inputs[podman_version]=6.1.2'
```

It runs `scripts/testing/windows-wsl-bench/code.ps1` on a disposable `windows-2025` runner, in about fifteen minutes with the Rust cache of the Cross-target workflow. Every step logs its outcome and the script goes on, then fails at the end with the list of what failed. The artifact `windows-code-bench-<podman_version>` holds `bench.log`, `summary.md` and the whole output of each test.

The gestures are the ignored tests of `src-tauri/src/commands/services/mode/windows_bench_tests.rs`, one cargo process per step, like an app relaunched between gestures. They refuse any host but a hosted runner whose script set `FADOGEN_DISPOSABLE_WINDOWS_BENCH=1`. Up to run 11 the tests opened the Container mode to Windows for their own process, through a portal that existed under `cfg(test)` only. Since [#234](https://github.com/fouteox/fadogen-app/issues/234), `supports_container_mode` accepts Windows in every build, and the tests reach the mode as the app does. See [the opening by #234](#the-opening-by-234).

A holder test installs the native PHP 8.4, MariaDB 11 and Redis 8 through the app and keeps them up for the whole bench, as the running app does, l. 62-124. The bench installs Caddy 2.11.8 itself, its SHA-512 checked against the release, l. 127-131, since the workflow stubs the bundled resources.

| Run | Id          | Outcome                                                                                  |
| --- | ----------- | ---------------------------------------------------------------------------------------- |
| 1   | 48151439190 | Cancelled: an orphan `php-cgi` held the job's output pipe for 70 minutes                 |
| 2   | 48168216455 | Failed: port 80 held by IIS, Caddy missing, `php.ini` loaded twice                       |
| 3   | 48170939908 | Failed: `php.ini` loaded twice, #490                                                     |
| 4   | 48174198376 | Cancelled by a push                                                                      |
| 5   | 48176521637 | Passed, without members                                                                  |
| 6   | 48188886778 | Passed, without members                                                                  |
| 7   |             | Cancelled by a push                                                                      |
| 8   | 48194852034 | Failed: #494, which led to #496                                                          |
| 9   | 48199249416 | Lost: the hosted runner lost communication with the server after 55 minutes, no log kept |
| 10  | 48207472877 | Passed, every step, with members                                                         |
| 11  | 48279465963 | Passed, with the check that the native MariaDB sees the pod as `localhost`               |
| 12  | 48280193062 | Passed, without the portal, on the Podman client 6.1.2                                   |
| 13  | 48280198098 | Passed, without the portal, on the Podman client 5.4.2                                   |

The full Rust suite runs under Windows in the Cross-target workflow on each pull request. On the head of run 10, `cargo test --workspace` passed in run 48207482896, job `rust (windows)`: 1594 tests of the library passed, none failed and 37 were ignored, then those of the other crates.

## The host

- Windows Server 2025 Datacenter, build 26100, 4 logical processors and 16 GiB, l. 3-7. The profile is `C:\Users\runneradmin`, l. 9. WSL 3.0.5 and its kernel 6.18.58.1, l. 10-11.
- cargo 1.100.1, l. 17. The PHP of the runner is 8.5.13 with Composer 2.11.3, l. 18-23, and serves only to create the project.
- The Windows client of Podman 6.1.2 from the release archive, its SHA-256 checked, l. 28-34. The app creates the Machine itself at the first entry, rootless and in user-mode networking.
- The project is `laravel/laravel` 13.11.0 created at `C:\Users\runneradmin\Sites\benchmaria`, l. 158-160, with `league/flysystem-aws-s3-v3` for its S3 disk, l. 533, 12926 files on the host, l. 534. Its `.env` names the native MariaDB and Redis, l. 535-545, Typesense for Scout and Garage for S3, all on loopback.

## Steps

Each round runs once over 9p, then once over virtiofs after `virtiofs=true` in the `[wsl2]` section of `.wslconfig` and `wsl --shutdown`, l. 681-696.

| Step               | What it checks                                                                                     | 9p         | virtiofs   |
| ------------------ | -------------------------------------------------------------------------------------------------- | ---------- | ---------- |
| Enter              | The gesture lands, every Unit is active, port 20000 published                                      | l. 574-585 | l. 704-715 |
| Drive transport    | The transport the app reads, and its warning                                                       | l. 590     | l. 719     |
| Write probe        | The token the member writes on `C:` reads back byte for byte                                       | l. 594     | l. 723     |
| Read from the pod  | The native rows and cache key were copied in, PHP 8.4, the peers                                   | l. 599-606 | l. 728-735 |
| Write from the pod | A file the pod writes lands on `C:`                                                                | l. 609-610 | l. 738-739 |
| Members            | Typesense is healthy and finds each round's document, Garage lists and returns each round's object | l. 613     | l. 742     |
| Launch pass        | A relaunch finds the pod serving and owing nothing                                                 | l. 645     | l. 770     |
| Proxy local        | The site answers through Caddy, `REMOTE_ADDR` is loopback                                          | l. 660-661 | l. 784-785 |
| Return             | The plan warns that both members stay in the pod and blocks nothing, the data comes back           | l. 664-671 | l. 788-796 |
| Native read        | The rows and the cache key the pod wrote are on the native side                                    | l. 678     | l. 803     |

## Timings

In seconds, run 10.

| Measure                  | 9p               | virtiofs         | Lines               |
| ------------------------ | ---------------- | ---------------- | ------------------- |
| Enter                    | 184.9            | 41.7             | l. 574, 704         |
| Write probe              | 1.27             | 1.41             | l. 594, 723         |
| First answer of the site | 5.47             | 1.33             | l. 599, 728         |
| Warm requests            | 5.98, 3.48, 1.58 | 0.66, 0.33, 0.34 | l. 604-606, 733-735 |
| Launch pass              | 25.3             | 15.1             | l. 645, 770         |
| Return                   | 14.5             | 17.9             | l. 671, 796         |

The entry over 9p includes what the first entry pays once: creating and starting the Machine, and pulling the images of PHP, MariaDB, Redis, Typesense and Garage. The entry over virtiofs finds them. Over 9p the warm requests keep falling as each thread of FrankenPHP pays its own first read of the tree, as the placement bench saw.

## The members

Windows serves no native Typesense or Garage, so the pod carries both as members, ADR 0025. The bench's `.env` asks for both on loopback as a native project would: `SCOUT_DRIVER=typesense` with `TYPESENSE_HOST=127.0.0.1`, and `AWS_ENDPOINT=http://127.0.0.1:3900` with the fixed key of Fadogen. `scripts/testing/windows-wsl-bench/code-routes.php` adds a route that upserts a document named after the round and searches the collection, then writes an object named after the round to the S3 disk, lists the bucket and reads the object back.

- Over 9p, Typesense answers healthy and finds `pod9p`, Garage lists and returns `bench-pod9p.txt`, l. 613.
- Over virtiofs, after a return to the Native mode and a new entry, both still hold the 9p round beside the new one, l. 742. The member volumes survive a return and a new entry.
- The return plan warns `SharedServiceUnavailable` for Typesense and for Garage, and blocks nothing, l. 664 and 788. The project's index and objects stay in the pod.

## The defects

### #490, the native `php.ini` loaded twice

Windows PHP read the `php.ini` beside its binary as its main file, then again through `PHP_INI_SCAN_DIR`, which named the same directory. Every extension loaded twice, and every native command printed one warning per extension before its own output: runs 2 and 3. The app now runs it with `PHPRC=<dir>` and `PHP_INI_SCAN_DIR=<dir>\conf.d\`. One `php.ini` is loaded and `conf.d` is scanned, with no extra file, l. 547-551.

### #491, a port held by System

The runner runs IIS. W3SVC and WAS listen on port 80 through HTTP.sys, and Windows reports the listener as System, PID 4, l. 139-155. The app blamed HTTP.sys alone, while System owns every kernel server. The error now says that System holds the port, names the running programs known to serve through HTTP.sys as what runs, never as the holder, and gives the `netsh` command that lists each registration, l. 133-135. No documented API maps a port to the program that registered it with HTTP.sys. The bench then stops W3SVC and WAS to free the port for the Proxy local.

### #494, Garage refused its second initialization

The initialization runs at every gesture and launch that starts Garage. On an initialized node, Garage v2.4.1 answers `layout assign` with the same values by saying it staged a change, stages none, and `layout show` prints no version to apply. The app then applied version 1, which Garage refuses as `Invalid new layout version`. Run 8 failed its first launch pass and its second entry on it. The app now applies a layout only when Garage stages one. In run 10 the launch passes and the second entry pass, l. 645, 704 and 770.

### #496, a Garage failure held back the copy

In run 8, the second entry failed at the Garage member after the pod was up, and the gesture skipped the data copy. The pod served what its volumes held from the previous round, the bench wrote a row through it, and the next launch replayed the owed copy over that row. The gesture now copies as soon as the database identity is reconciled, before the Garage member. What a pod receives while a copy is owed stays the accepted price of ADR 0025, amendment of #205.

## Traps of the runner

- **A native child inherits the pipe of PowerShell.** The native PHP and the Proxy local outlive the test that started them, as the app leaves them, and under Windows they inherit its handles. In run 1 an orphan `php-cgi` held the output pipe of the step and the job hung for 70 minutes. Each test now runs through `Start-Process` with its output in files, and a test that outlives its bound is killed with its tree.
- **IIS holds port 80.** See #491 above. A desktop without IIS has nothing there.
- **The bundled resources are stubs.** The workflow stubs `src-tauri/resources/`, so no real Caddy ships with the build. The bench installs the version of `bundled-versions.json` itself.
- **The PHP of the runner lacks `fileinfo`.** Composer creates the project with `--ignore-platform-req=ext-fileinfo` and `--no-scripts`: the PHP of the runner only fetches the tree, which the native PHP of the app and the pod then run.
- **Each step is a new process.** The Caddy and the `php-cgi` of an earlier step are still there when the next one starts, and the app finds and stops them as it does after a crash, l. 746 and 789.
- **A hosted runner can be lost.** Run 9 ended after 55 minutes with "The hosted runner lost communication with the server", without a log or an artifact. Run 10, the same bench on the same code, passed in fifteen minutes.

## The opening by #234

[#234](https://github.com/fouteox/fadogen-app/issues/234) opens the Container mode to Windows, on the model of #193 for Linux: no list of versions and no architecture guard. The Podman floor of 5.4, the WSL probe of #232 and the write probe of the mount guard a host no bench measured, and the user-mode networking warning of #226 names a Machine that cannot reach the native services.

Qualified, on the hosted `windows-2025` runner:

- Windows Server 2025 on build 26100, the build of Windows 11 24H2, x86_64, with WSL 3.0.5.
- The Windows client of Podman 6.1.2, and the floor, 5.4.2, whose `machine init` pulls `machine-os-wsl:5.4`, a Podman 5.6.1 by the bench of #148. Without the portal and without any local fix, run 12 passed every step on 6.1.2 and run 13 on 5.4.2, with Typesense and Garage as members. The log of run 13 is kept in [`windows-code-bench-runs/`](windows-code-bench-runs/run13-48280198098.txt), and the lines this item cites are its own: entry over 9p in 146.2 s and over virtiofs in 32.5 s, l. 550 and 680, first answer in 5.01 s and 1.28 s, l. 575 and 704, the pod seen as `localhost` by the native MariaDB, l. 578 and 707. Starting the Machine again for virtiofs, the 5.4.2 client says it could not start its API proxy and that Podman clients are still able to connect, l. 668-670, and the Machine starts. The app drives the Machine through the `podman` client alone.
- A project on its Windows drive over 9p, the default transport of WSL, and over virtiofs. The app recommends virtiofs for such a project through the warning of #229, and says that Microsoft calls the setting experimental. The price of each transport is in [the placement bench](container-mode-windows-placement-bench.md).
- The native services the pod joins through `192.168.127.254`: MariaDB and Redis, then Typesense and Garage as members of the pod, Windows having no native build of either.

Not qualified: Windows 10, a Windows 11 desktop, arm64, the `mirrored` networking mode of WSL, and the rest of [Not played](#not-played). The maintainer's Windows 11 desktop did not serve.

## Not played

- **A Windows 11 desktop.** The runner is Windows Server 2025 on build 26100, the build of Windows 11 24H2, and is not a desktop.
- **The Windows firewall** and the prompt a desktop shows when a native service listens.
- **A reboot of the host**, and the Machine coming back at the next login.
- **Microsoft Defender in real time.** The runner excludes `C:\` and `D:\` and turns real-time protection off. The placement bench measured its first full read at 200 s instead of 35 s.
- **Windows 10, arm64 and the `mirrored` networking mode of WSL.**
- **A Machine created before Fadogen without user-mode networking.** The app created the Machine here.
- **Mailpit and Reverb reached from a pod.** The bench project sends no mail and broadcasts nothing.
- **MySQL, PostgreSQL and Valkey.** The bench used MariaDB 11 and Redis 8.
- **Octane**, which the Native mode of Windows did not serve at the time of this bench, #487.
- **A Podman client other than 6.1.2.**
