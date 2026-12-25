# Banc du code du mode conteneur sous Linux

Banc du 2026-09-18 pour l'issue #192, neuvième ticket du milestone « Mode conteneur Linux ». Le [banc de #147](container-mode-linux-rootless.md) n'avait lancé aucun code de Fadogen : il jouait des fichiers Quadlet écrits à la main. Celui-ci joue le code porté par #184 à #191, sur une VM Debian 13 puis une VM Fedora 42, avant l'ouverture du portail par #193. Il ne rejoue pas ce que #147 a mesuré.

Chaque affirmation porte sa commande et sa sortie. Ce qui est lu et non mesuré est nommé comme tel, et chaque mesure du ticket est rendue passée, échouée ou non jouée dans le [tableau des mesures](#mesures).

## Running the bench

The bench runs on disposable Incus VMs, x86_64, on GitHub-hosted runners: the
`linux-code` jobs of `.github/workflows/vm-benches.yml`, one per distribution,
dispatched on a branch or started by a pull request that touches the crate
under `src-tauri/`, upload the driver's logs as artifacts. On any Linux host with KVM,
prepared once by `sudo scripts/testing/setup-incus-host.sh`, the same driver runs
through `make test-linux-bench LINUX_BENCH_DISTRO=debian`, `fedora`, `ubuntu` or
`ubuntu-desktop`. The images are `images:debian/13/cloud`,
`images:fedora/45/cloud`, `images:ubuntu/26.04/cloud` and
`images:ubuntu/26.04/desktop`. The Fedora image ships no SELinux policy:
`scripts/testing/disposable_vm.py` installs the targeted one, relabels the disk
and boots the VM enforcing before the bench starts, as a stock Fedora runs.
Since issue #477 it also has Podman retry a failed image download ten times, ten
seconds apart, on every distribution: Docker Hub's CDN resets a download from
the runners now and then, and the drop-in under `/etc/containers/containers.conf.d/`
reaches the bench's own pulls and the app's alike. The measures below were taken
before that, on the arm64 Tart VMs each section names.

Since issue #445 a fourth project, `bench86`, makes the whole round trip on
PHP 8.6, the others on 8.4: the held native services install both lines. Since
issue #452, once `bench86` runs in its pod the bench removes the native 8.6,
checks the project keeps its line, and fails unless the plan of its way back
installs 8.6 again. Since issue #463, in between, it runs `php` through the shim
from `app/` in `bench86`, the host holding no 8.6 at that point, and fails
unless the PHP member of the pod answers, on 8.6 and in that same directory.
Every project of the round trip also runs a test with `RefreshDatabase` through
the shim, once its pod has written a row. The bench fails unless that test runs
on the SQLite in memory a stock `phpunit.xml` names, and unless the rows of the
development database are all there after it. The way back is the app's own
gesture, which only writes to instances its own process runs and starts the ones
it needs: `return-to-native.sh` has the holder give the native services up
before it, and hold them again for the reads that follow. The driver fails when a read from a pod does not come from the PHP line of its
project, or does not report OPcache on, `opcache.validate_timestamps` at 1 and
`opcache.revalidate_freq` at 0 as issue #481 renders them. The read
through the Proxy local sends a forged `CF-Connecting-IP` and
`X-Forwarded-For`, and fails unless `REMOTE_ADDR` is `127.0.0.1`, the address
of the Proxy local's own client, as PHP-FPM gets it natively (issue #457). A
request straight to the pod's published port is logged beside it, with the
host as the pod's network presents it.

Two more projects live under a path that holds a space, `~/Sites/bench spaced`
and `~/Sites/bench octane`, with neither a database nor a cache of their own,
so each pod is the PHP member alone: issue #77 and the Octane path of ADR 0018
on the image the catalogue pins. `scripts/testing/linux-code-bench/spaced.sh`
enters each into the Container mode, then fails unless the route reports the
tree with its space and PHP 8.4. Under Octane it fails unless one worker served
two of sixteen requests, which a classic request, starting again from one,
never counts. After an edit of the route, the classic member must serve it at
once and Octane after the `octane:reload` the app drives. Each then returns to
native.

Back in the Native mode, `bench octane` is served by its own FrankenPHP, as
ADR 0028 decided. `scripts/testing/linux-code-bench/native-octane.sh` runs a
launch of the app that starts the server and the watcher of ADR 0018, and holds
them while the bench reads the project through the project file the Proxy local
imports, on the Caddy that `shared.sh` pinned. It fails unless one worker served
two of sixteen requests on PHP 8.4, both ports listen on `127.0.0.1` or `[::1]`
only, and an edit of the route is served once the watcher reloaded the workers.
Octane off must leave the ports closed and PHP-FPM serving each request from
one. Octane on again, then an entry into the Container mode, must leave the
ports closed while the pod runs, and the way back must stop the pod and start
the native server again.

Two projects are the official Laravel starters for Go and Rust, each cloned at
a pinned commit by `scripts/testing/linux-code-bench/compiled-tree.sh`, on
PostgreSQL 18 and Redis 8. `benchgo` is a bare clone with no `.env`, which the
first start writes. `benchrust` carries the `DATABASE_URL` its creation writes
and a native row for the entry to copy. `compiled.sh` enters each into the
Container mode and waits for the readiness the project page polls. It then
runs the migrations in the pod and fails unless the home page answers 200 and
the framework's own clients write and read a row and a Redis list. An edit
must show only after an explicit start compiles it, and the row written in the
pod must be in the native database after the return. On the hosted runners the
first build took 46 to 77 seconds for Go and 103 to 165 seconds for Rust, and the build
after an edit one to four seconds.

The native instance holds neither the database `benchgo` names nor the
`postgres` login its `.env` carries. The entry must pass without that database
(#761), and after the return the login must read, write and alter the table the
pod left (#762).

## Ouverture du portail par #193

Le 2026-09-18, [#193](https://github.com/fouteox/fadogen-app/issues/193) ouvre `supports_container_mode` à Linux dans le code, x86_64 comme aarch64, sans liste de distributions ni garde d'architecture. Le plancher Podman 5.4 et la sonde d'écriture sont les gardes d'un hôte que personne n'a mesuré, et un pod qui ne démarre pas attrape un pasta refusé. Windows et macOS Intel restent refusés. Le banc ne porte plus aucun correctif local à la VM : `open-portal.sh` et son étape sont supprimés, et l'arbre tourne tel que l'hôte l'envoie.

Distributions qualifiées, par ce banc et par celui de [#147](container-mode-linux-rootless.md), toutes deux en arm64 sur VM Tart :

| Distribution | Podman | Sécurité | Particularité                                      |
| ------------ | ------ | -------- | -------------------------------------------------- |
| Debian 13    | 5.4.2  | aucune   | le plancher, `getcap` hors du `PATH`               |
| Fedora 42    | 5.8.2  | SELinux  | no PHP prerequisite since fadogen-binaries#40      |
| Ubuntu 26.04 | 5.7.0  | AppArmor | serveur et poste de bureau, image bâtie localement |
| Fedora 45    | 6.2.1  | SELinux  | x86_64 on hosted runners only                      |

Non mesuré, et ouvert quand même :

- x86_64, toutes les VM étant arm64.

Since 2026-12-07 the hosted runs of the VM benches workflow play the bench on x86_64 for Debian 13, Fedora 45 and Ubuntu 26.04 server and desktop, at every pull request that touches the crate. The run of `main` of 2026-12-08 is quoted in [the Ubuntu 26.04 note](container-mode-ubuntu-2604-bench.md#5-x86_64-and-the-debian-and-fedora-desktops), with the Podman each distribution ships then.

Ubuntu 26.04, serveur et poste de bureau, s'ajoute le 2026-11-16 par le banc de [#194](https://github.com/fouteox/fadogen-app/issues/194), qui mesure aussi AppArmor, `network-online.target` sous NetworkManager et le refus du linger par une règle polkit durcie : voir [sa note](container-mode-ubuntu-2604-bench.md).

Fedora 42 needs no extra package for the native PHP since [fouteox/fadogen-binaries#40](https://github.com/fouteox/fadogen-binaries/pull/40): the PHP built by static-php-cli 3 links only the libraries of glibc, which its build checks and a stable Fedora container verifies. Before it, the PHP-FPM published for `linux-arm64` looked for `libcrypt.so.1`, which Fedora no longer ships by default, and the bench installed `libxcrypt-compat`. A native service that the dynamic loader refuses still returns the `missingSharedLibrary` error of [#208](https://github.com/fouteox/fadogen-app/issues/208), which names the service and the library.

L'étape qui prouvait le portail fermé, `linux_bench_main_keeps_the_portal_closed`, est remplacée par sa preuve inverse, `linux_bench_detects_an_available_engine` : sur l'arbre intact, un vrai Moteur au-dessus du plancher répond et plus rien ne bloque. Le geste réel qui suivait le refus n'a plus d'objet, les entrées du banc le jouant sur les trois projets.

Rejeu du 2026-09-18 sur l'arbre du commit `9538d2ff`, par `make test-linux-bench LINUX_BENCH_DISTRO=debian` puis `fedora`, une VM jetable à la fois, 4 vCPU et 12 Gio, pilote sorti en 0 les deux fois. L'arbre part de l'hôte par `rsync` et tourne tel quel.

```
# Debian 13
== the Engine is detected available
[bench] detect PodmanStatus { installed: true, version: Some("5.4.2"), minimum_version: "5.4", platform_supported: true, probe_error: None, unavailable_reason: None }
test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 1243 filtered out; finished in 0.76s
# Fedora 42
[bench] detect PodmanStatus { installed: true, version: Some("5.8.2"), minimum_version: "5.4", platform_supported: true, probe_error: None, unavailable_reason: None }
```

| Geste                              | Debian 13 | Fedora 42 |
| ---------------------------------- | --------- | --------- |
| Entrée, MariaDB 12 et Redis 8      | 28,6 s    | 33,3 s    |
| Retour au natif                    | 7,8 s     | 9,0 s     |
| Entrée, MySQL 9 et Valkey 9        | 35,8 s    | 38,8 s    |
| Retour au natif                    | 9,9 s     | 11,0 s    |
| Entrée, PostgreSQL 18 et Redis 8   | 17,9 s    | 25,7 s    |
| Retour au natif                    | 8,4 s     | 10,9 s    |
| Réentrée de MariaDB 12             | 16,0 s    | 16,4 s    |
| Passe de lancement après le reboot | 115 ms    | 111 ms    |

Chaque geste rend `Ok(())`, tirage des images compris à la première entrée, et la passe de lancement rend `None`, `linger_warning=None` et `network_online_warning=None`. La sonde d'écriture passe sur l'arbre du projet et refuse l'arbre de root, par `Permission denied` sous Debian et par le `lsetxattr` du relabel sous Fedora, qui rend `AVC today: 0`. La suite entière du crate rend sur les deux distributions `1223 passed; 1 failed; 20 ignored`, le seul échec étant celui de `vp::watcher`, issue [#214](https://github.com/fouteox/fadogen-app/issues/214).

Décisions portées par les défauts que le banc a ouverts : [#203](https://github.com/fouteox/fadogen-app/issues/203) à [#207](https://github.com/fouteox/fadogen-app/issues/207) sont corrigées et fermées, [#208](https://github.com/fouteox/fadogen-app/issues/208) et [#209](https://github.com/fouteox/fadogen-app/issues/209), qui ne bloquaient pas l'ouverture, sont corrigées à leur tour, la seconde au [rejeu pour #209](#rejeu-pour-209), [#214](https://github.com/fouteox/fadogen-app/issues/214), l'échec de `vp::watcher` sous Linux, est corrigée au [rejeu pour #214](#rejeu-pour-214) et étrangère au mode conteneur.

## Rejeu pour #203 et #204

Rejeu du 2026-09-18, sur la branche qui corrige [#203](https://github.com/fouteox/fadogen-app/issues/203) et [#204](https://github.com/fouteox/fadogen-app/issues/204), par `make test-linux-bench` d'un seul tenant, une VM jetable par distribution, 4 vCPU et 12 Gio, `rustc` étant tué à 6 Gio quand la suite entière du crate compile. Aucun contournement : à cette date le portail était le seul correctif local à la VM, et [#193](#ouverture-du-portail-par-193) l'a retiré depuis. Les mesures de #192 plus bas restent celles de leur jour, contournements compris.

Le correctif est une attente partagée, `mode::member_wait::settled` : tant que le membre répond `activating`, `is-active` est relu toutes les 250 ms, dans la borne du `TimeoutStartSec` que son Unit écrit. `database::finish` l'appelle pour le membre base, et la copie vers le conteneur pour le membre où elle s'exécute, base ou cache.

### La fenêtre réelle de #204

Le corps de l'issue nommait le serveur du membre. La fenêtre est avant lui : `podman exec` part contre un conteneur qui n'existe pas encore. `exec-gap.sh`, depuis le `start` du pod, lance `echo 'exit 0' | podman exec -i fadogen-benchmaria-db sh -s` à côté de `systemctl --user is-active fadogen-benchmaria-db.service`.

```
# Debian 13, Podman 5.4.2
315 ms unit=activating exec rc=125 Error: no container with name or ID "fadogen-benchmaria-db" found: no such container
737 ms unit=activating exec rc=0
# Fedora 42, Podman 5.8.2
296 ms unit=activating exec rc=125 Error: no container with name or ID "fadogen-benchmaria-db" found: no such container
390 ms unit=activating exec rc=125 Error: no container with name or ID "fadogen-benchmaria-db" found: no such container
467 ms unit=activating exec rc=125 Error: no container with name or ID "fadogen-benchmaria-db" found: no such container
810 ms unit=activating exec rc=0
```

Rejouée à la main trois fois sur Debian, mêmes lignes à 281, 286 et 296 ms puis `rc=0` vers 700 ms. L'`exec` porte avant que l'Unit lise `active` : attendre `active` est une condition sûre et un peu large, de l'ordre de 300 ms au vu de `ready-gap.sh`. Le serveur dans le membre reste l'affaire du `ready_loop` de chaque script.

### Entrées et retours, sans contournement

| Projet                                | Debian, entrée | Debian, retour | Fedora, entrée | Fedora, retour |
| ------------------------------------- | -------------- | -------------- | -------------- | -------------- |
| MariaDB 12 et Redis 8                 | 29,9 s         | 9,0 s          | 31,5 s         | 9,1 s          |
| MySQL 9 et Valkey 9                   | 34,3 s         | 10,9 s         | 38,9 s         | 11,9 s         |
| PostgreSQL 18 et Redis 8              | 19,1 s         | 7,4 s          | 27,1 s         | 10,2 s         |
| MariaDB 12, réentrée, pod déjà déposé | 16,2 s         |                | 15,6 s         |                |

Chaque geste rend `Ok(())`, tirage des images compris à la première entrée. Les trois projets rendent depuis le pod puis depuis le natif les lignes de [Copie des données](#copie-des-données-dans-les-deux-sens), la ligne et la clé écrites dans le pod revenues au natif. La réentrée est le cas de #204, qui rendait `the target could not be saved` en 738 ms : le reçu de la base y est tenu pour à jour d'après le code, les identifiants n'ayant pas changé, sans avoir été lu sur la VM. La passe de lancement après reboot rend `None` en 127 ms sous Debian et 103 ms sous Fedora, `AVC today: 0`.

La suite entière du crate, portail fermé, rend sur les deux distributions `1213 passed; 1 failed; 20 ignored`. Le seul échec est `vp::watcher::tests::installing_a_version_by_hand_emits_one_env_changed_event`, `left: []` contre `["vp:env-changed"]`, étranger au mode conteneur.

Le sens du retour au natif n'a pas été mesuré pour cette fenêtre : lu dans le code, tout membre qui ne lit pas `active` y passe par un `start` bloquant, ce qu'un test épingle. Un membre `activating` jusqu'à la borne de 90 s n'a pas été provoqué sur la VM, seuls les tests le jouent, horloge en pause.

## Rejeu pour #207

Rejeu du 2026-09-18 sur Debian 13 puis Fedora 42, sur la branche qui corrige [#207](https://github.com/fouteox/fadogen-app/issues/207), par `make test-linux-bench LINUX_BENCH_DISTRO=debian`, une VM jetable à 4 vCPU et 12 Gio. L'ajout de `/usr/sbin` au `PATH` est retiré de `bench-env.sh`, et aucun autre script du banc n'appelle `getcap`. Le seul `setcap` du pilote passe par `sudo`, dont le `secure_path` de Debian porte `/usr/sbin`, lu dans `/etc/sudoers` de la VM.

Le correctif cherche `getcap` dans les entrées absolues du `PATH`, puis dans `/usr/sbin` et `/sbin`. La lecture rend un `Result` : un outil introuvable, ou un `getcap` qui se plaint sur stderr en sortant en 0 comme le fait celui de libcap, remonte sous son propre `kind` d'erreur, et seule une capacité lue comme absente renvoie encore vers la PKI.

Relevé par la session SSH du pilote, `bench-env.sh` chargé, avant de relâcher la VM :

```
PATH=/home/admin/.cargo/bin:/usr/local/bin:/usr/bin:/bin:/usr/games
getcap: not in the PATH
/home/admin/fadogen-bench/app/bin/caddy cap_net_bind_service=ep
```

La passe de lancement après le reboot, sans ce `PATH` :

```
== launch pass after the reboot
[bench] launch pass in 120.359792ms: None
[bench] linger_warning=None
[bench] network_online_warning=None
test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 1241 filtered out; finished in 0.18s
ActiveEnterTimestamp=Fri 2026-09-18 18:37:15 UTC
```

Le reste du banc passe comme au [rejeu précédent](#rejeu-pour-203-et-204), pilote sorti en 0 : les trois entrées et retours, MariaDB 12, MySQL 9 et PostgreSQL 18, les services partagés et le proxy. La suite entière du crate rend `1221 passed; 1 failed`, le seul échec étant celui de `vp::watcher`, issue [#214](https://github.com/fouteox/fadogen-app/issues/214).

Fedora 42 rejouée le même jour sur le même arbre, pilote sorti en 0. `getcap` y vit dans `/usr/bin`, donc dans le `PATH` : le rejeu prouve que la résolution ne casse pas le cas qui marchait.

```
== launch pass after the reboot
[bench] launch pass in 94.247679ms: None
[bench] linger_warning=None
[bench] network_online_warning=None
```

La suite entière du crate y rend aussi `1221 passed; 1 failed`, le même échec de `vp::watcher`.

Le même relevé fait par `tart exec … sudo -u admin` aurait menti : `sudo` impose son `secure_path`, qui porte `/usr/sbin`. Le `PATH` d'un utilisateur se lit par la session SSH.

## Rejeu pour #209

Rejeu du 2026-09-18 sur Debian 13, sur l'arbre du commit `5b879e35` de la branche qui corrige [#209](https://github.com/fouteox/fadogen-app/issues/209), par `make test-linux-bench LINUX_BENCH_DISTRO=debian`, une VM jetable à 4 vCPU et 12 Gio, pilote sorti en 0. Le `pkill -o php-fpm` que `round-trip.sh` jouait avant chaque retour est retiré : le PHP-FPM laissé par le processus de test précédent est désormais l'affaire du nettoyage d'orphelin de l'app, qui remonte du processus lu sur le port à son maître avant de tuer.

Le premier retour ne croise aucun orphelin. Les deux suivants le croisent, la lecture du port y rend un worker, et le maître tombe au premier essai :

```
== return
[bench] log WARN [PHP-FPM 8.4] Port 9084 occupied by orphan PHP process (PID 31520), killing its master (PID 31517) (attempt 1)...
[bench] return in 10.145779555s: Ok(())
== return
[bench] log WARN [PHP-FPM 8.4] Port 9084 occupied by orphan PHP process (PID 33129), killing its master (PID 33127) (attempt 1)...
[bench] return in 7.396706354s: Ok(())
```

Le banc d'origine épuisait ses trois essais sur des workers et rendait `PortInUse`. Le reste du banc passe comme aux rejeux précédents : les trois entrées et retours, les services partagés et le proxy, la passe de lancement après le reboot. La suite entière du crate rend `1238 passed; 1 failed; 20 ignored`, le seul échec étant celui de `vp::watcher`, issue [#214](https://github.com/fouteox/fadogen-app/issues/214).

Non joué : Fedora 42, le chemin ne dépendant pas de la distribution, et le cas où la lecture du port rend le maître lui-même, que seul le test de la fonction pure tient. Le commit qui suit l'arbre joué ne fait que resserrer la visibilité du module.

## Rejeu pour #214

Rejeu du 2026-09-19 sur Debian 13, noyau `6.12.105+deb13-arm64`, sur l'arbre du commit `523688fd` de la branche qui corrige [#214](https://github.com/fouteox/fadogen-app/issues/214), par `make test-linux-bench LINUX_BENCH_DISTRO=debian` avec `FADOGEN_LINUX_BENCH_HOLD`, une VM jetable à 4 vCPU et 12 Gio, pilote sorti en 0. La suite entière du crate rend `1241 passed; 0 failed; 20 ignored` : le dernier échec sous Linux est tombé.

La trace est prise ensuite à la main dans la VM retenue, par un `eprintln!` de chaque événement reçu par le debouncer, posé dans la seule VM. Sur le watcher de `main`, `f9c53b30`, `installing_a_version_by_hand_emits_one_env_changed_event` joué trois fois rend trois fois la même chose :

```
TRACE Create(Folder) ["/tmp/.tmpip5n0E/package_manager"]
TRACE Access(Open(Any)) ["/tmp/.tmpip5n0E/package_manager"]
TRACE Access(Open(Any)) ["/tmp/.tmpip5n0E/package_manager/pnpm"]
TRACE Access(Open(Any)) ["/tmp/.tmpip5n0E/package_manager/pnpm/10.34.5"]
TRACE Access(Open(Any)) ["/tmp/.tmpip5n0E/package_manager/pnpm/10.34.5/bin"]
  left: []
 right: ["vp:env-changed"]
```

La seule naissance vue est celle de `package_manager`. Les quatre `Access(Open)` sont le parcours `WalkDir` par lequel `notify` 8.2.0 pose ses surveillances sur le sous-arbre déjà né, ce parcours ne synthétisant aucun événement : ni la version, ni son binaire, ni son `.lock` n'apparaissent. La trace confirme la lecture du code de la crate faite au triage.

Sur le watcher corrigé, la trace est identique, et les huit tests du module passent trois fois sur trois : la création du dossier ancêtre suffit à émettre `vp:env-changed`, une seule fois.

Non joué : Fedora 42, inotify ne dépendant pas de la distribution, et la séquence réelle de vp, verrou, dossier temporaire puis renommage, que le test ne rejoue pas. Le commit qui suit l'arbre joué descend dans la décision pure le tri des natures d'événement, et y admet le renommage d'un dossier ancêtre, que inotify rend en `Modify(Name(To))` sans drapeau de dossier : tenu par les tests de la fonction pure, lu dans le code de `notify` 8.2.0, jamais joué sous Linux.

## Rejeu pour #313

Rejeu du 2026-09-28 sur Debian 13, sur l'arbre du commit `e73a859c` de la branche qui corrige [#313](https://github.com/fouteox/fadogen-app/issues/313), par `make test-linux-bench` d'un seul tenant, une VM jetable à 4 vCPU et 12 Gio, pilote sorti en 0. Le Proxy local sert désormais son API d'administration sur `admin.sock`, dans le dossier de données de Caddy, en mode `0600`, et plus sur `localhost:2019`.

Deux étapes suivent la passe de lancement. La première sonde le Proxy local que cette passe a démarré, depuis le membre PHP du pod de `benchmaria`, par la passerelle `169.254.1.3` que pasta mappe sur le loopback de l'hôte. Le témoin joint le port HTTP du même Caddy par la même passerelle, pour qu'un port d'administration muet ne soit pas une passerelle morte. La seconde joue la qualification ignorée sur le Caddy 2.11.4 épinglé de la VM.

```
== admin API of the Proxy local out of reach of the pod
[bench] admin socket /home/admin/fadogen-bench/app/caddy/admin.sock mode 600
[bench] admin witness, HTTP port from the pod: (Some(0), "301")
[bench] admin read from the pod: (Some(7), "000")
[bench] admin read from the pod, Host forged: (Some(7), "000")
[bench] admin load from the pod, Host forged: (Some(7), "000")
[bench] reload through the socket: Ok(())
test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 1601 filtered out; finished in 0.85s
== admin socket of the pinned Caddy
test domain::services::caddy::admin_socket_tests::a_socket_path_too_long_stops_caddy_instead_of_leaving_it_without_api ... ok
test domain::services::caddy::admin_socket_tests::the_proxy_local_serves_its_admin_api_on_the_private_socket_only ... ok
```

curl sort en 7, connexion refusée, sur les trois requêtes, alors que le triage du 2026-09-27 lisait 403 sans `Host` forgé, 200 avec, et un `POST /load` que l'hôte servait aussitôt. Le rechargement de l'app, `caddy reload --config`, rejoint le socket par l'adresse que le Caddyfile porte.

Défaut du banc trouvé en chemin : `bench_state` n'appelait pas `ensure_certs_generated`, que tout lancement de l'app appelle. Le dossier `pki` restait vide, et le Proxy local que la passe de lancement réconcilie paniquait sur la racine absente, dans `caddypki.(*CA).Provision`, par `index out of range [0] with length 0`, avec ou sans la directive `admin`. La passe rendait `InitFailed("... Caddy exited during startup (exit status: 2)")`. `bench_state` génère désormais l'autorité, et la passe rend `None` en 232 ms. Les rejeux précédents rendaient `None` sans ce correctif : la cause de l'écart n'est pas isolée. La piste la plus probable, non vérifiée, est la surveillance de démarrage des singletons de [#219](https://github.com/fouteox/fadogen-app/issues/219), qui fait remonter la mort de Caddy.

Étrangers à #313, au même banc : la suite entière du crate rend `1573 passed; 2 failed; 27 ignored`, les deux échecs étant des tests de l'intégration zsh, `a_zdotdir_set_by_zshenv_moves_only_the_later_files` et `every_zsh_puts_the_shims_directory_first`, sur une VM où `which zsh` ne rend rien. Et `shared.sh` ne récupère plus l'archive de Typesense, `gzip: stdin: not in gzip format`, si bien que la ligne « typesense from the member » reste vide.

Non joué : Fedora 42, la directive ne dépendant pas de la distribution, et Windows, porté par [#315](https://github.com/fouteox/fadogen-app/issues/315).

## Rejeu pour #367

Rejeu du 2026-11-16 sur Ubuntu 26.04 serveur, sur l'arbre du commit `9f461728` de la branche qui corrige [#367](https://github.com/fouteox/fadogen-app/issues/367), par `make test-linux-bench LINUX_BENCH_DISTRO=ubuntu`, pilote sorti en 0. Le banc rejoue désormais la passe de lancement une seconde fois sans reboot : le Caddy de la première passe survit au processus de test, comme il survit à une app tuée sans son cycle de fermeture, et porte la capacité de fichier qui le rend non dumpable.

```
== launch pass after the reboot
[bench] launch pass in 821.986826ms: None
== launch pass again, without a reboot
[bench] log WARN [Caddy] Port 80 held by the Caddy of an earlier run (PID 1759), stopping it...
[bench] launch pass in 708.912927ms: None
test result: ok. 1 passed; 0 failed; 0 ignored; 0 measured; 1699 filtered out; finished in 0.75s
caddy processes: 1
```

Avant le correctif, la même seconde passe rendait `InitFailed("Port 80 is already in use by unknown (PID 0)")`. Les deux étapes du Proxy local qui suivent, API d'administration hors de portée du pod et socket du Caddy épinglé, passent sur le Caddy de la seconde passe.

Au même banc, la suite entière du crate rendait un échec, le nouveau test `a_live_caddy_is_found_by_its_caddyfile`, en `ETXTBSY` : il copiait son faux Caddy depuis le processus de test. Il le copie depuis un enfant, comme `shared::test_exec` écrit ses exécutables.

Rejoué le même jour sur l'arbre du commit `b799282b`, qui ajoute la lecture du port sous le verrou du démarrage et ce test corrigé : la seconde passe arrête l'orphelin et rend `None` en 666 ms, un seul processus `caddy` reste, les deux étapes d'administration passent, et la suite entière du crate rend `1663 passed; 0 failed; 37 ignored`.

## Ce qui contredit ou déplace l'existant

À lire d'abord. Sept défauts, chacun devenu une issue du milestone, aucun corrigé par ce banc. [#203](https://github.com/fouteox/fadogen-app/issues/203) et [#204](https://github.com/fouteox/fadogen-app/issues/204) le sont depuis, voir le [rejeu](#rejeu-pour-203-et-204), qui renverse aussi le diagnostic du second. [#207](https://github.com/fouteox/fadogen-app/issues/207) l'est aussi, voir son [rejeu](#rejeu-pour-207).

- **La première bascule d'un projet qui porte une base échoue à chaque fois sur un hôte local.** `database::finish` lit l'état du membre base juste après le `restart` du pod, le trouve `activating` et le tient pour indéterminé. Reproduit sur les deux distributions, et le geste rejoué échoue de même tant que le défaut est là. Sous macOS l'aller-retour de `podman machine ssh` cachait la course. Issue [#203](https://github.com/fouteox/fadogen-app/issues/203).
- **La copie sauvegarde le membre avant que son serveur réponde.** L'Unit lit `active` 0,6 s avant que MariaDB accepte une connexion, et la phase de sauvegarde tombe dans cette fenêtre : `the target could not be saved`. Issue [#204](https://github.com/fouteox/fadogen-app/issues/204).
- **Un échec entre l'écriture du mode et la copie fait perdre les données natives.** Le premier geste qui aboutit ensuite ne se voit plus entrant, réussit sur une base vide, et le retour au natif recopie ce vide sur l'instance native en effaçant la sauvegarde, chaque geste répondant `Ok`. Indépendant de la plateforme, révélé ici par les deux défauts précédents. Issue [#205](https://github.com/fouteox/fadogen-app/issues/205), qui touche l'amendement de #142 à l'ADR 0025.
- **Sept tests de `mode::manager` échouent sous Linux**, le code qu'ils traversent lisant la plateforme courante. Issue [#206](https://github.com/fouteox/fadogen-app/issues/206).
- **Le Proxy local ne démarre pas sous Debian** : `getcap` vit dans `/usr/sbin`, hors du `PATH` d'un utilisateur, et l'app conclut que Caddy n'a pas sa capacité. Issue [#207](https://github.com/fouteox/fadogen-app/issues/207).
- **Le PHP-FPM natif de `linux-arm64` ne démarre pas sous Fedora 42**, faute de `libcrypt.so.1`. Issue [#208](https://github.com/fouteox/fadogen-app/issues/208).
- **Le nettoyage d'un PHP-FPM orphelin tue des workers et non le maître.** Issue [#209](https://github.com/fouteox/fadogen-app/issues/209). Corrigé, voir le [rejeu pour #209](#rejeu-pour-209).

Les cinq premières bloquent #193. Avec les défauts [#203](https://github.com/fouteox/fadogen-app/issues/203) et [#204](https://github.com/fouteox/fadogen-app/issues/204) contournés dans la seule VM, tout le reste confirme les décisions de #184 à #191 : le dépôt par le canal local, `TimeoutStartSec=90` lu à `1min 30s` sous Fedora où le défaut vaut `45s`, la section `[Service]` d'un `.pod` transmise par un vrai Podman, `User=0:0` et `:z`, la Copie des données dans les deux sens pour les trois moteurs de base et les deux caches contre de vrais natifs, la passerelle `169.254.1.3`, le linger activé par l'app, l'avertissement network-online et son correctif, le retour après reboot, et zéro refus AVC.

Un fait tranche une question que l'ADR 0025 laissait à la qualification live : le MySQL natif, initialisé par `mysqld --initialize-insecure`, ne porte que `root@localhost`, et la connexion venue du pod par la passerelle y correspond, la copie passant dans les deux sens. L'ADR ne reçoit pas d'amendement de ce banc : rien n'y est contredit, et la décision que [#205](https://github.com/fouteox/fadogen-app/issues/205) appelle lui reviendra.

## Comment le code tourne sur la VM

L'app est une GUI Tauri, et aucun build Tauri n'a été lancé, VM comprise. Le banc passe par les tests Rust réels, `cargo test --lib … -- --ignored`, comme `make test-containers` sur l'hôte. Le job Linux de la CI donne déjà la recette de compilation : sa liste de paquets, et des `src-tauri/resources` en fichiers vides, `tauri-build` ne regardant que leurs noms.

Les tests vivent dans `src-tauri/src/commands/services/mode/linux_bench_tests.rs`. Chacun est un geste de l'app et un processus, sur un vrai `AppState` bâti sur un dossier de données partagé, comme deux lancements de l'app : `apply_project_target`, `apply_native_plan`, `reconcile_container_workloads`, avec les vraies étapes de `AppProjectSwitchSteps`, le vrai `PodmanCli` en `Channel::Local`, et les natifs installés par `DatastoreService::install_service` et `PhpService::download_version`. Ils exigent `FADOGEN_DISPOSABLE_LINUX_BENCH=1` et le fichier `/etc/fadogen-bench-vm` que le pilote pose sur la VM qu'il a clonée. Une seule couture a été ajoutée hors des tests, elle-même sous `#[cfg(test)]` : `paths::init_test_app_data_dir`, à côté de `init_test_identifier`.

Ce que cette voie n'atteint pas est rendu non joué plus bas : l'interface, les événements rendus à l'écran, le tray, et l'assemblage de `get_mode_status` par la commande Tauri, dont le banc lit les trois sources, `get_status` du domaine et les deux emplacements d'avertissement de l'état.

Natifs réels : `https://binaries.fadogen.app/signed/metadata-services-linux-arm64.json` sert MariaDB 10 à 12, MySQL 8 et 9, PostgreSQL 14 à 18, Redis 8 et Valkey 9, et `metadata-php-linux-arm64.json`, `metadata-typesense-linux-arm64.json` et `metadata-garage-linux-arm64.json` répondent 200, lu par `curl`.

## Le portail

Au banc de #192, `supports_container_mode` restait fermé à Linux dans main. Depuis [#193](#ouverture-du-portail-par-193) il est ouvert dans le code, et ce qui suit est l'état de ce jour-là. La preuve était jouée sur l'arbre intact, avant toute ouverture, par `linux_bench_main_keeps_the_portal_closed` : un vrai Moteur au-dessus du plancher répond, la plateforme seule refuse, et le geste réel ne dépose rien.

```
[bench] detect PodmanStatus { installed: true, version: Some("5.4.2"), minimum_version: "5.4", platform_supported: false, probe_error: None, unavailable_reason: Some(PlatformUnsupported) }
[bench] gesture on the closed portal: Err(Service(ContainerModeUnsupportedPlatform))
[bench] quadlet directory after the refusal: CommandOutput { code: Some(2), stdout: "", stderr: "ls: cannot access '/home/admin/.config/containers/systemd': No such file or directory\n" }
test result: ok. 1 passed
```

Fedora rend la même sortie avec `version: Some("5.8.2")`. Le portail s'ouvrait ensuite par `open-portal.sh`, un `sed` sur la copie du dépôt dans la VM, qui vérifiait qu'une seule ligne avait bougé. Cette copie partait de l'hôte par `rsync` et n'y revenait jamais, et la VM était supprimée.

```
42c42
<         self == Self::MACOS_ARM64
---
>         self == Self::MACOS_ARM64 || self.os == "linux"
```

Au banc de #192, deux autres correctifs locaux à la VM contournaient [#203](https://github.com/fouteox/fadogen-app/issues/203) et [#204](https://github.com/fouteox/fadogen-app/issues/204) pour mesurer la suite : `workaround-activating.py` attendait que le membre base quitte `activating`, `workaround-ready.py` laissait cinq secondes avant la sauvegarde. Les deux défauts corrigés dans le code, ces scripts sont supprimés, et le [rejeu](#rejeu-pour-203-et-204) tourne sans eux. Le portail, dernier correctif local à la VM, est parti avec [#193](#ouverture-du-portail-par-193) : le banc n'en porte plus aucun. Côté environnement, `libxcrypt-compat` est installé sous Fedora pour [#208](https://github.com/fouteox/fadogen-app/issues/208), et le Caddy épinglé reçoit `cap_net_bind_service` par `setcap`, ce que pose l'onboarding de l'app. zsh est installé sur les deux distributions, comme le fait le job Linux de la CI depuis [#295](https://github.com/fouteox/fadogen-app/issues/295) : `every_zsh_puts_the_shims_directory_first` et `a_zdotdir_set_by_zshenv_moves_only_the_later_files` lancent un vrai zsh, et la suite entière du crate rendait sans lui ces deux échecs au banc du 2026-09-28. Le `PATH` de `bench-env.sh` ne porte plus `/usr/sbin` : l'app résout `getcap` elle-même depuis [#207](https://github.com/fouteox/fadogen-app/issues/207), voir son [rejeu](#rejeu-pour-207).

## Banc

- Hôte : macOS 27.0, Tart 2.37.0, réseau partagé par défaut. Le réseau local répondait depuis le shell de l'agent, sondé par `ping` et `nc` sur le port 22 de chaque VM avant toute mesure.
- Deux VM jetables, clonées, 4 vCPU, 6 Gio et 40 Go de disque, supprimées après le banc par `tart stop` puis `tart delete`, `tart list | grep -c bench192` rendant ensuite `0` : `fadogen-bench192-debian-c1d8d2` depuis `ghcr.io/cirruslabs/debian:trixie`, digest `sha256:544f204fbfcca222f34256650534defc2fa7864fada3f84fb2d5cec1dd7eb7d6`, et `fadogen-bench192-fedora-a3dd5f` depuis `ghcr.io/cirruslabs/fedora:42`, digest `sha256:05e70bebc61baf692bd98444f1ab2404747415ca3b107dd8216a4d8491d26ce0`.
- Amorçage par l'agent invité de Tart, comme au banc de #147 : clé SSH éphémère pour `admin`, mot de passe connu verrouillé, timers d'APT arrêtés sur Debian, `systemd-resolved` pointé sur `1.1.1.1`. Les mesures passent par SSH en `admin`, uid 1000, donc dans une vraie session logind. La clé est effacée avec les VM.
- Projet : un vrai Laravel 13, créé par `composer create-project laravel/laravel` dans l'image PHP épinglée, `.env` aux identifiants que Fadogen donne à un natif, `root` sans mot de passe sur `127.0.0.1`. Trois routes de banc lisent la base et le cache, écrivent une ligne, une clé à TTL et un fichier, et envoient un mail.
- Le côté natif est semé et relu par Laravel lui-même, `artisan` tournant dans un conteneur jetable qui joint les natifs par `pasta:--map-host-loopback,169.254.1.3`, sans relabel de l'arbre. Aucun format de clé n'est donc deviné : la clé semée se lit `benchmaria-database-benchmaria-cache-bench-native-key` dans la base logique 1, et une clé étrangère attend dans la base 0.
- Compilation de la suite de tests du crate sur la VM : `1m58` à froid sous Debian, `2m07` sous Fedora, Rust 1.98.1.

Le pilote `scripts/testing/bench-linux-code.sh` et les scripts de `scripts/testing/linux-code-bench/` sont ceux qui ont tourné sur les VM, l'enchaînement ayant été conduit à la main, étape par étape. Le pilote les consolide, et `make test-linux-bench` le lance : il a tourné d'un seul tenant au [rejeu](#rejeu-pour-203-et-204), sur les deux distributions. `FADOGEN_LINUX_BENCH_HOLD` nomme un fichier dont l'existence retient la VM avant sa suppression, pour mesurer à la main après un échec.

## Mesures

Le tableau est celui du banc de #192. Ses lignes « sans contournement » et « avec contournement » disent l'état de ce jour-là : au [rejeu](#rejeu-pour-203-et-204), le démarrage du pod, la réconciliation de la base et les quatre copies passent sans aucun contournement, sur les deux distributions.

| Mesure du ticket                                    | Debian 13                                                                             | Fedora 42                                                                             |
| --------------------------------------------------- | ------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------- |
| Dépôt par le canal local, retour au `daemon-reload` | passée                                                                                | passée                                                                                |
| Démarrage du pod d'un Laravel réel                  | échouée sans contournement, [#203](https://github.com/fouteox/fadogen-app/issues/203) | échouée sans contournement, [#203](https://github.com/fouteox/fadogen-app/issues/203) |
| `TimeoutStartSec=90` sur le pod et chaque membre    | passée                                                                                | passée, défaut `45s`                                                                  |
| Section `[Service]` d'un `.pod` sur un vrai Podman  | passée, 5.4.2                                                                         | passée, 5.8.2                                                                         |
| Écriture du membre PHP, `User=0:0` et `:z`          | passée                                                                                | passée, arbre relabellisé                                                             |
| Sonde d'écriture                                    | passée, et refus prouvé                                                               | passée, et refus prouvé                                                               |
| Réconciliation de la base                           | passée avec contournement                                                             | passée avec contournement                                                             |
| Copie MariaDB 12, deux sens                         | passée avec contournements                                                            | passée avec contournements                                                            |
| Copie MySQL 9, deux sens, natif en `root@localhost` | passée avec contournements                                                            | passée avec contournements                                                            |
| Copie PostgreSQL 18, deux sens                      | passée avec contournements                                                            | passée avec contournements                                                            |
| Copie du cache, Redis 8 et Valkey 9, deux sens      | passée avec contournements                                                            | passée avec contournements                                                            |
| Mailpit et Typesense réels en `169.254.1.3`, SMTP   | passée                                                                                | passée                                                                                |
| Reverb et Garage réels                              | non jouée                                                                             | non jouée                                                                             |
| Proxy local vers le port publié                     | partielle, [#207](https://github.com/fouteox/fadogen-app/issues/207)                  | partielle                                                                             |
| Linger activé par l'app                             | passée                                                                                | passée                                                                                |
| Avertissement network-online et son correctif       | passée                                                                                | cible active, rien à avertir                                                          |
| Retour après reboot, `boot_id`, passe de lancement  | passée                                                                                | passée                                                                                |
| Zéro refus AVC                                      | sans objet                                                                            | passée                                                                                |
| Interface, événements rendus, tray                  | non jouée                                                                             | non jouée                                                                             |

## Debian 13, le plancher

Versions relevées : Debian GNU/Linux 13 trixie, noyau `6.12.105+deb13-arm64`, Podman `5.4.2+ds1-2+b2`, netavark `1.14.0-2`, aardvark-dns `1.14.0-3`, passt `0.0~git20250503.587980c-2+deb13u1`, crun `1.21-1`, conmon `2.1.12-4`, systemd `257.13-1~deb13u1`. Pas de SELinux. Images tirées par l'app : `serversideup/php:8.4.23-frankenphp-v4.5.1`, `mariadb:12.3.3`, `mysql:9.7.2`, `postgres:18.6`, `redis:8.10.1`, `valkey/valkey:9.1.2`. Natifs installés par l'app : PHP 8.4, MariaDB 12.3.3, MySQL 9.7.2, PostgreSQL 18.6, Redis 8.10.2, Valkey 9.1.2.

### Suites existantes, arbre intact

```sh
cargo test --locked --lib -- mode:: units:: podman::
# test result: FAILED. 483 passed; 7 failed; 11 ignored
```

Les sept échecs sont ceux de [#206](https://github.com/fouteox/fadogen-app/issues/206), tous dans `mode::manager::tests` :

```
a_deposited_unit_no_pod_copy_can_attribute_is_not_observed
entering_the_container_mode_copies_the_project_data_into_its_member
mode_status_observes_the_deposited_project_units_too
mode_status_on_a_local_host_says_no_machine_and_observes_the_units
mode_status_reports_the_units_with_a_container_project_on_a_running_machine
observable_units_attribute_every_deposited_unit_to_its_project
the_members_of_a_switched_off_pod_are_expected_inactive_too
```

Les bancs d'images de `make test-containers` et de la CI passent tous les six sur la VM, par `FADOGEN_DISPOSABLE_DATABASE_TESTS=1 cargo test --locked --lib <test> -- --ignored` :

```
pinned_images_reconcile_credentials_without_losing_data: ok, 39.10s
a_mariadb_project_carries_its_data_across_both_switches: ok, 15.11s
a_mysql_project_carries_its_data_across_both_switches: ok, 22.54s
a_postgresql_project_carries_its_data_across_both_switches: ok, 6.41s
a_redis_project_carries_its_cache_keys_across_both_switches: ok, 24.96s
a_valkey_project_carries_its_cache_keys_across_both_switches: ok, 25.21s
```

Ils relient leurs conteneurs par un bridge nommé et ne disent donc rien de la passerelle, que mesurent les allers-retours plus bas.

### Natifs installés par l'app

`linux_bench_holds_the_native_services` installe, initialise, enregistre et démarre chaque natif par les services de l'app, puis les tient le temps du banc.

```
[bench] php 8.4 installed in 5.48030839s
[bench] native mariadb:12:3306 up in 10.838729414s
[bench] native redis:8:6379 up in 1.624760009s
[bench] native mysql:9:3307 up in 12.781445381s
[bench] native valkey:9:6380 up in 839.086667ms
[bench] native postgresql:18:5432 up in 5.583768211s
```

Chacun n'écoute que `127.0.0.1`, lu par `ss -ltnH`. Le MariaDB natif porte `root@127.0.0.1`, `root@::1` et `root@localhost`, le MySQL natif `root@localhost` seul, lus par `SELECT user,host FROM mysql.user`.

### Défaut [#203](https://github.com/fouteox/fadogen-app/issues/203) : le membre `activating`

Première entrée en conteneur, arbre de main, portail ouvert, sans contournement :

```
[bench] enter benchmaria in 7.398566484s: Err(Service(InitFailed("the reconciliation of benchmaria did not complete: Unit fadogen-benchmaria-pod.service failed: database activity is indeterminate")))
```

Le dépôt a eu lieu, le pod et ses trois membres tournent une seconde plus tard. La course, mesurée à la main trois fois sur trois :

```sh
systemctl --user restart fadogen-benchmaria-pod.service
systemctl --user is-active fadogen-benchmaria-db.service   # activating, rc=3
sleep 0.5
systemctl --user is-active fadogen-benchmaria-db.service   # active
```

Le geste rejoué rend la même erreur en 1,4 s. Fedora la rend en 7,1 s.

### Défaut [#204](https://github.com/fouteox/fadogen-app/issues/204) : la sauvegarde avant le serveur

Contournement de [#203](https://github.com/fouteox/fadogen-app/issues/203) en place, pod déjà déposé :

```
[bench] log WARN [Mode] The data of benchmaria was not copied: The data of benchmaria could not be copied: the target could not be saved
[bench] enter benchmaria in 738.20824ms: Err(Service(DataCopyFailed { name: "benchmaria", detail: "the target could not be saved" }))
```

L'écart entre l'Unit et le serveur, par `ready-gap.sh`, depuis le `start` du pod :

```
 319 ms unit=activating server=refused: Error: no container with name or ID "fadogen-benchmaria-db" found
 773 ms unit=activating server=refused: ERROR 2002 (HY000): Can't connect to local server through socket '/run/mysqld/mysqld.sock' (2)
1055 ms unit=active server=refused: ERROR 2002 (HY000): Can't connect to local server through socket '/run/mysqld/mysqld.sock' (2)
1367 ms unit=active server=refused: ERROR 2002 (HY000): Can't connect to local server through socket '/run/mysqld/mysqld.sock' (2)
1682 ms unit=active server=ready
```

### Défaut [#205](https://github.com/fouteox/fadogen-app/issues/205) : les données natives perdues

La chaîne complète, chaque geste étant celui de l'app. Le natif porte `native-1` et `native-2`, relus par `select label from benchmaria.bench_rows` avant le retour. Les deux premières entrées échouent sur [#203](https://github.com/fouteox/fadogen-app/issues/203), et la première a déjà écrit le mode conteneur. Le contournement de [#203](https://github.com/fouteox/fadogen-app/issues/203) posé, une troisième entrée bute sur un oubli du banc, la version PHP par défaut, voir les pièges. La quatrième aboutit : c'est le premier geste réussi, comme le serait celui d'un utilisateur une fois [#203](https://github.com/fouteox/fadogen-app/issues/203) corrigé, ou après tout autre échec passager entre l'écriture du mode et la copie.

```
[bench] enter benchmaria in 557.13481ms: Ok(())
```

Depuis le pod, `SQLSTATE[42S02]: Base table or view not found: 1146 Table 'benchmaria.bench_rows' doesn't exist` : le membre est réconcilié et vide, le projet ayant été lu déjà en conteneur. Puis le retour au natif :

```
[bench] plan NativeSwitchPlan { installs: [], env_writes: [], warnings: [] }
[bench] plan applied in 7.212328344s: Ok(())
[bench] return in 8.414444825s: Ok(())
```

```sh
mariadb -h127.0.0.1 -uroot -N -e "select label from benchmaria.bench_rows"
# ERROR 1146 (42S02) at line 1: Table 'benchmaria.bench_rows' doesn't exist
ls -la ~/fadogen-bench/app/data-backups   # vide
```

### Réconciliation de la base

Le membre base naît avec un administrateur à mot de passe tiré au sort, et le projet garde le `.env` que Fadogen donne à un natif, `DB_USERNAME=root` et `DB_PASSWORD=` vide. Que Laravel lise la base depuis le pod avec ce `.env`, par `/bench/read`, est donc la preuve que `database::finish` a réconcilié l'identité du membre, pour MariaDB, MySQL et PostgreSQL : les sorties sont celles de la section de la copie. Sans le contournement de [#203](https://github.com/fouteox/fadogen-app/issues/203) cette réconciliation n'est jamais atteinte.

### Dépôt, générateur et `[Service]` d'un `.pod`

Après l'entrée, le dossier du canal local `~/.config/containers/systemd` porte les six fichiers, et le générateur les a relus au `daemon-reload` que le geste conduit :

```sh
ls /run/user/1000/systemd/generator/ | grep fadogen-benchmaria
# fadogen-benchmaria-886f6e21-mariadb12-data-volume.service
# fadogen-benchmaria-886f6e21-redis8-data-volume.service
# fadogen-benchmaria-cache.service
# fadogen-benchmaria-db.service
# fadogen-benchmaria-php.service
# fadogen-benchmaria-pod.service
```

Le fichier `.pod` déposé par l'app :

```ini
[Pod]
PodName=fadogen-benchmaria
Network=pasta:--map-host-loopback,169.254.1.3
PublishPort=127.0.0.1:20000:8080

[Service]
TimeoutStartSec=90

[Install]
WantedBy=default.target
```

Premier passage sur un vrai Podman de la section `[Service]` d'un `.pod`, que #186 ne tenait que de la lecture de `ConvertPod`. Le service généré, par `systemctl --user cat fadogen-benchmaria-pod.service`, la porte telle quelle à côté de ce que le générateur ajoute :

```
[X-Pod]
[Service]
TimeoutStartSec=90
ExecStartPre=/usr/bin/podman pod create --infra-conmon-pidfile=%t/%N.pid --pod-id-file=%t/%N.pod-id --exit-policy=stop --replace --publish 127.0.0.1:20000:8080 --network pasta:--map-host-loopback,169.254.1.3 --infra-name fadogen-benchmaria-infra --name fadogen-benchmaria
Type=forking
Restart=on-failure
[Install]
WantedBy=default.target
```

```sh
systemctl --user show fadogen-benchmaria-{pod,php,db,cache}.service -p TimeoutStartUSec
# TimeoutStartUSec=1min 30s, quatre fois
```

Sous Debian le défaut vaut déjà 90 s : la mesure qui discrimine est celle de Fedora. Le pasta du pod, par `pgrep -a pasta`, et le port publié, par `ss -ltnH`, sont ceux de #147 : `--map-host-loopback 169.254.1.3`, et `127.0.0.1:20000` seul.

### Membre PHP, écriture et sonde

Le membre déposé porte `User=0:0` et `Volume=/home/admin/Sites/benchmaria:/home/admin/Sites/benchmaria:z`, et le service généré les transmet en `--user 0:0` et `-v …:z`. `podman exec fadogen-benchmaria-php id` rend `uid=0(root)`. Laravel écrit depuis le pod, et le fichier appartient à l'utilisateur de l'hôte :

```
{"bytes":3,"file":"\/home\/admin\/Sites\/benchmaria\/storage\/app\/bench-pod.txt"}
-rw-r--r-- 1 1000 1000 3 Sep 18 13:44 /home/admin/Sites/benchmaria/storage/app/bench-pod.txt
```

La sonde seule, par `linux_bench_probes_the_project_write`, sur l'arbre du projet puis sur un dossier de root :

```
[bench] probe in 420.992335ms: Ok(())
[bench] probe of a tree the user does not own: Err(WriteProbeFailed { path: "/srv/fadogen-bench-foreign", detail: "tee: /srv/fadogen-bench-foreign/.fadogen-write-probe-fadogen-write-probe-1789740545605809263-1: Permission denied" })
```

### Copie des données, dans les deux sens

`round-trip.sh` sème le natif, entre en conteneur, lit et écrit depuis le pod par le port publié, revient au natif et relit le natif. Les trois projets rendent les mêmes lignes. Depuis le pod après l'entrée, puis depuis le natif après le retour :

```
{"rows":["native-1","native-2"],"cache":"seeded-natively","pod_cache":null,"user":"0"}
{"rows":["native-1","native-2","pod"],"native":"seeded-natively","pod":"written-by-pod"}
```

La ligne et la clé écrites dans le pod sont dans le natif au retour, la clé native à TTL a traversé dans les deux sens, `data-backups` est vide après chaque copie réussie, et le plan de retour ne demande rien, `NativeSwitchPlan { installs: [], env_writes: [], warnings: [] }`.

| Projet                   | Entrée, tirage des images compris | Plan et copie de retour | Retour entier                                                  |
| ------------------------ | --------------------------------- | ----------------------- | -------------------------------------------------------------- |
| MariaDB 12 et Redis 8    | 18,5 s                            | 6,6 s                   | voir [#209](https://github.com/fouteox/fadogen-app/issues/209) |
| MySQL 9 et Valkey 9      | 41,2 s                            | 8,2 s                   | 15,8 s                                                         |
| PostgreSQL 18 et Redis 8 | 24,9 s                            | 6,0 s                   | 14,4 s                                                         |

L'entrée compte les cinq secondes du contournement de [#204](https://github.com/fouteox/fadogen-app/issues/204). Le retour du premier projet a copié ses données et persisté le mode natif, puis rendu `PortInUse { port: 9084, process_info: "php-fpm (PID 37136)" }` : c'est [#209](https://github.com/fouteox/fadogen-app/issues/209), le PHP-FPM laissé par le processus de test précédent. Le script tuait depuis ce maître avant chaque retour, contournement retiré au [rejeu pour #209](#rejeu-pour-209).

### Services partagés et SMTP

De vrais binaires liés au seul `127.0.0.1` de l'hôte, sur les ports de Fadogen : Mailpit v1.31.1, la version épinglée par `bundled-versions.json`, sur 8025 et 1025, et sur 8108 le Typesense que désigne `metadata-typesense-linux-arm64.json`, la métadonnée que l'app lit pour l'installer, archive vérifiée par sa somme. Le membre PHP a reçu `MAIL_HOST=169.254.1.3`, lu par `getenv` depuis Laravel.

```sh
podman exec fadogen-benchmaria-php curl -s http://169.254.1.3:8108/health   # {"ok":true}
podman exec fadogen-benchmaria-php curl -s -o /dev/null -w '%{http_code}' http://169.254.1.3:8025/   # 200
curl -s http://127.0.0.1:20000/bench/mail        # {"sent":true,"host":"169.254.1.3"}
curl -s http://127.0.0.1:8025/api/v1/messages    # total 1, "Fadogen bench" pour bench@example.com
```

L'envoi SMTP de bout en bout, que #147 et #187 laissaient non mesuré, passe : Laravel dans le pod, Mailpit natif sur le loopback de l'hôte. Le projet de banc ne nomme ni Typesense ni Garage ni Reverb dans son `.env`, donc `TYPESENSE_HOST`, `AWS_ENDPOINT` et `REVERB_HOST` ne lui sont pas injectés, ce que Laravel lit aussi.

### Proxy local

Le geste écrit le fichier du projet sous `config/caddy/projects` :

```
https://benchmaria.dev.localhost {
    tls {
        issuer internal {
            ca local
        }
    }
    reverse_proxy 127.0.0.1:20000
}
```

Servi par le Caddy 2.11.4 épinglé, importé par un Caddyfile de banc sur les ports 8081 et 8443, il relaie vers le pod :

```sh
curl -sk --resolve benchmaria.dev.localhost:8443:127.0.0.1 https://benchmaria.dev.localhost:8443/bench/read
# {"rows":["native-1","native-2","pod"],"cache":"seeded-natively","pod_cache":"written-by-pod","user":"0"}
```

Réserve : le Caddy que l'app lance elle-même, sur 443 et avec son Caddyfile principal, n'a pas servi de requête au banc. La passe de lancement le réconcilie sans erreur une fois [#207](https://github.com/fouteox/fadogen-app/issues/207) contourné, voir plus bas.

### Linger

`Linger=no` et aucun fichier sous `/var/lib/systemd/linger/` avant le premier geste. Après lui, sans `sudo` et sans avertissement :

```
Linger=yes
-rw-r--r-- 1 root root 0 Sep 18 13:34 admin
[bench] linger_warning=None
```

L'heure du fichier est celle du premier geste : c'est `ensure_container_runtime` qui l'a posé, avant l'échec de [#203](https://github.com/fouteox/fadogen-app/issues/203). Le refus par une règle polkit durcie reste non joué.

### Reboot et passe de lancement

Redémarrage par `sudo systemctl reboot` dans la VM, état relevé par l'agent invité de Tart, sans session :

```
boot_id before: 557891c6-dea3-48bd-ae9d-25cd6060ab94
boot_id after:  e34a4701-8fc1-4c8f-bbf6-cf580c10fbc5
State=lingering
Linger=yes
fadogen-benchmaria Running
ActiveEnterTimestamp=Fri 2026-09-18 13:56:42 UTC
```

Le projet répond sur son port publié avec ses données. Puis `linux_bench_replays_the_launch_pass` joue `reconcile_container_workloads` comme un lancement de l'app :

```
[bench] launch pass in 93.374633ms: None
[bench] linger_warning=None
[bench] network_online_warning=None
ActiveEnterTimestamp=Fri 2026-09-18 13:56:42 UTC
```

Aucun geste : l'horodatage du pod n'a pas bougé, ce que `boot::plan` promettait d'un hôte local depuis #185. Avant le contournement de [#207](https://github.com/fouteox/fadogen-app/issues/207) la même passe rendait `Some(InitFailed("Config generation failed: Caddy requires port-binding capability. Complete PKI setup first."))`, la capacité pourtant posée. La passe journalise à chaque fois `Ignoring reference file with an unsafe name: .database`, le dossier des reçus de base : un bruit, sans effet.

### Avertissement network-online et son correctif

Sur l'image, `cloud-config.service` et `cloud-final.service` tirent la cible, comme au banc de #147. Pour un hôte que rien ne tire, cloud-init est coupé par `/etc/cloud/cloud-init.disabled`, puis la VM redémarrée :

```
network-online.target: inactive
podman-user-wait-network-online.service: ExecMainStartTimestamp=13:58:15, ExecMainExitTimestamp=13:59:44, Result=timeout
fadogen-benchmaria-pod.service: ActiveEnterTimestamp=13:59:44
```

Le pod attend 89 s. La passe de lancement avertit, avec la commande à coller :

```
[bench] network_online_warning=Some(NetworkOnlineInactive { command: "sudo mkdir -p /etc/systemd/system/user@1000.service.d\nprintf '[Unit]\\nWants=network-online.target\\nAfter=network-online.target\\n' | sudo tee /etc/systemd/system/user@1000.service.d/fadogen-network.conf >/dev/null\nsudo systemctl daemon-reload\nsudo systemctl start network-online.target", state: "inactive" })
```

Cette commande collée telle quelle, puis un nouveau reboot :

```
network-online.target: active, tirée par user@1000.service seule
podman-user-wait-network-online.service: Result=success, départ et fin à 14:00:16
fadogen-benchmaria-pod.service: ActiveEnterTimestamp=14:00:16
[bench] network_online_warning=None
```

La transposition que #191 laissait à prouver tient sur un hôte où rien d'autre ne tire la cible : le drop-in sur `user@<uid>.service` de l'utilisateur qui fait tourner l'app suffit, linger actif. Ce n'est pas un poste de bureau : qui tire la cible sous NetworkManager reste à #194.

## Fedora 42, SELinux

Versions relevées : Fedora Linux 42 Cloud Edition, noyau `6.14.0-63.fc42.aarch64`, Podman `5.8.2-1.fc42`, netavark `1.17.2-1`, aardvark-dns `1.17.1-1`, passt `0^20260120.g386b5f5-1`, crun `1.27.1-1`, conmon `2.2.1-2`, container-selinux `2.247.0-1`, selinux-policy `42.24-1`, systemd `257.13-1`. SELinux `Enforcing`. L'image livrait Podman 5.4.1, monté en 5.8.2 par `dnf upgrade`.

Mêmes scripts et mêmes tests. Arbre intact : `483 passed; 7 failed`, les sept de [#206](https://github.com/fouteox/fadogen-app/issues/206), et le portail fermé prouvé par le même test. Les natifs s'installent par l'app, MariaDB en 20,8 s, MySQL en 18,9 s, PostgreSQL en 5,9 s. [#203](https://github.com/fouteox/fadogen-app/issues/203) se reproduit à l'identique. Le défaut [#207](https://github.com/fouteox/fadogen-app/issues/207) n'apparaît pas, `getcap` étant dans `/usr/bin`.

### `TimeoutStartSec`, la mesure qui discrimine

```sh
systemctl --user show -p DefaultTimeoutStartUSec          # DefaultTimeoutStartUSec=45s
systemctl --user show fadogen-benchmaria-{pod,php,db,cache}.service -p TimeoutStartUSec
# TimeoutStartUSec=1min 30s, quatre fois
```

Le service généré du pod porte `TimeoutStartSec=90` sous sa section `[Service]`, Podman 5.8.2 passant `--exit-policy stop` et `--pod fadogen-benchmaria` là où la 5.4.2 écrivait `--exit-policy=stop` et `--pod-id-file`, sans effet sur Fadogen.

### Montage, relabel et écriture

L'arbre est remis à son label d'origine par `restorecon -RF` avant chaque entrée, le conteneur qui sème le natif montant sans relabel. Le `:z` que l'app écrit fait donc seul le travail :

```
label before: unconfined_u:object_r:user_home_t:s0 /home/admin/Sites/benchmaria
[bench] enter benchmaria in 18.94011216s: Ok(())
label after: system_u:object_r:container_file_t:s0 /home/admin/Sites/benchmaria
{"bytes":3,"file":"\/home\/admin\/Sites\/benchmaria\/storage\/app\/bench-pod.txt"}
-rw-r--r--. 1 1000 1000 3 Sep 18 14:17 /home/admin/Sites/benchmaria/storage/app/bench-pod.txt
```

La sonde passe en 328 ms sur le projet. Sur le dossier de root elle est refusée par le relabel lui-même, avant toute écriture : `Error: lsetxattr(label=system_u:object_r:container_file_t:s0) /srv/fadogen-bench-foreign: operation not permitted`.

### Copie, services partagés, proxy

Les trois allers-retours rendent les mêmes lignes que sous Debian. Celui de MySQL et Valkey :

```
[bench] enter benchmysql in 43.164013245s: Ok(())
{"rows":["native-1","native-2"],"cache":"seeded-natively","pod_cache":null,"user":"0"}
[bench] return in 15.775564454s: Ok(())
{"rows":["native-1","native-2","pod"],"native":"seeded-natively","pod":"written-by-pod"}
```

MariaDB entre en 18,9 s et revient en 14,6 s, PostgreSQL en 30,6 s et 15,1 s. Les services partagés et le proxy, par les mêmes scripts :

```
{"MAIL_HOST":"169.254.1.3","TYPESENSE_HOST":false,"AWS_ENDPOINT":false,"REVERB_HOST":false,"DB_HOST":"127.0.0.1","REDIS_HOST":"127.0.0.1"}
{"ok":true}
200
{"sent":true,"host":"169.254.1.3"}
{"total":1,"first":{"Subject":"Fadogen bench","To":"bench@example.com"}}
{"rows":["native-1","native-2","pod"],"cache":"seeded-natively","pod_cache":"written-by-pod","user":"0"}
```

Dans l'ordre : l'environnement du membre lu par Laravel, Typesense et Mailpit depuis le membre, le mail envoyé puis relu dans Mailpit, et le projet lu à travers le Caddy épinglé.

Le premier retour au natif a d'abord rendu une erreur, données copiées et mode persisté : c'est [#208](https://github.com/fouteox/fadogen-app/issues/208), levé pour la suite par `libxcrypt-compat`.

```
[bench] log ERROR [PHP-FPM 8.4 stderr] /home/admin/fadogen-bench/app/bin/php84/php-fpm: error while loading shared libraries: libcrypt.so.1: cannot open shared object file: No such file or directory
[bench] return in 13.525787783s: Err(Service(InitFailed("PHP-FPM 8.4 exited during startup (exit status: 127)")))
```

### Reboot, passe de lancement et AVC

```
boot_id before: 38a26199-14b0-4f4f-b719-e51555cb2050
boot_id after:  c739f048-7f2a-4931-933f-8df4eecb6136
State=lingering  Linger=yes
fadogen-benchmaria Running, ActiveEnterTimestamp=Fri 2026-09-18 14:20:50 UTC
[bench] launch pass in 113.527697ms: None
ActiveEnterTimestamp=Fri 2026-09-18 14:20:50 UTC
```

```sh
sudo ausearch -m avc -ts today </dev/null | grep -c '^type=AVC'   # 0
```

Zéro refus AVC sur toute la journée du banc, trois bascules, trois retours, la sonde et son refus compris, ce dernier étant un `EPERM` de `lsetxattr` et non un refus de la politique.

## Non joué

- L'interface : la carte du Moteur, les événements rendus, le tray, et l'assemblage du statut par la commande Tauri. La voie des tests ne monte pas l'app, et aucun build Tauri n'a été lancé.
- De vrais Reverb et Garage. Garage demande un cluster initialisé et Reverb une application PHP, que le banc n'a pas montés. La passerelle qu'ils emprunteraient est celle que Mailpit et Typesense prouvent.
- Le Caddy lancé par l'app sur 443 servant une requête, et la chaîne PKI de l'onboarding, qui demande `pkexec`.
- Le refus du linger par une règle polkit durcie, et un poste de bureau sous NetworkManager : joués depuis par [le banc d'Ubuntu 26.04](container-mode-ubuntu-2604-bench.md). x86_64 is played since on hosted runners: see [its section 5](container-mode-ubuntu-2604-bench.md#5-x86_64-and-the-debian-and-fedora-desktops).
- Un démarrage à froid qui approcherait les 90 s.
- L'interrupteur d'un projet sans quitter le mode, le balayage des orphelins à la suppression d'un projet, et Octane : hors de la liste du ticket.

## Pièges du banc

- zsh lit `$IP:f` comme un modificateur : dans un script généré par un heredoc, écrire `${IP}:`. Payé une fois, sur la cible de `rsync`.
- Un `nohup … &` lancé à travers SSH sans `</dev/null` garde la session ouverte : le script de la VM finit et la commande de l'hôte ne rend jamais la main.
- `tart exec … sudo systemctl reboot` ne revient pas sous Fedora, l'agent invité mourant avec l'invité. Le lancer en arrière-plan et le tuer.
- La page d'erreur de Laravel pèse 600 Ko sur quelques lignes : ne jamais l'imprimer, filtrer la réponse par `grep '^{'`.
- Un `rsync --delete` du dépôt défait les correctifs locaux à la VM : pousser ensuite les seuls fichiers qui changent.
- Créer le projet par un conteneur monté en `:z` relabellise l'arbre avant la mesure du `:z` de l'app. Monter avec `--security-opt label=disable`, et rendre le label par `restorecon -RF`.
- Après un échec de [#203](https://github.com/fouteox/fadogen-app/issues/203) ou de [#204](https://github.com/fouteox/fadogen-app/issues/204) le projet est déjà en conteneur : le geste suivant ne copie plus, et un retour au natif détruit la semence. Arrêter le script à l'échec de l'entrée.
- Sans version PHP par défaut en base, le rendu du Caddyfile principal échoue, `PHP default version not set` : l'onboarding de l'app la pose, le banc aussi.
- Le gestionnaire systemd de l'utilisateur naît avec la première session SSH, donc avant l'installation de `dbus-user-session`, et des étapes enchaînées ne le laissent jamais s'arrêter : `/run/user/1000/bus` n'existe pas, Podman avertit `The cgroupv2 manager is set to systemd but there is no systemd user session available`, et tout `podman exec` dans un conteneur né d'une Unit rend 126, `crun: write file …/cgroup.procs: Permission denied`. Le pilote lance `systemctl --user daemon-reload` puis `start dbus.socket` après les paquets. Le banc conduit à la main ne l'avait pas vu, ses pauses laissant le gestionnaire renaître.
- `a || nohup b … </dev/null &` met en arrière-plan un sous-shell, que les redirections de `b` ne concernent pas et qui garde la session SSH ouverte. Écrire `a || { nohup b … </dev/null & }`. Payé vingt minutes sur `shared.sh`.
- `FADOGEN_LINUX_BENCH_HOLD` retient la VM à toute sortie du pilote, réussite comprise, le piège étant posé sur `EXIT` : supprimer le fichier pour finir un banc vert.
- Debian 13 n'a ni `bc` ni `getcap` dans le `PATH` d'un utilisateur. Compter en millisecondes par `date +%s%N`, et appeler `/usr/sbin/getcap` par son chemin dans une mesure à la main. L'app, elle, le résout sans ce `PATH` depuis [#207](https://github.com/fouteox/fadogen-app/issues/207), et `sudo setcap` passe par le `secure_path` de sudo.
