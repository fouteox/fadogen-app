# Banc du mode conteneur sous Windows via WSL

Banc des 2026-09-19 et 2026-09-20 pour l'issue [#148](https://github.com/fouteox/fadogen-app/issues/148), qui ouvre le milestone « Mode conteneur Windows ». Question : la machine WSL de Podman porte-t-elle le mode conteneur, et à quel prix ? Aucune ligne de `src-tauri/src/` n'a changé : tout ce qui suit est joué par un script, sur un runner jetable.

Chaque affirmation cite son run et sa ligne, sous la forme « run 4, l. 323 ». Les huit journaux sont versés dans [`windows-wsl-bench-runs/`](windows-wsl-bench-runs/), tels que le runner les a écrits, la seule clé secrète de Garage caviardée, numéros de ligne conservés. Ce qui est lu dans un source et non mesuré est nommé comme tel.

## Ce qui contredit ou déplace l'existant

À lire d'abord, avant les mesures.

- **Le réseau en mode utilisateur est obligatoire, et la passerelle est `192.168.127.254`.** Avec `--user-mode-networking`, cette adresse joint un service lié au seul `127.0.0.1` de Windows, sous Podman 5.4.2 comme 6.1.2, depuis un conteneur simple comme depuis un pod Quadlet : run 2, l. 322-323 et 355-356, run 4, l. 323-324 et 356-357. Sans ce mode, aucune des adresses sondées ne répond, pas même pour le serveur lié à `0.0.0.0` : run 3, l. 318-329, run 5, l. 320-331. La passerelle WSL elle-même n'a été sondée que sous le client 6.1.2, où `host.containers.internal` la désigne : run 5, l. 312 et 328-331. Sous le 5.4.2, `172.23.144.1` n'a reçu aucune requête : run 3, l. 315.
- **`host.containers.internal` ne mène nulle part, dans aucune des quatre configurations, et sa valeur change avec la version.** L'issue attendait `192.168.127.1`. La 6.1.2 donne bien cette adresse en mode utilisateur, et elle expire : run 4, l. 315 et 329-332. La 5.4.2 donne `169.254.1.2`, connexion refusée, avec ou sans le mode : run 2, l. 314 et 328-331, run 3, l. 310 et 326-329. Sans le mode, la 6.1.2 donne la passerelle WSL `172.24.64.1`, qui expire : run 5, l. 312 et 328-331. Le code écrit aujourd'hui ce nom pour macOS : sous Windows il faut l'adresse.
- **Le client 5.4.2 ne donne pas un moteur 5.4.** `podman machine init` du client 5.4.2 tire `quay.io/podman/machine-os-wsl:5.4`, qui est une Fedora 41 portant Podman **5.6.1** : run 2, l. 31, 139-142 et 259-267. Le client 6.1.2 tire `quay.io/podman/machine-os:6.1`, Fedora 44 et Podman 6.1.2 : run 4, l. 31, 142-144 et 260-268. Le plancher 5.4 de [#146](https://github.com/fouteox/fadogen-app/issues/146) reste un plancher de client sous Windows, et le moteur qu'il amène est plus récent que lui. Aucun moteur 5.4 n'a donc été mesuré ici.
- **Le montage du projet coûte un facteur 45 sur une commande artisan.** Un Laravel 13.32.0 de 8921 fichiers, monté depuis `D:\` en 9p : `php artisan --version` prend 7,2 à 7,7 s par le montage contre 0,15 à 0,17 s depuis une copie dans la machine, et la lecture de tout l'arbre 39 à 42 s contre 0,13 à 0,17 s : run 7, l. 957-984. Le run 8 redonne le même ordre, 9 à 10 s contre 0,2 à 0,4 s : l. 959-996. C'est la mesure qui pèse le plus sur le milestone, et elle appelle une décision avant tout ticket de montage.
- **L'utilisateur rootless est `user`, pas `core`.** `uid=1000(user)`, `HOME=/home/user`, et `RemoteUsername` vaut `user` : run 2, l. 103 et 275-276, run 4, l. 101 et 276-277. L'ADR 0003 décrit `~core`. Le code dépose par `~`, que le shell de la machine développe, donc il tombe juste sans rien changer.
- **Une variable d'environnement suffit à casser `machine init`.** Le run 1 a échoué parce que le banc exportait `WSL_UTF8=1` : Podman 5.4.2 décode la sortie de `wsl -l --quiet` en UTF-16, lu dans `getAllWSLDistros` de `pkg/machine/wsl/machine.go`, ne voit plus la distribution qu'il vient d'installer, l'installe une seconde fois et bute sur `ERROR_ALREADY_EXISTS` : run 1, l. 39-45. Le banc n'a mesuré que ce cas, le sien. La conséquence pour l'app est une déduction : ne pas transmettre cette variable à `podman`.

Tout le reste confirme l'issue : la virtualisation imbriquée du runner porte la machine, systemd est le PID 1, le linger est posé, le générateur lit `~/.config/containers/systemd`, un `.pod` portant `[Install]` revient après un arrêt de la machine et tient six minutes d'inactivité, le port publié répond sur le `127.0.0.1` de Windows, le conteneur lit et écrit le projet, Typesense et Garage tournent, et la sonde d'écriture de l'ADR 0014 passe telle que le code la joue.

## Banc

- Runner GitHub `windows-2025`, par `workflow_dispatch`, sur la branche `bench/148-windows-wsl-runs`. Hôte : Windows Server 2025 Datacenter, build 26100, WSL 2.7.13.0, noyau 6.18.33.2, version 2 par défaut, aucune distribution installée : run 2, l. 3-15.
- Podman vient de l'archive `podman-remote-release-windows_amd64.zip` de sa release, somme de contrôle vérifiée contre `shasums`, sans installeur : run 2, l. 22-28. L'archive porte `podman.exe`, `gvproxy.exe` et `win-sshproxy.exe`, et elle suffit.
- Machine par défaut de Podman : 1 CPU, 2 Gio, 100 Gio, rootless : run 2, l. 94-107. `machine init` prend 44 à 59 s, `machine start` 8 à 11 s, d'après les résumés des runs 2 à 5.
- Deux serveurs Python sur l'hôte, l'un lié à `127.0.0.1:18080`, l'autre à `0.0.0.0:18081`. Le second distingue un loopback hors d'atteinte d'un hôte hors d'atteinte.
- Membres de banc : `alpine:3.22`, `php:8.4-cli-alpine`, `typesense/typesense:30.1`, `dxflrs/garage:v2.4.1`.

| Run | Identifiant | Podman | Mode utilisateur | Portée                                            |
| --- | ----------- | ------ | ---------------- | ------------------------------------------------- |
| 1   | 35440012499 | 5.4.2  | oui              | `machine init` cassé par `WSL_UTF8`               |
| 2   | 35440134225 | 5.4.2  | oui              | Première passe                                    |
| 3   | 35440304272 | 5.4.2  | non              | Première passe                                    |
| 4   | 35440308501 | 6.1.2  | oui              | Première passe                                    |
| 5   | 35440312138 | 6.1.2  | non              | Première passe                                    |
| 6   | 35440618582 | 5.4.2  | oui              | Passes suivantes, Laravel non créé                |
| 7   | 35441151462 | 6.1.2  | oui              | Passes suivantes, complètes                       |
| 8   | 35495114959 | 6.1.2  | oui              | Passes suivantes sans attente, listes de fichiers |

## Lancer

GitHub ne garantit pas la virtualisation imbriquée dont la machine WSL a besoin, donc le lancement reste un geste du mainteneur.

```bash
gh workflow run windows-wsl-bench.yml --ref main -f podman_version=6.1.2 -f user_mode_networking=true -f idle_seconds=360
```

`--ref` accepte une branche, le workflow étant présent sur `main`. Le journal complet et le résumé sortent en artefact, `bench.log` et `summary.md`, et le résumé s'affiche sur la page du run. `scripts/testing/windows-wsl-bench/bench.ps1` journalise chaque mesure avec son code de sortie et poursuit après un refus : un échec est un résultat, et ne doit pas cacher les mesures suivantes. Le script sort toujours en 0. Une passe complète dure une quinzaine de minutes, dont six d'attente, que `idle_seconds=0` retire.

## Passerelle

Depuis un conteneur simple, puis depuis le pod Quadlet du banc, avec le même résultat dans les deux cas.

| Podman | Mode utilisateur | `192.168.127.254`         | `192.168.127.1` | `host.containers.internal` | Lignes                       |
| ------ | ---------------- | ------------------------- | --------------- | -------------------------- | ---------------------------- |
| 5.4.2  | oui              | répond, les deux serveurs | expire          | `169.254.1.2`, refusé      | run 2, l. 314-331 et 345-364 |
| 5.4.2  | non              | expire                    | expire          | `169.254.1.2`, refusé      | run 3, l. 310-329 et 344-365 |
| 6.1.2  | oui              | répond, les deux serveurs | expire          | `192.168.127.1`, expire    | run 4, l. 315-332 et 346-365 |
| 6.1.2  | non              | expire                    | expire          | `172.24.64.1`, expire      | run 5, l. 312-331 et 346-367 |

En mode utilisateur, le conteneur sort par l'interface `podman-usermode`, route par défaut `192.168.127.1` : run 2, l. 319-321. Sans lui, il sort par `eth0` vers la passerelle WSL : run 5, l. 317.

Sans le mode utilisateur, le serveur lié à `0.0.0.0` reste muet à la passerelle WSL, sous le seul client 6.1.2. Le banc ne dit pas pourquoi : le pare-feu de Windows est une hypothèse, et il n'a pas été sondé. La double écoute des services natifs que l'ADR 0025 gardait en réserve n'est donc pas prouvée impossible, elle est seulement sans preuve, là où la voie du mode utilisateur en a une.

Le sens inverse tient : un port publié sur `127.0.0.1` par un conteneur répond depuis le `127.0.0.1` de Windows, `200 {"ok":true}` pour Typesense et `403` pour l'API S3 de Garage, réponse attendue d'une requête sans signature : run 7, l. 458 et 586. Le Proxy local peut donc rendre un projet conteneur vers son port publié, comme sous macOS.

Le banc n'a pas lu l'adresse du pair vue par le serveur de l'hôte. Que Windows voie la connexion arriver de `127.0.0.1` se déduit de ce que le serveur lié au seul loopback répond, sans être journalisé.

## Utilisateur, systemd et dépôt

- Utilisateur rootless `user`, uid 1000, `XDG_RUNTIME_DIR=/run/user/1000` dans la session de `podman machine ssh` : run 2, l. 275-277.
- systemd est le PID 1. Le système lit `degraded` sous la Fedora 41 du client 5.4.2 et `running` sous la Fedora 44 du client 6.1.2, le gestionnaire utilisateur `running` dans les deux : run 2, l. 279-282, run 4, l. 280-283. L'unité fautive du `degraded` n'a pas été relevée.
- `Linger=yes` dès l'init, sans geste de l'app : run 2, l. 283-284. Le chantier du linger de Linux, [#190](https://github.com/fouteox/fadogen-app/issues/190), n'a pas d'équivalent ici.
- `~/.config/containers/systemd` n'existe pas d'origine, et le générateur `podman-user-generator` est bien présent : run 2, l. 286-287. Une fois le dossier créé et deux fichiers déposés, le générateur en mode `--dryrun` rend 17 lignes au nom du pod, et `fadogen-bench148-pod.service` démarre, `UnitFileState=generated` : run 2, l. 289-294. C'est le dossier que lit le générateur.
- Le gestionnaire de cgroups est `cgroupfs` sous le moteur 5.6.1 et `systemd` sous le 6.1.2 : run 2, l. 127, run 4, l. 129. Sans effet mesuré sur le pod.

## Retour du pod et tenue

Après `podman machine stop` puis `start`, le pod est de retour sans aucun geste, avec un nouvel identifiant et un nouvel horodatage d'activation, et le linger tient : run 2, l. 292-294 contre 411-416, run 4, l. 293-295 contre 423-428. Le `[Install]` du fichier `.pod` suffit, comme sous macOS et Linux.

Six minutes sans qu'aucune commande du banc ne touche la machine : les deux distributions lisent toujours `Running` par `wsl --list --running`, qui ne réveille rien, l'heure de départ du PID 1 n'a pas bougé, et le pod garde son identifiant et son horodatage : run 6, l. 430-443, run 7, l. 431-444. WSL n'a donc pas arrêté l'instance. Ce que le banc ne sépare pas : qui la tient. Les processus `gvproxy` et `win-sshproxy` de Podman vivaient côté Windows pendant l'attente, et une machine démarrée sans le mode utilisateur n'a pas été laissée inactive.

## Montage du projet

- Podman monte `D:\a\_temp\bench148\project` tel quel par `-v`, et le conteneur voit un 9p `drvfs`, `uid=1000;gid=1000` : run 4, l. 369. Le projet du runner vit sur `D:`, et `C:` n'a pas été monté.
- Depuis la machine, le même dossier se nomme `/mnt/d/a/_temp/bench148/project`, chemin que le banc compose lui-même depuis `D:\a\_temp\bench148\project` : le listing par ce nom rend les trois fichiers, et la sonde d'écriture, qui monte ce nom des deux côtés du volume, passe : run 4, l. 382-384, run 7, l. 989-992. L'identité de chemin est perdue, comme l'ADR 0014 le prévoyait.
- Lecture et écriture passent dans les deux sens : le fichier de Windows se lit du conteneur, et celui du conteneur se lit de Windows : run 4, l. 373-375 et 392-394.
- Tout est en `rwxrwxrwx`. Le conteneur voit le propriétaire `0:0`, la machine `1000:1000` : run 4, l. 378-384. L'uid 33 écrit sans refus : run 4, l. 376 et 380. Le `User=0:0` que Linux impose au membre PHP n'a donc pas d'objet ici, et le membre peut garder l'uid de l'image comme sous macOS.
- `find` liste les mêmes 8921 fichiers par le montage et dans la copie, écart nul : run 8, l. 974-983.

## Latence à travers le montage

Laravel 13.32.0 créé sur l'hôte par Composer, `vendor` compris, lu par `php:8.4-cli-alpine`, trois tours de chaque mesure, d'abord par le montage puis depuis une copie `cp -a` dans le système de fichiers du conteneur.

| Mesure                  | Par le montage | Depuis la copie | Lignes            |
| ----------------------- | -------------- | --------------- | ----------------- |
| Lecture de tout l'arbre | 39,3 à 42,4 s  | 0,13 à 0,17 s   | run 7, l. 957-974 |
| `php artisan --version` | 7,2 à 7,7 s    | 0,15 à 0,17 s   | run 7, l. 961-984 |
| Lecture de tout l'arbre | 47,5 à 67,9 s  | 0,29 à 0,36 s   | run 8, l. 959-986 |
| `php artisan --version` | 9,0 à 9,9 s    | 0,18 à 0,36 s   | run 8, l. 963-996 |

Au run 7 le premier tour vaut les suivants. Au run 8 il est plus lent, 67,9 s puis 48,3 et 47,5, sans que les suivants approchent la copie : aucun cache ne rattrape le coût. `artisan --version` ne charge qu'une fraction du framework, une requête web réelle en chargera davantage. La mesure vaut pour une machine que `podman machine inspect` dit à 1 CPU et où `podman info` en lit 2, run 7, l. 93 et 139, et pour un disque `D:` de runner, et un poste de développeur donnera d'autres chiffres, mais pas un autre ordre de grandeur sans changer de voie. Deux voies existent, aucune mesurée : garder le projet dans le système de fichiers de la machine, ou n'y garder que `vendor` par un volume. Issue #225 has since measured both, with the project on `C:`, an HTTP request and the virtiofs transport of WSL: see [the placement bench note](container-mode-windows-placement-bench.md).

Anomalie non expliquée : le script de lecture PHP compte 8073 fichiers par le montage et 8921 dans la copie, de façon stable, alors que `find` en liste 8921 des deux côtés : run 7, l. 957 contre 972, run 8, l. 959 contre 974-984. Le montage n'omet donc rien. Le script ne compte que les entrées pour lesquelles `isFile()` répond vrai, ce qui désigne cet appel sans le prouver : la cause n'est pas établie. L'hôte, lui, compte 8919 fichiers par `Get-ChildItem`, run 7, l. 942, contre 8921 dans le conteneur, dont le script de lecture copié ensuite, et le dernier fichier d'écart n'est pas identifié. Les temps du montage portent sur 8073 fichiers et 41 Mo, ceux de la copie sur 8921 fichiers et 49 Mo : le facteur réel est un peu supérieur à celui du tableau.

## Sonde d'écriture de l'ADR 0014

Jouée comme `probe_with_token` la joue dans `src-tauri/src/domain/services/mode/probe.rs` : le jeton sur l'entrée standard de `podman machine ssh`, `tee` en point d'entrée, le fichier relu côté hôte. L'entrée standard traverse `podman machine ssh` sous Windows, le fichier arrive sur `D:` et porte le jeton : run 7, l. 989-992, run 6, l. 708-711. Le fichier relu porte deux octets de plus que le jeton, `0D-0A`. Le banc ne sépare pas leur origine : l'hypothèse est une fin de ligne que PowerShell ajoute en passant une chaîne à une commande native, non vérifiée. Le code Rust écrit ses octets lui-même, donc la sonde du code reste à jouer pour le savoir. La sonde a besoin du chemin traduit, que le code ne sait pas encore produire.

## Typesense et Garage

- `typesense/typesense:30.1` démarre et répond `{"ok":true}` sur son port publié, depuis Windows, à la deuxième ou à la quatrième tentative, espacées d'une seconde par le script : run 6, l. 456-459, run 7, l. 457-458.
- `dxflrs/garage:v2.4.1` prend sa configuration par un volume, écrite par un conteneur jetable, et ses métadonnées et données par deux autres. L'initialisation suit les commandes de `garage/initializer.rs`, par `podman exec` : identifiant du nœud, `layout assign`, `layout apply --version 1`, clé, bucket, droits. Après `podman restart`, la version 1 du layout et le bucket sont toujours là : run 7, l. 561-565, run 6, l. 556-566. L'image n'a pas de shell, donc tout passe par le binaire `/garage`.
- Non joué : les deux images en membres d'un pod Quadlet, et un client S3 ou Typesense réel depuis le membre PHP.

Le 2026-09-20, [#230](https://github.com/fouteox/fadogen-app/issues/230) fait des deux images des membres du pod, et rien de ce ticket n'a tourné sous Windows. Deux écarts avec le script du banc, `scripts/testing/windows-wsl-bench/garage.sh` : la configuration entre dans son volume par l'image PHP du projet et non par une Alpine, que le catalogue n'épingle pas, écrite à côté puis renommée, et le nœud écoute sur `127.0.0.1` et non sur `[::]`, le loopback du pod suffisant à ses voisins. Le « non joué » ci-dessus reste entier et revient à [#233](https://github.com/fouteox/fadogen-app/issues/233).

## Ce que le banc a appris sur lui-même

- `bench.ps1`, écrit sous macOS sans PowerShell, a tourné sans erreur de syntaxe dès le run 1. Son seul défaut propre était l'export de `WSL_UTF8`, décrit plus haut.
- Le PHP du runner n'a pas `ext-fileinfo`, ce qui fait refuser l'installation de Laravel par Composer : run 6, l. 605-610. Le banc l'ignore par `--ignore-platform-req`, le PHP qui lit l'arbre étant celui du conteneur.
- Podman relaie la sortie UTF-16 de `wsl.exe` telle quelle, d'où des lignes aux lettres espacées dans certains journaux : run 2, l. 38.
- Au démarrage, Podman signale qu'un autre processus écoute déjà sur le tube Docker par défaut du runner : run 2, l. 62. Sans effet sur les mesures.

## Prérequis de l'hôte, par #232

Le 2026-09-20, [#232](https://github.com/fouteox/fadogen-app/issues/232) donne à la détection du Moteur un bloqueur de plus, `wslUnavailable`, distinct de `podmanNotInstalled`. Rien de cette section n'a tourné sous Windows : le portail reste fermé jusqu'à [#234](https://github.com/fouteox/fadogen-app/issues/234), et tout ce qui suit est lu dans le code de Podman, sauf la sortie d'un WSL sain, qui vient du banc.

Ce que l'app sonde : `wsl --status`, lancée par elle, avec `WSL_UTF8=1` sur cette seule commande. Aucune commande `podman` en lecture seule ne dit qu'un WSL manque. `podman --version` répond sans toucher au provider. `podman machine list` lit les fichiers de configuration des machines et ne demande leur état qu'à celles qui existent : `pkg/machine/shim/host.go`, l. 31-45 au tag v5.4.0 et l. 38-70 au tag v6.0.2. Seule `podman machine init` rencontre un WSL absent, et la 5.4.0 entreprend alors de l'installer, boîte de dialogue et `dism` compris : `checkAndInstallWSL` et `attemptFeatureInstall`, `pkg/machine/wsl/machine.go`, l. 313-346 et 348-395 au tag v5.4.0. L'app ne doit jamais provoquer ce chemin, donc elle sonde avant.

Comment la sortie est lue : comme Podman la lit. La 5.4.0 cherche « kernel file is not found » dans la sortie décodée en UTF-16 et prend un code de sortie non nul pour un WSL absent : `pkg/machine/wsl/wutil/wutil.go`, l. 90-108 et 121-130. La 6.0.2 pose `WSL_UTF8=1`, ajoute « The Windows Subsystem for Linux is not installed » et les deux textes de la fonctionnalité « Virtual Machine Platform » éteinte, et garde la règle du code de sortie : même fichier, l. 17-23, 31-35 et 54-122. Les textes sont identiques au tag v6.1.2. Les fixtures des tests de l'app sont celles du test de Podman, `wutil_test.go`, l. 13-46 au tag v6.0.2, et la sortie d'un WSL sain est celle du run 4, l. 14.

| Lecture                                           | Statut de l'app                  | Commande nommée                   |
| ------------------------------------------------- | -------------------------------- | --------------------------------- |
| texte « is not installed », ou échec sans texte   | `NotInstalled`                   | `wsl --install --no-distribution` |
| texte « kernel file is not found »                | `KernelMissing`                  | `wsl --update`                    |
| l'un des deux textes « Virtual Machine Platform » | `VirtualMachinePlatformDisabled` | `wsl --install --no-distribution` |
| `wsl.exe` introuvable                             | `NotInstalled`                   | `wsl --install --no-distribution` |
| rien de tout cela, code 0                         | `Ready`                          | aucune                            |

Les deux commandes sont celles que `wsl.exe` imprime lui-même dans ces textes. `--no-distribution` est repris du texte de la fonctionnalité éteinte pour le WSL absent aussi, Podman n'ayant l'usage d'aucune distribution de l'utilisateur. L'app ne lance aucune des deux : elles demandent des droits administrateur. Un texte connu l'emporte sur le code de sortie, là où la 6.0.2 lit tout échec comme un WSL absent : l'app garde ainsi la commande du noyau manquant. Une sonde sans réponse, délai de 30 s dépassé ou erreur de lancement, rend le bloqueur `wslProbeFailed` et ne dit rien de WSL.

Une version par défaut à 1 ne bloque pas : Podman importe sa distribution par `wsl --import … --version 2` quelle que soit la valeur par défaut, `pkg/machine/wsl/machine.go`, l. 84 au tag v6.0.2. Le composant WSL 1 éteint ne bloque pas non plus, `IsWSLInstalled` de la 6.0.2 ne le lisant pas : `wutil.go`, l. 80-83.

Le plancher 5.4 se lit sur le client seul. `detect` n'appelle que `podman --version` et ne demande jamais sa version au moteur de la machine : le client 5.4.2 du run 2 et son moteur 5.6.1 passent donc le plancher, tenu par le test `the_floor_is_read_on_the_client_and_never_on_the_engine_of_the_machine`. C'était déjà vrai avant ce ticket, qui n'ajoute que le test.

Versions de Windows : aucune garde dans l'app. Qualifié par ce banc : Windows Server 2025 au build 26100, celui de Windows 11 24H2, x86_64, avec WSL 2.7.13 déjà installé. Non qualifié, et non refusé : Windows 10, Windows 11 de bureau, arm64. Lu et non mesuré : le provider WSL de Podman 6.0.2 et 6.1.2 ne refuse lui-même que les builds antérieurs à 18362 et n'installe rien d'automatique avant 19041, `pkg/machine/wsl/machine.go`, l. 303-309. L'issue disait que Podman 6 n'installe plus WSL : à la lecture, la 6 a perdu le contrôle préalable et l'installation du noyau de la 5.4, mais active encore les deux fonctionnalités Windows par `dism` quand l'import échoue sur une erreur HCS, `stubber.go`, l. 48-55 et `machine.go`, l. 351-369 au tag v6.0.2.

Non mesuré, faute d'un hôte sans WSL :

- La sortie réelle et le code de sortie de `wsl --status` sur un Windows sans WSL, avec le noyau manquant, et avec la fonctionnalité éteinte. Le banc n'a relevé que le code de la dernière des trois commandes de son étape `host`, pas celui de `--status`.
- Un Windows localisé. Les textes lus sont anglais : un WSL français au noyau manquant ou à la fonctionnalité éteinte, s'il sort en 0, se lit `Ready`, et l'échec n'apparaît qu'à `machine init`. Un WSL absent qui sort en erreur se lit `NotInstalled` dans toutes les langues.
- L'encodage du `wsl.exe` livré avec Windows, qui ignore `WSL_UTF8`. L'app décode l'UTF-16LE quand la sortie porte un octet nul, sur la foi du décodage de la 5.4.0.
- Que `wsl --install --no-distribution` suffise sur un Windows 10, et le redémarrage qu'il demande.

## Non joué

- **Windows 10.** Aucun runner GitHub ne l'offre, et l'hôte du banc est un Windows Server 2025 au build 26100, celui de Windows 11 24H2. Que Podman 6 refuse Windows 10 vient de l'issue et n'a pas été mesuré. La question que le plancher 5.4 rouvrait reste ouverte, et demande une vraie machine Windows 10.
- **Un vrai Windows 11 de bureau.** Édition Famille ou Pro, pare-feu et antivirus d'un poste, projet sur `C:` sous le profil de l'utilisateur, WSL installé par l'utilisateur. Le runner arrive avec WSL déjà installé et un compte administrateur : l'installation de WSL et ses droits n'ont pas été mesurés, et la détection d'un WSL absent de [#232](#prérequis-de-lhôte-par-232) repose sur une lecture du code de Podman.
- **Un moteur 5.4 dans la machine.** Le client 5.4.2 amène un moteur 5.6.1, et rien n'a forcé une image plus ancienne.
- **Le mode réseau `mirrored` de WSL**, qui change la portée du loopback, et toute configuration de `.wslconfig`.
- **L'adresse du pair vue par le service natif**, et de vrais Mailpit, Reverb, Typesense et Garage natifs joints par `192.168.127.254`. Les serveurs du banc sont des scripts Python.
- **Le redémarrage de Windows**, l'extinction de WSL par `wsl --shutdown`, et le retour de la machine au login. Seuls `podman machine stop` et `start` ont été joués. Rien ne dit qui redémarre la machine après un reboot de l'hôte.
- **Une inactivité plus longue que six minutes**, une machine sans le mode utilisateur laissée inactive, et la mise en veille du poste.
- **Les gestes de l'app.** Aucun code de Fadogen n'a tourné sous Windows : ni `PodmanCli`, ni le dépôt des Units par `podman machine ssh`, ni les copies de données. Le banc du code viendra en fin de milestone, comme [#192](https://github.com/fouteox/fadogen-app/issues/192) pour Linux.
- **Les images du catalogue.** `serversideup/php`, MariaDB, MySQL, PostgreSQL, Redis et Valkey n'ont pas été tirées, et le démarrage à froid d'un pod complet face à `TimeoutStartSec=90` n'a pas été mesuré.
- **Une requête HTTP Laravel.** L'issue demandait la latence d'une requête qui lit tout le projet. Le banc a mesuré `php artisan --version` et la lecture de l'arbre, jamais une requête servie par FrankenPHP.
- **La latence sous le client 5.4.2.** Le Laravel n'a pas été créé au run 6, et les runs 7 et 8 sont en 6.1.2.
- **Un projet sur `C:`**, donc la traduction vers `/mnt/c` que l'issue nomme. Le runner travaille sur `D:`.
- **inotify à travers le montage**, que l'issue écartait comme sans effet sur Fadogen.
- **Les voies de contournement de la latence**, projet ou `vendor` dans le système de fichiers de la machine.
- **L'architecture arm64 de Windows.**
