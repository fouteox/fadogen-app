# Comment Lerd gère son binaire Podman — Relevé de faits

> **Statut : document de faits. Aucune décision, aucune implémentation.** Il documente
> ce que fait le projet voisin **Lerd** (Go, « Podman-native, rootless ») avec son
> runtime Podman, pour servir d'entrée au cadrage `podman-migration.md`. Aucun
> jugement de transposabilité n'est porté ici.
>
> **Source primaire = le code du dépôt local** `/Users/florian/Developer/fadogen/lerd`,
> commit **`b176355a`** (« Merge pull request #1541 from lerd-env/docs/seo-landing-pages »).
> Relevé effectué le **2026-08-21**. Lecture seule, aucune écriture dans ce dépôt.
>
> Chaque affirmation porte sa référence `chemin/fichier:ligne`. Ce qui n'a pas pu être
> établi est regroupé en fin de document sous _« Incertitudes et non vérifiable »_, et
> les écarts entre le code et la documentation sont signalés tels quels, sans arbitrage.

---

## 0. Synthèse par OS

|                                         | **Linux (natif)**                                                                                                                                                                                                                                                                                       | **macOS**                                                                                                                                                                                                            | **Windows / WSL2**                                                                                                                                                                                    |
| --------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| **Origine du binaire Podman**           | **Dépendance système préinstallée.** Fourni par le gestionnaire de paquets de la distribution. Les paquets apt (PPA) et dnf (COPR) le déclarent en dépendance ; `install.sh` détecte l'absence et **propose** de l'installer via `pacman`/`apt`/`dnf`/`zypper` (`install.sh:288`, `install.sh:350-367`) | **Dépendance Homebrew.** La formule `lerd` déclare `depends_on "podman"` restreint à mac (`.goreleaser.yml:150-152`) ; `install.sh` propose `brew install podman` si absent (`install.sh:271`, `install.sh:333-339`) | **Dépendance système, installée à la main par l'utilisateur.** `sudo apt install -y podman uidmap fuse-overlayfs slirp4netns …` documenté comme étape manuelle (`docs/getting-started/wsl2.md:83-88`) |
| **Jamais embarqué / jamais téléchargé** | Aucun `go:embed` ne contient de binaire Podman (`grep go:embed` : seuls docs, icônes, quadlets, units systemd, bridges PHP) ; aucun goreleaser `archives.files` ne l'inclut (`.goreleaser.yml:106-140`)                                                                                                 | idem                                                                                                                                                                                                                 | idem                                                                                                                                                                                                  |
| **Emplacement sur le disque**           | Résolu dynamiquement par `exec.LookPath("podman")` (`internal/podman/exec.go:36`), donc le `$PATH` système                                                                                                                                                                                              | `LookPath`, puis repli explicite sur `/opt/homebrew/bin/podman` et `/usr/local/bin/podman` quand le `PATH` est restreint sous launchd (`internal/podman/exec.go:39-46`)                                              | comme Linux                                                                                                                                                                                           |
| **Vérification d'intégrité**            | **Aucune, à aucun moment.** Lerd ne télécharge pas Podman, donc ne vérifie rien : ni checksum, ni signature, ni cosign. La confiance est déléguée au gestionnaire de paquets                                                                                                                            | **Aucune** côté Lerd, déléguée à Homebrew                                                                                                                                                                            | **Aucune** côté Lerd, déléguée à apt                                                                                                                                                                  |
| **Épinglage de version**                | **Non épinglé.** Seulement un **plancher 4.5** vérifié à l'exécution (`internal/cli/doctor.go:124`) et deux sondes de capacité (5.0, 6.0)                                                                                                                                                               | idem, plus une bifurcation `--provider applehv` au-delà de 6.0 (`internal/cli/startstop_darwin.go:98-103`)                                                                                                           | idem Linux                                                                                                                                                                                            |

> **Point structurant** : Lerd **possède pourtant** une machinerie de téléchargement
> épinglé + checksum, et **choisit de ne pas y mettre Podman**. Le manifeste
> `internal/tools/tools.yaml:4-23` épingle `composer 2.10.2`, `fnm v1.39.0`,
> `mkcert v1.4.4` avec URL par plateforme, et `internal/download/download.go:40`
> expose un `Verified(...)` qui refuse le fichier sur `checksum mismatch`
> (`internal/download/download.go:112-115`). **Podman n'est pas dans ce manifeste.**

---

## 1. Embarqué, téléchargé, ou dépendance système ?

**Réponse unique pour les trois OS : dépendance système préinstallée.** Lerd ne
distribue jamais Podman, ni dans son archive, ni par téléchargement à l'exécution.

### Ce que le paquet distribué contient

`.goreleaser.yml` produit quatre binaires `lerd` (linux amd64/arm64, darwin amd64/arm64)
plus un `lerd-tray` CGO séparé (`.goreleaser.yml:9-104`). Les `goos` déclarés sont
uniquement `linux` et `darwin` : **aucune cible Windows native**. Les archives
n'embarquent que `README.md`, `install.sh` et, sur darwin arm64, `lerd-tray`
(`.goreleaser.yml:106-140`). Le répertoire `embed/` du dépôt ne contient que des
templates nginx, des units systemd et des quadlets (`embed/quadlet/*.container`),
pas de runtime.

### Ce que fait `install.sh`

Le script **détecte** puis **propose** l'installation, il ne l'impose pas :

- `check_cmd podman podman "container runtime"` empile `podman` dans `MISSING_PKGS`
  quand `command -v` échoue (`install.sh:147-155`, appelé en `install.sh:271` pour
  macOS et `install.sh:288` pour Linux).
- macOS : `install_packages` exige Homebrew et fait `brew install "${pkgs[@]}"`,
  ou meurt avec « Homebrew not found. Install it from https://brew.sh »
  (`install.sh:333-339`).
- Linux : dispatch par famille de distribution, `pacman -S --needed --noconfirm`,
  `apt-get install -y`, `dnf install -y`, `zypper install -y`, et `die` sur une
  famille inconnue (`install.sh:350-367`).
- Images atomiques (`rpm-ostree`) : **refus explicite d'installer**, le script se
  contente d'imprimer la commande de layering à lancer manuellement puis à rebooter
  (`install.sh:344-348`).
- Après une installation de paquets réussie sur Linux, le script exécute
  `podman system migrate` pour amorcer le stockage rootless de l'utilisateur
  (`install.sh:371-375`).

**Garde-fou dur** : quoi qu'il arrive, `cmd_install` s'arrête si `podman` reste
introuvable, avec `die "podman is required but not installed. Install it and re-run
this script."` (`install.sh:579-581`).

### Divergence paquet distribué vs `install.sh` (macOS)

Il y a **deux chemins différents** sur macOS et ils ne se recouvrent pas :

- **Voie Homebrew** (`brew install lerd`) : Podman arrive **automatiquement** comme
  dépendance de la formule, avec le commentaire explicite « On macOS podman comes
  from brew; on Linux the distro's podman is the one lerd integrates with, so no
  brew dependency there » (`.goreleaser.yml:148-152`).
- **Voie `install.sh`** : Podman n'arrive que si l'utilisateur **répond oui** au
  prompt `ask "Install missing packages now (via Homebrew)?"` (`install.sh:280-282`),
  sinon `install.sh:579` termine le script.

Sur **Linux via Homebrew**, la doc confirme que la formule ne tire **pas** Podman :
« Unlike on macOS, Podman is not pulled in as a Homebrew dependency: lerd integrates
with the distribution's own Podman » (`docs/getting-started/installation.md:139`).

### Contrôle rootless au moment de l'installation

Sur Linux seulement, `install.sh` sonde le mode rootless et se contente d'un
avertissement non bloquant : `podman info --format '{{.Host.Security.Rootless}}'`
puis `warn "Podman may not be configured for rootless — check 'podman info'"`
(`install.sh:246-255`, appelé en `install.sh:292`). Le chemin macOS ne l'appelle
jamais (`install.sh:268-283`).

**Le fichier de test fait foi.** `tests/installer/installer.bats` traite le stub
`podman info` renvoyant `true` comme la condition normale du passage
(`tests/installer/installer.bats:497-500`, `:519-520`, `:540-541`), et le test
`--check runs prerequisite checks and exits 0 when all pass` garantit qu'un hôte
avec `podman`, `unzip`, `certutil` et systemd sort en 0
(`tests/installer/installer.bats:488-504`). Autrement dit, la **spécification
testée** de l'installeur est : « Podman est présent sur la machine », pas
« Lerd le fournit ».

---

## 2. Téléchargement, source, moment, vérification, emplacement

**Il n'y a aucun téléchargement de Podman par Lerd.** Ce point est donc sans objet
pour le binaire lui-même, mais mérite deux précisions.

### Ce que Lerd télécharge réellement (contraste)

`internal/tools/tools.yaml` est le manifeste des outils hôtes que Lerd va chercher,
avec version épinglée et URL par couple `os/arch` (`internal/tools/tools.yaml:4-23`).
Son en-tête dit le modèle : « Pinned versions of the host tools lerd downloads.
Embedded in the binary as the offline fallback and fetched from GitHub before each
download, so a bad pin is fixable for every install here, without a binary release »
(`internal/tools/tools.yaml:1-3`). Le sha256 y est **optionnel** :
« is optional so a manifest published without one » (`internal/tools/tools.go:41`),
validé par `sha256Re` (`internal/tools/tools.go:57`), et appliqué par
`download.Verified` qui renvoie `checksum mismatch for %s: got %s, expected %s`
(`internal/download/download.go:112-115`). **Podman n'apparaît nulle part dans ce
manifeste.**

### Ce que Lerd tire du réseau au runtime

Ce sont des **images de conteneurs**, pas le moteur : images de base FPM préconstruites
sur GHCR, dont la fraîcheur est suivie par un label de digest de registre
`dev.lerd.fpm.base-digest` (`internal/podman/base_image.go:16`) comparé au digest
amont (`internal/podman/base_image.go:20-23`). C'est un mécanisme de fraîcheur
d'image, pas de vérification d'intégrité d'un binaire téléchargé.

### Emplacement du binaire Podman sur le disque

Lerd ne le pose jamais, il le **résout**. `PodmanBin()` est le point unique :

```go
func PodmanBin() string {
	if p, err := exec.LookPath("podman"); err == nil {
		return p
	}
	for _, candidate := range []string{
		"/opt/homebrew/bin/podman",
		"/usr/local/bin/podman",
	} {
		if _, err := exec.Command(candidate, "--version").Output(); err == nil {
			return candidate
		}
	}
	return "podman"
}
```

`internal/podman/exec.go:35-48`. Le commentaire donne la raison du repli Homebrew :
« On macOS it searches well-known Homebrew locations when PATH is restricted (e.g.
launchd services) » (`internal/podman/exec.go:32-34`). La résolution est refaite à
chaque appel, jamais mise en cache (`internal/podman/exec.go:34`).

**Discipline d'appel** : tous les `exec` Podman passent par un seul point de couture,
`execCommand`/`execCommandContext`, avec ce commentaire : « the single seam every
podman invocation in this package is built on. Tests override them to fake the
shell-out; the no-direct-exec guard keeps callers outside from bypassing it »
(`internal/podman/exec.go:18-24`). Le garde est un test, `internal/podman/no_direct_exec_test.go`.

L'état que Lerd écrit **à propos** de Podman vit sous XDG :
`~/.local/share/lerd/podman-env.json` (`internal/podman/upgradeheal.go:26-28` +
`internal/config/paths.go:38-41`) et `~/.local/share/lerd/podman-machine-lastup`
(`internal/cli/machine_restart_heal_darwin.go:18-20`), écrits en `0644` sous un
répertoire `0755` (`internal/podman/upgradeheal.go:50-53`,
`internal/cli/machine_restart_heal_darwin.go:75-76`).

---

## 3. Épinglage de version

**Podman n'est pas épinglé.** Il n'existe ni constante Go de version cible, ni
fichier de config, ni variable de build qui fixe une version de Podman. Il existe
en revanche **un plancher et deux sondes de capacité**, toutes trois évaluées à
l'exécution contre le binaire réellement présent.

### Le mécanisme de sonde

`VersionAtLeast(wantMajor, wantMinor int)` exécute `podman --version` et parse le
résultat (`internal/podman/version.go:69-79`). Le parseur est volontairement
tolérant aux suffixes de distribution : `cleanVersionToken` coupe sur `+`, `-`, `~`
pour absorber « 4.9.3+ds1 » ou « -rc1 » (`internal/podman/version.go:23-32`), et
`parsePodmanVersion` accepte « podman version 5.8.2 », « podman version 4.9.3+ds1 »,
« podman version 4.9 » (`internal/podman/version.go:10-21`).

### Les trois seuils

| Seuil                       | Où                                                     | Effet                                                                                            | Justification citée                                                                                                                                                                                                                                       |
| --------------------------- | ------------------------------------------------------ | ------------------------------------------------------------------------------------------------ | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| **≥ 4.5** (minimum dur)     | `internal/cli/doctor.go:124-132`                       | `fail("podman version", "podman "+ver+" is older than the 4.5 minimum", …)`                      | « podman 4.5 is lerd's minimum on every platform: older clients reject the quadlet units lerd emits and hit build regressions (#636). Probes the binary directly, so it reports even when the daemon/machine is down » (`internal/cli/doctor.go:121-123`) |
| **≥ 5.0** (capacité)        | `internal/podman/version.go:62-64`, sonde en `:91-110` | Décide si la clé `StopTimeout=` peut être émise dans les quadlets, sinon repli sur `PodmanArgs=` | « Added in Podman 5.0; Ubuntu 24.04 ships 4.9.3 which rejects the unit and emits no service files » (`internal/podman/version.go:60-61`)                                                                                                                  |
| **≥ 6.0** (capacité, macOS) | `internal/cli/startstop_darwin.go:98-103`              | Ajoute `--provider applehv` à `machine init`                                                     | « Podman 6 switched the macOS Apple-Silicon default to libkrun, which needs a `krunkit` binary that is not in Homebrew core, so an unpinned init fails with "krunkit: executable file not found" » (`internal/cli/startstop_darwin.go:92-97`)             |

Le repli du seuil 5.0 est explicitement conservateur : en cas d'échec de la sonde,
`stopTimeoutResult = false`, avec le raisonnement « Conservative fallback:
PodmanArgs= works on every quadlet version, while StopTimeout= breaks <5.0. Better
to use the universal escape hatch than emit a unit systemd refuses »
(`internal/podman/version.go:96-101`).

### La vraie raison du plancher 4.5

Elle n'est pas abstraite : c'est le drapeau `--dns` de `podman network create`.
`friendlyNetworkCreateError` intercepte la signature `unknown flag: --dns\n` et la
remplace par un message actionnable (`internal/podman/network.go:442-459`) :

```
podman is too old: `podman network create` does not support --dns (added in
podman 4.5). Upgrade podman to 4.5 or newer; several distro releases (Ubuntu
22.04, Zorin 17, Debian 11/12) still ship older builds, see
https://lerd.sh/getting-started/requirements for options
```

La doc reprend la même chose avec un tableau distribution par distribution
(`docs/getting-started/requirements.md:13-26` : Ubuntu 22.04 → 3.4.4, Zorin 17 →
3.4.4, Debian 12 → 4.3.1, Debian 11 → 3.0.1) et une page de dépannage dédiée
(`docs/troubleshooting.md:419-423`).

### Propagation d'une montée de version

Lerd **ne propage rien** : la montée de version vient du gestionnaire de paquets
(apt, dnf, brew, pacman) et Lerd la **subit**, puis la **détecte et se répare**.

Le fingerprint `PodmanEnv{Version, Major, Minor, NetworkBackend}` est écrit dans
`~/.local/share/lerd/podman-env.json` à chaque install/start
(`internal/podman/upgradeheal.go:19-24`), avec ce motif : « Stored at install/start
so the next run can detect a podman upgrade (which on rootless Linux silently
reshuffles storage and networking) and self-heal before the user hits the cryptic
"failed to mount runtime directory for rootless netns" wall that motivated this
(#635) » (`internal/podman/upgradeheal.go:14-18`).

**Politique de déclenchement** (`upgradeNeedsHeal`, pure et unit-testée,
`internal/podman/upgradeheal.go:101-113`) :

- premier install (`prev.Version == ""`) → aucune remédiation ;
- **changement de version majeure** → remédiation ;
- **changement de backend réseau** (`netavark` ↔ `cni`) → remédiation ;
- bump mineur ou patch → **rien**.

### Ce que devient l'état existant lors d'une montée de version

`HealPodmanUpgrade` (`internal/podman/upgradeheal.go:152-195`), **Linux uniquement**
(`:153-155`, « on macOS the runtime lives in a VM and the rootless-netns failure mode
does not exist ») :

1. **Le fingerprint est persisté AVANT toute action destructive**, pour rendre la
   remédiation « at-most-once per podman version » et empêcher qu'un échec en cours
   de route ne re-détruise les conteneurs à chaque exécution suivante
   (`internal/podman/upgradeheal.go:163-166`).
2. `RecreateNetwork("lerd", dns)` : le pont est reconstruit au format du nouveau
   backend. **Cela arrête et force-supprime les conteneurs `lerd-*`**
   (`internal/podman/upgradeheal.go:175-181`).
3. `podman system migrate` (`internal/podman/upgradeheal.go:137-139`, appelé en `:185`),
   volontairement après l'étape 2 « so `podman system migrate` below runs with them
   down (its documented precondition) ».
4. Suppression du `rootless-netns` périmé, `$XDG_RUNTIME_DIR/containers/networks/rootless-netns`
   (`internal/podman/upgradeheal.go:115-135`, appelé en `:191`).
5. La liste des conteneurs démontés est **retournée à l'appelant même en échec
   partiel**, « so nothing is left stopped » (`internal/podman/upgradeheal.go:146-149`).

**Ce qui survit** : les volumes et données de sites vivent en bind-mount sur l'hôte,
sous `~/.local/share/lerd` (`docs/reference/architecture.md:68`), donc ni la
recréation du réseau ni la reconstruction des conteneurs ne les touche. **Ce qui est
perdu** : les conteneurs eux-mêmes, recréés à partir des quadlets.

---

## 4. `podman machine` : init, maintenance, préflight

Tout ce chapitre est **macOS uniquement**. Sur Linux, la fonction est un no-op
assumé : « ensurePodmanMachineRunning is a no-op on Linux — Podman runs natively
without a VM, so no machine needs to be started before running containers »
(`internal/cli/startstop_linux.go:5-7`).

### Nom de la machine

**Lerd n'impose pas de nom.** À la création initiale il passe une chaîne vide, ce qui
laisse Podman créer sa machine par défaut (`podman-machine-default`) :
`machineInitArgs("", targetMemoryMiB, machineProvider())`
(`internal/cli/startstop_darwin.go:258`). Le paramètre `name` n'est renseigné que
lors d'une **recréation**, pour préserver un nom personnalisé
(`internal/cli/startstop_darwin.go:105-108`, `:183`).

La sélection de la machine à piloter suit un ordre fixe : d'abord celle marquée par
défaut (suffixe `*` dans `machine list`), sinon la première listée
(`internal/cli/startstop_darwin.go:237-247`), ordre répliqué à l'identique par
`selectedMachineName()` (`internal/cli/machine_restart_heal_darwin.go:22-50`).

### Les flags d'`init`

```go
func machineInitArgs(name string, targetMemoryMiB int64, provider string) []string {
	args := []string{"machine", "init", "--rootful"}
	if provider != "" {
		args = append(args, "--provider", provider)
	}
	for _, m := range requiredMachineMounts {
		args = append(args, "-v", m+":"+m)
	}
	if targetMemoryMiB > 0 {
		args = append(args, "--memory", strconv.FormatInt(targetMemoryMiB, 10))
	}
	if name != "" {
		args = append(args, name)
	}
	return args
}
```

`internal/cli/startstop_darwin.go:109-124`.

- **`--rootful`, toujours.** Le message utilisateur en donne la raison : « Enabling
  rootful mode for Podman Machine (required for ports 80/443) »
  (`internal/cli/startstop_darwin.go:307`). Noter le contraste avec le positionnement
  « rootless » du projet : le **rootless est vrai sur Linux**, la VM macOS est
  **rootful** à l'intérieur.
- **`--provider applehv`** seulement si Podman ≥ 6.0 (§3), sinon le flag est omis,
  « where applehv is already the default and --provider may be unsupported »
  (`internal/cli/startstop_darwin.go:96-97`). Un test verrouille les deux branches
  (`internal/cli/startstop_darwin_test.go:29-46`).
- **Quatre montages, tous explicites** :
  `var requiredMachineMounts = []string{"/Users", "/private", "/var/folders", "/Volumes"}`
  (`internal/cli/startstop_darwin.go:84`). Le commentaire documente un bug historique
  et sa cause exacte : « Podman's --volume is a stringArray, so supplying any -v
  replaces the whole default set (/Users, /private, /var/folders); passing only
  /Volumes (lerd <= 1.24.0) dropped the host home mount, and every bind mount sourced
  from ~/.local/share/lerd failed inside the VM with "statfs ...: no such file or
  directory" » (`internal/cli/startstop_darwin.go:78-83`).
- **`--memory`**, dimensionnée sur la RAM hôte et sur le mode d'exécution des workers.
  `hostMemoryGiB()` lit `sysctl -n hw.memsize` et retourne 0 en cas d'échec
  (`internal/cli/startstop_darwin.go:49-59`), et `recommendedVMMemoryMiB` applique la
  grille suivante (`internal/cli/podman_memory.go:17-35`) :

  | RAM hôte                       | mode conteneur | mode exec |
  | ------------------------------ | -------------- | --------- |
  | ≤ 8 Gio (ou détection échouée) | 3072 MiB       | 2048 MiB  |
  | 9 à 31 Gio                     | 4096 MiB       | 3072 MiB  |
  | ≥ 32 Gio                       | 6144 MiB       | 4096 MiB  |

  Un échec de détection retombe volontairement sur le palier 8 Gio
  (`internal/cli/podman_memory.go:29`).

- **CPU et disque ne sont jamais passés.** Aucun `--cpus` ni `--disk-size` n'apparaît
  dans `machineInitArgs` (`internal/cli/startstop_darwin.go:109-124`) ni ailleurs
  (recherche `'"machine"'` sur tout le dépôt : 19 sites d'appel, aucun ne porte ces
  flags).

### Réconciliation d'une machine existante

`ensurePodmanMachineRunning` (`internal/cli/startstop_darwin.go:198-361`) est la
fonction pivot, appelée par `lerd install` (`internal/cli/install.go:175`),
`lerd start` (`internal/cli/startstop.go:404`), `lerd machine reset`
(`internal/cli/machine_reset_darwin.go:59`) et le heal overlay
(`internal/cli/overlay_heal_darwin.go:41`). Sa séquence :

1. **Inventaire** : `machine list --format "{{.Name}}\t{{.Running}}"`, puis un
   `machine inspect --format "{{.Rootful}}"` par machine, parce que « machine list
   only exposes Name and Running; use inspect for Rootful »
   (`internal/cli/startstop_darwin.go:199-235`).
2. **Aucune machine** → `init` avec la mémoire cible, message « Initialising Podman
   Machine (first run, this may take a minute)… », et **erreur remontée** en cas
   d'échec (`internal/cli/startstop_darwin.go:249-264`).
3. **Machine cassée** (absence du montage `/Users`) → recréation destructive, voir
   plus bas.
4. **Dérive de configuration** → `machine stop`, puis `machine set --rootful` et/ou
   `machine set --memory <cible>`, uniquement si la mémoire constatée est
   **inférieure** à la cible (`internal/cli/startstop_darwin.go:282-329`). Sur un
   hôte ≤ 8 Gio, le message est franc : « Host has %d GB RAM; setting Podman Machine
   to %d MB (tight but workable)… » suivi d'une note « If sites slow down under load,
   run: podman machine set --memory 4096 » (`internal/cli/startstop_darwin.go:316-318`).
5. **Court-circuit** : machine déjà lancée et correctement configurée → `return nil`
   (`internal/cli/startstop_darwin.go:330-332`).
6. **Démarrage avec une tentative de reprise** : `startPodmanMachineWithRetry`
   relance `machine start` une seule fois après 3 secondes de pause, pour une raison
   documentée : « On new macOS (e.g. Tahoe 26.x) vfkit can crash on the first boot
   and leave its SSH port unreleased; a second start makes podman notice the stale
   port, reassign it, and boot cleanly » (`internal/cli/startstop_darwin.go:363-368`).
   Si les deux échouent, Lerd s'arrête avec une consigne explicite plutôt que de
   laisser cascader des « exit status 125 » (`internal/cli/startstop_darwin.go:390-394`).
7. **Attente active de la socket API** : `podman machine start` rend la main avant que
   la socket soit prête, donc Lerd boucle sur `podman ps -q` pendant **120 secondes**
   maximum, avec un délai de grâce de **3 secondes** après le premier succès, puis
   passe outre en affichant « timed out (proceeding anyway) »
   (`internal/cli/startstop_darwin.go:341-360`).

### La recréation destructive et sa justification

`machineMissingHomeMount` lit le JSON de configuration de la machine, cherché par
glob sous `~/.config/containers/podman/machine/*/<name>.json`
(`internal/cli/startstop_darwin.go:61-71`), et cherche un `Mounts[].Source == "/Users"`
(`internal/cli/startstop_darwin.go:136-161`). Il **retourne `false` sur toute erreur
de lecture ou de parsing**, « so we never recreate a machine we can't positively
diagnose as broken » (`internal/cli/startstop_darwin.go:128-130`).

La raison pour laquelle la réparation en place est impossible est écrite noir sur
blanc : « Podman writes the guest's virtiofs .mount units once at init via Ignition
and `machine start` never regenerates them, so adding /Users to the config JSON
attaches the host-side device but leaves the guest with no mount unit; the path still
never appears inside the VM » (`internal/cli/startstop_darwin.go:131-135`).

La recréation elle-même (`stop` → `rm -f` → `init`) est jugée sûre parce qu'une telle
machine « has no working containers (every bind mount fails), so nothing of value is
lost » (`internal/cli/startstop_darwin.go:163-166`), ce que l'interface répète à
l'utilisateur : « No running containers are affected; a machine in this state can't
start any » (`internal/cli/startstop_darwin.go:169`).

### Bornage temporel de toutes les sous-commandes `machine`

```go
const (
	machineQueryTimeout = 30 * time.Second // list, inspect
	machineStopTimeout  = 90 * time.Second
	machineStartTimeout = 3 * time.Minute
)
```

`internal/cli/machine_bounded_darwin.go:18-22`, avec la règle et son exception :
« A podman machine subcommand blocks forever when the VM is wedged (post-sleep
freeze). The self-heal runs on the hot path (FPM start, DNS watcher), so each
subcommand is context-bounded to kill the child at its deadline. **init and set stay
unbounded**: a first-run image pull is long and a config edit is instant »
(`internal/cli/machine_bounded_darwin.go:14-17`).

### Les cinq remédiations automatiques

| Remédiation                      | Détection                                                                                                       | Action                                                                                                                                                                                                                                                                                                                   | Référence                                                                                      |
| -------------------------------- | --------------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ | ---------------------------------------------------------------------------------------------- |
| **VM figée après veille**        | `podman ps -q` ne répond pas en 10 s (`machineProbeTimeout`, `internal/podman/machineheal.go:17`)               | `MachineHeal()` (= stop + start + attente socket), **une fois par fenêtre de 2 minutes** (`healCooldown`, `internal/podman/machineheal.go:21`), puis re-sonde ; erreur « podman machine is not responding (try: lerd start) » ou « did not recover after a restart (try: lerd machine reset) »                           | `internal/podman/machineheal.go:28-69`, câblage en `internal/cli/machineheal_wire_darwin.go:8` |
| **Redémarrage externe de la VM** | Comparaison du `{{.LastUp}}` inspecté avec la valeur persistée dans `~/.local/share/lerd/podman-machine-lastup` | Force-suppression des conteneurs `lerd-*` pour que gvproxy réenregistre les forwards de ports hôte : « Podman Machine was restarted; recreating containers to restore host port forwards… »                                                                                                                              | `internal/cli/machine_restart_heal_darwin.go:89-118`                                           |
| **Stockage overlay corrompu**    | `isOverlayStorageError(err)` sur la passe de démarrage des services                                             | `machine stop` + `ensurePodmanMachineRunning` + suppression des conteneurs (y compris arrêtés), puis une seule nouvelle tentative ; si l'erreur persiste, message pointant vers `lerd machine reset` et rappelant que les données vivent sur l'hôte                                                                      | `internal/cli/overlay_heal_darwin.go:18-59`                                                    |
| **Conteneur fantôme**            | `isGhostContainerError(err)`                                                                                    | `podman machine ssh <name>` exécutant `sudo podman ps -a --filter name=^lerd- --filter status=created -q \| xargs -r sudo podman rm -f`, parce que « The host podman client cannot purge the ghost: lerd's containers live in the VM's rootful storage, and `podman rm -f` from the host returns "container not known" » | `internal/cli/ghost_heal_darwin.go:12-46`                                                      |
| **Montage `/Users` manquant**    | `machineMissingHomeMount`                                                                                       | recréation complète de la VM (ci-dessus)                                                                                                                                                                                                                                                                                 | `internal/cli/startstop_darwin.go:279-280`                                                     |

### Commande utilisateur `lerd machine reset`

Un seul sous-commande sous le parent `machine`, « Manage the Podman Machine VM
(macOS) » (`internal/cli/machine.go:7-14`). Son aide longue nomme le symptôme visé,
« getting graph driver info ... overlay: invalid argument », et le contrat de données :
« lerd's databases and site data are stored on the host and are preserved; container
images are rebuilt automatically on the next start » (`internal/cli/machine.go:21-26`).
L'implémentation confirme (`stop` → `rm -f` → `ensurePodmanMachineRunning`) avec
confirmation interactive contournable par `-y` (`internal/cli/machine_reset_darwin.go:19-64`).

### Arrêt propre

Sur macOS uniquement, `TeardownOnLogout = true`, avec sa raison : « The Podman Machine
VM outlives the session, and a database killed with it mid-write replays its
write-ahead log for minutes on the next start » (`internal/lifecycle/stop_darwin.go:12-15`).
`StopPodmanMachine` arrête toutes les machines listées comme `Running`
(`internal/lifecycle/stop_darwin.go:20-42`). Les conteneurs sont arrêtés en deux
appels groupés « so the Podman Machine socket isn't flooded by N individual stop
requests », et volontairement sans `-t` pour que chaque conteneur garde son propre
`--stop-timeout` (`internal/lifecycle/stop_darwin.go:44-68`).

### Le `doctor` : contrôles précis et remédiations

Section « Prerequisites » de `lerd doctor` (`internal/cli/doctor.go:107-230`) :

| Contrôle                             | Nature                                                | Remédiation                                                                                                                                                                                                                                                                                                                                           |
| ------------------------------------ | ----------------------------------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `podman` dans le `PATH`              | **fail** si `exec.LookPath` échoue                    | manuelle, lien vers podman.io (`internal/cli/doctor.go:111-113`)                                                                                                                                                                                                                                                                                      |
| `podman info`                        | **fail** « podman info failed — daemon not running? » | manuelle (`internal/cli/doctor.go:114-116`)                                                                                                                                                                                                                                                                                                           |
| Version ≥ 4.5                        | **fail**                                              | manuelle (`internal/cli/doctor.go:124-132`)                                                                                                                                                                                                                                                                                                           |
| `crun` présent (Linux)               | **warn**, « recommended for rootless podman »         | manuelle, commandes par distribution (`internal/cli/doctor.go:135-140`)                                                                                                                                                                                                                                                                               |
| Session utilisateur systemd (Linux)  | **fail**, ou **warn** si `degraded`                   | manuelle (`internal/cli/doctor.go:142-151`)                                                                                                                                                                                                                                                                                                           |
| Attente `network-online` de Podman   | **warn**, « every container start stalls 90s »        | **automatique** : `fixNetworkWait` installe un drop-in (`internal/cli/doctor.go:173-182`)                                                                                                                                                                                                                                                             |
| `linger` activé                      | **warn**                                              | **automatique** : `fixEnableLinger` (`internal/cli/doctor.go:184-196`)                                                                                                                                                                                                                                                                                |
| Plage `/etc/subuid` et `/etc/subgid` | **fail**                                              | manuelle, commande exacte donnée : `echo <user>:100000:65536 \| sudo tee -a <path> && podman system migrate` (`internal/cli/doctor.go:198-215`). Motif : « a missing subuid/subgid range or a missing fuse-overlayfs surface as the same opaque tar "Operation not permitted" failure during image builds (#636) » (`internal/cli/doctor.go:198-202`) |
| `fuse-overlayfs`                     | **warn**                                              | manuelle (`internal/cli/doctor.go:217-220`)                                                                                                                                                                                                                                                                                                           |

La règle de partage de responsabilité est énoncée dans la doc : « Anything that needs
`sudo` lerd never runs for you; it prints the exact command to copy. That covers
installing podman, crun, fuse-overlayfs, the rootless network helpers or adding a
subuid range » (`docs/troubleshooting.md:22`). **L'installation de Podman n'est donc
jamais automatisée par le doctor, par décision explicite.**

Le prédicat `hasSubIDRange` est une fonction pure séparée, testable
(`internal/cli/preflight.go:10-25`).

---

## 5. Le chemin Windows / WSL2

### Ce qui est automatisé

Une seule commande, `lerd wsl:setup` (`internal/cli/wsl.go:21-102`), refusée hors
WSL avec « not running inside WSL2 (no WSL_DISTRO_NAME / microsoft kernel); nothing
to do » (`internal/cli/wsl.go:32-34`). La détection combine `WSL_DISTRO_NAME` et la
présence de « microsoft » ou « wsl » dans `/proc/sys/kernel/osrelease`
(`internal/wsl/wsl.go:16-27`). Les cinq étapes, toutes idempotentes :

1. **systemd** : `[boot] systemd=true` dans `/etc/wsl.conf`, écrit via `sudo tee` et
   **uniquement quand un changement est nécessaire**, « so the user is prompted for
   sudo only when a change is actually needed » (`internal/cli/wsl.go:40-49`,
   `:123-140`).
2. **`events_logger` Podman** : `[engine] events_logger = "journald"` dans
   `~/.config/containers/containers.conf` (`internal/cli/wsl.go:51-64`). Le motif est
   précis : « Without journald here, every `podman logs --follow` (dashboard log
   panes, `lerd logs`) errors out on a systemd host » (`internal/cli/wsl.go:51-53`).
   La doc donne le message d'erreur exact que cela évite : « using --follow with the
   journald --log-driver but without the journald --events-backend (file) is not
   supported » (`docs/getting-started/wsl2.md:93`).
3. **Réseau miroir** : `[wsl2] networkingMode=mirrored`, `dnsTunneling=true`,
   `firewall=true`, `autoProxy=true` dans `%USERPROFILE%\.wslconfig`, chemin résolu
   par interop `powershell.exe $env:USERPROFILE` puis `wslpath -u`
   (`internal/wsl/wsl.go:91-96`, `internal/cli/wsl.go:142-178`). Le jeu de clés est
   volontairement restreint : « Deliberately omits localhostForwarding and
   pageReporting, which are a no-op under mirrored mode and an unrecognized key
   respectively, and so spam WSL with warnings on every terminal launch »
   (`internal/wsl/wsl.go:88-90`).
4. **CA mkcert côté Windows** : copie de `rootCA.pem` vers le profil Windows puis
   `certutil.exe -addstore -user -f Root <chemin>`, sans droits administrateur
   (`internal/cli/wsl.go:188-219`). Trois issues possibles, `caTrusted`,
   `caSkippedNoMkcert`, `caSkippedNoInterop` (`internal/cli/wsl.go:180-186`).
5. **Masquage du tray** : `systemctl --user mask lerd-tray.service`
   (`internal/cli/wsl.go:229-237`).

`lerd doctor` rejoue les deux premiers points dans une section `[WSL2]` dédiée
(`internal/cli/doctor.go:281-319`), plus un contrôle sur les chemins de projets sous
`/mnt/` (`internal/cli/doctor.go:306-318`).

### Ce qui reste à la charge de l'utilisateur

- **L'installation de Podman elle-même** :
  `sudo apt install -y podman uidmap fuse-overlayfs slirp4netns curl git unzip libnss3-tools`
  (`docs/getting-started/wsl2.md:83-88`). La doc renvoie même vers un gist tiers,
  « the cleanest path is to follow this Podman on WSL2 setup gist »
  (`docs/getting-started/wsl2.md:81`).
- **Le redémarrage** : « The one thing it can't do for you is the reboot, afterwards
  run `wsl --shutdown` from a Windows prompt and reopen the distro »
  (`docs/getting-started/wsl2.md:23`), confirmé par le code qui n'affiche l'instruction
  que si un changement l'exige (`internal/cli/wsl.go:94-100`).
- **Le `linger`**, si l'installeur n'a pas réussi à l'activer
  (`docs/getting-started/wsl2.md:122-129`).
- **Le placement des projets hors de `/mnt/c/...`**, présenté comme « the single
  biggest performance lever on WSL2 » à cause du transport 9P
  (`docs/getting-started/wsl2.md:131-133`).
- **`cgroup_manager = "cgroupfs"`**, conservé du gist et non écrit par Lerd
  (`docs/getting-started/wsl2.md:101-104` ; `internal/cli/wsl.go:57` n'écrit que
  `events_logger`).

### Pourquoi « beta », dans les termes du dépôt

L'encadré du guide donne la raison, et elle est **empirique, pas architecturale** :

> « Windows support via WSL2 is **beta**. The standard Linux build runs unchanged
> inside a systemd WSL2 session and is fine for daily development, but this path gets
> less testing than native Linux or macOS and a couple of steps still need manual
> Windows-side setup (mirrored networking and trusting the mkcert root CA, both
> below). »
>
> `docs/getting-started/wsl2.md:7-9`

La page d'installation redit la même chose (`docs/getting-started/installation.md:273`),
et le README l'affiche jusque dans son badge de plateforme
(`README.md:3-4`, `README.md:10`).

**Corroboration par le plan de test** : la matrice de `tests/release-test-plan.md:44-52`
liste sept invités (Ubuntu 26.04 ×2, omarchy, Fedora 44, Ubuntu 24.04, Silverblue,
NixOS). **Aucun invité WSL2.** Le plan précise que « CI and `/lerd-preflight` cover
the code. This plan covers the parts only a real machine can tell you about: the host
installer, sudo bootstrap, systemd units, DNS resolvers, podman networking, and the
browser » (`tests/release-test-plan.md:8-10`). Le « moins testé » de la doc est donc
littéralement vrai : WSL2 n'est dans aucune voie du plan de sortie.

### Le refus d'un portage Windows natif

> « A native Windows port is not on the roadmap. The runtime depends on rootless
> Podman with Quadlet plus systemd user units, neither of which has a Windows
> equivalent. Maintaining a third fully separate runtime path next to Linux and the
> macOS launchd port is not realistic without sustained Windows-side help. WSL2 is
> the supported way to run lerd on Windows. »
>
> `docs/getting-started/wsl2.md:226`

Le code le confirme : `.goreleaser.yml` ne déclare aucun `goos: windows`
(`.goreleaser.yml:9-104`).

---

## 6. Ce que Lerd a choisi de NE PAS faire

Toutes les entrées ci-dessous sont des refus **explicites** dans le code ou la doc,
pas des déductions.

### Ne pas fournir le runtime

- « on Linux the distro's podman is the one lerd integrates with, so no brew
  dependency there » (`.goreleaser.yml:148-149`).
- « Unlike on macOS, Podman is not pulled in as a Homebrew dependency »
  (`docs/getting-started/installation.md:139`).
- « The installer itself doesn't require Homebrew. It's used only to install the
  `podman` dependency when it isn't already present, so you can also install Podman
  by any other means beforehand » (`docs/getting-started/installation.md:235-236`).
- Sur image atomique, refus d'installer quoi que ce soit : « atomic image detected —
  packages are layered with rpm-ostree, not installed into the running system »
  (`install.sh:344-347`).

### Ne pas supporter Docker, ni comme alternative

- « No Docker. No sudo. No system pollution. » (`README.md:19`).
- « DDEV runs on Docker by default and can also use Podman as an alternative runtime;
  **Lerd is built exclusively for rootless Podman.** » (`README.md:144`).
- « Do not install Docker alongside Podman. Lerd is built exclusively for rootless
  Podman with Quadlet. Installing `docker.io` or `docker-ce` on the same WSL distro
  causes networking and cgroup conflicts » (`docs/getting-started/wsl2.md:107-109`).

### Ne pas supporter les init autres que systemd

> « Lerd runs every container as a Podman Quadlet and every worker as a systemd user
> service, so a systemd-based distro is required. OpenRC (Gentoo, Artix-openrc,
> Alpine), runit (Void, Artix-runit), s6, and sysvinit-based distros (Devuan) are not
> supported. »
>
> `docs/getting-started/installation.md:6`, redit en `docs/reference/architecture.md:6`.

### Ne pas supporter Podman < 4.5

Refus assumé et outillé, cf. §3 (`internal/cli/doctor.go:121-132`,
`internal/podman/network.go:442-459`, `docs/getting-started/requirements.md:13-26`).

### Ne pas escalader en `sudo` à la place de l'utilisateur

« Anything that needs `sudo` lerd never runs for you; it prints the exact command to
copy. That covers installing podman, crun, fuse-overlayfs, the rootless network
helpers or adding a subuid range » (`docs/troubleshooting.md:22`). Corollaire : « The
same safe, non-heavy repairs are available to AI assistants through the MCP `diag`
tool's `doctor_fix` action, **which therefore never elevates on your behalf** »
(même ligne).

### Ne pas gérer arm64 sur Linux

« PlatformPodmanArgs is a no-op on Linux. linux/amd64 pulls the upstream postgis
manifest natively; **linux/arm64 hits the same gap as macOS but lerd has not
historically shipped there.** Add a runtime.GOARCH guard then »
(`internal/podman/platform_linux.go:5-7`, répété en `:12-13` et `:17-19`). C'est une
limite connue laissée en l'état avec la conduite à tenir écrite d'avance.

### Ne pas réparer une machine qu'il ne peut pas diagnostiquer

« Returns false on any read/parse error so we never recreate a machine we can't
positively diagnose as broken » (`internal/cli/startstop_darwin.go:128-130`).

### Ne pas borner `machine init` ni `machine set`

« init and set stay unbounded: a first-run image pull is long and a config edit is
instant » (`internal/cli/machine_bounded_darwin.go:16-17`).

### Ne pas remédier automatiquement sur un bump mineur de Podman

`upgradeNeedsHeal` retourne `false` pour tout ce qui n'est ni un changement majeur ni
un changement de backend réseau (`internal/podman/upgradeheal.go:101-113`) ; et la
remédiation est explicitement inopérante hors Linux
(`internal/podman/upgradeheal.go:153-155`).

### Ne pas bloquer l'installation sur un échec de sonde Podman

« can't probe podman — don't block install over it » (`internal/podman/upgradeheal.go:158`).

### Ne pas gérer NixOS par l'installeur impératif

« NixOS's declarative model doesn't fit the one-line installer's imperative DNS and
self-install steps », d'où un flake communautaire externe `lerd-nixos`
(`docs/getting-started/installation.md:277`).

### Ne pas supprimer la machine Podman à la désinstallation par script

`install.sh` l'annonce comme une limite assumée : « This script does not remove the
DNS resolver (/etc/resolver/test) or the Podman machine »
(`install.sh:719`, contexte `install.sh:708-725`), avec un rappel final « Remove the
Podman machine with: podman machine rm <name> (see 'podman machine ls') »
(`install.sh:781`). Voir la divergence ci-dessous.

---

## 7. Divergences relevées entre le code et la documentation

Signalées, non arbitrées.

### D1. Qui supprime la machine Podman à la désinstallation ?

- **La doc et le script disent** : la machine est démontée par `lerd uninstall`.
  `install.sh:710-711` : « The DNS resolver file in /etc/resolver and the Podman
  machine are left to `lerd uninstall` (run before the binary is removed) ».
  `install.sh:719-720` : « Those are torn down by 'lerd uninstall' (needs sudo) ».
  `docs/getting-started/installation.md:269` : « Run `lerd uninstall` first … so the
  DNS resolver and Podman state are cleaned up ».
- **Le code de `lerd uninstall` ne contient aucun appel `podman machine`.**
  `internal/cli/uninstall.go` arrête les units, fait `podman.RemoveNetwork("lerd")`
  (`internal/cli/uninstall.go:116-117`), supprime les images construites
  (`internal/cli/uninstall.go:259-280`) et purge les arbres subuid via
  `podman unshare rm -rf` (`internal/cli/uninstall.go:230-236`). Un relevé exhaustif
  des 19 sites d'appel `podman.Cmd("machine", …)` du dépôt ne trouve `machine rm` que
  dans `internal/cli/machine_reset_darwin.go:50` et
  `internal/cli/startstop_darwin.go:176`, tous deux hors du chemin de désinstallation.

**Formulation prudente** : soit la formule « Podman state » de la doc désigne le
réseau, les images et les arbres subuid et non la VM, soit la doc promet une étape
que le code ne fait pas. Le doute n'a pas pu être levé par lecture seule.

### D2. Le message d'aide du `doctor` sur WSL

Sur les deux constats WSL, le `doctor` suggère « run `lerd wsl:setup` (it needs sudo
to write the podman config) » (`internal/cli/doctor.go:295` et `:303`). Or l'écriture
de la configuration Podman (`~/.config/containers/containers.conf`) passe par
`patchUserFile`, **sans sudo** (`internal/cli/wsl.go:56`, `internal/cli/wsl.go:104-121`) ;
seul `/etc/wsl.conf` passe par `sudo tee` (`internal/cli/wsl.go:126-140`). Le texte
attribue donc le besoin de sudo au mauvais fichier. Écart cosmétique, sans effet
fonctionnel.

### D3. « rootless » du positionnement vs `--rootful` de la VM macOS

Le README annonce « Rootless and daemonless. Podman-native, no Docker required »
(`README.md:106`) et la doc d'architecture précise « **Rootless Podman**: all
containers run without root privileges » (`docs/reference/architecture.md:58`). Sur
macOS, la VM est initialisée avec `--rootful` sans condition
(`internal/cli/startstop_darwin.go:110`) et Lerd force ce mode sur une machine
existante qui ne l'a pas (`internal/cli/startstop_darwin.go:296-313`). Les deux
énoncés sont compatibles si l'on lit « rootless » comme portant sur l'hôte Linux et
sur la relation utilisateur/machine, mais **la doc ne fait nulle part cette
distinction explicitement**. La raison technique du `--rootful`, elle, est bien dans
le code : « required for ports 80/443 » (`internal/cli/startstop_darwin.go:307`), à
mettre en regard du `net.ipv4.ip_unprivileged_port_start=80` que Lerd applique côté
Linux (`internal/cli/bootstrap.go:16`, `internal/cli/install.go:1302-1306`).

---

## 8. Incertitudes et non vérifiable

1. **D1 non tranchée** : impossible de déterminer par lecture seule si `lerd uninstall`
   est censé supprimer la VM macOS. Aucune trace de `machine rm` hors reset et
   recréation. À éprouver en réel, ou à confirmer auprès de l'amont.
2. **Paquets apt (PPA) et dnf (COPR)** : la doc affirme que ces paquets déclarent
   Podman en dépendance (`docs/getting-started/requirements.md:11`,
   `docs/getting-started/installation.md:35`). **Le packaging n'est pas dans ce
   dépôt** : `.goreleaser.yml` ne contient aucun bloc `nfpms` et
   `.github/workflows/release.yml` ne mentionne ni apt, ni dnf, ni PPA, ni COPR
   (grep infructueux). La dépendance déclarée n'a donc **pas pu être vérifiée sur une
   source primaire** ; seule la formule Homebrew l'est (`.goreleaser.yml:150-152`).
3. **Nom effectif de la machine** : `machineInitArgs("")` laisse Podman choisir, ce
   qui donne `podman-machine-default` en pratique. Le nom n'apparaît en dur nulle part
   dans le code de production ; il n'est présent qu'en commentaire
   (`internal/cli/startstop_darwin.go:62`) et dans un test
   (`internal/cli/startstop_darwin_test.go:44`). **Non certifié** comme garantie du
   projet, seulement comme comportement amont hérité.
4. **`--disk-size` et `--cpus`** : leur absence est établie par recherche exhaustive
   sur les 19 sites d'appel `podman.Cmd("machine", …)`. Ce que Podman applique alors
   par défaut n'a pas été vérifié contre la doc amont, et n'entre pas dans le
   périmètre de ce document.
5. **`isOverlayStorageError` et `isGhostContainerError`** : les prédicats qui
   déclenchent deux des cinq remédiations n'ont pas été lus (leur définition n'est pas
   dans les fichiers `*_heal_darwin.go`). Les signatures d'erreur exactes qu'ils
   reconnaissent restent donc non établies.
6. **Le CHANGELOG n'a été parcouru que par recherche filtrée.** Une seule entrée
   Podman structurante en a été extraite avec certitude : « the applehv provider is
   pinned for `podman machine init` on podman 6 (#701) » (`docs/changelog.md:483`).
   Une lecture intégrale pourrait faire remonter d'autres décisions de version ; la
   taille du fichier a rendu le balayage exhaustif impraticable dans cette passe.
7. **Aucune vérification amont Podman n'a été faite** pour ce document. Le
   comportement réel des flags (`--rootful`, `-v` en `stringArray`, `--provider`) est
   rapporté **tel que le code de Lerd le documente**, sans recoupement avec la doc
   officielle Podman. Les commentaires de Lerd sont crédibles et circonstanciés, mais
   restent une source secondaire sur ce point _(à valider)_.
8. **Les numéros de ligne valent pour le commit `b176355a` uniquement.** Le dépôt lerd
   est actif ; tout relevé ultérieur doit repartir d'un `git log` frais.
