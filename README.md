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

## Laravel Rust et Go avec Podman

Dans les réglages d’un projet Laravel Rust ou Go, cliquez sur **Lancer en conteneur**. La première bascule affiche les mêmes avertissements sur les données que pour PHP. Le serveur natif s’arrête et le domaine HTTPS du projet reste le même. Vous pouvez revenir au mode natif depuis les réglages.

Le pod lance `cargo run -- serve` ou `go run .` et garde le cache de compilation dans un volume propre au projet. Le premier démarrage peut prendre plusieurs minutes. Consultez le journal Rust ou Go puis utilisez **Pod → Recompiler et redémarrer** après une modification du code. Le dossier du projet est monté en lecture et en écriture. Si `.env` manque, le premier démarrage explicite le crée à partir de `.env.example` lorsque ce fichier existe.

## Développement sur macOS et trousseau

Avec une signature ad hoc, macOS associe l’autorisation du trousseau à une seule compilation. Pour que le trousseau reconnaisse les versions successives de Fadogen Dev, utilisez une identité **Apple Development** stable.

1. Lancez `security find-identity -v -p codesigning`. Si vous n’avez pas encore d’identité de développement, ajoutez votre compte Apple dans **Xcode > Settings > Accounts**. Sélectionnez votre équipe, puis **Manage Certificates > + > Apple Development**. Relancez la commande.
2. Copiez les 40 chiffres hexadécimaux de la ligne **Apple Development** de votre équipe. Cette empreinte publique identifie le certificat. La clé privée reste dans le trousseau.
3. Dans un terminal réservé à votre copie de confiance du dépôt, remplacez la valeur ci-dessous et lancez la commande habituelle.

```sh
export FADOGEN_DEV_SIGNING_IDENTITY="empreinte_de_40_caracteres"
vp run tauri dev
```

Au premier lancement, vérifiez les demandes de macOS. L’outil Apple `codesign` peut demander à utiliser la clé de développement. Fadogen Dev peut aussi demander l’accès à l’entrée existante `app.fadogen.app.dev`. Pour mémoriser votre accord, choisissez **Toujours autoriser** uniquement pour les demandes vérifiées. Les recompilations suivantes utilisent la même identité tant que la variable est définie. Une nouvelle identité, un trousseau verrouillé ou une règle de confirmation systématique peuvent redéclencher une demande.

La signature intervient entre la compilation et le lancement du binaire de débogage. Une empreinte incorrecte ou une signature refusée interrompt le lancement. `unset FADOGEN_DEV_SIGNING_IDENTITY` rétablit le lancement habituel. La signature de distribution et la confiance de l’autorité HTTPS locale restent indépendantes de ce réglage.

Voir les notes Apple [TN3127 sur l’identité du code](https://developer.apple.com/documentation/technotes/tn3127-inside-code-signing-requirements) et [TN2206 sur les autorisations du trousseau](https://developer.apple.com/library/archive/technotes/tn2206/_index.html).

## Logo et icônes

Au premier lancement, [welcome.svg](src/assets/welcome.svg) s'anime avant les fenêtres de configuration.
Pour revoir l'animation en développement avec un profil déjà configuré, arrêter le serveur Vite
puis lancer `VITE_REPLAY_INTRO=1 vp run tauri dev` dans un shell POSIX. Cet aperçu préserve
l'état de lecture du profil et respecte la préférence système de réduction des animations.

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

## Journaux de synchronisation en développement

Avec `vp run tauri dev`, les messages réseau d’iroh sont limités aux avertissements et aux erreurs.
Pour diagnostiquer une connexion, lancer `FADOGEN_IROH_LOG=debug vp run tauri dev` dans un shell
POSIX. Les niveaux `info` et `trace` sont aussi disponibles. Retirer la variable au prochain
lancement pour retrouver le réglage habituel. Les traces réseau peuvent contenir des adresses
et des identifiants de pairs.
