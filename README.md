<p align="center">
  <img src="public/logo.png" alt="Logo Fadogen" width="192" height="192" />
</p>

# Fadogen

Réécriture Tauri/Rust de l'application Swift Fadogen.

Environnement de développement local pour projets Laravel, Symfony et SPA : services multi-versions (PHP, Node, bases, caches), domaines HTTPS locaux, deux modes d'exécution interchangeables (mode natif et mode conteneur, sur Podman), tunnels Cloudflared, provisioning de VPS et déploiement.

- Vocabulaire du domaine : [CONTEXT.md](CONTEXT.md)
- Décisions d'architecture : [docs/adr/](docs/adr/)
- Instructions agents et conventions : [AGENTS.md](AGENTS.md)
- Travail en cours : [GitHub Issues](https://github.com/fouteox/fadogen-app/issues)

## Laravel Rust et Laravel Go avec Podman

Ajoutez le dossier d’une application existante ou placez-le dans un répertoire surveillé. Sur sa fiche, cliquez sur **Démarrer en mode conteneur**. Fadogen télécharge l’image officielle, compile dans le pod et publie le serveur sur l’URL HTTPS locale du projet. Les outils Rust et Go restent dans le conteneur. La détection seule ne lance aucune commande du projet.

| Application                                              | Dépendance directe à la racine   | Commande dans le pod |
| -------------------------------------------------------- | -------------------------------- | -------------------- |
| [Laravel Rust](https://github.com/laravel/rust/tree/0.x) | `laravel-rust` dans `Cargo.toml` | `cargo run -- serve` |
| [Laravel Go](https://github.com/laravel/go/tree/0.x)     | `go.laravel.com` dans `go.mod`   | `go run .`           |

Les commandes et les variables `SERVER_HOST` et `SERVER_PORT` suivent les définitions de Lerd pour [Rust](https://github.com/lerd-env/frameworks/blob/main/frameworks/laravel-rust/0.yaml) et [Go](https://github.com/lerd-env/frameworks/blob/main/frameworks/laravel-go/0.yaml). Fadogen exécute le serveur dans le pod avec Quadlet. Caddy relaie les requêtes vers le port local réservé à ce projet.

- La première compilation peut prendre plusieurs minutes. Consultez le journal du membre Laravel sur la fiche du projet. Après une modification, cliquez sur **Recompiler et redémarrer**. Le pod redémarre avec ses données et son cache de compilation.
- Au premier démarrage, si `.env` est absent, Fadogen le crée depuis `.env.example` avec une clé d’application et l’URL locale. Il conserve tout fichier `.env` existant. Les squelettes officiels utilisent `DATABASE_URL` et `REDIS_URL` pour PostgreSQL et Redis.
- Préparez les ressources Vite et les migrations selon les instructions du projet. Fadogen ne lance pas de migration automatiquement. Pour un projet à l’adresse `boutique.dev.localhost`, utilisez `podman exec -it fadogen-boutique-rust cargo run -- migrate` ou `podman exec -it fadogen-boutique-go go run . migrate` selon le langage.
- Si les deux dépendances figurent à la même racine, ouvrez chaque application dans son propre dossier. Une application Laravel PHP ou Symfony identifiée par Composer garde sa configuration PHP.

## Logo et icônes

Les ressources ont trois usages distincts :

- [src/assets/logo.svg](src/assets/logo.svg) : logo sans texte sur fond transparent, utilisé pour les icônes Windows/Linux et par le logo animé.
- [src/assets/Fadogen.icon](src/assets/Fadogen.icon) : icône macOS éditable dans [Icon Composer](https://developer.apple.com/icon-composer/), avec fond natif et quatre groupes SVG : boîtier, disque, bras et moyeu, poignée. Les SVG partagent un canevas de 1024 × 1024 et ne contiennent ni masque extérieur arrondi ni ombre portée précalculée. Les découpes du disque restent transparentes. Le bras et le moyeu forment un seul contour fermé, avec un coude de rayon 50 pour une largeur de 48 ; les reflets Liquid Glass restent activés sur les quatre groupes.
- [src/assets/tray-icon.svg](src/assets/tray-icon.svg) : symbole noir et transparent, dessiné pour les 18 points de la barre de menus macOS. Le cercle de 14 points utilise un seul masque ; la manivelle de 2 points conserve un dégagement de 1,25 point. Le rendu est calculé à 144 × 144 pixels puis réduit avec prise en compte de l'alpha à 36 × 36 pixels pour Retina. Le système applique sa couleur via le mode template.

Après une retouche, régénérer les ressources sur macOS avec Xcode 26 ou ultérieur sélectionné :

```sh
vp run icons:generate
```

La CLI Tauri produit les PNG, ICO et favicon à partir d'un cadrage statique resserré du SVG,
calculé à 2048 pixels puis réduit avec prise en compte de l'alpha. Le canevas du logo animé
conserve l'espace nécessaire à une rotation complète de la manivelle. `actool` compile le document Icon Composer
en ICNS avec toutes les résolutions de 16 à 1024 pixels, en appliquant lui-même la forme,
les marges et le rendu destinés aux anciennes versions de macOS. La version minimale
provient de `tauri.conf.json`. Les PNG iOS classiques sont aplatis sur blanc et encodés
en RGB sans canal alpha. Ces fichiers générés sont conservés dans le dépôt.

`tauri.macos.conf.json` ajoute le document `.icon` aux ressources de packaging.
Avec Xcode 26 ou ultérieur, Tauri le compile en `Assets.car` pour le rendu à calques de macOS 26.
L'ICNS sert au Dock en développement et sur macOS 14/15. Un lancement de développement
ne prévisualise donc pas toutes les apparences du bundle final : les vérifier dans Icon Composer.
L'application Apple est fournie dans `Xcode.app/Contents/Applications/Icon Composer.app`.
La commande de génération ne démarre ni ne construit l'application.

Les pictogrammes des services et fournisseurs dans `src/components/icons.tsx` partagent
un canevas vectoriel carré et sont décoratifs par défaut. Fournir `aria-label` ou
`aria-labelledby` pour une icône porteuse d'information sans libellé adjacent.
MariaDB, SQLite et Scaleway utilisent une variante monochrome en thème sombre.

Le logo animé, `src/components/app-logo.tsx`, n'est affiché sur aucun écran pour l'instant : son sort reste à décider.
Il utilise directement `src/assets/logo.svg` : maintenir le clic, Espace ou Entrée fait tourner
la manivelle et joue le jingle. Le bras tourne dans le plan du disque ; la poignée suit son
extrémité en gardant son axe parallèle à celui du moyeu. Le boîtier et le disque restent fixes.
Le rayon de la manivelle permet un tour complet sans que la poignée descende sous les pieds.
Le mouvement accélère au départ et ralentit au relâchement, sans retour à la position initiale.
La préférence système de réduction des animations est respectée.

La projection orthographique commune (25° horizontalement, 8° en hauteur), le pivot et
l'attache de la poignée sont définis dans `src/lib/logo-motion.ts`. Les groupes `data-logo-arm`
et `data-logo-grip` du SVG doivent conserver leurs coordonnées locales lors des retouches.
Les disques sont de vrais cercles dans ce plan, projetés en ellipses par la même matrice.
Il n'y a plus de détourage ni de reconstruction de pixels à régénérer.
