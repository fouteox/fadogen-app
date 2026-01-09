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

## Modifications à faire

### 1. Isolation des données Caddy

Passer `XDG_DATA_HOME` et `XDG_CONFIG_HOME` au processus Caddy pour éviter les conflits avec une installation existante.

**Fichier** : `src-tauri/src/caddy.rs`

```rust
sidecar
    .env("XDG_DATA_HOME", app_data.to_str().unwrap())
    .env("XDG_CONFIG_HOME", app_data.to_str().unwrap())
    .args([...])
```

### 2. Adapter php.rs pour Windows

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

### 3. Script setup-binaries.mjs

Adapter pour télécharger les binaires selon la plateforme.

## Tests à faire sur Windows

### 1. Vérifier si `--build-cgi` fonctionne avec static-php-cli

```powershell
# Installer les prérequis
# - Visual Studio 2022 avec C++ desktop development
# - Git for Windows

# Cloner static-php-cli
git clone https://github.com/crazywhalecc/static-php-cli.git
cd static-php-cli

# Télécharger spc.exe
curl.exe -fsSL -o bin/spc.exe https://dl.static-php.dev/static-php-cli/spc-bin/nightly/spc-windows-x64.exe

# Tester le build CGI
bin/spc doctor --auto-fix
bin/spc download --with-php=8.4 --for-extensions="ctype,curl,mbstring,openssl,pdo,pdo_sqlite"
bin/spc build "ctype,curl,mbstring,openssl,pdo,pdo_sqlite" --build-cgi --debug
```

### 2. Si CGI build réussit, tester le lancement

```powershell
# Lancer php-cgi en mode FastCGI
buildroot\bin\php-cgi.exe -b 127.0.0.1:9083

# Dans un autre terminal, tester avec curl (si Caddy tourne)
curl http://test.localhost/
```

### 3. Tester Caddy sur Windows

```powershell
# Télécharger Caddy
# https://github.com/caddyserver/caddy/releases
# Fichier : caddy_2.10.2_windows_amd64.zip

# Lancer avec un Caddyfile minimal
caddy.exe run --config Caddyfile
```

### 4. Tester l'app Tauri

```powershell
cd tauri-fadogen
npm install
npm run tauri dev
```

## Ressources

- [static-php-cli](https://github.com/crazywhalecc/static-php-cli)
- [Build on Windows](https://static-php.dev/en/guide/build-on-windows.html)
- [Caddy releases](https://github.com/caddyserver/caddy/releases)
- [static-php-cli-hosted](https://github.com/static-php/static-php-cli-hosted) - Workflows CI

## Questions ouvertes

1. **`--build-cgi` fonctionne-t-il sur Windows ?** → À tester
2. **Quelles extensions sont supportées sur Windows ?** → Liste limitée vs Linux/macOS
3. **Performance php-cgi vs php-fpm ?** → CGI crée un processus par requête (plus lent)

## Notes

- Les binaires pré-compilés sur `dl.static-php.dev` ne contiennent **pas** de builds Windows
- Le workflow `static-php-cli-hosted` build uniquement CLI et Micro pour Windows
- Si CGI ne fonctionne pas, alternative possible : binaires officiels de [windows.php.net](https://windows.php.net/download/)
