# Machine Podman : arrêt brutal et mise à jour, 2026-11-15

Bancs de #235, reprise du mode conteneur après un arrêt brutal de la Machine, et de #236, mise à
jour de Podman avec des Units Quadlet en place. Ils ont été joués le 2026-11-15 sur le Mac du
mainteneur, le code de Fadogen lui-même tournant contre une Machine jetable.

Sept défauts sont sortis des bancs. Quatre sont corrigés dans la même PR que cette note : le réseau
jamais déposé au premier passage en conteneur, #359, les fichiers Quadlet vidés par l'arrêt
brutal, le gvproxy orphelin qui garde les ports et la Machine dont le démarrage ne rend jamais la
main. La perte de la base native au retour depuis une Machine recréée, #360, est corrigée dans la
même PR. Les quatre derniers, #361, #362, #363 et #364, sont corrigés par la PR #366 et
rejoués plus bas, dans « Correctifs de #361 à #364 ».

## Poste et versions

```
sw_vers ; uname -m ; sysctl -n machdep.cpu.brand_string
ProductVersion: 27.2.1 / BuildVersion: 26B131
arm64
Apple M5 Pro
podman version
Client: Version 6.0.2, Build Origin: pkginstaller, OS/Arch: darwin/arm64
```

Podman vient du pkg officiel, sous `/opt/podman/bin`, avec gvproxy, krunkit et vfkit. La Machine
tourne sous Fedora CoreOS, sur un disque XFS. Le banc de mise à jour déballe en plus le pkg
officiel de Podman 5.8.10 avec `pkgutil --expand-full`, sans l'installer.

## Méthode

Tout passe par `scripts/testing/bench-machine.sh`, qui ne construit aucune app Tauri : les gestes
sont les tests ignorés de `src-tauri/src/commands/services/mode/machine_bench_tests.rs`, lancés par
`cargo test --lib`. Ils appellent le même code que l'app : détection, statut, passe de lancement,
entrée en conteneur, extinction et retour au natif.

```bash
scripts/testing/bench-machine.sh crash libkrun /tmp/fmb-crash-libkrun
scripts/testing/bench-machine.sh crash applehv /tmp/fmb-crash-applehv
scripts/testing/bench-machine.sh upgrade 5.8.10 /tmp/fmb-upgrade
```

Podman est isolé sous une racine jetable : `XDG_CONFIG_HOME`, `XDG_DATA_HOME` et `TMPDIR` pointent
dedans, et `CONTAINERS_MACHINE_PROVIDER` choisit le provider. Aucune Machine de l'utilisateur n'est
listée, démarrée ni écrite, et la racine part avec sa Machine en sortie. Les builds natifs que
l'app installe sous `/Users/Shared/Fadogen` sont sauvegardés puis remis en place, ce que la sortie
confirme par `/Users/Shared/Fadogen is back as it was found`. Les tests refusent de tourner hors
d'une racine qui porte le marqueur du banc.

Le projet est un Laravel réel, `benchmaria`, avec un membre MariaDB 12 et un membre Redis 8. Deux
routes du banc lisent et écrivent par le framework : `/bench/read` rend les lignes de `bench_rows`,
le compte de `big_rows` et deux clés de cache, `/bench/write/{label}` écrit une ligne. La base
native est semée avec `native-1` et `native-2`, et le pod écrit `pod`.

Le scénario `crash` coupe la VM trois fois par `kill -9` du processus krunkit ou vfkit :

1. sous un pod allumé, puis la passe de lancement suivante ;
2. avant un geste d'extinction, joué pendant la coupure, puis la passe et un geste d'allumage ;
3. pendant la copie des données natives vers le membre, sur un second projet, `benchcopy`, porteur
   d'une table de 600 000 lignes, 586 Mio, puis la passe et un geste d'allumage.

Il finit par le retour au natif de `benchmaria`, lu dans la base native. Le scénario `upgrade` crée
la Machine avec le client 5.8.10, entre en conteneur, puis la confie au client installé : passe de
lancement, extinction et rallumage, arrêt et redémarrage de la Machine, suppression par
`podman machine rm -f`, recréation par le geste de l'app, retour au natif.

## Résultats de #235

Le passage final, sur le dernier commit de la PR, est en fin de note. Les passages précédents ont
fait sortir les défauts, un par un.

### Le réseau n'était jamais déposé au premier passage en conteneur, #359

Sous les deux providers, le premier geste d'entrée échouait avant toute coupure :

```
requested Quadlet unit fadogen.network was not found
Unit fadogen-benchmaria-pod.service not found.
```

La bascule d'un projet ne déposait que les unités du pod, et seule la passe de lancement déposait
`fadogen.network`. Le geste dépose maintenant les unités livrées avec celles du pod, dans le même
lot. Après le correctif, l'entrée passe en 23 à 26 s sous libkrun, applehv et Podman 5.8.10, copie
faite et 5 unités actives.

### Les fichiers Quadlet revenaient vides après l'arrêt brutal

Après un `kill -9` de la VM, une vingtaine de secondes après le dépôt, chaque fichier déposé
faisait 0 octet, ainsi que la définition du réseau dans le stockage de Podman. La Machine était
tenue après la coupure pour le relevé :

```
podman machine ssh -- ls -la --time-style=full-iso .config/containers/systemd .local/share/containers/storage/networks
-rw-------. 1 core core 0 2026-11-15 19:13:48.195158780 +0100 fadogen-benchmaria-9ae48685-mariadb12-data.volume
-rw-------. 1 core core 0 ... fadogen-benchmaria.pod
-rw-------. 1 core core 0 ... fadogen.network
-rw-r--r--. 1 core core 0 2026-11-15 19:13:48.581221133 +0100 fadogen.json
```

C'est l'allocation retardée d'XFS : rien n'avait forcé l'écriture sur disque. Au boot suivant, le
générateur de Quadlet tire de ces fichiers vides un pod sans nom, `systemd-fadogen-benchmaria`, et
refuse les conteneurs :

```
quadlet-generator[1110]: converting "fadogen-benchmaria-db.container": no Image or Rootfs key specified
fadogen-benchmaria-pod[1921]: level=warning msg="Error reading network config file \"/var/home/core/.local/share/containers/storage/networks/fadogen.json\": EOF"
```

Selon les fichiers vidés, la passe de lancement rendait soit `InitFailed` sur le redémarrage du
pod, soit un succès trompeur : pod actif, membres et réseau éteints, site muet. Ce second cas est
ouvert à part, #362.

Le correctif fait finir le script de dépôt par `sync`. L'inventaire qui précède un redépôt ne liste
plus un fichier vide, si bien que la passe de lancement réécrit un fichier qu'une coupure aurait
vidé quand même. Après lui, les 7 fichiers sont intacts après la coupure, sous les deux providers.

### Le gvproxy de la VM tuée gardait les ports

Une fois les fichiers intacts, la coupure 1 butait sur la cause suivante :

```
fadogen-benchmaria-pod[1329]: Error: starting container 9fd26d2a7294...: something went wrong with the request: "listen tcp 127.0.0.1:20000: bind: address already in use\n"
systemd: fadogen-benchmaria-pod.service: Start request repeated too quickly.
```

Une mesure dédiée sur une Machine de banc, avec un pod qui publie `127.0.0.1:20000`, en donne la
raison sous les deux providers. gvproxy est le frère de la VM, pas son enfant : tous deux sont lancés
par `podman machine init` ou `start`, puis rattachés à launchd.

```
ps -o pid,ppid,pgid,command
98235 1 97884 /opt/podman/bin/gvproxy -mtu 1500 -ssh-port 53283 -listen-vfkit unixgram:///tmp/fmb.WxmU/podman/podman-machine-default-gvproxy.sock ...
98236 1 97884 /opt/podman/bin/vfkit ...
kill -9 98236
lsof -nP -iTCP:20000 -sTCP:LISTEN
gvproxy 98235 florian 19u IPv4 ... TCP 127.0.0.1:20000 (LISTEN)
podman machine stop
Machine "podman-machine-default" stopped successfully
```

gvproxy survit au kill de la VM et à `machine stop`, et `$TMPDIR/podman/gvproxy.pid` le nomme
toujours. Une fois ce gvproxy arrêté par son pid, `machine start` et `machine ssh -- true` sortent
en 0, avec le même port ssh. Sans pod publié, et pendant le premier boot, il est arrivé que gvproxy
meure avec la VM : il n'est pas orphelin à chaque fois.

Le correctif arrête ce gvproxy avant chaque `machine start` d'une Machine lue arrêtée. Il lit le
pidfile, puis vérifie que la commande est un gvproxy dont un argument nomme le socket de la Machine
par défaut. La passe suivante le dit :

```
[bench] log WARN [Machine] gvproxy 9229 outlived the VM of the stopped Machine and still holds its ports, stopping it
[bench] launch pass in 10.072922333s: None
```

Le cas inverse, gvproxy seul tué et VM vivante, laisse une Machine lue `running` dont tout ssh est
refusé. Aucune passe ne la répare, ce qui est ouvert en #364.

### Une VM tuée pendant son premier boot ne redémarre plus

Tuée dans la minute qui suit `podman machine init --now`, la VM repart à chaque démarrage en mode
d'urgence de Fedora CoreOS. La console de la VM, gardée par le banc, le montre :

```
Ignition has failed. Please ensure your config is valid.
coreos-ignition-unique-boot.service: Failed with result 'signal'.
Entering emergency mode.
```

`podman machine start` attend alors son ssh sans fin et sans erreur : il a été coupé après 111
minutes. Le démarrage est maintenant borné à 5 minutes, la commande tuée par SIGKILL au-delà, et
l'erreur `machineStartTimedOut` dit de supprimer la Machine pour la recréer. Une Machine tuée plus
tard, une fois installée, redémarre normalement.

### La copie coupée en plein vol

La coupure 3 tombe pendant la lecture de `big_rows` par la copie. La copie échoue proprement, la
sauvegarde de la cible est gardée, et les deux jetons copy-due restent posés :

```
[bench] event mode:data-copy-complete {"outcome":"failed",...}
[bench] enter benchcopy in 7.946042833s: Err The data of benchcopy could not be copied: the target could not be reloaded from its backup, kept at .../data-backups/fadogen-benchcopy-8186320f-mariadb12-data.to-container.sql.gz
-- tokens
app/units/.copy-due/fadogen-benchcopy-8186320f-mariadb12-data.database.copy-due
app/units/.copy-due/fadogen-benchcopy-8186320f-redis8-data.cache.copy-due
```

Au lancement suivant, la passe rend un succès et le site sert un membre vide, `big_rows` à 0, les
jetons toujours debout. Le geste suivant refait la copie entière et consomme les jetons :

```
[bench] enter benchcopy in 21.034306583s: Ok
read : {"rows":["native-1","native-2"],"big_rows":600000,"cache":"seeded-natively","pod_cache":null}
```

Que la passe serve un membre vide sans rejouer la copie due est ouvert en #363.

### État de l'app pendant la coupure

Pendant la coupure, Podman lit la Machine `stopped` et l'app aussi, sans erreur :
`status ... machine=Some(Stopped)`. Le projet reste en mode conteneur, allumé, sans jeton. Un geste
joué pendant la coupure, ici l'extinction du pod, redémarre la Machine puis réussit : `switch off
benchmaria in 19.822285583s: Ok`. Aucun geste ne rend d'erreur du seul fait de la coupure.

## Résultats de #236

La Machine est créée par Podman 5.8.10, dont le provider par défaut est applehv. Le client 6.0.2 la
voit, la pilote et ne la modifie pas :

```
podman version
Client: Version 6.0.2
Server: Version 5.8.10
podman info --format "{{.Host.CgroupManager}}"
systemd
podman network inspect fadogen --format "{{.Options}}"
map[isolate:strict]
```

Ces trois lectures sont celles de l'étape « the Machine stopped, then booted by the installed
client » du banc, après le redémarrage de la Machine par le client 6.0.2.

| Étape                                | Mesure                                                                           |
| ------------------------------------ | -------------------------------------------------------------------------------- |
| Reprise d'une Machine 5.8.10 allumée | `launch pass in 1.4009455s: None`, 5 unités actives, lecture et écriture du site |
| Extinction puis allumage             | `switch off ... 974.519208ms: Ok`, `enter ... 1.460884541s: Ok`                  |
| Arrêt puis redémarrage de la Machine | `launch pass in 10.336821042s: None`, pod recréé proprement au boot              |
| Machine supprimée                    | `launch pass in 18.684209ms: Some(MachineAbsent)`                                |
| Geste qui la recrée                  | Machine recréée sous libkrun, défaut de 6.0.2, `enter ... 50.579075583s: Ok`     |

Le passage de 5 à 6 ne change ni l'isolation du réseau, `isolate:strict` que l'app pose elle-même,
ni le gestionnaire de cgroups, systemd des deux côtés. Les Units restent lues et pilotées. La
Machine recréée par l'app redonne les Units, le réseau et les volumes, recréés vides. Ce qui vivait
seulement dans la Machine supprimée est perdu, ici la ligne `pod` et la clé de cache écrite par le
pod. Garage n'a pas été joué, il n'est pas membre du pod sous macOS.

### La base native écrasée au retour depuis une Machine recréée, #360

Avant le correctif, le geste qui recréait la Machine rendait Ok sans copie, le projet étant déjà en
mode conteneur, et le site ne répondait plus. Le retour au natif copiait ensuite le membre vide sur
la base native, puis effaçait la sauvegarde comme après toute copie réussie :

```
-- native tables before
bench_rows cache cache_locks failed_jobs job_batches jobs migrations password_reset_tokens sessions users
1 native-1
2 native-2
-- member tables before
[bench] event mode:data-copy-complete {"outcome":"copied",...}
[bench] return benchmaria in 9.438040708s: Ok
-- native tables
ERROR 1146 (42S02) at line 1: Table 'benchmaria.bench_rows' doesn't exist
```

Chaque copie vers un membre pose maintenant un témoin juste avant de partir, la date de création que
Podman donne au volume. Au début de chaque copie, un volume dont la date a changé, ou qui a disparu,
fait poser le jeton copy-due de son membre. Le geste qui recrée la Machine recopie donc les données
natives dans le volume neuf, et le retour ne copie jamais un membre qui ne les a pas reçues. L'ADR
0025 porte l'amendement.

### Écart entre client et moteur

Décision : l'app ne montre pas l'écart entre la version du client et celle du moteur. Le client
6.0.2 pilote la Machine 5.8.10 sans aucune différence que l'app ait à rattraper : passe de
lancement, gestes, arrêt et redémarrage sont verts. Le seul cas où l'écart compte est la recréation
de la Machine, qui change aussi de provider par défaut, et l'app la traite déjà sans rien demander
à l'utilisateur. Aucune issue n'est donc ouverte pour cet affichage.

### Le geste d'allumage rend Ok trop tôt, #361

Après une extinction puis un allumage sans copie, le geste rend Ok 1,5 s après le démarrage, alors
que MariaDB refuse encore les connexions. Une écriture du site arrivée tout de suite après échoue
en 500 :

```
[bench] enter benchmaria in 1.460884541s: Ok
SQLSTATE[HY000] [2002] Connection refused (Connection: mariadb, Host: 127.0.0.1, Port: 3306, ...)
```

## Passage final

Les deux scénarios ont été rejoués sur les correctifs de la PR, le Rust à de0b4a7 :

```bash
scripts/testing/bench-machine.sh crash libkrun /tmp/fmb-final-a
scripts/testing/bench-machine.sh crash applehv /tmp/fmb-final-b
scripts/testing/bench-machine.sh upgrade 5.8.10 /tmp/fmb-final-c
```

Les trois sortent en 0.

| Coupure                          | libkrun                                                                                                                                                           | applehv                                                                                                                              |
| -------------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------ |
| 1, pod allumé                    | gvproxy 9229 survit et l'app l'arrête, `launch pass in 10.072922333s: None`, 5 unités actives, site lu avec `pod`                                                 | gvproxy 13806 survit et l'app l'arrête, `launch pass in 10.692192459s: None`, 5 unités actives, site lu avec `pod`                   |
| 2, extinction pendant la coupure | gvproxy 10815 arrêté, `switch off ... 19.822285583s: Ok`, `launch pass in 417.547541ms: None`, `enter ... 1.781742334s: Ok`, site lu                              | gvproxy 14982 arrêté, `switch off ... 20.001706208s: Ok`, `launch pass in 409.671542ms: None`, `enter ... 1.706108916s: Ok`, site lu |
| 3, copie de 600 000 lignes       | aucun gvproxy survivant, copie `failed` avec sauvegarde et jetons gardés, passe `None` avec `big_rows` à 0, geste suivant `Ok` en 21,0 s avec `big_rows` à 600000 | même chose, geste suivant `Ok` en 20,7 s avec `big_rows` à 600000                                                                    |
| Retour au natif                  | `return benchmaria in 10.378764458s: Ok`, `bench_rows` natif : `native-1`, `native-2`, `pod`                                                                      | `return benchmaria in 10.099700542s: Ok`, `bench_rows` natif : `native-1`, `native-2`, `pod`                                         |

La ligne `pod`, écrite dans le membre avant la première coupure, a survécu à trois arrêts brutaux et
revient dans la base native. Le port ssh de la Machine reste le même à chaque redémarrage.

Mise à jour 5.8.10 vers 6.0.2, sur Machine recréée :

```
[bench] launch pass in 20.405833ms: Some(MachineAbsent)
[bench] log WARN [Mode] The Database volume of benchmaria is not the one its data was copied into, created at 2026-11-15 22:10:38.588610604 +0100 CET then and 2026-11-15 22:12:07.907166317 +0100 CET now: the member is owed its data again
[bench] event mode:data-copy-complete {"outcome":"copied",...}
[bench] enter benchmaria in 57.240937125s: Ok
read : {"rows":["native-1","native-2"],"big_rows":null,"cache":"seeded-natively","pod_cache":null}
-- native tables before
1 native-1
2 native-2
[bench] return benchmaria in 10.246625625s: Ok
-- native tables
1 native-1
2 native-2
```

Le geste qui recrée la Machine reconnaît les volumes neufs et y recopie les données natives, et le
site répond de nouveau. Le retour copie un membre rempli, et la base native garde ses lignes.

Les contrôles du front passent, sans serveur de développement : `vp run lint` et
`vp run format:check` à de0b4a7, puis `vp exec tsc --noEmit`, `vp run typecheck:tests` et
`vp run i18n:check` à 842ec61, qui ne change que la clé de traduction.

## Correctifs de #361 à #364

Le script du banc mesure maintenant chacun des quatre défauts. Les étapes ajoutées :

- #361 : `switched off then on, written to at once` éteint puis rallume le pod et écrit aussitôt.
  La coupure 2 et la mise à jour écrivent elles aussi juste après le geste.
- #362 : `a member stopped under a running pod` arrête l'unité de MariaDB par ssh dans la Machine,
  pod toujours démarré, puis joue la passe de lancement et rallume le pod.
- #363 : la passe qui suit la coupure 3 doit rendre `None` et lire `big_rows` à 600000, jetons
  consommés.
- #364 : `cut 4: gvproxy killed under a running VM` tue le seul gvproxy, VM toujours en marche, et
  la passe suivante doit rendre `None`.

### Premier passage, 79b2d9f

La mise à jour sort en 0. Les deux scénarios d'arrêt brutal sortent en 101 à la coupure 4. L'app
voit bien le ssh refusé et arrête la Machine pour la redémarrer, mais `podman machine stop` 6.0.2,
VM pourtant arrêtée, sort en 125 :

```
unable to clean up gvproxy: looking up PID ...: process does not exist
```

L'app prenait cette sortie pour un arrêt manqué. Deux corrections, à 9eda304 : le fichier de PID
de gvproxy qui ne nomme plus aucun processus est retiré avant l'arrêt, et un arrêt en erreur qui
laisse la Machine lue `stopped` est suivi du démarrage.

### Second passage, 9eda304

```bash
scripts/testing/bench-machine.sh crash libkrun /tmp/fmb-366b-libkrun
scripts/testing/bench-machine.sh crash applehv /tmp/fmb-366b-applehv
```

Les deux sortent en 0, `/Users/Shared/Fadogen` rendu tel quel.

| Étape                           | libkrun                                                                                                                            | applehv                                                 |
| ------------------------------- | ---------------------------------------------------------------------------------------------------------------------------------- | ------------------------------------------------------- |
| #361, écriture après l'allumage | `enter benchmaria in 3.424623583s: Ok`, ligne `rightafter` écrite                                                                  | `enter ... 3.153325542s: Ok`, ligne `rightafter` écrite |
| #362, membre arrêté sous le pod | passe `Some(InitFailed(...))` qui nomme `fadogen-benchmaria-db.service`, puis `enter ... Ok` et ligne `member` écrite              | même chose                                              |
| #364, gvproxy tué               | trois refus ssh, Machine arrêtée puis redémarrée, `launch pass in 36.849706916s: None`, 6 unités actives, `ssh answers`            | même chose, `launch pass in 21.156960334s: None`        |
| #363, copie coupée              | copie `failed`, jetons gardés, puis `launch pass in 30.39347575s: None` qui refait la copie, jetons consommés, `big_rows` à 600000 | même chose, `launch pass in 32.350457875s: None`        |
| Retour au natif                 | `bench_rows` natif : `native-1`, `native-2`, `pod`, `cut2`, `rightafter`, `member`                                                 | même chose                                              |

La passe qui suit la coupure 4 journalise le retrait du fichier de PID :

```
[bench] log WARN [Machine] The running Machine refused ssh (3/3): ssh: connect to host localhost port 64700: Connection refused
[bench] log WARN [Machine] The default Machine reads running but refuses ssh: restarting it
[bench] log WARN [Machine] The gvproxy pid file names 63942, which no longer runs: removing it
[bench] event mode:machine-state-changed {"state":"stopped"}
[bench] event mode:machine-state-changed {"state":"starting"}
[bench] event mode:machine-state-changed {"state":"running"}
[bench] launch pass in 36.849706916s: None
```

La coupure 3 joue aussi le dernier correctif de la revue de #365, le témoin du volume écrit avant
la copie : interrompue par la VM tuée, la copie est reprise au lancement sur le même volume, sans
que le lancement suivant la réclame de nouveau.

### Troisième passage, 74ac4e8

Le dernier commit fait retenter au lancement un chargement du schéma resté dû et efface l'erreur
d'un pod trouvé réparé. Les quatre bancs ont été rejoués dessus :

```bash
scripts/testing/bench-machine.sh crash libkrun /tmp/fmb-366c-libkrun
scripts/testing/bench-machine.sh crash applehv /tmp/fmb-366c-applehv
scripts/testing/bench-machine.sh upgrade 5.8.10 /tmp/fmb-366c-upgrade
make test-linux-bench
```

Tous sortent en 0. Les étapes de #361 à #364 rendent la même chose qu'au second passage : passe
`None` après gvproxy tué, en 35,8 s sous libkrun et 21,9 s sous applehv, passe `None` qui refait la
copie coupée avec `big_rows` à 600000, membre arrêté nommé puis rallumé. Sous la mise à jour,
l'extinction puis l'allumage rendent `enter benchmaria in 3.312565333s: Ok` et l'écriture
`newclient` passe aussitôt. Le banc Linux joue ses 44 étapes, 1668 tests verts, le seul `Err` étant
le refus attendu d'un arbre qui n'appartient pas à l'utilisateur.

Deux observations sans défaut. Sous applehv, le journal du pod porte `pasta[...]: Couldn't get any
nameserver address` pendant l'arrêt de l'ancien pod, sans effet sur la suite. Au retour au natif,
PHP-FPM 8.4 trouve un processus orphelin sur le port 9084 et l'arrête, comme avant cette PR.

## Non joué

- Garage en membre du pod : il ne l'est que là où la plateforme ne sert pas de binaire natif,
  Windows aujourd'hui.
- Windows et Linux : #235 et #236 visent la Machine de macOS. Linux n'a pas de Machine, et la
  Machine WSL relève du banc de `container-mode-windows-wsl-bench.md`.
- Un arrêt brutal de l'hôte entier, distinct de la mort du seul processus de la VM.
