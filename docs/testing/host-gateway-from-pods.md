# Passerelle hôte depuis les pods, sur les trois OS

Banc du 2026-09-15 pour l'ADR 0025. Question : un service natif lié au seul `127.0.0.1` de l'hôte est-il joignable depuis un pod, et à quelle adresse ? macOS et Linux ont été mesurés, Windows est documenté à partir des conclusions des mainteneurs Podman.

## macOS

### Banc

- macOS 27.0, Podman 6.0.2, rootless, netavark 2.0.0, noyau 7.1.3 Fedora 44, `UserModeNetworking: true`.
- Deux Machines, l'une après l'autre puisque Podman n'en active qu'une à la fois : `podman-machine-default` en libkrun, puis une Machine jetable `fadogen-exp-applehv` créée avec `CONTAINERS_MACHINE_PROVIDER=applehv`, sans toucher `containers.conf`, supprimée après le banc.
- Côté hôte, un script Python qui écoute sur `127.0.0.1` seulement, ports 8025, 1025, 3306 et 8080, répond une ligne HTTP portant le nom du port et journalise l'adresse du pair.
- Côté Machine, `alpine:3.22` pour `wget` et `nc`.

### Résolution dans un conteneur

`/etc/hosts` d'un conteneur contient `192.168.127.254 host.containers.internal host.docker.internal`. `gateway.containers.internal` résout en `192.168.127.1`. Dans la VM, la route par défaut passe par `192.168.127.1` et l'hôte gvproxy est `192.168.127.254`.

### Résultats

| Client                                               | Cible                                                     | Résultat                                                      |
| ---------------------------------------------------- | --------------------------------------------------------- | ------------------------------------------------------------- |
| Conteneur simple, réseau `podman`                    | `host.containers.internal` 8025, 1025, 3306, 8080         | les quatre répondent                                          |
| Membre d'un pod sur un réseau nommé `fadogen-exp`    | `host.containers.internal` 8025, 1025                     | répondent, résolution présente dans le pod                    |
| Membre d'un pod dont un autre membre écoute sur 3306 | `host.containers.internal:3306` puis `127.0.0.1:3306`     | l'hôte répond `native-mariadb`, le pod répond `db-inside-pod` |
| Hôte                                                 | `127.0.0.1:20002`, port publié du pod vers le membre 8080 | répond `web-pod`                                              |
| VM (`podman machine ssh`)                            | `192.168.127.254` 8025, 3306                              | répondent                                                     |

Sur la Machine applehv, mêmes gestes, mêmes résultats : même entrée `/etc/hosts`, les quatre ports depuis un conteneur simple, 8025 et 1025 depuis un pod sur réseau nommé, 3306 depuis la VM.

Le journal côté hôte montre chaque connexion venant de `('127.0.0.1', <port éphémère>)` : gvproxy ouvre la connexion depuis l'hôte lui-même, un service qui ne lie que loopback n'a rien à changer.

### Lecture

- Mailpit, Reverb, Typesense et Garage natifs sont joignables depuis un pod sans publication de port ni changement de bind.
- Un service natif sur 3306 et un membre de pod sur 3306 ne se gênent pas, le membre ne publiant aucun port.
- Les deux providers macOS, libkrun et applehv, passent par gvproxy et exposent la même adresse hôte.

### Pièges du banc

- Un serveur lancé en tâche de fond par `&` dans l'outil Bash de l'agent est tué avant la fin de la commande ; le lancer en commande de fond dédiée.
- `wget` de BusyBox rend 0 même sur timeout quand il est suivi d'un `| head` : lire la sortie, pas le code.
- Une variable shell portant une commande et ses options, `P="podman -c machine"`, n'est pas découpée par zsh : écrire les scripts de banc en bash.
- `podman machine start` refuse une seconde VM active : arrêter la Machine par défaut le temps du banc, la redémarrer ensuite.

## Linux

### Banc

- VM Tart `ghcr.io/cirruslabs/debian:trixie`, arm64, Podman 5.4.2 des dépôts Debian, rootless, netavark, `pasta` comme réseau rootless, sans session systemd utilisateur ni linger, ce qui n'affecte que les avertissements cgroup.
- Même serveur Python lié à `127.0.0.1` sur 8025, 1025 et 3306 dans la VM, même image `alpine:3.22`.

### Résultats

| Client                                                                      | Cible                                                                | Résultat                                               |
| --------------------------------------------------------------------------- | -------------------------------------------------------------------- | ------------------------------------------------------ |
| Conteneur rootless, réseau pasta par défaut                                 | `host.containers.internal`, résolu en `169.254.1.2`                  | `Connection refused` sur les trois ports               |
| Conteneur rootless                                                          | adresse de passerelle copiée de l'hôte                               | timeout, `--no-map-gw` est le défaut Podman            |
| Membre d'un pod sur un réseau bridge nommé                                  | `169.254.1.2`, `10.89.0.1`, passerelle                               | refusé ou timeout partout                              |
| Membre d'un pod créé avec `--network pasta:--map-host-loopback,169.254.1.3` | `169.254.1.3` 8025, 1025, 3306                                       | les trois répondent, pair vu en `127.0.0.1` par l'hôte |
| Même pod                                                                    | `127.0.0.1:8080` entre membres, `127.0.0.1:20001` publié vers l'hôte | répondent                                              |

`containers.conf(5)` le dit en toutes lettres : Podman passe `--no-map-gw` à pasta « to avoid direct access from container to host using the gateway address », et `--map-guest-addr 169.254.1.2` donne à `host.containers.internal` l'adresse de l'hôte vue de l'extérieur, qui ne porte pas ses services loopback.

### Lecture

- Sur Linux rootless, le loopback de l'hôte n'est joignable que par une correspondance pasta explicite. Un pod en réseau pasta la porte dans sa propre définition, `Network=pasta:--map-host-loopback,169.254.1.3` dans le fichier `.pod`, sans toucher la configuration Podman de l'utilisateur.
- L'adresse hôte est donc une constante par OS, `host.containers.internal` dans la Machine macOS, `169.254.1.3` choisie par Fadogen sur Linux, injectée par l'app dans l'environnement du membre PHP.
- Le pod en réseau pasta n'a plus de réseau bridge : Mailpit étant natif, aucune résolution de nom entre conteneurs n'est plus nécessaire.

## Windows

Non mesuré ici, Tart ne fait pas tourner Windows. Les faits viennent des issues Podman [#13966](https://github.com/containers/podman/issues/13966) et [#24660](https://github.com/containers/podman/issues/24660). Le mainteneur Windows de Podman y explique que WSL n'est pas un NAT classique : « you can't route to 127.0.0.1 on the windows system, but you can route to the internal vlan virtual adapter (called "vEthernet (WSL)") », et la réponse retenue par le rapporteur a été de lier le service Windows à cette adresse. Un utilisateur sur Podman 5.6.0 confirme en 2025 que `host.docker.internal` atteint l'hôte « only so long as they aren't listening to only 127.0.0.1 ». Le mode `networkingMode = mirrored` de WSL rend `localhost` partagé mais reste rapporté défaillant avec Podman par plusieurs utilisateurs de la même issue.

Conséquence pour la carte Windows : en provider WSL, les services natifs de Fadogen doivent écouter aussi sur l'adresse `vEthernet (WSL)`, dont l'IP change au démarrage, ou l'app choisit le provider Hyper-V, qui passe par gvproxy comme macOS. À vérifier sur une machine Windows avant de trancher.
