# Previews de pull request sur un serveur exposé

Un site déployé doit pouvoir offrir, à la demande, un environnement de test propre à chaque pull request ouverte : l'utilisateur pose un label sur la pull request, le workflow du dépôt construit son image et la sert à une adresse temporaire, et cette adresse disparaît quand le label est retiré ou la pull request fermée. Cette décision couvre les serveurs exposés, et les serveurs tunnelés restent hors de son périmètre.

## Activation par label

Une preview existe tant que la pull request porte le label `fadogen-preview`. Le workflow écoute `labeled`, `unlabeled`, `synchronize`, `reopened` et `closed` : il construit et déploie l'image de la pull request quand elle porte le label, et retire sa preview quand le label est ôté ou qu'elle se ferme. Un déploiement à chaque pull request a été écarté : il consomme des ports, des certificats et du temps de CI pour des branches que personne ne regarde. Une pull request venue d'un fork n'a jamais de preview, le workflow comparant le dépôt de sa tête à celui de la base : elle ne reçoit de toute façon aucun secret de l'événement `pull_request`.

Le retrait écoute `pull_request_target`, le reste `pull_request`. GitHub ne lance aucun workflow `pull_request` sur une pull request en conflit avec sa base, et une preview y survivrait à sa fermeture. `pull_request_target` tourne même alors, depuis le fichier de la branche par défaut, que le workflow doit donc avoir rejoint. Il est écarté pour la construction et le déploiement, parce qu'il exécuterait le code d'une pull request avec les secrets du dépôt : le retrait ne récupère aucun code et n'envoie au serveur que le numéro de la pull request. Les exécutions d'une même pull request sont sérialisées par un groupe de concurrence, et celles qui n'ont rien à faire prennent un groupe à elles seules, pour ne jamais annuler un travail en attente.

## Domaines

Chaque environnement de preview prend un domaine de base, et chaque pull request est servie sur `pr-<numéro>.<domaine>`. L'utilisateur fait pointer un enregistrement joker `*.<domaine>` vers le serveur, une seule fois, et Caddy obtient le certificat de chaque preview par HTTP-01 au chargement de sa route, avec la politique ACME par défaut de l'ADR 0021. Un certificat joker par DNS-01 a été écarté : il poserait sur le serveur un jeton DNS pour une commodité, ce que l'ADR 0021 réserve à un besoin fonctionnel. La limite hebdomadaire de Let's Encrypt par domaine enregistré borne le nombre de previews neuves par semaine, et la documentation le dit. Le domaine de base et tous les noms qu'il couvre appartiennent à l'environnement : aucun autre site du serveur ne peut prendre l'un d'eux, ni le domaine de base lui-même.

Les serveurs tunnelés sont refusés au lien. Le certificat gratuit de Cloudflare ne couvre qu'un niveau sous la zone, et `pr-<numéro>.<domaine>` en ajoute un.

## Ports et identités

Les deux ports hôte d'un environnement de preview forment une plage inclusive au lieu d'un couple bleu et vert : chaque preview en prend deux, dans l'ordre, et une plage en tient au plus 50. Elle ne peut couvrir aucun port d'un autre site, ni celui du listener des sites tunnelés. Quand elle est pleine, une nouvelle preview échoue jusqu'à ce qu'une autre se ferme : le serveur ne déborde jamais de la plage déclarée.

Le serveur garde un gabarit de l'environnement, les Units de ses deux couleurs nommant le site `FADOGEN_SITE_ID` et publiant `FADOGEN_HOST_PORT`. La première fois qu'une pull request se déploie, il en dérive un site ordinaire, d'identité `<site>-pr-<numéro>`, qui prend la première paire libre de la plage et passe ensuite par le même chemin que la production : bascule bleu et vert, readiness, rechargement global de l'ADR 0020. Le renderer de Caddy n'en sait rien. Retirer une preview libère son identité, pour qu'une pull request rouverte la retrouve ; l'identité d'un environnement, elle, n'est jamais réutilisée, comme celle d'un site de production.

## Clé de déploiement

Un environnement de preview a sa propre clé Ed25519, distincte de celle de la production, dont la commande forcée se borne à l'environnement : elle ne reçoit qu'un numéro de pull request suivi d'une image du dépôt de l'environnement ou du mot `remove`, et n'atteint aucun autre site. Elle ne peut ni enregistrer ni retirer l'environnement. La séparation n'est pas cosmétique : toute personne qui peut pousser une branche du dépôt modifie le workflow d'une pull request et lit donc la clé des previews, alors que la clé de production ne sert qu'au workflow de la branche par défaut. Installer cette clé depuis l'app enregistre d'abord le gabarit sur le serveur. L'app ne déploie ni ne revient jamais en arrière sur une preview : le workflow est le seul chemin. Retirer l'environnement révoque sa clé d'abord, puis retire chaque preview, puis son gabarit.

Une preview exécute le code d'une pull request : aucun secret d'application ne l'atteint, et la publication de secrets refuse un environnement de preview.

## Conséquences

Une équipe obtient une adresse HTTPS par pull request sans coût ni jeton DNS supplémentaires, au prix d'un enregistrement joker. Le nombre de previews simultanées est borné par la plage choisie au lien, et la configuration d'un environnement reste immuable comme celle d'un site : la changer passe par son retrait et un nouveau lien. Les previews d'un serveur tunnelé restent à décider.
