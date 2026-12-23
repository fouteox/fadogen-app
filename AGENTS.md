# AGENTS.md

## Projet

Réécriture Tauri/Rust de l'application Swift Fadogen. Le projet s'appelle **Fadogen**, il est indépendant et sera publié en open source sous licence MIT. « Spin de serversideup » ne désigne qu'un produit tiers cité en comparaison dans les ADR.

Chaque projet porte son mode, et les deux tournent côte à côte sur la même machine (ADR 0025) :

- **Natif** : le projet est servi par le PHP-FPM de sa version, ou, Octane activé, par son propre serveur FrankenPHP sur deux ports de la boucle locale (ADR 0028), et ses données vivent dans les instances natives partagées.
- **Conteneur** : le projet tourne dans son propre pod Podman, servi par le port qu'il publie. Aucun service natif ne s'arrête pour un mode.

Le Proxy local, l'unique Caddy natif, rend chaque projet selon son mode. Les services partagés (Mailpit, Reverb, Typesense, Garage) restent natifs et sont joints depuis un pod par la passerelle hôte. Là où la plateforme ne sert aucun binaire natif de Typesense ou de Garage, Windows aujourd'hui, le pod porte le service en membre.

Périmètre fonctionnel : services locaux multi-versions (PHP, Node, Bun, Composer, Caddy, MariaDB, MySQL, PostgreSQL, Redis, Valkey, Mailpit, Reverb, Typesense, Garage, queues), création et détection de projets (Laravel, Symfony, SPA React/Vue/Svelte/Next/Nuxt/SvelteKit) avec domaines HTTPS locaux, tunnels Cloudflared, provisioning VPS via SSH/Ansible (DigitalOcean, Hetzner, Vultr, Linode), déploiement GitHub Actions, intégration shell bash/zsh/fish.

Le reste à faire et le scope différé vivent dans les GitHub Issues du dépôt. Les décisions arrêtées vivent dans `docs/adr/`. Une décision reste ouverte : SQLite via sqlx est le choix actuel mais pas définitif.

## Commandes

`make test` lance tout ce qui tourne sans intervention : les tests Rust, les bancs des services
natifs, les tests front et les tests Python du provisioning. Ces derniers demandent uv et tournent
par `uv run --locked` dans l'environnement que fixent `pyproject.toml` et `uv.lock`, Python 3.14 et
ansible-core 2.22.1, le même que le workflow Production proxy. uv le construit sous `.venv` au
premier lancement ou par `make fixtures`, en téléchargeant Python au besoin, puis le réutilise hors
ligne. Windows natif saute ces tests, le code qu'ils couvrent ne tournant que sous POSIX. `make test`
lance aussi les tests de `tools/go-notices`, l'outil des notices de Caddy, Mailpit et cloudflared,
qui demandent Go : la commande `go` télécharge au besoin la chaîne que fixe son `go.mod`. `make check`
fait les gardes, formatage, lints et types, et `make verify` les deux. `make help` liste le reste, dont les bancs qui demandent Podman ou une VM Incus. Parmi eux, `make test-linux-bench` joue le code du mode conteneur sur une VM Linux jetable : voir `docs/testing/container-mode-linux-code-bench.md`. Le workflow VM benches, `.github/workflows/vm-benches.yml`, lance ces bancs de VM sur un runner GitHub hébergé : un agent le déclenche par l'API et lit ses journaux, sans aucune machine locale.

Une session cloud de Claude Code prépare sa machine par le hook SessionStart de `.claude/settings.json`, qui lance `scripts/prerequisites.sh all` : ressources factices de `src-tauri/resources/`, relevé de cargo, uv, Go et Bun, composants clippy et rustfmt, dépendances du front, puis paquets système en dernier, si bien qu'un hook coupé à sa limite de 30 minutes sur un miroir lent laisse le reste prêt et que sa prochaine exécution ne reprend que les paquets. Le hook prépare la machine au démarrage et à la reprise d'une session, et ne lance rien sur `/clear` ni sur une compaction. Le job Rust de `ci.yml` et le banc de déploiement de `vm-benches.yml` lancent le même script en mode `system`, si bien qu'un paquet ajouté pour la CI atteint aussi les sessions. `make verify` y tourne ensuite sans autre geste.

Une session lance un banc hébergé par `gh api -X POST repos/fouteox/fadogen-app/actions/workflows/<fichier>/dispatches -f ref=<branche>`, le workflow devant exister sur la branche visée. VM benches prend en plus `-f 'inputs[bench]=…'`, qui vaut `all`, `deployment` ou `linux-code`. Le run se retrouve par `gh api "repos/fouteox/fadogen-app/actions/workflows/<fichier>/runs?branch=<branche>"`, ses jobs par `gh api repos/fouteox/fadogen-app/actions/runs/<run>/jobs`, et le journal d'un job se lit par `gh api repos/fouteox/fadogen-app/actions/jobs/<job>/logs`.

Le workflow Cross-target, `.github/workflows/cross-target.yml`, joue sur macOS et sur Windows, que `ci.yml` ne compile pas, `cargo clippy --all-targets`, `cargo test` et le banc des services natifs. Il part sur chaque pull request, les runners hébergés étant gratuits pour un dépôt public, et se relance à la main par `workflow_dispatch`. Un test qui ne peut pas tourner sur l'un de ces runners dit pourquoi dans sa propre raison d'exclusion, `#[cfg_attr(windows, ignore = "…")]` par exemple, jamais par une exclusion dans le workflow. Seul ce qui ne compile pas sur une cible, ou un banc que `--ignored` lancerait quand même, se retire par `#[cfg]`, avec un commentaire qui dit pourquoi.

Rust, depuis `src-tauri/` : `cargo check`, `cargo test`, `cargo clippy`, `cargo fmt --check`.

Frontend : `vp exec tsc --noEmit`, `vp run lint` et `vp run lint:fix`, `vp run format` et `vp run format:check`.

`vp exec tsc --noEmit` ne couvre que le projet racine, qui exclut les fichiers de test. Les autres projets TypeScript ont chacun leur commande : `vp run typecheck:tests` pour `src/**/*.test.ts(x)`, `vp run typecheck:scripts` pour `scripts/`, `vp exec tsc -p tsconfig.node.json --noEmit` pour `vite.config.ts`, `vp run typecheck:e2e` pour `e2e/`. La CI lance les cinq.

Bun n'est jamais appelé directement : passer par `vp exec bun …` (par exemple `vp exec bun scripts/setup-binaries.ts`, `vp exec bun test`), ou `bunx` pour exécuter le binaire d'un package. Le runtime Bun reste nécessaire aux scripts qui utilisent les APIs `Bun.*` et aux tests `bun:test`.

Une seule exception, l'**amorçage des dépendances** : les workflows GitHub Actions, juste après `setup-bun`, et `scripts/prerequisites.sh` appellent `bun install --frozen-lockfile`, parce que `vp` vit dans les dépendances que cette commande installe et n'existe pas encore à ce moment. `bunx vite-plus` ne contourne rien, le package exposant `vp` et `vpr` et non un binaire de son propre nom. Tout ce qui suit l'installation passe par `vp`, et cette exception ne vaut que pour cette étape.

L'agent peut lancer le serveur de développement et les builds, `vp dev`, `vp run tauri dev` et `vp run tauri build` compris. Les deux premières ne rendent pas la main tant que l'app tourne : les lancer en arrière-plan.

## Tests du front

Tout ce qu'un rendu ou un comportement demanderait de vérifier à l'œil doit être un test. Deux
couches, dans cet ordre.

Les états dérivés descendent en fonctions pures dans `src/lib/`, testées en `bun:test` comme les
autres modules de ce dossier : quelles lignes s'affichent, quel panneau se ferme, quel ton porte un
indicateur.

Le reste se monte avec Testing Library et happy-dom, enregistrés par les preloads que `bunfig.toml`
déclare. Un composant dans un fichier de route n'est pas importable : le déplacer dans
`src/components/` fait partie du travail de test. Les aides communes vivent dans `src/test/`,
`renderWithProviders` et `testQueryClient` en tête.

Le montage d'un arbre vivant suit trois règles, chacune mesurée :

- `mockCommands` de `@/bindings` répond aux commandes, et `clearMocks` en `afterEach` : rien ne doit
  atteindre un vrai backend, et un mock resté debout répondrait au test suivant. Chaque réponse est
  typée par le backend, et une commande sans réponse déclarée échoue : déclarer celles que le test
  déclenche, sans réponse par défaut. Les commandes des plugins se déclarent ensuite par
  `mockPlugins` de `src/test/plugins.ts`. Le lint refuse `mockIPC` partout, et `mockCommands` hors
  des tests, pour que le build livré n'embarque aucun mock.
- Le `QueryClient` prend `staleTime: Infinity` et ses données semées par `setQueryData`. Ne jamais
  couper les queries par `enabled: false` sous un arbre monté : une query désactivée ne suit plus
  le cache, donc une écriture ultérieure n'atteint jamais l'arbre, et un test qui simule un tour de
  polling passe au vert sans rien prouver. Sous un rendu statique, où rien n'a à atteindre l'arbre
  après coup, `enabled: false` reste correct.
- Une mise à jour qui ne vient pas d'un gestionnaire d'événement, écriture dans le cache ou mutation
  résolue, s'attend par `waitFor`, jamais par une assertion synchrone qui passerait avant elle.

Quatre pièges attrapés. `toContain("disabled")` est un faux ami, le mot vivant dans les classes
Tailwind : viser l'attribut rendu. Un faux objet de type généré doit être complet, donc typé par le
type généré lui-même. Un `rerender` qui reçoit le même élément React ne re-rend rien. Et un matcher
qui échoue sur un élément du DOM, `expect(élément).toBeNull()` par exemple, coûte environ 4,5 s, Bun
formatant tout le nœud happy-dom dans son message : dans un `waitFor`, dont le premier tour échoue
par construction, il mange le timeout de 5 s d'un test. Attendre une disparition par
`waitForElementToBeRemoved`, et ne passer à `expect` dans un `waitFor` qu'un booléen ou un nombre.

Le bout en bout vit dans `e2e/`. Une suite WebdriverIO y pilote un build de debug de l'app, d'un
premier lancement sur une machine qui n'a jamais vu Fadogen jusqu'à chaque écran de la barre
latérale, chaque commande du backend répondue pour de vrai. Le build porte la feature `webdriver`, qui
embarque le serveur WebDriver de `tauri-plugin-wdio-webdriver` : le même sur les trois plateformes,
WKWebView n'en ayant pas d'autre. Le workflow End-to-end, `.github/workflows/e2e.yml`, joue la suite
sur chaque pull request sous Linux, Windows et macOS et dépose en artefact une capture de chaque
écran : c'est là qu'on relit l'interface d'une plateforme. La suite écrit les données, le trousseau,
le magasin de confiance et les fichiers de shell de l'utilisateur, aussi `e2e/wdio.conf.ts` refuse
de partir sans `FADOGEN_DISPOSABLE_E2E=1`, que seul un runner jetable pose. Aucun build livré ne
porte ce serveur : `src-tauri/src/app/mod.rs` refuse la feature hors `debug_assertions`, et le
workflow vérifie que le graphe par défaut ne résout pas la crate. Un nouvel écran de la barre
latérale entre dans la liste `SCREENS` de `e2e/specs/first-launch.e2e.ts`, avec le titre de sa
barre d'outils et un texte de son contenu au premier lancement, que la suite attend avant la
capture. Le consentement de l'OS à la confiance de l'autorité locale est donné à la place de
l'utilisateur sous Linux, par une règle polkit, et sous Windows, par un observateur qui ne répond
qu'à une autorité Fadogen. Sous macOS, aucun runner ne peut répondre : le droit de confiance du
domaine User revient au propriétaire de la session, dont le mot de passe n'est ni publié ni
réinitialisable. Le build `webdriver` y laisse donc cette confiance à un vrai utilisateur, et la
suite vérifie que l'app rapporte l'autorité comme encore à installer : la confiance macOS n'a
aucune preuve de bout en bout. Sous Linux, le build `webdriver` n'ouvre le Proxy local que sur
`127.0.0.1` : certains runners tiennent déjà `127.0.0.2:443` pour le proxy de GitHub, que la suite
laisse en place.

## Fichiers générés

`src/bindings.ts` (tauri-specta) et `src/routeTree.gen.ts` (TanStack Router) sont produits par l'outillage au démarrage de l'app. Ils convergent d'eux-mêmes et toute édition manuelle est écrasée : laisser le générateur faire.

Pour régénérer `bindings.ts` sans lancer l'app, le test `error::tests::typescript_export_terminates` (`src-tauri/src/error/tests.rs`) appelle le même `build_specta_builder().export(...)` que `run()`. Pointer temporairement son chemin d'export vers `../src/bindings.ts`, lancer `cargo test typescript_export_terminates` depuis `src-tauri/`, puis rétablir le test. La sortie est identique à celle de l'app.

## Conventions

- **Prose** : pas de tiret cadratin ni de demi-cadratin, et pas de parenthèse en substitut, dans
  aucun texte du dépôt, commentaires et messages de commit compris. Si une idée demande d'être
  séparée, finir la phrase, mettre une virgule ou un deux-points. Une plage numérique prend un trait
  d'union. Les seuls fichiers laissés tels quels sont les migrations, dont sqlx vérifie une somme de
  contrôle qu'un commentaire réécrit casserait sur toute base existante, et les fichiers générés, qui
  suivent leur source.
- **Clippy strict** : corriger le code plutôt que poser un `#[allow(clippy::...)]`.
- **Pas de rétrocompatibilité** : l'app n'est pas en production. Écrire directement le schéma et le code voulus, sans code de migration de données ni fallback.
- **Commentaires** : en anglais, décrivant le code tel qu'il est. Le code porte le reste.
- **Erreurs frontend** : tout nouveau `kind` d'`AppError` doit être mappé dans `translateAppError` (`src/lib/utils.ts`), sinon l'UI affiche `{{detail}}` brut.
- **Scroll (WebKit Tauri macOS)** : scroll natif `overflow-y-auto` sur le flex-item + `max-h`, pas de ScrollArea Base UI dans un flex.

## Architecture

Frontend : React 19, TypeScript, Vite, TailwindCSS 4, shadcn/ui.
Backend : Rust, Tauri 2, SQLite (sqlx), Tokio.

`src-tauri/src/` suit une découpe hexagonale :

- `commands/` : handlers Tauri, seul pont entre l'UI et le domaine.
- `domain/` : logique métier, sans aucune dépendance Tauri.
- `infra/` : couche technique (db, http, download, paths, keychain, pkexec).
- `app/` : bootstrap, lifecycle, tray, fenêtre.
- `shared/` : constantes et `EventEmitter`.
- `state.rs` : `AppState` et ses sous-structs. `error.rs` : `AppError` unifié.

Le domaine n'importe jamais Tauri : il émet ses événements via le trait `EventEmit`, dont `tauri_emitter()` (`lib.rs`) fournit l'implémentation concrète.

## Agent skills

### Issue tracker

Les issues vivent dans les GitHub Issues du dépôt (`fouteox/fadogen-app`), via la CLI `gh`. Voir `docs/agents/issue-tracker.md`. Labels de triage canoniques : `needs-triage`, `needs-info`, `ready-for-agent`, `ready-for-human`, `wontfix`.

### Domain docs

Dépôt single-context : `CONTEXT.md` + `docs/adr/` à la racine. Voir `docs/agents/domain.md`.

### Provisioning serveur

Avant de toucher au provisioning (Ansible, SSH, firewall nftables, cloudflared, rôles de `src-tauri/ansible/`), lire `docs/agents/provisioning.md` : invariants anti-lockout et pièges d'exploitation.
