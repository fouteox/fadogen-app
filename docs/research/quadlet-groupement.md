# Mécanismes de groupement Quadlet/systemd pour les conteneurs d'un même projet

Recherche pour l'issue #28, nourrit l'arbitrage #25. Sources primaires consultées le
2026-08-24 : `podman-systemd.unit(5)` sur docs.podman.io (branche main, ~6.x),
code source du générateur Quadlet (`containers/podman`, branche main), man pages
systemd depuis les sources XML (`systemd/systemd`, branche main, ~v257), NEWS systemd
v249, `podman-pod-create(1)`. Contexte cible : Podman 6 rootless dans une machine
Podman sur macOS, units user dans `~/.config/containers/systemd/` de la VM, linger
activé pour l'utilisateur `core` par l'ignition (ADR 0003).

## 0. Socle : comment Quadlet produit et « installe » les units

Faits transverses dont dépendent tous les mécanismes ci-dessous.

- **Génération au boot et au daemon-reload.** « These files are read during boot
  (and when `systemctl daemon-reload` is run) »
  ([podman-systemd.unit(5), Description](https://docs.podman.io/en/latest/markdown/podman-systemd.unit.5.html)).
  Côté systemd : « systemd will execute these binaries very early at bootup and at
  configuration reload time — before unit files are loaded », et « Units written by
  generators are removed when the configuration is reloaded. That means the lifetime
  of the generated units is closely bound to the reload cycles of systemd itself »
  ([systemd.generator(7)](https://github.com/systemd/systemd/blob/main/man/systemd.generator.xml)).
- **Units transient, `systemctl enable` impossible.** « The services created by Podman
  are considered transient by systemd […] it is not possible to `systemctl enable`
  them. » Le générateur applique lui-même la section `[Install]` : « Currently, only
  the `Alias`, `WantedBy`, `RequiredBy`, and `UpheldBy` keys are supported »
  ([podman-systemd.unit(5), Enabling unit files](https://docs.podman.io/en/latest/markdown/podman-systemd.unit.5.html)).
  Concrètement, `enableServiceFile` dans
  [`cmd/quadlet/main.go`](https://github.com/containers/podman/blob/main/cmd/quadlet/main.go)
  pose des liens symboliques `<cible>.wants/`, `<cible>.requires/`, `<cible>.upholds/`
  dans le répertoire de sortie du générateur. Cela fonctionne pour n'importe quelle
  cible, y compris un target de projet maison.
- **Passe-plat systemd.** « All options and tables available in standard systemd unit
  files are supported. For example, options defined in the `[Service]` table and
  `[Install]` tables pass directly to systemd and are handled by it »
  ([podman-systemd.unit(5), Description](https://docs.podman.io/en/latest/markdown/podman-systemd.unit.5.html)).
  Toutes les directives `[Unit]` de la section 1 sont donc utilisables librement dans
  un fichier Quadlet. Depuis Podman 5.5, `translateUnitDependencies`
  ([`quadlet.go`](https://github.com/containers/podman/blob/main/pkg/systemd/quadlet/quadlet.go))
  traduit en plus les références à des fichiers Quadlet (`After=foo.container`,
  `PartOf=…`, quinze clés de dépendance) en noms de services générés ; la fonction est
  absente du tag v5.4.0, où il faut écrire `foo.service` à la main.
- **Validation officielle hors app** : le générateur accepte `--dryrun`, combinable
  avec `QUADLET_UNIT_DIRS=<dir>` pour valider des fichiers hors des chemins réels
  ([podman-systemd.unit(5), Debugging](https://docs.podman.io/en/latest/markdown/podman-systemd.unit.5.html)).
- **Dépendances implicites ajoutées par Quadlet.** `addDefaultDependencies`
  ([`pkg/systemd/quadlet/quadlet.go`](https://github.com/containers/podman/blob/main/pkg/systemd/quadlet/quadlet.go))
  préfixe chaque service de `Wants=` + `After=` sur `network-online.target`, remplacé
  en rootless par `podman-user-wait-network-online.service`. Désactivable par
  `DefaultDependencies=false` en section `[Quadlet]`, à ne pas confondre avec la clé
  systemd homonyme
  ([podman-systemd.unit(5), Implicit network dependencies](https://docs.podman.io/en/latest/markdown/podman-systemd.unit.5.html)).
- **daemon-reload ne stoppe rien par contrat documenté.** « Reload the systemd manager
  configuration. This will rerun all generators […], reload all unit files, and
  recreate the entire dependency tree »
  ([systemctl(1), daemon-reload](https://github.com/systemd/systemd/blob/main/man/systemctl.xml)).
  Au reload, « all configuration settings are flushed out and replaced with the new
  configuration […] however all runtime state is saved/restored », et une unit reste
  chargée tant qu'elle a « running processes associated with it »
  ([systemd.unit(5), Unit Garbage Collection](https://github.com/systemd/systemd/blob/main/man/systemd.unit.xml)) :
  les services en cours continuent donc de tourner. En revanche le sort exact d'un
  service actif dont le fichier Quadlet a été **supprimé** avant le reload, état de
  chargement « not-found » compris, n'est décrit nulle part : à valider
  expérimentalement avant d'en dépendre.
- **Boot rootless dans la VM.** Pour le manager user, `default.target` est « the main
  target of the user service manager, started by default when the service manager is
  invoked » ([systemd.special(7)](https://github.com/systemd/systemd/blob/main/man/systemd.special.xml)).
  Avec le linger posé par l'ignition de la machine, `[Install] WantedBy=default.target`
  suffit au démarrage au boot, validé sur machine réelle (dossier
  `podman-orchestration-dev-local.md` §F/§G au commit `da43c48`, ADR 0003).

## 1. Sémantique exacte des directives systemd utilisables pour grouper

Source : [systemd.unit(5)](https://github.com/systemd/systemd/blob/main/man/systemd.unit.xml),
sauf mention. Les dépendances d'exigence n'ordonnent jamais : « Note that requirement
dependencies do not influence the order in which services are started or stopped.
This has to be configured independently with the `After=` or `Before=` options. »

| Directive | Start | Stop | Panne du référencé |
| --- | --- | --- | --- |
| `Wants=` | démarre les listés avec soi | aucune propagation | « if the listed units fail to start […] this has no impact on the validity of the transaction as a whole, and this unit will still be started » |
| `Requires=` | comme Wants, mais l'échec de démarrage du requis fait échouer le dépendant **si** `After=` est aussi posé | « this unit will be stopped (or restarted) if one of the other units is explicitly stopped (or restarted) » | « some unit types may deactivate on their own […] which is not propagated to units having a Requires= dependency » ; c'est le rôle de BindsTo |
| `Requisite=` | « if the units listed here are not started already, they will not be started and the starting of this unit will fail immediately » | comme Requires | comme Requires |
| `BindsTo=` | comme Requires | comme Requires | s'arrête aussi quand le référencé « stops unexpectedly (which includes when it fails) » ; avec `After=`, « the behaviour of BindsTo= is even stronger » : l'unit ne peut être active que si le référencé l'est |
| `PartOf=` | **aucun effet au start** | « When systemd stops or restarts the units listed here, the action is propagated to this unit. Note that this is a one-way dependency » | aucun effet |
| `Upholds=` | « As long as this unit is up, all units listed in Upholds= are started whenever found to be inactive or failed » ; effet « continuous », relance permanente | aucune propagation d'arrêt | relance le membre tombé tant que le porteur est actif |
| `PropagatesStopTo=` | aucun | « Issuing a stop request on a unit will automatically also enqueue stop requests on all units that are linked to it » | aucun |
| `Conflicts=` | démarrer l'un arrête l'autre | idem | sans objet |

Compléments :

- `ConsistsOf=` est l'inverse implicite de `PartOf=`, « cannot be specified
  directly » : c'est lui qui fait qu'un `systemctl stop groupe.target` atteint les
  membres marqués `PartOf=groupe.target`.
- `Upholds=`/`UpheldBy=` et `PropagatesStopTo=`/`StopPropagatedFrom=` existent depuis
  systemd 249 ([NEWS, CHANGES WITH 249](https://github.com/systemd/systemd/blob/v249/NEWS)) ;
  la Fedora CoreOS des machines Podman est très au-delà. Pour Upholds :
  « The restart happens without delay, and usual per-unit rate-limit applies », et
  une unit qui atteint son start limit n'est plus retentée
  ([systemd.unit(5)](https://github.com/systemd/systemd/blob/main/man/systemd.unit.xml)).
- **L'auto-restart n'est pas un stop.** « When the death of the process is a result of
  systemd operation (e.g. service stop or restart), the service will not be
  restarted » et, réciproquement, un crash suivi d'un cycle `Restart=` n'est pas un
  « explicitly stopped » : il ne déclenche donc pas les propagations Requires/PartOf
  ([systemd.service(5), Restart=](https://github.com/systemd/systemd/blob/main/man/systemd.service.xml)).
  Seul BindsTo réagit à l'entrée inattendue en état inactif. Pendant un auto-restart
  en `RestartMode=normal`, le défaut, « the service restarts by going through a
  failed/inactive state », alors que `direct` saute ces états
  ([systemd.service(5), RestartMode=](https://github.com/systemd/systemd/blob/main/man/systemd.service.xml)) ;
  l'effet de ce passage par inactive sur des dépendants BindsTo n'est pas spécifié par
  la doc et reste à valider si on veut s'y appuyer.

## 2. Le fichier `.pod` : le seul geste de groupe natif Quadlet

Disponible depuis Podman 5.0. Dépendances générées, lues dans
[`pkg/systemd/quadlet/quadlet.go`](https://github.com/containers/podman/blob/main/pkg/systemd/quadlet/quadlet.go) :

- Un `.container` portant `Pod=proj.pod` reçoit `BindsTo=` + `After=` sur le service
  du pod (`handlePod`).
- Le service du pod reçoit `Wants=` + `Before=` sur chacun de ses conteneurs
  (`ConvertPod`, boucle sur `ContainersToStart`). La clé `StartWithPod=` (défaut
  `true`) contrôle l'inscription dans cette liste : « If `true`, container will be
  started/stopped/restarted alongside the pod »
  ([podman-systemd.unit(5), [Container]](https://docs.podman.io/en/latest/markdown/podman-systemd.unit.5.html)).
- Service pod généré : `Type=forking`, `PIDFile=%t/%N.pid`, `ExecStartPre=podman pod
  create --infra-conmon-pidfile=%t/%N.pid --replace …`, `ExecStart=podman pod start`,
  `ExecStop=podman pod stop --ignore --time=…`, `ExecStopPost=podman pod rm --ignore
  --force`, `Restart=on-failure` par défaut (`ConvertPod`). Le PID suivi est le
  conmon de l'infra container, via `--infra-conmon-pidfile`. Nuance de version : aux
  tags v5.4.0 à v5.6.0, ce `Restart=on-failure` est écrit inconditionnellement et
  écrase un `Restart=` posé par l'utilisateur ; Podman 6.0 l'a rendu conditionnel
  (bugfix [#28081](https://github.com/containers/podman/issues/28081), release notes
  6.0.0). Les units `.container` templatées ne reçoivent pas de `Wants=`/`Before=`
  depuis le pod (`handlePod` : « Do not add this for template units »).

Sémantique résultante :

- **Start du groupe** : `systemctl --user start proj-pod.service` crée le pod, démarre
  l'infra, puis `Wants=`/`Before=` démarrent tous les membres. Un seul
  `WantedBy=default.target` sur le pod suffit pour le boot.
- **Stop du groupe** : le stop explicite du service pod se propage à tous les membres
  par leur `BindsTo=` ; côté Podman, `pod stop` puis `pod rm` détruisent le pod.
- **Stop d'un membre** : rien ne remonte au pod, les autres membres continuent.
- **Panne d'un membre** : son service sort ; **aucun `Restart=` n'est posé par défaut
  sur les `.container`** (`ConvertContainer` n'en écrit pas, contrairement à
  `ConvertPod`), donc pas de relance sans clé explicite. Le pod reste debout.
- **Tous les membres arrêtés** : les pods Quadlet sont créés avec la politique de
  sortie `stop`, « The pod (including its infra container) is stopped when the last
  container exits » ([podman-pod-create(1), --exit-policy](https://docs.podman.io/en/latest/markdown/podman-pod-create.1.html)) ;
  « Note that with `ExitPolicy=stop` (the default for Quadlet pods), the pod exits
  cleanly (exit code 0) when all its containers stop, so `on-failure` will not
  trigger a restart in that case »
  ([podman-systemd.unit(5), [Pod]](https://docs.podman.io/en/latest/markdown/podman-systemd.unit.5.html)).
- **Panne de l'infra** : le PID suivi par le service pod est le conmon de l'infra ; sa
  mort fait échouer le service, `Restart=on-failure` le relance, et les membres
  `BindsTo=`+`After=` doivent suivre le cycle. L'enchaînement exact pendant
  l'auto-restart relève de la réserve BindsTo notée en section 1 : à valider.

Contreparties structurelles, qui changent la topologie par rapport à compose :

- Le pod partage des namespaces : `--share` « Defaults match Kubernetes default
  (ipc, net, uts) » ([podman-pod-create(1)](https://docs.podman.io/en/latest/markdown/podman-pod-create.1.html)).
  Les membres se joignent par `localhost`, pas par nom de service. Vu d'un réseau
  nommé, le DNS ne connaît que le pod : « Containers that share a pod network
  namespace are registered under the pod name »
  ([podman-network(1), DNS NOTES](https://docs.podman.io/en/latest/markdown/podman-network.1.html)).
- Les ports se publient au niveau du pod, jamais au conteneur : « You must not publish
  ports of containers in the pod individually, but only by the pod itself », et la
  liste est figée : « It cannot be modified once the pod is created »
  ([podman-pod-create(1), --publish](https://docs.podman.io/en/latest/markdown/podman-pod-create.1.html)).
  Ajouter un port exige de recréer le pod.
- Un conteneur appartient à un seul pod : pas de service partagé entre deux projets.

## 3. Le target systemd de projet : le groupement fidèle à la topologie compose

« Target units are used to group units and to set synchronization points for ordering
dependencies […] They merely group units, allowing a single target name to be used in
`Wants=` and `Requires=` settings »
([systemd.target(5)](https://github.com/systemd/systemd/blob/main/man/systemd.target.xml)).
Un target n'a aucun processus. Il complète automatiquement ses `Wants=`/`Requires=`
d'un `After=` : « Target units will automatically complement all configured
dependencies of type `Wants=` or `Requires=` with dependencies of type `After=`
unless `DefaultDependencies=no` is set in the specified units » (idem).

Pattern canonique pour un projet `proj` :

1. Un fichier `spin-proj.target` **ordinaire**, hors Quadlet, déposé dans
   `~/.config/systemd/user/` de la VM. Quadlet ne génère pas de `.target` : c'est le
   seul élément du montage qui échappe au générateur.
2. Chaque unit Quadlet du projet porte `[Install] WantedBy=spin-proj.target` et
   `[Unit] PartOf=spin-proj.target`. Le générateur pose les symlinks
   `spin-proj.target.wants/` (section 0), et `PartOf` donne la propagation
   stop/restart via `ConsistsOf` (section 1).

Sémantique résultante :

- **`systemctl --user start spin-proj.target`** démarre tous les membres WantedBy,
  ordonnés par le `After=` implicite du target : c'est le `up -d` de compose.
- **`stop spin-proj.target`** propage l'arrêt à tous les membres par
  `PartOf`/`ConsistsOf` : c'est le `down`, sans suppression du réseau, voir section 4.
- **`restart spin-proj.target`** redémarre les membres, `PartOf` propageant aussi le
  restart.
- **Panne d'un membre** : `Wants=` tolère l'échec, le target reste actif, les autres
  membres continuent. Le groupe ne tombe jamais avec un membre. Pour une relance
  insistante pilotée par le groupe, `UpheldBy=spin-proj.target` est accepté en
  `[Install]` Quadlet et donne l'effet continu d'`Upholds=` (sections 0 et 1).
- **Boot** : le target lui-même doit être tiré, soit par `WantedBy=default.target`
  dans son propre `[Install]` et un `systemctl --user enable`, soit démarré par l'app.
- **Deux gestes par unit, factorisables.** Quadlet supporte les drop-ins systemd, y
  compris par troncature aux tirets : pour `foo-bar-baz.container`, « the drop-in
  directories generated by truncating the name after the dash are searched as well
  (`foo-.container.d` and `foo-bar-.container.d`) », plus les drop-ins de type
  (`container.d/`)
  ([podman-systemd.unit(5), drop-ins](https://docs.podman.io/en/latest/markdown/podman-systemd.unit.5.html)).
  Un nommage `spin-proj-web.container` permet donc un unique
  `spin-proj-.container.d/10-group.conf` portant `PartOf=`/`WantedBy=` pour tout le
  projet. Les sous-répertoires des chemins de recherche sont par ailleurs parcourus
  récursivement (idem), ce qui autorise un répertoire par projet sans effet sur le
  lifecycle.

## 4. Le réseau nommé `.network` : connectivité, plus un demi-geste d'arrêt

- Un `.container` avec `Network=proj.network` reçoit `Requires=` + `After=` sur le
  service du réseau (`addNetworks` dans
  [`quadlet.go`](https://github.com/containers/podman/blob/main/pkg/systemd/quadlet/quadlet.go) ;
  man : « The generated systemd service contains a dependency on the service unit
  generated for that `.network` unit »).
- Le service `.network` est `Type=oneshot` + `RemainAfterExit=yes`, `ExecStart=podman
  network create --ignore` ; **le réseau n'est pas supprimé à l'arrêt du service**,
  sauf `NetworkDeleteOnStop=true` qui ajoute `ExecStopPost=podman network rm`
  (`ConvertNetwork`).
- Sémantique de groupe : démarrer un conteneur tire le réseau (`Requires`). Arrêter
  **explicitement** le service réseau propage l'arrêt à tous les conteneurs qui le
  requièrent, par la règle Requires de la section 1. En revanche démarrer le service
  réseau ne démarre aucun conteneur : c'est un geste `down` gratuit, jamais un `up`.
- DNS : sur un bridge défini par l'utilisateur, le plugin DNS « can perform container
  to container name resolution », bridge uniquement, désactivable par `DisableDNS=`
  ([options/disable-dns](https://github.com/containers/podman/blob/main/docs/source/markdown/options/disable-dns.md)).
  C'est ce qui préserve la résolution par nom de service à la façon compose, que le
  pod remplace par `localhost`.
- Même mécanique pour `Volume=xxx.volume` : `Requires=` + `After=` sur le service du
  volume (`handleStorageSource`), sans suppression à l'arrêt.

## 5. Ce qui ne groupe pas : `podman quadlet` et les pseudo-pistes

- La CLI `podman quadlet` (install/list/print/rm, Podman ≥ 5.6) groupe des fichiers en
  « application » à l'**installation** et à la suppression, mais n'offre aucun
  start/stop d'application : le lifecycle reste unit par unit côté systemd
  ([podman-quadlet(1)](https://docs.podman.io/en/latest/markdown/podman-quadlet.1.html)).
  De toute façon indisponible à distance depuis macOS (dossier supprimé, §B.4).
- `Wants=` seul, sans target ni pod, ne donne ni stop groupé ni relance : c'est une
  courtoisie de démarrage.
- Les units templatées Quadlet (`foo@.container`, Podman ≥ 5.0) génèrent des services
  templatés systemd ([podman-systemd.unit(5)](https://docs.podman.io/en/latest/markdown/podman-systemd.unit.5.html)) :
  utile pour instancier N services d'un même modèle, orthogonal au groupement.

## 6. Implications pour un geste de groupement de projet (synthèse pour #25)

1. **Deux gestes complets existent, aucun n'est le geste compose à l'identique.**
   Le `.pod` est le seul groupement natif Quadlet en un fichier : `start`/`stop` du
   service pod font `up`/`down` de tout le projet, boot compris. Mais il change la
   topologie : namespace réseau partagé, membres joints par `localhost`, ports publiés
   au niveau du pod et immuables sans recréation. Le target de projet reproduit
   fidèlement la topologie compose, réseau nommé avec DNS par nom, ports par
   conteneur, au prix d'un fichier `.target` ordinaire hors Quadlet dans
   `~/.config/systemd/user/` de la VM et de deux directives par unit, factorisables en
   un seul drop-in par projet grâce à la recherche par préfixe tronqué.
2. **La panne d'un membre ne fait jamais tomber le groupe**, dans aucun des deux
   mécanismes : `Wants=` tolère l'échec, `PartOf=` ne propage que stop/restart
   explicites, et l'auto-restart `Restart=` ne compte pas comme stop. La relance d'un
   membre tombé est soit son propre `Restart=`, absent par défaut sur les
   `.container`, soit `UpheldBy=` vers le groupe pour une relance continue.
3. **Le réseau nommé donne un `down` implicite** : arrêter le service `.network`
   arrête tous les conteneurs qui le requièrent. Utile en secours, insuffisant comme
   geste principal faute de `up`.
4. **Tout passe par le cycle générateur** : écriture des fichiers puis
   `daemon-reload`, units transient dont l'`[Install]` est émulé par symlinks du
   générateur, limité à `Alias`/`WantedBy`/`RequiredBy`/`UpheldBy`. Deux points
   restent non documentés en amont et à valider sur machine : le sort d'un service en
   cours quand son fichier est supprimé avant `daemon-reload`, et le comportement des
   membres `BindsTo` pendant la fenêtre d'auto-restart d'un pod.
5. **Compatibilité plancher** : tout ce qui précède vaut pour la machine locale en
   Podman 6, et les dépendances générées, BindsTo/After, Wants/Before,
   Requires/After, sont identiques du tag v5.4.0 à main. Pour les serveurs au
   plancher 5.4 (ADR 0004), `.pod`, drop-ins et units templatées existent depuis
   5.0, avec trois réserves : la traduction des références `.container` dans les
   clés `[Unit]` n'apparaît qu'en 5.5, le `Restart=on-failure` des `.pod` est forcé
   jusqu'à 5.6 inclus, et la version d'introduction de `NetworkDeleteOnStop=` n'a
   pas été vérifiée ici.
