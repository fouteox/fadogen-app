# CLAUDE.md

This file provides guidance to Claude Code (claude.ai/code) when working with code in this repository.

## Projet

Réécriture Tauri/Rust de l'application Swift Fadogen. Ce projet fusionne avec Spin de serversideup - le nom final sera **Spin**.

**Référence obligatoire** : Consulter `../app` pour comprendre les fonctionnalités existantes, les patterns et l'architecture de référence.

## Modes de fonctionnement

L'application offre deux modes interchangeables en un clic :

- **Mode Natif** : Services locaux directs (Caddy, PHP-FPM/CGI, databases, caches, etc.)
- **Mode Docker** : Traefik comme reverse proxy + conteneurs par projet (arrêt des services natifs)

## Fonctionnalités à porter

**Services locaux** : PHP (multi-versions), Node.js, Bun, Composer, Caddy, MariaDB, MySQL, PostgreSQL, Redis, Valkey, Mailpit, Reverb, Typesense, Garage, Queues (Redis/Valkey/Database)

**Projets** : Création multi-framework, détection automatique, directory watching, domaines locaux HTTPS, configuration par projet, intégration Git

**Frameworks supportés** :

- PHP : Laravel (starter kits React/Vue/Livewire+Volt, auth Native/WorkOS, Octane, Horizon, Scout, Pest/PHPUnit), Symfony (Webapp, API, Microservice)
- SPA (détection automatique, pas de scaffolding) : React, Vue, Svelte, Next.js, Nuxt, SvelteKit
- Package manager JS : NPM ou Bun (choix par projet)

**Partage & Tunnels** : Cloudflared bundlé, Quick Tunnel (éphémère), Local Tunnel (persistant), mot de passe optionnel

**Provisioning VPS** : DigitalOcean, Hetzner, Vultr, Linode, SSH/Ansible, Cloudflare Tunnels

**Déploiement** : GitHub Actions, gestion DNS, secrets, environments (production + preview)

**Intégrations** : Cloudflare, GitHub, DigitalOcean, Hetzner Cloud, Hetzner DNS, Vultr, Linode, Bunny, Scaleway, Dropbox

**Génération fichiers** : Docker Compose, Dockerfile, Caddyfile, .env, workflows GitHub

**Système** : Shell integration bash/zsh/fish (remplacement PVM/NVM), ouverture IDE, cleanup processus orphelins, auto-start services, mises à jour automatiques

## Notes importantes

- **Sync** : Pas de sync iCloud - solution alternative à définir ultérieurement
- **Base de données** : SQLite (sqlx) actuellement - choix définitif à valider

## Commandes autorisées

Vérification du code Rust :

- `cargo check` dans `src-tauri/`
- `cargo test` dans `src-tauri/`
- `cargo clippy` dans `src-tauri/`

Formatage Rust :

- `cargo fmt --check` dans `src-tauri/` (vérification du formatage)

Vérification du code TypeScript :

- `vp exec tsc --noEmit` (vérification des types sans émission)

Linting et formatage frontend :

- `vp run lint` / `vp run lint:fix` (oxlint via vp)
- `vp run format` / `vp run format:check` (oxfmt via vp)

**Lancer une commande Bun** : Bun n'est pas appelé directement. Utiliser `vp exec bun …` (ex. `vp exec bun scripts/setup-binaries.ts`, `vp exec bun test`) ou `bunx` pour exécuter un binaire de package. Le runtime Bun reste nécessaire pour les scripts utilisant les APIs `Bun.*` et les tests `bun:test`.

**INTERDIT** : Ne jamais lancer `vp dev`, `vp run tauri dev`, `vp run tauri build` ou équivalents.

**INTERDIT** : Ne jamais modifier `src/bindings.ts` — ce fichier est auto-généré par tauri-specta au démarrage de l'app (`vp run tauri dev`). Toute modification sera écrasée. Les signatures TypeScript des commandes reflètent automatiquement les changements Rust après régénération.

## Principes de développement

- **DRY** : Ne jamais dupliquer de logique
- **YAGNI** : Ne pas implémenter de fonctionnalités non demandées
- **KISS** : Privilégier la simplicité
- **SOLID** : Single Responsibility, Open/Closed, Liskov Substitution, Interface Segregation, Dependency Inversion
- **Documentation** : Toujours utiliser le MCP Context7 pour obtenir la documentation à jour des librairies
- **Rust idiomatique** : Épouser pleinement les patterns et idiomes Rust
- **Clippy strict** : Ne jamais utiliser `#[allow(clippy::...)]` pour contourner un warning — corriger le code à la place
- **Pas de migration/fallback** : L'app n'est pas en production, ne jamais prévoir de code de migration de données ou de fallback pour rétrocompatibilité
- **Commentaires** : En anglais. Éviter les commentaires qui expliquent l'évident ou qui réfèrent à l'état précédent du code (ex: "now internal", "previously was X"). Le code doit être auto-documenté

## Architecture

**Frontend** : React 19 + TypeScript + Vite + TailwindCSS 4 + shadcn/ui

**Backend** : Rust + Tauri 2 + SQLite (sqlx) + Tokio

**Structure hexagonale** (`src-tauri/src/`) :

```
├── lib.rs                      # tauri_emitter(), setup Tauri, run()
├── state.rs                    # AppState et sous-structs (PhpState, NodeState, etc.)
├── error.rs                    # AppError unifié
│
├── app/                        # Bootstrap, lifecycle, tray, window
│
├── commands/                   # Tauri command handlers (pont UI ↔ domain)
│   ├── app.rs                  # Startup orchestration
│   ├── lifecycle.rs            # Service start/stop orchestration
│   ├── projects.rs, settings.rs, github.rs, integrations.rs
│   ├── identity.rs, blob.rs, ide.rs, metadata.rs, servers.rs
│   ├── services/               # Service-specific commands (php, node, caddy, etc.)
│   │   └── macros.rs           # Macros Tauri pour singleton commands
│   └── teams/                  # Team & invitation commands
│
├── domain/                     # Logique métier (aucune dépendance Tauri)
│   ├── blob/                   # User data blob
│   ├── github/                 # GitHub integration
│   ├── ide/                    # IDE detection
│   ├── identity/               # Age keypair management
│   ├── integrations/           # Credentials cloud
│   ├── projects/               # Gestion projets locaux
│   ├── servers/                # Provisioning VPS (DigitalOcean, Hetzner, Vultr, Linode)
│   ├── services/               # Services locaux
│   │   ├── core/               # Abstractions partagées (process, version, markers, ports)
│   │   ├── singleton/          # Traits et macros pour services singleton
│   │   ├── mode/               # Native vs Docker mode management
│   │   ├── php/, node/, caddy/, bun/, composer/
│   │   └── datastore/, cloudflared/, garage/, mailpit/, reverb/, traefik/, typesense/
│   ├── settings/               # Configuration application
│   ├── shell/                  # Shell integration (bash/zsh/fish)
│   └── teams/                  # Sync P2P (iroh + gossip)
│
├── infra/                      # Couche technique
│   ├── db/pool.rs              # SQLite + migrations
│   ├── http.rs                 # HTTP avec retry
│   ├── archive.rs, bundled.rs, cache.rs, command.rs
│   ├── download.rs, dns.rs, keychain.rs
│   ├── paths.rs, pid.rs, pkexec.rs
│   └── error.rs                # InfraError
│
└── shared/
    ├── constants/              # Événements, clés settings, PKI constants
    └── event_emitter.rs        # EventEmit trait + EventEmitter (Arc<dyn EventEmit>)
```

**Principe clef** : Le `domain/` ne dépend jamais de Tauri. Les events sont envoyés via `EventEmitter` (trait `EventEmit`). La fonction `tauri_emitter()` dans `lib.rs` crée l'adaptateur Tauri concret. Les `commands/` font le pont entre `AppHandle` et le domain.
