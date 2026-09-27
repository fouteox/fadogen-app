# Accès navigateur aux membres d'un pod et à Garage par la passerelle hôte

Deux limites du mode conteneur tiennent au même fait : ce que le membre PHP d'un pod joint, un navigateur de l'hôte ne le joint pas sous la même adresse. Le code serveur n'en souffre pas, et Fadogen ne cherche pas à changer cela.

- Là où la plateforme ne sert aucun binaire natif de Typesense ou de Garage, Windows aujourd'hui, le pod porte ces services en membres, joints par le loopback du pod.
- Là où elle sert un binaire natif de Garage, le membre PHP joint le Garage natif par la passerelle hôte, et une URL présignée qu'il calcule nomme cette passerelle.

En mode natif, le `.env` que Fadogen écrit nomme ces services sur le loopback de l'hôte, qu'un navigateur de la même machine joint aussi, et le Proxy local les sert en plus sous `typesense.dev.localhost` et `s3.dev.localhost`.

## Membres Typesense et Garage du pod

Deux usages restent exclus pour ces membres :

- une recherche faite côté client contre Typesense, InstantSearch par exemple ;
- une URL présignée ou un objet servi directement par Garage.

Le pod publie un seul port sur le loopback de l'hôte, celui de FrankenPHP, et un membre ne publie aucun port, selon l'ADR 0013. Typesense et Garage ne deviennent membres qu'en repli, faute de binaire natif, selon l'ADR 0025.

Lever la limite demanderait :

- un port hôte par membre et par projet, alloué et persisté comme celui de FrankenPHP ;
- une route du Proxy local par projet vers chacun de ces ports ;
- des clés `.env` propres au navigateur, distinctes de l'adresse que voit le membre PHP ;
- des URL présignées valides pour un autre hôte que celui pour lequel elles sont signées.

Rien de cela ne se mesure sans poste Windows, et le gain ne vaut que pour une plateforme où ces services n'ont pas de binaire natif. Si la plateforme vient à en servir un, un projet qui naît ensuite ne porte plus le membre, et un membre déjà déposé reste jusqu'au retour du projet au natif, selon l'ADR 0025.

## Garage natif joint par la passerelle hôte

Un usage reste exclu : une URL présignée fabriquée par le membre PHP et remise au navigateur.

Le `.env` nomme le Garage natif sur `http://127.0.0.1:<port>`, sans `AWS_URL`. Dans le pod, l'Unit du membre PHP remplace l'hôte de `AWS_ENDPOINT` par la passerelle hôte de la plateforme, port et chemin gardés : `host.containers.internal` sous macOS, `169.254.1.3` sous Linux, `192.168.127.254` sous Windows. Une URL présignée couvre l'hôte par sa signature, et celle que le membre PHP calcule nomme donc la passerelle. Réécrire son hôte après coup la rend invalide. Aucune passerelle ne sert le navigateur sous la même forme : sur un Mac avec Podman 6.0.2, `host.containers.internal` ne se résout pas côté hôte, mesuré au relevé de #262, et sous Linux comme sous Windows l'adresse désigne l'hôte vue du pod, sans que rien l'ait mesurée depuis l'hôte.

Seule l'URL présignée compte. Une URL publique ne sert à aucun navigateur, même en mode natif : l'API S3 de Garage refuse une lecture anonyme, et Fadogen ne configure aucun point web de Garage, ni `root_domain` ni port web.

La seule voie serait de nommer Garage sous `s3.dev.localhost` dans le pod comme sur l'hôte. Elle demanderait :

- une résolution de `s3.dev.localhost` vers la passerelle dans le pod, propre à chaque plateforme ;
- un endpoint joint sur le 443 du Proxy local plutôt que sur le port du Garage natif ;
- la CA interne de Fadogen approuvée dans l'image PHP, que l'ADR 0015 épingle en amont ;
- un `.env` qui diverge entre les deux modes, le natif gardant le loopback.

Ce coût touche l'image épinglée, la résolution de nom par plateforme et la confiance TLS dans le pod, pour un usage que le mode natif sert déjà. Un projet qui a besoin d'URL présignées dans le navigateur tourne en natif, les deux modes cohabitant sur la même machine selon l'ADR 0025.

## Demandes antérieures

- #247 : « Le Typesense et le Garage d'un pod ne sont joignables par aucun navigateur »
- #262 : « Une URL de Garage fabriquée dans un pod nomme la passerelle hôte, hors de portée du navigateur »
