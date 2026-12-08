# Mode conteneur sous Ubuntu 26.04, serveur et poste de bureau

Banc de [#194](https://github.com/fouteox/fadogen-app/issues/194), le 2026-11-16 de 00:36 à 01:52 UTC, sur l'arbre du commit `5a43c140`, dans un worktree jetable. Il prolonge [le banc du code sous Linux](container-mode-linux-code-bench.md), qui n'avait joué que Debian 13 et Fedora 42 faute d'image Tart d'Ubuntu 26.04, et en reprend le pilote et les gestes. Chaque mesure porte sa commande et sa sortie brute. Les journaux sont versés dans [`ubuntu-2604-bench-runs/`](ubuntu-2604-bench-runs/), tels que le banc les a écrits, et le texte les nomme.

- Hôte : macOS 27.2.1, build `26B131`, Tart 2.41.1, réseau partagé par défaut.
- Outils ajoutés sur le Mac : `xorriso` 1.5.8 par `brew install xorriso`, que le script d'image exige. `vncdotool` dans un environnement Python jetable, pour lire l'écran de l'installeur.
- Deux images de base gardées, construites par le nouveau script `scripts/testing/build-ubuntu-tart-image.sh` :

| VM                                | ISO                                    | Taille sur disque | Construction                                   |
| --------------------------------- | -------------------------------------- | ----------------- | ---------------------------------------------- |
| `fadogen-ubuntu2604-server-base`  | `ubuntu-26.04.1-live-server-arm64.iso` | 5,8 Gio           | 3 min 46, install 210 s                        |
| `fadogen-ubuntu2604-desktop-base` | `ubuntu-26.04.1-desktop-arm64.iso`     | 9,6 Gio           | 9 min 12 avec le téléchargement, install 496 s |

- Deux VM jetables, une à la fois, 4 vCPU, 12 Gio, 40 Go : `fadogen-bench192-ubuntu-812680` et `fadogen-bench192-ubuntu-desktop-240c96`, supprimées par le pilote. `tart list` ne porte plus que les deux images de base et les images Cirrus déjà présentes.
- Cache des ISO : `~/Library/Caches/fadogen-bench/`, 6,7 Gio par `du -sh`, ISO server 2,9 Gio et desktop 3,9 Gio, plus le `.deb` de l'agent. `rm -rf ~/Library/Caches/fadogen-bench` rend la place, le script retéléchargeant et revérifiant au besoin.

## Tableau des mesures

| Mesure                                                         | Ubuntu 26.04 server                           | Ubuntu 26.04 desktop                          |
| -------------------------------------------------------------- | --------------------------------------------- | --------------------------------------------- |
| 1. Versions                                                    | passée                                        | passée                                        |
| 2. AppArmor : montage au même chemin                           | passée                                        | passée                                        |
| 2. AppArmor : pasta avec `--map-host-loopback`                 | passée, pasta confiné en enforce              | passée, pasta confiné en enforce              |
| 2. AppArmor : refus sur podman, crun, conmon, passt, pasta     | aucun                                         | aucun                                         |
| 3. `network-online.target` après un boot ordinaire             | active, tirée par `open-iscsi.service`        | active, tirée par `cups-browsed.service`      |
| 3. Sans son tireur : avertissement et correctif                | passée, attente de 89 s puis correctif prouvé | passée, attente de 89 s puis correctif prouvé |
| 3. Avec cloud-init coupé                                       | sans objet : l'installeur le coupe déjà       | sans objet : l'installeur le coupe déjà       |
| 4. `set-self-linger` sous la règle par défaut                  | permis, `implicit any: yes`                   | permis, `implicit any: yes`                   |
| 4. Règle durcie : `loginctl enable-linger` et `linger_warning` | passée                                        | passée                                        |
| Suite entière du crate                                         | `1656 passed; 0 failed; 37 ignored`           | `1656 passed; 0 failed; 37 ignored`           |
| Pilote `make test-linux-bench` complet                         | vert                                          | vert                                          |
| 5. x86_64                                                      | passed on 2026-12-08, hosted runner           | passed on 2026-12-08, hosted runner           |
| Interface, événements rendus, tray                             | non jouée, aucun build Tauri                  | non jouée                                     |

x86_64, and the network-online measure on Debian 13 and Fedora 45 desktops, were added on 2026-12-08 on GitHub-hosted runners: see [section 5](#5-x86_64-and-the-debian-and-fedora-desktops).

Un défaut du code est apparu hors des mesures demandées, décrit à part : [le Caddy orphelin](#défaut-un-caddy-orphelin-rend-la-passe-de-lancement-en-échec).

## Commandes du banc

```sh
bash scripts/testing/build-ubuntu-tart-image.sh server fadogen-ubuntu2604-server-base
bash scripts/testing/build-ubuntu-tart-image.sh desktop fadogen-ubuntu2604-desktop-base
FADOGEN_LINUX_BENCH_HOLD=$PWD/bench-194-results/HOLD-server make test-linux-bench LINUX_BENCH_DISTRO=ubuntu LINUX_BENCH_LOGS=$PWD/bench-194-results/bench-ubuntu-server
FADOGEN_LINUX_BENCH_HOLD=$PWD/bench-194-results/HOLD-desktop make test-linux-bench LINUX_BENCH_DISTRO=ubuntu-desktop LINUX_BENCH_LOGS=$PWD/bench-194-results/bench-ubuntu-desktop
```

Journaux du pilote : `driver-ubuntu-server.txt`, `driver-ubuntu-desktop.txt`, et `bench-ubuntu-*/{bench,packages,tart-run}.txt`. Les mesures à la main ont été jouées en SSH sur la VM retenue par `FADOGEN_LINUX_BENCH_HOLD`, par un script de banc non versé dont chaque commande est recopiée ici avec sa sortie. Ce que `netonline` lit passe par `tart exec`, l'agent invité, qui n'ouvre aucune session logind.

## Durées des gestes

Mêmes gestes que la note du banc du code, Debian 13 et Fedora 42 recopiés de son tableau du 2026-09-18, sur un autre commit.

| Geste                              | Ubuntu server | Ubuntu desktop | Debian 13 | Fedora 42 |
| ---------------------------------- | ------------- | -------------- | --------- | --------- |
| Entrée, MariaDB 12 et Redis 8      | 32,5 s        | 28,8 s         | 28,6 s    | 33,3 s    |
| Retour au natif                    | 9,0 s         | 8,7 s          | 7,8 s     | 9,0 s     |
| Entrée, MySQL 9 et Valkey 9        | 34,9 s        | 35,2 s         | 35,8 s    | 38,8 s    |
| Retour au natif                    | 11,8 s        | 10,5 s         | 9,9 s     | 11,0 s    |
| Entrée, PostgreSQL 18 et Redis 8   | 20,7 s        | 21,1 s         | 17,9 s    | 25,7 s    |
| Retour au natif                    | 8,3 s         | 7,1 s          | 8,4 s     | 10,9 s    |
| Réentrée de MariaDB 12             | 15,4 s        | 15,4 s         | 16,0 s    | 16,4 s    |
| Sonde d'écriture                   | 206 ms        | 220 ms         |           |           |
| Passe de lancement après le reboot | 613 ms        | 622 ms         | 115 ms    | 111 ms    |

Natifs installés par l'app sur le serveur : PHP 8.4 en 4,0 s, MariaDB 12 en 11,6 s, Redis 8 en 1,0 s, MySQL 9 en 14,7 s, Valkey 9 en 0,6 s, PostgreSQL 18 en 4,1 s. Sur le poste : 3,9 s, 9,6 s, 0,9 s, 14,2 s, 0,6 s, 3,4 s. La passe de lancement prend 0,6 s là où la note relevait 0,1 s : autre commit, elle relit désormais plus de choses, et rien ici ne l'attribue à Ubuntu.

Les deux retours de MySQL et PostgreSQL journalisent la reprise d'un PHP-FPM orphelin par le correctif de #209, sans erreur :

```
[bench] log WARN [PHP-FPM 8.4] Port 9084 occupied by orphan PHP process (PID 42092), killing its master (PID 42089) (attempt 1)...
[bench] return in 8.289047826s: Ok(())
```

## Suite entière du crate

Étape `the whole suite of the crate` du pilote, `cargo test --locked --lib` sur la VM :

```
# server
test result: ok. 1656 passed; 0 failed; 37 ignored; 0 measured; 0 filtered out; finished in 61.64s
# desktop
test result: ok. 1656 passed; 0 failed; 37 ignored; 0 measured; 0 filtered out; finished in 62.33s
```

Le Moteur est détecté disponible sur les deux :

```
[bench] detect PodmanStatus { installed: true, version: Some("5.7.0"), minimum_version: "5.4", platform_supported: true, probe_error: None, wsl_command: None, unavailable_reason: None }
```

## 1. Versions, passée

`measure.sh … versions`, journaux `server-versions-apparmor.txt` et `desktop-versions-apparmor.txt`, identiques sur les deux :

```
$ cat /etc/os-release
PRETTY_NAME="Ubuntu 26.04.1 LTS"
VERSION="26.04.1 LTS (Resolute Raccoon)"
$ uname -r; uname -m
7.0.0-43-generic
aarch64
$ podman --version
podman version 5.7.0
$ dpkg-query -W -f='${Package} ${Version}\n' podman netavark aardvark-dns passt crun conmon systemd polkitd apparmor uidmap dbus-user-session
aardvark-dns 1.16.0-3
apparmor 5.0.2-0ubuntu1~26.04.1
conmon 2.1.13+ds1-2
crun 1.21-1ubuntu3
dbus-user-session 1.16.2-2ubuntu4
netavark 1.16.1-3.1
passt 0.0~git20260120.386b5f5-1
podman 5.7.0+ds2-3build1
polkitd 127-2ubuntu1.1
systemd 259.9-0ubuntu0.1
uidmap 1:4.17.4-2ubuntu3
```

`passt`, `uidmap` et `dbus-user-session` existent sous ces noms sur 26.04, comme `libappindicator3-dev` à côté de `libayatana-appindicator3-dev`, lu par `apt-cache policy` sur un clone jetable avant le banc :

```
libappindicator3-dev:      Candidate: 12.10.1+20.10.20200706.1-0ubuntu7
libayatana-appindicator3-dev: Candidate: 0.5.94-1build1
podman:                    Candidate: 5.7.0+ds2-3build1
passt:                     Candidate: 0.0~git20260120.386b5f5-1
```

La liste de paquets de Debian passe telle quelle, `packages.txt` sans erreur. Le poste de bureau installe `ubuntu-desktop-minimal 1.570.3`, la sélection par défaut de l'ISO.

## 2. AppArmor, passée

### Profils

`sudo aa-status`, serveur, extrait :

```
apparmor module is loaded.
181 profiles are loaded.
105 profiles are in enforce mode.
   passt
   pasta
74 profiles are in unconfined mode.
   buildah
   crun
   podman
   runc
4 processes are in enforce mode.
   /usr/bin/pasta (1271) pasta
9 processes are unconfined but have a profile defined.
   /catatonit (1277) crun
   /usr/local/bin/redis-server (1312) crun
   /usr/sbin/mariadbd (1340) crun
   /usr/local/bin/frankenphp (1357) crun
   /usr/bin/catatonit (1207) podman
   /usr/bin/conmon (1275) podman
```

Le poste charge 230 profils, 152 en enforce, avec `passt` et `pasta` en enforce et `crun`, `podman` en unconfined de même. Les profils `podman` et `crun` sont des profils `unconfined` qui n'existent que pour accorder les espaces de noms utilisateur malgré la restriction d'Ubuntu, active :

```
$ sysctl kernel.apparmor_restrict_unprivileged_userns kernel.unprivileged_userns_clone
kernel.apparmor_restrict_unprivileged_userns = 1
kernel.unprivileged_userns_clone = 1
```

Pasta, lui, tourne bien confiné par le profil `pasta` en enforce, et passe quand même.

### Les étapes qui le prouvent

Montage du projet au même chemin, en écriture, par le membre PHP en `--user 0:0` et `:z`, étapes `php member` et `write from the pod` du pilote, sur les deux :

```
== php member
--user 0:0 -v /home/admin/Sites/benchmaria:/home/admin/Sites/benchmaria:z -- --pod fadogen-benchmaria
uid=0(root) gid=0(root) groups=0(root)
== write from the pod
{"bytes":3,"file":"\/home\/admin\/Sites\/benchmaria\/storage\/app\/bench-pod.txt"}
-rw-r--r-- 1 1000 1000 3 Nov 16 01:09 /home/admin/Sites/benchmaria/storage/app/bench-pod.txt
[bench] probe in 206.108441ms: Ok(())
[bench] probe of a tree the user does not own: Err(WriteProbeFailed { path: "/srv/fadogen-bench-foreign", detail: "tee: /srv/fadogen-bench-foreign/.fadogen-write-probe-fadogen-write-probe-1794791468850231333-1: Permission denied" })
```

Pasta avec `--map-host-loopback`, étapes `pasta` et `shared services and proxy` : le pod lit les natifs, Typesense et Mailpit de l'hôte par `169.254.1.3`, et les entrées copient les bases natives par la même passerelle.

```
== pasta
44095 /usr/bin/pasta --config-net --map-host-loopback 169.254.1.3 -t 127.0.0.1/20000-20000:8080-8080 --dns-forward 169.254.1.1 -u none -T none -U none --no-map-gw --quiet --netns /run/user/1000/netns/netns-64dc9439-…
== typesense from the member
{"ok":true}
== mailpit ui from the member
200
== mail through Laravel
{"sent":true,"host":"169.254.1.3"}
{"total":1,"first":{"Subject":"Fadogen bench","To":"bench@example.com"}}
{"rows":["native-1","native-2","pod"],"cache":"seeded-natively","pod_cache":"written-by-pod","user":"0"}
```

### Refus, pendant et après le banc

Le journal est persistant. `journalctl -k` implique `-b` et ne lit que le boot courant : c'est ce que l'étape du pilote faisait au banc server, qui rendait `AppArmor DENIED: 0`, corrigée depuis pour lire le transport noyau de tous les boots. Compte à la main sur le serveur, les deux boots du banc, `server-apparmor-allboots.txt` :

```
$ sudo journalctl _TRANSPORT=kernel --no-pager | grep "apparmor=\"DENIED\"" | grep -o "profile=\"[^\"]*\"" | sort | uniq -c
      5 profile="fusermount3"
      1 profile="ubuntu_pro_esm_cache_systemd_detect_virt"
     45 profile="who"
AppArmor DENIED, every boot: 51
$ sudo dmesg | grep -ci denied        # boot courant, après le reboot du banc
0
```

Étape corrigée du pilote, poste de bureau :

```
== AppArmor denials
     28 profile="fusermount3"
      2 profile="snap-update-ns.snapd-desktop-integration"
      1 profile="ubuntu_pro_esm_cache_systemd_detect_virt"
      6 profile="unprivileged_userns"
      2 profile="/usr/lib/snapd/snap-confine"
AppArmor DENIED, every boot: 41
```

Aucun refus ne porte sur `podman`, `crun`, `conmon`, `passt` ni `pasta`. Lecture des autres, `server-fusermount.txt` et `desktop-apparmor-detail.txt` :

- `who` : `open` de `/etc/nsswitch.conf` et `/etc/passwd`, le motd d'Ubuntu à chaque connexion SSH. Le compte monte avec mes propres connexions, 39 puis 45.
- `fusermount3` : `capable … capname="dac_override"`, au moment de l'arrêt du conteneur infra d'un pod, à chaque retour au natif. Sur le poste, aussi au boot, hors de tout pod. Sans effet mesurable : les arrêts et les retours rendent `Ok(())`.

```
Nov 16 01:09:30 … podman[40037]: … container died d12406940fd6… (image=, name=fadogen-benchmaria-infra, …
Nov 16 01:09:30 … kernel: audit: … apparmor="DENIED" operation="capable" class="cap" profile="fusermount3" pid=40116 comm="fusermount3" capability=1  capname="dac_override"
Nov 16 01:09:30 … podman[40037]: … container cleanup d12406940fd6… (image=, name=fadogen-benchmaria-infra, …
```

- `unprivileged_userns`, poste seul : `comm="(ubuntu-insigh)"` et `systemd-detect-`, le service `ubuntu-insights` du bureau.
- `snap-confine`, `snap-update-ns.snapd-desktop-integration`, `ubuntu_pro_esm_cache_systemd_detect_virt` : snap du greeter GDM et Ubuntu Pro.

## 3. `network-online.target` après un boot ordinaire

Lu par l'agent invité, sans session ouverte, après `sudo systemctl reboot` et 120 s d'attente. La seule session listée est le gestionnaire du linger, et sur le poste le greeter GDM.

### Serveur, active, tirée par `open-iscsi.service`

`server-netonline-cloudinit-on.txt` et `server-netonline-puller.txt` :

```
$ loginctl list-sessions --no-legend
1 1000 admin - 1065 manager - no -
$ systemctl is-active network-online.target
active
$ systemctl list-dependencies --reverse network-online.target
network-online.target
○ ├─fwupd-refresh.service
○ ├─iscsid.service
○ └─open-iscsi.service
NetworkManager-wait-online.service: LoadState=not-found
systemd-networkd-wait-online.service: LoadState=loaded ActiveState=active UnitFileState=enabled Result=success
$ systemd-analyze blame | grep wait-online
  37ms systemd-networkd-wait-online.service
podman-user-wait-network-online.service: Result=success, ExecMainStartTimestamp=01:13:01, ExecMainExitTimestamp=01:13:01
fadogen-benchmaria-pod.service: ActiveEnterTimestamp=Mon 2026-11-16 01:13:01 UTC
[bench] launch pass in 625.83884ms: None
[bench] network_online_warning=None
```

Le tireur est `open-iscsi.service`, activée sous `sysinit.target`. Sa condition échoue et elle ne démarre pas, mais son `Wants=` est quand même mis en file :

```
open-iscsi.service: Wants=remote-fs-pre.target network-online.target WantedBy=sysinit.target ActiveState=inactive UnitFileState=enabled ConditionResult=no
Nov 16 01:13:01 … systemd[1]: Reached target network-online.target - Network is Online.
Nov 16 01:13:01 … systemd[1]: open-iscsi.service - Login to default iSCSI targets skipped, no trigger condition checks were met.
```

### Cloud-init, déjà coupé par l'installeur

La consigne demandait de refaire la mesure avec cloud-init coupé si cloud-init tirait la cible. Il ne la tire pas : l'installeur d'Ubuntu le coupe lui-même après le premier boot, par un `write_files` différé de `99-installer.cfg`, sur le serveur comme sur le poste. Les unités `cloud-config` et `cloud-final` restent `inactive`, `ConditionResult=no`.

```
$ cat /etc/cloud/cloud-init.disabled
Disabled by Ubuntu live installer after first boot.
To re-enable cloud-init on this image run:
  sudo cloud-init clean --machine-id
```

À la place, la mesure a été refaite sans le vrai tireur, `sudo systemctl disable open-iscsi.service`, le cas d'un serveur où rien ne tire la cible. `server-netonline-iscsi-off.txt` :

```
$ systemctl is-active network-online.target
inactive
$ systemctl list-dependencies --reverse network-online.target
○ ├─fwupd-refresh.service
○ └─iscsid.service
podman-user-wait-network-online.service: ActiveState=failed Result=timeout ExecMainStartTimestamp=01:15:54 ExecMainExitTimestamp=01:17:23
fadogen-benchmaria-pod.service: ActiveEnterTimestamp=Mon 2026-11-16 01:17:23 UTC
[bench] launch pass in 585.073039ms: None
[bench] network_online_warning=Some(NetworkOnlineInactive { command: "sudo mkdir -p /etc/systemd/system/user@1000.service.d\nprintf '[Unit]\\nWants=network-online.target\\nAfter=network-online.target\\n' | sudo tee /etc/systemd/system/user@1000.service.d/fadogen-network.conf >/dev/null\nsudo systemctl daemon-reload\nsudo systemctl start network-online.target", state: "inactive" })
```

Le pod attend 89 s. La commande de l'avertissement collée telle quelle, puis un reboot, `server-netonline-fix.txt` :

```
rc=0
active
$ systemctl show -p WantedBy network-online.target
WantedBy=user@1000.service fwupd-refresh.service iscsid.service
podman-user-wait-network-online.service: Result=success, départ et fin à 01:18:14
fadogen-benchmaria-pod.service: ActiveEnterTimestamp=Mon 2026-11-16 01:18:14 UTC
  10ms systemd-networkd-wait-online.service
[bench] network_online_warning=None
```

### Poste de bureau, active, tirée par `cups-browsed.service`

`desktop-netonline.txt` :

```
$ loginctl list-sessions --no-legend
 1  1000 admin       -     1133 manager       -    no -
 2 60578 gdm-greeter -     1799 manager-early -    no -
c1 60578 gdm-greeter seat0 1791 greeter       tty1 no -
$ systemctl is-active network-online.target
active
$ systemctl list-dependencies --reverse network-online.target
○ ├─cloud-config.service
○ ├─cloud-final.service
● ├─cups-browsed.service
○ ├─fwupd-refresh.service
○ └─whoopsie.service
NetworkManager-wait-online.service: LoadState=loaded ActiveState=active UnitFileState=enabled Result=success
systemd-networkd-wait-online.service: LoadState=loaded ActiveState=inactive UnitFileState=disabled
  209ms NetworkManager-wait-online.service
podman-user-wait-network-online.service: Result=success, ExecMainStartTimestamp=01:44:30, ExecMainExitTimestamp=01:44:31
[bench] launch pass in 614.555078ms: None
[bench] network_online_warning=None
```

Seule `cups-browsed.service` est activée et démarrée, sous `multi-user.target`. `whoopsie.service` est `static` et `ConditionResult=no`, `fwupd-refresh` de même.

```
cups-browsed.service: WantedBy=multi-user.target ActiveState=active UnitFileState=enabled ConditionResult=yes
whoopsie.service: WantedBy= ActiveState=inactive UnitFileState=static ConditionResult=no
```

Sans elle, `sudo systemctl disable cups-browsed.service whoopsie.service`, le cas d'un poste sans impression réseau, `desktop-netonline-cups-off.txt` :

```
$ systemctl is-active network-online.target
inactive
NetworkManager-wait-online.service: LoadState=loaded ActiveState=inactive UnitFileState=enabled
podman-user-wait-network-online.service: ActiveState=failed Result=timeout ExecMainStartTimestamp=01:46:53 ExecMainExitTimestamp=01:48:22
fadogen-benchmaria-pod.service: ActiveEnterTimestamp=Mon 2026-11-16 01:48:22 UTC
[bench] network_online_warning=Some(NetworkOnlineInactive { command: "sudo mkdir -p /etc/systemd/system/user@1000.service.d\n…", state: "inactive" })
```

`NetworkManager-wait-online.service` est activée mais rien ne la tire sans la cible. La commande collée, puis un reboot, `desktop-netonline-fix.txt` :

```
WantedBy=fwupd-refresh.service cloud-config.service cloud-final.service whoopsie.service user@1000.service
podman-user-wait-network-online.service: Result=success, départ et fin à 01:49:15
fadogen-benchmaria-pod.service: ActiveEnterTimestamp=Mon 2026-11-16 01:49:16 UTC
  243ms NetworkManager-wait-online.service
[bench] network_online_warning=None
```

Ce qui tranche la question de #194 pour Ubuntu 26.04 : sur une installation par défaut, la cible est active, par `open-iscsi` sur le serveur et par `cups-browsed` sur le poste, jamais par cloud-init. Le correctif que l'app propose tient sous systemd-networkd comme sous NetworkManager.

## 4. Linger et polkit, passée

`server-linger.txt`, `server-linger-restore.txt`, `desktop-linger.txt`, mêmes sorties sur les deux.

```
$ pkaction --verbose --action-id org.freedesktop.login1.set-self-linger
org.freedesktop.login1.set-self-linger:
  description:       Allow non-logged-in user to run programs
  message:           Explicit request is required to run programs as a non-logged-in user.
  vendor:            The systemd Project
  implicit any:      yes
  implicit inactive: yes
  implicit active:   yes
```

Aucune règle ne touche au linger. `/etc/polkit-1/rules.d` est vide, lu par `sudo ls -la` sur le poste, `admin` ne pouvant pas l'ouvrir sans `sudo`, et `/usr/share/polkit-1/rules.d` porte `10-systemd-logind-root-ignore-inhibitors.rules`, `49-ubuntu-admin.rules`, `50-default.rules`, `empower.rules`, `org.freedesktop.bolt.rules`, `org.freedesktop.fwupd.rules`, `org.freedesktop.packagekit.rules`, `systemd-networkd.rules`. `sudo grep -l -i linger` ne rend rien.

Linger retiré, règle durcie posée, polkit redémarré, puis `admin` en SSH, sans `sudo` :

```
$ sudo loginctl disable-linger admin; loginctl show-user admin -p Linger; ls /var/lib/systemd/linger/
Linger=no
$ cat /etc/polkit-1/rules.d/10-fadogen-bench-deny-linger.rules
polkit.addRule(function(action, subject) {
  if (action.id == "org.freedesktop.login1.set-self-linger" && subject.user == "admin") {
    return polkit.Result.NO;
  }
});
$ loginctl enable-linger; echo "exit=$?"
Could not enable linger: Access denied
exit=1
$ loginctl enable-linger admin; echo "exit=$?"
Could not enable linger: Access denied
exit=1
```

La passe de lancement, `linux_bench_replays_the_launch_pass`, qui appelle `refresh_linger_warning` donc `linger::ensure` :

```
[bench] log WARN [Linger] Linger of admin not known to be on: Could not enable linger: Access denied
[bench] launch pass in 599.799142ms: None
[bench] linger_warning=Some(LingerDisabled { command: "sudo loginctl enable-linger 'admin'", stderr: "Could not enable linger: Access denied" })
Linger=no
```

Le poste rend la même ligne, en 621 ms. La règle retirée, le linger de nouveau coupé, la passe le rallume elle-même :

```
Linger=no
[bench] launch pass in 581.77508ms: None
[bench] linger_warning=None
Linger=yes
```

Le refus ne refuse rien d'autre, la passe rend `None`, et l'avertissement porte la commande à coller et le stderr exact de logind.

## 5. x86_64, and the Debian and Fedora desktops

Added on 2026-12-08, on GitHub-hosted x64 runners, where the VM benches workflow runs the bench on disposable Incus VMs. The logs of both runs are in [`ubuntu-2604-bench-runs/hosted-2026-12-08/`](ubuntu-2604-bench-runs/hosted-2026-12-08/).

### x86_64, passed

Run [48041429485](https://github.com/fouteox/fadogen-app/actions/runs/48041429485), the `linux-code` jobs on `main` at `64f5357`, dispatched by:

```sh
gh api -X POST repos/fouteox/fadogen-app/actions/workflows/vm-benches.yml/dispatches -f ref=main -f 'inputs[bench]=linux-code'
```

Each job runs `make test-linux-bench LINUX_BENCH_DISTRO=<distro>` on an x86_64 VM of the `images:` remote, the driver of the Tart runs above, and each exits 0. `x86_64-bench-<distro>.txt` holds what the driver wrote.

| Measure                                    | Debian 13                           | Fedora 45      | Ubuntu 26.04 server | Ubuntu 26.04 desktop |
| ------------------------------------------ | ----------------------------------- | -------------- | ------------------- | -------------------- |
| Podman                                     | 5.4.2                               | 6.2.1          | 5.7.0               | 5.7.0                |
| Suite of the crate                         | `1720 passed; 0 failed; 32 ignored` | same           | same                | same                 |
| First entry, MariaDB 12 and Redis 8        | 27.2 s                              | 35.0 s         | 29.3 s              | 29.5 s               |
| `network-online.target` during the reads   | active                              | active         | active              | active               |
| Denials of the security module, every boot | not read                            | `AVC today: 0` | 4                   | 29                   |

The pod of each project starts on the images the catalogue pins, PHP `8.4.28-frankenphp-v5.2.4` for the 8.4 projects, mounts the tree at the same path and reaches the host through pasta, Ubuntu server here:

```
== php member
--user 0:0 -v /home/admin/Sites/benchmaria:/home/admin/Sites/benchmaria:z -- --pod fadogen-benchmaria
uid=0(root) gid=0(root) groups=0(root)
== pasta
35824 /usr/bin/pasta --config-net --map-host-loopback 169.254.1.3 -t 127.0.0.1/20000-20000:8080-8080 --dns-forward 169.254.1.1 -u none -T none -U none --no-map-gw --quiet --netns /run/user/1001/netns/…
== write from the pod
{"bytes":3,"file":"\/home\/admin\/Sites\/benchmaria\/storage\/app\/bench-pod.txt"}
-rw-r--r-- 1 1001 1002 3 Dec  8 10:46 /home/admin/Sites/benchmaria/storage/app/bench-pod.txt
{"rows":["native-1","native-2"],"cache":"seeded-natively","pod_cache":null,"user":"0","php":"8.4.28","remote_addr":"10.164.11.87","opcache_validate_timestamps":"1"}
```

The AppArmor step counted denials by profile only: 4 under `unconfined` on the server, and on the desktop 21 under `fusermount3`, 6 under `unprivileged_userns` and 2 under `/usr/sbin/cupsd`, the programs the Tart desktop showed. None is under the profile of a runtime program, but `unconfined` names no program. Since this run, `scripts/testing/linux-code-bench/apparmor-denials.sh` lists each denial by profile, operation and command, and fails the bench when one names `podman`, `crun`, `conmon`, `passt` or `pasta` by its profile or its command. Its first run, the VM benches of [#476](https://github.com/fouteox/fadogen-app/pull/476), run [48045604130](https://github.com/fouteox/fadogen-app/actions/runs/48045604130), names them:

```
# server
      4 profile="unconfined" operation="change_onexec" comm="(python3)"
AppArmor DENIED, every boot: 4
AppArmor DENIED, container runtime: 0
# desktop
     20 profile="fusermount3" operation="capable" comm="fusermount3"
      1 profile="fusermount3" operation="mount" comm="fusermount3"
      4 profile="unprivileged_userns" operation="capable" comm="(ubuntu-insigh)"
      2 profile="unprivileged_userns" operation="getattr" comm="systemd-detect-"
      1 profile="/usr/sbin/cupsd" operation="capable" comm="cupsd"
      1 profile="/usr/sbin/cupsd" operation="open" comm="cupsd"
AppArmor DENIED, every boot: 29
AppArmor DENIED, container runtime: 0
```

On the server, the four are a profile change refused at the exec of a Python service: `(python3)` is the name systemd gives the process it forks, until the exec. The desktop shows the programs of the Tart desktop, `cupsd` aside. No denial touches the runtime on either.

### Debian and Fedora desktops, `network-online.target` active

Linux Containers publishes a desktop image for Ubuntu alone: its index, `https://images.linuxcontainers.org/streams/v1/images.json`, read on 2026-12-08, lists `desktop` variants under `ubuntu:` only. The Debian and Fedora desktops are therefore their own package sets installed on the cloud image:

- Debian 13: `tasksel install standard desktop gnome-desktop`, the three tasks a default install from the ISO selects with GNOME.
- Fedora 45: `dnf -y install @workstation-product-environment`, the environment the Workstation ISO installs.

On each, cloud-init is turned off by `/etc/cloud/cloud-init.disabled`, as the Ubuntu installer does, and `graphical.target` is the default. After a reboot and `systemctl is-system-running --wait`, the probe reads through the guest agent, no session open, the GDM greeter running. A start job that ran in this boot, even one whose condition then failed, has queued its `Wants=`: a unit that wants the target and was active or had its condition checked is a puller. Every puller is then masked and the VM rebooted. The Incus image of the Ubuntu desktop runs the same probe, as a check of the method against the install from the ISO measured above.

Run [48042013297](https://github.com/fouteox/fadogen-app/actions/runs/48042013297), the probe in `desktop-probe.sh.txt`, its output in `desktop-probe-<distro>.txt`:

| Measure                                  | Debian 13, GNOME                        | Fedora 45, Workstation | Ubuntu 26.04 desktop, Incus image          |
| ---------------------------------------- | --------------------------------------- | ---------------------- | ------------------------------------------ |
| `network-online.target` after a boot     | active                                  | active                 | active                                     |
| Pulled at boot by                        | `cups-browsed.service`, `exim4.service` | `dnf-makecache.timer`  | `cups-browsed.service`, `whoopsie.service` |
| Every puller masked                      | inactive                                | inactive               | inactive                                   |
| `org.freedesktop.login1.set-self-linger` | `implicit any: yes`, no rule names it   | same                   | same                                       |

The Ubuntu image finds `cups-browsed`, the puller of the install from the ISO: the method agrees with it.

Debian:

```
WantedBy packagekit.service active/running enabled=static condition=yes checked=Tue 2026-12-08 10:46:05 UTC entered=Tue 2026-12-08 10:46:06 UTC
WantedBy exim4.service active/running enabled=enabled condition=yes checked=Tue 2026-12-08 10:46:01 UTC entered=Tue 2026-12-08 10:46:02 UTC
WantedBy cups-browsed.service active/running enabled=enabled condition=yes checked=Tue 2026-12-08 10:46:01 UTC entered=Tue 2026-12-08 10:46:01 UTC
== with every active puller masked
ActiveState=inactive
```

`exim4` comes with the standard task and `cups-browsed` with the desktop task. `packagekit.service` is static, started on demand over D-Bus once the target was already reached, so it pulls it only later in the boot.

Fedora:

```
WantedBy dnf-makecache.timer active/waiting enabled=enabled condition=yes checked=Tue 2026-12-08 10:49:16 UTC entered=Tue 2026-12-08 10:49:16 UTC
WantedBy iscsi.service inactive/dead enabled=indirect condition=no checked= entered=
== with every active puller masked
ActiveState=inactive
```

`dnf-makecache.timer` is enabled by the `90-default.preset` of [`redhat-systemd-presets`](https://src.fedoraproject.org/rpms/redhat-systemd-presets/blob/rawhide/f/90-default.preset), common to every Fedora variant, and no desktop preset of that package disables it: a Workstation installed from its ISO enables it too.

The images differ from an install from the ISO in their network: `systemd-networkd` stays enabled from the image beside NetworkManager on both, where a stock install leaves it disabled, the same preset file disabling it on Fedora. NetworkManager manages the interface on both, `Wired connection 1`. No network service is among the pullers, so the answer holds.

On the three desktops, as on the Ubuntu server and desktop installed from their ISOs, the target is active after an ordinary boot, pulled by a printing, mail or package service, never by cloud-init. A desktop without any of them gets the warning of the launch pass, whose command section 3 proves under NetworkManager.

## Défaut : un Caddy orphelin rend la passe de lancement en échec

Non corrigé, ouvert en [#367](https://github.com/fouteox/fadogen-app/issues/367).

Sur le serveur, la première passe de lancement jouée sous la règle durcie, sans reboot depuis la passe précédente, rend une erreur sans rapport avec le linger, `server-linger.txt` puis `server-port80-replay.txt` :

```
[bench] log WARN [Caddy] Port 80 is already in use by unknown (PID 0)
[bench] log ERROR [Startup] Proxy not re-reconciled after the rollout: Port 80 is already in use by unknown (PID 0)
[bench] launch pass in 476.91671ms: Some(InitFailed("Port 80 is already in use by unknown (PID 0)"))
test result: FAILED. 0 passed; 1 failed
```

Le port 80 est tenu par le Proxy local qu'a lancé la passe précédente : le processus de test s'est terminé sans le cycle de fermeture de l'app, qui arrête Caddy dans `src-tauri/src/app/lifecycle.rs:30`, et Caddy reste orphelin. `server-port80.txt` :

```
$ ss -ltnpH "( sport = :80 or sport = :443 )"            # en admin
LISTEN 0      4096   *:80  *:*
LISTEN 0      4096   *:443 *:*
$ sudo ss -ltnpH "( sport = :80 or sport = :443 )"
LISTEN 0      4096   *:80  *:* users:(("caddy",pid=2014,fd=9))
$ ps -o pid,ppid,etime,user,args -C caddy
   2014       1       00:20 admin    /home/admin/fadogen-bench/app/bin/caddy run --config /home/admin/fadogen-bench/app/config/caddy/Caddyfile --adapter caddyfile
$ ls /proc/2014/fd
ls: cannot open directory '/proc/2014/fd': Permission denied
$ cat /proc/sys/fs/suid_dumpable
2
$ sudo grep -E "CapEff|CapPrm" /proc/2014/status
CapPrm:	0000000000000400
CapEff:	0000000000000400
$ getcap ~/fadogen-bench/app/bin/caddy
/home/admin/fadogen-bench/app/bin/caddy cap_net_bind_service=ep
```

Le Caddy tué, la même passe rend `None`. Hypothèse, en deux temps :

1. Le Caddy de l'app porte `cap_net_bind_service` en capacité de fichier, que l'onboarding pose sous Linux. Le noyau rend alors le processus non dumpable, et `/proc/<pid>/fd` appartient à root même pour son propriétaire. `port_check::check_port`, `src-tauri/src/domain/services/core/port_check.rs:20`, lit les sockets par `netstat2` sans pouvoir rattacher l'inode à un PID, et rend `pid: 0, process_name: "unknown"`. L'app ne reconnaît donc pas son propre Caddy.
2. Même nommé, il ne serait pas repris : `start_caddy_internal`, `src-tauri/src/domain/services/caddy/manager.rs:45`, rend `PortInUse` sur tout occupant du port 80, là où PHP-FPM reprend son orphelin depuis #209.

Dans l'app réelle, le cas suit un arrêt sans le cycle de fermeture, un crash ou un `kill -9` de l'app : le lancement suivant n'a plus de Proxy local et la passe rend `InitFailed`. Le défaut n'a rien de propre à Ubuntu et devrait se reproduire sous Debian et Fedora, où le banc n'a jamais joué deux passes sans reboot entre elles. Non mesuré ailleurs. Pour la suite des mesures, `pkill -x caddy` précède chaque passe rejouée sans reboot, ce que les journaux montrent.

## Script d'image et pilote

Fichiers versés avec cette note : `scripts/testing/build-ubuntu-tart-image.sh`, nouveau, `scripts/testing/bench-linux-code.sh` et `Makefile`.

- Le script épingle l'ISO 26.04.1 et son SHA-256, vérifie aussi qu'il figure dans le `SHA256SUMS` publié, épingle `tart-guest-agent` 0.15.0 et son SHA-256. Il clone l'ISO en APFS et y ajoute une session `xorriso` qui ne porte que le `grub.cfg` modifié, `autoinstall noprompt` avant `---` : quelques Mo au lieu d'une seconde ISO. Seed NoCloud `cidata` en second disque.
- L'autoinstall de l'ISO desktop arm64 marche tel quel, avec le même seed. Aucun repli par `ubuntu-desktop` sur le serveur. Le premier boot lit `graphical.target`, NetworkManager activé, `display-manager.service` vers `gdm3.service`, et le poste démarre sur le greeter GDM.
- Pilote : distributions `ubuntu` et `ubuntu-desktop`, qui exigent l'image de base locale et nomment la commande qui la construit. Chemin APT de Debian, avec en plus `unattended-upgrades.service` coupé quand il existe, ce qui touche aussi Debian si son image le porte, non rejoué sous Debian. Étape `AppArmor denials` pour Ubuntu.
- Après les constructions, deux contrôles du premier boot ont été durcis sans reconstruire : `! id ubuntu` ne déclenchait pas `set -e`, et `gdm.service` se lisait `disabled`, GDM étant activé par l'alias `display-manager.service`. Les images n'en dépendent pas. Le contrôle de l'utilisateur `ubuntu` a été lu à la main : `id: 'ubuntu': no such user`.

## Pièges rencontrés

- Subiquity refuse `admin` dans la section `identity` : `Username is reserved by the system: admin`, puis `An error occurred. Press enter to start a shell`, sur l'écran seulement, la VM restant sans IP et sans écriture. Lu par VNC. `admin` est créé par `useradd -u 1000` dans les late-commands, et `user-data: {users: []}` remplace `identity`.
- Sans `noprompt`, casper attend « remove the installation medium » à l'extinction : l'install était finie, 6,1 Gio écrits, et `tart run` ne rendait jamais la main.
- Avec `tart run --serial`, l'install ne rendait pas `tart run` non plus, vingt minutes durant, et la série ne montrait rien après le démarrage de Subiquity. Sans `--serial`, la même install s'éteint seule en 210 s.
- Netplan de Subiquity : interface liée à la MAC de la VM d'installation. Le serveur prend `match: {name: en*}`. Sur le poste, la même liaison par MAC marche sur un clone, `set-name` devenant un `interface-name` côté NetworkManager.
- Deux baux DHCP par clone, journaux `failed-1-*` et `failed-2-*` : l'initramfs prend un bail sous la MAC, celui que lit `tart ip`, puis systemd-networkd en prend un second sous son DUID, et le SSH du pilote expire sur l'adresse morte. `dhcp-identifier: mac` dans le netplan du serveur, et `/etc/machine-id` vidé à la fin de la construction comme sur les images Cirrus.
- `journalctl -k` implique `-b` : un compte de refus après le reboot ne voit que le second boot.
- Les refus de `who` montent avec chaque connexion SSH, le motd les déclenchant.
- Deux passes de lancement sans reboot entre elles : la seconde échoue sur le Caddy orphelin de la première, voir le défaut.
- Un `bash` en cours d'exécution ne s'édite pas : attendre la fin du script avant de toucher au fichier.
- Une VM de banc retenue pèse environ 8 Gio de plus que son image, et le cache des ISO 6,7 Gio : prévoir une vingtaine de Gio libres.

## Non joué

- x86_64, et donc le démarrage d'un pod avec les images épinglées sous x86_64 : hors de ce banc, tout est arm64. Played since, on 2026-12-08: see [section 5](#5-x86_64-and-the-debian-and-fedora-desktops).
- L'interface, les événements rendus, le tray : aucun build Tauri.
- Une session graphique ouverte sur le poste : les mesures lisent un boot ordinaire, greeter GDM affiché, personne connecté.
- Fedora 43, et un poste Debian ou Fedora installé depuis son ISO, que l'issue cite aussi. Since 2026-12-08 the hosted bench runs Fedora 45, and a Debian and a Fedora desktop installed from their package sets answer the network-online question: see [section 5](#5-x86_64-and-the-debian-and-fedora-desktops). An install from their ISOs stays unplayed.
- Le défaut du Caddy orphelin sous Debian et Fedora, suivi par [#367](https://github.com/fouteox/fadogen-app/issues/367).
