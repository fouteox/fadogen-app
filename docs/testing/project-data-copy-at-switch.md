# Copie des données d'un projet à sa bascule de mode

Banc du 2026-09-15 pour l'ADR 0025. Question : une copie logique des données d'un projet entre l'instance native et le membre de son pod peut-elle être assez rapide et sûre pour rester invisible, et par quelle voie ?

## Banc

- Natif : les binaires que Fadogen installe sous `/Users/Shared/Fadogen`, MariaDB 12.3.3, PostgreSQL 18.6, Valkey 9.1.2, lancés sur des datadirs temporaires et des ports hors des ports fixes, liés à `127.0.0.1`.
- Pod : les images épinglées par le catalogue, `mariadb:11.8.9`, `postgres:17.11`, `valkey/valkey:9.1.1`, membres d'un pod sans port publié, sur la Machine libkrun.
- Données : une base de projet type Laravel, 20 000 `users` et 300 000 `posts`, 105 Mo InnoDB, 116 Mo PostgreSQL, dump SQL de 95 Mo ; 201 500 clés Valkey sous le préfixe du projet, dont hashes et clés à TTL, plus 50 000 clés d'un autre préfixe.
- Vérification : `CHECKSUM TABLE` des deux côtés pour MariaDB, comptes et somme des longueurs pour PostgreSQL, `DBSIZE`, TTL et champ de hash pour Valkey.

## Débit brut des voies

| Voie                                                | 300 Mo | Débit      |
| --------------------------------------------------- | ------ | ---------- |
| Pod vers hôte en TCP par `host.containers.internal` | 0,20 s | 1 490 Mo/s |
| Hôte vers pod par `podman exec -i` sur stdin        | 1,77 s | 170 Mo/s   |
| Pod vers hôte par `podman exec` sur stdout          | 1,55 s | 190 Mo/s   |

La passerelle est huit fois plus rapide que le canal exec, mais aucune des deux voies n'est le goulot : le chargement par le moteur l'est.

## Résultats

| Moteur, sens                                    | Voie                                                                               | Durée                             | Intégrité                   |
| ----------------------------------------------- | ---------------------------------------------------------------------------------- | --------------------------------- | --------------------------- |
| MariaDB natif vers pod                          | `mariadb-dump` et `mariadb` tous deux dans le pod, source jointe par la passerelle | 2,1 s                             | sommes identiques           |
| MariaDB natif vers pod                          | `mariadb-dump` natif, `podman exec -i mariadb`                                     | 1,8 s                             | sommes identiques           |
| MariaDB pod vers natif                          | tout dans le pod, cible jointe par la passerelle                                   | 1,8 s                             | sommes identiques           |
| PostgreSQL natif vers pod                       | `pg_dump` 17 du pod contre le serveur 18 natif                                     | refusé                            | `server version mismatch`   |
| PostgreSQL natif vers pod                       | `pg_dump` 18 natif en SQL, `podman exec -i psql`                                   | 0,7 s                             | comptes identiques          |
| PostgreSQL natif vers pod                       | `pg_dump` 18 natif en format custom, `podman exec -i pg_restore` 17                | passe                             | comptes identiques          |
| PostgreSQL pod vers natif                       | `pg_dump` 17 et `psql` dans le pod, cible jointe par la passerelle                 | 3,8 s                             | comptes identiques          |
| Valkey natif vers pod                           | `REPLICAOF` vers le natif depuis le pod, attente de la synchro, `REPLICAOF NO ONE` | 5,6 s dont la scrutation à 100 ms | 251 500 clés, TTL conservés |
| Valkey, élagage du préfixe étranger dans le pod | `SCAN` puis `UNLINK` par lots de 2 000                                             | 1,5 s                             | 201 500 clés restantes      |
| Valkey pod vers natif                           | `MIGRATE ... COPY REPLACE KEYS` par lots de 1 000, depuis le pod                   | 1,7 s                             | 201 500 clés, TTL conservés |

## Lecture

- La copie d'une base de développement de 100 Mo tient en deux à quatre secondes dans chaque sens, moteur compris. À cette échelle elle peut faire partie du geste de bascule sans écran dédié, une barre de progression suffit au-delà.
- L'écart de version se lit dans le sens attendu par Fadogen : le natif installé est plus récent que l'image épinglée. Les dumps SQL passent dans les deux sens pour MariaDB et PostgreSQL. Le seul refus est outillé, `pg_dump` exige une version au moins égale à celle du serveur ; à majors différents, le sens natif vers pod de PostgreSQL doit donc partir du `pg_dump` natif et entrer dans le pod par `podman exec -i`. Ajout du 2026-09-15, après le découpage #132 : sous la règle de même major de l'ADR 0025, le `pg_dump` du pod partage le major du serveur natif, et toutes les voies tournent dans le pod.
- Valkey et Redis n'ont pas de notion de base par projet côté natif, seulement le préfixe de clés. La réplication copie tout puis élague le préfixe étranger, ce qui suffit en développement ; `MIGRATE` fait le sens inverse clé par clé sans toucher au reste de l'instance native et conserve les TTL.
- Rien dans ce banc n'a détruit une source : le côté cible est vidé puis rechargé, le côté source n'est que lu.

## Redis 5 face à Valkey 9

Erratum du 2026-09-15, relevé au découpage #132. Ce banc tenait le Redis natif de Windows pour le port communautaire tporadowski, figé en 5.0.14.1. Les métadonnées que Fadogen télécharge servent en fait sous Windows un Redis 8.10.1, bâti depuis un port communautaire, et seul Valkey y manque. La mesure garde sa valeur pour le sens dangereux, face à un natif bien plus ancien que l'image : un conteneur `redis:5.0.14` publié sur `127.0.0.1:16379` a joué le natif, le pod gardant `valkey:9.1.1`, 100 000 clés du préfixe du projet dont hashes, une liste de 1 000 jobs et 500 clés à TTL, plus 20 000 clés étrangères.

| Sens                                     | Voie                             | Résultat                                                                                 |
| ---------------------------------------- | -------------------------------- | ---------------------------------------------------------------------------------------- |
| Redis 5.0.14 natif vers Valkey 9.1.1 pod | réplication depuis le pod        | 0,6 s, 121 501 clés, TTL, liste et hashes conservés                                      |
| Valkey 9.1.1 pod vers Redis 5.0.14 natif | `MIGRATE`                        | `ERR Target instance replied with error: ERR DUMP payload version or checksum are wrong` |
| Valkey 9.1.1 pod vers Redis 5.0.14 natif | `DUMP` puis `RESTORE` explicites | même refus                                                                               |

Un serveur plus récent produit des charges `DUMP` dans une version RDB que l'ancien ne lit pas, et une réplique plus ancienne que son maître ne chargerait pas non plus son RDB. Le sens natif ancien vers pod récent passe, le retour ne passe pas : c'est ce que la règle de même version de l'ADR 0025 interdit avant même d'essayer.

## Ajout du 2026-09-17, à l'implémentation de #144

La copie du cache tourne depuis contre les images épinglées, `redis:8.10.1` et `valkey/valkey:9.1.2`, dans les deux sens et pour les deux moteurs, en une vingtaine de secondes par moteur. Ce n'est plus une mesure, c'est une qualification : chaînes, hashes, listes et TTL traversent, la clé d'un autre préfixe ne reste pas dans le pod et n'est pas détruite côté natif, et la source n'est jamais que lue. Deux faits que ce banc-ci n'avait pas vus s'y sont ajoutés.

Le préfixe ne borne pas une base logique. `config/database.php` donne au cache sa propre connexion sur `REDIS_CACHE_DB`, dont le défaut est 1, et laisse files d'attente et sessions sur 0 : un projet Laravel vit donc dans deux bases logiques à la fois. Une copie qui n'en suivrait qu'une emporterait la moitié du projet et, en entrant dans le pod, effacerait l'autre. La copie parcourt toutes les bases que `INFO keyspace` annonce, et `MIGRATE` rend chaque clé à celle dont elle vient.

Le serveur de réserve parle sur la sortie standard. La sauvegarde du cache est le RDB d'un serveur que le membre lance le temps de la phase, et ce RDB revient à l'hôte en base64 sur cette même sortie. Un `redis-server --daemonize yes` sans `--logfile` y écrit ses lignes de démarrage, qui décalent le padding du flux et rendent la sauvegarde illisible. Le banc l'a trouvé au premier essai. Le même piège tenait la copie PostgreSQL, `psql` accusant sur la sortie standard chaque instruction qu'on lui donne, et #173 l'a réglé en donnant à l'encodeur un canal à lui : toute phase de sauvegarde ouvre désormais `exec 3>&1 1>&2` et encode sur ce descripteur, le cache compris, le `--logfile` de la réserve restant ce qui la muselle avant même que la phase ne tourne.

## Ajout du 2026-09-17, à l'implémentation de #145

MySQL entrait dans l'ADR 0025 sans jamais y avoir été mesuré. Il l'est ici contre l'image épinglée du major le plus haut, `mysql:9.7.2`, dans les deux sens : un conteneur joue le membre du pod, `MYSQL_ROOT_HOST=localhost` et `mysqld --skip-name-resolve` comme le catalogue le rend, un second joue l'instance native, ouvert au réseau par `MYSQL_ROOT_HOST=%` et sans mot de passe. Données : 16 384 `users` et 98 304 `posts`, 43 Mo InnoDB, dump SQL de 38 Mo, sauvegarde gzip et base64 de 2,0 Mo.

| Sens                 | Phase                                                           | Durée  | Intégrité                          |
| -------------------- | --------------------------------------------------------------- | ------ | ---------------------------------- |
| MySQL natif vers pod | sauvegarde de la cible, vide                                    | 0,4 s  | sauvegarde lisible                 |
| MySQL natif vers pod | `mysqldump` et `mysql` dans le membre, source par la passerelle | 0,9 s  | sommes `CHECKSUM TABLE` identiques |
| MySQL pod vers natif | sauvegarde de la cible, 38 Mo relus jusqu'à l'hôte              | 0,35 s | 38 Mo décodés depuis le base64     |
| MySQL pod vers natif | tout dans le membre, cible par la passerelle                    | 1,0 s  | sommes `CHECKSUM TABLE` identiques |

Le débit est celui de MariaDB au banc du 2026-09-15, où 105 Mo passaient en 2,1 s : à 43 Mo, une seconde par sens, moteur compris. La copie reste dans le geste de bascule.

Un fait en est sorti, qui a d'abord cassé la copie, et une limite reste.

MySQL tourne avec les GTID actifs, ce que MariaDB ne fait pas. `mysqldump` écrit alors le `GTID_PURGED` de la source en tête du dump, et les deux côtés d'une bascule sont deux serveurs indépendants, chacun avec son historique : le premier sens verse l'historique du natif dans le membre, le retour le rend au serveur qui l'a écrit, et celui-ci refuse ce qu'il a déjà exécuté, `@@GLOBAL.GTID_PURGED cannot be changed: the added gtid set must not overlap with @@GLOBAL.GTID_EXECUTED`. La restauration depuis la sauvegarde mourait de la même cause, la sauvegarde portant elle aussi l'historique de la cible. Le dump les laisse dehors par `--set-gtid-purged=OFF`, que `mariadb-dump` ne connaît pas : c'est le second écart entre les deux moteurs, après le nom des binaires.

La limite est le compte administrateur du natif. Le natif que Fadogen installe est initialisé par `mysqld --initialize-insecure`, qui laisse root sans mot de passe mais ne crée que `root@localhost` ; le remplaçant du banc est un conteneur ouvert par `MYSQL_ROOT_HOST=%`, donc il répond là où le vrai pourrait refuser. Que la connexion venue du pod par la passerelle, que l'hôte voit arriver de `127.0.0.1`, corresponde à `root@localhost` est ce que la qualification live doit dire, et elle seule.

Le canal de la sauvegarde tient pour MySQL comme pour les autres : les 38 Mo relus jusqu'à l'hôte se décodent entiers, là où un mot du client devant le base64 en décalerait le padding.

## Pièges du banc

- `mariadbd` et `postgres` refusent une socket Unix dont le chemin dépasse 103 octets : le répertoire de travail de l'agent est trop long, utiliser `$TMPDIR`.
- `DEBUG POPULATE` est désactivé par défaut sur Valkey 9 : peupler par `valkey-cli --pipe`.
- `psql -c` enchaîne ses commandes dans une transaction, `CREATE DATABASE` y échoue : un `-c` par commande.
- Deux MySQL 9 sur la Machine se dimensionnent chacun sur toute sa mémoire : à 300 000 `posts` sur une Machine de 2 Gio, le remplaçant natif est tué en pleine écriture, code 137. La mesure ci-dessus tient à 98 304 `posts` avec `--innodb-buffer-pool-size=256M` des deux côtés.
