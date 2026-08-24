# Podman sur macOS, Windows, Linux : disponibilité et exploitabilité (état au 21 août 2026)

> **Statut : document de faits. Aucune décision, aucune implémentation.** Ce document
> ne tranche rien et ne propose aucune architecture : il rassemble, sourcé pièce par
> pièce, ce que les sources primaires (dépôt, notes de release, pages de manuel,
> documentation officielle) disent de Podman sur les trois OS cibles, du point de vue
> d'une application desktop qui embarquerait ou piloterait un moteur de conteneurs.
> Tout ce qui n'a pas pu être confirmé par une source primaire est regroupé au §9
> « Incertitudes et non vérifiable » et n'est **pas** affirmé dans le corps du texte.

> **Convention de citation.** Chaque affirmation porte un lien vers le fichier ou
> l'ancre précise qui la fonde, épinglé sur le tag **`v6.1.0`** quand la source est
> dans le dépôt Podman, pour que la vérification reste reproductible. Les pages
> `docs.podman.io/en/latest` suivent `main` et peuvent diverger du tag : quand une
> divergence a été constatée, elle est signalée explicitement.

---

## 0. Déplacement du dépôt : ce qu'il faut savoir avant de cliquer sur un lien

Podman n'est plus hébergé sous l'organisation GitHub `containers`. Le dépôt canonique
est désormais **`podman-container-tools/podman`** ; `containers/podman` fonctionne
encore mais **redirige**. Le projet « Podman Container Tools » est un projet
**CNCF au niveau de maturité Sandbox, accepté le 21 janvier 2025**, et couvre Podman,
Buildah et Skopeo ([page projet CNCF](https://www.cncf.io/projects/podman-container-tools/)).
Le chemin de module Go a suivi : `github.com/containers/podman/v5` est devenu
`go.podman.io/podman/v6` en 6.0
([notes v6.0.0](https://github.com/podman-container-tools/podman/releases/tag/v6.0.0)).

Conséquence pratique pour la cartographie des dépôts liés :

| Composant                          | Organisation actuelle               |
| ---------------------------------- | ----------------------------------- |
| podman, buildah, skopeo            | `podman-container-tools`            |
| `common` (devenu `container-libs`) | `podman-container-tools`            |
| netavark, aardvark-dns             | `containers`                        |
| gvisor-tap-vsock (gvproxy)         | `containers`                        |
| crun, conmon                       | `containers`                        |
| podman-compose                     | `containers`                        |
| libkrun, krunkit                   | **`libkrun`** (organisation à part) |

(Vérifié le 21 août 2026 en résolvant chaque `full_name` via l'API GitHub ; les
anciens chemins redirigent.)

---

## 1. Versions et cadence

**Dernière version stable : `v6.1.0`, publiée le 12 août 2026**
([release](https://github.com/podman-container-tools/podman/releases/tag/v6.1.0)).
La ligne 6.0 a livré `v6.0.0` (24 juin 2026), `v6.0.1` (8 juillet), `v6.0.2`
(22 juillet). **La ligne 5.x n'est pas arrêtée** : `v5.8.6` a été publiée le
13 août 2026, soit un jour _après_ la 6.1.0.

**Cadence documentée** : « Upstream major or minor releases occur the 2nd week of
February, May, August, November. Branching and RC's may start several weeks
beforehand. Patch releases occur as-needed. »
([`RELEASE_PROCESS.md`](https://github.com/podman-container-tools/podman/blob/v6.1.0/RELEASE_PROCESS.md)).
Le même fichier précise que chaque version mineure a sa branche (`vX.Y`) et que les
branches suffixées `-rhel` servent au support long terme des versions RHEL aval.
Il n'énonce **pas** de politique de fin de support des lignes mineures amont
(cf. §9).

Le rythme observé colle : 6.1.0 le 12 août 2026 tombe bien en deuxième semaine d'août.

---

## 2. Tableau de synthèse comparatif

| Thème                          | macOS                                                                        | Windows                                                           | Linux                                                         |
| ------------------------------ | ---------------------------------------------------------------------------- | ----------------------------------------------------------------- | ------------------------------------------------------------- |
| VM nécessaire                  | **Oui**, `podman machine`                                                    | **Oui**, `podman machine`                                         | **Non** (moteur natif ; `podman machine` optionnel)           |
| Providers                      | `libkrun` (défaut), `applehv`                                                | `wsl` (défaut), `hyperv`                                          | `qemu` (unique)                                               |
| Version d'OS minimale          | applehv : macOS 13+ ; libkrun/krunkit : macOS 14+                            | **Windows 11 ou plus** (Windows 10 retiré en 6.0)                 | dépend de la distribution ; **cgroups v2 obligatoire** en 6.0 |
| Architectures publiées (6.1.0) | **arm64 uniquement** (Intel retiré en 6.0)                                   | amd64 + arm64                                                     | amd64 + arm64 (client distant seulement)                      |
| Artefact officiel              | `podman-installer-macos-arm64.pkg`, `podman-remote-release-darwin_arm64.zip` | `podman-installer-windows-{amd64,arm64}.msi`, zips correspondants | `podman-remote-static-linux_{amd64,arm64}.tar.gz`             |
| Droits admin exigés            | `sudo` pour `podman-mac-helper install` (socket Docker)                      | MSI en portée utilisateur : non ; WSL / Hyper-V : oui             | root pour `subuid`/`subgid`, paquets, `sysctl`                |
| « Rootless » signifie          | rootless **dans la VM** (le processus hôte est l'utilisateur)                | idem, dans la distro WSL / la VM Hyper-V                          | rootless **sur l'hôte**, user namespaces + `subuid`/`subgid`  |
| Ports < 1024                   | refusés en rootless ; `podman machine set --rootful`                         | refusés en rootless ; `podman machine set --rootful`              | refusés sauf `net.ipv4.ip_unprivileged_port_start` abaissé    |
| Volumes hôte                   | virtiofs ; `/Users`, `/private`, `/var/folders` montés par défaut            | chemins Windows, `/c/...` ou chemins WSL                          | bind mounts natifs                                            |
| `host.containers.internal`     | résolu par le **résolveur DNS de gvproxy**, pas via `/etc/hosts`             | idem                                                              | ajouté à `/etc/hosts` via `host-gateway`                      |
| Compose                        | wrapper `podman compose` ; **aucun binaire compose fourni**                  | idem                                                              | idem                                                          |
| Socket API Docker              | via `podman-mac-helper` (root) ou `DOCKER_HOST`                              | `npipe:////./pipe/docker_engine` automatique                      | `podman.socket` systemd utilisateur                           |

---

## 3. macOS

### 3.1 Ce qu'est réellement `podman machine`

La page de manuel est explicite : « Podman on MacOS and Windows requires a virtual
machine. This is because containers are Linux ». Elle ajoute deux points structurants :
la VM peut être utilisée optionnellement sur Linux, et l'ensemble est **« Rootless
only »**
([`podman-machine-list.1.md.in`](https://github.com/podman-container-tools/podman/blob/v6.1.0/docs/source/markdown/podman-machine-list.1.md.in)).

Deux providers existent sur macOS, et le **défaut est `libkrun` depuis Podman 6.0** :
les notes de la 6.0.0 disent « The default `podman machine` provider on Macs has been
changed to `libkrun` »
([v6.0.0](https://github.com/podman-container-tools/podman/releases/tag/v6.0.0)).
Le code le confirme au tag 6.1.0 : la résolution du provider passe par
`define.ParseVMType(provider, define.LibKrun)`, où `define.LibKrun` est la valeur de
repli, et `SupportedProviders()` renvoie `{AppleHvVirt, LibKrun}`
([`pkg/machine/provider/platform_darwin.go`](https://github.com/podman-container-tools/podman/blob/v6.1.0/pkg/machine/provider/platform_darwin.go)).
La table de `containers.conf(5)` dit la même chose côté configuration : sur Mac, la
valeur vide vaut `libkrun`, « optimized for sharing GPU with the machine », et
`applehv` est l'option
([`containers.conf.5.md`, section `[machine]`](https://github.com/podman-container-tools/container-libs/blob/main/common/docs/containers.conf.5.md)).

**Exigences hôte par provider :**

- **`applehv`** repose sur Virtualization.framework d'Apple. Le code vérifie la
  version de macOS via `sw_vers --productVersion` et exige **13.0.0 ou plus**, avec ce
  commentaire : « Apple's Virtualization.Framework is only supported on MacOS 11.0+,
  but to use EFI MacOS 13.0+ is required »
  ([`platform_darwin.go`](https://github.com/podman-container-tools/podman/blob/v6.1.0/pkg/machine/provider/platform_darwin.go)).
  Le lancement se fait via **vfkit**, et les partages de fichiers sont branchés en
  **virtiofs** (`VirtIOFsToVFKitVirtIODevice`)
  ([`pkg/machine/apple/apple.go`](https://github.com/podman-container-tools/podman/blob/v6.1.0/pkg/machine/apple/apple.go)).
- **`libkrun`** est considéré installé si et seulement si le binaire **`krunkit`** est
  trouvé ; le commentaire du code précise qu'il faut « krunkit, virglrenderer, and
  libkrun-efi »
  ([`platform_darwin.go`](https://github.com/podman-container-tools/podman/blob/v6.1.0/pkg/machine/provider/platform_darwin.go)).
  Le README de krunkit porte un avertissement net : « krunkit is only supported on
  hosts running macOS 14 or newer »
  ([`libkrun/krunkit`](https://github.com/libkrun/krunkit)).
  **Le provider par défaut de macOS exige donc macOS 14+**, une version de plus que
  `applehv`.
- **Aucune permission particulière** n'est requise par l'un ou l'autre :
  `HasPermsForProvider` renvoie `true` pour AppleHV et LibKrun sans autre contrôle
  ([`platform_darwin.go`](https://github.com/podman-container-tools/podman/blob/v6.1.0/pkg/machine/provider/platform_darwin.go)).

**Intel : terminé.** Les notes de la 6.0.0 listent « Support for running on Intel Macs
has been removed » dans les changements cassants
([v6.0.0](https://github.com/podman-container-tools/podman/releases/tag/v6.0.0)),
et les artefacts le confirment : la 5.8.6 publiait encore
`podman-installer-macos-amd64.pkg`, `podman-installer-macos-universal.pkg` et
`podman-remote-release-darwin_amd64.zip`, la 6.1.0 ne publie plus que
`podman-installer-macos-arm64.pkg` et `podman-remote-release-darwin_arm64.zip`
(listes d'assets des releases
[v5.8.6](https://github.com/podman-container-tools/podman/releases/tag/v5.8.6) et
[v6.1.0](https://github.com/podman-container-tools/podman/releases/tag/v6.1.0)).

**Rosetta** est piloté par `containers.conf`, pas par une option de ligne de commande :
`rosetta=false` par défaut, « Rosetta supports running x86_64 Linux binaries on a
Podman machine on Apple silicon. The default value is `false`. **Supported on
AppleHV(arm64) machines only** »
([`containers.conf.5.md`](https://github.com/podman-container-tools/container-libs/blob/main/common/docs/containers.conf.5.md)).
Autrement dit, sur le provider par défaut (`libkrun`), Rosetta n'est pas annoncé comme
supporté. Aucune option `--rosetta` n'existe dans
[`podman-machine-init.1.md.in`](https://github.com/podman-container-tools/podman/blob/v6.1.0/docs/source/markdown/podman-machine-init.1.md.in)
au tag 6.1.0.

### 3.2 Installation : la ligne de partage

Le `.pkg` officiel est le chemin recommandé ; podman.io déconseille explicitement
Homebrew : « It's not recommended to install via Homebrew because it is a
community-maintained package manager, and we cannot guarantee the stability of the
Podman installation » ([podman.io/docs/installation](https://podman.io/docs/installation)).

**Ce que le `.pkg` dépose** : « Currently the pkg installs `podman`, `vfkit`, `gvproxy`
and `podman-mac-helper` to `/opt/podman` »
([`contrib/pkginstaller/README.md`](https://github.com/podman-container-tools/podman/blob/v6.1.0/contrib/pkginstaller/README.md)).
Le Makefile de construction, au même tag, télécharge et empaquette en plus **krunkit**
(épinglé `KRUNKIT_VERSION ?= 1.3.2`), aux côtés de **vfkit** (`0.6.4`) et de **gvproxy**
(version dérivée du `go.mod`)
([`contrib/pkginstaller/Makefile`](https://github.com/podman-container-tools/podman/blob/v6.1.0/contrib/pkginstaller/Makefile)).
Le README n'a manifestement pas suivi ; le Makefile fait foi sur le contenu réel.

**Ce que le `.zip` dépose, en revanche, est bien plus maigre.** La règle
`podman-remote-release-%.zip` du Makefile racine construit `podman-remote` plus les
docs, et **n'ajoute `podman-mac-helper` que sur darwin** ; elle n'embarque ni gvproxy,
ni vfkit, ni krunkit (ceux-ci ne sont ajoutés que pour la cible Windows via
`win-gvproxy-%`)
([`Makefile`](https://github.com/podman-container-tools/podman/blob/v6.1.0/Makefile)).
Le zip macOS est donc un **client distant seul** : il ne suffit pas à faire tourner
`podman machine` sans les helpers du `.pkg`.

**Ce qui exige l'utilisateur et son mot de passe** : le socket Docker. La compatibilité
`/var/run/docker.sock` passe par `podman-mac-helper`, un service **launchd tournant
sous `root`** (`<key>UserName</key><string>root</string>`) qui gère
`/var/run/docker.sock`
([`cmd/podman-mac-helper/install.go`](https://github.com/podman-container-tools/podman/blob/v6.1.0/cmd/podman-mac-helper/install.go),
[`main.go`](https://github.com/podman-container-tools/podman/blob/v6.1.0/cmd/podman-mac-helper/main.go)).
Le message affiché par `podman machine start` quand il n'est pas installé le dit sans
détour : « The system helper service is not installed; the default Docker API socket
address can't be used by podman. If you would like to install it, run the following
commands: `sudo …/podman-mac-helper install` »
([`podman-machine-start.1.md.in`](https://github.com/podman-container-tools/podman/blob/v6.1.0/docs/source/markdown/podman-machine-start.1.md.in)).
Sans ce `sudo`, le repli documenté est de pointer `DOCKER_HOST` sur la socket API de la
machine.

### 3.3 Ce que « rootless » veut dire ici

Sur macOS, il n'y a **pas** de user namespace hôte : la notion s'applique **à
l'intérieur de la VM**. `podman machine` est « Rootless only » côté hôte
([`podman-machine-list.1.md.in`](https://github.com/podman-container-tools/podman/blob/v6.1.0/docs/source/markdown/podman-machine-list.1.md.in)),
et à l'intérieur de la VM Podman tourne par défaut sous un utilisateur non privilégié,
bascule possible via `podman machine set --rootful`. Les conséquences observables sont
les mêmes que sous Linux et sont documentées dans le pendant Windows du tutoriel
(cf. §4.3) : ports < 1024 refusés en rootless, contextes rootful et rootless
**totalement disjoints** (`podman ps` de l'un ne voit pas l'autre)
([`docs/tutorials/podman-for-windows.md`, section « Rootful & Rootless »](https://github.com/podman-container-tools/podman/blob/v6.1.0/docs/tutorials/podman-for-windows.md)).

Sur le point précis des ports privilégiés, la 6.1.0 a amélioré le diagnostic côté Mac :
« Fixed a bug where creating a container on a `podman machine` VM on Mac that attempted
to bind to a port number number 1024 would return a nonsensical error message; a clear
error explaining that privileged ports cannot be bound is now returned »
([v6.1.0](https://github.com/podman-container-tools/podman/releases/tag/v6.1.0)).

### 3.4 Volumes

Les montages par défaut sur Mac sont fixés par `containers.conf` :
`[ "/Users:/Users", "/private:/private", "/var/folders:/var/folders" ]`
([`containers.conf.5.md`, `[machine] volumes`](https://github.com/podman-container-tools/container-libs/blob/main/common/docs/containers.conf.5.md)).
Le transport est **virtiofs** sur les providers Apple
([`pkg/machine/apple/apple.go`](https://github.com/podman-container-tools/podman/blob/v6.1.0/pkg/machine/apple/apple.go)).
Aucun chiffre de performance n'est publié par le projet (cf. §9).

---

## 4. Windows

### 4.1 Ce qu'est réellement `podman machine`

« On Windows, each Podman machine is backed by a virtualized Windows Subsystem for
Linux (WSLv2) distribution or an Hyper-V virtual machine »
([`docs/tutorials/podman-for-windows.md`](https://github.com/podman-container-tools/podman/blob/v6.1.0/docs/tutorials/podman-for-windows.md)).
Le **défaut est `wsl`** : le code résout via
`define.ParseVMType(provider, define.WSLVirt)`
([`pkg/machine/provider/platform_windows.go`](https://github.com/podman-container-tools/podman/blob/v6.1.0/pkg/machine/provider/platform_windows.go)),
ce que la table de `containers.conf(5)` reprend (défaut `wsl`, optionnel `hyperv`).

L'image de VM n'est pas embarquée dans l'installeur : `podman machine init` « will pull
a custom Fedora OCI image (Fedora CoreOS when using Hyper-V) as an OCI artifact from
`quay.io/podman/machine-os` »
([même tutoriel](https://github.com/podman-container-tools/podman/blob/v6.1.0/docs/tutorials/podman-for-windows.md)).

### 4.2 Prérequis et ligne de partage

**Version d'OS.** « Because Podman uses WSLv2 or Hyper-V recent features, you need
**Windows 11 or later**. Internally, WSL and Hyper-V use virtualization, so your system
must support and have hardware virtualization enabled. If you are running Windows on a
VM, you must have a VM that supports nested virtualization »
([tutoriel](https://github.com/podman-container-tools/podman/blob/v6.1.0/docs/tutorials/podman-for-windows.md)).
Cohérent avec les notes de la 6.0.0 : « Support for running on Windows 10 has been
removed » ([v6.0.0](https://github.com/podman-container-tools/podman/releases/tag/v6.0.0)).

**Édition.** « Hyper-V is only available on Windows Enterprise, Pro, or Education
editions (not Home) » (même tutoriel). WSL n'a pas cette restriction.

**Ce qu'une application tierce peut faire sans intervention, et ce qu'elle ne peut pas :**

- Le MSI supporte **deux portées**. « **User scope (per-user)**: No administrator
  privileges required. Files are installed in the user's profile directory
  (`%LOCALAPPDATA%\Programs\Podman`) […] This is the default scope. » et
  « **Machine scope (per-machine)**: Requires administrator privileges »
  (même tutoriel). Donc **l'installation de Podman lui-même ne requiert pas
  d'administrateur** si l'on reste en portée utilisateur.
- **WSL, en revanche, n'est plus installé par Podman** : « **The Podman installer no
  longer automatically installs WSL.** If WSL is not installed, you can install it
  manually by running `wsl --install` from an administrator PowerShell prompt. »
  Idem pour Hyper-V : `Enable-WindowsOptionalFeature -Online -FeatureName
Microsoft-Hyper-V -All` en invite administrateur (même tutoriel). **C'est la
  frontière la plus dure côté Windows.**
- **Hyper-V ajoute ses propres exigences.** « The command to initialize the first
  Hyper-V Podman machine, and the command to remove the last one, both require
  administrator privileges because they create and delete machine-scope registry keys.
  Additionally, all Hyper-V machine commands require that the current user is a member
  of the Hyper-V Administrators group. » Le contournement introduit en 6.0 est
  `podman system hyperv-prep`, lancé une fois par un administrateur, après quoi
  « no machine operation requires administrator privileges » (même tutoriel).
  Les notes de la 6.0.0 précisent en outre que démarrer et arrêter une VM hyperv ne
  requiert plus d'élévation, mais **uniquement pour les VM nouvellement créées**
  ([v6.0.0](https://github.com/podman-container-tools/podman/releases/tag/v6.0.0)).
- **Les deux providers ne cohabitent pas à l'exécution** : « WSL and Hyper-V machines
  cannot run simultaneously. You must stop machines using one provider before starting
  machines with the other » (même tutoriel).

**Contenu du MSI** : « The release artifacts (`podman.exe`, `gvproxy.exe`,
`win-sshproxy.exe` and docs) »
([`contrib/win-installer/build.ps1`](https://github.com/podman-container-tools/podman/blob/v6.1.0/contrib/win-installer/build.ps1)).
`gvproxy` et `win-sshproxy` sont téléchargés depuis les releases de
`containers/gvisor-tap-vsock`
([`Makefile`, cible `win-gvproxy-%`](https://github.com/podman-container-tools/podman/blob/v6.1.0/Makefile)).
Aucune image de VM dans l'installeur.

Note d'artefacts : la 5.8.6 publiait des `.exe` **et** des `.msi` ; la 6.1.0 ne publie
plus que des `.msi` (`podman-installer-windows-amd64.msi`,
`podman-installer-windows-arm64.msi`), pour les deux architectures
([assets v5.8.6](https://github.com/podman-container-tools/podman/releases/tag/v5.8.6),
[assets v6.1.0](https://github.com/podman-container-tools/podman/releases/tag/v6.1.0)).

### 4.3 Rootless, ports, socket Docker

Le tutoriel Windows est la source la plus explicite sur le sujet, et vaut aussi pour
macOS dans son principe : « On the embedded guest environment, Podman can either be run
under the root user (rootful) or a non-privileged user (rootless). For behavioral
consistency with Podman on Linux, **rootless is the default**. » avec cet avertissement :
« **Rootful and Rootless containers are distinct and isolated from one another.** Podman
commands against one (e.g., podman ps) will not represent results/state for the other »
([tutoriel](https://github.com/podman-container-tools/podman/blob/v6.1.0/docs/tutorials/podman-for-windows.md)).

Ports : « Port forwarding also works as expected; ports will be bound against localhost
(127.0.0.1). **Note:** When running as rootless (the default), you must use a port
greater than 1023. » Le contournement documenté est
`podman machine set --rootful` (même tutoriel).

Socket Docker : contrairement à macOS, aucun helper root n'est nécessaire. « API
forwarding listening on: `npipe:////./pipe/docker_engine` […] Docker API clients default
to this address. You do not need to set `DOCKER_HOST`. » En cas de conflit avec un autre
service déjà à l'écoute, Podman affiche le `DOCKER_HOST` de repli
(`npipe:////./pipe/podman-machine-default`) (même tutoriel).

Nouveauté 6.1.0 spécifique à Windows : « A new option, `force_port_listen`, has been
added to `containers.conf`. This is required to be set when running Podman on WSL to
support port forwarding from the Windows host. It is automatically set on newly-created
`podman machine` VMs on Windows using the WSL provider »
([v6.1.0](https://github.com/podman-container-tools/podman/releases/tag/v6.1.0)).
Le mot important est **newly-created** : une VM créée avant la 6.1 ne l'a pas.
Le détail de l'option est dans `containers.conf(5)` : sans elle Podman n'appelle pas
`listen()` sur les ports en rootful, le trafic étant redirigé par des règles de pare-feu
([`containers.conf.5.md`](https://github.com/podman-container-tools/container-libs/blob/main/common/docs/containers.conf.5.md)).

### 4.4 Volumes et chemins

Trois notations sont documentées comme équivalentes, depuis PowerShell comme depuis le
shell WSL : chemin Windows (`c:\Users\User\myfolder`), chemin « unixy » (`/c/Users/...`)
et chemin local au système de fichiers WSL (`/var/myfolder`). La documentation demande
seulement de « quote or escape the Windows path portion » quand on utilise des chemins
Windows depuis Linux
([tutoriel, section « Volume Mounting »](https://github.com/podman-container-tools/podman/blob/v6.1.0/docs/tutorials/podman-for-windows.md)).

Sur les performances, la seule indication du projet est indirecte : la section
« Accessing the Podman Linux Environment » cite comme motif d'entrer dans la VM
« Using a workflow that relies on **EXT4 filesystem performance** or behavior semantics »
(même tutoriel). Aucun chiffre, aucune mention explicite de 9p ou drvfs (cf. §9).

Enfin, `--user-mode-networking` est **exclusivement** un levier WSL : « This option can
only be used for the WSL provider on Windows. On all other platforms this option is
ignored and user mode networking will always be `true` there because these providers
always depend on gvproxy ». Son intérêt est les VPN qui filtrent le trafic des
interfaces de VM : « By enabling user-mode networking VPNs observe all podman machine
traffic as coming from the host »
([`options/user-mode-networking.md`](https://github.com/podman-container-tools/podman/blob/v6.1.0/docs/source/markdown/options/user-mode-networking.md)).

---

## 5. Linux

### 5.1 Pas de VM, mais des prérequis système

Sur Linux, `podman machine` « can be optionally used »
([`podman-machine-list.1.md.in`](https://github.com/podman-container-tools/podman/blob/v6.1.0/docs/source/markdown/podman-machine-list.1.md.in)),
avec `qemu` comme unique provider et aucun optionnel
([`containers.conf.5.md`](https://github.com/podman-container-tools/container-libs/blob/main/common/docs/containers.conf.5.md)).
Le moteur tourne nativement. Podman est distribué par les paquets des distributions
(`dnf`, `apt`, `pacman`, `apk`, `zypper`, `emerge`)
([podman.io/docs/installation](https://podman.io/docs/installation)).

Deux exigences globales issues de la 6.0 méritent d'être notées ici : **cgroups v1 n'est
plus supporté** et **CNI a été retiré au profit de netavark**
([v6.0.0](https://github.com/podman-container-tools/podman/releases/tag/v6.0.0)).

### 5.2 « Rootless » au sens strict

C'est le seul OS où le terme a son sens plein. Le mécanisme est décrit sans ambiguïté :
« Rootless Podman is not, and will never be, root; it's not a `setuid` binary, and gains
no privileges when it runs. Instead, Podman makes use of a **user namespace** to shift
the UIDs and GIDs of a block of users it is given access to on the host (via the
`newuidmap` and `newgidmap` executables) »
([`docs/tutorials/rootless_tutorial.md`](https://github.com/podman-container-tools/podman/blob/v6.1.0/docs/tutorials/rootless_tutorial.md)).

Deux prérequis administrateur, non contournables par une application non privilégiée :

1. **`/etc/subuid` et `/etc/subgid`.** « Rootless Podman requires the user running it to
   have a range of UIDs listed in the files `/etc/subuid` and `/etc/subgid`. […]
   **Root privileges are required to add or update entries within these files.** »
   Format `USERNAME:UID:RANGE`, plages non chevauchantes, ou via
   `usermod --add-subuids 100000-165535 --add-subgids 100000-165535 <user>`. Toute
   modification impose ensuite `podman system migrate` pour l'utilisateur concerné
   (même tutoriel).
2. **`passt`/`pasta`.** « A user-mode networking tool for unprivileged network
   namespaces must be installed on the machine in order for Podman to run in a rootless
   environment. Podman uses **pasta** (provided by **passt**) for rootless networking »
   (même tutoriel). La 6.0 a **retiré slirp4netns** ainsi que l'option globale
   `--network-cmd-path` qui l'accompagnait
   ([v6.0.0](https://github.com/podman-container-tools/podman/releases/tag/v6.0.0)).

Le fichier `rootless.md` du dépôt est le catalogue officiel des limites, et il est court
et net sur ce qui concerne une app de dev local
([`rootless.md`](https://github.com/podman-container-tools/podman/blob/v6.1.0/rootless.md)) :

- « **Podman can not create containers that bind to ports < 1024.** The kernel does not
  allow processes without `CAP_NET_BIND_SERVICE` to bind to low ports. You can modify
  the `net.ipv4.ip_unprivileged_port_start` sysctl to change the lowest port. »
  Autres voies citées : proxy, règle de pare-feu, ou outil de redirection.
- « A standard rootless configuration only gives containers access to **65536 UIDs and
  GIDs** ; images with higher UIDs and GIDs cannot be used. »
- « **Does not work on NFS or parallel filesystem homedirs** » ; « Requires a writable
  home directory that is not mounted with `noexec` or `nodev` ».
- « Only supported storage drivers are overlay (optionally using `fuse-overlayfs`) and
  VFS » ; overlay natif non privilégié demande un noyau >= 5.12/5.13 selon SELinux.
- « Making device nodes within a container fails, even when using privileged
  containers » ; `podman container checkpoint`/`restore` indisponibles (CRIU exige root).
- « No support for setting resource limits on systems using cgroups v1 ».

Sur les performances, le guide officiel classe les pilotes de stockage « from fastest to
slowest : native overlayfs, fuse-overlayfs, vfs » et recommande **crun** comme runtime
OCI (« The fastest OCI runtime is probably crun »)
([`docs/tutorials/performance.md`](https://github.com/podman-container-tools/podman/blob/v6.1.0/docs/tutorials/performance.md)).

### 5.3 Distribution : ce que le projet publie pour Linux

**Aucun binaire Podman complet n'est publié sur les releases GitHub pour Linux.** Les
seuls artefacts Linux de la 6.1.0 sont `podman-remote-static-linux_amd64.tar.gz` et
`podman-remote-static-linux_arm64.tar.gz`, et la règle Makefile qui les produit se
contente d'empaqueter le binaire `bin/podman-remote-static-linux_<arch>`, c'est-à-dire
**le client distant seul**, sans moteur
([`Makefile`, cible `release-artifacts`](https://github.com/podman-container-tools/podman/blob/v6.1.0/Makefile),
[assets v6.1.0](https://github.com/podman-container-tools/podman/releases/tag/v6.1.0)).
La cible `podman-release-%.tar.gz` construit bien un arbre d'installation Linux complet
(binaires, docs, units systemd), mais elle **n'est pas appelée** par
`release-artifacts` et son résultat n'est pas publié dans les assets de la release
(même Makefile).

---

## 6. Distribution, licences, redistribuabilité

### 6.1 Artefacts publiés, par OS et par architecture (release `v6.1.0`)

| Asset                                                       | OS / arch           | Contenu, d'après les règles de construction                                                      |
| ----------------------------------------------------------- | ------------------- | ------------------------------------------------------------------------------------------------ |
| `podman-installer-macos-arm64.pkg`                          | macOS arm64         | `podman`, `vfkit` (0.6.4), `gvproxy`, `krunkit` (1.3.2), `podman-mac-helper`, dans `/opt/podman` |
| `podman-remote-release-darwin_arm64.zip`                    | macOS arm64         | `podman-remote` + docs + `podman-mac-helper` **seulement**                                       |
| `podman-installer-windows-amd64.msi` / `-arm64.msi`         | Windows x64 / arm64 | `podman.exe`, `gvproxy.exe`, `win-sshproxy.exe`, docs                                            |
| `podman-remote-release-windows_amd64.zip` / `_arm64.zip`    | Windows x64 / arm64 | `podman-remote` + docs + `gvproxy.exe` + `win-sshproxy.exe`                                      |
| `podman-remote-static-linux_amd64.tar.gz` / `_arm64.tar.gz` | Linux x64 / arm64   | **client distant statique seul**, pas de moteur                                                  |
| `shasums`                                                   | tous                | sommes de contrôle des assets                                                                    |

Sources : [assets v6.1.0](https://github.com/podman-container-tools/podman/releases/tag/v6.1.0),
[`Makefile`](https://github.com/podman-container-tools/podman/blob/v6.1.0/Makefile),
[`contrib/pkginstaller/Makefile`](https://github.com/podman-container-tools/podman/blob/v6.1.0/contrib/pkginstaller/Makefile),
[`contrib/pkginstaller/README.md`](https://github.com/podman-container-tools/podman/blob/v6.1.0/contrib/pkginstaller/README.md),
[`contrib/win-installer/build.ps1`](https://github.com/podman-container-tools/podman/blob/v6.1.0/contrib/win-installer/build.ps1).

**Aucune image de VM n'est jamais publiée dans ces assets** : elle est tirée à la demande
depuis `quay.io/podman/machine-os` en tant qu'artefact OCI, au premier
`podman machine init`
([tutoriel Windows](https://github.com/podman-container-tools/podman/blob/v6.1.0/docs/tutorials/podman-for-windows.md)).
La conséquence pour un embarquement offline est directe.

### 6.2 Licences

| Composant                                    | Licence        | Source                                                                                     |
| -------------------------------------------- | -------------- | ------------------------------------------------------------------------------------------ |
| podman                                       | **Apache-2.0** | [`LICENSE` @ v6.1.0](https://github.com/podman-container-tools/podman/blob/v6.1.0/LICENSE) |
| gvisor-tap-vsock (`gvproxy`, `win-sshproxy`) | Apache-2.0     | [`containers/gvisor-tap-vsock`](https://github.com/containers/gvisor-tap-vsock)            |
| netavark                                     | Apache-2.0     | [`containers/netavark`](https://github.com/containers/netavark)                            |
| aardvark-dns                                 | Apache-2.0     | [`containers/aardvark-dns`](https://github.com/containers/aardvark-dns)                    |
| conmon                                       | Apache-2.0     | [`containers/conmon`](https://github.com/containers/conmon)                                |
| libkrun                                      | Apache-2.0     | [`libkrun/libkrun`](https://github.com/libkrun/libkrun)                                    |
| krunkit                                      | Apache-2.0     | [`libkrun/krunkit`](https://github.com/libkrun/krunkit)                                    |
| **crun**                                     | **GPL-2.0**    | [`containers/crun`](https://github.com/containers/crun)                                    |
| **podman-compose**                           | **GPL-2.0**    | [`containers/podman-compose`](https://github.com/containers/podman-compose)                |

(Champ `license.spdx_id` de l'API GitHub, relevé le 21 août 2026, sauf `LICENSE` de
podman lu directement au tag.)

Point d'attention factuel : les deux composants sous GPL-2.0 ne se trouvent pas au même
endroit. **crun** vit **dans la VM** sur macOS/Windows (c'est le runtime OCI, il ne
tourne pas sur l'hôte), tandis que **podman-compose** est un script Python à installer
séparément (cf. §7.4) et n'est **pas** distribué par Podman. Les binaires hôtes livrés
par les installeurs officiels sont tous Apache-2.0 dans la liste ci-dessus.
La question « puis-je redistribuer ces artefacts dans mon app » n'a **pas** été
instruite au-delà des licences elles-mêmes (marque, politique de distribution) : cf. §9.

### 6.3 Cadence et support

Rappel du §1 : mineures en février, mai, août, novembre, patchs à la demande, une branche
par mineure, branches `-rhel` pour le support long terme aval
([`RELEASE_PROCESS.md`](https://github.com/podman-container-tools/podman/blob/v6.1.0/RELEASE_PROCESS.md)).
La coexistence observée de `v6.1.0` (12 août) et `v5.8.6` (13 août) montre qu'une ligne
mineure antérieure continue de recevoir des patchs après une nouvelle mineure. La durée
de cette continuation n'est **pas** documentée (cf. §9).

Point de couplage à connaître : la 6.0.0 impose des versions compagnes précises. « Podman
v6.0.0 must be used with Buildah v1.44.0, Skopeo v1.23, Netavark and Aardvark v2.0.0, and
configuration files from the container-libs repository's common/v0.68.0 release »
([v6.0.0](https://github.com/podman-container-tools/podman/releases/tag/v6.0.0)) ;
la 6.1.0 met à jour Buildah en v1.45.0 et common en v0.69.1
([v6.1.0](https://github.com/podman-container-tools/podman/releases/tag/v6.1.0)).
Les dernières versions de netavark et aardvark-dns sont `v2.1.0`, toutes deux publiées le
6 août 2026 (API GitHub, releases des dépôts respectifs).

---

## 7. Écarts fonctionnels vis-à-vis de Docker

### 7.1 Réseau rootless

Le mode réseau par défaut en rootless est **pasta**, « This is the default for rootless
containers and **only supported in rootless mode** »
([`options/network.md`](https://github.com/podman-container-tools/podman/blob/v6.1.0/docs/source/markdown/options/network.md)).
Sa limite structurante pour un environnement multi-services est explicitée dans le
tutoriel réseau : « One of the drawbacks of pasta networking is that **containers are
isolated from each other by default**. Unlike the bridge approach, there is no virtual
network. For containers to communicate with each other, they can use the port mappings
with the host system, or they can be put into a Pod where they share the same network
namespace »
([`docs/tutorials/basic_networking.md`](https://github.com/podman-container-tools/podman/blob/v6.1.0/docs/tutorials/basic_networking.md)).
`rootless.md` ajoute la cause : pasta recopie l'adresse IP de l'interface principale,
donc « connections to that IP from containers do not work »
([`rootless.md`](https://github.com/podman-container-tools/podman/blob/v6.1.0/rootless.md)).
Le contournement standard est un **réseau bridge netavark défini par l'utilisateur**, que
le rootless sait aussi faire : « Rootless users can also use netavark for bridge
networking »
([`basic_networking.md`](https://github.com/podman-container-tools/podman/blob/v6.1.0/docs/tutorials/basic_networking.md)).

**Préservation de l'IP source client.** Sur un réseau bridge rootless, le forwarding
passe par `rootlessport`, « a userspace proxy that **does not preserve client source
IPs** ». L'alternative `rootless_port_forwarder="pasta"` la préserve mais est
**expérimentale** et exige une version de passt fournissant `pesto`
(« requires a version of passt (>= `passt-0^20260507.g1afd4ed`) that ships the `pesto`
binary ») ([`rootless.md`](https://github.com/podman-container-tools/podman/blob/v6.1.0/rootless.md),
[`options/publish.md`](https://github.com/podman-container-tools/podman/blob/v6.1.0/docs/source/markdown/options/publish.md)).
La 6.1.0 y a ajouté « IPv6 port forwarding with source IP preservation »
([v6.1.0](https://github.com/podman-container-tools/podman/releases/tag/v6.1.0)).
`containers.conf(5)` avertit par ailleurs : « This option must only be changed when no
containers are running »
([`containers.conf.5.md`](https://github.com/podman-container-tools/container-libs/blob/main/common/docs/containers.conf.5.md)).

**`--network host`** existe mais porte un avertissement de sécurité en toutes lettres :
« Warning: This gives the container full access to abstract Unix domain sockets and to
TCP/UDP sockets bound to localhost. […] use of this option may be considered a security
vulnerability »
([`options/network.md`](https://github.com/podman-container-tools/podman/blob/v6.1.0/docs/source/markdown/options/network.md)).
Il ne lève pas la contrainte des ports privilégiés en rootless, qui est une règle noyau
([`rootless.md`](https://github.com/podman-container-tools/podman/blob/v6.1.0/rootless.md)).
Changement de comportement en 6.0 à noter : « Containers created with `--net=host` will
now use `127.0.0.1` for their `host.containers.internal` address, instead of a public IP
of the machine » ([v6.0.0](https://github.com/podman-container-tools/podman/releases/tag/v6.0.0)).

### 7.2 DNS des conteneurs

Deux faits à ne pas confondre.

Le réseau par défaut n'a **pas** de DNS : « The default network `podman` with netavark is
memory-only. **It does not support dns resolution because of backwards compatibility with
Docker.** »
([`basic_networking.md`](https://github.com/podman-container-tools/podman/blob/v6.1.0/docs/tutorials/basic_networking.md)).
La résolution de noms entre conteneurs suppose donc un réseau défini par l'utilisateur,
sur lequel netavark lance **aardvark-dns**, « an authoritative dns server for `A/AAAA`
container records […] mostly intended to be used with Netavark **which will launch it
automatically if both are installed** »
([`containers/aardvark-dns`](https://github.com/containers/aardvark-dns),
[`containers/netavark`](https://github.com/containers/netavark)).

### 7.3 `host.containers.internal` et `host.docker.internal`

Podman ajoute automatiquement ces deux noms à `/etc/hosts` du conteneur, résolus vers
l'adresse `host-gateway`. Mais **sous `podman machine`, le mécanisme change** :
« If Podman is running in a virtual machine using `podman machine` (this includes Mac and
Windows hosts), Podman will silently skip adding the internal hostnames to `/etc/hosts`,
unless an IP address was configured manually; **the internal hostnames are resolved by the
gvproxy DNS resolver instead** »
([`options/add-host.md`](https://github.com/podman-container-tools/podman/blob/v6.1.0/docs/source/markdown/options/add-host.md)).
La même page note que la détermination de `host-gateway` n'est pas garantie sur Linux
(« there's no guarantee that Podman can determine the host-gateway address
automatically »), auquel cas `host_containers_internal_ip` dans `containers.conf` prend
le relais.

### 7.4 Compose : rien n'est fourni

C'est probablement l'écart le plus net avec Docker Desktop. La page de manuel est sans
équivoque : « **podman compose** is a **thin wrapper around an external compose provider**
such as `docker-compose` or `podman-compose`. This means that `podman compose` is
executing another tool that implements the compose functionality but sets up the
environment in a way to let the compose provider communicate transparently with the local
Podman socket. » Et : « The default compose providers are `docker-compose` and
`podman-compose`. **If installed**, `docker-compose` takes precedence »
([`podman-compose.1.md.in`](https://github.com/podman-container-tools/podman/blob/v6.1.0/docs/source/markdown/podman-compose.1.md.in)).

Points de réglage : `compose_providers` dans la table `[engine]` de `containers.conf`,
ou la variable `PODMAN_COMPOSE_PROVIDER` ; l'avertissement émis à chaque invocation se
désactive via `compose_warning_logs=false` ou `PODMAN_COMPOSE_WARNING_LOGS`
([même page](https://github.com/podman-container-tools/podman/blob/v6.1.0/docs/source/markdown/podman-compose.1.md.in),
[`containers.conf.5.md`](https://github.com/podman-container-tools/container-libs/blob/main/common/docs/containers.conf.5.md)).

Le provider `podman-compose` est un projet distinct : « An implementation of Compose Spec
with Podman backend », dépendant de **Python 3.9 ou plus** et de PyYAML/python-dotenv,
sous **GPL-2.0**, dernière version `v1.6.0` du 3 juin 2026
([`containers/podman-compose`](https://github.com/containers/podman-compose)).
Son README documente aussi l'autre voie, celle du socket : « you can setup a
`podman.socket` and use unmodified `docker-compose` that talks to that socket but in this
case you lose the process-model (ex. `docker-compose build` will send a possibly large
context tarball to the daemon) » (même README).

### 7.5 Compatibilité de l'API Docker

Podman expose deux arbres d'API sur la même socket : le natif Libpod et une couche de
compatibilité Docker
([`podman-system-service.1`](https://docs.podman.io/en/latest/markdown/podman-system-service.1.html)).

Le **niveau réel** se lit dans le code, pas dans la page de manuel. Au tag `v6.1.0` :
l'arbre `Compat` annonce `CurrentAPI = 1.44.0` et `MinimalAPI = 1.24.0`, l'arbre `Libpod`
`CurrentAPI = 6.1.0` et `MinimalAPI = 4.0.0`
([`version/version.go`](https://github.com/podman-container-tools/podman/blob/v6.1.0/version/version.go)).
Les notes de la 6.1.0 confirment la trajectoire : « The Compat API has seen further
changes to improve support for the **Docker v1.44 API** […] **Preparations have begun to
implement support for the v1.45 API** »
([v6.1.0](https://github.com/podman-container-tools/podman/releases/tag/v6.1.0)).

⚠️ **La page de manuel est périmée sur ce point** : `podman-system-service.1.md` dit
encore « a compatibility layer offering support for the **Docker v1.40 API** » au tag
v6.1.0
([`podman-system-service.1.md`](https://github.com/podman-container-tools/podman/blob/v6.1.0/docs/source/markdown/podman-system-service.1.md)).
En cas de doute, le code fait foi.

Sockets côté Linux : `unix://$XDG_RUNTIME_DIR/podman/podman.sock` en rootless,
`unix:///run/podman/podman.sock` en rootful, avec `DOCKER_HOST` pointé dessus pour les
outils Docker (même page de manuel). Aucune liste officielle des endpoints Docker non
implémentés n'a été trouvée (cf. §9).

---

## 8. Ce qui est explicitement marqué expérimental, retiré ou déconseillé

**Expérimental, dit tel quel par les sources officielles :**

- `rootless_port_forwarder="pasta"` : « This option is **experimental** and subject to
  change », répété dans trois sources
  ([`containers.conf.5.md`](https://github.com/podman-container-tools/container-libs/blob/main/common/docs/containers.conf.5.md),
  [`options/network.md`](https://github.com/podman-container-tools/podman/blob/v6.1.0/docs/source/markdown/options/network.md),
  [`options/publish.md`](https://github.com/podman-container-tools/podman/blob/v6.1.0/docs/source/markdown/options/publish.md)).
  Les notes de la 6.0 précisent l'intention : « The default remains `rootlessport` […]
  but we will investigate switching at a later date **when stability is more certain** »
  ([v6.0.0](https://github.com/podman-container-tools/podman/releases/tag/v6.0.0)).
- **Quadlet, units `.artifact`** : « **WARNING: Experimental Unit.** This unit is
  considered experimental and still in development. Inputs, options, and outputs are all
  subject to change »
  ([`podman-systemd.unit.5.md`](https://github.com/podman-container-tools/podman/blob/v6.1.0/docs/source/markdown/podman-systemd.unit.5.md)).

**Retiré en 6.0** (source unique : [notes v6.0.0](https://github.com/podman-container-tools/podman/releases/tag/v6.0.0)) :
support des **Mac Intel**, support de **Windows 10**, **slirp4netns** et
`--network-cmd-path`, **cgroups v1**, **BoltDB**, **CNI**, l'option
`podman machine list --all-providers`.

**Non supporté / restreint, dit tel quel :**

- « A new command has been added, `podman machine os update` […] Please note that this is
  **not supported with the `wsl` provider** »
  ([v6.0.0](https://github.com/podman-container-tools/podman/releases/tag/v6.0.0)).
- L'allègement des droits Hyper-V « **only works with newly-created VMs** » (même source),
  et `force_port_listen` sur WSL n'est posé automatiquement que sur les VM
  « newly-created » ([v6.1.0](https://github.com/podman-container-tools/podman/releases/tag/v6.1.0)).
- Rosetta : « **Supported on AppleHV(arm64) machines only** », donc pas sur le provider
  par défaut ([`containers.conf.5.md`](https://github.com/podman-container-tools/container-libs/blob/main/common/docs/containers.conf.5.md)).
- WSL et Hyper-V « cannot run simultaneously »
  ([tutoriel Windows](https://github.com/podman-container-tools/podman/blob/v6.1.0/docs/tutorials/podman-for-windows.md)).

**Déconseillé :** l'installation macOS via Homebrew, « It's not recommended to install via
Homebrew because it is a community-maintained package manager, and we cannot guarantee the
stability of the Podman installation » ([podman.io/docs/installation](https://podman.io/docs/installation)).

---

## 9. Incertitudes et non vérifiable

Ce qui suit n'a **pas** pu être établi par une source primaire, et n'est donc affirmé
nulle part ci-dessus.

1. **Politique de fin de support des lignes mineures amont.** `RELEASE_PROCESS.md`
   documente le branchement et la cadence, mais aucune durée de support ni date d'EOL
   pour une ligne mineure amont. On observe seulement que `v5.8.6` (13 août 2026) suit
   `v6.1.0` (12 août 2026) ; on ne peut pas en déduire combien de temps la 5.x continuera.
   _(à valider auprès du projet.)_

2. **Performances des montages de volumes.** Aucun chiffre officiel, ni sur macOS
   (virtiofs) ni sur Windows (WSL). Le seul indice amont est indirect : le tutoriel
   Windows cite comme motif d'entrer dans la VM « a workflow that relies on EXT4
   filesystem performance or behavior semantics ». **Le mécanisme exact de montage côté
   WSL (drvfs, 9p, plan9) n'apparaît dans aucune source Podman primaire** : une recherche
   du terme `drvfs` dans le dépôt ne retourne rien. _(à valider ; relève de la
   documentation Microsoft, hors périmètre des sources exigées.)_

3. **Version minimale de macOS annoncée par l'installeur lui-même.** Aucune source
   primaire ne l'énonce. Les seuls seuils trouvés sont indirects : 13.0 dans le contrôle
   `appleHvInstalled()` du code, et macOS 14+ dans le README de krunkit. Le fichier
   `contrib/pkginstaller/Distribution.in` déclare encore
   `hostArchitectures="x86_64,arm64"` au tag v6.1.0, alors que seul un `.pkg` arm64 est
   publié : incohérence non expliquée par la source. _(à valider.)_

4. **Redistribuabilité pratique des artefacts par une application tierce.** Les licences
   des composants sont établies (§6.2), mais **aucune source primaire n'a été instruite
   sur la marque « Podman », la politique de redistribution des installeurs signés/notariés,
   ni sur l'obligation d'attribution en cas d'embarquement**. La signature et la
   notarisation Apple du `.pkg` sont visibles dans le Makefile, ce qui implique que
   ré-empaqueter les binaires demanderait une resignature ; les conséquences n'ont pas été
   documentées. _(à valider auprès du projet / d'un avis juridique.)_

5. **Licence de `passt`/`pasta`.** Le composant est hors GitHub (passt.top) et n'a pas
   été vérifié à sa source. Il n'est de toute façon pas distribué par Podman, mais fourni
   par les distributions Linux. _(à valider.)_

6. **Liste des endpoints de l'API Docker non implémentés.** Le niveau annoncé (compat
   v1.44 courant, v1.24 minimal) est établi par le code, mais **aucun document officiel
   n'énumère les écarts d'implémentation** endpoint par endpoint. La seule trace amont
   est la mention en 6.1.0 de « the deprecation of several fields removed in that
   release », sans détail. _(à valider par test réel contre la socket.)_

7. **Contenu exact des artefacts publiés.** Il a été déduit des règles de construction au
   tag `v6.1.0` (Makefiles, `build.ps1`), **pas** d'un déballage des `.pkg`/`.msi`
   réellement publiés. Le README de `pkginstaller` et son Makefile divergent déjà
   (le README ne mentionne pas krunkit), ce qui invite à vérifier sur l'artefact.
   _(à valider.)_

8. **Podman Desktop : documentation en retard sur Podman 6.** Les pages d'installation
   annoncent encore « Windows 10 Build 19043 or later, or Windows 11 » et des variantes
   Intel pour macOS
   ([windows-install](https://podman-desktop.io/docs/installation/windows-install),
   [macos-install](https://podman-desktop.io/docs/installation/macos-install)),
   alors que Podman 6.0 a retiré Windows 10 et les Mac Intel. Une explication plausible
   ressort de la configuration de Podman Desktop `v1.29.1` (dernière version, 31 juillet
   2026), qui épingle **Podman 6.0.2** pour Windows x64/arm64 et macOS arm64, mais
   **Podman 5.8.5** pour macOS x64
   ([`podman.json`](https://github.com/podman-desktop/podman-desktop/blob/v1.29.1/extensions/podman/packages/extension/src/podman.json)).
   **Ce lien de causalité n'est cependant pas affirmé par une source primaire** : c'est
   une corrélation, pas une explication documentée. _(à valider.)_

9. **Podman Desktop n'a pas été instruit au-delà de ses pages d'installation.** Sa
   version minimale de macOS n'est pas documentée sur la page consultée, et son rôle
   éventuel comme dépendance n'a pas été évalué (il est sous Apache-2.0, dépôt
   `podman-desktop/podman-desktop`).

10. **Comportement de `podman compose` sur macOS et Windows.** La page de manuel cite
    « the supported platforms (i.e., Linux, Mac OS, Windows) » à propos de la précédence
    de `docker-compose`, mais **aucune source ne précise comment le provider externe est
    censé être installé sur macOS/Windows** ni s'il tourne sur l'hôte ou dans la VM.
    _(à valider par test réel.)_
