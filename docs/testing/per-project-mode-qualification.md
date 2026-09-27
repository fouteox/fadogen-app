# Qualification live du mode par projet, 2026-09-17

Trois tranches qualifiées ensemble sur `feat/141-native-switch-plan` : #137, le mode par projet ; #140, le lien au natif et les images par major ; #141, le plan de retour au natif. Les deux premières étaient dans `main` sans avoir jamais tourné en réel.

## Banc

- macOS 27.0, build 26A428, Apple silicon.
- Podman 6.0.2, Machine `podman-machine-default` en libkrun, 7 CPU.
- Base de développement vide au départ : `make reset` du 2026-09-16, aucun projet, aucun moteur, PHP 8.4 seul installé.
- Un pod orphelin du reset, `fadogen-footeox`, tournait encore avec ses volumes à l'ancien nommage sans major. Ses copies de référence côté hôte ayant disparu, le sweep d'orphelins ne pouvait plus le voir. Supprimé à la main avant le banc.

Moteurs natifs installés pour le banc : MariaDB 12.3.3 sur 3306, Redis 8.10.1 sur 6379.

Deux projets Laravel : `qualif-natif` en mode natif, MariaDB et Redis ; `qualif-pod` en mode conteneur, créé avec Valkey comme backend de file d'attente. Ce dernier étant né sur SQLite par inadvertance, son `.env` a été passé à MariaDB puis le pod redéposé par son interrupteur, ce qui vaut banc du redépôt sur changement de `.env`.

## #137, les deux modes côte à côte

Les deux projets répondent en HTTPS en même temps, 200 chacun, et l'unique Caddy natif rend chacun selon son mode :

| Projet         | Mode      | Rendu                           |
| -------------- | --------- | ------------------------------- |
| `qualif-natif` | natif     | `php_fastcgi 127.0.0.1:9084`    |
| `qualif-pod`   | conteneur | `reverse_proxy 127.0.0.1:20000` |

Aucun service natif ne s'est arrêté pour un mode, et le port publié du pod suit l'ADR 0014.

## #140, le major du membre

Le membre base du pod porte `docker.io/library/mariadb:12.3.3`, le major de l'instance native écoutant sur le `DB_PORT` du projet, et son volume s'appelle `fadogen-qualif-pod-1532279b-mariadb12-data` : le major est dans le nom, comme la tranche le demande.

À la naissance, le membre cache portait `valkey:9.1.2` et son volume `...-valkey9-data`, alors que le seul cache natif est un Redis : le choix du formulaire a bien primé pour ce geste, ce que l'amendement du 2026-09-17 à l'ADR 0025 promet.

## #141, le plan de retour au natif

Les trois cas de l'issue ont été parcourus sur `qualif-pod`.

**Rien à faire.** MariaDB 12 sur 3306 et Redis 8 sur 6379, soit exactement ce que dit le `.env` : aucune fenêtre ne s'est ouverte, la bascule est partie seule, le `.env` est resté intact. Le pod est éteint avec son fichier `.pod` déposé sans section `[Install]`, ses trois volumes et ses quatre copies de référence conservés.

**Installer.** MariaDB désinstallé, le projet remis en conteneur puis rebasculé : la fenêtre a annoncé « MariaDB 12, sur le port 3306 » sous « À installer », sans section d'écriture puisque le port du `.env` était libre. Après validation, MariaDB 12.3.3 écoute sur 3306 et le `.env` n'a pas bougé.

**Déplacer le port.** Le projet remis en conteneur, le port de MariaDB 12 déplacé de 3306 à 3307, puis rebasculé : le plan n'a proposé aucune installation, une seule écriture, et après validation le `.env` porte `DB_PORT=3307`. Rien d'autre n'a bougé, ni `DB_HOST`, ni `DB_DATABASE`, ni `DB_USERNAME`, ni `DB_PASSWORD`, ni le `REDIS_PORT` que le cache ne demandait pas. Aucune clé n'a été créée : ni `DB_URL` ni `DATABASE_URL` n'apparaissent dans un `.env` qui ne les avait pas.

Dans les trois cas, le projet finit natif, son pod éteint sans `[Install]`, ses volumes et ses copies conservés, et les deux projets répondent toujours en HTTPS.

## Constat remonté

Le membre cache est passé de `valkey:9.1.2` à `redis:8.10.1` au premier redépôt, laissant le volume `...-valkey9-data` orphelin. Conforme au code et à l'ADR de ce jour-là, dont l'ordre plaçait l'instance native devant la copie déposée hors du geste de naissance, le choix de naissance ne survivant donc à aucun redépôt sur une machine qui fait tourner un Redis natif sur ce port. Consigné en #165, dont la décision a inversé les deux rangs : le membre déjà déposé passe devant l'instance native, qui ne décide plus que pour un projet sans dépôt.

## Limites

- Un seul OS. Les cas que les métadonnées absentes déclenchent, Valkey, Typesense et Garage sous Windows, ne sont pas atteignables ici : ils restent couverts par les tests seuls.
- L'avertissement de cache non copié n'a pas pu être observé en réel, le membre et l'instance native ayant convergé sur Redis 8 dès le premier redépôt.
- Les lectures d'état passent par la base et par Podman, donc en dehors de l'app. Prises pendant un geste, elles rendent un état intermédiaire cohérent mais trompeur : au banc, trois lectures sur quatre sont tombées pendant un téléchargement ou une bascule. Attendre la fin du geste avant de conclure.
- #153, relevée ici, est traitée depuis : le membre PHP n'a toujours aucun client de base, et Fadogen charge lui-même le dump de schéma d'un projet Laravel dans la base vide de son pod. `migrate:fresh` reste une limite que la page du projet explique, voir l'amendement du 2026-09-27 de l'ADR 0025.
