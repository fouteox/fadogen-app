# Routage et montage Mac↔Machine Podman

Recherche pour l'issue [#29](https://github.com/fouteox/tauri-fadogen/issues/29), au service des décisions [#31](https://github.com/fouteox/tauri-fadogen/issues/31) (PHP du projet en conteneur) et [#32](https://github.com/fouteox/tauri-fadogen/issues/32) (Vite, HMR, runtimes JS). Enquête menée le 2026-08-24 sur sources primaires : docs Podman, dépôts `containers/gvisor-tap-vsock` et `crc-org/vfkit`, issues et discussions GitHub amont, citées comme telles quand la limite n'est documentée nulle part ailleurs.

## Rappel d'architecture

Une machine Podman sur macOS est une VM Fedora CoreOS pilotée par un hyperviseur en espace utilisateur. Depuis Podman 6.0, le provider par défaut sur macOS est `libkrun` (binaire `krunkit`) et le support des Mac Intel est supprimé ; `applehv` (binaire `vfkit`, framework Virtualization d'Apple) reste disponible via `containers.conf` ou `CONTAINERS_MACHINE_PROVIDER` ([RELEASE_NOTES.md 6.0.0](https://github.com/containers/podman/blob/main/RELEASE_NOTES.md) : « The default `podman machine` provider on Macs has been changed to `libkrun` », « Support for running on Intel Macs has been removed »). Le réseau de la VM est fourni dans les deux cas par `gvproxy`, le démon de [gvisor-tap-vsock](https://github.com/containers/gvisor-tap-vsock), qui tourne côté macOS comme processus utilisateur. Le partage de fichiers passe par virtio-fs dans les deux cas ([vfkit, doc usage](https://github.com/crc-org/vfkit/blob/main/doc/usage.md), device `virtio-fs` avec `sharedDir` et `mountTag`).

Ce trio, hyperviseur + gvproxy + virtio-fs, porte les trois frontières étudiées ci-dessous.

## Volet 1 : Mac → conteneurs (publication de ports)

### Mécanisme

gvproxy crée un réseau virtuel en espace utilisateur, sans interface réseau côté macOS. Constantes câblées dans [cmd/gvproxy/config.go](https://github.com/containers/gvisor-tap-vsock/blob/main/cmd/gvproxy/config.go) :

- sous-réseau `192.168.127.0/24` ;
- passerelle `192.168.127.1` (DHCP, DNS et forwarding tournent là) ;
- VM `192.168.127.2` ;
- « hôte » `192.168.127.254`, entrée NAT vers `127.0.0.1` du Mac (voir volet 2).

Quand un conteneur publie un port (`-p 8080:80`), deux choses se passent :

1. Dans la VM, Podman rootless fait le bind classique via `rootlessport` sur le port hôte demandé (le « hôte » étant ici la VM).
2. Podman signale le port à gvproxy via son API HTTP de contrôle, endpoint `POST /services/forwarder/expose` avec un corps du type `{"local":":8080","remote":"192.168.127.2:8080"}` ; gvproxy ouvre alors une socket d'écoute côté macOS et relaie vers la VM ([README gvisor-tap-vsock](https://github.com/containers/gvisor-tap-vsock), section services/forwarder ; architecture décrite dans [le billet Red Hat « How Podman runs on Macs »](https://www.redhat.com/en/blog/podman-mac-machine-architecture), écrit à l'époque QEMU mais le chemin conteneur → VM → gvproxy → macOS est resté le même). `GET /services/forwarder/all` liste les règles actives.

La publication est donc dynamique, par conteneur, et le port apparaît sur le Mac exactement comme un port local. Le forwarding SSH de la machine passe par le même canal (`127.0.0.1:<sshPort>` → `192.168.127.2:22`, config.go).

### Plages et limites

- **Ports < 1024.** Le blocage vient de la VM Linux, pas de macOS : `rootlessport cannot expose privileged port 80, you can add 'net.ipv4.ip_unprivileged_port_start=80' to /etc/sysctl.conf (currently 1024)`. L'image machine ne préconfigure pas ce sysctl. Contournements constatés dans [discussion containers/podman#20258](https://github.com/containers/podman/discussions/20258) et [solution Red Hat 7044059](https://access.redhat.com/solutions/7044059) : poser le sysctl dans la VM via `podman machine ssh` (perdu à la recréation de la machine), passer la machine en rootful, ou publier un port ≥ 1024. Pour Spin le sujet est marginal : le Proxy local natif occupe 80/443 côté Mac et parle aux conteneurs sur des ports hauts.
- **Débit.** Le README de gvisor-tap-vsock mesure gvproxy « between 1.6 and 2.3Gbits/s » sur iperf3. Largement suffisant pour du HTTP de dev, mais ce n'est pas du réseau natif.
- **ICMP.** « ICMP is not forwarded outside the network » (README) : `ping` vers l'extérieur ne marche pas depuis la VM, ne pas s'en servir comme diagnostic.
- **Pas d'IP de VM joignable.** Le réseau est purement usermode : rien côté macOS ne route vers `192.168.127.2`. Seuls les ports explicitement publiés ou exposés via l'API traversent. Un service non publié dans la VM est invisible du Mac.

### Implications pour #31 / #32

Le seul chemin Mac → conteneur est un port publié sur `127.0.0.1`. Le Caddy natif doit donc faire du reverse proxy `domaine.local` → `127.0.0.1:<port publié>` pour chaque projet, avec un port haut alloué par Spin par projet, ou un point d'entrée unique dans la VM qui dispatche. Terminer le TLS côté Caddy natif et parler en clair au conteneur est le modèle naturel. Un websocket HMR traverse ce chemin sans traitement particulier, c'est du TCP relayé. L'API `/services/forwarder/expose` offre même un plan B : exposer un port sans que le conteneur l'ait publié, tant que le service écoute sur une adresse joignable dans la VM.

## Volet 2 : conteneurs → Mac (host.containers.internal)

### Mécanisme

Deux zones DNS sont servies par gvproxy, `containers.internal` et `docker.internal`, chacune avec les enregistrements `gateway` → `192.168.127.1` et `host` → `192.168.127.254` ([cmd/gvproxy/config.go](https://github.com/containers/gvisor-tap-vsock/blob/main/cmd/gvproxy/config.go)). `host.containers.internal` et `host.docker.internal` résolvent donc tous deux vers `192.168.127.254`, et la table NAT de gvproxy mappe cette adresse vers `127.0.0.1` du Mac (`HostIP: "127.0.0.1"`, même fichier).

Conséquence précieuse : un service macOS lié uniquement à `127.0.0.1` est joignable depuis les conteneurs. C'est l'inverse du cas Linux natif, où `host.containers.internal` pointe vers une IP de bridge et exige que le service écoute dessus.

Côté Podman, [containers.conf.5.md](https://github.com/containers/common/blob/main/docs/containers.conf.5.md) (`host_containers_internal_ip`) documente le cas machine : « If Podman is running in a virtual machine using `podman machine` (this includes Mac and Windows hosts), Podman resolves the `host.containers.internal` hostname via the podman machine (gvproxy) DNS resolver instead when it is empty », et précise que `none` est sans effet dans ce cas puisque c'est le DNS de gvproxy qui répond. En rootless dans la VM, la chaîne est : resolver du réseau de conteneurs (aardvark-dns) → resolver de la VM → DNS gvproxy. Depuis Podman 6.0, cas particulier `--net=host` : `host.containers.internal` vaut `127.0.0.1` au lieu d'une IP publique ([RELEASE_NOTES.md 6.0.0](https://github.com/containers/podman/blob/main/RELEASE_NOTES.md)).

### Limites

- La doc de `host_containers_internal_ip` avertit que configurer l'IP ne garantit pas la joignabilité, seul le défaut machine (gvproxy) est garanti par construction.
- La cible est le loopback du Mac, pas ses autres interfaces. Un service natif lié à une IP LAN uniquement n'est pas atteint par ce chemin.

### Implications pour #31 / #32

Le sens conteneur → Mac est le plus solide des deux : n'importe quel conteneur atteint n'importe quel service natif écoutant sur le loopback du Mac, sans configuration. Si Vite et les runtimes JS restent natifs (#32), le PHP conteneurisé les joint via `host.containers.internal:<port>`, et il suffit d'injecter cette URL dans la config du projet (`VITE_*`, `APP_URL` interne). Même chose pour joindre le Proxy local ou tout service resté natif en mode mixte. `host.docker.internal` marche aussi, utile pour la compatibilité avec des tooling Docker.

## Volet 3 : montage du code et événements de fichiers

### Mécanisme

Les répertoires partagés sont fixés à `podman machine init` (`--volume`), avec pour défaut la valeur de `containers.conf` : « Unless changed, the default values is `$HOME:$HOME` » ([podman-machine-init.1](https://docs.podman.io/en/latest/markdown/podman-machine-init.1.html)). Le partage passe par virtio-fs, le device `virtio-fs` de vfkit/krunkit monté dans la VM par `mount -t virtiofs` ([doc vfkit](https://github.com/crc-org/vfkit/blob/main/doc/usage.md)). Un `-v ~/projets/app:/app` sur un conteneur traverse donc deux couches : virtio-fs (macOS → VM) puis bind mount classique (VM → conteneur). Ajouter un partage hors `$HOME` impose de recréer la machine.

### Événements de fichiers : la limite dure

**Une écriture faite côté macOS ne produit aucun événement inotify dans la VM ni dans le conteneur.** Le contenu est bien visible (un `cat` montre la modification) mais aucun watcher ne se déclenche. C'est l'objet de [containers/podman#22343](https://github.com/containers/podman/issues/22343), « cannot receive inotify on shared directories when using AppleHV », **toujours ouverte** (kind/bug, macos, machine), avec reproduction minimale au `watchexec` dans la VM. Points établis dans le fil :

- Le bug n'est pas propre au conteneur ni à Fedora CoreOS : la VM elle-même ne reçoit rien.
- Il n'est pas propre à Apple : virtiofsd sur un hôte Linux a le même comportement hôte → invité ([lima-vm/lima#615, commentaire cité par cfergeau](https://github.com/lima-vm/lima/issues/615#issuecomment-1445123023)). Le travail amont pour ajouter la notification à FUSE/virtiofs ([LWN 874000](https://lwn.net/Articles/874000/), 2021) n'a pas été mergé en mainline.
- L'inverse marche : une modification faite dans la VM notifie le conteneur et macOS. D'où le workaround artisanal du fil : éditer sur macOS puis `touch` le fichier via `podman machine ssh`.
- Les mainteneurs Podman classent le problème hors de leur portée (« this is not something that can be fixed by Podman », rhatdan).
- Docker Desktop et OrbStack propagent les événements via des mécanismes propriétaires ; lima et colima les simulent côté hôte mais sans pouvoir synthétiser les DELETE ; Apple a ajouté une propagation à son outil `container` ([apple/containerization#294](https://github.com/apple/containerization/pull/294)), signalée dans le fil comme piste à surveiller, rien de tel n'existe dans Podman aujourd'hui.

Conséquence directe pour un dev server : le HMR de Vite, chokidar, `php artisan queue:listen --watch` ou tout autre watcher tournant en conteneur sur du code monté depuis le Mac ne voit jamais les sauvegardes de l'éditeur. Le seul contournement générique est le polling, et [la doc Vite](https://vite.dev/config/server-options.html) (`server.watch`) prévient : « usePolling leads to high CPU utilization ».

### uid mapping rootless

Le comportement diverge entre providers, et c'est devenu critique depuis que libkrun est le défaut :

- **applehv** : permissions relâchées. Le virtio-fs d'Apple laisse le conteneur lire et écrire les fichiers partagés quelle que soit l'identité interne, sans `chmod` ni mapping (qualifié de « relaxed file permissions » par cfergeau dans [discussion containers/podman#27679](https://github.com/containers/podman/discussions/27679), dont le reproducteur passe sous applehv).
- **libkrun** : sémantique stricte. Le même bind mount échoue en écriture pour un utilisateur conteneur ne correspondant pas à l'uid/gid macOS (501/20 typiquement). Palliatifs constatés dans #27679 : `chmod 777` en cascade (inacceptable) ou `--userns=keep-id:gid=20` (partiel). Le correctif [containers/libkrun#532](https://github.com/containers/libkrun/pull/532) est jugé insuffisant dans le fil, le problème reproduit encore avec krunkit 1.2.1. Voir aussi [containers/podman#27893](https://github.com/containers/podman/issues/27893), workspace devcontainer monté en lecture seule.

Autres bugs virtio-fs ouverts à connaître : incohérences en accès concurrent ([containers/podman#23061](https://github.com/containers/podman/issues/23061)) et échecs sporadiques de `mkdirat` dans un conteneur sur montage virtiofs sous vfkit ([containers/podman#24725](https://github.com/containers/podman/issues/24725)). Aucune mesure de débit virtio-fs publiée par le projet ; les fils ci-dessus portent sur la justesse, pas la vitesse, mais chaque syscall sur le montage traverse l'hyperviseur, ce qui pénalise structurellement les workloads à forte densité de métadonnées (`composer install`, `npm install` sur des dizaines de milliers de fichiers). Point annexe : Rosetta dans la VM est désactivé par défaut depuis Podman 5.6 « due to issues with newer Linux kernels » ([RELEASE_NOTES.md 5.6.0](https://github.com/containers/podman/blob/main/RELEASE_NOTES.md)), ne pas compter dessus pour des binaires x86-64.

### Implications pour #31 / #32

Pour #31 : servir le code PHP depuis un montage `$HOME` → VM → conteneur fonctionne pour l'exécution (lectures, écritures applicatives type `storage/`), mais le provider décide de tout : fiable sous applehv, miné par les permissions sous libkrun qui est pourtant le défaut Podman 6. Spin devra soit épingler applehv pour ses machines, soit valider libkrun version par version, et garder `vendor/` dans le conteneur (volume nommé) plutôt que sur le montage pour la densité de syscalls.

Pour #32 : un Vite conteneurisé regardant du code monté depuis le Mac est structurellement aveugle aux sauvegardes de l'éditeur, bug amont ouvert, non corrigeable par Podman, workaround polling coûteux en CPU. C'est l'argument technique central pour garder Vite et les runtimes JS natifs côté Mac : le HMR redevient trivial (watcher natif FSEvents, websocket local), et le PHP conteneurisé atteint le dev server via `host.containers.internal`. La promesse « tout en conteneur sauf le Proxy local » bute précisément ici, et l'exception mérite d'être élargie aux watchers plutôt que contournée par du polling.
