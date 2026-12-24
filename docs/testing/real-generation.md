# Generation against the real Composer and the real Laravel

The orchestration tests of the generation replay scripted answers through
`ScriptedCommands`. They say which commands leave, in what order and with which
arguments, and nothing about fidelity: whether Composer accepts those arguments,
whether the `.env` the generation writes is the one Laravel reads, whether the
migrations pass on it. Until this bench, only a project created by hand
answered.

The bench is opt-in, `#[ignore]` by default, and lives in
`src-tauri/src/domain/projects/generation/steps/real_generation_tests.rs`.

## What it needs, and what it touches

Nothing installed beyond `git` and `unzip` in the system directories. PHP and
Composer come from the metadata the app's own downloads read,
`php::download::fetch_metadata` and `composer::download::fetch_metadata`, are
checked against the published SHA-256 and cached under `src-tauri/.fixtures`,
keyed by version, through the `cached_archive` the native service benches
already use. PHP 8.4 weighs about 175 MiB extracted, Composer 3.5 MiB. The
starter kit adds the FrankenPHP the app pairs with that PHP. All three exist for
`darwin-arm64` and `linux-x86_64`. The Composer archive carries one file
named `composer`, copied as `bin/composer.phar` under the temporary directory,
the name the app installs it as.

The bench builds a `GenerationTooling` pointed at those paths and runs a real
`LaravelPipeline`, the one `create_laravel_project` runs, never the pipeline's
commands replayed by hand: a bench that rebuilt the arguments on its side would
drift the day the app changes its own. No global is touched, so nothing here
needs `--test-threads=1`.

Processes go through `ConfinedCommands`, a `CommandRunner` of the bench that
hands every command to `SpawningCommands` after withholding every inherited
`COMPOSER_*` and `GIT_*` variable, which would carry the machine's credentials
and git configuration, and setting eight of its own:

| Variable                    | Value                                             |
| --------------------------- | ------------------------------------------------- |
| `PATH`                      | `/usr/bin:/bin:/usr/sbin:/sbin`, unless the app's |
| `HOME`                      | `home` under the temporary directory              |
| `XDG_CONFIG_HOME`           | `home/.config`                                    |
| `TMPDIR`                    | `home/tmp`                                        |
| `COMPOSER_HOME`             | `home/composer`                                   |
| `COMPOSER_CACHE_DIR`        | `src-tauri/.fixtures/composer-cache`              |
| `COMPOSER_ALLOW_SUPERUSER`  | `1`, for a cloud session, which runs as root      |
| `LARAVEL_INSTALLER_NO_NODE` | `1`, so a starter kit's hook starts no Node       |

A command that carries the search path of the tooling keeps it. The bench gives
the tooling a directory with a `php` and a `composer`, where the app has its
shims, ahead of the same system directories.

Production code is unchanged: `CommandRunner` is the seam #161 put there. The
Composer download cache is the one thing kept outside the temporary directory,
about 27 MiB, so a second run pays no network for the packages. On CI it lives
in the directory of the persistent runner that `src-tauri/.fixtures` points at:
a package published since the last run is downloaded once and stays until a new
service, PHP or Composer build starts a new directory. Git needs no identity
from a home: the initial commit carries its own through `-c`.

## Reproduce

```bash
make test-generation
```

Or from `src-tauri`:

```bash
FADOGEN_DISPOSABLE_GENERATION_TESTS=1 cargo test --lib real_generation_tests -- --ignored --nocapture
```

Without the variable the test fails on its first assertion rather than running.
`make test` leaves it out: the scaffold resolves `laravel/laravel:^12` against
Packagist on every run, so it needs the network even on a warm cache. CI runs it
in the `rust` job, and the name of the directory behind `src-tauri/.fixtures`
digests the PHP and Composer metadata with those of the services.

Measured on 2026-09-18, macOS arm64: 13.7 s on a cold cache, PHP, Composer and
the packages downloaded, and 4.4 s on a warm one. The chain played by hand on
2026-09-16 took about eight seconds with PHP already fetched and the Composer
cache cold.

## What it establishes

The first request is a plain Laravel on SQLite, Bun and PHPUnit.

- The scaffold leaves with exactly what `build_scaffold_args` produces, read off
  the command handed to the runner, and the real Composer accepts it. A refused
  scaffold stops the pipeline, which then removes the project.
- The `.env` carries the `APP_URL` of the request, `DB_CONNECTION=sqlite` and
  the Vite certificate path, read through the app's dotenv parser in its
  Laravel dialect. The certificate is the assertion that pins the file:
  `sync_env_example` copies the rest into `.env.example` and blanks that one.
- `post-root-package-install` was handed to the runner before `key:generate`,
  read off the launch record, and `APP_KEY` is a non-empty `base64:` value.
- `php artisan migrate:status`, run on nothing but that `.env`, lists
  `create_users_table` as ran and nothing pending, and
  `database/database.sqlite` exists.
- No JavaScript lockfile is left, the two the bench plants before the
  post-install included: `laravel/laravel` ships none, a starter kit does.
  `packageManager` is `bun@` followed by the version handed to the pipeline,
  and the install is asked for once.
- Every command ran with its directory under the temporary one, Composer used
  the home it was given and cached under the fixture cache.

Each assertion was seen red once for a chosen reason before it was kept:
`--stability=dev` expected, `.env.example` read in place of `.env`, the
migrations skipped, another Bun version handed over, the lockfiles planted
after the removal, `COMPOSER_HOME` left unset.

The second request is the React kit with Reverb, Octane and Scout, whose
installs each start or need something of their own.

- The kit's `post-create-project` hook was read and ran once: `composer.json`
  lists none any more and `chisel.php` is gone. The launch is asserted besides
  the end state, since `composer require` replays the command later on. The hook starts `composer lint` by name, which is
  why the search path of the tooling matters.
- `install:broadcasting` reached Composer, `laravel/reverb` being required, and
  `@laravel/echo-react`, which `resources/js/app.tsx` imports, is declared.
- `octane:install` found the FrankenPHP of the search path: `.env` names it and
  no `frankenphp` was downloaded into the project.
- `php artisan tinker` builds the Typesense engine of Scout and the broadcaster
  of Reverb, so Laravel boots with every client it needs.

Without the hooks, or without the Typesense client, the test was seen red.

## The isolation, measured

The test binary was run on macOS under `sandbox-exec`, with `TMPDIR` pointed at
an empty directory and this profile: every file write denied except under that
directory, `src-tauri/.fixtures` and `/dev`, and every read denied under
`~/.composer`, `~/.config`, `~/.cache`, `~/.gitconfig`,
`~/Library/Caches/composer`, `~/.local/share/vite-plus`, `~/.bun` and `~/.npm`.
The bench passes, the directory is empty afterwards, and the denials were read
back with `/usr/bin/log show`, since a tool can swallow a refusal without
failing.

A first run with the inherited `PATH` logged two `stat` calls from `php-cli`, on
`~/.local/share/vite-plus/bin` and `~/.composer/vendor/bin`: Composer walks the
search path when it looks for `git` and `unzip`. Hence the system `PATH`. With
it, the only denials left come from `/usr/bin/git`, the `xcrun` shim of macOS,
which writes its `xcrun_db` cache to the system's per-user temporary directory.
It takes that path from `confstr`, not from `TMPDIR`, so the bench cannot move
it. It is the system's own cache, in the system's temporary directory, and it
does not exist on Linux.

## What it does not establish

The JavaScript installs. `vp` comes from no published fixture, the `rust` job of
CI never installs it, and it downloads Node and the package manager into its
own directories. `ConfinedCommands` answers those commands without starting
them, so the bench proves each install is asked for once, not that `vp install`
succeeds. A bench of its own would start from `VP_HOME`, which moves all of
vp's directories at once.

The `php.ini` of the app. `ensure_php_ini` resolves its directory from the app
paths, so the bench hands PHP an empty scan directory. The certificate bundle
and `pcre.jit=0` it writes are not under test.

Pest, Horizon, object storage, the service-backed databases and the Symfony
pipeline.
