# Fadogen

Application desktop qui fait tourner des projets web en local, chacun dans l'un de deux modes cumulables sur la même machine, et qui provisionne et pilote des serveurs distants.

## Language

### Modes locaux

**Mode natif** :
Mode d'un projet dont PHP, base et cache tournent directement sur la machine de l'utilisateur, servis par les instances natives partagées.
_Avoid_ : mode classique, mode binaire, mode global

**Serveur Octane natif** :
Le FrankenPHP de Fadogen qui sert un projet en mode natif dont Octane est activé, lancé par `octane:start` et surveillé par l'app, sur deux ports de la boucle locale que le projet garde à vie ; le Proxy local le joint à la place du PHP-FPM. Un projet n'a jamais qu'un serveur, celui de son pod ou celui-ci.
_Avoid_ : FrankenPHP d'Octane, binaire téléchargé par Octane, worker

**Mode conteneur** :
Mode d'un projet, choisi délibérément par le développeur, dont PHP, base et cache tournent dans son pod ; les services partagés et l'outillage de développement restent natifs. Le pod épingle des versions et n'isole pas le code du projet de l'hôte.
_Avoid_ : mode Docker, mode Podman, mode compose, mode hybride, mode global

**Bascule de mode** :
Geste qui fait passer un projet d'un mode local à l'autre, avec la copie de ses données.
_Avoid_ : switch, migration, bascule globale

**Proxy local** :
L'unique reverse proxy Caddy de la machine de l'utilisateur, natif, commun à tous les projets quel que soit leur mode.
_Avoid_ : Traefik, proxy conteneur, proxy de dev

**Service partagé** :
Service natif commun à tous les projets quel que soit leur mode, Mailpit, Reverb, Typesense ou Garage, qu'un pod joint par la passerelle hôte. Typesense et Garage deviennent membres du pod là où la plateforme n'en sert aucun binaire natif, et le membre PHP les joint alors par le loopback du pod.
_Avoid_ : singleton, service global

**Moteur** :
Podman, seul moteur de conteneurs pris en charge, en local comme sur les serveurs.
_Avoid_ : Docker, runtime, daemon

**Machine** :
La machine virtuelle Podman par défaut de l'utilisateur sur macOS, que Fadogen crée si elle manque et réconcilie sinon, sans jamais en créer une seconde.
_Avoid_ : VM Docker, machine dédiée, machine Fadogen

### Conteneurs

**Unit** :
Fichier Quadlet généré par Fadogen qui décrit un conteneur, un pod, un réseau ou un volume et que systemd exécute, en local comme sur un serveur : dans la Machine sous macOS, sur l'hôte sous Linux.
_Avoid_ : service compose, stack, spec de conteneur

**Projet allumé** :
Projet en mode conteneur dont le pod doit tourner ; l'état, choisi par interrupteur, survit à la fermeture de l'app et au reboot de la Machine, ou de l'hôte sous Linux.
_Avoid_ : projet ouvert, projet actif, projet démarré

**Instance native d'un projet** :
Le service installé du moteur que nomme le `.env` d'un projet et qui écoute sur le port que ce `.env` nomme. Elle donne le major, et pour le cache le moteur, que porte le membre du pod ; un projet peut n'en avoir aucune, le natif n'étant jamais supposé installé.
_Avoid_ : service du projet, base du projet, instance liée

**Naissance d'un projet** :
Le geste qui dépose les Units d'un projet créé en mode conteneur, allumé d'emblée. C'est le seul geste qui porte le moteur de cache choisi au formulaire, que la copie déposée fixe ensuite.
_Avoid_ : premier démarrage, initialisation, bootstrap

**Copie des données** :
Le transport logique qui fait suivre à un projet les données de ses membres à sa bascule, par dump et rechargement, jamais par partage ni par copie de fichiers. Elle tourne dans le membre, joint l'autre côté par la passerelle hôte, sauvegarde la cible avant de la vider, et ne lit jamais que la source.
_Avoid_ : migration, synchronisation, réplication, import

**Plan de retour au natif** :
Ce qu'il manque à la machine pour qu'un projet quitte son pod, calculé depuis les métadonnées de l'OS courant : les majors à installer et sur quel port, les clés du `.env` qui suivent, et ce que le projet laisse derrière lui. L'utilisateur le valide, et rien ne s'installe ni ne s'écrit sans cette validation.
_Avoid_ : prérequis, migration, assistant

**Passerelle hôte** :
Adresse fixe propre à chaque OS, par laquelle un pod joint les services liés au loopback de la machine de l'utilisateur.
_Avoid_ : host gateway, IP de l'hôte

### Poste de développement

**Intégration shell** :
Ce que Fadogen configure dans l'environnement de l'utilisateur, ses fichiers de démarrage de shell ou son `Path` Windows, pour que ses terminaux trouvent en premier le `php` et le `composer` de Fadogen. Sous Unix, elle configure le shell de login, puis fish et nushell dès qu'ils sont installés, puisqu'un terminal peut les lancer directement.
_Avoid_ : intégration PATH, shims, setup shell

**Shell couvert** :
Shell dont Fadogen connaît les fichiers de démarrage, et dans lequel il sait donc écrire l'intégration shell. fish et nushell sont intégrés dès qu'ils sont installés, bash, zsh et la famille sh seulement comme shell de login.
_Avoid_ : shell supporté, shell compatible

### Déploiement

**Site déployé** :
Cible applicative partagée dans le blob d’équipe, identifiée par un UUID permanent et liée à un serveur et à un environnement de déploiement. Son projet local d’origine est une référence ; les autres appareils n’ont pas besoin de ce checkout pour la piloter. Le retrait conserve une trace de cette identité ; une nouvelle liaison reçoit un autre UUID.
_Avoid_ : projet distant, checkout serveur

**Couleur** :
L'une des deux instances (blue, green) de l'applicatif d'un site déployé sur un serveur ; la couleur active est celle qui reçoit le trafic et revient au boot, l'autre attend le prochain déploiement ou un rollback.
_Avoid_ : slot, instance A/B, staging

**Service stateful** :
Service d'un site déployé (base, cache) au cycle de vie indépendant des déploiements : démarré une fois, jamais redémarré par une release.
_Avoid_ : accessory, service annexe, sidecar

**Caddy de prod** :
L'unique reverse proxy d'un serveur provisionné, Unit rootless socket-activée sous `deploy`, garanti au provisioning ; il termine le TLS des sites exposés et juge la couleur active de tous les sites.
_Avoid_ : proxy serveur, proxy distant, Traefik, nginx

**Site exposé** :
Site déployé servi en direct, son domaine pointant sur l'IP du serveur ; son TLS est émis par ACME sur le Caddy de prod.
_Avoid_ : site public, site direct

**Site tunnelé** :
Site déployé servi à travers le tunnel Cloudflare du serveur, TLS terminé au edge ; vhost HTTP simple du Caddy de prod, aucun ACME côté serveur.
_Avoid_ : site proxifié, site Cloudflare

**Secret de site** :
Valeur sensible d'un site déployé, portée sur le serveur par un secret Podman nommé et monté en fichier sous `/run/secrets` ; Fadogen est seul à le créer sur le serveur et en garde une copie, la valeur venant de lui ou de l'utilisateur selon qu'elle sert un service qu'il fait tourner ou un tiers ; la CI n'en voit jamais aucun.
_Avoid_ : variable d'environnement, `.env` de prod, secret applicatif

**Environnement de déploiement** :
Cible nommée d'un site déployé, production ou preview ; c'est un concept Fadogen, jamais un environment GitHub. La production porte son propre jeu complet de secrets de site. Un environnement de preview n'en reçoit aucun : il sert chaque pull request portant le label `fadogen-preview` sur `pr-<numéro>.<domaine>`, depuis une plage de ports hôte qui lui appartient, sur un serveur exposé seulement, selon l'ADR 0031.
_Avoid_ : environnement GitHub, stage, target

**Clé de déploiement** :
Clé SSH dédiée à un triplet projet-serveur-environnement, déposée dans les secrets du dépôt du projet et bornée par `restrict,command=` au seul verbe de déploiement, jamais à ce qu'elle déploie ; sa confiance est celle des collaborateurs en écriture sur le dépôt, des écrivains du package GHCR et de tout porteur non humain pouvant écrire une entrée déployable. Distincte de la clé `deploy` de l'app.
_Avoid_ : clé CI, clé managée, deploy key
