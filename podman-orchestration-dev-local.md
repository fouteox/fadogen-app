# Orchestration du mode dev local en primitives Podman natives, une fois tout compose supprimé

> **Statut : document de faits. Aucune décision, aucune implémentation.** Ce document
> n'arbitre rien et ne propose aucune architecture. Il rassemble, sourcé pièce par pièce,
> ce que le code du projet voisin **Lerd** fait réellement sur macOS, ce que l'amont Podman
> garantit au tag **`v6.1.0`**, et quelle est l'expression en primitives Podman natives de
> chaque élément du compose local actuel. Tout ce qui n'a pas pu être confirmé par une
> source primaire est regroupé au §E « Incertitudes et non vérifiable » et n'est **pas**
> affirmé dans le corps du texte.
>
> **Périmètre.** Deux décisions prises après `podman-migration.md` encadrent ce relevé :
> pas de `podman compose` (Podman ne fournit aucun binaire compose, seulement un wrapper
> sur un provider externe), et migration entière vers Podman avec **suppression de tout
> fichier compose du projet**, mode dev local compris. La question instruite ici est donc :
> **par quelle primitive Podman native le mode dev local peut-il être orchestré sur les
> trois OS, et Quadlet est-il utilisable en dev sur macOS et Windows, à l'intérieur de la
> VM `podman machine` ?**
>
> **Sources primaires.** Volet A : le dépôt local `/Users/florian/Developer/fadogen/lerd`,
> commit **`b176355a`** (« Merge pull request #1541 from lerd-env/docs/seo-landing-pages »,
> 2026-08-21). Lecture seule, aucune écriture. Volet B : le dépôt
> `podman-container-tools/podman` au tag **`v6.1.0`** (publiée le 12 août 2026), ses pages
> de manuel, ses notes de release, le dépôt `podman-container-tools/podman-machine-os`, et
> la bibliothèque vendorée `go.podman.io/common v0.69.1`. Volet C : le dépôt
> `tauri-fadogen`, worktree `competent-lalande-6944bc`.
>
> Relevé effectué le **2026-08-21**. Chaque affirmation porte sa référence
> `chemin/fichier:ligne` pour Lerd et le dépôt courant, une URL complète pour l'amont.

---

## Réponse en une ligne

**Oui, Quadlet est mécaniquement utilisable dans la VM `podman machine` sur macOS et
Windows**, et depuis Podman 6 il existe même un **chemin de dépôt de fichiers documenté
par défaut** : le répertoire de configuration utilisateur de l'hôte est monté dans la VM
sur `/etc/containers`, qui contient les chemins de recherche Quadlet. Ce que Podman
**n'offre pas** au 21 août 2026, c'est un **pilotage de Quadlet par le client `podman`
distant** : `podman quadlet install/list/print/rm` retourne
`not implemented for the remote Podman client`. Les endpoints REST `libpod`
correspondants, eux, **existent côté serveur**. Le détail, les preuves et les réserves
suivent.

---

# Volet A. Ce que fait réellement Lerd sur macOS

## A.1. Réponse d'ensemble

Sur macOS, le chemin Quadlet est **à moitié pris**. Lerd écrit bien des fichiers
`.container` sur l'hôte, mais **rien sur macOS ne les interprète comme des units systemd**.
Ils servent de **format source**. Un hook traduit chaque fichier, en Go et en mémoire, en
un plist launchd dont `ProgramArguments` est un argv littéral
`podman run -d --restart=always …`. launchd, ou Lerd lui-même, exécute cet argv sur l'hôte,
et le CLI podman l'achemine par la connexion SSH / socket API vers la VM rootful.

Il n'y a **aucun `systemctl` exécuté dans la VM**, **aucun `podman machine ssh systemctl`**,
et **aucun pontage** de `~/.config/containers/systemd` vers un chemin de recherche Quadlet
de la VM.

## A.2. Le point de bifurcation darwin / linux

Ce n'est pas un `if runtime.GOOS`. C'est une **injection de variables de package à l'init**,
depuis un fichier `//go:build darwin` (`internal/services/launchd_darwin.go:1`) :

```go
// internal/services/launchd_darwin.go:45-61
func init() {
    mgr := &darwinServiceManager{}
    Mgr = mgr
    podman.WriteContainerUnitFn = mgr.WriteContainerUnit
    podman.DaemonReloadFn = mgr.DaemonReload
    podman.SkipQuadletUpToDateCheck = true
    podman.UnitLifecycle = mgr
    podman.RemoveContainerUnitFn = mgr.RemoveContainerUnit
    podman.AfterQuadletWriteFn = func(name, content string) error {
        return mgr.WriteContainerUnit(name, content)
    }
}
```

Le pendant Linux, `internal/services/systemd_linux.go:15-17`, se contente de
`Mgr = &linuxServiceManager{}` et laisse chaque couture du package `podman` à son défaut.
Les défauts, c'est-à-dire le comportement Linux, vivent en
`internal/podman/build.go:23,28,33` (`WriteContainerUnitFn = WriteQuadlet`,
`DaemonReloadFn = DaemonReload`, `SkipQuadletUpToDateCheck`), en
`internal/podman/quadlet.go:288` (`AfterQuadletWriteFn` nil) et en
`internal/podman/quadlet.go:294-300`, dont le commentaire dit la chose telle quelle :

> « UnitLifecycle is the interface for starting, stopping, restarting, and querying
> service units. Set by the platform service manager on macOS so that
> StartUnit/StopUnit/RestartUnit/UnitStatus route through launchd instead of systemctl.
> Nil on Linux (the systemctl fallback is used). » (`internal/podman/quadlet.go:290-293`)

## A.3. Le chemin réel de création d'un conteneur sur macOS

1. `internal/cli/startstop.go:395` `runStart`, puis `:404` `ensurePodmanMachineRunning()`.
   Implémentation darwin en `internal/cli/startstop_darwin.go:198-361` ; sur Linux c'est un
   no-op assumé (`internal/cli/startstop_linux.go:7`).
2. Écriture du contenu d'unit, par exemple PHP-FPM : `internal/podman/build.go:901`
   `WriteFPMQuadlet`, puis `:952` `WriteQuadletDiff(unitName, content)`.
3. `internal/podman/quadlet.go:58-109` `WriteQuadletDiff` :
   - `:59` `dir := config.QuadletDir()`, **sans distinction d'OS** ;
   - `:89-99` écrit `$XDG_CONFIG_HOME/containers/systemd/<name>.container`, **y compris sur
     darwin** ;
   - `:103-107` appelle `AfterQuadletWriteFn(name, content)`, qui sur darwin est l'écrivain
     de plist.
4. `internal/services/launchd_darwin.go:699-731` `WriteContainerUnit` : `:712`
   `parseSection(content, "Container")` (un parseur INI du quadlet), `:713`
   `containerToPodmanArgs(c)` (la traduction), `:729` `buildPlist(…, runAtLoad=false,
keepAliveNever, …)`, `:730` `writePlist` vers `~/Library/LaunchAgents/<name>.plist`
   (`:132-134`, `:102-105`).
5. Le compilateur quadlet vers argv, `internal/services/launchd_darwin.go:509-565` :

```go
// internal/services/launchd_darwin.go:510
args := []string{podman.PodmanBin(), "run", "-d", "--restart=always"}
// :517-518 --name <n> --replace --stop-timeout=<N>
// :520-522 Network=      -> --network
// :523-525 PublishPort=  -> -p        (via stripPrivilegedIPBind)
// :526-528 Volume=       -> -v        (stripSELinuxVolOpts + expandSpecifiers %h -> $HOME)
// :529-531 Environment=  -> -e
// :532-540 UserNS= / HostName= / WorkingDir=
// :541-552 PodmanArgs=   -> splicé verbatim
// :554-562 Image= positionnel, Exec= en argv de queue
```

6. Démarrage : `internal/cli/startstop.go:564` `podman.StartUnit(unit)`, routé en
   `internal/podman/quadlet.go:384-390` vers `UnitLifecycle.Start`, donc
   `internal/services/launchd_darwin.go:756-854`. Le plist portant `RunAtLoad=false`
   (`:729`), `launchctl bootstrap` (`:782`) ne démarre rien : Lerd relit l'argv depuis le
   plist (`:841` `plistArgs`) et **exécute `podman run` lui-même** (`:847-849`,
   `:862-873`), derrière un sémaphore de 4 places (`:43`).

Le motif est documenté :

> « kickstart lets launchd fire all podman run processes simultaneously, which overwhelms
> the Podman Machine SSH connection when N services start in parallel. »
> (`internal/services/launchd_darwin.go:837-840`)

> « podmanStartSem limits concurrent `podman run` executions to avoid overwhelming the
> Podman Machine SSH connection with parallel requests. »
> (`internal/services/launchd_darwin.go:41-43`)

**Conséquence : sur macOS launchd n'est quasiment pas un superviseur de conteneurs.**
`RunAtLoad=false`, pas de `KeepAlive` (`keepAliveNever`, `:729`), le job sort en 0 dès que
`podman run -d` a détaché. La reprise après crash est assurée par `--restart=always` de
podman :

> « On macOS we run detached (-d) so that launchctl bootstrap sees an immediate exit 0
> (success); podman's own --restart=always policy handles crash recovery. »
> (`internal/services/launchd_darwin.go:507-509`)

launchd ne supervise que les jobs **hôtes** : `lerd-ui`, `lerd-watcher`, `lerd-tray`,
`lerd-autostart`, les workers en mode exec/host, et dnsmasq natif.

Corollaires visibles dans le code : `Stop` doit arrêter le conteneur lui-même avant le
`bootout`, sinon `--restart=always` le maintiendrait vivant
(`internal/services/launchd_darwin.go:883-891`) ; et `UnitStatus` ne peut pas croire
launchd :

> « Container units (podman run -d) exit immediately with code 0 once the container is
> detached, so we fall back to checking whether the container is actually running rather
> than trusting launchd's 'state = waiting/exited'. »
> (`internal/services/launchd_darwin.go:968-971`)

## A.4. Le chemin Quadlet est-il pris sur darwin ?

### A.4.1. `QuadletDir()` est bien appelé, et des `.container` sont bien écrits

```go
// internal/config/paths.go:165-167
func QuadletDir() string {
    return filepath.Join(xdgConfigHome(), "containers", "systemd")
}
```

`xdgConfigHome()` (`internal/config/paths.go:17-23`) rend `$XDG_CONFIG_HOME` ou
`~/.config`. **Aucun `runtime.GOOS`**, contrairement à `LaunchAgentsDir()`
(`internal/config/paths.go:177-186`) qui, lui, teste `runtime.GOOS != "darwin"`.

Les appelants sont tous multi-OS et non gardés : `internal/podman/quadlet.go:59,113,182,245,265`,
`internal/podman/build.go:946,1109,1205,1272,1274,1283`, `internal/podman/mountprune.go:70`,
`internal/podman/exec.go:253`, `internal/cli/autostart.go:173`, `internal/cli/pause.go:151`,
`internal/cli/startstop.go:33`, `internal/cli/doctor.go:265`,
`internal/cli/install.go:206,620,640,710`, `internal/php/versions.go:24`,
`internal/cleanup/deep.go:222`, `internal/dumpsops/dumpsops.go:132`,
`internal/serviceops/reconcile.go:30`, `internal/config/testguard.go:17`. Seul
`internal/services/systemd_linux.go:89` est tagué Linux.

Plusieurs sites appellent `WriteQuadletDiff` **directement**, sans passer par la couture
`WriteContainerUnitFn` : `internal/podman/build.go:952` et `:1005` (FPM),
`internal/podman/build.go:1020` / `internal/cli/install.go:605` /
`internal/nginx/manager.go:1829` (nginx), `internal/serviceops/serviceops.go:1005`
(presets et services custom), `internal/podman/custom_quadlet.go:54`,
`internal/podman/customfpm.go:60`, `internal/podman/frankenphp.go:153`,
`internal/cli/auth_ssh.go:129`, `internal/podman/quadlet.go:197`.

Le rôle assigné au fichier est explicite :

> « AfterQuadletWriteFn, if non-nil, is called by WriteQuadletDiff after writing the
> .container file. On macOS it is set to the launchd plist writer so both formats stay in
> sync (**the .container file is the canonical source of truth; the plist is the live
> runtime unit**). » (`internal/podman/quadlet.go:284-287`)

### A.4.2. Le fichier est visible dans la VM, mais dans un chemin que rien ne lit

Les montages sont passés explicitement à l'init :

```go
// internal/cli/startstop_darwin.go:84
var requiredMachineMounts = []string{"/Users", "/private", "/var/folders", "/Volumes"}

// internal/cli/startstop_darwin.go:109-124
args := []string{"machine", "init", "--rootful"}
if provider != "" { args = append(args, "--provider", provider) }   // applehv si podman >= 6, :98-103
for _, m := range requiredMachineMounts { args = append(args, "-v", m+":"+m) }
```

Donc `/Users/<user>/.config/containers/systemd/*.container` **est** visible dans la VM au
chemin identique. Mais la VM est **rootful** (`:110` à l'init, `machine set --rootful` en
`:308`, contrôle `{{.Rootful}}` en `:229`), et le générateur Quadlet rootful cherche dans
`/etc/containers/systemd`, `/run/containers/systemd`, `/usr/share/containers/systemd`,
jamais dans `/Users/<user>/.config/…` (chemins amont : voir §B.3).

**Rien dans Lerd ne comble l'écart.** Vérifications exhaustives : aucune création de lien
symbolique dans la VM, aucune variable d'environnement (`QUADLET_UNIT_DIRS`,
`XDG_CONFIG_HOME` côté VM) jamais posée, aucun fichier copié dans la VM. Le **seul**
`podman machine ssh` du dépôt est :

```go
// internal/cli/ghost_heal_darwin.go:39-40
const script = `sudo podman ps -a --filter name=^lerd- --filter status=created -q | xargs -r sudo podman rm -f`
cmd := podman.Cmd("machine", "ssh", name, script)
```

Ni `systemctl`, ni `daemon-reload`. Sa justification est un cas de réparation, pas
d'orchestration :

> « The host podman client cannot purge the ghost: lerd's containers live in the VM's
> rootful storage, and `podman rm -f` from the host returns "container not known" against
> the missing storage layer. Removing it inside the VM, where the rootful podman tolerates
> the dead record, clears it so the retry's `podman run --replace` recreates the container
> on fresh storage. » (`internal/cli/ghost_heal_darwin.go:14-19`)

**Sur macOS, les `.container` sont donc inertes** : ils servent de format d'entrée au
traducteur Go et d'index d'introspection (`internal/cli/startstop.go:32`,
`internal/podman/exec.go:252`, `internal/podman/quadlet.go:244`,
`internal/podman/mountprune.go:70`, `internal/cli/pause.go:151`,
`internal/serviceops/reconcile.go:30`). Les sections `[Install]` et `[Unit]` ne sont jamais
honorées : `containerToPodmanArgs` ne lit que `[Container]`
(`internal/services/launchd_darwin.go:712`) et `parseServiceUnit` que `[Service]` (`:579`).

### A.4.3. Inventaire `systemctl` / `daemon-reload` / `loginctl` sur darwin

| Site                                                                                  | Statut sur darwin                                                                                                                                                                                                                                        |
| ------------------------------------------------------------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `internal/podman/quadlet.go:310` `exec.Command("systemctl","--user","daemon-reload")` | **Code mort.** `DaemonReloadFn` est réassignée au no-op `internal/services/launchd_darwin.go:751-752` ; tous les appelants de production passent par `DaemonReloadFn`. Le seul appelant direct est `internal/services/systemd_linux.go:101`, tagué Linux |
| `internal/cli/autostart.go:118`                                                       | **Atteignable et inerte.** Le fichier n'a pas de build tag ; il réécrit aussi les `[Install]` des `.container` (`:139-168`), sans effet sur macOS                                                                                                        |
| `internal/systemd/networkwait.go:77-96`                                               | **Gardé** : `NetworkWaitStalls()` retourne false hors Linux (`internal/systemd/networkwait.go:54-56`)                                                                                                                                                    |
| `internal/siteinfo/unitcache.go:60,74,82`                                             | **Stubbé** par `internal/siteinfo/unitcache_darwin.go:50`                                                                                                                                                                                                |
| `internal/mcp/server.go:1152`, `internal/mcp/worktree.go:341`                         | **Atteignable et faux sur darwin** : pas de build tag, pas de garde GOOS                                                                                                                                                                                 |
| `internal/cli/install.go:1211` `ensureSystemdLinger`                                  | Appelé depuis darwin (`internal/cli/install_darwin.go:28`) mais no-op documenté                                                                                                                                                                          |
| `internal/systemd/dbus_stub.go:13-21`                                                 | Retourne `errNoDBus` pour tout appel hors Linux                                                                                                                                                                                                          |

La justification du no-op est écrite :

> « DaemonReload is a no-op on macOS; launchd picks up plist changes on bootstrap. »
> (`internal/services/launchd_darwin.go:751-752`)

## A.5. Primitives Podman utilisées par Lerd, hors Quadlet

Toute exécution passe par une couture unique, `internal/podman/exec.go:21-24`
(`execCommand` / `execCommandContext`), avec `PodmanBin()` en `:35-48` et `Cmd`/`Run` en
`:52-79`. Un test la verrouille (`internal/podman/no_direct_exec_test.go:19`).

| Primitive                                                                                                                 | Sites                                                                                                                                                                                                                                                                               | OS                                                                                             |
| ------------------------------------------------------------------------------------------------------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ---------------------------------------------------------------------------------------------- |
| **`podman run -d --restart=always`** (création de conteneur sur macOS)                                                    | argv construit en `internal/services/launchd_darwin.go:510`, exécuté en `:848` / `:796` via `:862-873`, ou par launchd depuis `ProgramArguments` (`:218-223`)                                                                                                                       | **darwin seulement**                                                                           |
| `podman run --rm` (sondes, outillage jetable)                                                                             | `internal/podman/build.go:729` ; `custom_set.go:79,115,175,179` ; `php_version.go:82` ; `hosts.go:315` ; `network.go:265` ; `internal/serviceops/provision.go:131,137,145` ; `internal/cli/import_sail.go:665,1181,1198`                                                            | les deux                                                                                       |
| `podman network` (`create --driver bridge`, `inspect`, `ls`, `rm --force`, `reload --all`, `update --dns-add/--dns-drop`) | `internal/podman/network.go:71,75,93,116,238,328,344,392,406,424,433` ; appelé depuis `internal/cli/startstop.go:434`                                                                                                                                                               | les deux                                                                                       |
| `podman build`                                                                                                            | `internal/podman/build.go:276` ; `internal/podman/custom_container.go:123` ; `internal/podman/frankenphp_build.go:175` ; `internal/cli/install_dns_linux.go:30,52` ; `internal/cli/startstop.go:81`                                                                                 | les deux                                                                                       |
| `podman pull`                                                                                                             | `internal/podman/exec.go:120-140` ; `internal/cli/install.go:759`                                                                                                                                                                                                                   | les deux ; darwin ajoute `--platform=linux/amd64` (`internal/podman/platform_darwin.go:52-57`) |
| `podman exec` (35 sites)                                                                                                  | `internal/podman/quadlet.go:524,530,535,541` (sondes de readiness) ; `internal/podman/hosts.go:280,306` ; `internal/nginx/manager.go:978,1039` ; `internal/cli/db.go:573,584` ; etc.                                                                                                | les deux                                                                                       |
| `podman ps` / `inspect` / `stop` / `rm` / `rmi` / `logs` / `info` / `system migrate` / `unshare` / `version`              | `internal/podman/cache.go:66` ; `quadlet.go:134,281` ; `network.go:216,220,352,367` ; `exec.go:96,293,309,326` ; `upgradeheal.go:60,85,138` ; `internal/services/launchd_darwin.go:884-885,910-911` ; `internal/lifecycle/stop_darwin.go:51,67,68` ; `internal/tui/log_tail.go:133` | les deux                                                                                       |
| **`podman machine`** (`init`, `list`, `inspect`, `set`, `start`, `stop`, `rm -f`, `ssh`)                                  | `internal/cli/startstop_darwin.go:110,171,176,200,229,284,304,308,322,371` ; `machine_reset_darwin.go:44,50` ; `machine_restart_heal_darwin.go:26,60` ; `overlay_heal_darwin.go:37` ; `internal/lifecycle/stop_darwin.go:21,35` ; `ghost_heal_darwin.go:40`                         | **darwin seulement**                                                                           |
| `podman create`                                                                                                           | **aucun**                                                                                                                                                                                                                                                                           |                                                                                                |
| **`podman pod`**                                                                                                          | **aucun**                                                                                                                                                                                                                                                                           |                                                                                                |
| **`podman secret`**                                                                                                       | **aucun**                                                                                                                                                                                                                                                                           |                                                                                                |
| `podman volume` (CLI)                                                                                                     | **aucun** ; les volumes nommés n'apparaissent qu'en `-v nom:/chemin` (`internal/services/launchd_darwin.go:376-386`)                                                                                                                                                                |                                                                                                |
| **`podman kube play`**                                                                                                    | **aucun**                                                                                                                                                                                                                                                                           |                                                                                                |
| **API REST / socket libpod / `CONTAINER_HOST`**                                                                           | **aucun** ; seulement des clés d'env expurgées dans les rapports de bug (`internal/cli/bug_report.go:480-481`)                                                                                                                                                                      |                                                                                                |

## A.6. Justifications explicites du choix macOS

Au-delà de celles déjà citées :

> « ServiceManager is the interface for managing lerd's user-space services and container
> units. On Linux it is backed by systemd + Podman Quadlets; on macOS it will be backed by
> launchd. » (`internal/services/manager.go:9-11`)

> « On macOS, workers are managed by launchd + podman containers, there is no systemd.
> Override the default unitStatusFn (which calls systemctl) so that worker status is
> queried through the darwinServiceManager instead, which checks launchd state and the
> running podman container directly. » (`internal/siteinfo/unitcache_darwin.go:42-46`)

> « splitSystemdExec tokenises a quadlet Exec= value the way systemd's Quadlet generator
> does on Linux, honouring the double-quoting that shellJoin emits […] **macOS has no
> systemd to parse the unit**, so this reverses shellJoin before the argv reaches
> `podman run`. » (`internal/services/launchd_darwin.go:322-328`)

> « All four are passed explicitly to `machine init -v`. **Podman's --volume is a
> stringArray, so supplying any -v replaces the whole default set** (/Users, /private,
> /var/folders); passing only /Volumes (lerd <= 1.24.0) dropped the host home mount, and
> every bind mount sourced from ~/.local/share/lerd failed inside the VM with
> "statfs ...: no such file or directory". » (`internal/cli/startstop_darwin.go:78-83`)

> « This must be repaired by recreating the VM, not by editing the config: Podman writes the
> guest's virtiofs .mount units once at init via Ignition and `machine start` never
> regenerates them, so adding /Users to the config JSON attaches the host-side device but
> leaves the guest with no mount unit; the path still never appears inside the VM. »
> (`internal/cli/startstop_darwin.go:126-135`)

**Aucun ADR, aucun document de conception** n'énonce la décision d'orchestration macOS.
`CLAUDE.md` ne mentionne la plateforme qu'en `:4` et `:46`. La justification est entièrement
distribuée dans les commentaires de code et le changelog. À noter,
`docs/reference/directory-layout.md:7` liste `~/.config/containers/systemd/  # Podman
Quadlet units (auto-loaded)` **sans réserve macOS**, ce qui est trompeur au regard du §A.4.2.

## A.7. Reverse proxy et ports 80/443 chez Lerd sur macOS

Le proxy est **nginx**, pas Traefik. Template
`internal/podman/quadlets/lerd-nginx.container` : `Image=docker.io/library/nginx:alpine`
(`:6`), `Network=lerd` (`:8`), `PublishPort=80:80` et `PublishPort=443:443` (`:9-10`),
`Restart=always` (`:21`). Sur macOS cela devient un `podman run -d --restart=always … -p
80:80 -p 443:443 …` publié **dans la VM rootful**, gvproxy relayant depuis l'hôte macOS.
Trois mécanismes le rendent possible :

1. **VM rootful.** `internal/cli/startstop_darwin.go:110` et `:306-313` :
   `feedback.Line("Enabling rootful mode for Podman Machine (required for ports 80/443)…")`.
2. **Suppression du bind IP sur port privilégié**,
   `internal/services/launchd_darwin.go:411-444`, appliqué en `:524` :
   > « stripPrivilegedIPBind removes the host-IP prefix from a PublishPort value when the
   > host port is privileged (< 1024). **gvproxy on macOS rejects explicit IP binds for
   > privileged ports with "bind: permission denied"**. »
3. **Effondrement IPv6**, `internal/services/launchd_darwin.go:446-473`, appliqué en `:710`,
   parce que « gvproxy … cannot bind both an IPv4 and an IPv6 address on the same port at
   once » (`:446-447`).

Sur Linux la voie est tout autre : `internal/cli/install.go:1291-1319` `ensureUnprivilegedPorts`
pose `net.ipv4.ip_unprivileged_port_start=80` (`:1305-1306`), inopérant sur macOS
(`:1294-1297`, et `internal/cli/install_darwin.go:20-23` : « the port sysctl does not exist
and there is no linger »).

La perte de port-forward gvproxy est un mode de panne macOS reconnu, avec sa réparation
dédiée : `internal/cli/machine_restart_heal_darwin.go` compare `machine inspect {{.LastUp}}`
entre deux exécutions (`:26`, `:60`, `:89-100`) et force-supprime les conteneurs `lerd-*`
(`:112-118`) pour que le prochain `podman run -p` réenregistre gvproxy.

Enfin, le DNS n'est **pas** conteneurisé sur macOS :

> « installDNSService installs native dnsmasq on macOS via Homebrew. Running dnsmasq
> natively (not in a Podman container) avoids the gvproxy UDP forwarding limitation present
> in Podman Machine on macOS. » (`internal/cli/install_dns_darwin.go:20-22`)

---

# Volet B. Ce que dit l'amont Podman au tag `v6.1.0`

## B.1. Quadlet et `podman machine` : ce que la documentation dit, et ne dit pas

`podman-systemd.unit.5.md` au tag `v6.1.0` ne contient **aucune** mention de
`podman machine`, de `--remote`, de macOS, de Windows ou de Darwin. Vérifié sur la source
([`podman-systemd.unit.5.md`](https://github.com/podman-container-tools/podman/blob/v6.1.0/docs/source/markdown/podman-systemd.unit.5.md))
comme sur le rendu
([docs.podman.io v6.1.0](https://docs.podman.io/en/v6.1.0/markdown/podman-systemd.unit.5.html)).
Les seules occurrences des mots recherchés sont sans rapport : `systemctl --machine
username@`, une URL de Containerfile distant, la clé `OS=windows`.

**Le contrat Quadlet est donc silencieux sur `podman machine`.** Il n'existe ni
approbation, ni interdiction documentée.

## B.2. La VM fait tourner systemd et embarque le générateur Quadlet

- **systemd** : l'image machine est construite `FROM ${FCOS_BASE_IMAGE}` (Fedora CoreOS) et
  installe presets systemd, units système et drop-ins `user@.service`
  ([`podman-image/Containerfile.COREOS`](https://github.com/podman-container-tools/podman-machine-os/blob/main/podman-image/Containerfile.COREOS)).
- **Le RPM podman est installé dans l'image** :
  `dnf install --best -y aardvark-dns crun netavark podman containers-common …`
  ([`podman-image/build_common.sh`](https://github.com/podman-container-tools/podman-machine-os/blob/main/podman-image/build_common.sh)).
- **Le paquet podman livre le générateur.** Le `Makefile` au tag v6.1.0 installe le binaire
  `quadlet` puis le lie deux fois
  ([`Makefile:912-916`](https://github.com/podman-container-tools/podman/blob/v6.1.0/Makefile)) :
  ```make
  install ${SELINUXOPT} -m 755 bin/quadlet $(DESTDIR)$(LIBEXECPODMAN)/quadlet
  ln -sfr $(DESTDIR)$(LIBEXECPODMAN)/quadlet $(DESTDIR)$(SYSTEMDGENERATORSDIR)/podman-system-generator
  ln -sfr $(DESTDIR)$(LIBEXECPODMAN)/quadlet $(DESTDIR)$(USERSYSTEMDGENERATORSDIR)/podman-user-generator
  ```
  Le `%files` de `rpm/podman.spec` liste les mêmes trois chemins
  ([`rpm/podman.spec`](https://github.com/podman-container-tools/podman/blob/v6.1.0/rpm/podman.spec)).
- **Le linger est activé pour l'utilisateur de la machine**, donc les units Quadlet en
  session utilisateur survivent sans session de login : `pkg/machine/ignition/ignition.go`
  écrit `/var/lib/systemd/linger/<username>` avec le commentaire `// enable linger mode for the user`
  ([`pkg/machine/ignition/ignition.go`](https://github.com/podman-container-tools/podman/blob/v6.1.0/pkg/machine/ignition/ignition.go)).
- L'image installe aussi `ansible-core`, avec ce commentaire :
  `# ansible for post-install configuration (podman machine init --playbook)`
  ([`build_common.sh`](https://github.com/podman-container-tools/podman-machine-os/blob/main/podman-image/build_common.sh)).

**Mécaniquement, Quadlet est pleinement fonctionnel dans la VM.**

## B.3. Le contrat Quadlet, au tag `v6.1.0`

Source unique de ce paragraphe :
[`docs/source/markdown/podman-systemd.unit.5.md` @ v6.1.0](https://github.com/podman-container-tools/podman/blob/v6.1.0/docs/source/markdown/podman-systemd.unit.5.md).

**Huit types d'unit**, énoncés au SYNOPSIS : `.artifact`, `.build`, `.container`, `.image`,
`.kube`, `.network`, `.pod`, `.volume`. Sept ont une page de manuel dédiée
(`podman-container.unit(5)`, `podman-pod.unit(5)`, `podman-network.unit(5)`,
`podman-volume.unit(5)`, `podman-build.unit(5)`, `podman-kube.unit(5)`,
`podman-image.unit(5)`). **`.artifact` est le seul marqué expérimental**, et le seul sans
page dédiée :

> « **WARNING: Experimental Unit.** This unit is considered experimental and still in
> development. Inputs, options, and outputs are all subject to change. »

**Chemins de recherche rootless, verbatim et dans l'ordre :**

```
 * $XDG_RUNTIME_DIR/containers/systemd/
 * $XDG_CONFIG_HOME/containers/systemd/ ou ~/.config/containers/systemd/
 * /etc/containers/systemd/users/${UID}
 * /etc/containers/systemd/users/
 * /usr/share/containers/systemd/users/${UID}
 * /usr/share/containers/systemd/users/
```

**Chemins rootful**, par ordre de précédence : `/run/containers/systemd/`,
`/etc/containers/systemd/`, `/usr/share/containers/systemd/`. Les deux derniers chemins
rootless (`/usr/share/…/users/…`) ont été **ajoutés en 6.0.0**
([RELEASE_NOTES.md @ v6.1.0](https://github.com/podman-container-tools/podman/blob/v6.1.0/RELEASE_NOTES.md), #27843).
La source de vérité côté code est
[`pkg/systemd/quadlet/unitdirs.go`](https://github.com/podman-container-tools/podman/blob/v6.1.0/pkg/systemd/quadlet/unitdirs.go),
dont le commentaire `:23-24` confirme la cible d'installation :
`/etc/containers/systemd` en root, `$XDG_CONFIG_HOME/containers/systemd` en rootless.

**Les liens symboliques sont supportés** : « Quadlet supports using symbolic links for the
base of the search paths and inside them. »

**Rechargement.** Le générateur est lu « during boot (and when `systemctl daemon-reload` is
run) ». Le flux canonique est donné par
[`podman-quadlet-basic-usage.7.md`](https://github.com/podman-container-tools/podman/blob/v6.1.0/docs/source/markdown/podman-quadlet-basic-usage.7.md) :
`cp hello.container ~/.config/containers/systemd/`, puis `systemctl --user daemon-reload`,
puis `systemctl --user start hello.service`. L'alternative est
`podman quadlet install --reload-systemd` (défaut true,
[`options/reload-systemd.md`](https://github.com/podman-container-tools/podman/blob/v6.1.0/docs/source/markdown/options/reload-systemd.md)),
indisponible à distance (cf. §B.4).

**Les units générées ne peuvent pas être `systemctl enable`d** : « The services created by
Podman are considered transient by systemd […] it is not possible to `systemctl enable`
them […] the generator manually applies the `[Install]` section […] Currently, only the
`Alias`, `WantedBy`, `RequiredBy`, and `UpheldBy` keys are supported. »

**Prérequis dur** : « Quadlet requires the use of cgroup v2 ». Les cgroups v1 ont de toute
façon été retirés en 6.0.0.

**Historique de versions** (toutes issues de
[RELEASE_NOTES.md @ v6.1.0](https://github.com/podman-container-tools/podman/blob/v6.1.0/RELEASE_NOTES.md)) :

| Élément                                                                                                          | Version   |
| ---------------------------------------------------------------------------------------------------------------- | --------- |
| Quadlet introduit (`.container`, `.volume`, `.network`, `.kube`)                                                 | **4.4.0** |
| `.image`                                                                                                         | **4.8.0** |
| `.pod`, units templatées, drop-ins                                                                               | **5.0.0** |
| `.build`                                                                                                         | **5.2.0** |
| CLI `podman quadlet install/list/print/rm`                                                                       | **5.6.0** |
| `.artifact` (expérimental), `GET /libpod/quadlets/json`                                                          | **5.7.0** |
| Les 5 autres endpoints REST, installation multi-quadlet `.quadlets`                                              | **5.8.0** |
| Refonte « app en sous-répertoire », alias `ls`, `--noheading`, filtre `status=`, 2 nouveaux chemins de recherche | **6.0.0** |
| `ImageVolume=` sur `.container`, corrections quadlet install/list/rm, erreurs du générateur sur STDERR           | **6.1.0** |

Deux corrections utiles au registre de décisions : le CLI `podman quadlet` **n'est pas une
nouveauté Podman 6**, il date de **5.6.0** ; Podman 6.0.0 a seulement refondu le stockage
des applications.

## B.4. Le pilotage de Quadlet par le client distant : ce qui manque, et ce qui existe

**Le CLI `podman quadlet` est un stub côté client distant.** Le fichier
[`pkg/domain/infra/tunnel/quadlet.go` @ v6.1.0](https://github.com/podman-container-tools/podman/blob/v6.1.0/pkg/domain/infra/tunnel/quadlet.go)
est intégralement :

```go
var errNotImplemented = errors.New("not implemented for the remote Podman client")

func (ic *ContainerEngine) QuadletExists(...)  { return nil, errNotImplemented }
func (ic *ContainerEngine) QuadletInstall(...) { return nil, errNotImplemented }
func (ic *ContainerEngine) QuadletList(...)    { return nil, errNotImplemented }
func (ic *ContainerEngine) QuadletPrint(...)   { return "", errNotImplemented }
func (ic *ContainerEngine) QuadletRemove(...)  { return nil, errNotImplemented }
```

C'est **le seul fichier du backend tunnel** portant `errNotImplemented` : conteneurs, pods,
réseaux, volumes, secrets, images, `kube play`, `generate systemd` sont tous implémentés à
distance (listing du répertoire
[`pkg/domain/infra/tunnel/`](https://github.com/podman-container-tools/podman/tree/v6.1.0/pkg/domain/infra/tunnel)).
Comme toute invocation `podman` sur macOS et Windows est celle du client distant,
**`podman quadlet install/list/print/rm` échoue depuis un hôte macOS ou Windows.**

Deux corroborations : le fichier de test API
[`test/apiv2/36-quadlets.at` @ v6.1.0](https://github.com/podman-container-tools/podman/blob/v6.1.0/test/apiv2/36-quadlets.at)
porte en tête « Once podman-remote quadlet support is added we can enable the podman quadlet
tests in test/system/253-podman-quadlet.bats » ; et la PR qui l'apporterait,
[podman#29088 « Add podman-remote quadlet command »](https://github.com/podman-container-tools/podman/pull/29088),
est **ouverte, non fusionnée** (créée le 2026-06-30, dernière activité le 2026-08-10, soit
deux jours avant la sortie de 6.1.0). Une tentative antérieure,
[podman#28627](https://github.com/podman-container-tools/podman/pull/28627), a été fermée
sans fusion le 2026-06-22.

**Mais les endpoints REST existent côté serveur.**
[`pkg/api/server/register_quadlets.go` @ v6.1.0](https://github.com/podman-container-tools/podman/blob/v6.1.0/pkg/api/server/register_quadlets.go) :

```
GET    /v{version}/libpod/quadlets/json          -> ListQuadlets
GET    /v{version}/libpod/quadlets/{name}/file   -> GetQuadletPrint
GET    /v{version}/libpod/quadlets/{name}/exists -> QuadletExists
POST   /v{version}/libpod/quadlets               -> InstallQuadlets
DELETE /v{version}/libpod/quadlets               -> RemoveQuadlets
DELETE /v{version}/libpod/quadlets/{name}        -> RemoveQuadlet
```

Autrement dit : **ce sont les bindings Go du client podman qui manquent, pas l'API du
serveur.** Un client tiers parlant HTTP sur la socket relayée par SSH n'est pas bloqué par
la PR #29088. Il n'existe pas de package `pkg/bindings/quadlet` au tag v6.1.0.

### B.4.1. L'issue #27119 ne dit pas ce qu'on lui fait dire

[podman#27119](https://github.com/podman-container-tools/podman/issues/27119),
« Provide a remote API for inactive quadlets », **est fermée, `state_reason: completed`**
(ouverte le 2025-09-19, fermée le 2025-10-03). Elle a été déposée par l'équipe
**Cockpit-podman**, et ne parle pas de `podman machine`. Corps verbatim :

> « In Cockpit-podman we started working on supporting Quadlets as first class citizens,
> running quadlets are not a problem for our UI but showing inactive/stopped quadlets is.
> As inactive/stopped quadlets don't keep a container around they aren't discoverable via
> podman's remote API. »

Commentaire du mainteneur (Luap99,
[comment 3312656999](https://github.com/podman-container-tools/podman/issues/27119#issuecomment-3312656999)) :

> « Just as note we likely should add an API endpoint for all podman quadlet commands to
> enable them via podman-remote but I guess for you just list is enough. »

**Son périmètre est la surface REST pour une UI qui énumère des quadlets. Elle ne dit rien
de `podman machine ssh`, rien de Quadlet dans une VM. Elle a été résolue par l'ajout des
endpoints** (`/libpod/quadlets/json` en 5.7.0, les cinq autres en 5.8.0).

### B.4.2. Position du mainteneur sur les répertoires Quadlet montés depuis l'hôte

[podman#22524 « Mac - Podman Machine - and Quadlets »](https://github.com/podman-container-tools/podman/issues/22524),
**fermée `not_planned` le 2024-11-01**. Luap99, verbatim :

> « systemd generators run very early at boot even before some filesystems are mounted so I
> am not sure if this would even work reliably. For apple with virtiofs mounts it might
> work but for all the other mounts the answer is most likely it will not work as they
> depend on the networking to be fully setup which is far later. So I don't think this is a
> good idea and they should be added in the machine fs directly. »

et à la fermeture :

> « I don't think we can provide a mount by default to make it work properly in all
> scenarios. You can always add you own mounts to on podman machine init if you want that. »

**Cette position date de 2024 et a été partiellement dépassée par le code de Podman 6**, cf.
§B.5. La réserve technique qu'elle formule, l'ordonnancement générateur / montage au boot,
reste entière.

## B.5. Fait structurant : depuis Podman 6, le répertoire de config utilisateur de l'hôte est monté sur `/etc/containers` dans la VM, **par défaut**

C'est le point le plus important du volet B, et il n'apparaît dans aucune page de manuel.

**Dans la bibliothèque vendorée `go.podman.io/common v0.69.1`**, au tag podman `v6.1.0`,
`defaultMachineConfig()` ajoute inconditionnellement un montage aux volumes machine par
défaut ([`vendor/go.podman.io/common/pkg/config/default.go:277-287` @ v6.1.0](https://github.com/podman-container-tools/podman/blob/v6.1.0/vendor/go.podman.io/common/pkg/config/default.go),
amont [`container-libs`, `common/pkg/config/default.go:282-287`](https://github.com/podman-container-tools/container-libs/blob/main/common/pkg/config/default.go)) :

```go
volumes := getDefaultMachineVolumes()
path, err := configfile.UserConfigPath()
// ...
// Mount the (host side) user config dir to the machine /etc/containers.
// It removes some confusion for machine users where they did not know
// if the config setting applies on the host or sever, with the mount host
// and server should see the same files and thus there is only one place to
// put it into.
volumes = append(volumes, path+":/etc/containers")
```

`UserConfigPath()` rend, hors Windows, `$XDG_CONFIG_HOME/containers` ou
`$HOME/.config/containers`
([`vendor/go.podman.io/storage/pkg/configfile/path_unix.go:15-26` @ v6.1.0](https://github.com/podman-container-tools/podman/blob/v6.1.0/vendor/go.podman.io/storage/pkg/configfile/path_unix.go)),
et sur Windows `%APPDATA%\containers`
([`path_windows.go:23-28` @ v6.1.0](https://github.com/podman-container-tools/podman/blob/v6.1.0/vendor/go.podman.io/storage/pkg/configfile/path_windows.go)).

Ces volumes sont exactement la valeur par défaut du drapeau `-v` de `machine init`
([`cmd/podman/machine/init.go:138` @ v6.1.0](https://github.com/podman-container-tools/podman/blob/v6.1.0/cmd/podman/machine/init.go)) :

```go
flags.StringArrayVarP(&initOpts.Volumes, VolumeFlagName, "v",
    cfg.ContainersConfDefaultsRO.Machine.Volumes.Get(), "Volumes to mount, source:target")
```

Sur macOS, `getDefaultMachineVolumes()` rend `/Users:/Users`, `/private:/private`,
`/var/folders:/var/folders`
([`vendor/go.podman.io/common/pkg/config/default_darwin.go:15-22` @ v6.1.0](https://github.com/podman-container-tools/podman/blob/v6.1.0/vendor/go.podman.io/common/pkg/config/default_darwin.go)),
auxquels s'ajoute donc `~/.config/containers:/etc/containers`. Ces montages deviennent des
units `.mount` virtiofs générées dans l'ignition, pour AppleHV, LibKrun et QEMU
([`pkg/machine/volume_systemd.go:41-76`](https://github.com/podman-container-tools/podman/blob/v6.1.0/pkg/machine/volume_systemd.go),
appelé depuis
[`pkg/machine/applehv/stubber.go:54-63`](https://github.com/podman-container-tools/podman/blob/v6.1.0/pkg/machine/applehv/stubber.go),
`pkg/machine/libkrun/stubber.go:44`, `pkg/machine/qemu/stubber.go:115`).

**Sur WSL, le mécanisme est différent mais le résultat est le même.**
`pkg/machine/shim/host.go:137-138` saute `mc.Mounts` pour WSL, et WSL fait son propre
bind-mount via une unit systemd
([`pkg/machine/wsl/declares.go:107-108`](https://github.com/podman-container-tools/podman/blob/v6.1.0/pkg/machine/wsl/declares.go)) :

```ini
ExecStart=mount --bind %[1]s /etc/containers
ExecStop=umount /etc/containers
```

où `%[1]s` est `configfile.UserConfigPath()` converti en chemin WSL
([`pkg/machine/wsl/machine.go:198-207`](https://github.com/podman-container-tools/podman/blob/v6.1.0/pkg/machine/wsl/machine.go)).

Trois corroborations indépendantes du fait :

1. Un test e2e amont l'asserte : le test écrit un fichier dans
   `configfile.UserConfigPath()` sur l'hôte puis lit
   `cat /etc/containers/podman-machine-tmpfile` par `podman machine ssh`, avec le
   commentaire « Check that we mount the host config dir to the machine /etc/containers and
   and can write content from the host there »
   ([`pkg/machine/e2e/basic_test.go:35-53`](https://github.com/podman-container-tools/podman/blob/v6.1.0/pkg/machine/e2e/basic_test.go)).
2. Le code d'ignition a dû déplacer un fichier marqueur pour ne pas être écrasé :
   « Files used to /etc/containers/podman-machine but had to be moved so we do not overmount
   it »
   ([`pkg/machine/ignition/ignition.go:326`](https://github.com/podman-container-tools/podman/blob/v6.1.0/pkg/machine/ignition/ignition.go)).
3. Le dépôt de l'image machine le documente en clair : « Starting with Podman 6 we mount the
   host configs into the VM at /etc/containers, see
   https://github.com/containers/podman/pull/28573 »
   ([`podman-image/build_common.sh`](https://github.com/podman-container-tools/podman-machine-os/blob/main/podman-image/build_common.sh)).

**Ce que cela implique mécaniquement**, en croisant avec les chemins de recherche du §B.3 :

| Fichier écrit sur l'hôte                                                                                   | Chemin vu dans la VM                               | Chemin de recherche Quadlet correspondant |
| ---------------------------------------------------------------------------------------------------------- | -------------------------------------------------- | ----------------------------------------- |
| `~/.config/containers/systemd/x.container` (macOS) ou `%APPDATA%\containers\systemd\x.container` (Windows) | `/etc/containers/systemd/x.container`              | **rootful**, 2e par précédence            |
| `~/.config/containers/systemd/users/x.container`                                                           | `/etc/containers/systemd/users/x.container`        | **rootless**, tous utilisateurs           |
| `~/.config/containers/systemd/users/${UID}/x.container`                                                    | `/etc/containers/systemd/users/${UID}/x.container` | **rootless**, un UID donné                |

**Deux réserves fortes, à éprouver :**

- **Tout `-v` explicite à `machine init` remplace l'ensemble des défauts.** `--volume` est
  un `stringArray` : c'est précisément le piège documenté par Lerd
  (`internal/cli/startstop_darwin.go:78-83`). Une machine initialisée avec des `-v`
  explicites, comme celle de Lerd, **n'a pas** le montage `/etc/containers`.
- **L'ordonnancement au boot.** Les units `.mount` virtiofs sont `WantedBy=local-fs.target`
  ([`pkg/machine/volume_systemd.go:59`](https://github.com/podman-container-tools/podman/blob/v6.1.0/pkg/machine/volume_systemd.go)),
  alors que les générateurs systemd s'exécutent très tôt. C'est exactement l'objection de
  Luap99 en #22524. Un `daemon-reload` postérieur au boot relance les générateurs et verrait
  alors les fichiers, mais **le comportement au démarrage n'est pas vérifié** (cf. §E).

## B.6. `podman machine ssh` : ce que la page de manuel garantit

Page :
[`podman-machine-ssh.1.md` @ v6.1.0](https://github.com/podman-container-tools/podman/blob/v6.1.0/docs/source/markdown/podman-machine-ssh.1.md)
(noter que le fichier est en `.md`, pas `.md.in`). DESCRIPTION intégrale, verbatim :

> « SSH into a Podman-managed virtual machine and optionally execute a command on the
> virtual machine. Unless using the default virtual machine, the first argument must be the
> virtual machine name. The optional command to execute can then follow. If no command is
> provided, an interactive session with the virtual machine is established.
>
> The exit code from ssh command is forwarded to the podman machine ssh caller, see Exit
> Codes.
>
> The default machine name is `podman-machine-default`. If a machine name is not specified
> as an argument, then `podman-machine-default` will be SSH'd into.
>
> **Rootless only.** »

Options : `--help` et `--username`, rien d'autre. Ce qui est **garanti** : l'exécution
arbitraire de commandes en tant qu'utilisateur non privilégié de la machine, et la
**fidélité des codes de sortie** selon la convention `chroot`, documentée avec exemples
(125 = erreur podman, 126 = commande non invocable, 127 = commande introuvable, sinon le
code de la commande ; `podman machine ssh /bin/sh -c 'exit 3'` rend 3).

Ce qui **n'est pas** documenté : le streaming de stdin, le comportement TTY, et les
garanties d'environnement, notamment `XDG_RUNTIME_DIR`. La commande n'est présentée ni comme
un outil de débogage, ni comme le chemin béni pour piloter systemd. « Rootless only »
signifie qu'on n'atteint pas l'instance systemd de root sans passer par `sudo` dans la VM,
ou par la connexion `-root`.

**La déclaration amont la plus proche d'un adoubement du modèle** vient d'ailleurs :
[`podman-generate-systemd.1.md` @ v6.1.0](https://github.com/podman-container-tools/podman/blob/v6.1.0/docs/source/markdown/podman-generate-systemd.1.md),
verbatim :

> « Note: When using this command with the remote client, including Mac and Windows
> (excluding WSL2) machines, **place the generated units on the remote system**. Moreover,
> make sure that the `XDG_RUNTIME_DIR` environment variable is set. If unset, set it via
> `export XDG_RUNTIME_DIR=/run/user/$(id -u)`. »

Deux autres chemins documentés pour déposer des fichiers dans la VM :

- **`podman machine cp`**, « Use secure copy (scp) to copy files or directories between the
  virtual machine and your host machine », dont un exemple propre est
  `podman machine cp ~/.config podman-machine-default:~/.config`
  ([`podman-machine-cp.1.md`](https://docs.podman.io/en/v6.1.0/markdown/podman-machine-cp.1.html)).
- **`podman machine init --playbook`**, « Add the provided Ansible playbook to the machine
  and execute it after the first boot […] The default image provided will have Ansible
  included »
  ([`podman-machine-init.1.md.in` @ v6.1.0](https://github.com/podman-container-tools/podman/blob/v6.1.0/docs/source/markdown/podman-machine-init.1.md.in)).

## B.7. Les autres voies natives

### B.7.1. API REST Libpod

- La socket API **n'existe pas sur l'hôte macOS ou Windows**. Verbatim
  ([`podman-system-service.1.md` @ v6.1.0](https://github.com/podman-container-tools/podman/blob/v6.1.0/docs/source/markdown/podman-system-service.1.md)) :
  « The command is available on Linux systems and is usually executed in systemd services.
  The command is not available when the Podman command is executed directly on a Windows or
  macOS host or in other situations where the Podman command is accessing a remote Podman
  API service. » Elle tourne **dans la VM**.
- **Deux arbres sur la même socket** : une couche de compatibilité Docker et l'arbre natif
  Libpod. « Both APIs are versioned, but the server does not reject requests with an
  unsupported version set » (même page). ⚠️ cette page dit encore « Docker v1.40 API » alors
  que le code annonce 1.44 ; le code fait foi.
- **Forme des routes** :
  [`pkg/api/server/handler_api.go:69-73` @ v6.1.0](https://github.com/podman-container-tools/podman/blob/v6.1.0/pkg/api/server/handler_api.go) :
  ```go
  func VersionedPath(p string) string {
      return "/v{version:[0-9][0-9A-Za-z.-]*}" + p
  }
  ```
  Donc `/v6.1.0/libpod/containers/json`, mais aussi `/v4.0.0/…`, le préfixe étant une regex
  permissive.
- **Niveaux annoncés**
  ([`version/version.go` @ v6.1.0](https://github.com/podman-container-tools/podman/blob/v6.1.0/version/version.go)) :
  Libpod `CurrentAPI` = **6.1.0**, `MinimalAPI` = **4.0.0** ; Compat `CurrentAPI` =
  **1.44.0**, `MinimalAPI` = **1.24.0**.
- **Comment s'y connecter depuis macOS ou Windows sans `podman-mac-helper`.**
  `podman machine init` « SSH keys are automatically generated to access the VM, and system
  connections to the root account and a user account inside the VM are added »
  ([`podman-machine-init.1.md.in`](https://github.com/podman-container-tools/podman/blob/v6.1.0/docs/source/markdown/podman-machine-init.1.md.in)).
  `podman system connection list --format json` expose l'URI `ssh://…`, le port, le chemin
  de socket et le fichier d'identité
  ([`podman-system-connection-list.1.md`](https://docs.podman.io/en/v6.1.0/markdown/podman-system-connection-list.1.html)),
  typiquement `ssh://core@127.0.0.1:<port>/run/user/501/podman/podman.sock` et
  `ssh://root@127.0.0.1:<port>/run/podman/podman.sock`. Les variables `CONTAINER_HOST`,
  `CONTAINER_CONNECTION` et `CONTAINER_SSHKEY` permettent le même ciblage
  ([`podman.1.md`](https://docs.podman.io/en/v6.1.0/markdown/podman.1.html)).
  Le projet met en garde contre un `tcp://` nu et recommande « forwarding the API socket via
  SSH », ce que `podman machine` fait déjà.

### B.7.2. `podman pod`

`--share` prend une liste de namespaces parmi `cgroup, ipc, net, pid, uts`, et
« **Defaults match Kubernetes default (ipc, net, uts)** » ;
`--share-parent` (défaut true) place tous les conteneurs du pod sous le cgroup du pod
([`podman-pod-create.1.md.in` @ v6.1.0](https://github.com/podman-container-tools/podman/blob/v6.1.0/docs/source/markdown/podman-pod-create.1.md.in)).
Entièrement supporté à distance.

### B.7.3. `podman run --restart`, et ce qui survit à un redémarrage

Valeurs, verbatim
([`options/restart.md` @ v6.1.0](https://github.com/podman-container-tools/podman/blob/v6.1.0/docs/source/markdown/options/restart.md)) :
`no`, `never`, `on-failure[:max_retries]`, `always`, `unless-stopped`. Et surtout :

> « `unless-stopped` : Restart containers when they exit, unless the container was
> explicitly stopped by the user. **After a system reboot, containers with this policy will
> be restarted by podman-restart.service only if they were not explicitly stopped by the
> user before the reboot.** »
>
> « Podman provides a systemd unit file, **podman-restart.service**, which restarts
> containers after a system reboot. »
>
> « When running containers in systemd services, use the restart functionality provided by
> systemd. In other words, **do not use this option in a container unit**, instead set the
> `Restart=` systemd directive in the `[Service]` section. »

L'unit est bien livrée, en version système et utilisateur
([`contrib/systemd/system/podman-restart.service.in` @ v6.1.0](https://github.com/podman-container-tools/podman/blob/v6.1.0/contrib/systemd/system/podman-restart.service.in)) :

```ini
[Service]
Type=oneshot
RemainAfterExit=true
ExecStart=@@PODMAN@@ $LOGGING start --all --filter should-start-on-boot=true
ExecStop=@@PODMAN@@ $LOGGING stop --service --all
[Install]
WantedBy=default.target
```

**Mais la VM machine ne l'active pas.** L'ignition n'active que `podman.socket`, désactive
`zincati.service`, et pose conditionnellement `rosetta-activation.service`
([`pkg/machine/ignition/ignition.go`](https://github.com/podman-container-tools/podman/blob/v6.1.0/pkg/machine/ignition/ignition.go)) ;
le preset de l'image machine n'active que `qemu-guest-agent.service` et désactive trois
services coreos
([`podman-image/00-podman-machine.preset`](https://github.com/podman-container-tools/podman-machine-os/blob/main/podman-image/00-podman-machine.preset)).

**Conséquence factuelle : sur une `podman machine` de série, rien ne relance les conteneurs
après un redémarrage de la VM ou de l'hôte.** `--restart=always` ne couvre que la sortie
d'un processus pendant que la VM tourne. La persistance au boot passe soit par
`systemctl --user enable --now podman-restart.service` dans la VM, soit par des units
Quadlet avec `[Install] WantedBy=default.target`. Les deux exigent d'entrer dans la VM.

### B.7.4. `podman generate systemd`

**Déprécié, pas retiré.** La page existe toujours au tag v6.1.0, titre
`podman-generate-systemd - [DEPRECATED] Generate systemd unit file(s) for a container or pod`,
et le corps dit
([`podman-generate-systemd.1.md`](https://github.com/podman-container-tools/podman/blob/v6.1.0/docs/source/markdown/podman-generate-systemd.1.md)) :

> « Note: **podman generate systemd** is deprecated. We recommend using Quadlet files when
> running Podman containers or pods under systemd. **There are no plans to remove the
> command. It will receive urgent bug fixes but no new features.** »

Il **est** implémenté côté client distant
([`pkg/domain/infra/tunnel/kube.go:15`](https://github.com/podman-container-tools/podman/blob/v6.1.0/pkg/domain/infra/tunnel/kube.go),
`func (ic *ContainerEngine) GenerateSystemd(...)`).

### B.7.5. `podman kube play`

Fonctionne à distance, avec un jeu de restrictions explicitement listé
([`podman-kube-play.1.md.in` @ v6.1.0](https://github.com/podman-container-tools/podman/blob/v6.1.0/docs/source/markdown/podman-kube-play.1.md.in)) :
les builds à la volée, `--build`, `--context-dir` et `--seccomp-profile-root` sont
« not available for remote clients, including Mac and Windows (excluding WSL2) machines ».
Tout le reste, dont `kube play` et `kube down`, marche à distance.

Réserves ergonomiques relevées dans la discussion
[podman#27276 « Some kube play suggestions »](https://github.com/podman-container-tools/podman/discussions/27276)
(ouverte, réponse non contradictoire du mainteneur `baude`) : non idempotent
(« If I run `podman kube play foo.yaml`, and it works, I expect to be able to run the same
command again without issue » ; `--replace` supprime les volumes), pas de suivi ni de
regroupement de ressources façon « projet » compose, pas de StatefulSet ni DaemonSet,
`replicas` figé à 1. ⚠️ ce sont des observations d'utilisateur, pas de la documentation.

## B.8. Expérimental, déprécié, retiré au tag `v6.1.0`

**Expérimental** : les units Quadlet **`.artifact`**, seul élément du corpus Quadlet à
porter un avertissement.

**Déprécié** : `podman generate systemd` ; plusieurs champs de l'API Compat
(« including the deprecation of several fields removed in that release »,
[notes v6.1.0](https://github.com/podman-container-tools/podman/releases/tag/v6.1.0)).

**Non implémenté**, ce qui est distinct d'expérimental : `podman quadlet` par le client
distant.

**Retiré en 6.0.0** et pertinent ici : BoltDB, les Mac Intel, Windows 10, les cgroups v1,
le backend iptables, CNI, slirp4netns et `--network-cmd-path`. L'isolation réseau est
désormais **activée par défaut**
([notes v6.0.0](https://github.com/podman-container-tools/podman/releases/tag/v6.0.0)).

**Ni déprécié ni expérimental** : `.container`, `.pod`, `.network`, `.volume`, `.build`,
`.kube`, `.image` ; le CLI `podman quadlet` en local ; `podman pod` ; `--restart` ;
`podman kube play` ; `podman machine ssh` et `cp` ; l'API REST Libpod.

## B.9. Contradiction avec une décision arrêtée de `podman-migration.md`

> Ce fichier n'est **pas** modifié. La contradiction est signalée ici.

**Décision #7 du §10 (« Orchestration »)**, telle qu'elle est écrite :

> « **Quadlet est server-only** (vérifié : pas d'API remote Quadlet via le client podman
> distant sur Mac/Win, issue #27119 ; pas de systemd hôte ; joignable seulement par
> `podman machine ssh` dans la VM). **DEV = `podman compose`**, **PROD = Quadlet
> (systemd)**. »

Quatre écarts factuels, indépendants de l'abandon déjà acté de `podman compose` :

1. **La référence à l'issue #27119 ne porte pas ce qu'on lui fait porter.** #27119 est une
   demande de fonctionnalité de Cockpit-podman sur l'énumération des quadlets inactifs, elle
   est **fermée `completed`**, et sa résolution a **ajouté** les endpoints REST quadlet
   (5.7.0 puis 5.8.0). Elle ne dit rien de `podman machine`. Voir §B.4.1.
2. **« Pas d'API remote Quadlet » est faux au niveau HTTP.** Les six endpoints
   `/v{version}/libpod/quadlets*` existent côté serveur au tag v6.1.0. Ce qui manque est le
   backend tunnel du **CLI** `podman` (`pkg/domain/infra/tunnel/quadlet.go`), et les
   bindings Go. Voir §B.4.
3. **« Joignable seulement par `podman machine ssh` » est incomplet.** Depuis Podman 6, le
   répertoire de configuration utilisateur de l'hôte est monté par **défaut** sur
   `/etc/containers` dans la VM, sur macOS comme sur Windows, ce qui expose directement les
   chemins de recherche Quadlet rootful et rootless. Voir §B.5. S'y ajoutent
   `podman machine cp` et `podman machine init --playbook`, tous deux documentés.
4. **« Quadlet est server-only » n'est pas une propriété de Quadlet.** Quadlet est
   Linux/systemd-only, ce qui est vrai de l'**hôte** macOS ou Windows mais faux de la **VM**,
   qui est une Fedora CoreOS complète avec systemd, le générateur Quadlet et le linger
   activé. Voir §B.2.

Cela n'invalide pas la **conclusion pratique** de la décision #7 pour l'année 2026, à savoir
qu'aucune commande `podman` du client hôte ne pilote Quadlet. Cela en invalide la
**justification** et le **périmètre**.

**Décision #9 du §10 (« Modèle de déploiement unique, deux émetteurs »)** est indirectement
touchée : si le dev peut consommer les mêmes `.container` que la prod, le second émetteur
n'est plus un émetteur mais un **canal de livraison**. Voir §D.

---

# Volet C. Transposition du compose local en primitives Podman natives

## C.1. Le fichier en question et son environnement

`src-tauri/templates/compose.traefik.yaml` porte trois services, `traefik:v3.6.7`
(`spin-traefik`), `axllent/mailpit:latest` (`spin-mailpit`) et `nginx:alpine`
(`spin-fallback`), sur un réseau externe `spin-network`.

Il est piloté depuis le Rust :

- `src-tauri/src/domain/services/traefik/manager.rs:58` crée le réseau,
  `docker network create spin-network` ;
- `:63-75` lance `docker compose -f <chemin> up -d` avec un environnement injecté ;
- `:114-125` `docker compose … down`, `:103-110` le repli `docker stop` / `docker rm` ;
- `:142` la sonde `docker ps --filter name=spin-traefik` ;
- `:167` `docker logs -f --tail 100 spin-traefik` pour le streaming.

Les trois variables interpolées viennent de
`src-tauri/src/domain/services/traefik/config.rs:54-71` `get_compose_env()` :
`SPIN_PKI_DIR`, `SPIN_CONFIG_DIR`, `SPIN_DATA_DIR`, toutes dérivées de
`app_data_dir()` (`src-tauri/src/infra/paths.rs:119`, `:350`, `:405`).

La découverte par labels est faite à part, par inspection de conteneurs :
`src-tauri/src/domain/services/traefik/tunnel.rs:24-33` (`docker ps --filter
network=spin-network`) puis `:45-53` (`docker inspect --format {{json .Config.Labels}}`),
et cherche une règle `Host(...)` exacte parmi les labels `traefik.http.routers.*.rule`
(`:67-74`).

**C'est le seul fichier compose du dépôt.** `src-tauri/templates/` ne contient que
`compose.traefik.yaml`, `fallback-nginx.conf`, `fallback.html`, `tls.yaml`, `traefik.yaml`,
et aucune génération de compose par projet n'existe dans
`src-tauri/src/domain/projects/`.

## C.2. Tableau de correspondance

Légende des voies : **Q** = unit Quadlet dans la VM ou sur l'hôte Linux ; **CLI** = CLI
Libpod distant (`podman run`, `podman network`, …) ; **API** = endpoints REST Libpod ;
**Caddy** = absorbé par le Caddyfile généré (déc. #6/#16/#18), aucune primitive conteneur
requise.

| Élément compose actuel                                       | Primitive Podman native                                                                                                                                                                                                                               | Voie       | Certitude                                                                                                                                                                                                                                                                                                             |
| ------------------------------------------------------------ | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ---------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `services.traefik` (image, conteneur proxy)                  | `.container` avec `Image=` / `podman run <image>`                                                                                                                                                                                                     | Q ou CLI   | **Certain**. Le service Traefik lui-même disparaît (déc. #6) au profit de Caddy, mais un conteneur proxy reste un conteneur                                                                                                                                                                                           |
| `services.mailpit` (`axllent/mailpit:latest`)                | idem                                                                                                                                                                                                                                                  | Q ou CLI   | **Certain**                                                                                                                                                                                                                                                                                                           |
| `services.fallback` (`nginx:alpine` + `fallback.html`)       | **Possiblement aucun conteneur.** Caddy peut servir la page en `file_server` / `respond` sur un bloc de site attrape-tout                                                                                                                             | Caddy      | **Incertain** : dépend d'un choix de conception non tranché ici. Si un conteneur est conservé, la transposition est identique aux deux autres                                                                                                                                                                         |
| `container_name: spin-traefik`                               | `ContainerName=` / `--name` (+ `--replace`)                                                                                                                                                                                                           | Q ou CLI   | **Certain** ([`podman-systemd.unit.5.md`](https://github.com/podman-container-tools/podman/blob/v6.1.0/docs/source/markdown/podman-systemd.unit.5.md))                                                                                                                                                                |
| `restart: unless-stopped`                                    | **Q** : `[Service] Restart=always` + `[Install] WantedBy=default.target`. **CLI** : `--restart=unless-stopped`                                                                                                                                        | Q ou CLI   | **Certain sur la syntaxe, divergent sur la sémantique.** La doc dit explicitement « do not use this option in a container unit ». En CLI la persistance au boot exige `podman-restart.service`, **non activée dans la VM** (§B.7.3)                                                                                   |
| `ports: "80:80"`, `"443:443"`                                | `PublishPort=80:80` / `-p 80:80`                                                                                                                                                                                                                      | Q ou CLI   | **Certain sur la syntaxe.** Contrainte forte : ports < 1024 refusés en rootless. Deux issues : `podman machine set --rootful`, ou `net.ipv4.ip_unprivileged_port_start` **dans la VM**. Piège gvproxy sur macOS : un bind IP explicite sur port privilégié est refusé (`internal/services/launchd_darwin.go:411-444`) |
| `ports: "1025:1025"` (mailpit)                               | `PublishPort=1025:1025` / `-p 1025:1025`                                                                                                                                                                                                              | Q ou CLI   | **Certain**, port non privilégié                                                                                                                                                                                                                                                                                      |
| `extra_hosts: host.docker.internal:host-gateway`             | **Aucune déclaration nécessaire.** Podman ajoute `host.containers.internal` et `host.docker.internal` d'office ; sous `podman machine` ils sont résolus par le **résolveur DNS de gvproxy**, pas par `/etc/hosts`. Clé `AddHost=` si l'on veut forcer | implicite  | **Certain sur le mécanisme** ([`options/add-host.md`](https://github.com/podman-container-tools/podman/blob/v6.1.0/docs/source/markdown/options/add-host.md)). **Incertain sur la cible** : le nom pointe-t-il l'hôte macOS ou la VM ? Non établi (§E)                                                                |
| `volumes: "${SPIN_PKI_DIR}/server.crt:/certs/server.crt:ro"` | `Volume=/chemin/abs:/certs/server.crt:ro` / `-v …:ro`                                                                                                                                                                                                 | Q ou CLI   | **Certain pour le bind et le `:ro`.** Deux réserves : sur macOS la source doit tomber sous un montage de la VM (`/Users`, `/private`, `/var/folders`), ce que satisfait `~/Library/Application Support/…` ; sur Windows la traduction de chemin s'applique                                                            |
| L'interpolation `${SPIN_*}` elle-même                        | **Aucun équivalent.** Quadlet n'interpole que les spécificateurs systemd (`%h`, `%t`, …), pas des variables d'environnement arbitraires                                                                                                               | Q          | **Certain, et c'est une non-équivalence.** Le générateur Rust doit émettre des **chemins absolus résolus**, pas des références                                                                                                                                                                                        |
| `environment: MP_DATABASE=/data/mailpit.db`                  | `Environment=MP_DATABASE=…` / `-e`                                                                                                                                                                                                                    | Q ou CLI   | **Certain**                                                                                                                                                                                                                                                                                                           |
| `networks: [spin-network]` sur un service                    | `Network=spin-network` / `--network spin-network`                                                                                                                                                                                                     | Q ou CLI   | **Certain**                                                                                                                                                                                                                                                                                                           |
| `networks.spin-network.external: true`                       | `podman network create spin-network` hors bande, **ou** une unit `.network` Quadlet qui la possède                                                                                                                                                    | CLI, ou Q  | **Certain sur les deux voies.** Nuance Podman 6 : le réseau par défaut n'a pas de DNS, un réseau bridge netavark défini par l'utilisateur en a via aardvark-dns ; l'isolation réseau est activée par défaut depuis 6.0                                                                                                |
| `labels: traefik.*` (découverte)                             | **Aucun équivalent requis.** La découverte devient la lecture du Caddyfile généré (déc. #16/#18). `Label=` existe si un besoin d'étiquetage subsiste                                                                                                  | Caddy      | **Certain**, c'est une simplification déjà actée                                                                                                                                                                                                                                                                      |
| `/var/run/docker.sock:/var/run/docker.sock:ro`               | **Sans objet** : le provider Docker de Traefik disparaît avec Traefik. Si un accès socket était un jour requis, l'équivalent est `/run/user/$UID/podman/podman.sock` **dans la VM**, jamais sur l'hôte macOS ou Windows                               | Caddy      | **Certain**                                                                                                                                                                                                                                                                                                           |
| `docker compose up -d` comme geste de groupe                 | **Aucun équivalent natif direct.** Trois substituts partiels : N appels `podman run` ; un `podman pod` (namespace réseau partagé, ports publiés au niveau du pod) ; `podman kube play` sur un YAML unique                                             | CLI        | **Certain sur l'absence.** C'est le seul manque structurel de compose sans remplaçant 1:1                                                                                                                                                                                                                             |
| `docker compose down`                                        | `podman stop` + `podman rm` par conteneur ; `podman pod stop/rm` ; `podman kube down` ; ou `systemctl --user stop x.service` en Quadlet                                                                                                               | Q, CLI     | **Certain**                                                                                                                                                                                                                                                                                                           |
| `docker ps --filter name=…` (sonde)                          | `podman ps --filter name=…`, ou `GET /v{version}/libpod/containers/json`                                                                                                                                                                              | CLI ou API | **Certain**                                                                                                                                                                                                                                                                                                           |
| `docker logs -f --tail 100`                                  | `podman logs -f --tail 100`, ou `GET /v{version}/libpod/containers/{name}/logs`                                                                                                                                                                       | CLI ou API | **Certain**                                                                                                                                                                                                                                                                                                           |
| `docker inspect --format {{json .Config.Labels}}`            | `podman inspect`                                                                                                                                                                                                                                      | CLI        | **Certain sur l'existence.** ⚠️ Podman 6 a changé le rendu : `{{json .Labels}}` émet désormais `key=value` virgulé et non une map JSON (noté au §10(a) de `podman-migration.md`). Sans objet ici puisque la découverte par labels disparaît                                                                           |

## C.3. Éléments sans équivalent direct, ou dont l'équivalent est incertain

1. **Le groupement « projet » de compose.** `up -d` / `down` sur un ensemble nommé n'a pas
   de primitive Podman équivalente. `podman pod` partage un namespace réseau, ce qui change
   la sémantique (les ports se publient au niveau du pod, les conteneurs se joignent par
   `localhost`). `podman kube play` fournit un fichier unique mais n'est pas idempotent et
   ne suit pas les ressources (§B.7.5). Quadlet fournit le groupement par `After=` /
   `Requires=` et par `.pod`, mais impose systemd.
2. **L'interpolation de variables.** Compose interpole `${VAR}` ; Quadlet ne le fait pas.
   Le générateur doit donc résoudre les chemins avant émission. Sans conséquence
   fonctionnelle, mais c'est une charge qui bascule du fichier vers le générateur.
3. **`depends_on` avec condition de santé.** Pas d'équivalent Quadlet propre ; la voie
   documentée est `After=` / `Requires=` plus un healthcheck. Absent du compose actuel, mais
   présent dans le raisonnement du §f de `podman-migration.md`.
4. **`host.docker.internal`** : le nom existe et est résolu, mais **vers quoi** sous
   `podman machine` n'a pas été établi ici (§E).
5. **Le service `fallback`** : son remplacement par une directive Caddy est plausible mais
   relève d'un choix de conception, non instruit ici.

---

# D. Synthèse : un seul émetteur Quadlet, ou deux voies ?

## D.1. Ce que les faits permettent de conclure

**Quadlet fonctionne dans la VM.** Ce n'est pas une conjecture. La VM est une Fedora CoreOS
complète (§B.2), elle installe le RPM podman qui livre `podman-system-generator` et
`podman-user-generator` (§B.2), elle a systemd et le linger activé pour son utilisateur
(§B.2), et les chemins de recherche Quadlet y sont ceux de n'importe quel Linux (§B.3).

**Il existe un chemin de dépôt de fichiers par défaut, sur les trois OS.** Depuis Podman 6,
`~/.config/containers` sur macOS et `%APPDATA%\containers` sur Windows sont montés sur
`/etc/containers` dans la VM, par un montage virtiofs ou un bind-mount systemd selon le
provider (§B.5). Or `/etc/containers/systemd` est le chemin rootful, et
`/etc/containers/systemd/users[/${UID}]` sont des chemins rootless. Écrire un `.container`
sur l'hôte le dépose donc, sans aucune commande, dans un chemin de recherche de la VM. Sur
Linux natif, le même fichier va directement dans `$XDG_CONFIG_HOME/containers/systemd`.
**Le fichier écrit est le même, à l'emplacement près.**

**Ce qui manque est le rechargement, pas le dépôt.** Le générateur ne relit qu'au boot et
sur `systemctl daemon-reload` (§B.3). Sur macOS et Windows, ce `daemon-reload` doit être
exécuté **dans** la VM. Les commandes qui le feraient depuis l'hôte,
`podman quadlet install --reload-systemd` et consorts, retournent
`not implemented for the remote Podman client` (§B.4), et la PR qui les apporterait est
ouverte, non fusionnée (§B.4). Restent trois canaux, dont deux documentés :
`podman machine ssh <machine> systemctl --user daemon-reload` (§B.6), la même chose en
`sudo` pour le rootful, et les endpoints REST `/v{version}/libpod/quadlets` qui existent
côté serveur mais n'ont pas de bindings Go (§B.4).

**Le précédent Lerd n'infirme rien, et n'a pas testé l'hypothèse.** Lerd n'utilise pas
Quadlet dans la VM, mais pour une raison qui n'est pas « ça ne marche pas » : son
architecture darwin traduit les quadlets en argv `podman run` et confie la supervision à
`--restart=always` (§A.3). De plus, sa VM **ne peut pas** bénéficier du montage
`/etc/containers` : elle est initialisée avec quatre `-v` explicites, et `--volume` étant un
`stringArray`, cela remplace l'ensemble des défauts, montage de config compris
(`internal/cli/startstop_darwin.go:78-84`, §B.5). Lerd n'a donc jamais été en position
d'observer le chemin. Aucun commentaire, aucun document du dépôt ne dit avoir essayé Quadlet
dans la VM et échoué : les justifications trouvées portent sur la traduction, la
concurrence SSH et gvproxy (§A.6), jamais sur une impossibilité de Quadlet côté VM.

**Aucune primitive autre que Quadlet n'est bloquée à distance.**
`pkg/domain/infra/tunnel/quadlet.go` est le **seul** fichier du backend distant à retourner
`errNotImplemented` (§B.4). Conteneurs, pods, réseaux, volumes, secrets, `kube play`,
`generate systemd` fonctionnent tous depuis un hôte macOS ou Windows.

## D.2. Ce que les faits ne permettent PAS de conclure

- **Que le montage `/etc/containers` produise des units Quadlet fonctionnelles au boot.**
  L'objection de Luap99 en #22524 (« systemd generators run very early at boot even before
  some filesystems are mounted », §B.4.2) porte exactement sur ce point, et le code confirme
  que les units `.mount` virtiofs sont `WantedBy=local-fs.target` (§B.5). Après un
  `daemon-reload` à chaud, les fichiers sont visibles ; **au démarrage de la VM, ce n'est pas
  établi**. C'est le point à éprouver en premier.
- **Que le contexte SELinux du montage virtiofs soit compatible** avec la lecture par le
  générateur (§E).
- **Que `podman machine ssh` suffise pour le rootful.** La page dit « Rootless only »
  (§B.6) ; atteindre le systemd de root suppose `sudo` dans la VM, dont la disponibilité
  sans mot de passe n'a pas été vérifiée (§E).
- **Quel est le comportement réel de `host.docker.internal` sous `podman machine`** (§C.3).
- **Qu'un émetteur unique couvre le groupement de projet.** Compose fournissait un geste de
  groupe ; ni Quadlet ni `podman run` n'en offrent l'équivalent exact (§C.3).

## D.3. Ce que chaque voie exige, sans arbitrage

### Voie 1, émetteur unique Quadlet, deux canaux de livraison

**Ce qu'elle donne** : un seul format de fichier généré, `.container` / `.network` /
`.volume` / `.pod`, identique en dev et en prod. Le lifecycle systemd en dev comme en prod :
`Restart=`, démarrage au boot par `[Install] WantedBy=default.target`, dépendances
`After=`/`Requires=`, journald. Le §f de `podman-migration.md` se simplifie en « un modèle,
**un** émetteur, deux canaux ».

**Ce qu'elle exige** :

1. **Ne pas passer de `-v` explicite à `machine init`**, ou réinjecter soi-même
   `<UserConfigPath>:/etc/containers` dans la liste, sous peine de perdre le montage par
   défaut (§B.5). C'est un piège avéré, documenté par Lerd.
2. **Écrire dans `~/.config/containers/systemd/…` sur macOS et Windows**, ce qui n'est pas
   le répertoire de données Tauri de l'app (`app_data_dir()`,
   `src-tauri/src/infra/paths.rs:119`). L'app écrirait donc hors de son propre arbre, dans
   un répertoire partagé avec l'installation Podman de l'utilisateur.
3. **Un canal de `daemon-reload` dans la VM** : `podman machine ssh` (§B.6), ou un appel
   HTTP aux endpoints `/v{version}/libpod/quadlets` sur la socket relayée par SSH (§B.4).
   Aucun des deux n'est une commande `podman` du client hôte.
4. **Trancher rootful contre rootless dans la VM**, ce qui détermine à la fois le
   sous-répertoire cible (`systemd/` contre `systemd/users/${UID}/`) et la faisabilité des
   ports 80 et 443 (§B.5, §C.2).
5. **Éprouver l'ordonnancement au boot** (§D.2), sous peine d'un mode dev qui ne remonte pas
   après un `podman machine stop` / `start`.
6. **Un chemin séparé pour le groupement**, puisque Quadlet n'a pas de notion de projet
   (§C.3).

### Voie 2, seconde voie CLI Libpod pour le dev

**Ce qu'elle donne** : rien à installer dans la VM, aucun `daemon-reload`, aucune dépendance
au montage `/etc/containers` ni à son ordonnancement. Tout passe par des commandes `podman`
du client hôte, toutes implémentées à distance (§B.4). C'est exactement le modèle Lerd
(§A.3), éprouvé en production sur macOS.

**Ce qu'elle exige** :

1. **Un second émetteur**, ou un traducteur : soit le modèle de déploiement Rust émet un
   argv `podman run` en plus des units Quadlet, soit il n'émet que le Quadlet et un
   traducteur le compile en argv, ce que fait Lerd en Go
   (`internal/services/launchd_darwin.go:509-565`). La seconde option garde un format source
   unique au prix d'un parseur INI et d'un compilateur d'argv à maintenir.
2. **Un superviseur de substitution.** `--restart=always` couvre la sortie de processus,
   **pas** le redémarrage de la VM ni celui de l'hôte, `podman-restart.service` n'étant pas
   activée dans la VM (§B.7.3). Lerd compense par un job launchd `lerd-autostart`
   (`internal/cli/install_autostart_darwin.go:13-16`) qui séquence `machine start` puis les
   `podman run`.
3. **Une gestion de la concurrence.** Lerd limite à quatre `podman run` simultanés parce que
   la connexion SSH de la machine sature (`internal/services/launchd_darwin.go:41-43`,
   `:837-840`).
4. **Une sonde d'état qui ne croit pas le superviseur hôte**
   (`internal/services/launchd_darwin.go:968-971`), et un `stop` qui arrête le conteneur
   avant le superviseur (`:883-891`).
5. **Un traitement des cas gvproxy** : bind IP interdit sur port privilégié (`:411-444`),
   double bind v4/v6 impossible (`:446-473`), perte de port-forward après redémarrage de
   machine (`internal/cli/machine_restart_heal_darwin.go`).
6. **Une divergence de lifecycle assumée entre dev et prod**, la prod restant sous systemd.

### Voie 3, API Libpod

**Ce qu'elle donne** : c'est la seule voie qui couvre **à la fois** Quadlet et le reste, sans
sortir d'un seul transport. Les six endpoints quadlet existent côté serveur (§B.4), et tout
le reste de l'arbre `libpod` aussi. Un client Rust parlant HTTP sur la socket relayée par
SSH n'est pas concerné par le stub du CLI.

**Ce qu'elle exige** :

1. **Implémenter le transport** : lire `podman system connection list --format json` pour
   obtenir l'URI `ssh://`, le port et la clé (§B.7.1), puis parler HTTP sur la socket unix
   distante à travers SSH. Aucune bibliothèque Podman ne le fait pour un client tiers.
2. **Se lier à une API dont aucun client officiel n'utilise encore les endpoints quadlet**,
   donc sans le rodage qu'apporterait la PR #29088.
3. **Accepter l'avertissement de sécurité amont** : l'API « grants full access to all Podman
   functionality, and thus allows arbitrary code execution as the user running the API »
   (§B.7.1).
4. **Toujours résoudre le `daemon-reload`** : `InstallQuadlets` accepte `--reload-systemd`
   côté serveur, ce qui le résout en principe, mais cela n'a pas été vérifié bout en bout
   (§E).

## D.4. Position de la question par rapport au §f de `podman-migration.md`

Le §f pose « un modèle de déploiement, deux émetteurs (Quadlet prod, compose dev) », et
conclut que le split dev/prod est « justifié, pas accidentel », en s'appuyant sur deux
prémisses : que compose est le bon outil de dev, et que Quadlet est Linux/systemd-only.

La première prémisse est **tombée** avec la décision d'abandonner compose. La seconde est
**vraie de l'hôte, fausse de la VM** (§B.2, §D.1). Ce que les faits déplacent, c'est donc la
nature de la seconde branche : ce n'est plus « un autre format » mais, selon la voie
retenue, **un autre canal de livraison du même format** (voie 1 ou 3), ou **un autre format
dérivé mécaniquement du même** (voie 2, à la manière de Lerd). Dans les trois cas, le
« modèle de déploiement Rust unique » du §f reste la bonne pièce centrale.

---

# E. Incertitudes et non vérifiable

Ce qui suit n'a **pas** pu être établi par une source primaire, et n'est donc affirmé nulle
part ci-dessus.

1. **Le comportement au boot du montage `/etc/containers` vis-à-vis du générateur Quadlet.**
   C'est l'incertitude la plus lourde. Le montage existe par défaut (§B.5), la unit `.mount`
   virtiofs est `WantedBy=local-fs.target`, et les générateurs systemd s'exécutent très tôt.
   Un `daemon-reload` à chaud relance les générateurs et devrait les voir ; **le démarrage à
   froid n'est pas établi**. L'objection amont (#22524, 2024) n'a pas été rejouée contre
   Podman 6. _(à valider par test réel : écrire un `.container`, `podman machine stop` puis
   `start`, vérifier `systemctl list-unit-files` dans la VM.)_

2. **Le contexte SELinux du montage.** Les units `.mount` générées portent
   `Options=context="<NFSSELinuxContext>"`
   ([`pkg/machine/volume_systemd.go:58`](https://github.com/podman-container-tools/podman/blob/v6.1.0/pkg/machine/volume_systemd.go)).
   Rien n'établit que le générateur Quadlet, exécuté par systemd, puisse lire des fichiers
   sous ce contexte. _(à valider.)_

3. **La présence effective de `/usr/lib/systemd/user-generators/podman-user-generator` dans
   une VM en fonctionnement.** Établie par chaînage du `%files` du RPM et du
   `dnf install … podman` du Containerfile (§B.2), pas par observation directe. Un
   `podman machine ssh ls -l /usr/lib/systemd/{system,user}-generators/` la clôt.

4. **Le `sudo` sans mot de passe dans la VM.** `podman machine ssh` est « Rootless only »
   (§B.6) ; atteindre le systemd rootful suppose `sudo`. Lerd l'utilise
   (`internal/cli/ghost_heal_darwin.go:39`, `sudo podman ps`), ce qui est un indice fort mais
   pas une garantie documentée. _(à valider.)_

5. **Vers quoi pointe `host.docker.internal` sous `podman machine`.** La page
   `options/add-host.md` établit que sous `podman machine` le nom est résolu par le
   résolveur DNS de gvproxy et non par `/etc/hosts`, mais **pas** si l'adresse rendue est
   celle de l'hôte macOS ou Windows ou celle de la VM. Or l'usage actuel du compose est
   d'atteindre des services hôtes. _(à valider par test réel.)_

6. **`InstallQuadlets` par l'API et le rechargement systemd.** L'option `--reload-systemd`
   existe côté CLI local avec un défaut à true ; que le champ correspondant du corps de
   `POST /v{version}/libpod/quadlets` produise bien le `daemon-reload` n'a pas été vérifié.
   _(à valider par test réel contre la socket.)_

7. **La version exacte qui a déprécié `podman generate systemd`.** L'état déprécié au tag
   v6.1.0 est établi (§B.7.4) ; la version d'annonce ne l'est pas. Souvent citée comme la
   4.4, contemporaine de l'introduction de Quadlet, mais **non vérifiée**.

8. **Si Fedora CoreOS active `podman-restart.service` par un preset extérieur.** Le preset
   de l'image machine et l'ignition ne l'activent pas, et le RPM podman ne pose pas de
   preset (§B.7.3). L'ensemble des presets de l'image de base n'a pas été audité.

9. **Le comportement de `podman compose` sur macOS et Windows** reste non instruit, hérité
   de `podman-disponibilite-os.md` §9.10. Sans objet ici puisque compose est abandonné, mais
   noté pour cohérence.

10. **Trois commentaires de Lerd sont factuellement périmés** et ont été écartés du corps du
    texte : `internal/cli/startstop.go:57` (« On macOS there are no quadlet files »),
    `internal/php/versions.go:36` et `internal/php/versions_darwin.go:15` affirment tous que
    macOS n'a pas de fichiers quadlet. Le commit `02f2a99f` (2026-04-20) a fait écrire ces
    fichiers par `WriteFPMQuadlet`. De même,
    `internal/cli/startstop.go:345-346` affirme que « lerd's service containers never bind
    host ports directly on macOS (no -p in their plists) », ce que
    `internal/services/launchd_darwin.go:523-525` contredit littéralement, même si la
    conclusion (le listener hôte est gvproxy) reste juste.

11. **Trois gardes GOOS non vérifiées dans Lerd** : `internal/cli/doctor.go:189-191`,
    `internal/cli/doctor_fix.go:160` (`loginctl`), et les appelants de
    `internal/cli/autostart.go` `ApplyAutostart`. Sans incidence sur les conclusions de ce
    document.

12. **`internal/mcp/server.go:1152` et `internal/mcp/worktree.go:341`** exécutent
    `systemctl --user is-active --quiet lerd-watcher` sans build tag ni garde GOOS : la
    liveness du watcher est donc toujours fausse sur macOS. Constat de code, aucune vérification
    à l'exécution.

---

# F. Validation expérimentale sur machine réelle (2026-08-22)

> **Statut : observations directes.** Cette section rapporte un test conduit sur la machine
> de Florian, et non une lecture de source. Elle répond au premier point du §D.2, « que le
> montage `/etc/containers` produise des units Quadlet fonctionnelles au boot », désigné
> comme « le point à éprouver en premier ». Le test a été nettoyé intégralement.

## F.1. Environnement

macOS 26.6.2, arm64. **Podman 6.0.2** installé dans `/opt/podman` (mise à jour par Podman
Desktop pendant la session ; le relevé initial montrait une 5.8.3). Machine
`podman-machine-default`, provider **libkrun**, **rootful**, recréée par Podman Desktop lors
de la mise à jour, donc **créée avec Podman 6**. Invité : Fedora CoreOS 44.20260707.3.1.

## F.2. Le montage par défaut existe, et l'inspect ne le montre pas

`podman machine inspect` rapporte `Mounts: (aucun)`. **C'est trompeur** : l'inspect ne liste
que les volumes utilisateur. Dans la VM, `mount` donne :

```
9ddeaea5d41a791d2cc3bcc676b9645fee0e on /etc/containers type virtiofs (rw,relatime,context=system_u:object_r:nfs_t:s0)
```

Le contenu de `/etc/containers` dans la VM est **identique** à celui de
`~/.config/containers` sur l'hôte, fichier par fichier et taille par taille. Le fait établi
au §B.5 par lecture de source est donc **confirmé en réel sur Podman 6.0.2**.

Deux incertitudes du §E tombent au passage :

- **Contexte SELinux** : le montage porte `context=system_u:object_r:nfs_t:s0`, et cela
  n'empêche ni le generator de lire le fichier, ni le service de démarrer (§F.3, §F.5).
- **`podman machine ssh` et le rootful** : sur cette machine rootful, `podman machine ssh`
  ouvre directement une session **`uid=0(root)`**. La mention « Rootless only » de la page de
  manuel ne s'est pas traduite par un obstacle ici ; aucun `sudo` n'a été nécessaire.

Le binaire du generator est bien présent dans l'invité, à `/usr/libexec/podman/quadlet`.

## F.3. Un `.container` écrit sur macOS est lu par le generator de la VM

Fichier écrit côté hôte dans `~/.config/containers/systemd/spin-quadlet-probe.container`
(répertoire créé pour l'occasion), image `docker.io/library/alpine:latest`,
`Exec=sleep infinity`, `[Install] WantedBy=multi-user.target`.

Il apparaît immédiatement dans la VM sous `/etc/containers/systemd/`, et
`/usr/libexec/podman/quadlet -dryrun -v` le charge et produit l'unité attendue :

```
quadlet-generator[2650]: Loading source unit file /etc/containers/systemd/spin-quadlet-probe.container
---spin-quadlet-probe.service---
...
ExecStart=/usr/bin/podman run --name spin-quadlet-probe --replace --rm --cgroups=split --sdnotify=conmon -d docker.io/library/alpine:latest sleep infinity
```

**À chaud, la chaîne complète fonctionne** : `systemctl daemon-reload` génère l'unité
(état `generated`), `systemctl start` la démarre, `podman ps` montre le conteneur actif.
Aucune commande n'a eu à déposer le fichier dans la VM.

## F.4. Au boot à froid, le service ne démarre PAS

Après `podman machine stop` puis `podman machine start`, l'observation est la suivante :

| Observation                                               | Résultat                                   |
| --------------------------------------------------------- | ------------------------------------------ |
| Unité présente                                            | oui, état `generated`                      |
| Lien `multi-user.target.wants/spin-quadlet-probe.service` | présent                                    |
| `systemctl is-active`                                     | **`inactive`**                             |
| `systemctl is-failed`                                     | `inactive`, donc pas un échec de démarrage |
| Conteneur                                                 | aucun                                      |

**L'objection amont #22524 se matérialise.** La chronologie du journal de boot la montre
ligne à ligne :

```
20:32:13.218805  Queued start job for default target multi-user.target.
20:32:14.239973  etc-containers.mount: Directory /etc/containers to mount over is not empty, mounting anyway.
20:32:14.250919  Mounting etc-containers.mount - /etc/containers...
20:32:14.257979  Mounted etc-containers.mount - /etc/containers.
20:32:15.424237  Reached target multi-user.target - Multi-User System.
20:32:15.922174  Reload requested from client PID 1319 ('systemctl') (unit session-5.scope)...
20:32:16.035267  Reloading finished in 112 ms.
```

Les generators systemd s'exécutent **avant** la mise en file du job de `multi-user.target`,
donc avant `20:32:13.218`. Or `/etc/containers` n'est monté qu'à `20:32:14.257`, **une
seconde trop tard**. Au moment où le generator Quadlet tourne, le répertoire monté est vide :
il ne voit aucun `.container` et ne produit aucune unité.

L'unité et son lien, constatés après coup, proviennent du `daemon-reload` de `20:32:15.922`,
postérieur à `multi-user.target`. systemd ne démarre pas rétroactivement une unité ajoutée à
un target déjà atteint : d'où l'état final « générée, liée, jamais démarrée ».

Ceci confirme aussi l'ordonnancement relevé au §B.5 :
`systemctl show etc-containers.mount` donne `WantedBy=local-fs.target` et
`Before=umount.target local-fs.target`.

## F.5. La remédiation fonctionne, et elle est déjà dans le métier d'une app desktop

Depuis l'hôte, `systemctl daemon-reload` suivi de `systemctl start` place le service en
`active` et le conteneur en `Up`. La voie n'est donc **pas fermée** : ce qui ne fonctionne
pas est l'**autodémarrage au boot de la VM**, pas Quadlet.

La portée réelle de ce défaut dépend de la cible :

- **Serveur** : aucun impact. Quadlet y est natif, sans virtiofs, et les chemins de recherche
  sont sur le système de fichiers racine, monté bien avant les generators.
- **Dev local** : l'app est lancée par l'utilisateur. Un `daemon-reload` puis un `start`
  déclenchés au démarrage de l'app, ou après toute écriture de quadlet, couvrent le cas. Il
  faut simplement acter que **l'autodémarrage au boot de la VM ne peut pas être le mécanisme
  de reprise**, et que l'app doit piloter explicitement le cycle de vie.

## F.6. Ce que ce test ne dit pas

- Il porte sur **Podman 6.0.2**, pas 6.1.0, et sur le provider **libkrun** avec une machine
  **rootful**. Le comportement sous `applehv`, en rootless, ou sous WSL2, n'a pas été observé.
  Le mécanisme en cause étant l'ordonnancement des generators face à un montage
  `WantedBy=local-fs.target`, il n'y a pas de raison attendue qu'il diffère, mais ce n'est pas
  vérifié.
- Il ne teste **ni les endpoints REST `/v{version}/libpod/quadlets`** (§B.4), ni
  `podman machine ssh` comme canal de `daemon-reload` depuis l'app : la remédiation du §F.5 a
  été jouée à la main dans la VM.
- Le délai observé, une seconde entre les generators et le montage, est propre à cette
  machine. Rien ne garantit qu'il ne varie pas, et rien n'indique de course exploitable dans
  l'autre sens.
- Aucun test de charge, de projets multiples, ni de groupement de projet (§C.3).

## F.7. Traces de nettoyage

Service arrêté, conteneur supprimé, image `alpine` retirée de la VM, fichier
`.container` et répertoire `~/.config/containers/systemd` supprimés côté hôte,
`daemon-reload` final. `systemctl list-unit-files "spin-quadlet-probe*"` renvoie
`0 unit files listed` et `/etc/containers` est revenu à son contenu initial.
`podman-machine-default` a été laissée **démarrée**, comme elle l'était avant le test.

---

# G. Résolution du boot à froid : recette validée (2026-08-22)

> **Statut : observations directes, chaîne complète validée.** Le §F établissait que le
> service ne démarrait pas au boot à froid. Cette section rapporte la suite du test, jusqu'à
> une configuration qui fonctionne de bout en bout. Tout a été nettoyé.

## G.1. Ce qui ne résout PAS le problème

**L'API REST `libpod/quadlets` existe bien en 6.0.2**, contrairement à ce que la lecture du
seul tag v6.1.0 laissait supposer :

```
GET /v6.0.0/libpod/quadlets/json  ->  HTTP 200, []
```

Le socket interrogé est celui de `podman machine inspect --format
'{{.ConnectionInfo.PodmanSocket.Path}}'`. **Une app Rust parlant HTTP peut donc piloter
Quadlet sans attendre la PR #29088**, confirmant le §B.4.

Mais l'API ne règle pas le boot à froid. `podman quadlet install --application spin
/tmp/probe.container` dépose le fichier dans `/etc/containers/systemd/spin/probe.container`,
**c'est-à-dire dans le montage virtiofs**, donc exactement là où le generator ne le verra pas
assez tôt. Le fichier installé depuis la VM est d'ailleurs immédiatement visible sur l'hôte
dans `~/.config/containers/systemd/spin/` : le montage est bidirectionnel.

Bénéfice secondaire au passage : l'option `--application` **groupe les quadlets dans un
sous-répertoire nommé**, et `podman quadlet list` expose une colonne `APPLICATION`. C'est un
équivalent partiel du geste de groupe de compose, signalé comme manquant au §C.3.

**Un `daemon-reload` seul, même déclenché au bon moment, ne suffit pas non plus.** Un premier
trampoline ordonné `After=etc-containers.mount` et `Before=multi-user.target` s'est exécuté
exactement dans la fenêtre voulue, montage à `20:38:07.214`, reload à `20:38:07.412`, cible
atteinte à `20:38:08.266`, et le service est resté `inactive`. Raison : la transaction de
`multi-user.target` est déjà calculée, et un `daemon-reload` ne réinjecte pas de nouveaux
jobs dans une transaction en cours.

## G.2. La recette qui fonctionne

Un service oneshot dans la VM, ordonné **après** `multi-user.target`, qui recharge **puis
démarre explicitement** les unités issues de Quadlet :

```ini
[Unit]
Description=Reload and start Quadlet units once the host config mount is available
After=etc-containers.mount local-fs.target multi-user.target
Requires=etc-containers.mount

[Service]
Type=oneshot
RemainAfterExit=yes
ExecStart=/usr/bin/systemctl daemon-reload
ExecStart=/bin/bash -c "units=$(grep -l \"^SourcePath=/etc/containers/systemd\" /run/systemd/generator/*.service 2>/dev/null | xargs -r -n1 basename); [ -n \"$units\" ] && exec systemctl start --no-block $units || exit 0"

[Install]
WantedBy=multi-user.target
```

Déposé dans `/etc/systemd/system/` de la VM, qui est persistant sur Fedora CoreOS, et activé
par `systemctl enable`. Le filtre sur `SourcePath=/etc/containers/systemd` ne démarre que les
unités générées depuis les quadlets, sans toucher aux autres units produites par les
generators. Le `--no-block` évite tout risque d'interblocage avec la transaction en cours.

## G.3. Résultats mesurés

| Test                                                                                   | Résultat                                         |
| -------------------------------------------------------------------------------------- | ------------------------------------------------ |
| Boot à froid, quadlet installé via `podman quadlet install` dans la VM                 | `probe.service` **active**, conteneur `Up`       |
| Boot à froid, quadlet écrit **depuis macOS** dans `~/.config/containers/systemd/spin/` | `hostwritten.service` **active**, conteneur `Up` |
| Deux boots à froid consécutifs                                                         | reproductible, aucun échec                       |
| Publication de ports depuis macOS, `PublishPort=8080:80`                               | `HTTP 200`                                       |
| Publication de ports depuis macOS, `PublishPort=80:80`, port privilégié                | `HTTP 200`                                       |
| End-to-end : reboot VM puis `curl http://localhost/` sans aucune intervention          | **`HTTP 200` en 3 secondes**                     |

La chronologie du boot réussi montre le trampoline correctement séquencé : montage à
`20:39:05.266`, `multi-user.target` atteint à `20:39:06.451`, trampoline démarré à
`20:39:06.452`, reload à `20:39:06.459`, terminé à `20:39:06.622`.

## G.4. Ce que cela établit

**La voie de l'émetteur unique Quadlet est praticable en dev local sur macOS**, y compris
pour l'autodémarrage au redémarrage de la VM, au prix d'un service d'amorçage installé une
fois par machine. Le flux de l'app devient : écrire un `.container` dans
`~/.config/containers/systemd/<application>/` sur l'hôte, puis déclencher un reload, par
l'API REST, par `podman machine ssh`, ou en laissant le trampoline s'en charger au prochain
démarrage.

Le port **80** est joignable depuis macOS sans privilège côté hôte, ce qui couvre le cas
d'usage Caddy. La machine testée est **rootful**, ce qui est vraisemblablement ce qui le
permet ; le comportement en rootless n'a pas été observé.

## G.5. Limites de cette validation

- **Podman 6.0.2**, provider **libkrun**, machine **rootful**, Fedora CoreOS 44, sur macOS
  26.6.2 arm64. Ni `applehv`, ni rootless, ni WSL2 n'ont été testés.
- Le trampoline est une **pièce d'infrastructure à installer et maintenir par l'app** dans
  chaque machine Podman. Sa pose, sa mise à jour et son retrait n'ont pas été éprouvés comme
  cycle de vie, seulement comme configuration ponctuelle.
- Le filtre `grep -l "^SourcePath=/etc/containers/systemd"` n'a été éprouvé qu'avec trois
  quadlets simples de type `.container`. Le comportement avec `.pod`, `.network`, `.volume`,
  ou avec des dépendances entre unités, n'a pas été observé.
- Aucun test de montée en charge, de reprise après échec d'une unité, ni de conflit de ports.
- Le délai de 3 secondes entre le retour de `podman machine start` et le `HTTP 200` est propre
  à cette machine et à trois conteneurs légers.

## G.6. Traces de nettoyage

Services arrêtés, trampoline désactivé et supprimé de `/etc/systemd/system/`, répertoire
`/etc/containers/systemd/spin` supprimé, tous les conteneurs et toutes les images retirés de
la VM, `~/.config/containers/systemd` supprimé côté hôte, `daemon-reload` final. Vérifications
finales : `podman quadlet list` vide, 0 conteneur, 0 image, `0 unit files listed` pour le
trampoline, et `/etc/containers` revenu à ses quatre entrées d'origine.
`podman-machine-default` a été laissée démarrée, comme avant le test.

---

# H. Campagne de tests exhaustive (2026-08-22)

> **Statut : observations directes.** Cette section reprend un à un les points laissés
> non éprouvés au §G.5 et les traite. Tout a été nettoyé, y compris deux machines de test
> créées pour l'occasion.

## H.1. API REST Quadlet : cycle complet depuis macOS

**Le CLI distant est bien cassé en 6.0.2.** `podman quadlet list` et `podman quadlet install`
lancés depuis macOS renvoient tous deux `Error: not implemented for the remote Podman client`.
Le §B.4, établi par lecture du tag v6.1.0, est vérifié empiriquement sur 6.0.2.

**L'API REST, elle, couvre tout le cycle.** Le socket est celui de
`podman machine inspect --format '{{.ConnectionInfo.PodmanSocket.Path}}'`.

| Opération | Appel                                                   | Résultat                                                                                                     |
| --------- | ------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------ |
| Lister    | `GET /v6.0.0/libpod/quadlets/json`                      | `HTTP 200`, JSON avec `Name`, `UnitName`, `Path`, `Status`, `App`, `Pod`                                     |
| Installer | `POST /v6.0.0/libpod/quadlets` en `multipart/form-data` | `HTTP 200`, `{"InstalledQuadlets":{...},"QuadletErrors":{}}`                                                 |
| Remplacer | même appel avec `?replace=true`                         | `HTTP 200` ; sans le paramètre, `HTTP 400` « a Quadlet with name ... already exists, refusing to overwrite » |
| Supprimer | `DELETE /v6.0.0/libpod/quadlets/{name}`                 | `HTTP 200`, `{"Removed":["..."],"Errors":{}}`                                                                |

Détails de format utiles :

- Un `POST` sans corps renvoie `HTTP 400` « no files found in request ». Le corps attendu est
  du **multipart**, et **le nom du champ est indifférent** : `file`, `files`, `quadlet` et
  `upload` ont tous été acceptés, le serveur lisant l'ensemble des fichiers de la requête.
- Le paramètre `?reload-systemd=true` est accepté et **le reload est bien effectué** : l'unité
  passe à l'état `generated` sans autre commande.
- **L'API n'a pas d'endpoint de démarrage.** Après un install avec reload, le service est
  `generated` mais `inactive`. Le démarrage relève de systemd, donc d'un autre canal.

**`podman machine ssh` fonctionne comme canal de démarrage** : `podman machine ssh <machine>
'systemctl start <unit>'` place le service en `active` et le conteneur en `Up`. C'était le
second point non testé du §F.6.

## H.2. Les quatre types d'unités passent le boot à froid

Un jeu réaliste a été écrit depuis macOS : `spinnet.network`, `spindata.volume`, un
`web.container` déclarant `Network=`, `Volume=` et `PublishPort=`, et un `app.container`
ordonné par `After=web.service`. Quadlet génère bien quatre unités,
`spinnet-network.service`, `spindata-volume.service`, `web.service`, `app.service`.

Après redémarrage à froid de la VM, avec le trampoline du §G.2 : **les quatre sont `active`**,
le réseau `spin-network` et le volume `spin-data` sont créés, les deux conteneurs tournent, et
`curl http://localhost:8080/` depuis macOS renvoie `HTTP 200`. Les dépendances inter-unités
sont donc respectées, et le filtre du trampoline couvre les types autres que `.container`.

Le type **`.pod`** a été éprouvé séparément : un `proj.pod` publiant un port, avec deux
conteneurs le rejoignant par `Pod=`. Au boot à froid, le pod est `Running`, le conteneur
d'infrastructure `spin-proj-infra` est créé automatiquement, et le port du pod répond
`HTTP 200` depuis macOS.

## H.3. Une unité en échec n'entraîne pas les autres

Un `broken.container` pointant une image inexistante a été ajouté au jeu, puis boot à froid :

- `broken.service` : `failed`
- `web.service`, `app.service`, `spinnet-network.service` : `active`
- trampoline : `active`, non entraîné dans l'échec, grâce au `--no-block`
- `curl` depuis macOS : `HTTP 200`

L'isolation est donc effective dans les deux sens : l'unité fautive échoue seule, et le
trampoline ne se marque pas en échec pour autant.

## H.4. Cycle de vie du trampoline

| Geste                                                 | Résultat                                                                     |
| ----------------------------------------------------- | ---------------------------------------------------------------------------- |
| Pose répétée à l'identique                            | **idempotent** : un seul lien dans `multi-user.target.wants`, état `enabled` |
| Modification du contenu puis `daemon-reload`          | prise en compte immédiate, `systemctl show` reflète la nouvelle valeur       |
| `systemctl disable --now` puis suppression du fichier | **retrait propre** : `0 unit files listed`, aucun lien résiduel              |

## H.5. Rootless : validé, avec une condition

Une machine `spin-test-rootless` a été créée sans `--rootful`. Constats :

- `podman machine ssh` ouvre une session **`core`, uid `501`**, et non root. L'UID est aligné
  sur celui de l'hôte macOS, ce n'est pas le 1000 habituel.
- Le montage `/etc/containers` en virtiofs **est présent aussi en rootless**.
- **Le chemin de dépôt change** : les quadlets rootless doivent aller dans
  `/etc/containers/systemd/users/501/`, donc côté hôte dans
  `~/.config/containers/systemd/users/501/`. Le generator **user** les prend en compte.
- `[Install] WantedBy=` doit viser **`default.target`**, pas `multi-user.target`.
- Le linger de `core` est **déjà actif** (`loginctl show-user core -p Linger` renvoie `yes`).
- **`sudo` est NOPASSWD dans la VM.** L'incertitude du §D.2 sur l'accès root en rootless est
  levée : `sudo -n true` réussit.

**Le port privilégié échoue d'abord, exactement comme la décision #1 le prévoit.** Le message
est sans ambiguïté :

```
Error: rootlessport cannot expose privileged port 80, you can add
'net.ipv4.ip_unprivileged_port_start=80' to /etc/sysctl.conf (currently 1024),
or choose a larger port number (>= 1024): listen tcp 0.0.0.0:80: bind: permission denied
```

Après `echo "net.ipv4.ip_unprivileged_port_start=80" | sudo tee /etc/sysctl.d/99-spin-ports.conf`
puis `sysctl -p`, le service démarre et **les ports 80 et 8080 répondent `HTTP 200` depuis
macOS**. Le réglage **persiste au redémarrage** de la VM, vérifié après boot à froid.

Un trampoline **user** équivalent, `After=default.target`, filtrant sur
`SourcePath=/etc/containers/systemd/users` dans `/run/user/%U/systemd/generator/`, produit le
même résultat qu'en rootful : après boot à froid, trampoline `active`, service `active`,
`HTTP 200` sur le port 80.

## H.6. `applehv` : identique, mais plus lent à démarrer

Une machine `spin-test-applehv` a été créée avec `--provider applehv`, disponible en 6.0.2.

- Montage `/etc/containers` en virtiofs : **présent, identique à libkrun**.
- Session ssh : `core`, uid `501`, rootless.
- Boot à froid avec 13 unités, dont un pod : **toutes `active`, 0 échec, 12 conteneurs**,
  ports 80, 8080 et 8081 tous en `HTTP 200` depuis macOS.

**Écart mesuré** : entre le lancement de `podman machine start` et le premier `HTTP 200`,
**73 secondes sur applehv contre 13 secondes sur libkrun**, à charge identique. Mesure unique
sur un premier démarrage suivant l'init, donc indicative et non une moyenne.

## H.7. Les images x86_64 tournent sur les deux providers

Point contraire à l'inquiétude formulée à partir de la documentation. Sur **applehv comme sur
libkrun** :

```
podman run --rm --platform linux/amd64 docker.io/library/alpine:latest uname -m
-> x86_64
```

Aucune des deux machines n'a `/run/rosetta`, et `rosetta` n'est pas activé. En revanche
`qemu-x86_64` est **enregistré dans `/proc/sys/fs/binfmt_misc/`** sur les deux, l'émulation
passant donc par **qemu-user**.

Autrement dit, la limite « Rosetta supporté sur AppleHV(arm64) seulement » ne conditionne
**pas la faisabilité** d'exécuter des images amd64 sous libkrun, seulement le **moteur**
d'émulation, et donc la performance. Aucune mesure de performance n'a été faite.

## H.8. Montée en charge

Jeu de 13 unités sur une même machine : un pod à deux conteneurs, un web autonome, huit
conteneurs de charge, plus le réseau et le volume. Après boot à froid : **13 unités actives,
0 en échec, 12 conteneurs**, et le port du pod répond en `HTTP 200` **13 secondes** après le
lancement de `podman machine start`, boot de la VM compris.

## H.9. Deux faits transverses

- **Le répertoire de config de l'hôte est partagé par toutes les machines.** Les quadlets
  déposés dans `~/.config/containers/systemd` sont visibles à l'identique depuis
  `podman-machine-default`, `spin-test-rootless` et `spin-test-applehv`. Il n'y a **pas
  d'isolation par machine** à cet emplacement, ce qui est à prendre en compte si plusieurs
  machines coexistent.
- **`podman machine inspect` ne montre pas ce montage.** Il rapporte `Mounts: (aucun)` alors
  que `mount` dans la VM le montre. Seuls les volumes utilisateur sont listés.

## H.10. Ce qui reste hors de portée de cette campagne

- **WSL2 et Windows** : non testables, aucune machine Windows disponible. C'est le seul point
  du §G.5 qui reste entier.
- **Performance de l'émulation qemu** face à Rosetta : constatée fonctionnelle, jamais mesurée.
- Le chiffre de 73 s contre 13 s repose sur **une mesure unique par provider**.
- Aucun test de **reprise après crash de la VM** (arrêt brutal plutôt que `machine stop`), ni
  de mise à jour de Podman avec des quadlets en place.

## H.11. Traces de nettoyage

Machines `spin-test-rootless` et `spin-test-applehv` supprimées par `podman machine rm -f`.
Côté hôte, `~/.config/containers/systemd` et le répertoire `networks/` créé par le test ont
été supprimés ; `~/.config/containers` est revenu à ses **quatre entrées d'origine**. Dans
`podman-machine-default` : 0 conteneur, 0 image, 0 volume, le seul réseau restant est `podman`,
`podman quadlet list` est vide, aucun trampoline. `~/.local/share/containers/podman/machine`
occupe **3.9 G**, soit la valeur relevée avant la campagne. `podman-machine-default` est la
seule machine restante et a été laissée **démarrée**, comme au départ.
