# Architecture Migration Progress

## Overview

Migration vers une architecture hexagonale pour supporter la complexité du port Swift (~50K LOC).

## Structure actuelle

```
src-tauri/src/
├── lib.rs                      # AppState + setup Tauri
├── error.rs                    # AppError unifié
│
├── domain/                     # Logique métier
│   ├── projects/               # [Phase 3] Gestion projets locaux
│   │   ├── model.rs
│   │   ├── repository.rs
│   │   ├── service.rs
│   │   ├── watcher.rs
│   │   └── commands.rs
│   │
│   ├── services/               # [Phase 4] Services locaux
│   │   ├── process.rs          # Trait ProcessManager
│   │   ├── php/
│   │   │   ├── model.rs
│   │   │   ├── config.rs
│   │   │   ├── manager.rs
│   │   │   ├── download.rs
│   │   │   └── commands.rs
│   │   └── caddy/
│   │       ├── model.rs
│   │       ├── caddyfile.rs
│   │       ├── manager.rs
│   │       └── commands.rs
│   │
│   ├── integrations/           # [Phase 5] Credentials cloud
│   │   └── model.rs            # Types définis, pas d'implémentation
│   │
│   ├── dns/                    # [Phase 6] Gestion DNS
│   │   ├── model.rs
│   │   ├── provider.rs         # Trait DnsProvider
│   │   └── error.rs
│   │
│   └── vps/                    # [Phase 7] Provisioning VPS
│       ├── model.rs
│       ├── provider.rs         # Trait VpsProvider
│       └── error.rs
│
├── infrastructure/             # Couche technique
│   ├── db/
│   │   └── pool.rs             # SQLite + migrations
│   ├── http/
│   │   └── client.rs           # HTTP avec retry (scaffolding)
│   ├── paths.rs
│   └── pid.rs
│
└── shared/
    └── types.rs                # Newtypes (ProjectId, ServerId, etc.)
```

## Phases complétées

### Phase 1-2: Infrastructure + Scaffolding
- [x] Créer `/infrastructure/` avec `db/`, `http/`, `paths.rs`, `pid.rs`
- [x] Créer `/domain/` avec structure de base
- [x] Créer `/shared/types.rs` avec newtypes
- [x] Définir traits `DnsProvider`, `VpsProvider`, `ProcessManager`

### Phase 3: Projects Context
- [x] Migrer `models.rs` vers `/domain/projects/model.rs`
- [x] Extraire repository pattern
- [x] Créer `ProjectService`
- [x] Migrer commandes Tauri

### Phase 4: Services Context
- [x] Refactorer `php.rs` en modules séparés
- [x] Refactorer `caddy.rs` en modules séparés
- [x] Organiser par responsabilité (model, config, manager, commands)

## Phases restantes

### Phase 5: Integrations Context
- [ ] Implémenter `IntegrationRepository`
- [ ] Intégrer crate `keyring` pour stockage sécurisé
  - macOS: Keychain
  - Windows: Credential Manager
  - Linux: Secret Service
- [ ] Créer commandes Tauri pour CRUD credentials

### Phase 6: DNS Context
- [ ] Implémenter `DnsManager` (facade)
- [ ] Implémenter providers:
  - [ ] DigitalOcean
  - [ ] Cloudflare
  - [ ] Hetzner DNS
  - [ ] Linode
  - [ ] Vultr
  - [ ] Bunny
- [ ] Créer registry et commandes Tauri

### Phase 7: VPS Context
- [ ] Implémenter `VpsManager` (facade)
- [ ] Implémenter providers:
  - [ ] DigitalOcean
  - [ ] Hetzner Cloud
  - [ ] Vultr
  - [ ] Linode
- [ ] Implémenter workflow provisioning (state machine)

## Principes appliqués

| Principe | Application |
|----------|-------------|
| **S** (Single Responsibility) | Un module = une responsabilité |
| **O** (Open/Closed) | Traits pour extension sans modification |
| **D** (Dependency Inversion) | Dépend des traits, pas des implémentations |
| **DRY** | Traits partagés, pas de duplication provider |
| **KISS** | Pas de DDD complet, juste bounded contexts |
| **YAGNI** | Pas d'event sourcing, pas de CQRS |

## Vérification

```bash
cd src-tauri
cargo check   # Compilation
cargo clippy  # Linting
cargo test    # Tests
```
