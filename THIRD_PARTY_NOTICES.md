# Third-party notices

Fadogen is released under the MIT License, see [LICENSE](LICENSE). It ships, downloads or names
software written by others, and each of those components keeps its own license. This file lists
them, says where their source lives and where their license text travels. It records licenses and
changes none of them.

## Bundled in the installers

Every Fadogen installer carries these programs next to the application, and
[scripts/setup-binaries.ts](scripts/setup-binaries.ts) fetches them at build time.
[bundled-versions.json](bundled-versions.json) pins the release of Caddy, cloudflared and Mailpit,
and the minor of PHP. Composer is the release binaries.fadogen.app publishes at build time, the same
one the application installs and updates to.

Every installer also carries a `licenses` directory with this file, Fadogen's own MIT license as
`licenses/fadogen/LICENSE`, and the license texts listed below each table.

| Component                                                            | Role                                               | License                                         | Obtained from                                                                   |
| -------------------------------------------------------------------- | -------------------------------------------------- | ----------------------------------------------- | ------------------------------------------------------------------------------- |
| [Caddy](https://github.com/caddyserver/caddy)                        | Local proxy                                        | Apache-2.0                                      | GitHub releases of caddyserver/caddy                                            |
| [cloudflared](https://github.com/cloudflare/cloudflared)             | Cloudflare tunnels                                 | Apache-2.0                                      | GitHub releases of cloudflare/cloudflared                                       |
| [Mailpit](https://github.com/axllent/mailpit)                        | Local mail capture                                 | MIT                                             | GitHub releases of axllent/mailpit                                              |
| [PHP](https://www.php.net)                                           | Default PHP version                                | PHP-3.01, with the licenses of linked libraries | binaries.fadogen.app, see below                                                 |
| [Composer](https://getcomposer.org)                                  | PHP dependency manager                             | MIT                                             | binaries.fadogen.app, the official PHAR                                         |
| [Mozilla CA certificate bundle](https://curl.se/docs/caextract.html) | Trust store of PHP                                 | MPL-2.0                                         | curl.se, extracted from Mozilla's certificate store                             |
| fadogen-shim                                                         | `php` command that picks the project's PHP version | MIT                                             | This repository, [src-tauri/crates/fadogen-shim](src-tauri/crates/fadogen-shim) |

Where each license text travels:

- Caddy and Mailpit: `licenses/caddy/LICENSE` and `licenses/mailpit/LICENSE`, copied from the
  release archive the binary comes from. The build fails when an archive lacks it.
- cloudflared: `licenses/cloudflared/LICENSE`, fetched from its source tree at the pinned tag,
  since the release is a bare binary.
- The modules linked into Caddy, Mailpit and cloudflared: `licenses/caddy/THIRD_PARTY.md`,
  `licenses/mailpit/THIRD_PARTY.md` and `licenses/cloudflared/THIRD_PARTY.md`, described below.
- PHP: the `license` directory of the package, with the notices of PHP and of every linked
  library, which Fadogen keeps when it installs the version, as `php84/license` for PHP 8.4. On
  Windows, the `license.txt` of the official build stays in the installed version as well.
- Composer: the MIT text inside the PHAR.
- Mozilla CA certificate bundle: the MPL-2.0 notice at the head of `cacert.pem`.
- fadogen-shim: Fadogen's own license, `licenses/fadogen/LICENSE`.

### Inside Caddy, Mailpit and cloudflared

Caddy, Mailpit and cloudflared are Go programs, and the Go linker puts the code of every module
they use into their binary: about 150 modules for Caddy, 55 for Mailpit and 65 for cloudflared,
under Apache-2.0, BSD-2-Clause, BSD-3-Clause, MIT, CC0-1.0 and OFL-1.1, the last one for a font
that a Caddy dependency embeds. Mailpit also embeds a web interface bundled from npm packages,
under the same licenses and ISC, MPL-2.0, Python-2.0 and BlueOak-1.0.0, plus ICU, NAIST-2003 and
Unicode-DFS-2016 for Unicode data that one of them vendors. The Windows build of cloudflared also
links the startup code of the MinGW-w64 runtime.

[tools/go-notices](tools/go-notices) writes `licenses/<component>/THIRD_PARTY.md` when a release
is built, from the binary each installer carries. It reads the modules from the build
information of the binary, downloads each one from the Go module proxy and checks it against the
sum the binary records, then keeps every license and notice file of the module, outside its test
data. For Mailpit it adds every package of its `package-lock.json` that is not a development
dependency, at the commit the binary was built from, each checked against the integrity of the
lockfile; a package that ships no license file is listed with the license its `package.json`
declares. The licenses must all be in the accepted list of
[tools/go-notices/config.json](tools/go-notices/config.json), which is the list above, and every
file the classifier cannot judge is answered by a reviewed exception there. Any other outcome
fails the generation, which CI also runs on every pull request. Each MPL-2.0 package is listed
with the address of the exact archive of its source.

## Downloaded on demand

When a user installs a service or a tool, Fadogen downloads a prebuilt package from
binaries.fadogen.app. Those packages are produced in public by
[fouteox/fadogen-binaries](https://github.com/fouteox/fadogen-binaries):

- On macOS and Linux, database and cache engines, Garage and sshpass are Homebrew bottles,
  repackaged together with the bottles of their runtime dependencies. Each bottle keeps the
  `LICENSE`, `COPYING`, `COPYRIGHT` and `NOTICE` files it ships, and its Homebrew formula names the
  upstream source archive it was built from.
- On Windows, database and cache engines are the vendors' own archives, repackaged.
- PHP is built from source with [static-php-cli](https://github.com/crazywhalecc/static-php-cli)
  on macOS and Linux, and its packages carry a `license` directory with the notices of PHP and of
  every library linked into it, which Fadogen keeps when it installs the version. On Windows it is
  the official NTS build from windows.php.net, with its `license.txt`.
- FrankenPHP is built the same way, beside the PHP of each branch on macOS and Linux, from the
  same plan on a thread-safe PHP. On Windows, Go builds it the way FrankenPHP's own Windows
  release is built, against the official thread-safe build of the same PHP release from
  windows.php.net, with Brotli and pthreads from vcpkg, and its package holds `frankenphp.exe`
  beside that thread-safe PHP and its `license.txt`. A PHP version installs it only when a native
  Octane project of that version needs it, into `frankenphp` inside the version, as
  `php84/frankenphp` for PHP 8.4, and removes it with the version. Its package carries a `license`
  directory with the notices of PHP, of every library linked into it, of Go and of every Go module
  linked into it, which Fadogen keeps as `php84/frankenphp/license`. On Windows, those of PHP are
  in the `license.txt` of its build.
- Typesense is the official archive from typesense.org, to which the packager adds the GPL-3.0
  text of the release tag, and Composer the official PHAR from getcomposer.org.

| Component                                            | License                                              | Upstream                                                                                                                                                                                       |
| ---------------------------------------------------- | ---------------------------------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| [MariaDB](https://mariadb.org)                       | GPL-2.0                                              | mariadb.org                                                                                                                                                                                    |
| [MySQL](https://www.mysql.com)                       | GPL-2.0 with the Universal FOSS Exception            | mysql.com                                                                                                                                                                                      |
| [PostgreSQL](https://www.postgresql.org)             | PostgreSQL License                                   | postgresql.org, and EnterpriseDB's binaries on Windows                                                                                                                                         |
| [Redis](https://redis.io)                            | AGPL-3.0, RSALv2 or SSPLv1, at the licensee's choice | redis.io, and the community port [zkteco-home/redis-windows](https://github.com/zkteco-home/redis-windows) on Windows                                                                          |
| [Valkey](https://valkey.io)                          | BSD-3-Clause                                         | valkey.io                                                                                                                                                                                      |
| [Garage](https://garagehq.deuxfleurs.fr)             | AGPL-3.0                                             | git.deuxfleurs.fr/Deuxfleurs/garage                                                                                                                                                            |
| [Typesense](https://typesense.org)                   | GPL-3.0                                              | github.com/typesense/typesense                                                                                                                                                                 |
| [sshpass](https://sourceforge.net/projects/sshpass/) | GPL-2.0                                              | sourceforge.net/projects/sshpass                                                                                                                                                               |
| [PHP](https://www.php.net)                           | PHP-3.01, with the licenses of linked libraries      | php.net                                                                                                                                                                                        |
| [FrankenPHP](https://frankenphp.dev)                 | MIT, with the licenses of PHP, its libraries and Go  | github.com/php/frankenphp                                                                                                                                                                      |
| [Composer](https://getcomposer.org)                  | MIT                                                  | getcomposer.org                                                                                                                                                                                |
| Reverb                                               | MIT                                                  | [fouteox/fadogen-reverb](https://github.com/fouteox/fadogen-reverb), a Laravel application around [laravel/reverb](https://github.com/laravel/reverb), packaged with its Composer dependencies |

The bundled dependency libraries, such as OpenSSL, ICU or zstd, keep their own licenses, whose
texts travel in the packages.

### Corresponding source

binaries.fadogen.app mirrors the source of every package under a GPL, LGPL or AGPL license, and
of every library under such a license inside a Homebrew package or a PHP build, next to the
packages themselves, so that the source never depends on an upstream site staying online. That
mirror is the complete corresponding source of every such package except Redis on Windows, whose
entry below says what is missing:

- For a Homebrew bottle: the upstream source archive, the Homebrew formula file that sets its
  build, and the patches and resources that formula applies.
- For the Windows archives of MariaDB and MySQL: the vendor's source release of the same version.
- For Redis on Windows: the upstream Redis release of the same version. The community port
  publishes its binaries without the source of its Windows changes, so the mirror cannot include
  them.
- For Typesense: the source tree of its release tag.
- For PHP on macOS and Linux: the complete input of its build. PHP links five libraries under the
  LGPL statically, libiconv, GMP, unixODBC, libheif and libde265, and the LGPL also asks for the
  means to relink them. The mirror holds every source archive the build compiled, PHP and Xdebug
  included, each Git tree as an archive of its files, and the source of static-php-cli at the
  release that drove the build. The `PROVENANCE.json` of each package lists them and names the
  fouteox/fadogen-binaries commit whose recipe built it.
- For FrankenPHP on macOS and Linux: the same complete input as the PHP of its branch,
  FrankenPHP's own source included. The Go modules linked into it are under no GNU license, which its build refuses.

Each entry of the package catalogues, such as
[metadata-services-linux-x86_64.json](https://binaries.fadogen.app/signed/metadata-services-linux-x86_64.json),
[metadata-garage-linux-x86_64.json](https://binaries.fadogen.app/signed/metadata-garage-linux-x86_64.json)
or [metadata-php-linux-x86_64.json](https://binaries.fadogen.app/signed/metadata-php-linux-x86_64.json),
lists them under `sources`, each with its name, its URL under `https://binaries.fadogen.app/sources/`
and its SHA-256, and for PHP its version when the build locked one. A source stays published for
as long as a catalogue lists it.

Node.js and Bun are not distributed by Fadogen: it installs [Vite+](https://viteplus.dev) with its
official installer, and Vite+ fetches them from their projects.

### Laravel CLI

The native Rust and Go project tools can install the [Laravel CLI](https://github.com/laravel/cli-releases).
The following license accompanies the upstream release.

The MIT License (MIT)

Copyright (c) Laravel Holdings Inc.

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in
all copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN
THE SOFTWARE.

## Container images

In container mode, Podman on the user's machine pulls these images straight from Docker Hub.
Fadogen pins their tags and does not redistribute them; each image carries the licenses of its
contents.

| Image                         | Main license                                                   |
| ----------------------------- | -------------------------------------------------------------- |
| docker.io/serversideup/php    | GPL-3.0 for the image, PHP-3.01 and MIT for PHP and FrankenPHP |
| docker.io/library/mariadb     | GPL-2.0                                                        |
| docker.io/library/mysql       | GPL-2.0                                                        |
| docker.io/library/postgres    | PostgreSQL License                                             |
| docker.io/library/redis       | AGPL-3.0, RSALv2 or SSPLv1                                     |
| docker.io/valkey/valkey       | BSD-3-Clause                                                   |
| docker.io/typesense/typesense | GPL-3.0                                                        |
| docker.io/dxflrs/garage       | AGPL-3.0                                                       |

## Production proxy image

The [Production proxy workflow](.github/workflows/production-proxy.yml) publishes
`ghcr.io/fouteox/fadogen-caddy`: Caddy built with xcaddy and two DNS modules,
[caddy-dns/cloudflare](https://github.com/caddy-dns/cloudflare) under Apache-2.0 and
[caddy-dns/hetzner](https://github.com/caddy-dns/hetzner) under MIT, on top of the official Caddy
Alpine image.

## Rust crates and JavaScript packages

The application binary links several hundred Rust crates, locked in
[src-tauri/Cargo.lock](src-tauri/Cargo.lock), and its interface bundles JavaScript packages locked
in [bun.lock](bun.lock). Nearly all of them are under MIT, Apache-2.0 or both. The others use
BSD-2-Clause, BSD-3-Clause, ISC, Zlib, Unicode-3.0, MPL-2.0, CC0-1.0, BSL-1.0, Unlicense,
CDLA-Permissive-2.0 or bzip2-1.0.6.

Their texts travel in every installer:

- `licenses/rust.md` reproduces the license of each crate linked into the application binary and
  into fadogen-shim. [cargo-about](https://github.com/EmbarkStudios/cargo-about) generates it from
  `Cargo.lock` when a release is built, under the accepted list of
  [src-tauri/about.toml](src-tauri/about.toml), which is the list above. A crate under any other
  license fails the generation, which CI also runs on every pull request.
- `licenses/frontend.md` gives the name, version, license and license text of every npm package
  that Vite bundles into the interface. The same file is served with the interface itself.

Tauri renders the interface with the system web view: WebKit on macOS, WebView2 on Windows and
WebKitGTK on Linux. The Linux AppImage carries WebKitGTK, GTK and the shared libraries they load,
copied unmodified from the Ubuntu build runner, under LGPL-2.1 and other licenses. Their source is
in the Ubuntu archive.

## Brand icons

The technology and provider icons in [src/components/icons.tsx](src/components/icons.tsx)
and the [editor icons](src/components/ide-icon.tsx) come from [Simple Icons](https://simpleicons.org),
released under CC0-1.0. Editor paths and colors use [16.41.0](https://github.com/simple-icons/simple-icons/tree/16.41.0).
Visual Studio Code uses [11.15.0](https://github.com/simple-icons/simple-icons/tree/11.15.0).
RustRover uses the JetBrains mark. The names and logos remain
trademarks of their owners. Fadogen shows them to identify the software and services it works
with, and their use implies no affiliation or endorsement.
