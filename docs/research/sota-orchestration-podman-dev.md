# SOTA de l'orchestration Podman pour le dev local

Recherche pour l'issue #36, nourrit l'arbitrage #25. Sources primaires consultées le
2026-08-25 : docs.podman.io (man pages, branche main ~6.x), `RELEASE_NOTES.md` du dépôt
`podman-container-tools/podman` (ex `containers/podman`, déplacé dans une organisation
GitHub détenue par la CNCF au passage à Podman 6.0, import Go `go.podman.io/podman/v6`),
issues amont où les mainteneurs prennent position, dépôts `containers/podman-compose`,
`containers/podlet`, `containers/podman-py`, `podman-desktop/*`, blog d'Alexander
Larsson (auteur de Quadlet), blog Red Hat signé Matthew Heon (mainteneur principal de
Podman). Contexte cible : services de projets web en rootless dans la machine Podman
par défaut sur macOS, pilotés par l'app Spin et non par un humain (ADR 0001, 0003).

## 1. Quadlet : la voie recommandée par l'amont, pour les services sous systemd

**Position officielle.** La recommandation existe noir sur blanc, mais elle est
scopée « sous systemd » : la man page de l'ancien mécanisme dit « DEPRECATED: Note:
podman generate systemd is deprecated. We recommend using Quadlet files when running
Podman containers or pods under systemd »
([podman-generate-systemd(1)](https://docs.podman.io/en/latest/markdown/podman-generate-systemd.1.html)).
La man page de la CLI cadre l'usage : « Podman Quadlets allow users to manage
containers, pods, volumes, networks, and images declaratively using systemd unit
files. This simplifies container management on Linux systems without requiring full
orchestration tools like Kubernetes »
([podman-quadlet(1)](https://docs.podman.io/en/latest/markdown/podman-quadlet.1.html)).

**Services long-vivants vs dev itératif.** L'annonce d'origine par l'auteur de
Quadlet trace la ligne : « Kubernetes and its likes is an excellent way to run
containers in the cloud. And for development and testing, manually running podman is
very useful […] But sometimes you really want to run a system service using a
container. […] The container should automatically start at boot, restart on errors,
etc. » ([Larsson, 2021](https://blogs.gnome.org/alexl/2021/10/12/quadlet-an-easier-way-to-run-system-containers/)).
Le « dev » que Larsson renvoie vers la CLI est le dev interactif au terminal, pas des
services d'infrastructure gérés par une app. Côté écosystème récent, Podman Desktop
positionne au contraire Quadlet explicitement pour le petit périmètre, dev compris :
« for smaller-scale use cases such as on a single-node server or during development,
Kubernetes can be overkill »
([blog Podman Desktop, 2025](https://podman-desktop.io/blog/podman-quadlet)). Aucune
source amont ne présente Quadlet comme inadapté au dev ; c'est le geste de boucle
courte (run/rm à la main) qu'elles laissent à la CLI.

**CLI `podman quadlet` (≥ 5.6) et sa trajectoire.** Chronologie tirée des
[release notes](https://github.com/podman-container-tools/podman/blob/main/RELEASE_NOTES.md) :

- 5.6.0 : `podman quadlet install`/`list`/`print`/`rm`, avec la réserve « These
  commands are presently not available with the remote Podman client - we expect
  support for this to arrive in a future release ».
- 5.7.0 : premier endpoint REST `GET /libpod/quadlets/json` ; ajout de
  `install --replace` et de l'alias `print`→`cat`.
- 5.8.0 : API complète (`GET /libpod/quadlets/{name}/file`, `…/exists`,
  `POST /libpod/quadlets`, `DELETE /libpod/quadlets`, `DELETE /libpod/quadlets/{name}`)
  et install multi-fichiers (délimiteur `---` + `# FileName=`).
- 6.0.0 : refonte du rangement (sous-répertoires au lieu du fichier `.app` traqueur) ;
  correctif de la CVE-2026-19730 sur `install --replace` (troncature manquante).
- 6.1.0 : correctifs sur templates non instanciés, fichiers non-quadlet, une race
  du générateur produisant des units corrompues (#29004), et les erreurs du
  générateur enfin visibles sur STDERR.

Sur le remote, un mainteneur confirme que c'est acquis : « there are remote API for
these commands added so it work with podman-remote which all goes through some common
interfaces, splitting that out makes logic wise no sense » (Luap99,
[#28094](https://github.com/podman-container-tools/podman/issues/28094), prise de
position, refus de sortir la CLI de Podman). La CLI reste une gestion de **fichiers**
: aucun verbe de lifecycle (`start`/`stop` restent `systemctl`), et le geste de
groupement de projet n'existe pas ; la RFE « Add project parameter for podman quadlet
commands » ([#26941](https://github.com/podman-container-tools/podman/issues/26941))
est ouverte, accueillie par un contributeur (« Thanks for creating the issue, I will
look into this »), sans implémentation. La cadence de correctifs 5.6→6.1 signale un
sous-système jeune mais activement investi.

**En contexte machine macOS distante.** Le générateur tourne dans la VM ; ce que
Spin fait déjà (fichiers déposés par `podman machine ssh`, ADR 0003) et ce que fait
`podman quadlet install` en remote sont deux canaux vers le même état. Rien côté
amont ne documente de limite Quadlet propre à la machine, la contrainte est
l'ergonomie : c'est précisément le trou que l'extension Podman Desktop comble (« The
blog notes that managing Quadlets directly on non-Linux platforms is challenging due
to virtualization », [blog Podman Desktop](https://podman-desktop.io/blog/podman-quadlet)).

## 2. Compose : chemin de compatibilité assumé, jamais interne

**`podman compose` n'est pas un moteur.** « podman compose is a thin wrapper around
an external compose provider such as docker-compose or podman-compose. […] The
default compose providers are docker-compose and podman-compose. If installed,
docker-compose takes precedence since it is the original implementation of the
Compose specification » ; le wrapper émet par défaut un avertissement qu'il exécute
une commande externe
([podman-compose(1)](https://docs.podman.io/en/latest/markdown/podman-compose.1.html)).
Position d'un mainteneur principal : « Neither project is affiliated with Podman
(Podman Compose is a community project, not directly maintained by the Podman team) »,
et le choix entre les deux est un « it depends » (Matthew Heon,
[blog Red Hat](https://www.redhat.com/en/blog/podman-compose-docker-compose)).

**Provider `docker compose` sur socket Podman, cas macOS.** Le chemin est
officiellement outillé : `podman machine start` forwarde le socket API dans l'hôte et
imprime « Docker API clients default to this address. You do not need to set
DOCKER_HOST » quand le helper est installé, sinon la commande `export DOCKER_HOST=…`
à copier ([`pkg/machine/machine_common.go`](https://github.com/podman-container-tools/podman/blob/main/pkg/machine/machine_common.go)).
Compose voit alors la machine comme un moteur Docker distant : tout passe par l'API
de compatibilité, un build streame son contexte à travers elle, et les bind mounts ne
peuvent viser que les chemins partagés en virtiofs (propriété de la machine, commune
à toutes les voies). C'est le montage de Podman Desktop, dont l'onboarding Compose
installe le binaire de référence (« The Compose reference implementation is in your
PATH », [docs Podman Desktop](https://podman-desktop.io/docs/compose/setting-up-compose)),
podman-compose n'étant proposé qu'en alternative.

**`podman-compose` (le projet Python).** Vivant mais communautaire : v1.6.0 le
2026-06-03, dernier push 2026-08-11, 332 issues ouvertes
([containers/podman-compose](https://github.com/containers/podman-compose)). Il
exécute la CLI podman directement, sans socket. L'amont Podman ne le maintient pas et
ne le recommande pas au-delà du « it depends » ci-dessus.

Bilan compose pour un outil comme Spin : le SOTA compose « sur Podman » consiste à
dépendre d'un binaire tiers (docker-compose ou podman-compose) que l'amont considère
comme extérieur au projet. C'est le motif du rejet acté en ADR 0001, et rien dans les
sources 2025-2026 ne l'infirme.

## 3. `podman kube play` : le geste de groupe natif, sémantique en sous-ensemble

Ce que l'amont en dit comme workflow : c'est le pont Kubernetes de Podman, historique
(« développer localement ce qu'on déploiera dans un cluster ») et l'orientation que
Heon mentionnait déjà dans le billet compose ci-dessus (`generate kube`/`play kube`
comme direction d'orchestration de Podman). Le type Quadlet `.kube` le raccorde à
systemd.

Faits de maturité et limites, tous de
[podman-kube-play(1)](https://docs.podman.io/en/latest/markdown/podman-kube-play.1.html) :

- Kinds supportés : Pod, Deployment, PersistentVolumeClaim, ConfigMap, Secret,
  DaemonSet, Job. Cinq types de volumes seulement (`hostPath`, `emptyDir`,
  `configMap`, `persistentVolumeClaim`, `image`).
- Sur client remote, donc depuis macOS vers la machine : le cœur fonctionne (le YAML
  est streamé), mais `--build` (« not available for remote clients, including Mac and
  Windows […] yet »), `--configmap`, `--cert-dir`, `--context-dir`,
  `--seccomp-profile-root` sont indisponibles.
- Politique de redémarrage par défaut `always`, à surcharger dans le spec.
- Topologie pod obligatoire : mêmes contreparties que le `.pod` Quadlet documentées
  dans `docs/research/quadlet-groupement.md` §2 (branche `research/quadlet-groupement`,
  issue #28) : joignabilité par `localhost`, ports
  publiés au niveau du pod et figés à la création, un conteneur ne vit que dans un
  seul pod).

Le rythme amont reste soutenu (5.7.0 : multi-fichiers, `--no-pod-prefix` ; correctifs
en 5.8.x et 6.1.0), mais c'est une sémantique en sous-ensemble de Kubernetes, pas un
langage de services à la compose.

## 4. CLI directe et API Libpod : ce sur quoi les outils comparables sont bâtis

L'amont ne publie pas de doctrine « pour orchestrer programmatiquement, utilisez X ».
Ce qu'il publie, ce sont ses clients : les bindings Go (`pkg/bindings`, ce que
`podman-remote` utilise lui-même), la [référence REST](https://docs.podman.io/en/latest/_static/api.html)
et [podman-py](https://github.com/containers/podman-py) (actif, push 2026-08-24). Les
faits d'usage par les outils comparables :

- **Podman Desktop** parle à la machine par l'API : client libpod dédié dans le code
  (`packages/api/src/libpod/libpod.ts`, `packages/main/src/plugin/dockerode/libpod-dockerode.ts`
  du dépôt [podman-desktop](https://github.com/podman-desktop/podman-desktop)),
  au-dessus du socket forwardé.
- **cockpit-podman** est bâti sur l'API REST, revendiqué par son mainteneur dans la
  discussion qui a obtenu les endpoints quadlet : « Cockpit-podman uses the REST API
  so it would have to be a new endpoint there » (jelly,
  [#27119](https://github.com/podman-container-tools/podman/issues/27119)) ; Luap99 y
  répond que c'est bien le plan, exécuté en 5.7/5.8.
- Aucun outil de dev notable trouvé qui pilote de la CLI scriptée à demeure : la CLI
  directe reste le geste humain, l'API le geste programme.

Depuis 5.8, l'API couvre aussi l'installation et le retrait de Quadlets, ce qui
réduit l'écart historique entre voie API et voie Quadlet : le même transport HTTP
peut livrer les fichiers et le reste. Les endpoints sont jeunes (une CVE sur
`--replace` corrigée en 6.0, correctifs comportementaux en 6.1) et, hors Go et
Python, sans client officiel ; le lifecycle systemd (`systemctl start/stop`) reste de
toute façon hors API Podman.

## 5. Autres outils vivants relevés dans les sources primaires

- **Extension Podman Quadlet de Podman Desktop**
  ([podman-desktop/extension-podman-quadlet](https://github.com/podman-desktop/extension-podman-quadlet),
  push 2026-08-25) : liste, édite, démarre, arrête des Quadlets dans les machines,
  logs via journalctl, génération depuis un conteneur existant via Podlet. C'est
  l'outillage graphique amont du couple machine + Quadlet, exactement la topologie de
  Spin.
- **Podlet** ([containers/podlet](https://github.com/containers/podlet), push
  2026-07-14) : « Generate Podman Quadlet files from a Podman command, compose file,
  or existing object ». Noter le sens de la passerelle : l'org containers outille
  compose→Quadlet, pas l'inverse.
- **cockpit-podman** (push 2026-08-24) : admin de conteneurs sur API REST, désormais
  consommateur des endpoints quadlet.

## 6. Implications pour l'arbitrage #25

Ce que les faits établissent, sans forcer la conclusion :

1. **Il n'existe pas de « voie dev » unique bénie par l'amont.** L'amont recommande
   Quadlet pour tout ce qui vit sous systemd, assume compose comme compatibilité
   déléguée à des binaires externes, et maintient kube play comme pont Kubernetes.
   Le choix dépend donc du modèle de l'outil, pas d'une doctrine amont.
2. **Pour des services long-vivants gérés par une app, le faisceau amont pointe vers
   Quadlet.** Les services du mode conteneur de Spin (MariaDB, Redis, Mailpit…) sont
   des « system services » au sens de Larsson : boot, restart, logs journald. C'est
   le cas d'usage nominal de Quadlet, celui où l'investissement amont se concentre
   (CLI 5.6→6.1, API 5.7/5.8, extension Podman Desktop, Podlet), et la voie 1 de #25
   est la seule qui garde dev et prod sur le même format et le même lifecycle.
3. **La voie 2 (CLI Libpod scriptée) n'a pas de précédent SOTA.** Les outils
   comparables qui n'utilisent pas Quadlet passent par l'API, pas par de l'argv sur
   SSH ; et le coût structurel (second émetteur, superviseur de substitution,
   divergence dev/prod) reste entier.
4. **La voie 3 (API Libpod) est le transport des outils comparables et couvre
   désormais Quadlet aussi.** L'objection « endpoints quadlet sans client rodé »
   s'est partiellement érodée depuis 5.8, mais depuis Rust le transport SSH+HTTP
   reste à construire soi-même, et systemctl reste hors API : l'API complète Quadlet,
   elle ne le remplace pas.
5. **Le geste de groupement manque partout sauf dans compose et kube.** L'amont le
   sait (#26941 ouvert, sans implémentation) ; en Quadlet pur, le groupement projet
   reste l'assemblage target/PartOf documenté dans `quadlet-groupement.md`. Adopter
   kube play pour l'obtenir impose la topologie pod (localhost, ports figés au
   niveau du pod), un vrai changement de modèle par rapport aux services nommés.

Lecture honnête du SOTA pour un outil comme Spin : émetteur unique Quadlet comme
format et lifecycle (voie 1), le canal de livraison restant un choix d'implémentation
entre `podman machine ssh` (déjà livré, ADR 0003), `podman quadlet install` remote et
les endpoints REST, trois canaux amont vers le même état systemd ; et si un jour un
transport programmatique riche devient nécessaire, c'est l'API Libpod, pas une CLI
scriptée, qui a valeur de précédent.
