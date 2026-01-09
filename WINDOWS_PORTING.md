# Portage Fadogen sur Windows

## Résumé des découvertes

### Ce qui fonctionne déjà (cross-platform)

| Composant | Status | Notes |
|-----------|--------|-------|
| Code Rust Tauri | ✅ | Aucune modification nécessaire |
| Caddy | ✅ | Binaires Windows disponibles sur GitHub releases |
| Communication TCP | ✅ | `php_fastcgi 127.0.0.1:9083` fonctionne partout |
| SQLite | ✅ | Cross-platform via sqlx |
| Frontend React | ✅ | Aucun changement |

### Problème principal : PHP-FPM n'existe pas sur Windows

**Raison** : PHP-FPM utilise `fork()` qui n'est pas disponible nativement sur Windows.

**Alternative** : `php-cgi` qui implémente le même protocole FastCGI.

| Plateforme | SAPI | Commande |
|------------|------|----------|
| macOS/Linux | `php-fpm` | `php-fpm --nodaemonize --fpm-config conf` |
| Windows | `php-cgi` | `php-cgi.exe -b 127.0.0.1:9083` |

## Stratégie des binaires PHP par plateforme

### Décision finale

| Plateforme | Source | SAPI | Raison |
|------------|--------|------|--------|
| macOS | static-php-cli | `php-fpm` | Binaire statique, pas de dépendances |
| Linux | static-php-cli | `php-fpm` | Binaire statique, pas de dépendances |
| **Windows** | **windows.php.net** | **`php-cgi`** | static-php-cli ne supporte pas `--build-cgi` sur Windows |

### Pourquoi pas static-php-cli sur Windows ?

La documentation officielle de static-php-cli indique que seuls `--build-cli` et `--build-micro` sont supportés sur Windows :

> Build SAPI: You need to specify targets, choose from the following parameters:
> - `--build-cli`: Build a cli sapi
> - `--build-micro`: Build a micro sapi

Les options `--build-cgi` et `--build-fpm` ne sont **pas disponibles** sur Windows.

### Comment Laravel Herd fait-il ?

Herd utilise exactement la même stratégie : **binaires officiels de windows.php.net**.

Structure découverte dans `C:\Users\<user>\.config\herd\bin\php84\` :

```
php84/
├── php.exe           # CLI (183 KB)
├── php-cgi.exe       # CGI/FastCGI (107 KB)
├── php-win.exe       # GUI (77 KB)
├── php8.dll          # Core PHP (~11 MB)
├── php.ini           # Configuration
└── ext/              # Extensions (~27 MB)
    ├── php_curl.dll
    ├── php_mbstring.dll
    ├── php_openssl.dll
    ├── php_pdo_sqlite.dll
    └── ...
```

### Mécanisme de localisation du php.ini

PHP trouve automatiquement `php.ini` dans le même dossier que le binaire (point 5 de l'ordre de recherche) :

```
1. Variable d'environnement PHPRC
2. Clés de registre Windows
3. Répertoire courant (sauf CLI)
4. Répertoire du serveur web (pour SAPI modules)
5. Répertoire du binaire PHP  ← Utilisé par Herd et Fadogen
```

**Avantage** : Aucune variable d'environnement nécessaire, isolation complète par version.

## Tests validés sur Windows

### 1. Téléchargement et extraction

```powershell
# Télécharger PHP 8.4 NTS x64
curl.exe -fsSL -o php-8.4.zip "https://windows.php.net/downloads/releases/php-8.4.16-nts-Win32-vs17-x64.zip"

# Extraire
Expand-Archive -Path php-8.4.zip -DestinationPath php84
```

### 2. Configuration php.ini

Copier `php.ini-development` vers `php.ini` et activer :

```ini
; Chemin relatif vers les extensions
extension_dir = "ext"

; Extensions requises pour Laravel/Fadogen
extension=bz2
extension=curl
extension=fileinfo
extension=gd
extension=intl
extension=mbstring
extension=exif
extension=openssl
extension=pdo_sqlite
extension=sockets
extension=sodium
extension=sqlite3
extension=zip

zend_extension=opcache
```

### 3. Vérification des extensions

```powershell
php.exe -m
# Doit afficher : curl, mbstring, openssl, pdo_sqlite, etc.
```

### 4. Test FastCGI

```powershell
# Lancer php-cgi en mode FastCGI
php-cgi.exe -b 127.0.0.1:9083

# Vérifier que le port est ouvert (autre terminal)
netstat -an | findstr 9083
# Résultat attendu : TCP 127.0.0.1:9083 LISTENING
```

## Modifications à faire dans Fadogen

### 1. Adapter php.rs pour Windows

**Fichier** : `src-tauri/src/php.rs`

```rust
#[cfg(windows)]
let (sidecar_name, args) = (
    format!("php{}-cgi", short),
    vec!["-b", &listen_address]
);

#[cfg(not(windows))]
let (sidecar_name, args) = (
    format!("php{}-fpm", short),
    vec!["--nodaemonize", "--force-stderr", "--fpm-config", ...]
);
```

### 2. Isolation des données Caddy

**Fichier** : `src-tauri/src/caddy.rs`

```rust
sidecar
    .env("XDG_DATA_HOME", app_data.to_str().unwrap())
    .env("XDG_CONFIG_HOME", app_data.to_str().unwrap())
    .args([...])
```

### 3. Script setup-binaries.mjs

Adapter pour télécharger les binaires selon la plateforme :

```javascript
if (platform === 'win32') {
  // Télécharger depuis windows.php.net
  const url = `https://windows.php.net/downloads/releases/php-${version}-nts-Win32-vs17-x64.zip`;
  // Extraire et configurer php.ini
} else {
  // Utiliser static-php-cli comme avant
}
```

### 4. Structure des binaires dans Tauri

```
src-tauri/binaries/
├── php84-cgi-x86_64-pc-windows-msvc/     # Windows
│   ├── php-cgi.exe
│   ├── php8.dll
│   ├── php.ini
│   ├── libcrypto-3-x64.dll
│   ├── libssl-3-x64.dll
│   └── ext/
│       └── *.dll
├── php84-fpm-x86_64-apple-darwin         # macOS (static-php-cli)
└── php84-fpm-x86_64-unknown-linux-gnu    # Linux (static-php-cli)
```

## DLL requises pour Windows

Les binaires PHP de windows.php.net nécessitent ces DLL (incluses dans l'archive) :

| DLL | Taille | Usage |
|-----|--------|-------|
| php8.dll | ~11 MB | Core PHP |
| libcrypto-3-x64.dll | ~5 MB | OpenSSL |
| libssl-3-x64.dll | ~780 KB | OpenSSL |
| libsqlite3.dll | ~1.7 MB | SQLite |
| icudt75.dll | ~30 MB | Intl (Unicode data) |
| icuin75.dll | ~3.5 MB | Intl |
| icuuc75.dll | ~2.4 MB | Intl |

**Note** : La taille totale est plus importante que les binaires statiques (~60 MB vs ~25 MB), mais c'est la seule option viable sur Windows.

## Ressources

- [windows.php.net/download](https://windows.php.net/download/) - Binaires officiels PHP pour Windows
- [Laravel Herd - PHP Extensions](https://herd.laravel.com/docs/windows/technology/php-extensions)
- [Caddy releases](https://github.com/caddyserver/caddy/releases)
- [static-php-cli - Build on Windows](https://static-php.dev/en/guide/build-on-windows.html)

## Questions résolues

| Question | Réponse |
|----------|---------|
| `--build-cgi` fonctionne sur Windows ? | ❌ Non supporté par static-php-cli |
| `--build-fpm` fonctionne sur Windows ? | ❌ Non supporté (FPM utilise fork) |
| Alternative pour Windows ? | ✅ Binaires officiels windows.php.net |
| Comment gérer php.ini par version ? | ✅ Le placer dans le même dossier que php.exe |
| Comment Herd fait-il ? | ✅ Exactement pareil : binaires windows.php.net |
