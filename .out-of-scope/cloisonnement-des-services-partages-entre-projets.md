# Cloisonnement des services natifs partagés entre projets

Les services natifs partagés ne cloisonnent pas les projets entre eux. Tout projet, natif ou conteneur, atteint les données de tous les autres par ces services, et Fadogen ne cherche pas à l'empêcher.

## Ce que le code fait

- Les bases natives acceptent `root` sans mot de passe : PostgreSQL est initialisé en `--auth-local=trust` et `--auth-host=trust`, MariaDB en `--auth-root-authentication-method=normal` sous macOS et Linux, et par `mysql_install_db` avec son seul `--datadir` sous Windows, MySQL par `mysqld --initialize-insecure` ; les clés que l'app propose pour une base nomment `root` avec un `DB_PASSWORD` vide.
- Là où la plateforme sert un binaire natif de Garage, il n'a qu'une clé, importée à l'initialisation du cluster, qui reçoit `read`, `write` et `owner` sur le bucket de chaque projet.
- Là où elle sert un binaire natif de Typesense, il démarre avec sa clé d'administration, et c'est elle que chaque `.env` reçoit.
- Reverb sert une seule application, aux identifiants constants.
- Redis et Valkey natifs tournent sans mot de passe.
- Mailpit tourne sans authentification, ni sur son SMTP ni sur son interface, et reçoit dans une seule boîte le courrier de tous les projets.
- PHP écoute en FastCGI sur `127.0.0.1`, un processus par version, sans authentification ni restriction de chemin : sous macOS et Linux, PHP-FPM par un seul pool `fadogen_<version>` ; sous Windows, `php-cgi -b`. La version ne règle que le routage du Proxy local : une requête FastCGI directe choisit son `SCRIPT_FILENAME`, et peut exécuter tout script PHP que ce processus lit, quel que soit le mode ou la version du projet qui le porte.

Là où la plateforme ne sert aucun binaire natif de Typesense ou de Garage, Windows aujourd'hui, chaque pod qui en a besoin porte le service en membre, joint par son propre loopback ; ce membre sort de cet inventaire.

Cet inventaire porte sur les services qui gardent ou exécutent le code et les données des projets, et ne recense pas tout ce qu'un pod joint sur le loopback de l'hôte. L'API d'administration du Proxy local, que Caddy ouvre par défaut, relève d'une autre question que ce refus.

## Pourquoi c'est hors périmètre

Des identifiants par projet ne protégeraient pas contre un projet natif hostile, qui tourne sous le compte de l'utilisateur et lit le `.env` de ses voisins sur le disque. Contre un projet conteneur hostile, ils ne retireraient que l'accès immédiat : le pod ne voit que son propre arbre, mais l'ADR 0025 écrit qu'il n'est pas une frontière de sécurité, son arbre étant monté en lecture-écriture et exécuté sur l'hôte au geste suivant, par le shim `php`, un hook ou un script Composer. L'ADR 0025 a déjà refusé de payer pour ne retirer que l'accès immédiat, en écartant PHP-FPM sur socket Unix pour la même raison.

Il ne resterait qu'une défense contre l'accident, un projet qui écrirait par erreur dans les données d'un autre, et des identifiants ne la donneraient qu'en partie. Pour la base d'un projet généré, l'accident demande déjà de réécrire sa configuration à la main, le `.env` que Fadogen écrit la nommant d'après l'hôte du projet. Un projet détecté garde le `.env` qu'il avait, Fadogen ne le réécrivant pas, et deux projets détectés peuvent nommer la même base. Le bucket suit l'hôte de même, à deux exceptions près : `bucket_name` complète un nom de moins de trois caractères par `-app` et tronque un nom de plus de 63, si bien que deux projets nommés `a` et `a-app` reçoivent le même bucket sans retouche. Ce défaut de nommage se corrige à la génération, et des identifiants par projet ne le supprimeraient pas.

Pour Redis, Valkey et Typesense, il arrive sans aucune retouche. Fadogen n'écrit ni `APP_NAME`, dont Laravel tire les préfixes de ses clés Redis et de son cache, ni `SCOUT_PREFIX`, vide par défaut, dont Scout préfixe ses collections. Deux projets Laravel qui gardent l'`APP_NAME=Laravel` de leur squelette partagent donc leurs clés, et deux projets qui indexent un modèle de même nom partagent sa collection. Ce recouvrement tient à l'espace de noms et non aux identifiants : une clé Typesense cadrée par collection refuserait l'écriture au second projet sans lui donner de collection à lui. Le corriger demanderait des préfixes par projet écrits à la génération, question distincte de ce refus.

Reverb est le seul recouvrement que des identifiants par projet supprimeraient. Chaque `.env` généré reçoit les mêmes `REVERB_APP_ID`, `REVERB_APP_KEY` et `REVERB_APP_SECRET`, et le serveur partagé tient donc les canaux de tous les projets pour ceux d'une seule application : une diffusion sur un canal de même nom traverse d'un projet à l'autre sans retouche. Ce recouvrement est accepté : il ne touche que des projets ouverts en même temps, sur des canaux de même nom, et aucune donnée stockée.

Le coût, lui, n'est pas du même ordre :

- une clé Garage par bucket, une clé Typesense par collection et une application Reverb par projet, soit un état à réconcilier à chaque création, renommage et bascule, dans le `.env` comme dans l'environnement du membre PHP ;
- pour les bases, toute instance native déjà provisionnée, et la copie à la bascule, qui joint le natif en `root` par la passerelle hôte.

Fadogen est un outil de développement local à utilisateur unique. Une machine partagée par une équipe rouvrira la question avec un modèle de menace qui justifie ce coût.

## Demandes antérieures

- #178 : « Décider si les services natifs partagés cloisonnent les projets entre eux »
