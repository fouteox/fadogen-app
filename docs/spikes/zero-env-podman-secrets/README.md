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
