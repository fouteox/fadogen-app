# Extensions PostgreSQL non fiables dans la copie vers le pod

La copie des données d'un projet vers son pod ne crée pas les extensions PostgreSQL non fiables. Une base native qui en porte une ne traverse pas : le chargement avorte, la cible est rechargée depuis sa sauvegarde et l'erreur remonte sous le projet. Ce rechargement passe par le même rôle : une base du pod qui porte elle-même une extension non fiable, créée à la main par l'administrateur du membre, ne se recharge pas et reste vide, sa sauvegarde gardée sous `data-backups` pour une reprise à la main. Le sens inverse passe, la cible native étant chargée en `root`.

## Pourquoi c'est hors périmètre

Le chargement vers le pod tourne sous le rôle propriétaire du projet, `_fadogen_owner`, par un rôle de session. C'est ce qui rend chaque objet chargé au projet et laisse le login du `.env` migrer ensuite ce que la copie vient de poser. Ce rôle n'est pas superutilisateur, et seul un superutilisateur crée une extension non fiable : celles de contrib que l'image `postgres` sert, `pg_stat_statements`, `postgres_fdw`, `dblink`, `pageinspect` et les autres.

Charger en superutilisateur demanderait de rendre ensuite la propriété au projet :

- une passe `ALTER … OWNER TO` engendrée sur le catalogue, pour les tables, séquences, vues, vues matérialisées, schémas, fonctions et types ;
- en écartant les objets qui appartiennent à une extension ;
- sans `REASSIGN OWNED BY`, qui touche aussi les objets partagés, dont les bases que l'administrateur possède.

Cette passe deviendrait la partie la plus fragile de la copie, pour des extensions d'inspection et d'administration qu'une base de développement Laravel ou Symfony porte rarement. La plus plausible, `pg_stat_statements`, arriverait de plus inutilisable dans le pod : elle demande `shared_preload_libraries`, que le membre base ne configure pas.

Les extensions fiables, `pgcrypto`, `pg_trgm`, `citext`, `uuid-ossp`, passent des deux côtés, leur création ne demandant que le droit `CREATE` sur la base, que `_fadogen_owner` a. Une extension que l'image épinglée ne sert pas du tout, PostGIS par exemple, relève du choix d'images de l'ADR 0015 et non de ce refus.

La marche à suivre est de retirer l'extension de la base native, puis de rejouer la bascule. Un cas réel rencontré, nommé par son extension, rouvre la question avec un besoin mieux cadré que la liste de contrib.

## Demandes antérieures

- #169 : « Copie PostgreSQL : une extension non fiable fait échouer le chargement vers le pod »
