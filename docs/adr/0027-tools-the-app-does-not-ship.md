# The tools the app does not ship

Fadogen ships and extracts PHP, Composer, Caddy, cloudflared and Mailpit, but issue #434 found it also ran tools it never provided. `silent_cmd` and `silent_async_cmd` launch a program by its bare name, and `main.rs` imports the `PATH` of the login shell at startup, so these tools came from whatever the user had installed. On the maintainer's Mac, `git` and `certutil` came from Homebrew and `podman` from the podman.io installer, and no document said so. A tool the app needs is either shipped with it, replaced by code, or an assumed prerequisite that the app detects and explains, as it already does for Podman. Nothing the app needs stays an undetected dependency of the user's `PATH`.

The list is closed: a new external program enters it only through an amendment of this ADR.

| Tool | Decision | Reason |
|---|---|---|
| `git` | Replaced by code: gitoxide, the `gix` crate | Generation only needs `init`, staging the tree as `git add .` does, and one commit under the fixed `Fadogen <fadogen@localhost>` identity. On a Mac without the Command Line Tools, `/usr/bin/git` opens the installer of Xcode, and Windows ships no `git`. `git2` would bring libgit2, a C build on three targets and a GPL source with a linking exception to mirror on binaries.fadogen.app; gitoxide is pure Rust under MIT or Apache-2.0. |
| `vp` | Shipped: the pinned vite-plus release of each platform, published on binaries.fadogen.app with its SHA-256 and installed by the verified pipeline of the other binaries | The app piped `https://viteplus.dev/install.sh` into `bash`, or a PowerShell script on Windows, unpinned and unverified: an executable reached the machine outside the `Installable::sha256` contract. Shipping it also takes `curl`, `bash` and `powershell` off this list. |
| `certutil` | macOS: the step goes. Linux: assumed prerequisite | Firefox on macOS and Windows reads third-party roots from the store of the system by default, so the keychain trust Caddy already installs covers it. On Linux, Firefox profiles and the `~/.pki/nssdb` of Chrome only read NSS databases. `check_pki_status` detects a missing `certutil` and shows the install command of the distribution, and the step stays optional. |
| `podman` | Assumed prerequisite | A container engine is not something an app bundles. The app detects it, checks its version against the floor of the Container mode, and says how to install or update it. |
| `pkexec` | Assumed prerequisite on Linux | polkit ships with every desktop distribution. When it is missing, the app says so and gives the same gestures as one line to run through `sudo`, never a bare spawn error. |
| `sh`, `systemctl`, `wsl`, the `security` of macOS | Part of the system | Each comes with the platform the app runs on, and the app reaches each only there. |

## Consequences

The decisions land as separate pull requests referencing #434: gitoxide in the git step of generation, `vp` on binaries.fadogen.app, the macOS branch of the NSS step removed once a hosted `macos-26` runner shows that a headless Firefox trusts a root added to the login keychain with no change to its profile, and the named error for a missing `pkexec`.

A shipped tool follows the contract of every binary of binaries.fadogen.app: a pinned version, a published digest the app verifies before it runs anything, and the license text in the notices. A prerequisite is detected before the gesture that needs it, and the message names the command that installs it on the user's platform. The `PATH` import of `main.rs` stays: the commands the user's own projects run, and the prerequisites above, are found through it.
