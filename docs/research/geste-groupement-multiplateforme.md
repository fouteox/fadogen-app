# Geste de groupement : multi-plateforme et opérabilité à la main

Recherche pour l'issue #37, nourrit l'arbitrage #25. Sources primaires consultées le
2026-08-25 : docs.podman.io (man pages, branche main ~6.x), code source de
`containers/podman` (branche main, `pkg/machine/*`, `cmd/podman/quadlet/`),
`RELEASE_NOTES.md`, tutoriel officiel `podman-for-windows.md` du même dépôt, doc
Microsoft WSL (learn.microsoft.com), man pages systemd depuis les sources XML
(`systemd/systemd`, branche main), `containers.conf(5)` (`containers/common`), issue
amont #26941 ; blogs Red Hat et communautaires cités comme illustration, pas comme
doc. Les deux candidats comparés sont ceux du dossier
`docs/research/quadlet-groupement.md` (branche `research/quadlet-groupement`, issue
#28) : le `.pod` Quadlet et le target systemd de projet.

## 1. Disponibilité de la mécanique par plateforme

La mécanique dont dépendent les deux gestes est la même : un systemd qui tourne, un
manager user pour l'utilisateur rootless, le linger pour que ce manager survive hors
session, le générateur Quadlet livré avec le paquet podman, et les commandes
`systemctl --user` / `journalctl --user`. Définition du linger :
« If enabled for a specific user, a user manager is spawned for the user at boot and
kept around after logouts. This allows users who are not logged in to run
long-running services »
([loginctl(1), enable-linger](https://github.com/systemd/systemd/blob/main/man/loginctl.xml)).

### 1.1 macOS : machines applehv et libkrun

- Depuis Podman 6.0, « The default `podman machine` provider on Macs has been changed
  to `libkrun` »
  ([RELEASE_NOTES.md](https://github.com/containers/podman/blob/main/RELEASE_NOTES.md)) ;
  applehv reste disponible. Les deux providers consomment la même image et la même
  provisioning ignition.
- Le linger est posé par l'ignition elle-même : `pkg/machine/ignition/ignition.go`
  écrit le fichier `/var/lib/systemd/linger/` + nom d'utilisateur, commenté « enable
  linger mode for the user » et « the coreos image might already have this defined »
  ([ignition.go](https://github.com/containers/podman/blob/main/pkg/machine/ignition/ignition.go)).
  Utilisateur rootless `core` : `DefaultIgnitionUserName = "core"` (idem), et côté
  config « The default value is `user`. On Linux/Mac the default is `core` »
  ([containers.conf(5), [machine] user](https://github.com/containers/common/blob/main/docs/containers.conf.5.md)).
- Accès humain : `podman machine ssh` (« SSH into a Podman-managed virtual machine
  and optionally execute a command on the virtual machine »,
  [podman-machine-ssh(1)](https://docs.podman.io/en/latest/markdown/podman-machine-ssh.1.html)).
- L'ensemble est déjà validé sur machine réelle : ADR 0003 (units déposées par
  `podman machine ssh`, démarrage au boot via linger + `WantedBy=default.target`).

### 1.2 Windows, provider WSL2 (défaut)

C'est la plateforme où rien ne va de soi, et où tout est pourtant documenté.

- **Image** : « a custom Fedora OCI image (Fedora CoreOS when using Hyper-V) »,
  tirée de `quay.io/podman/machine-os`
  ([podman-for-windows.md](https://github.com/containers/podman/blob/main/docs/tutorials/podman-for-windows.md) ;
  release notes 6.0.0 : « images are now pulled as artifacts from
  `quay.io/podman/machine-os` »). La distro WSL s'appelle `podman-machine-default`.
- **systemd tourne, mais pas celui de WSL.** Le `wsl.conf` écrit par podman ne
  contient que `[user] default=[USER]`, pas de `[boot] systemd=true` : podman
  n'utilise pas l'intégration systemd native de WSL (disponible côté Microsoft
  depuis WSL 0.67.6 via `[boot] systemd=true`,
  [learn.microsoft.com/windows/wsl/systemd](https://learn.microsoft.com/en-us/windows/wsl/systemd)).
  À la place, il démarre son propre systemd dans un namespace : le script
  `bootstrap` lance `nohup unshare --kill-child --fork --pid --mount --mount-proc
  --propagation shared /lib/systemd/systemd`, et le MOTD prévient « You will be
  automatically entered into a nested process namespace where systemd is running »
  ([pkg/machine/wsl/declares.go](https://github.com/containers/podman/blob/main/pkg/machine/wsl/declares.go)).
  Conséquence pratique : la mécanique systemd de la machine ne dépend pas de la
  configuration WSL de l'utilisateur.
- **Linger et manager user** : posés par podman lui-même. `enableUserLinger` exécute
  `mkdir -p /var/lib/systemd/linger; touch /var/lib/systemd/linger/` + utilisateur
  rootless ([pkg/machine/wsl/machine.go](https://github.com/containers/podman/blob/main/pkg/machine/wsl/machine.go)),
  et la provisioning symlinke l'unit **user** `podman.socket` dans
  `/etc/systemd/user/sockets.target.wants/` (`configServices`, declares.go), le
  socket rootless attendu étant `/run/user/1000/podman/podman.sock` (idem) : le
  manager user est un rouage du produit, pas une option. Utilisateur rootless
  `user` (défaut Windows, containers.conf ci-dessus).
- **Accès humain identique à macOS** : « SSH access provides a similar experience as
  Podman on Mac. It immediately drops you into the appropriate user based on your
  machine's rootful/rootless configuration (root in the former, 'user' in the
  latter) » ([podman-for-windows.md](https://github.com/containers/podman/blob/main/docs/tutorials/podman-for-windows.md)).
  `sshd.service` est une unit du systemd du namespace (`configServices` le symlinke
  dans `multi-user.target.wants`), les sessions SSH atterrissent donc là où systemd
  tourne. Chemin alternatif sans ssh : `wsl -d podman-machine-default`, le profile
  entrant automatiquement dans le namespace via `enterns`/nsenter (declares.go), le
  tutoriel montrant `wsl -d podman-machine-default sudo systemctl status`.
- **Nuances** : Microsoft note que « systemd services will NOT keep your WSL
  instance alive » (doc WSL ci-dessus) ; dans tous les cas la machine se démarre par
  `podman machine start`, comme sur macOS : « au boot » signifie « au démarrage de
  la machine », sur toutes les plateformes à machine. Conformément au périmètre de
  #37, tout ceci est établi sur doc et code, pas validé live (hors carte, #26).

### 1.3 Windows, provider Hyper-V

- Image Fedora CoreOS (tutoriel Windows ci-dessus), provisionnée par la **même
  ignition que macOS** : `pkg/machine/hyperv/stubber.go` construit un
  `ignition.IgnitionBuilder`
  ([stubber.go](https://github.com/containers/podman/blob/main/pkg/machine/hyperv/stubber.go)).
  Linger et manager user identiques à macOS donc, utilisateur rootless `user`
  (défaut Windows).
- Depuis 6.0 : « Starting and stopping `podman machine` VMs on Windows with the
  `hyperv` provider no longer requires administrator privileges (creating machines
  still requires admin, however) » (release notes).
- `podman machine ssh` identique.

### 1.4 Linux natif, sans machine

- Pas de VM : les fichiers Quadlet vont dans les chemins rootless de l'hôte,
  « $XDG_RUNTIME_DIR/containers/systemd/, $XDG_CONFIG_HOME/containers/systemd/ or
  ~/.config/containers/systemd/, /etc/containers/systemd/users/${UID},
  /etc/containers/systemd/users/, … »
  ([podman-systemd.unit(5), rootless unit search path](https://docs.podman.io/en/latest/markdown/podman-systemd.unit.5.html)).
  Le générateur est celui du paquet podman de la distro
  (`/usr/lib/systemd/system-generators/podman-system-generator {--user}`, section
  Debugging du même man).
- `systemctl --user` et `journalctl --user` s'exécutent directement dans la session
  de l'utilisateur, sans hop. Pour que le projet survive à la déconnexion et démarre
  au boot de l'hôte : `loginctl enable-linger`, sémantique citée en tête de section.
  C'est le seul prérequis qui ne soit pas posé d'office ; sur les machines, podman le
  pose lui-même (1.1 à 1.3).
- C'est aussi la seule plateforme où l'utilisateur voit les fichiers dans son propre
  `$HOME`, sans passer par un shell distant.

### 1.5 Bilan disponibilité

| | systemd | manager user + linger | Quadlet | accès humain |
| --- | --- | --- | --- | --- |
| macOS applehv/libkrun | FCOS, natif | ignition (`core`) | paquet podman de l'image | `podman machine ssh` |
| Windows WSL2 | namespace `unshare`, embarqué par podman | provisioning podman (`user`) | idem | `podman machine ssh` ou `wsl -d podman-machine-default` |
| Windows Hyper-V | FCOS, natif | ignition (`user`) | idem | `podman machine ssh` |
| Linux natif | hôte | session user ; linger à poser (`loginctl enable-linger`) | paquet podman de la distro | direct |

La mécanique complète existe sur les quatre environnements, posée par podman
lui-même partout où il y a une machine. Aucun des deux gestes candidats n'est
avantagé ou pénalisé par une plateforme : ils reposent exactement sur le même socle.

## 2. Opérabilité à la main, geste par geste

Préambule commun : sur macOS et Windows, le shell « dans la machine » s'obtient par
le même `podman machine ssh` ; sur Linux natif il n'y a pas de hop. Une fois dans le
bon contexte, les commandes systemd sont identiques sur les trois plateformes. Les
gestes canoniques documentés par l'amont sont précisément ceux-là :
`systemctl --user daemon-reload`, `systemctl --user start x.service`,
`systemctl --user status x.service`, `journalctl --user -u x.service`
([podman-quadlet-basic-usage(7)](https://github.com/containers/podman/blob/main/docs/source/markdown/podman-quadlet-basic-usage.7.md)).

### 2.1 Geste `.pod`

Préalables : les `.container` du projet portent `Pod=proj.pod`, un fichier `proj.pod`
existe. Tout vit dans l'arbre Quadlet, rien ailleurs. Nommage généré : « a
`$name.pod` file creates a `$name-pod.service` unit and a `systemd-$name` Podman
pod. The `PodName` option allows for overriding this default name »
([podman-systemd.unit(5), [Pod]](https://docs.podman.io/en/latest/markdown/podman-systemd.unit.5.html)).
Avec `PodName=proj`, le pod côté podman s'appelle `proj`.

Dans la machine (ou directement sur Linux) :

- up : `systemctl --user start proj-pod.service`
- down : `systemctl --user stop proj-pod.service`
- restart : `systemctl --user restart proj-pod.service`
- état : `systemctl --user status proj-pod.service`
- logs d'un service : `journalctl --user -u proj-web.service`

Depuis l'hôte, **sans ssh**, via le client remote standard :

- état : `podman pod ps`, `podman ps --pod`
- logs du projet entier : `podman pod logs -f proj` ; « The podman pod logs command
  batch-retrieves whatever logs are present with all the containers of a pod », avec
  `--color` et `-f`
  ([podman-pod-logs(1)](https://docs.podman.io/en/latest/markdown/podman-pod-logs.1.html)) ;
  seul `--latest` est exclu du remote.
- inventaire des fichiers : `podman quadlet list` (CLI ≥ 5.6,
  [podman-quadlet(1)](https://docs.podman.io/en/latest/markdown/podman-quadlet.1.html)).
  Les release notes 5.6.0 la disaient indisponible en remote ; les endpoints REST
  sont arrivés en 5.7/5.8, un mainteneur confirme « there are remote API for these
  commands added so it work with podman-remote » (Luap99,
  [#28094](https://github.com/containers/podman/issues/28094)), et sur main la
  commande est enregistrée sans restriction de mode
  ([cmd/podman/quadlet/quadlet.go](https://github.com/containers/podman/blob/main/cmd/podman/quadlet/quadlet.go)).
  Aucune release note n'a formellement annoncé la levée de la restriction : à
  vérifier sur binaire avant d'en dépendre.

Seuls up/down/restart exigent le hop dans la machine ; état et logs du groupe ont un
équivalent host-side standard. Le geste est autoportant : un utilisateur qui liste
l'arbre Quadlet voit `proj.pod` et des `Pod=proj.pod`, et le nom du service de
groupe se déduit du nom du fichier.

### 2.2 Geste target de projet

Préalables, tels qu'établis dans `quadlet-groupement.md` §3 : un fichier
`spin-proj.target` ordinaire dans `~/.config/systemd/user/` **de la VM** (hors arbre
Quadlet, seul élément du montage qui échappe au générateur), et sur chaque unit du
projet `[Unit] PartOf=spin-proj.target` + `[Install] WantedBy=spin-proj.target`,
factorisables en un drop-in par projet grâce à la troncature aux tirets.

Dans la machine (ou directement sur Linux) :

- up : `systemctl --user start spin-proj.target`
- down : `systemctl --user stop spin-proj.target`
- restart : `systemctl --user restart spin-proj.target`
- état : `systemctl --user status spin-proj.target`,
  `systemctl --user list-dependencies spin-proj.target`
- logs d'un service : `journalctl --user -u spin-proj-web.service` ; projet entier :
  `journalctl --user -u 'spin-proj-*'`, `-u` acceptant un motif : « Show messages
  for the specified systemd unit UNIT […] or for any of the units matched by
  PATTERN »
  ([journalctl(1)](https://github.com/systemd/systemd/blob/main/man/journalctl.xml)).

Depuis l'hôte : rien d'équivalent au niveau groupe. `podman ps` et
`podman logs <ctr>` restent par conteneur ; côté Podman, les conteneurs d'un projet
target ne sont liés que par le réseau nommé, aucun objet « groupe » n'existe que
`podman` sache lister ou suivre. Toute commande de groupe passe par
`podman machine ssh` + systemctl/journalctl.

Compréhensibilité : le `.target` en soi est trivial, « The target unit does not
contain any script or command; it is only used to synchronize or group systemd
services » (blog Think About IT,
[Groupping Quadlets](https://thinkaboutit.tech/posts/2026-01-20-groupping-quadlets/),
illustration). Mais le mécanisme est réparti : pour comprendre pourquoi
`stop spin-proj.target` arrête les conteneurs, il faut connaître `PartOf=`, les
`WantedBy=` émulés par le générateur, et deux arbres de fichiers
(`~/.config/systemd/user/` et `~/.config/containers/systemd/`). Un humain peut
l'écrire, quatre lignes de target et deux directives par unit ; le lire à froid
demande plus de systemd que le `.pod`.

### 2.3 Geste amont émergent ?

Rien qui change la donne à court terme :

- La CLI `podman quadlet` reste une gestion de **fichiers** : install/list/print/rm,
  la notion d'« application » n'existe qu'à l'installation et à la suppression
  (multi-fichiers `---` + `# FileName=` depuis 5.8), aucun verbe up/down
  ([podman-quadlet(1)](https://docs.podman.io/en/latest/markdown/podman-quadlet.1.html)).
- La RFE [#26941](https://github.com/containers/podman/issues/26941) demande un
  paramètre `--project` pour **préfixer et renommer** les fichiers à l'install
  (« if I install it via `podman quadlet install ~/keycloak` command, these files
  are copied without any changes. Which can be problem if other services would also
  have such generic name »), pas un lifecycle de groupe. Ouverte le 2025-08-31,
  labels kind/feature et bugweek, sans PR ni implémentation.
- Podlet convertit compose→Quadlet, sans geste de lifecycle ; l'extension Podman
  Desktop Quadlet démarre/arrête unit par unit via systemctl (dossier
  `sota-orchestration-podman-dev.md` §5).

Le lifecycle de groupe reste donc, côté amont, `systemctl` sur un service de pod ou
un target : aucun troisième geste n'émerge.

## 3. Convergence communautaire

- **Doc officielle** : l'unique exemple multi-conteneurs de
  [podman-systemd.unit(5)](https://docs.podman.io/en/latest/markdown/podman-systemd.unit.5.html)
  groupe par pod, deux fois (exemple « container in a Pod » et exemple pod +
  tâche de démarrage oneshot avec `ExitPolicy=continue`). Aucun `.target` n'apparaît
  dans le man autrement que comme cible `WantedBy=` de boot.
  [podman-quadlet-basic-usage(7)](https://github.com/containers/podman/blob/main/docs/source/markdown/podman-quadlet-basic-usage.7.md)
  ne montre aucun groupement.
- **Red Hat** (illustration) : le walkthrough multi-conteneurs de référence groupe
  par chaîne de dépendances, `Requires=`/`After=` d'un `.kube` vers le service de la
  base, `systemctl --user start quadlet-demo.service` démarrant le tout (Ygal Blum,
  [Deploying a multi-container application using Podman and Quadlet](https://www.redhat.com/en/blog/multi-container-application-podman-quadlet),
  2023). Ni pod Quadlet ni target : un graphe ad hoc dont le « nom de groupe » est
  le service de tête.
- **Communauté** (illustration) : le pattern target + `PartOf=` est publié et
  motivé comme contournement de la topologie pod, « if one container binds to a
  port in a pod, then this port becomes unavailable », l'auteur concluant « using
  pod is an easier approach, but if we stuck on an issue, like the port conflict,
  this can be an alternatives » (Think About IT,
  [Groupping Quadlets](https://thinkaboutit.tech/posts/2026-01-20-groupping-quadlets/),
  2026).
- **kube play** : le troisième geste de groupe existant, topologie pod imposée,
  instruit dans `sota-orchestration-podman-dev.md` §3.

Lecture : il n'existe pas de standard communautaire unique. Le pod est le seul geste
de groupe porté par la doc officielle et le plus simple à la main ; le target est un
pattern communautaire reconnu, présenté comme l'alternative quand la topologie pod
coince ; et l'amont n'a aucun chantier de « lifecycle d'application » en cours.

## 4. Implications pour #25

1. **La contrainte multi-plateforme ne discrimine pas.** Les deux gestes reposent
   sur le même socle systemd user + linger + Quadlet, présent et posé par podman
   lui-même sur les quatre environnements (§1.5) ; `podman machine ssh` est uniforme
   macOS/Windows, documenté par l'amont comme « a similar experience as Podman on
   Mac ». Réserves honnêtes : WSL est établi sur doc et code, non validé live
   (périmètre #26), et sur Linux natif le linger est le seul prérequis à poser.
2. **La contrainte d'opérabilité à la main discrimine, en faveur du `.pod`.** Un
   seul nom à connaître (`proj-pod.service`), up/down/restart en une commande
   standard, et surtout des gestes host-side sans ssh : `podman pod ps` pour l'état,
   `podman pod logs -f proj` pour les logs du projet entier. Le target offre les
   mêmes commandes systemctl une fois dans la machine, mais rien côté hôte au niveau
   groupe, et son montage réparti (fichier hors arbre Quadlet + drop-ins) se
   comprend moins vite qu'un `Pod=proj.pod`.
3. **Le prix du `.pod` est inchangé** : topologie pod (membres joints par
   `localhost`, ports publiés au niveau du pod et figés à la création, un conteneur
   par pod), établi en #28. L'arbitrage réel est donc : fidélité à la topologie
   compose (target) contre autoportance et opérabilité (pod). La communauté choisit
   le pod par défaut et le target par contournement, jamais l'inverse.
4. **Rien à attendre de l'amont.** #26941 vise le nommage à l'install, pas le
   lifecycle ; la CLI `podman quadlet` n'a aucun verbe up/down ; aucun autre geste
   n'émerge. Choisir aujourd'hui, c'est choisir pour longtemps.
5. **Si le target l'emporte malgré tout** (pour la topologie), les gestes humains
   restent 100 % standard, `systemctl --user start spin-proj.target` partout ; le
   déficit est la découvrabilité et l'absence de geste host-side, que seule l'app
   (ou une intégration shell) peut compenser. C'est un coût d'accompagnement, pas
   une impossibilité.
