# Where a Container-mode project lives under Windows

Bench of 2026-12-08 for issue [#225](https://github.com/fouteox/fadogen-app/issues/225). The bench of [#148](container-mode-windows-wsl-bench.md#latence-à-travers-le-montage) found a Laravel read through the 9p mount of its drive about forty-five times slower than from the filesystem of the Podman machine, and left the place of the project as a decision to take before any mount ticket. This bench measures the three placements the issue names, with a real HTTP request in each, and what each costs the Windows side. The decision it supports is the amendment of 2026-12-08 of [ADR 0014](../adr/0014-serveur-web-dans-le-pod-et-chemin-identique.md).

No line of `src-tauri/src/` ran. Everything below is played by `scripts/testing/windows-wsl-bench/placement.ps1` through the Windows placement bench workflow, `.github/workflows/windows-placement-bench.yml`, on a disposable hosted runner. Each claim cites its run and line, as "run 2, l. 597". The two logs are in [`windows-placement-bench-runs/`](windows-placement-bench-runs/) as the script wrote them, line endings aside. Run 1 played the three placements, run 2 played them again, then placement A with Microsoft Defender as a desktop runs it and over the virtiofs transport of WSL. Where both runs measured the same thing, they agree to within a few percent, and the lines cited are those of run 2, which are the same in run 1 up to l. 960.

## What it changes

Read this first.

- **WSL serves the drives over virtiofs when asked, and it divides the cost of the mount by four to five.** `virtiofs=true` in the `[wsl2]` section of `%USERPROFILE%\.wslconfig`, after `wsl --shutdown`, and `/mnt/c` comes back as `virtiofs` instead of `9p`: run 2, l. 1090-1121. On the same tree, `php artisan --version` drops from 5.9 s to 1.26 s, a request served with OPcache off from 2.3 s to 0.59 s, and one served with OPcache on and spaced past its revalidation from 1.70 s to 0.35 s. Microsoft's [documentation of `.wslconfig`](https://learn.microsoft.com/windows/wsl/wsl-config) calls the setting experimental, its default is `false`, and it holds for every distribution of the user.
- **The member serves without OPcache, which native PHP-FPM has.** Turning it on cuts a warm request on the drive from 2.3 s to 0.15 s over 9p and from 0.64 s to 0.067 s over virtiofs. This is its own decision, issue [#481](https://github.com/fouteox/fadogen-app/issues/481).
- **A tree in the machine is fast in the pod and blind from Windows.** A native watcher on `\\wsl.localhost\podman-machine-default\home\user\bench225\laravel` hears no write in 15 s, made from Windows or from the machine: run 2, l. 958-959. Vite and the Octane watcher of ADR 0018 would never see an edit.
- **Defender scans a tree once, and that once is long.** With the exclusion of `C:\` that the runner ships removed and real-time protection on, the first read of the whole tree through 9p takes 200 s instead of 35 s, and every later measure matches the unprotected one: run 2, l. 971-976.
- **In the machine's filesystem, the user of the image writes nothing.** The member as the app renders it on the Machine channel answers `500`, `tempnam(): file created in the system's temporary directory`, Laravel failing to write its compiled views: run 2, l. 568-593. That placement would need the `User=0:0` of Linux.

## The host

- Windows Server 2025 Datacenter, build 26100, 4 logical processors and 16 GiB, `C:` on an NVMe virtual disk: run 2, l. 1-19. WSL 3.0.5, kernel 6.18.58.1: l. 22-23. Build 26100 is that of Windows 11 24H2, and the runner is not a desktop.
- The Windows client of Podman 6.1.2, which pulls `quay.io/podman/machine-os:6.1`: l. 55-81. The machine is rootless and in user-mode networking, as the app creates it: l. 136-137.
- `podman machine inspect` reports 2 CPUs and 2048 MiB, and the machine has 4 CPUs and 7.9 GB: l. 125-127 against l. 143-145. WSL sizes its distributions from `.wslconfig`, not from Podman.
- `C:` is mounted at `/mnt/c` over 9p, `aname=drvfs`, `cache=0x5`, `msize=65536`: l. 152.
- The runner excludes `C:\` and `D:\` from Microsoft Defender and turns real-time protection off: l. 40-54. A desktop does neither.

## The project and the placements

Laravel 13.46.0, created by `composer create-project` in `C:\Users\runneradmin\bench225\laravel`, under the profile of the user, 9265 files on the host: l. 163-513. Its `.env` keeps sessions and cache on files, so a request writes to the tree, and no database. A git repository holds the tree, `vendor` ignored as the skeleton's `.gitignore` says. `public/bench225-opcache.php` reports what OPcache holds in the server that answers it.

- **A**, the tree on `C:` as it is, mounted at the path the machine names it, `/mnt/c/Users/runneradmin/bench225/laravel`, on both sides, as the PathNaming of the app does.
- **B**, the same mount and a named volume over its `vendor`, filled once from the mount by `cp -a`.
- **C**, the tree copied into `/home/user/bench225/laravel` by `cp -a`, its modes brought back to those of a clone, and mounted at that path.

## In the pod

The two measures of #148, read by `php:8.4-cli-alpine`: `read-project.php` reads every file of the tree, and `php artisan --version` boots the framework, three rounds each. Then the project is served by `docker.io/serversideup/php:8.4.28-frankenphp-v5.2.4` with the environment the catalog renders, `APP_BASE_DIR`, a quoted `CADDY_SERVER_ROOT` and `PHP_OPCACHE_VALIDATE_TIMESTAMPS=1`, and `PHP_OPCACHE_ENABLE` at `0`, the image default the app keeps, then at `1`. The compiled views are removed before each server starts, so the cold request compiles them as the first request after a switch does. Then ten requests back to back, ten spaced 3 s apart, past the 2 s `opcache.revalidate_freq` of the image, l. 623 and 675, as a developer who edits then reloads makes them, and five from inside the machine, which leave out the forwarding of the port to Windows. Every request answers `200`.

Medians in seconds, run 2. A over virtiofs comes from the round with real-time protection off, l. 1253-1376.

| Measure                       | A, 9p | A, virtiofs | B, 9p | C     | Lines                                   |
| ----------------------------- | ----- | ----------- | ----- | ----- | --------------------------------------- |
| Read the whole tree           | 34.8  | 21.2        | 1.06  | 0.23  | l. 516-520, 1255-1260, 535-539, 556-560 |
| `php artisan --version`       | 5.89  | 1.26        | 0.23  | 0.13  | l. 522-526, 1262-1266, 541-545, 562-566 |
| OPcache off, cold request     | 4.97  | 1.16        | 0.28  | 0.10  | l. 597, 1269, 701, 805                  |
| OPcache off, warm             | 2.31  | 0.64        | 0.19  | 0.074 | l. 598-607, 1270-1279, 702-711, 806-815 |
| OPcache off, spaced           | 2.32  | 0.59        | 0.19  | 0.081 | l. 608-617, 1280-1289, 712-721, 816-825 |
| OPcache on, cold request      | 5.38  | 1.26        | 0.38  | 0.23  | l. 649, 1319, 753, 857                  |
| OPcache on, warm              | 0.15  | 0.067       | 0.088 | 0.010 | l. 650-659, 1320-1329, 754-763, 858-867 |
| OPcache on, spaced            | 1.70  | 0.35        | 0.12  | 0.017 | l. 660-669, 1330-1339, 764-773, 868-877 |
| One-off cost of the placement | none  | none        | 28.4  | 129   | l. 530, 548                             |

What the table does not show:

- On 9p, the first two warm requests take 4.9 to 6.5 s, after the cold one: l. 598-599 and 650-651. The image starts eight PHP threads, l. 583, and each pays its own first request. Over virtiofs the same requests take at most 1.1 s: l. 1270 and 1320.
- From inside the machine, a request takes what it takes from Windows, to within a few milliseconds: l. 618-622 against l. 598-617. The forwarding of the published port costs nothing measurable.
- OPcache on and spaced is the case of a page reloaded after an edit, and its cost is the revalidation: the server stats each of the 508 scripts it holds, l. 675, through the mount. Over 9p that alone costs about 1.5 s.
- B reads its own application code through 9p and only `vendor` from the volume, which is enough to bring it within a few tenths of C.

## From Windows

What the placements cost on the side where the developer works. B shares the tree of A on this side. The tree of C is read through `\\wsl.localhost\podman-machine-default\home\user\bench225\laravel`, the path Windows gives a WSL distribution. The Native mode is the PHP of Windows, PHP 8.5.13 on the runner, l. 29; the editor is a PowerShell loop reading every file, as an editor indexing a project does; git is Git for Windows 2.56.1, l. 34. Medians in seconds, run 2.

| Measure                         | Tree on C: | Tree in the machine | Lines               |
| ------------------------------- | ---------- | ------------------- | ------------------- |
| Native PHP reads the whole tree | 1.02       | 47.8                | l. 909-913, 932-936 |
| Native `php artisan --version`  | 0.27       | 2.59                | l. 915-919, 938-942 |
| An editor reads the whole tree  | 0.34       | 17.6                | l. 921-925, 944-948 |
| `git status`                    | 0.034      | 0.20                | l. 926-928, 949-951 |

Run 1 measured the tree in the machine slower still, 62 s, 3.3 s, 23.4 s and 0.24 s: run 1, l. 932-951.

A native watcher, a `FileSystemWatcher` on the root of the tree, which ReadDirectoryChangesW serves:

- On the tree on `C:`, it hears a write from Windows in 12 ms and a write from the machine through the mount in 0.65 s, `podman machine ssh` included: run 2, l. 953-957. Over virtiofs, 2 ms and 0.67 s: l. 1373-1376.
- On the tree in the machine, it hears nothing in 15 s, from either side: l. 958-959.

## Microsoft Defender

The runner excludes `C:\` and `D:\` and turns real-time protection off, l. 40-54. The bench removes the exclusion of `C:\`, keeps that of `D:\`, where its own scripts live, and turns real-time protection on: l. 961-968. Run 1 turned it on without removing the exclusion, and measured nothing a desktop pays.

- The first read of the whole tree through 9p takes 200.4 s, the next two 35.3 s, the unprotected value: run 2, l. 971-976. Defender scans each file at its first opening, about 18 ms a file over 9p, and its cache spares the later ones until the file changes.
- `artisan --version`, the requests and the native PHP then measure what they measure unprotected: l. 978-1088. Over virtiofs too, l. 1122-1241, the files having been scanned already.
- A desktop therefore pays this once per file and per change of it, on top of the transport. A `composer install` or `update` rewrites `vendor`, and the first requests after it pay the scan of what they open. That cost was not measured.

## Not played

- **A desktop Windows 11.** The runner is Windows Server 2025 at the build of Windows 11 24H2, with WSL preinstalled and an administrator account. A desktop's Defender defaults, a third-party antivirus and the controlled folder access of a user profile were not played. Neither was a Windows 10.
- **virtiofs beyond these measures.** File locking, `mmap`, case sensitivity, symbolic links such as `storage:link`, the owner and modes a file created through virtiofs takes, and a long session. The member wrote its views and sessions without a refusal, and that is all this bench knows of writing through it. The write probe of ADR 0014 remains what guards a mount.
- **The machine's distribution as a workspace.** The model of Remote WSL, where the editor, git and Node run inside the distribution, was not measured: Podman's machine is a Fedora image that Podman owns and `podman machine rm` deletes, not a distribution of the user.
- **Composer and the test suite through each placement.** `composer install` in the member, and PHPUnit, were not timed.
- **A larger project, Symfony, a page that queries a database.** The page served is the welcome page of a fresh Laravel.
- **9p tuning.** No mount option of the automount was tried.
- **The arm64 architecture of Windows.**
