# Spike #72 — zéro `.env` sur le serveur, secrets Podman

Prototype jetable qui mesure ce que « zéro code source et zéro `.env` sur le serveur, tout par
les images et les secrets Podman » coûte et rapporte réellement. Rien ici n'est du code de
production : c'est la preuve, conservée comme source primaire.

## Banc d'essai

VM OrbStack Debian trixie (`orb create debian:trixie spike-secrets`), Podman 5.4.2 (dépôt
Debian, plancher ADR 0004), user `deploy` non-sudo avec linger, Quadlets user dans
`~/.config/containers/systemd/`. App réelle : Laravel 13.17 créé par `composer create-project`,
image `serversideup/php:8.4-fpm-nginx` (base de l'ADR 0014).

**Piège de banc** : `systemctl reboot` dans une machine OrbStack reboote réellement (marqueur
`-- Boot <id> --` dans le journal) mais casse la connexion `orb`, qui ne revient pas seule.
`orb stop` puis `orb start` récupère la machine. Vérifier un reboot par le `boot_id`, jamais en
supposant que la première réponse obtenue est post-reboot : un relevé pris trop tôt est un
relevé pré-reboot.

## Résultat principal

Une app Laravel de production démarre et sert sans qu'aucun fichier `.env` existe, ni dans le
contexte de build, ni dans l'image, ni sur le serveur. Toutes les valeurs arrivent par des
secrets Podman en `type=env`.

```json
{"env_file_present":false,"config_cached":true,"app_key_fp":"9b3fbae43f4b",
 "db_password_fp":"a6fe622442a0","app_name":"SpinProdRestored",
 "app_env":"production","getenv_works":true}
```

Trois conditions rendent cela possible, toutes vérifiées au banc :

- `serversideup/docker-php` pose `clear_env = no` dans son pool FPM
  (`/usr/local/etc/php-fpm.d/docker-php-serversideup-pool.conf:86`). Le défaut de PHP-FPM est
  `clear_env = yes`, qui coupe les variables d'environnement du conteneur avant les workers ;
  sans cette ligne, rien de ce montage ne fonctionnerait.
- Laravel tolère l'absence de `.env` : `LoadEnvironmentVariables` sort tout de suite si la
  config est cachée, et appelle sinon `safeLoad()`, qui avale l'absence de fichier.
- `config:cache` tourne au **démarrage du conteneur** via `AUTORUN_ENABLED`, jamais au build.
  `config:cache` fige la valeur de `env()` au moment où il tourne : le lancer au build cuirait
  les valeurs du builder dans l'image.

Conséquence à ne pas rater : sans `.env`, les défauts de `config/*.php` prennent le relais.
Laravel 13 pointe `SESSION_DRIVER` sur `database` par défaut, ce qui a fait échouer le premier
essai en 500. **Un environnement de prod « zéro `.env` » doit être complet**, il n'y a plus de
fichier de défauts dont hériter.

## Ce que « zéro `.env` » ne change pas : la confidentialité

Mesuré, driver `file` par défaut :

| Emplacement | Mode | Contenu |
|---|---|---|
| `~/.local/share/containers/storage/secrets/filedriver/secretsdata.json` | `0600` | **base64 en clair** |
| `<StaticDir>/config.json` (spec OCI, `type=env`) | **`0644`** | valeur en clair, réécrite à chaque démarrage |
| `<StaticDir>/secrets/<nom>` (`type=mount`) | `0444` | valeur en clair, **sur disque persistant, pas un tmpfs** |

Les répertoires parents sont tous en `0700 deploy`, ce qui neutralise les modes laxistes des
fichiers. Lecteurs effectifs : **`deploy` et `root`, et personne d'autre**. Vérifié : un second
utilisateur non privilégié se voit refuser `/proc/<pid>/environ`, le store de secrets et
`/run/user/1000` (tmpfs `mode=700`).

C'est exactement l'ensemble de lecteurs d'un `.env` en `0600`. **« Zéro `.env` » est une
décision de gestion, pas une décision de confidentialité.**

L'avertissement de `systemd.exec(5)` sur les variables d'environnement ne mord pas ici, et pas
seulement à cause du mono-locataire : avec Quadlet, `Secret=…,type=env` devient un
`podman run --secret`, jamais un `Environment=` de la unit. systemd ne voit jamais la valeur,
donc D-Bus ne l'expose pas.

Le driver `pass` chiffre réellement le payload, mais la clé GPG qui le déchiffre vit à côté,
sans passphrase (obligatoire pour un boot sans humain) et déchiffre sans interaction. Il protège
donc contre un **accès disque hors ligne** (snapshot volé, sauvegarde non chiffrée), jamais
contre un accès en ligne comme `deploy` ou `root`.

## Rotation

`podman secret create --replace` crée un **nouvel ID** sous le même nom, et n'affecte pas le
conteneur qui tourne. Mesuré sur l'app réelle : `app_name` et l'empreinte du mot de passe
restent inchangés après `--replace`, et changent au restart de la Unit.

Asymétrie mesurée, que la documentation Podman énonce à l'envers :

| Geste | `type=env` | `type=mount` |
|---|---|---|
| `podman restart` | **rafraîchi** | **PAS rafraîchi** |
| re-création du conteneur | rafraîchi | rafraîchi |
| `systemctl --user restart` d'une Unit Quadlet | rafraîchi | rafraîchi |

Le chemin de prod est donc sain, mais par effet de bord : la Unit générée est
`podman run --name … --replace --rm`, donc chaque démarrage recrée le conteneur. Ce n'est pas
une garantie documentée.

## Pièges confirmés

1. **Supprimer un secret référencé est une bombe à retardement.** `podman secret rm` est accepté
   pendant que la Unit tourne, le conteneur continue de servir, et le **démarrage suivant échoue
   en `status=125`**. La panne ne se déclare donc qu'au prochain reboot ou déploiement. La page
   de manuel qui affirme que `rm` est sûr sur un secret en cours d'usage ne vaut que pour
   `type=mount` sur un conteneur déjà créé.
2. **L'authfile de registry doit être persistant.** `/run` est un tmpfs : l'authfile par défaut
   de Podman rootless (`$XDG_RUNTIME_DIR/containers/auth.json`) **disparaît au redémarrage**,
   mesuré. Seul `~/.config/containers/auth.json` survit. Un `podman login` en SSH ne suffit donc
   pas à garantir le pull au boot.
3. **`[Container]` n'a pas de clé `AuthFile=`**, seul `[Image]` en a une.
4. **`--replace` sans `--label` efface les labels existants**, et l'opération est un
   delete-puis-store non atomique.
5. **Il n'existe pas de type de Unit `.secret`** : les secrets doivent préexister au démarrage,
   l'ordonnancement est à la charge du provisioning.

## Rejouer

```
orb create debian:trixie spike-secrets
orb -m spike-secrets -u root bash vm-provision.sh <ce_répertoire>
# puis : composer create-project laravel/laravel, suppression des .env,
# podman build, secrets podman, Unit Quadlet (voir lapp.container)
```

---

# Deuxième passe : image FrankenPHP de serversideup, avec et sans Octane

Même banc, base d'image changée pour `serversideup/php:8.4-frankenphp` (v4.5.1, PHP 8.4.24,
Debian trixie, `www-data` 33:33). La variante `8.4-frankenphp-alpine` existe aussi.

## Ce qui change par rapport à la variante fpm-nginx

**Le raisonnement `clear_env` disparaît.** L'image n'a plus de répertoire `/usr/local/etc/php-fpm.d/`.
Il n'y a plus de pool, donc plus de directive qui pourrait couper l'environnement. Les variables
du conteneur atteignent PHP nativement.

**`variables_order` vaut `GPCS`, sans `E`.** Mesuré dans le conteneur :

| Accès | Résultat |
|---|---|
| `getenv("SPIKE_VAR")` | `"from_container"` |
| `$_SERVER["SPIKE_VAR"]` | `"from_container"` |
| `$_ENV["SPIKE_VAR"]` | **ABSENT** |

Laravel passe par les adaptateurs `$_SERVER` et `putenv` de phpdotenv, donc il ne voit rien.
Mais **tout code tiers qui lit `$_ENV` directement ne verra rien**. C'est un piège à porter,
d'autant que le `bootstrap.php` d'Octane lui-même écrit dans `$_ENV` et le lit en repli.

**Le mode worker se pilote par `FRANKENPHP_CONFIG`.** Le Caddyfile de l'image contient
`frankenphp { {$FRANKENPHP_CONFIG} }`. La commande par défaut est
`frankenphp run --config /etc/frankenphp/Caddyfile --adapter caddyfile`, donc **mode classique
par défaut**. L'image ne connaît pas Octane : aucun `AUTORUN_LARAVEL_OCTANE`, aucune mention
d'Octane dans les scripts d'entrypoint. « Avec ou sans Octane » se traduit donc entièrement par
la présence ou l'absence de `FRANKENPHP_CONFIG=worker …`, sans changer d'image ni de commande.

## Résultat : les deux modes servent sans aucun `.env`

Mode classique, puis mode worker Octane, même image, même jeu de secrets Podman :

```
classique : {"env_file_present":false,"config_cached":true,"app_name":"SpinFrankenClassic",…}
worker    : {"env_file_present":false,"config_cached":true,"app_name":"SpinFrankenOctane",…}
```

## Deux pièges rencontrés, tous deux bloquants

1. **`Environment=` découpe sur les espaces.** `Environment=FRANKENPHP_CONFIG=worker /chemin/…`
   sans guillemets fait perdre le chemin, et FrankenPHP échoue à l'analyse du Caddyfile :
   `the "file" argument must be specified`. Il faut
   `Environment="FRANKENPHP_CONFIG=worker /var/www/html/vendor/laravel/octane/bin/frankenphp-worker.php"`.
   C'est exactement la règle que `domain/units/quadlet.rs` implémente déjà dans
   `environment_assignment` : l'émetteur la couvre, un fichier écrit à la main non.
2. **Le worker Octane exige `APP_BASE_PATH`.** `bootstrap.php` le lit dans `$_SERVER` puis
   `$_ENV`, puis dans l'état serveur écrit par `octane:start`. Piloter le worker directement par
   `FRANKENPHP_CONFIG` court-circuite `octane:start`, donc la variable doit être posée
   explicitement, sinon `Cannot find application base path.` puis
   `too many consecutive failures: worker … has not reached frankenphp_handle_request()`.

## Rotation en mode worker : identique, et c'est ce qu'on veut

L'app est bootée une fois et reste en mémoire, ce qui pouvait faire craindre un comportement
différent. Mesuré :

| Étape | `app_name` servi |
|---|---|
| état initial | `SpinFrankenOctane` |
| après `--replace` du secret | `SpinFrankenOctane` |
| après 20 requêtes supplémentaires | `SpinFrankenOctane` |
| après `systemctl --user restart` | `SpinOctaneROTATED` |

Le recyclage de worker ne relit pas l'environnement, ce qui est attendu : l'environnement d'un
process est fixé à `exec`. Seule la re-création du conteneur propage une rotation, dans les deux
modes. La conclusion de la première passe tient sans amendement.

## Surface de fuite : identique, avec une nuance de modèle

Mêmes emplacements, mêmes modes, mêmes lecteurs (`deploy` et `root`). `podman inspect` masque
toujours (`fp_app_key=*******`). La nuance est structurelle : sous FrankenPHP **un seul process
long, PID 1, porte tous les secrets** pendant toute la vie du conteneur, là où le modèle FPM en
avait plusieurs. Même ensemble de lecteurs, mais une cible unique et permanente.

## Démarrage à froid : 63 s, contre 90 s de défaut systemd

Mesuré en mode worker avec les caches `AUTORUN_*` actifs : **63 secondes** entre
`systemctl start` et la première réponse servie. Le défaut `TimeoutStartSec=90` de systemd laisse
donc une marge mince, avant même de compter un `podman pull` depuis GHCR. La Unit doit poser un
`TimeoutStartSec` explicite ; la documentation Podman recommande 900 pour les Units susceptibles
de tirer une image.

## Pièges Octane supplémentaires, mesurés

**Le serveur Octane par défaut est `roadrunner`, pas FrankenPHP.** Mesuré dans le conteneur :
`config/octane.php:41` porte `'server' => env('OCTANE_SERVER', 'roadrunner')`. Et
`octane:install --server=frankenphp` écrit `OCTANE_SERVER=frankenphp` **dans le fichier `.env`**,
sous un garde `if (File::exists(...))` : sans `.env`, rien n'est écrit. `OCTANE_SERVER=frankenphp`
doit donc être posée en variable du conteneur, avant le `config:cache` de l'entrypoint.

**Le healthcheck fourni par serversideup ne marche pas avec cette approche.**
`/usr/local/bin/healthcheck-octane` se réduit à `php artisan octane:status`. Mesuré dans le
conteneur en mode worker : `INFO Octane server is not running.` Le worker piloté par
`FRANKENPHP_CONFIG` ne passe pas par `octane:start`, donc l'état serveur qu'`octane:status`
interroge n'existe pas. Le health gate de la bascule doit donc porter sur une route HTTP de
l'application, jamais sur ce script.

**`$_ENV` reste vide, y compris en CLI.** Mesuré : `getenv=true`, `$_SERVER=true`, `$_ENV=false`.
Deux lectures d'Octane en dépendent, `OCTANE_HOST` et `OCTANE_PORT`, lues en dur dans `$_ENV` par
`InteractsWithServers`, donc mortes ici : passer l'hôte et le port en arguments.

**Deux façons de lancer Octane, et elles ne se valent pas.** La voie documentée par serversideup
remplace la commande du conteneur par `php artisan octane:start --server=frankenphp`, ce qui fait
qu'Octane fournit **son propre Caddyfile** : plus de `trusted_proxies`, plus d'en-têtes de
sécurité, plus de blocage des fichiers sensibles, plus de route `/healthcheck`, plus de gestion
de `SSL_MODE`. La voie utilisée ici, `FRANKENPHP_CONFIG=worker …`, garde le Caddyfile durci de
serversideup mais n'est pas documentée, exige `APP_BASE_PATH`, et casse `healthcheck-octane`.

## Immuabilité des tags serversideup : l'ADR 0015 ne tient pas sur ces images

Digests relevés le même jour :

| Tag | Digest |
|---|---|
| `8.4-frankenphp` | `sha256:d4c84771…8750` |
| `8.4.24-frankenphp` | `sha256:d4c84771…8750` (**identique**) |
| `8.4-frankenphp-v4.5.1` | `sha256:81fe27b9…10cd` |

Le tag « patch PHP complet » n'est **pas** un tag immuable chez serversideup : c'est un alias du
tag mineur, réécrit à chaque reconstruction hebdomadaire. Or l'ADR 0015 prescrit exactement ce
tag (« chaque Unit porte un tag patch complet, jamais de tag flottant ni de digest ») et rejette
explicitement le modèle de tags flottants de serversideup. Les deux se contredisent : la
reproductibilité visée est obtenue pour les images `docker.io/library/*`, où le tag patch est
immuable par convention, mais **pas** pour les images serversideup. Seul le suffixe de release
GitHub, `-v4.5.1`, épingle réellement.

## `variables_order` : pourquoi Laravel force EGPCS, et le correctif mesuré

Laravel passe `php -d variables_order=EGPCS` dans **les trois** exemples Sail de sa page Octane,
sans jamais l'expliquer. La cause est lisible dans `vendor/laravel/octane/bin/bootstrap.php` :

```php
$basePath  = $_SERVER['APP_BASE_PATH'] ?? $_ENV['APP_BASE_PATH'] ?? … ;
$vendorDir = $_ENV['COMPOSER_VENDOR_DIR'] ?? "{$basePath}/vendor";
```

`APP_BASE_PATH` a un repli sur `$_SERVER`, donc il survit. **`COMPOSER_VENDOR_DIR` n'en a pas** :
sous `GPCS` il est inatteignable. La PR `laravel/octane#1061`, qui proposait de passer à
`getenv()`, a été fermée sans être fusionnée.

Mesuré sur l'image :

| Configuration | `variables_order` | `$_ENV` peuplé |
|---|---|---|
| défaut de l'image | `GPCS` | non |
| `php -d variables_order=EGPCS` | `EGPCS` | oui |
| drop-in `conf.d` écrit au runtime | `GPCS` | non, **`www-data` ne peut pas écrire dans `conf.d`** |
| drop-in `conf.d` cuit dans l'image | `EGPCS` | **oui** |

Le `GPCS` est posé par `conf.d/serversideup-docker-php.ini:658`. La forme `-d` de Laravel ne
couvre que le SAPI CLI, donc pas le worker piloté par `FRANKENPHP_CONFIG`. **Le seul correctif
qui couvre les deux SAPI est un drop-in `conf.d` cuit dans l'image**, à écrire en `root` dans le
Containerfile avant de repasser `www-data`. Vérifié de bout en bout : l'app sert en mode worker,
sans `.env`, avec `EGPCS` actif.

Sans ce correctif, l'app démarre quand même, comme prouvé plus haut. Le correctif protège contre
une classe de casse silencieuse : tout code, du framework ou d'une dépendance, qui lit `$_ENV`
en dur.

## Deux mesures qui corrigent des craintes issues de la documentation

**`key:generate` est inutilisable sans `.env`.** Mesuré :
`file_get_contents(/var/www/html/.env): Failed to open stream: No such file or directory`,
`KeyGenerateCommand.php:105`. La commande lit le fichier pour le réécrire, elle n'a pas de
chemin sans fichier. Dans un monde sans `.env`, **`APP_KEY` doit être généré par Spin**, jamais
par `artisan`. Même remarque pour `Env::writeVariables()`.

**La fuite de `$_ENV` entre requêtes worker ne se reproduit pas.** La documentation FrankenPHP
(`worker.md`, `internals.md`, `security.md`) affirme que `$_ENV` n'est pas réinitialisé entre
requêtes et conseille de n'y rien mettre de sensible. Mesuré sur ce banc, FrankenPHP 1.12.6,
process à 50 threads, une route qui écrit un marqueur dans `$_ENV` et le relit à la requête
suivante :

| Requêtes | Marqueur d'une requête précédente vu |
|---|---|
| 60 séquentielles | **0** |

Réserve honnête : 50 threads pour 60 requêtes séquentielles rend le recoupement probable sans le
garantir, donc c'est une non-reproduction, pas une preuve d'absence. Ce qui est certain, c'est
qu'avec `EGPCS` les secrets **sont** présents dans `$_ENV` (`app_key_dans_env: true`,
`db_password_dans_env: true`), et que la remise à zéro observée vient probablement d'Octane, qui
réinitialise l'état du framework entre requêtes.

Note liée : un mainteneur FrankenPHP attribue le bug historique de `$_ENV` au fait que « Laravel
appelle encore `putenv` quelque part quand la configuration n'est pas cachée ». Ici la
configuration **est** cachée au démarrage du conteneur, donc `LoadEnvironmentVariables` sort
avant tout `putenv`. Le montage se place du bon côté de ce piège, mais par construction, pas par
chance : c'est une raison de plus de ne jamais désactiver `AUTORUN_LARAVEL_CONFIG_CACHE`.

## Art antérieur

Une seule tentative publique proche a été trouvée : `foxws/laravel-podman`, un générateur de
Quadlets avec un préréglage `frankenphp-octane`, créé en juillet 2026. Il prend l'approche
**inverse** : il monte un secret Podman **en tant que** fichier `.env`
(`Secret={{application}}-env,target=/app/.env,mode=0400`), et son entrypoint refuse de démarrer
si `/app/.env` est absent. Personne ne documente le montage sans `.env`.

---

# Troisième passe : prouver les affirmations plutôt que les supposer

## L'identité `admin` lit tout, y compris le driver chiffré

L'argument porteur de la décision « l'app garde une copie » était qu'un membre retiré détient
déjà `admin_private_key`, donc un sudo NOPASSWD. Prouvé au banc avec un utilisateur reproduisant
exactement ce modèle, non-root et NOPASSWD :

- lecture directe de `secretsdata.json` : **réussie**, base64 en clair
- `podman secret inspect --showsecret` en devenant `deploy` : **réussie**, valeurs en clair
- **le secret du driver `pass` aussi**, puisque devenir `deploy` donne accès à sa clé GPG

Le chiffrement au repos du driver `pass` ne vaut donc rien contre l'identité `admin`. Placer les
secrets de prod dans le blob d'équipe n'ajoute rien au pouvoir d'un membre retiré.

## Rotation de secret sans coupure, sous trafic

Banc : Caddy 2.11.4 en frontal sur 9000, deux couleurs Quadlet, mêmes noms de secrets,
générateur à six fils. Séquence : rotation du secret, démarrage de la couleur passive qui lit la
nouvelle valeur, health gate borné, réécriture du fragment Caddy, reload, drain, arrêt de
l'ancienne.

| Mesure | Valeur |
|---|---|
| Requêtes | **35 424** |
| Pertes dures | **0** |
| Valeur d'avant rotation servie | 2 472 |
| Valeur d'après rotation servie | 32 952 |
| Geste de bascule | 6 ms |
| Health gate de la couleur passive | 4 s à chaud, 63 s à froid |

**Réserve méthodologique** : `urllib.request` n'utilise pas keep-alive, donc ce générateur
n'exerce pas la course keep-alive que l'ADR 0020 a caractérisée. Le zéro perte porte sur les
connexions neuves. La course keep-alive reste ce que l'ADR 0020 en dit.

## L'alternative `type=mount` marche, et elle n'est pas équivalente

Testée de bout en bout : secrets en `type=mount`, adaptateur `Env::extend()` d'environ 25 lignes
lisant `/run/secrets/<nom>`, enregistré dans `bootstrap/app.php`.

Résultat : l'app sert, config cachée, aucun `.env`, et **`getenv_works: false`**, donc aucun
secret dans l'environnement du process.

Comparaison mesurée des deux approches :

| Emplacement | `type=env` | `type=mount` |
|---|---|---|
| `/proc/<pid>/environ` | **3 secrets en clair** | **0** |
| spec OCI `config.json` (mode `0644`) | **présents** | **0 occurrence** |
| `<StaticDir>/secrets/` (mode `0444`, parent `0700`) | absent | présents |
| lecteurs côté hôte | `deploy`, `root` | `deploy`, `root` |

**La surface de fuite n'est donc pas identique.** Côté hôte le jeu de lecteurs ne change pas,
mais `type=mount` retire les secrets de deux emplacements, dont la spec OCI en `0644`, et surtout
de l'environnement du process. Cela couvre une classe de fuites intra-conteneur bien réelle en
PHP : `phpinfo()`, une page de debug, un rapporteur d'erreurs qui sérialise l'environnement, un
LFI sur `/proc/self/environ`, un processus fils.

Coût mesuré : environ 25 lignes que Spin génère dans le projet, et une API `Env::extend()` non
documentée dont la signature exacte a demandé trois essais. `addAdapter($adapter())` attend une
**instance**, donc la closure doit retourner `new Adapter()`, ni une `Option`, ni un nom de
classe. Côté Symfony le coût est nul, `%env(trim:file:X)%` est natif et documenté.
