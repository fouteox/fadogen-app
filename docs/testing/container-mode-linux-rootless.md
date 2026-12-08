# Mode conteneur sous Linux rootless

Banc du 2026-09-18 pour l'issue #147, qui ouvre le milestone « Mode conteneur Linux ». Question : que demande le portage du mode conteneur vers un Linux rootless, sans Machine, avec le Podman et le systemd utilisateur de l'hôte ? Aucune ligne de `src-tauri/src/` n'a changé : tout ce qui suit est joué à la main, avec des fichiers Quadlet écrits pour le banc.

Depuis le 2026-09-18 et #193, le mode conteneur est ouvert à Linux dans le code. Les distributions qualifiées, ce qui reste non mesuré et le prérequis de Fedora 42 sont tenus dans [la note du banc du code](container-mode-linux-code-bench.md#ouverture-du-portail-par-193). La section [Non mesuré](#non-mesuré) plus bas reste celle du jour de ce banc.

Chaque affirmation porte sa commande et sa sortie, ou sa source. Ce qui est lu et non mesuré est nommé comme tel.

## Ce qui contredit ou déplace l'existant

À lire d'abord, avant les mesures.

- **Le membre PHP ne peut pas écrire dans le projet.** Sous Linux rootless, le membre `serversideup/php` tourne en uid 33, que l'espace de noms utilisateur par défaut envoie sur un sous-uid de l'hôte, et le dossier du projet appartient à l'uid 1000 : `Permission denied` sur toute écriture, `storage` et `bootstrap/cache` compris. L'ADR 0014 n'a prouvé l'écriture en uid 33 que sur le virtiofs de la Machine macOS. Deux corrections mesurées, chacune avec son prix, voir [Écriture dans le projet](#écriture-dans-le-projet--luid-33).
- **Le réseau `fadogen` et son `isolate=strict` n'ont pas d'objet pour un pod de projet sous Linux.** Un pod ne prend qu'un mode réseau, et Podman refuse le cumul de pasta et d'un bridge : `cannot set multiple networks without bridge network mode, selected mode pasta`. Le pod en pasta vit dans son propre espace de noms réseau, sans aucun segment partagé avec un autre conteneur. L'isolation de #146 reste exacte, et mesurée ici sur une vraie 5.4.2, mais elle ne sert sous Linux que si un pod reste sur le bridge.
- **Les images de l'issue n'existent pas chez Cirrus Labs.** Ni Fedora 43 ni Ubuntu 26.04 LTS : le registre `ghcr.io/cirruslabs` publie `fedora` en `38`, `39`, `42` et `latest`, ce dernier égal à `42`, et `ubuntu` en `20.04`, `22.04`, `24.04`, `docker` et `latest`, ce dernier égal à `24.04`, donc Podman 4.9.3, sous le plancher. Le banc a joué Debian 13, qui est le plancher, puis Fedora 42 pour SELinux. Fedora 42 à jour livre Podman 5.8.2, et non la 5.8.4 que l'issue prête à Fedora 43. Ubuntu 26.04 n'est pas mesurée. Tags et digests lus sur le registre, par `curl` sur `https://ghcr.io/v2/cirruslabs/<image>/tags/list` puis sur le manifeste de chaque tag ; la version de Podman d'Ubuntu 24.04 vient de l'issue, non mesurée.
- **Fedora coupe le démarrage à 45 s, pas à 90 s.** `systemctl --user show demo-pod.service -p TimeoutStartUSec` rend `45s` sur Fedora 42 et `1min 30s` sur Debian 13. L'issue mesurait le démarrage à froid « face au `TimeoutStartSec` par défaut de 90 s » : ce défaut est celui de la distribution, et le rendu ne l'écrit que si l'Unit le demande.
- **`Restart=on-failure` d'un `.pod` n'est pas corrigé en 5.8.2.** L'amendement de l'ADR 0004 dit la nuance de la 5.4 « corrigée ensuite » : Podman 5.8.2 la porte encore, mesuré, et le dossier de recherche #28 date la correction de la 6.0. La conclusion de l'amendement tient, la nuance restant sans effet sur Fadogen, mais « ensuite » veut dire la 6.
- **Sans linger, les pods meurent à la déconnexion**, et pas seulement au reboot. Le linger n'est pas un confort de boot : c'est la condition pour qu'un Projet allumé le reste une fois la session fermée.
- **`network-online.target` inactif coûte 90 s à chaque pod, sans l'empêcher de démarrer.** Le banc l'a provoqué sur Debian 13.

Tout le reste confirme l'issue, l'ADR 0025 et les amendements du 2026-09-18 des ADR 0004 et 0025 : la passerelle tient dans un fichier `.pod`, le port publié répond sur le seul `127.0.0.1`, un `.pod` portant `[Install]` revient au boot, `isolate=strict` a l'effet lu dans les sources, `podman network inspect` a la forme que le code attend, et la recréation du réseau passe dans l'ordre de `remove_diverging_network`.

## Banc

- Hôte : macOS 27.0, Tart 2.37.0, réseau partagé par défaut. Le réseau local répondait depuis le shell de l'agent, sondé par `ping` et `nc` sur le port 22 avant toute mesure.
- Deux VM jetables, clonées, 4 vCPU et 6 Gio, supprimées après le banc : `fadogen-bench147-debian-a1e835` depuis `ghcr.io/cirruslabs/debian:trixie`, `fadogen-bench147-fedora-62fbed` depuis `ghcr.io/cirruslabs/fedora:42`, 761 Mio compressés.
- Amorçage des deux VM, par l'agent invité de Tart : une clé SSH éphémère pour `admin`, son mot de passe connu verrouillé, les timers d'APT arrêtés sur Debian, et `systemd-resolved` pointé sur `1.1.1.1`, le relais DNS de vmnet répondant SERVFAIL aux noms sans IPv6. Les mesures passent ensuite par SSH, en `admin`, uid 1000, donc dans une vraie session logind.
- Services natifs : le script Python de [la note de la passerelle](host-gateway-from-pods.md), lié au seul `127.0.0.1`, sur les ports réels de Fadogen, 8025 et 1025 pour Mailpit, 8080 pour Reverb, 8108 pour Typesense, 3900 pour Garage. Il répond une ligne qui nomme le service et journalise l'adresse du pair. De vrais binaires n'auraient rien dit de plus sur le chemin réseau.
- Membres de banc : `alpine:3.22` pour `wget` et `nc`, puis les images épinglées du catalogue pour le démarrage à froid, `serversideup/php:8.4.23-frankenphp-v4.5.1`, `mariadb:11.8.9` et `redis:8.10.1`.
- `podman machine list --format json` n'a pas d'objet ici : il n'y a pas de Machine sous Linux rootless, donc rien à mesurer. Le portage devra court-circuiter tout ce qui assure ou réconcilie la Machine.

## Debian 13, le plancher

Versions relevées : Debian GNU/Linux 13 trixie, noyau `6.12.105+deb13-arm64`, Podman `5.4.2+ds1-2+b2`, netavark `1.14.0-2`, aardvark-dns `1.14.0-3`, pasta `passt 0.0~git20250503.587980c-2+deb13u1`, crun `1.21-1`, conmon `2.1.12-4`, systemd `257.13-1~deb13u1`. Pas de SELinux. `podman info` : backend `netavark`, rootless, cgroups v2 par systemd.

### Dépôt

Le dossier de `QUADLET_DIR`, `~/.config/containers/systemd`, se remplit par une écriture directe sur l'hôte, et le générateur de la distribution le relit au `daemon-reload`.

```sh
mkdir -p ~/.config/containers/systemd   # puis écriture des fichiers .pod et .container
systemctl --user daemon-reload          # rc=0
ls /run/user/1000/systemd/generator/ | grep bench
# bench-web-app.service
# bench-web-db.service
# bench-web-pod.service
```

Aucun `podman machine ssh` n'est en jeu : le dépôt, le `daemon-reload`, le `start` et le `stop` sont des commandes locales de l'utilisateur. Deux réserves pour le portage, lues et non mesurées. `QUADLET_DIR` porte un `~` littéral, que développe aujourd'hui le shell de la Machine : une écriture par l'API de fichiers de Rust ne le développera pas. Et le `podman-systemd.unit(5)` installé donne `$XDG_CONFIG_HOME/containers/systemd/` avant `~/.config/containers/systemd/` : un utilisateur qui a déplacé `XDG_CONFIG_HOME` déplace le dossier que le générateur relit.

### Passerelle

Le fichier `.pod` déposé :

```ini
[Pod]
PodName=bench-web
Network=pasta:--map-host-loopback,169.254.1.3
PublishPort=127.0.0.1:20001:8080

[Install]
WantedBy=default.target
```

Le générateur de la 5.4.2 transmet la valeur telle quelle, lu dans le service généré par `systemctl --user cat bench-web-pod.service` :

```
ExecStartPre=/usr/bin/podman pod create --infra-conmon-pidfile=%t/%N.pid --pod-id-file=%t/%N.pod-id --exit-policy=stop --replace --publish 127.0.0.1:20001:8080 --network pasta:--map-host-loopback,169.254.1.3 --infra-name bench-web-infra --name bench-web
```

Et le pasta lancé pour le pod, par `pgrep -a pasta` :

```
/usr/bin/pasta --config-net --map-host-loopback 169.254.1.3 -t 127.0.0.1/20001-20001:8080-8080 --dns-forward 169.254.1.1 -u none -T none -U none --no-map-gw --quiet --netns /run/user/1000/netns/netns-… --map-guest-addr 169.254.1.2
```

Depuis le membre `bench-web-app`, par `podman exec bench-web-app wget -T 3 -q -O - http://<cible>/` :

| Cible                                                 | Résultat                                                  |
| ----------------------------------------------------- | --------------------------------------------------------- |
| `169.254.1.3:8025`                                    | `native-mailpit-ui`                                       |
| `169.254.1.3:1025`                                    | `native-mailpit-smtp`                                     |
| `169.254.1.3:8080`                                    | `native-reverb`                                           |
| `169.254.1.3:8108`                                    | `native-typesense`                                        |
| `169.254.1.3:3900`                                    | `native-garage`                                           |
| `host.containers.internal:8025`, résolu `169.254.1.2` | `Connection refused`                                      |
| `127.0.0.1:3306`, un autre membre du pod              | `db-inside-pod`                                           |
| `127.0.0.1:8080` depuis le membre `db`                | `web-pod`, alors que le Reverb natif écoute aussi en 8080 |

Le journal du script natif montre chaque connexion venir du loopback :

```
mailpit-ui:8025 peer=('127.0.0.1', 47332)
mailpit-smtp:1025 peer=('127.0.0.1', 40890)
reverb:8080 peer=('127.0.0.1', 49024)
typesense:8108 peer=('127.0.0.1', 58498)
garage:3900 peer=('127.0.0.1', 35712)
```

Le pod porte l'adresse de l'hôte, `192.168.64.19/24` sur `enp0s1`, pasta la copiant, et son propre `lo`. Un service natif qui ne lie que le loopback traite donc un pod comme un client local, comme sous macOS.

### Port publié

```sh
curl -s -m 3 http://127.0.0.1:20001/      # web-pod
ss -ltnpH | grep 20001
# LISTEN 0 128 127.0.0.1:20001 0.0.0.0:* users:(("pasta",pid=6781,fd=6))
curl -s -m 3 http://192.168.64.19:20001/  # rc=7, refusé
```

C'est pasta lui-même qui écoute, sur le seul `127.0.0.1`. Le Proxy local natif y trouve sa cible `reverse_proxy` sans rien changer.

Ce que la voie pasta demande au rendu : `PodUnit::render`, dans `src-tauri/src/domain/units/quadlet.rs`, suffixe aujourd'hui tout réseau de pod en `.network`, ce qui ferait de la valeur pasta le nom d'un fichier Quadlet. Le portage devra lui apprendre un réseau de pod écrit tel quel, et la passerelle hôte injectée, aujourd'hui `host.containers.internal` dans `src-tauri/src/domain/units/catalog.rs`, deviendra `169.254.1.3` sous Linux.

### Ce que le pod en pasta voit, et qui le voit

Mesuré avec un conteneur `cp` sur le réseau `podman` par défaut, publiant `127.0.0.1:21001`, et un second pod `bench-br` sur le bridge `fadogen`, publiant `127.0.0.1:20002`.

| Client              | Cible                                                  | Résultat             |
| ------------------- | ------------------------------------------------------ | -------------------- |
| Membre du pod pasta | `cp` par son IP de bridge, `10.88.0.5`                 | `Connection refused` |
| Membre du pod pasta | le pod `bench-br` par son IP de bridge, `10.89.0.3`    | `Connection refused` |
| Membre du pod pasta | `169.254.1.3:21001`, port publié de `cp`               | `cp`                 |
| Membre du pod pasta | `169.254.1.3:20002`, port publié de l'autre pod        | `br-pod`             |
| Membre du pod pasta | `169.254.1.3:22`, le sshd de l'hôte                    | bannière `SSH-2.0`   |
| `cp`, sur le bridge | l'adresse de l'hôte en 8080, port interne du pod pasta | `Connection refused` |
| `cp`, sur le bridge | l'adresse de l'hôte en 20001, port publié du pod pasta | `Connection refused` |

Lecture : aucun chemin de conteneur à conteneur n'existe, dans aucun sens, et `isolate` n'y est pour rien puisque le pod n'est sur aucun bridge. En revanche la passerelle ouvre au pod tout le loopback de l'hôte, ports publiés des autres pods compris. C'est la situation de macOS, où `host.containers.internal` mène au `127.0.0.1` du Mac, et c'est le non-objectif écrit par l'amendement de #152 : le pod n'est pas une frontière de sécurité.

### Voie écartée, chiffrée : garder le bridge

Pour que le découpage n'ait pas à la rouvrir. Un pod sur `fadogen.network`, réseau en `isolate=strict`, ne joint l'hôte par aucune adresse :

```
host.containers.internal:8025 -> Connection refused
169.254.1.3:8025              -> download timed out
10.89.0.1:8025                -> Connection refused
```

Il le joint dès que la configuration Podman de l'utilisateur porte l'option, dans `~/.config/containers/containers.conf` :

```toml
[network]
pasta_options = ["--map-host-loopback", "169.254.1.3"]
```

Après l'arrêt de tous les conteneurs de bridge, condition pour que le pasta partagé de `rootless-netns` reparte avec l'option, les cinq ports répondent en `169.254.1.3`, pair vu en `127.0.0.1`, et le réseau garde `{"isolate":"strict"}`. Le fichier retiré et les pods relancés, `169.254.1.3:8025` retombe en timeout.

Son prix : elle écrit dans la configuration Podman de l'utilisateur, ce que [la note de la passerelle](host-gateway-from-pods.md) donnait pour l'avantage de pasta, « sans toucher la configuration Podman de l'utilisateur », elle ouvre le loopback de l'hôte à tous ses conteneurs de bridge et pas aux seuls pods de Fadogen, et elle ne prend effet qu'une fois tous ses conteneurs de bridge arrêtés. Son gain : le rendu actuel, qui suffixe tout réseau de pod en `.network`, et l'isolation de #146 restent tels quels. La voie pasta garde l'avantage : tout tient dans le fichier `.pod`.

### Linger

Sans linger, fermer la dernière session arrête le manager utilisateur et tout ce qu'il porte :

```sh
loginctl disable-linger; podman pod ps   # bench-br Running, bench-web Running, 09:30:28
# session SSH fermée, puis depuis l'agent invité de Tart, hors session, 20 s plus tard :
loginctl show-user admin -p State        # State=closing
pgrep -u admin -c conmon                 # 0
```

À la connexion suivante le journal de `user@1000.service` montre un nouveau manager, et les pods portant `[Install]` repartent de zéro, `Running 2 seconds ago`.

Un utilisateur non privilégié active son propre linger, sans `sudo` :

```sh
pkaction --verbose --action-id org.freedesktop.login1.set-self-linger
#   implicit any:      yes
#   implicit inactive: yes
#   implicit active:   yes
loginctl enable-linger                   # rc=0
loginctl show-user admin -p Linger       # Linger=yes
ls -l /var/lib/systemd/linger/           # -rw-r--r-- 1 root root 0 … admin
```

Réserve : `admin` est sudoer sur cette image, mais la commande n'a pas demandé `sudo` et la règle polkit vaut `yes` pour `any`. Une distribution qui durcit cette règle ferait échouer le geste, non mesuré.

### Boot

Redémarrage par `sudo systemctl reboot` dans la VM, prouvé par le `boot_id`, et état relevé par l'agent invité de Tart, sans ouvrir de session :

```
boot_id avant: 9cd4a0f2-5fa1-494c-aa71-eaaaad3d0123
boot_id après: 3e51e8b7-c7d3-4b05-8639-8594afc23ab0
State=lingering  Linger=yes
bench-br Running
bench-web Running
```

Les deux `.pod` portant `[Install] WantedBy=default.target` sont revenus seuls, celui en pasta comme celui sur le bridge. Après ce boot, `169.254.1.3:8025` répond depuis le membre, `127.0.0.1:20001` et `127.0.0.1:20002` répondent depuis l'hôte, et le réseau lit toujours `{"isolate":"strict"}`.

Rôle de `podman-user-wait-network-online.service`. Chaque service généré le porte en `Wants=` et `After=`. C'est un oneshot, `TimeoutStartSec=90s`, qui boucle sur `systemctl is-active network-online.target`. Sur cette image la cible système est active, tirée par `cloud-config.service` et `cloud-final.service` de cloud-init, et l'attente dure 4 ms. Cible arrêtée à la main, par `sudo systemctl stop network-online.target`, puis service d'attente relancé :

```
start du pod: 90.281 s     rc=0
demo-pod.service: active
podman-user-wait-network-online.service: failed, Result=timeout
```

Le pod démarre quand même, `Wants=` n'étant pas `Requires=`, mais après 90 s. Un poste Debian dont aucun service ne tire `network-online.target` paierait ces 90 s à chaque boot. C'est le défaut que la [qualification du 2026-09-12](local-qualification-2026-09-12.md) a corrigé côté serveur par un rôle Ansible en root ; sur le poste de l'utilisateur, Fadogen n'a pas root. Qui tire la cible sur un poste de bureau, NetworkManager ou autre, n'est pas mesuré ici.

### Démarrage à froid

Pod réaliste, trois membres, images déjà tirées, dossier de projet monté au même chemin, volume de base vide au premier passage.

| Mesure                                                                 | Durée                       |
| ---------------------------------------------------------------------- | --------------------------- |
| `systemctl --user start demo-pod.service`, premier start               | 0,22 s                      |
| HTTP prêt sur le port publié, FrankenPHP                               | moins de 1 s après          |
| MariaDB prête, volume vide, initialisation comprise                    | au 9e essai espacé de 0,5 s |
| Après reboot, `systemd-analyze --user blame` : `demo-pod.service`      | 668 ms                      |
| Après reboot : `demo-php.service`, `demo-db.service`                   | 379 ms, 238 ms              |
| Après reboot : MariaDB `ready for connections`, volume déjà initialisé | 0,8 s après son `Started`   |
| Tirage de `mysql:8.4.11`, 832 Mo, hors service, sur le lien du banc    | 5,8 s                       |

Le `TimeoutStartSec` par défaut, relevé à `1min 30s` sur le pod et sur chaque membre par `systemctl --user show demo-pod.service demo-php.service -p TimeoutStartUSec`, est loin : un service Quadlet est « démarré » dès que conmon le notifie, pas quand l'application est prête. Le seul moyen mesurable de l'approcher est de laisser un membre tirer son image dans son propre `ExecStart`, sur un lien lent. Le pré-tirage des images, que l'ADR 0025 rend par projet, l'écarte. Sur Fedora 42 le même défaut vaut `45s`, relevé par la même commande.

### `isolate`, sous le netavark de la 5.4

Quatre conteneurs, chacun servant une ligne HTTP : `cf` sur `fadogen`, `cp` sur le réseau `podman` par défaut, `cu` sur un bridge utilisateur sans option, `cs` sur un bridge utilisateur en `isolate=true`. Sonde par `podman exec <client> wget -T 2 -q -O - http://<ip du pair>/`.

| Réseau `fadogen` créé avec | `cf` vers `cp` | `cf` vers `cu` | `cf` vers `cs` | `cp` vers `cf` | `cu` vers `cf` | `cs` vers `cf` | `cf` vers Internet |
| -------------------------- | -------------- | -------------- | -------------- | -------------- | -------------- | -------------- | ------------------ |
| aucune option              | répond         | répond         | répond         | répond         | répond         | répond         | ok                 |
| `-o isolate=true`          | répond         | répond         | timeout        | répond         | répond         | timeout        | ok                 |
| `-o isolate=strict`        | timeout        | timeout        | timeout        | timeout        | timeout        | timeout        | ok                 |

C'est l'écart que l'amendement de #146 tenait des sources : `true` ne bloque qu'entre réseaux qui portent l'option et laisse ouvert le réseau `podman` par défaut, `strict` bloque tout autre réseau, dans les deux sens. Un `-o isolate` nu stocke `{"isolate":"false"}`, mesuré aussi.

### Forme de `podman network inspect`

Ce que lit `PodmanPort::network_options`, dans `src-tauri/src/infra/podman/mod.rs` :

```sh
podman network inspect fadogen           # réseau absent
# stdout: []
# stderr: Error: network fadogen: unable to find network with name or ID fadogen: network not found
# rc=125
podman network inspect fadogen | jq -c '.[0] | {has_options: has("options"), options}'
# sans option:       {"has_options":false,"options":null}
# isolate=strict:    {"has_options":true,"options":{"isolate":"strict"}}
```

Le champ `options` est bien omis quand il est vide, et stderr contient `network not found` : les deux faits que le code lit, avec l'échec de la commande, dont il ne regarde pas le code. Fedora 42 et Podman 5.8.2 rendent la même sortie pour le réseau absent.

### Recréation du réseau

Jouée à la main dans l'ordre de `remove_diverging_network`, `src-tauri/src/domain/services/mode/units.rs`, qui dépose le fichier avant toute suppression, commit `d05cc053`. Départ : `fadogen.network` sans `Options=`, un pod `bench-br` sur ce réseau, et `inspect` qui lit `{"has_options":false}`.

Dépendances générées, par `systemctl --user cat` :

```
bench-br-pod.service:     Requires=fadogen-network.service   After=fadogen-network.service
fadogen-network.service:  Type=oneshot  RemainAfterExit=yes  ExecStart=/usr/bin/podman network create --ignore fadogen
```

Aucun `ExecStop` : le service crée et ne supprime jamais, comme lu.

| Geste                                                                            | Résultat                                                                                                                         |
| -------------------------------------------------------------------------------- | -------------------------------------------------------------------------------------------------------------------------------- |
| Arrêt du seul `fadogen-network.service`, pod debout                              | `bench-br-pod.service=inactive`, le pod est emporté par `Requires=` ; le réseau Podman, lui, existe toujours                     |
| `podman network rm fadogen`, un conteneur tiers attaché                          | `Error: "fadogen" has associated containers with it. Use -f to forcibly delete containers and pods: network is being used`, rc=2 |
| Dépôt du fichier avec `Options=isolate=strict`, puis `daemon-reload`, pod debout | pod et service du réseau restent `active`, `inspect` lit encore `null`                                                           |
| `podman network rm fadogen`, pod debout                                          | même refus, rc=2                                                                                                                 |
| `systemctl --user stop bench-br-pod.service fadogen-network.service`             | rc=0, les deux `inactive`                                                                                                        |
| `podman network rm fadogen`, sans forcer                                         | rc=0, puis `inspect` rc=125                                                                                                      |
| `systemctl --user start bench-br-pod.service`                                    | 0,2 s, pod, membre et service du réseau `active`                                                                                 |
| `podman network inspect fadogen`                                                 | `{"isolate":"strict"}`, et `127.0.0.1:20002` répond                                                                              |
| `systemctl --user stop` d'un service inconnu                                     | `Unit nope-network.service not loaded.`, rc=5, ce que `StopTolerance::AcceptNotLoaded` tolère                                    |

Tout est conforme à ce que le code suppose. Le refus de `network rm` sort en code 2 et non 125, sans conséquence pour `require_success`.

Le résidu assumé par l'amendement de #146, rejoué là où le code le rencontre, pods déjà arrêtés et conteneur tiers toujours attaché :

```
systemctl --user stop bench-br-pod.service fadogen-network.service   # rc=0
podman network rm fadogen                                            # même refus, rc=2
systemctl --user start bench-br-pod.service                          # rc=0, pod et service du réseau active
podman network inspect fadogen | jq -c '.[0].options'                # null, et 127.0.0.1:20002 répond
```

Le pod relancé retrouve l'ancien réseau, sans l'option, et sert. Le tiers retiré, la passe suivante supprime le réseau, rc=0, et `inspect` lit `{"isolate":"strict"}`.

### Les deux nuances de la 5.4

- `Restart=on-failure` : le service généré d'un `.pod` le porte d'office, relevé par `systemctl --user show bench-web-pod.service -p Restart`. Fedora 42 et Podman 5.8.2 le portent encore, par la même commande sur `demo-pod.service`, voir en tête de note. Le rendu de `PodUnit`, `src-tauri/src/domain/units/quadlet.rs`, n'écrit aucune section `[Service]`, donc Fadogen n'a aucun `Restart=` que ce défaut écraserait : sans effet, comme le dit l'amendement de l'ADR 0004.
- `podman quadlet` : `Error: unrecognized command`, rc=125 en 5.4.2, présent en 5.8.2. Fadogen dépose des fichiers et n'appelle aucune sous-commande : sans effet.

## Fedora 42, SELinux

Versions relevées : Fedora Linux 42 Cloud Edition, noyau `6.14.0-63.fc42.aarch64`, Podman `5.8.2-1.fc42`, netavark `1.17.2-1`, aardvark-dns `1.17.1-1`, pasta `passt 0^20260120.g386b5f5-1`, crun `1.27.1-1`, conmon `2.1.13-1`, container-selinux `2.247.0-1`, selinux-policy `42.24-1`, systemd `257.3-7`. SELinux `Enforcing`. L'image livrait Podman 5.4.1, monté en 5.8.2 par `dnf upgrade`, ce que ferait un poste tenu à jour.

### Ce qui se rejoue à l'identique

Mêmes fichiers et mêmes commandes que la section Debian, sorties relevées ci-dessous. Linger activé sans `sudo`, même règle polkit. Dépôt relu au `daemon-reload`. Pod en `Network=pasta:--map-host-loopback,169.254.1.3` : les cinq ports répondent, pair vu en `127.0.0.1`, `host.containers.internal` refusé en `169.254.1.2`, port publié sur le seul `127.0.0.1`. `isolate=strict` : `cf` et `cp` en timeout dans les deux sens. Reboot prouvé par le `boot_id`, de `b2bec4bf…` à `da0696b4…`, pods revenus sans session, `podman-user-wait-network-online.service` en 4 ms, aucun refus AVC depuis le boot. `network-online.target` y est active, tirée par `cloud-config.service` et `cloud-final.service` de cloud-init, lu par `systemctl list-dependencies --reverse network-online.target`.

```
loginctl enable-linger                       # rc=0, Linger=yes, implicit any: yes
169.254.1.3:8025 -> native-mailpit-ui        # et 1025, 8080, 8108, 3900 de même
host.containers.internal:8025 -> Connection refused, résolu 169.254.1.2
127.0.0.1:20001 -> web-pod                   # ss: 127.0.0.1:20001
reverb:8080 peer=('127.0.0.1', 56408)
cf -> cp : download timed out                # isolate=strict, et cp -> cf de même
boot_id avant: b2bec4bf-b82e-4bc1-a65d-b42b67810258
boot_id après: da0696b4-573f-443d-b9fb-64b94b128362
bench-web Running, demo Running              # State=lingering, sans session
AVC depuis le boot: 0                        # ausearch -m avc -ts boot
```

### Montage au même chemin

Projet de banc de 20 449 entrées sous `~/Sites/demo`, dont un `vendor` de 20 000 fichiers, suivi par git. Label de départ : `unconfined_u:object_r:user_home_t:s0`.

| Montage                                  | Résultat                                                                                                                             |
| ---------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------ |
| `-v $P:$P`, sans label                   | lecture et écriture refusées, AVC `denied { write } … scontext=…container_t… tcontext=…user_home_t`                                  |
| `-v $P:$P:z`                             | lecture et écriture passent, tout l'arbre passe en `system_u:object_r:container_file_t:s0`                                           |
| `-v $P:$P:Z`, deux conteneurs à la suite | l'arbre prend les catégories du dernier venu, `s0:c54,c743` puis `s0:c460,c517`, et le premier conteneur perd l'accès à ses fichiers |
| `--security-opt label=disable`           | lecture et écriture passent, aucun label ne change                                                                                   |

Le relabel `:z` est donc nécessaire, et `:Z` est exclu : il réserve le contenu à un seul conteneur, alors que plusieurs gestes montent le même projet.

Coût du relabel, chaque run étant `podman run --rm … alpine true` :

| Run                                          | Durée   |
| -------------------------------------------- | ------- |
| référence, sans volume                       | 0,305 s |
| volume sans label                            | 0,310 s |
| premier `:z`, 20 000 fichiers à relabelliser | 0,366 s |
| second `:z`, arbre déjà labellisé            | 0,315 s |
| `restorecon -RF` de retour, pour comparaison | 0,255 s |

Soit environ 60 ms pour 20 000 fichiers sur le disque virtuel du banc : négligeable. Non mesuré : un `vendor` plus `node_modules` de plusieurs centaines de milliers de fichiers sur un disque mécanique.

Effet côté hôte, après `:z` :

- git : `git status` côté hôte en 0,06 s, aucun fichier vu comme modifié, les labels n'étant pas suivis. git depuis le membre n'est pas mesuré, l'image PHP n'ayant pas de binaire `git`.
- Éditeur : aucun éditeur réel n'a tourné. L'hôte, en `unconfined_t`, écrit toujours dans l'arbre, et un fichier créé sur place hérite de `container_file_t`.
- Piège : un fichier déplacé depuis un autre dossier garde son label d'origine, `user_tmp_t` au banc, et le pod ne le lit pas, `Permission denied`, jusqu'au prochain démarrage d'un conteneur en `:z`, qui le relabellise. Un fichier copié ou créé n'a pas ce défaut.
- Résidu : l'arbre reste en `container_file_t` après le retour au natif. Aucun effet mesuré sur un processus `unconfined_t`.

En forme Quadlet, `Volume=<chemin>:<chemin>:z` dans le membre d'un pod en pasta et en `UserNS=keep-id:uid=33,gid=33` : FrankenPHP sert la page, PHP écrit dans le projet, le fichier créé appartient à l'uid 1000 en `container_file_t`, zéro AVC.

## Écriture dans le projet : l'uid 33

Mesuré sur Debian, sans SELinux, donc indépendant du label. Le membre PHP tourne en `uid=33(www-data)`.

Sans `UserNS=`, la carte des uid est `0 → 1000`, `1.. → 100000..` : l'uid 33 du conteneur est le sous-uid 100032 de l'hôte, et le projet appartient à l'uid 1000.

```sh
podman exec demo-php sh -c "echo x > $P/public/w.txt"
# sh: 1: cannot create /home/admin/Sites/demo/public/w.txt: Permission denied
```

Deux corrections mesurées :

| Correction                                        | PHP écrit, fichiers en uid 1000 sur l'hôte | Prix mesuré                                                                                                                                                                                                                                                                              |
| ------------------------------------------------- | ------------------------------------------ | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `UserNS=keep-id:uid=33,gid=33` dans le `.pod`     | oui                                        | l'espace de noms est celui du pod : tout membre sans `User=` tourne alors en uid 33. MariaDB échoue, `Can't create/write to file './ddl_recovery.log' (Errcode: 13)`, sauf volume monté en `:U`, et son client local n'est plus `root` : `Access denied for user 'www-data'@'localhost'` |
| `User=0:0` sur le seul membre PHP, sans `UserNS=` | oui                                        | FrankenPHP tourne en root du conteneur, qui est l'uid 1000 de l'hôte ; MariaDB et Redis inchangés, prêts comme avant                                                                                                                                                                     |

`UserNS=` existe pour un `.pod` en 5.4.2, lu dans le `podman-systemd.unit(5)` installé. Le second prix de `keep-id` pèse sur la Copie des données, qui administre le membre par son socket local en `root`, comportement du code non relu pour ce banc et à vérifier par le ticket. Le banc ne tranche pas : il n'a essayé ni un `User=` explicite sur chaque membre de base sous `keep-id`, ni les gestes de copie sous l'une ou l'autre voie.

## Non mesuré

- Ubuntu 26.04 LTS et Fedora 43, faute d'image Tart. Rien ici ne dit qu'AppArmor sous Ubuntu laisse passer le montage et pasta.
- Un poste de bureau : qui tire `network-online.target`, et une règle polkit durcie pour le linger. Played since by [the Ubuntu 26.04 bench](container-mode-ubuntu-2604-bench.md), then on Debian and Fedora desktops in [its section 5](container-mode-ubuntu-2604-bench.md#5-x86_64-and-the-debian-and-fedora-desktops).
- De vrais Mailpit, Reverb, Typesense et Garage, et un envoi SMTP de bout en bout.
- La Copie des données, le Proxy local et l'app elle-même sous Linux : le banc n'a lancé aucun code de Fadogen.
- x86_64 : les deux VM sont arm64. Played since on hosted runners: see [the Ubuntu 26.04 note](container-mode-ubuntu-2604-bench.md#5-x86_64-and-the-debian-and-fedora-desktops).

## Pièges du banc

- `alpine:3.22` n'a pas de `httpd`. Un membre dont la commande échoue sort, et la politique `--exit-policy=stop` des pods Quadlet ferme alors le pod entier : un pod qui disparaît sans erreur visible vient d'abord de là.
- Un membre dont le PID 1 est une boucle `sh` ignore SIGTERM, est tué à 10 s, et son service finit `failed` en code 137 à chaque arrêt du pod. Sans conséquence : `drive_network_removal` écarte déjà les services `failed` comme les `inactive` des pods à arrêter.
- `ausearch` lit l'entrée standard quand elle n'est pas un terminal et avale le reste d'un script passé par `ssh … bash -s` : lui donner `</dev/null`.
- Debian 13 n'a pas `/usr/bin/time`. Le mot-clé `time` de bash écrit sur stderr, qui se mêle mal à stdout à travers SSH : capturer la durée dans une variable.
- Un `sleep` tenu par l'agent invité de Tart n'est pas une session logind : c'est ce qui permet d'observer la VM une fois la dernière session fermée.
