# Cloisonnement des services natifs partagés entre projets

Les services natifs partagés ne cloisonnent pas les projets entre eux. Tout projet, natif ou conteneur, atteint les données de tous les autres par ces services, et Fadogen ne cherche pas à l'empêcher.

## Ce que le code fait

- Les bases natives acceptent `root` sans mot de passe : PostgreSQL est initialisé en `--auth-local=trust` et `--auth-host=trust`, MariaDB en `--auth-root-authentication-method=normal`.
- Garage n'a qu'une clé, importée à l'initialisation du cluster, qui reçoit `read`, `write` et `owner` sur le bucket de chaque projet.
- Typesense démarre avec sa clé d'administration, et c'est elle que chaque `.env` reçoit.
- Reverb sert une seule application, aux identifiants constants.

## Pourquoi c'est hors périmètre

Des identifiants par projet ne protégeraient pas contre un projet hostile. Un projet natif tourne sous le compte de l'utilisateur et lit le `.env` de ses voisins sur le disque. Un projet conteneur n'est pas mieux enfermé : l'ADR 0025 écrit que le pod n'est pas une frontière de sécurité, son arbre étant monté en lecture-écriture et exécuté sur l'hôte par le shim `php`.

Il ne resterait qu'une défense contre l'accident, un projet qui écrirait par erreur dans les données d'un autre. Cet accident demande déjà de réécrire sa configuration à la main, le `.env` que Fadogen écrit nommant la base et le bucket du seul projet.

Le coût, lui, n'est pas du même ordre :

- une clé Garage par bucket, une clé Typesense par collection et une application Reverb par projet, soit un état à réconcilier à chaque création, renommage et bascule, dans le `.env` comme dans l'environnement du membre PHP ;
- pour les bases, toute instance native déjà provisionnée, et la copie à la bascule, qui joint le natif en `root` par la passerelle hôte.

Fadogen est un outil de développement local à utilisateur unique. Une machine partagée par une équipe rouvrira la question avec un modèle de menace qui justifie ce coût.

## Demandes antérieures

- #178 : « Décider si les services natifs partagés cloisonnent les projets entre eux »
