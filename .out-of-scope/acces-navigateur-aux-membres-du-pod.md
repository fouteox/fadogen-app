# Accès navigateur aux membres Typesense et Garage d'un pod

Là où la plateforme ne sert aucun binaire natif de Typesense ou de Garage, Windows aujourd'hui, le pod d'un projet en mode conteneur porte ces services en membres. Le membre PHP les joint par le loopback du pod, donc tout ce que le code serveur en fait fonctionne. Un navigateur, lui, ne les joint pas, et Fadogen ne cherche pas à changer cela.

Deux usages restent donc exclus pour ces membres :

- une recherche faite côté client contre Typesense, InstantSearch par exemple ;
- une URL présignée ou un objet servi directement par Garage.

En mode natif, le `.env` que Fadogen écrit nomme ces services sur le loopback de l'hôte, qu'un navigateur de la même machine joint aussi, et le Proxy local les sert en plus sous `typesense.dev.localhost` et `s3.dev.localhost`.

Ce refus ne vaut que pour les membres. Un pod qui joint un service natif le fait par la passerelle hôte, et ce que le serveur fabrique avec cette adresse, une URL présignée par exemple, nomme cette passerelle : ce cas n'est pas tranché ici, #262 le suit.

## Pourquoi c'est hors périmètre

Le pod publie un seul port sur le loopback de l'hôte, celui de FrankenPHP, et un membre ne publie aucun port, selon l'ADR 0013. Typesense et Garage ne deviennent membres qu'en repli, faute de binaire natif, selon l'ADR 0025.

Lever la limite demanderait :

- un port hôte par membre et par projet, alloué et persisté comme celui de FrankenPHP ;
- une route du Proxy local par projet vers chacun de ces ports ;
- des clés `.env` propres au navigateur, distinctes de l'adresse que voit le membre PHP ;
- des URL présignées valides pour un autre hôte que celui pour lequel elles sont signées.

Rien de cela ne se mesure sans poste Windows, et le gain ne vaut que pour une plateforme où ces services n'ont pas de binaire natif. Si la plateforme vient à en servir un, un projet qui naît ensuite ne porte plus le membre, et un membre déjà déposé reste jusqu'au retour du projet au natif, selon l'ADR 0025.

## Demandes antérieures

- #247 : « Le Typesense et le Garage d'un pod ne sont joignables par aucun navigateur »
