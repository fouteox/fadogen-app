# Spin

Application desktop qui fait tourner des projets web en local, dans deux modes interchangeables, et qui provisionne et pilote des serveurs distants.

## Language

### Modes locaux

**Mode natif** :
Mode local où tous les services (proxy, PHP, bases, caches, Mailpit) tournent directement sur la machine de l'utilisateur.
_Avoid_ : mode classique, mode binaire

**Mode conteneur** :
Mode local, choisi délibérément par le développeur, où tous les services gérés par Spin tournent dans des conteneurs Podman, à la seule exception du Proxy local ; l'outillage de développement (runtimes JS, dev servers, éditeur) reste natif dans les deux modes.
_Avoid_ : mode Docker, mode Podman, mode compose, mode hybride

**Proxy local** :
L'unique reverse proxy Caddy de la machine de l'utilisateur, natif, commun aux deux modes locaux.
_Avoid_ : Traefik, proxy conteneur, proxy de dev

**Moteur** :
Podman, seul moteur de conteneurs pris en charge, en local comme sur les serveurs.
_Avoid_ : Docker, runtime, daemon

**Machine** :
La machine virtuelle Podman par défaut de l'utilisateur sur macOS, que Spin crée si elle manque et réconcilie sinon, sans jamais en créer une seconde.
_Avoid_ : VM Docker, machine dédiée, machine Spin

### Conteneurs

**Unit** :
Fichier Quadlet généré par Spin qui décrit un conteneur, un pod, un réseau ou un volume et que systemd exécute, en local dans la Machine comme sur un serveur.
_Avoid_ : service compose, stack, spec de conteneur

**Projet allumé** :
En mode conteneur, projet dont le pod doit tourner ; l'état, choisi par interrupteur, survit à la fermeture de l'app et au reboot de la Machine.
_Avoid_ : projet ouvert, projet actif, projet démarré
