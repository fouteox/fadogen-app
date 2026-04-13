# TODO

## Priorité moyenne

### Pipeline Symfony

Les fonctions partagées (`git_init`, `env_sync`, `env_editor`, `process`) sont déjà des fonctions libres réutilisables. Créer un `SymfonyPipeline` sur le même modèle que `LaravelPipeline`.

- [ ] `CreateSymfonyProjectRequest` (model)
- [ ] `SymfonyPipeline` (scaffold → git init)
- [ ] Commande Tauri `create_symfony_project`
- [ ] Frontend : formulaire Symfony (déjà partiellement en place avec `symfonyProjectType`)
- [ ] Types de projets : Webapp, API, Microservice

## Scope différé

### Docker mode — Génération Docker Compose / Dockerfile

Génération des fichiers Docker pour initialiser les services du projet (database, cache, etc.) quand l'utilisateur est en mode Docker.

- [ ] Génération `compose.yaml` par projet (services DB, Redis/Valkey, Mailpit, etc.)
- [ ] Génération `Dockerfile` par projet
- [ ] Génération `Caddyfile` pour multi-projets
- [ ] Intégration dans le pipeline de création de projet existant

### Vite plugin

- [ ] Configuration du hot-reload Vite pour les projets Laravel avec starter kits (React, Vue, Livewire)

### Déploiement

- [ ] GitHub Actions workflows generation
- [ ] Gestion DNS (Cloudflare, Hetzner DNS)
- [ ] Gestion secrets et environments (production + preview)
