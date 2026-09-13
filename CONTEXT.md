# Fadogen

Application desktop qui fait tourner des projets web en local, dans deux modes interchangeables, et qui provisionne et pilote des serveurs distants.

## Language

### Modes locaux

**Mode natif** :
Mode local où tous les services (proxy, PHP, bases, caches, Mailpit) tournent directement sur la machine de l'utilisateur.
_Avoid_ : mode classique, mode binaire

**Mode conteneur** :
Mode local, choisi délibérément par le développeur, où tous les services gérés par Fadogen tournent dans des conteneurs Podman, à la seule exception du Proxy local ; l'outillage de développement (runtimes JS, dev servers, éditeur) reste natif dans les deux modes.
_Avoid_ : mode Docker, mode Podman, mode compose, mode hybride

**Proxy local** :
L'unique reverse proxy Caddy de la machine de l'utilisateur, natif, commun aux deux modes locaux.
_Avoid_ : Traefik, proxy conteneur, proxy de dev

**Moteur** :
Podman, seul moteur de conteneurs pris en charge, en local comme sur les serveurs.
_Avoid_ : Docker, runtime, daemon

**Machine** :
La machine virtuelle Podman par défaut de l'utilisateur sur macOS, que Fadogen crée si elle manque et réconcilie sinon, sans jamais en créer une seconde.
_Avoid_ : VM Docker, machine dédiée, machine Fadogen

### Conteneurs

**Unit** :
Fichier Quadlet généré par Fadogen qui décrit un conteneur, un pod, un réseau ou un volume et que systemd exécute, en local dans la Machine comme sur un serveur.
_Avoid_ : service compose, stack, spec de conteneur

**Projet allumé** :
En mode conteneur, projet dont le pod doit tourner ; l'état, choisi par interrupteur, survit à la fermeture de l'app et au reboot de la Machine.
_Avoid_ : projet ouvert, projet actif, projet démarré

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
Cible nommée d'un site déployé, production ou preview, portant son propre jeu complet de secrets de site ; c'est un concept Fadogen, jamais un environment GitHub.
_Avoid_ : environnement GitHub, stage, target

**Clé de déploiement** :
Clé SSH dédiée à un triplet projet-serveur-environnement, déposée dans les secrets du dépôt du projet et bornée par `restrict,command=` au seul verbe de déploiement, jamais à ce qu'elle déploie ; sa confiance est celle des collaborateurs en écriture sur le dépôt, des écrivains du package GHCR et de tout porteur non humain pouvant écrire une entrée déployable. Distincte de la clé `deploy` de l'app.
_Avoid_ : clé CI, clé managée, deploy key
