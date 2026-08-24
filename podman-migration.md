# Migration Swarm/Traefik/Docker → Podman rootless + Quadlet + Caddy — Cadrage

> **Statut : cadrage / aide à la décision. Aucune implémentation ici.** Le but est de
> juger l'ampleur du refactor avant de s'engager. Tout ce qui est marqué _« à valider »_
> n'est pas certifié (cf. principe « sans inventer ») et doit être éprouvé en réel.

> ## 🔄 Révision du 2026-08-22 — les faits ont été établis, plusieurs décisions changent
>
> Ce document a été rédigé **avant** toute vérification contre les sources primaires et
> avant tout test réel. Trois campagnes ont eu lieu depuis, dont une **sur machine
> réelle**, et leurs résultats sont consignés dans trois documents compagnons à la racine :
>
> - **`podman-disponibilite-os.md`** — disponibilité de Podman par OS, sources amont.
> - **`podman-lerd-integration.md`** — comment le projet voisin Lerd gère son binaire Podman.
> - **`podman-orchestration-dev-local.md`** — orchestration du dev local sans compose,
>   **volets §F, §G et §H = tests réels sur macOS**, jusqu'à une configuration qui fonctionne.
>
> **Ce qui change ici** : la **décision #7 est révisée** (plus de `podman compose`), la
> **décision #1 est confirmée empiriquement**, et l'issue #27119 invoquée par la #7 **ne dit
> pas ce qu'on lui faisait dire**. Le détail est au **§11**, en fin de document, qui fait
> foi sur tous les points qu'il traite.

> ## ⚠️ Ce que cette migration NE résout PAS (point #3)
>
> Passer en **Podman rootless** réduit le **rayon de souffle de l'identité `deploy`**
> (plus de groupe `docker` = root-équivalent via évasion bind-mount). **Mais ça ne
> change RIEN au fait que le blob d'équipe livre à _tout membre_ :**
>
> - `Server.admin_private_key` → SSH `admin` + **NOPASSWD sudo = root** → `useradd`, etc. ;
> - `Server.managed_private_key` → identité `deploy`.
>
> Donc **« tout membre = root sur l'infra » PERSISTE via `admin` + sudo**, indépendamment
> du moteur de conteneurs. Le vrai moindre-privilège **par membre** reste le chantier
> **CA SSH + certificats courts par membre** (déjà fléché dans `PROVISIONING.md`,
> prévu **plus tard**). Cette migration et la CA SSH sont **complémentaires, pas
> substituables** : Podman ferme l'escalade `deploy`/docker, la CA SSH ferme l'accès
> humain/membre et permet la révocation granulaire.

---

## 0bis. Mise au point « spin »

> **Clarification de vocabulaire, à lire avant le §1.** Le nom de produit cible est
> **Spin** (fusion avec serversideup/spin, cf. `CLAUDE.md`), mais cette migration ne
> dépend d'**aucun composant serversideup**. Il faut dissocier trois choses qui portent
> le mot « spin » :

- **Le CLI `spin` de serversideup n'existe NI dans le bundle, NI dans le code.** Une
  recherche exhaustive ne trouve qu'**une seule mention en prose** dans `CLAUDE.md`
  (« le nom final sera **Spin** »). Aucun binaire `spin`, aucun appel, aucune dépendance.
  La stack actuelle n'emprunte donc rien à serversideup/spin.
- **Le binaire `spin-shim` bundlé est le routeur de versions « maison »** (remplaçant
  PVM/NVM) du **mode natif local** — il aiguille `php`/`node`/etc. vers la bonne version
  installée. Il est **orthogonal à cette migration** : il vit côté desktop, mode natif,
  et **ne touche ni au serveur, ni au conteneur, ni au proxy**. La migration Podman ne le
  modifie pas.
- **La stack Swarm + Traefik est faite main**, pas du code serversideup : des rôles
  `geerlingguy.*` (pip/security/ntp/firewall/docker) **+ un rôle `traefik` custom**
  (Swarm init, overlay `proxy`, `docker_config`/`docker_secret`/`docker_stack`, templates
  Jinja). Le « moteur » à retirer est donc **la stack serveur de l'utilisateur**, pas une
  brique tierce.

> **Conséquence de cadrage** : cette migration **supprime la stack serveur de
> l'utilisateur lui-même** (rôle `traefik` custom + `geerlingguy.docker`), pas une
> dépendance serversideup, et **ne touche pas à `spin-shim`** (mode natif local, hors
> périmètre). Le seul recouvrement « local » possible est l'abstraction moteur Rust du
> mode Docker desktop — **différable** et traité au §10(c)/(e).

---

## 1. Pourquoi (rappel court)

- **Docker Swarm est en maintenance** (talent pool en déclin) — instinct de départ validé
  par l'état de l'art 2026.
- **Podman + Quadlet** = pattern recommandé 2026 pour un **host mono-nœud** : daemonless,
  rootless, systemd-natif, 0 overhead à vide ; **supprime le besoin d'un orchestrateur
  séparé**.
- **Unification proxy** : Caddy est déjà le proxy du **mode natif local**. Le passer côté
  serveur unifie « natif local → conteneur local → VPS » sous **un seul proxy + une seule
  logique de génération de config**.
- **k8s/k3s = hors sujet ici** : la topologie est **single-node par VPS** (un tunnel
  Cloudflare par serveur, pas d'ingress multi-nœud), donc le clustering n'a jamais été
  nécessaire. k3s seulement si la roadmap introduit un jour du vrai multi-nœud / l'écosystème
  k8s.

## 2. État actuel (le « depuis »)

**Serveur (mode Docker) :**

- Provisioning Ansible : `geerlingguy.docker` (user `deploy` dans le groupe `docker`),
  `geerlingguy.firewall`, playbooks `prepare-ssh.yml` → `[cloudflare-tunnel.yml]` →
  `provision-server.yml` (durcissement + **Docker Swarm init** + Traefik).
- Reverse proxy = **Traefik en conteneur** (rôle `traefik`), provider **Docker** (labels),
  `1/1` via Swarm, ACME **DNS-01** multi-resolver (`Server.traefik_dns_providers`, codes
  lego ; secret token en fichier 0600).
- Identités : `deploy` (docker-only) / `admin` (clé, **NOPASSWD sudo, jamais root**).
- Ingress : direct `22/80/443`, **ou** **tunnel Cloudflare** (port public fermé, TLS au edge,
  Traefik sert du HTTP nu).

**Local (app desktop, 3 OS) :**

- Abstraction **`DevMode::Native` vs `DevMode::Docker`**.
- Mode natif : **Caddy** + PHP-FPM/CGI… (domaines locaux **HTTPS via CA interne**).
- Mode Docker : **Traefik en conteneur** (`spin-traefik`), lancé par
  `docker compose -f compose.traefik.yaml up -d`, découverte par **labels** sur
  `spin-network`. **Le binaire `docker` est codé en dur** (`silent_async_cmd("docker")`).

## 3. Cible (le « vers »)

- **Moteur** : Podman **rootless** (user `deploy`), **Quadlet** (units systemd par projet)
  côté serveur ; `podman` CLI côté dev. **Plus de Swarm.**
- **Proxy** : **Caddy** qui bind `80/443`, **Caddyfile généré par projet**, **CA interne**
  en local / **ACME (HTTP-01 ou DNS-01)** en prod. Sert du HTTP nu derrière un tunnel
  Cloudflare (comme Traefik aujourd'hui).
- **Lifecycle** : systemd (restart, boot, logs journald) remplace le rôle « garder vivant »
  de Swarm.

## 4. Chantiers (découpage pour estimer l'ampleur)

### A. Provisioning Ansible — moteur (serveur)

- Remplacer `geerlingguy.docker` → **install Podman** + `podman-docker` (shim `docker`
  optionnel) + **`subuid`/`subgid`** pour `deploy` + **`loginctl enable-linger deploy`**
  (les units systemd `--user` survivent à la déconnexion).
- **Retirer le `docker swarm init`** et toute la logique Swarm de `provision-server.yml`.
- **Répertoire Quadlet** : `~deploy/.config/containers/systemd/`.
- **Réseau** : `podman network` (netavark). ⚠️ **`pasta`** est le backend rootless par
  défaut depuis Podman 5 → **vérifier la préservation de l'IP source client** (X-Forwarded-For)
  jusqu'à l'app _(à valider)_.
- **Firewall** (`geerlingguy.firewall`) : conservé pour le durcissement ; mais la fermeture
  des ports doit cohabiter avec le binding `80/443` de Caddy (cf. §B + le piège « ESTABLISHED
  survit » déjà géré pour le tunnel).
- **Secrets** : remplacer les `docker secret`/Swarm par **`podman secret`** ou
  **systemd credentials** ou fichiers 0600 (le pattern fichier-0600 existe déjà).
- **Build d'images** : `podman build`/`podman pull` (compatible Dockerfile).

### B. Reverse proxy Traefik → Caddy

- **Génération du Caddyfile par projet** (tu génères déjà des Caddyfile en natif local →
  **réutiliser la logique**). Forme illustrative :
  ```caddyfile
  app.example.com {
      reverse_proxy localhost:8080   # port haut publié par le conteneur Podman du projet
  }
  ```
- **Binding 80/443** (le point dur du rootless — **une décision à trancher**, cf. §7) :
  | Option                                                                         | Mécanisme                 | Note                                                              |
  | ------------------------------------------------------------------------------ | ------------------------- | ----------------------------------------------------------------- |
  | Caddy **conteneur rootless** + `sysctl net.ipv4.ip_unprivileged_port_start=80` | 1 ligne, persistant       | abaisse la frontière **pour tout le système**                     |
  | **Caddy sur l'hôte** (binaire) + `setcap cap_net_bind_service`                 | proxy natif → conteneurs  | « moins fiable » selon la doc, surtout avec `pasta` _(à valider)_ |
  | `firewalld`/`iptables` **forward 80→8080**                                     | garde la frontière kernel | root requis une fois                                              |
  | Caddy **conteneur rootful** (proxy seul root, apps rootless)                   | pragmatique               | réintroduit un conteneur root (mais **seulement** le proxy)       |
- **ACME** :
  - **HTTP-01** si `80/443` publics (cas sans tunnel) ;
  - **DNS-01** (équivalent de `traefik_dns_providers`) → **Caddy a besoin des plugins DNS
    compilés** (`xcaddy` + `caddy-dns/cloudflare`, etc.) → **build d'un Caddy custom**
    (binaire/image) embarquant les providers visés. **Chantier réel** _(à cadrer : quels
    providers, build pipeline)_.
  - **Tunnel Cloudflare** : Caddy sert du **HTTP nu** sur une socket/loopback, `cloudflared`
    route vers lui (TLS au edge) — même modèle que Traefik aujourd'hui.
- **Local** : Caddy **CA interne** déjà en place pour les domaines `*.test` HTTPS → rien à
  réinventer.

### C. Units de déploiement par projet (Quadlet)

- Générer une **`.container` Quadlet** (ou un **pod** `.kube`) par projet, remplaçant
  `docker service`/compose. Forme illustrative :
  ```ini
  # ~deploy/.config/containers/systemd/projet-x.container
  [Container]
  Image=localhost/projet-x:latest
  PublishPort=8080:80
  Network=spin.network
  [Service]
  Restart=always
  [Install]
  WantedBy=default.target
  ```
- `systemctl --user daemon-reload && systemctl --user start projet-x` (orchestré par l'app
  via SSH `deploy`).
- **Logs** : journald (`journalctl --user -u projet-x`) au lieu de `docker logs`.

### D. Abstraction moteur côté app (Rust)

- Remplacer le **`"docker"` codé en dur** (`silent_async_cmd("docker")`,
  `services/traefik/manager.rs`, `tunnel.rs`, etc.) par un **runtime configurable**
  (`docker` | `podman`) + équivalents `compose`/Quadlet.
- **Génération** : Quadlet units + Caddyfile (au lieu de compose + labels Traefik).
- Adapter la **découverte** (`tunnel.rs` inspecte les labels `traefik.*` sur `spin-network`)
  → si on passe en Caddyfile généré, la « découverte » devient **« lire la config générée »**
  (plus simple, déterministe).

### E. Dev local (3 OS)

- Mode Docker → **Podman**. Sur **Mac/Windows, Podman = une VM** (`podman machine`,
  WSL2 sur Windows), comme Docker Desktop → le bénéfice **rootless/sécurité est surtout
  côté VPS**, pas sur la machine du dev.
- **Quadlet = Linux/systemd uniquement** → côté **serveur**. En dev, on pilote via `podman`
  CLI ; le **mode natif** reste l'option la plus légère (zéro conteneur).
- ~~**Compat 100 % multi-OS NON garantie**~~ — **🔄 partiellement levé le 2026-08-22 (§11.2)** :
  macOS est **validé en réel**, sur les deux providers (`libkrun` et `applehv`), en **rootful
  comme en rootless**, jusqu'au boot à froid et à la publication du port 80. **Windows/WSL2
  reste entier**, faute de machine de test.

### F. Rollout

- **Pré-prod, règle projet « pas de code de migration/fallback »** → **cutover propre**,
  pas de migration de données.
- Les serveurs déjà provisionnés en Swarm seraient **re-provisionnés** sur la nouvelle
  stack (ou détruits/recréés) — pas de chemin de bascule in-place à coder.

## 5. Parité fonctionnelle Traefik → Caddy (à vérifier)

| Fonction Traefik actuelle               | Équivalent Caddy                     | Risque                       |
| --------------------------------------- | ------------------------------------ | ---------------------------- |
| Routage par hostname                    | `site { reverse_proxy … }`           | faible                       |
| ACME HTTP-01                            | natif                                | faible                       |
| ACME **DNS-01** multi-provider (`lego`) | plugins `caddy-dns/*` (build custom) | **moyen** (build)            |
| Wildcard certs                          | DNS-01 → ok                          | moyen                        |
| HTTP nu derrière tunnel CF              | Caddy HTTP sur loopback              | faible                       |
| Middlewares (auth, headers, redirECTs)  | directives Caddyfile                 | à recenser projet par projet |
| Découverte dynamique (labels)           | **non nécessaire** (config générée)  | faible (simplification)      |

## 6. Pièges connus (recherche)

- **Rootless `<1024`** : choisir UN mécanisme (§B) ; ne pas mélanger.
- **`pasta` (Podman 5)** : IP source client / X-Forwarded-For à vérifier pour les logs/app.
- **Caddy DNS-01** : nécessite un **Caddy custom** (plugins compilés) → pipeline de build.
- **Quadlet ≠ portable** : Linux/systemd only ; le dev Mac/Win passe par `podman` CLI/VM.
- **`linger`** obligatoire pour que les units `--user` de `deploy` tournent hors session SSH.
- **Secrets** : pas de `docker secret` Swarm → `podman secret`/systemd-creds/fichiers 0600.

## 7. Décisions à trancher (avant tout code)

1. **Binding 80/443** : `sysctl` vs Caddy-hôte `setcap` vs `forward` vs proxy-conteneur-rootful ?
   (recommandé : **proxy sur l'hôte** ou **forward**, pour garder la frontière kernel.)
2. **Caddy sur l'hôte (binaire natif)** vs **Caddy en conteneur rootless** ? (l'hôte unifie
   avec le mode natif local et simplifie le 80/443 ; le conteneur unifie l'outillage.)
3. **Unification totale sur Caddy** (serveur + local) **ou** garder Traefik côté serveur et
   Podman seulement comme moteur ? (l'unification Caddy est plus cohérente mais c'est le plus
   gros chantier — réécriture du proxy serveur + DNS-01.)
4. **DNS-01** : quels providers embarquer dans le Caddy custom ? build maison (`xcaddy`) ou
   image préconstruite ?
5. **Quadlet `.container` par projet** vs **`.kube` (pods)** vs **podman-compose** ?
6. **Secrets** : `podman secret` vs systemd-creds vs fichiers 0600 ?

## 8. Ampleur estimée (qualitative)

| Chantier                                                            | Taille  | Commentaire                                       |
| ------------------------------------------------------------------- | ------- | ------------------------------------------------- |
| A. Ansible moteur (podman/subuid/linger/Quadlet dir, retrait Swarm) | **M**   | réécriture du rôle docker→podman                  |
| B. Proxy Traefik→Caddy (génération + 80/443 + ACME DNS-01 build)    | **L**   | le plus gros, surtout DNS-01 + parité middlewares |
| C. Units Quadlet par projet                                         | **M**   | génération + cycle systemd                        |
| D. Abstraction moteur côté app (Rust) + génération config           | **M/L** | dé-hardcoder `docker`, générer Quadlet+Caddyfile  |
| E. Dev 3 OS (Podman + VM Mac/Win)                                   | **M**   | + validation par OS (non garantie)                |
| F. Rollout (cutover, re-provisioning)                               | **S**   | pré-prod, pas de migration                        |

→ **Globalement L** (gros refactor serveur + abstraction app), dont le **cœur de risque
est le proxy (B)** : ACME DNS-01 via Caddy custom et la parité Traefik. Le moteur (A/C)
est du travail balisé. L'abstraction app (D) conditionne aussi le mode Docker local.

## 9. Rappel final

Ce refactor **améliore la sécurité côté serveur** (fin de l'escalade `deploy`/docker = root)
et **simplifie l'orchestration** (Quadlet vs Swarm). Il **ne résout pas** le point #3
(« tout membre = root via `admin` + sudo dans le blob ») → **CA SSH + certificats courts
par membre, prévu plus tard**. Séquencer les deux indépendamment ; ni l'un ni l'autre ne
bloque l'autre.

## 10. Revue exhaustive des changements (cible Podman 6, sans rétrocompat)

> **Cible assumée : Podman 6 uniquement.** Aucune prise en charge de Podman < 6 n'est
> prévue (cohérent avec la règle projet « pas de migration/fallback », pré-prod). Les
> serveurs existants sont **re-provisionnés** sur la stack 6, jamais migrés in-place.
> Tout `à valider` ci-dessous doit être éprouvé sur la **version 6.0.x exacte** déployée.

### Décisions arrêtées (passage de revue)

> Les arbitrages du §7 sont désormais **tranchés**. Ce bloc fait foi : les sous-sections
> (a)–(f) et l'Ampleur ci-dessous en découlent. (Numéros = registre de décisions.)

1. **#1 — Ports privilégiés 80/443** — ✅ **CONFIRMÉE EMPIRIQUEMENT LE 2026-08-22** (§11.3) :
   en rootless, le bind sur 80 échoue avec un message qui recommande **exactement** ce réglage,
   et après application le port répond depuis l'hôte, le sysctl **persistant au redémarrage**.
   Pour le proxy **conteneurisé** exposé **en direct**,
   `PublishPort` + **`sysctl net.ipv4.ip_unprivileged_port_start=80`** (one-time, persisté
   `/etc/sysctl.d/`). **`setcap` est PROSCRIT** (cassé sous `pasta`/userns en Podman 5/6 —
   _à valider sur la 6.0.x exacte_). **Derrière un tunnel Cloudflare : aucun port hôte**, le
   sujet disparaît. Abandonne la voie `CAP_NET_BIND_SERVICE` (qui ne valait que pour le
   binaire-hôte).
2. **#2 — Caddy** : tourne en **conteneur rootless via Quadlet** sur le serveur (**pas** un
   binaire hôte). Inverse les recos #1/#2 antérieures.
3. **Suivi #5 — cloudflared** : tourne **aussi** en **conteneur rootless Quadlet**, sur le
   **même réseau proxy** que Caddy — remplace le service hôte apt
   (`cloudflared service install`).
4. **#13 — Secrets (SOTA vérifiée)** : **`podman secret` driver `file`** (défaut) + Quadlet
   **`Secret=…,type=env`** pour le **token d'API DNS** _et_ le **token de tunnel cloudflared**
   (Caddy ne lit que `{env.X}`, cloudflared `TUNNEL_TOKEN`). Provisioning via
   **`containers.podman.podman_secret`** (`become_user: deploy`, **`no_log: true`**,
   `skip_existing: true`), **matériel sourcé d'Ansible Vault / sops-age**, jamais dans l'unit /
   l'image / git. **Rotation** : `force: true` (rm+recreate) + handler `systemctl --user
restart`. `pass`/Vault/`systemd-creds` = **surdimensionnés** ici. Remplace le pattern
   0600/binaire-hôte (cf. §e #3).
5. **#14 — Build Caddy custom** : **image multi-stage** (`FROM caddy:builder` →
   `xcaddy build --with caddy-dns/*` → `FROM caddy`), **versions épinglées / immuable** ;
   volumes **`/data`** et **`/config`** persistés. Image **stock `caddy`** suffisante
   **derrière tunnel** ; image custom requise **uniquement** pour l'exposition directe (DNS-01).
6. **#15/#18 — Traefik supprimé ENTIÈREMENT**, **serveur ET local**. Le mode Docker local →
   **Caddy + conteneurs podman par projet**. `git rm` : `traefik/manager.rs`,
   `traefik/tunnel.rs`, `templates/compose.traefik.yaml`, `traefik.yaml`, `tls.yaml`.
   Découverte par labels → **lecture du Caddyfile généré** (réutilise `caddy::generate`, #16).
7. **#5 — Orchestration** : ~~**Quadlet est server-only**~~ … ~~**DEV = `podman compose`**~~.
   **🔄 RÉVISÉE LE 2026-08-22, VOIR §11.1.** Les deux prémisses sont tombées : `podman compose`
   **ne fournit aucun binaire compose** (c'est un wrapper sur `docker-compose`/`podman-compose`
   externe), et **Quadlet fonctionne dans la VM `podman machine`**, ce qui a été **testé en
   réel** jusqu'au boot à froid. L'issue #27119 citée ici **ne porte pas sur ce sujet**
   (cf. §11.4). Nouvelle position : **Quadlet des deux côtés**, un seul format, deux canaux de
   livraison. La part partagée reste la **couche génération** + `caddy::generate` (cf. §f),
   qui n'est pas remise en cause.
8. **#11 — Renommage `traefik_dns_providers` → `dns_providers`** : **décidé** (« une
   évidence »). Cutover propre (pré-prod, « no migration ») ; touche `model.rs`/repo/blob/sync
   - régén. bindings.
9. **#14/#16 — Modèle de déploiement unique → deux émetteurs** (Quadlet prod + compose dev) :
   **confirmé best practice** (geste DRY canonique, cf. §f) → **adopté**. `podlet` en bootstrap
   one-shot uniquement ; `.kube`/`kube play` = fallback k8s **non retenu**.
10. **#A — Firewall (SOTA vérifiée)** : le **rootless n'inscrit AUCUNE chaîne hôte** (le
    problème « docker reprogramme iptables » est **rootful-only** → la task de restart est bien
    supprimée, aucun équivalent podman requis). Derrière tunnel : **default-deny inbound + SSH**
    (ou **rien** si SSH tunnelé). SOTA = **petit ruleset `nftables` déclaratif** (ou `firewalld`
    si intégration podman / rootful future) ; **`geerlingguy.firewall` (iptables-direct) =
    legacy** (marche dans ce cas étroit via le shim `iptables-nft`, tables séparées de `inet
netavark`, mais déconseillé à terme). Règles d'or : jamais `nft flush ruleset` global,
    jamais FORWARD policy DROP (cf. §e #9).

### (a) Podman 6 — ce qui change et les pièges

**Statut de version.** Podman **v6.0.0 stable** a été publié le **2026-06-24** (tag GitHub
`v6.0.0`, `containers/podman`), RC1 le 2026-06-12. La ligne 5.x continue en parallèle
(dernier patch **v5.8.4** le 2026-06-26), donc 5.x **n'est pas EOL** immédiatement. Au
2026-06-28, la 6.0 a **~4 jours** → **brand-new : épingler un `6.0.x` précis et relire le
CHANGELOG avant tout bump** _(à valider)_. Le chemin de module Go a bougé
(`github.com/containers/podman/v5` → `go.podman.io/podman/v6`). Stack compagnon requise :
**Buildah 1.44.0, Skopeo 1.23, Netavark+Aardvark-dns 2.0.0, common 0.68.0, Go ≥ 1.25**.
Fedora ne le mettra par défaut qu'en **F45** (~nov. 2026) ; sur un VPS non-Fedora, installer
le paquet 6.0.x upstream du distro et confirmer `podman --version` _(à valider selon distro)_.

**Breaking changes pertinents pour cette migration :**

| Changement 6.0                                                                                                       | Impact ici                                                                                                                                                                                                                                                                                                                                                                                                                         |
| -------------------------------------------------------------------------------------------------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| **slirp4netns supprimé** → `pasta` seul stack réseau rootless                                                        | s'assurer que le paquet **`passt`** est installé par le rôle `podman` ; tout `--network=slirp4netns` ou script y référant casse. `pasta` était déjà le défaut en 5.x → impact faible au-delà du paquet                                                                                                                                                                                                                             |
| **`--network-cmd-path` retiré** (option slirp4netns)                                                                 | aucun usage attendu ici ; à vérifier qu'aucun var Ansible ne l'injecte                                                                                                                                                                                                                                                                                                                                                             |
| **cgroups v1 non supporté** → hôte **cgroups v2** obligatoire (défaut sur distros récents)                           | vérifier `mount \| grep cgroup2` sur l'image VPS _(à valider selon provider d'image)_                                                                                                                                                                                                                                                                                                                                              |
| **Backend iptables retiré** → **netavark exige nftables** sur l'hôte                                                 | **Résolu (cf. §e #9)** : le rootless **n'inscrit aucune chaîne hôte** (problème « reprogramme iptables » = **rootful-only**) ; netavark crée une table native **séparée** `inet netavark` qu'un flush `geerlingguy.firewall` ne touche pas (shim `iptables-nft`). Mais iptables-direct = **legacy** → **SOTA : remplacer `geerlingguy.firewall` par un ruleset `nftables` déclaratif** (ou `firewalld`) _(à valider selon distro)_ |
| **CNI retiré** → netavark obligatoire (netavark+aardvark-dns 2.0.0)                                                  | aligné : on crée un réseau rootless netavark                                                                                                                                                                                                                                                                                                                                                                                       |
| **BoltDB retiré** → auto-migration vers **SQLite** au 1er démarrage 6.0                                              | **non concerné** : provisioning neuf (install Podman 6 direct, pas de base BoltDB pré-existante). À ne surveiller que si un VPS portait une install Podman ancienne — ce n'est pas le cas (on partait de Docker)                                                                                                                                                                                                                   |
| **Isolation réseau ON par défaut** (plus proche de Docker)                                                           | la joignabilité inter-conteneurs par défaut change → s'appuyer sur des units `.network` explicites / pods partagés pour le trafic cross-conteneur                                                                                                                                                                                                                                                                                  |
| **`podman quadlet install`** range désormais en **sous-répertoires par app** (plus de fichier `.app`)                | concerne quiconque parse/gère les quadlets installés ; sans incidence si on écrit les units à la main dans `~deploy/.config/containers/systemd/`                                                                                                                                                                                                                                                                                   |
| **`podman volume prune`** ne purge plus que les volumes **anonymes** par défaut (`--all` pour l'ancien comportement) | surveiller tout cron/script de nettoyage                                                                                                                                                                                                                                                                                                                                                                                           |
| **`{{json .Labels}}`** émet désormais `key=value` virgulé (plus une map JSON) ; filtres `volume ls` en **AND**       | ajuster tout scripting qui parse les labels                                                                                                                                                                                                                                                                                                                                                                                        |
| `podman machine` (Linux) monte les volumes VM via systemd ; recréation des machines                                  | **dev-only**, pas le VPS                                                                                                                                                                                                                                                                                                                                                                                                           |

**Nouveautés utiles** : `containers.conf` **`default_host_ips`** (IP de bind par défaut des
ports publiés), **`rootless_port_forwarder=pasta`** (expérimental, forwarding kernel-level),
IP statiques multiples (`ip=` répété), Quadlet `.volume` gagne `UID=`/`GID=`/`Options=` et
volumes anonymes via `Mount=` sans source, nouveaux chemins de recherche quadlet distro.
CVE-2026-57231 (fuite de var hôte via Env malformé) corrigée.

**Sources** :
`https://github.com/containers/podman/releases/tag/v6.0.0` ·
`https://github.com/containers/podman/blob/main/RELEASE_NOTES.md` ·
`https://fedoraproject.org/wiki/Changes/Podman6` ·
`https://docs.podman.io/en/latest/markdown/podman-systemd.unit.5.html` ·
`https://linuxiac.com/podman-6-0-lands-with-breaking-changes-amd-gpus-support/` ·
`https://byteiota.com/podman-6-migration-guide-breaking-changes/`

_Incertitudes notables_ : (1) la doc Quadlet complète n'a pu être chargée (HTTP 429) — les
détails de directives viennent du markdown brut `podman-systemd.unit.5.md` (= `latest`/main,
équivalent 6.0) à **spot-check sur la version installée** ; (2) « `podman compose` inchangé
en 6.0 » est **inféré** (aucun changement listé), non affirmé explicitement.

### (b) Ansible — plan fichier par fichier

> Le bundle est embarqué par `include_dir!` sur tout `ansible/` (`assets.rs`) : ajouter
> les rôles `podman`/`caddy` et supprimer `traefik` est **automatique côté Rust** (seul le
> test d'assertion bouge). `bootstrap.rs::ensure_roles` installe tout ce que liste
> `requirements.yml` → la collection `containers.podman` est récupérée sans code Rust.

| Fichier                                         | Actuel                                                                                                                                                             | Changement                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                | Taille |
| ----------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------ | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ------ |
| `requirements.yml:1-25`                         | collections `community.general`, `community.docker 5.2.1` ; roles `geerlingguy.{pip,security,ntp,firewall,docker 8.0.0}` ; commentaire « docker SDK »              | **Retirer** `community.docker` + `geerlingguy.docker`. **Ajouter** `containers.podman` (épingler ; voir note). **Garder** `community.general` (utilisé par `geerlingguy.ntp.timezone` + chemin ufw) + pip/security/ntp/firewall. Reformuler l'en-tête (plus de SDK Docker)                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                | **S**  |
| `provision-server.yml:11-19`                    | `pip_install_packages` = SDK Docker (`docker 7.1.0`) + `jsondiff 2.2.1`                                                                                            | Supprimer les 2 paquets pip (Podman = CLI, pas de SDK Python). Vider la liste / retirer la var. MàJ commentaire                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                           | **S**  |
| `provision-server.yml:23-26,40-42`              | commentaire deploy « docker-only » ; var `docker_users`                                                                                                            | Supprimer `docker_users` ; reformuler : `deploy` = Podman rootless (plus de groupe docker)                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                | **S**  |
| `provision-server.yml:94-99`                    | `roles:` finit par `geerlingguy.docker`                                                                                                                            | Remplacer par le **nouveau rôle local `podman`**. Ordre : pip → security → ntp → firewall → **podman**                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                    | **M**  |
| `provision-server.yml:101-114`                  | task « Restart Docker to reprogram iptables » (gated `is_reprovision`)                                                                                             | **Supprimer entièrement** : rootless Podman (Caddy/cloudflared en conteneurs rootless) n'inscrit pas de chaînes hôte → rien à reprogrammer après le rebuild firewall                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                      | **M**  |
| `provision-server.yml:116-127`                  | `import_role: traefik` (providers dérivés de `dns_providers`)                                                                                                      | Remplacer par `import_role: caddy`. Continuer à passer `providers` + `acme_email` (re-render idempotent)                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                  | **M**  |
| `roles/traefik/` (rôle entier)                  | `docker_swarm` init, overlay `proxy`, `docker_config/secret/stack`, `dns-provider.yml`, templates `traefik-compose/static.yaml.j2`, `vars/main.yml` (map env lego) | **`git rm -r`** tout le rôle. Le concept lego→env survit mais re-exprimé pour Caddy dans `roles/caddy/vars` (noms différents)                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                             | **L**  |
| `add-dns-provider.yml:33-36`                    | `role: traefik` + `providers` splitté                                                                                                                              | Re-pointer sur `role: caddy` (re-render Caddyfile/ACME + reload). Les `pre_tasks` asserts (dns_providers/provider_name/provider_token_file/acme_email) **inchangés**                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                      | **M**  |
| `prepare-ssh.yml:28-37`                         | commentaire : `deploy` reçoit « le groupe docker (ajouté par geerlingguy.docker) »                                                                                 | **Aucun changement structurel** (deploy + admin créés ici). Reformuler le commentaire : `deploy` = units Podman rootless. subuid/subgid/linger appartiennent au rôle `podman` (plus tard, sous `become`)                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                  | **S**  |
| `cloudflare-tunnel.yml` + `roles/cloudflared/*` | connecteur token-based (apt repo, `cloudflared service install`, systemd hôte)                                                                                     | **Réécrire en conteneur rootless** : déployer `cloudflared` comme **unit Quadlet `.container`** sur le **réseau proxy** partagé avec Caddy ; token via `podman secret` + `Secret=…,type=env` (`TUNNEL_TOKEN`). L'upstream devient le **HTTP nu de Caddy** (même réseau/loopback) ; l'ingress reste config edge (API Cloudflare)                                                                                                                                                                                                                                                                                                                                                                                                                                           | **M**  |
| `roles/podman/` (**nouveau**)                   | n'existe pas                                                                                                                                                       | Install podman (+ shim `podman-docker` optionnel) ; `/etc/subuid`+`/etc/subgid` pour `deploy` (idempotent) ; `loginctl enable-linger deploy` (gated `creates: /var/lib/systemd/linger/deploy`) ; dir Quadlet `~deploy/.config/containers/systemd` (0755) ; réseau rootless netavark (`containers.podman.podman_network` sous `become_user: deploy` + `XDG_RUNTIME_DIR`, ou un `.network` Quadlet). S'assurer du paquet **`passt`**                                                                                                                                                                                                                                                                                                                                        | **M**  |
| `roles/caddy/` (**nouveau**)                    | n'existe pas                                                                                                                                                       | Déployer Caddy en **conteneur rootless via Quadlet `.container`** (cf. §e) sur le **réseau proxy** ; `templates/Caddyfile.j2` (reverse_proxy par hostname vers les conteneurs projet ; ACME HTTP-01 si public, DNS-01 si `dns_providers`, HTTP nu loopback derrière tunnel) ; **`podman secret` + `Secret=…,type=env`** pour les tokens DNS (Caddy lit `{env.X}`) ; **image Caddy custom multi-stage** (`caddy:builder` → `xcaddy --with caddy-dns/*` → `caddy`, versions épinglées) requise **seulement en exposition directe** ; volumes `/data`+`/config` persistés ; **ports** : `PublishPort` + `sysctl …port_start=80` si direct, **aucun port** derrière tunnel. `vars/main.yml` = map env Caddy. Importé par `provision-server.yml` **et** `add-dns-provider.yml` | **L**  |

> **Note version `containers.podman`** : la dernière est **v1.20.2** (juin 2026). La
> génération Quadlet via les modules ressources (`state: quadlet`) existe depuis **v1.13.0**
> (Podman 4.4+) ; les modules natifs `podman_quadlet`/`_info` (**v1.19.0**) et
> `podman_quadlet_build` (**v1.20.0**) **exigent Podman 6.0+**. Cible Podman 6 → épingler
> **≥ 1.20.x** si on veut les modules natifs ; sinon la génération `state: quadlet` suffit
> et reste plus portable _(à valider : version_added exacte de `podman_quadlet_info`,
> page module en 429)_. **Pas de rôle `geerlingguy.podman`** (il n'existe pas ; sa version
> Docker ne fait que lister podman _en paquet à retirer_). L'approche mainstream = collection
> officielle `containers.podman` + **rôle d'install maison** (paquet + subuid/subgid + linger).

### (c) App Rust + frontend — plan fichier par fichier

> **Scoping fort.** Le provisioning exécute Ansible **on-target** (modules côté serveur) :
> aucun des ~12 littéraux `"docker"` codés en dur dans le Rust ne tourne contre le serveur.
> La migration **serveur seule ne touche PAS le frontend** ni l'abstraction moteur. Le bloc
> « Local desktop » ci-dessous n'est requis **que si** le mode `DevMode::Docker` local migre
> aussi vers Podman — sinon **différable**. `bindings.ts` est **auto-généré** (specta) :
> ne jamais l'éditer ; il se régénère après renommage Rust.

**Serveur (requis par la migration) :**

| Fichier                                                 | Actuel                                                                                                                                     | Changement                                                                                                                                                                                                                                               | Taille          |
| ------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------ | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | --------------- |
| `provisioning/assets.rs:47-48`                          | test : `paths…starts_with("roles/traefik/")`                                                                                               | Remplacer par `roles/caddy/` + ajouter `roles/podman/`. `bundle()` inchangé                                                                                                                                                                              | **S**           |
| `provisioning/service.rs:358-361`                       | reprovision injecte `is_reprovision="true"` + commentaire « restart Docker iptables »                                                      | **Supprimer** la var + commentaire (var morte sans la task supprimée)                                                                                                                                                                                    | **S**           |
| `provisioning/service.rs:32-38,286-288,306-314,322-324` | commentaires « docker-only deploy », « traefik role owns its files », « docker_config no-op », « re-applies … Docker/Swarm/Traefik »       | Reformuler vers le modèle Podman/Caddy. Les extra-vars `dns_providers`/`acme_email` **reportées verbatim** au rôle caddy                                                                                                                                 | **S**           |
| `provisioning/service.rs:264-316,318-375`               | `provisioning_vars` construit `dns_providers` (liste lego) → rôle traefik, `acme_email` ; reprovision gère is_reprovision                  | Re-cibler vers le rôle caddy ; drop `is_reprovision` ; `require_acme_for_existing_dns` (394-399) **inchangé** ; short-circuit tunnel **inchangé**                                                                                                        | **M**           |
| `provisioning/bootstrap.rs:74-79`                       | doc `ensure_roles` cite `community.docker`                                                                                                 | **Aucun changement de code** (installe ce que liste requirements). MàJ doc : mentionner `containers.podman`                                                                                                                                              | **S**           |
| `provisioning/output.rs:154-157` + `model.rs:6`         | test `task_label()` assert `TASK [geerlingguy.docker : …]` ; doc utilise le même exemple                                                   | MàJ fixture + exemple vers un rôle survivant (`containers.podman` / `geerlingguy.firewall`). **Pas de changement prod**                                                                                                                                  | **S**           |
| `commands/provisioning.rs:161-231`                      | `configure_server_dns_provider` : commentaires « Traefik DNS provider » ; construit vars + SecretFile `.dns-token` → `provider_token_file` | **Logique inchangée** (mêmes vars + token nourrissent caddy). Reformuler Traefik→Caddy. Vérifier le nom de var token côté plugin Caddy (cf. §d)                                                                                                          | **S**           |
| `domain/teams/model.rs:373` (+578/583)                  | `Server.traefik_dns_providers: Vec<String>` (champ blob-syncé)                                                                             | **Renommage cosmétique optionnel** `dns_providers`/`caddy_dns_providers` (touche model/repository/blob/sync/crdt/listener + une migration). Pré-prod « no migration » → cutover propre faisable, sinon laisser tel quel (reporté verbatim au rôle caddy) | **M** (si fait) |

**Local desktop (différable — seulement si le mode Docker local migre vers Podman) :**

| Fichier                                                          | Actuel                                                                                                                   | Changement                                                                                                                                                                                                                                   | Taille |
| ---------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------ | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ------ |
| `domain/services/mode/docker.rs` (6-33)                          | 3 sondes `silent_async_cmd("docker")` (`--version`/`info`/`compose version`)                                             | Renommer en `mode/engine.rs` ; généraliser via `ContainerEngine{Docker,Podman}` : `engine.cli()` + `engine.compose_args()` (compose diffère)                                                                                                 | **S**  |
| `domain/services/mode/manager.rs` (50-52,76-84)                  | status + guards via les 3 sondes docker                                                                                  | Piloter par l'abstraction engine ; erreurs génériques                                                                                                                                                                                        | **S**  |
| `commands/services/mode.rs` (6-8,63-81)                          | cmd `check_docker_available` → type `DockerAvailability` (specta)                                                        | Renommer `check_engine_available`/`EngineAvailability` (régénère bindings)                                                                                                                                                                   | **S**  |
| `commands/lifecycle.rs` (184-204)                                | `start_docker_services` gate sur `check_docker_running()`                                                                | Gate sur engine ; si local unifie sur Caddy, toute la branche Traefik est remplacée par un démarrage Caddy(+conteneurs)                                                                                                                      | **S**  |
| `domain/services/traefik/manager.rs` (58,63,103,107,114,142,167) | 7 sites `docker` codés en dur (network/compose/stop/rm/ps/logs)                                                          | **`git rm`** — Traefik supprimé entièrement (déc. #18) ; le mode Docker local devient **Caddy + conteneurs podman par projet** → ce fichier disparaît                                                                                        | **M**  |
| `domain/services/traefik/tunnel.rs` (23-91)                      | `discover_docker_service` via `docker ps/inspect` labels `traefik.http.*` ; config `{service}@docker`                    | **`git rm`** (déc. #18) : découverte par labels éliminée → **lire le Caddyfile généré** (réutiliser `caddy::generate`, déc. #16 ; `caddy/caddyfile.rs:278` `write_tunnel_caddyfile`)                                                         | **M**  |
| `domain/services/error.rs` (18-23)                               | `DockerNotInstalled/NotRunning/ComposeNotAvailable`                                                                      | Variantes neutres `ContainerEngine*` portant le nom du moteur (sinon garder si local reste Docker)                                                                                                                                           | **S**  |
| `error.rs` (182-196)                                             | `ErrorInfo` → codes i18n `dockerNotInstalled`/…                                                                          | MàJ codes/templates (ex. `containerRuntimeNotInstalled`) ; miroir frontend                                                                                                                                                                   | **S**  |
| `templates/compose.traefik.yaml`                                 | `/var/run/docker.sock`, `host.docker.internal`, provider Docker                                                          | **`git rm`** (déc. #18) : Traefik supprimé local+serveur → ce template disparaît (remplacé par le Caddyfile + Quadlet/compose générés depuis le modèle unique, cf. §f)                                                                       | **M**  |
| `tauri.conf.json` (54-66)                                        | bundle `resources/caddy*` + templates traefik/tls/compose                                                                | Retirer les templates traefik/tls/compose (`git rm`, déc. #18). Le Caddy bundlé local reste **stock 2.11.4 sans plugins** (CA interne `*.dev.localhost`) → l'**image Caddy custom serveur** est un artefact séparé, hors `setup-binaries.ts` | **S**  |
| Frontend (hand-edit, en lockstep)                                | `src/lib/utils.ts:61-66` (switch error-kind), `use-mode.ts:66/70`, `routes/index.tsx:115-123` ; strings i18n « Docker… » | Renommer codes/strings ; **`bun run i18n:check`** (jamais éditer `en/fr.json` ni `resources.d.ts`)                                                                                                                                           | **S**  |

### (d) Caddy serveur : build custom + DNS-01

Caddy ne livre **que les modules standard** : chaque provider `caddy-dns/*` doit être
**compilé dans le binaire**. C'est la **plus grande différence** avec Traefik (qui bundle
`lego` avec tous les providers). Il faut donc produire **un Caddy custom** embarquant
exactement les providers que le générateur peut émettre, et **épingler les versions**
(Caddy + chaque plugin).

**Mapping provider → module caddy-dns** (les 6 codes lego dérivables de `IntegrationType`,
via `lego_dns_provider()` — `integrations/model.rs:142-152`) :

| Code lego (source de vérité) | `IntegrationType`                    | Module caddy-dns                    | Module ID Caddy              | Champ token Caddyfile                      | Env lego actuel (`traefik/vars/main.yml:10-16`) |
| ---------------------------- | ------------------------------------ | ----------------------------------- | ---------------------------- | ------------------------------------------ | ----------------------------------------------- |
| `cloudflare`                 | Cloudflare                           | `github.com/caddy-dns/cloudflare`   | `dns.providers.cloudflare`   | `api_token`                                | `CF_DNS_API_TOKEN`                              |
| `digitalocean`               | DigitalOcean                         | `github.com/caddy-dns/digitalocean` | `dns.providers.digitalocean` | **`auth_token`**                           | `DO_AUTH_TOKEN`                                 |
| `hetzner`                    | **HetznerDns** (API dns.hetzner.com) | `github.com/caddy-dns/hetzner`      | `dns.providers.hetzner`      | `api_token`                                | `HETZNER_API_TOKEN`                             |
| `vultr`                      | Vultr                                | `github.com/caddy-dns/vultr`        | `dns.providers.vultr`        | `api_token`                                | `VULTR_API_KEY`                                 |
| `linode`                     | Linode                               | `github.com/caddy-dns/linode`       | `dns.providers.linode`       | `api_token` (opt. `api_url`/`api_version`) | `LINODE_TOKEN`                                  |
| `bunny`                      | Bunny                                | `github.com/caddy-dns/bunny`        | `dns.providers.bunny`        | **`access_key`**                           | `BUNNY_API_KEY`                                 |

> **Couverture : ZÉRO trou.** Les 6 codes lego ont chacun un module `caddy-dns` 1:1
> (vérifié live sur `github.com/caddy-dns`, juin 2026). **Aucun provider sans plugin.**
>
> **Providers SANS capacité DNS-01 (et qui n'en ont pas besoin)** — à ne pas confondre :
> `lego_dns_provider()` renvoie **None** pour **Hetzner Cloud** (VPS-only —
> `integrations/model.rs:150`, distinct de **HetznerDns**) et **Scaleway** (Backup-only).
> Ils ne déclenchent jamais DNS-01, donc **aucun module caddy-dns requis** pour eux.
>
> **FLAG forme de config (pas couverture)** : la map lego « 1 var d'env uniforme » **ne se
> reporte PAS 1:1**. Chaque module Caddy nomme son champ différemment
> (`bunny=access_key`, `digitalocean=auth_token`, le reste `api_token`). Le pattern
> **`podman secret` → `Secret=…,type=env`** → placeholder `{env.X}` dans le Caddyfile **survit**, mais le
> **rendu doit être par-provider**, pas une variable unique. C'est l'unique adaptation de
> `roles/traefik/vars/main.yml` → `roles/caddy/vars/main.yml`.

**Ligne de build (xcaddy, tous les modules dans un seul binaire)** — `traefik_dns_providers`
s'accumule par serveur, donc **compiler les 6 modules** et **sélectionner le provider
par site** est l'approche simple/sûre (ne pas tenter un sous-ensemble minimal par serveur) :

```bash
CGO_ENABLED=0 xcaddy build v2.10.x \
  --with github.com/caddy-dns/cloudflare \
  --with github.com/caddy-dns/digitalocean \
  --with github.com/caddy-dns/hetzner \
  --with github.com/caddy-dns/vultr \
  --with github.com/caddy-dns/linode \
  --with github.com/caddy-dns/bunny \
  --output ./caddy
```

**Pipeline de build — 3 voies** (vérifiées juin 2026) : (1) **`xcaddy`** (recommandé,
reproductible : épingler la version Caddy _et_ chaque `@version`, cross-compile via
`GOOS/GOARCH`) ; (2) **image builder** multi-stage `FROM caddy:<v>-builder` →
`FROM caddy:<v>` (idéal CI/Podman, cache BuildKit) ; (3) **API de build officielle**
`https://caddyserver.com/api/download?os=linux&arch=amd64&p=github.com/caddy-dns/cloudflare&…`
— **community-confirmée, NON documentée** → traiter comme comportement observé, **pas un
contrat stable**, et **non reproductible** (build le dernier Caddy). _(à valider : tag Caddy
v2 exact — `v2.10.x` est un placeholder, confirmer la release courante avant d'épingler.)_

> **Artefact serveur distinct du bundle desktop.** Le Caddy bundlé par l'app
> (`setup-binaries.ts:198-233`) est la **release stock 2.11.4** (checksum, **sans plugins
> DNS**) : il ne sert que la **CA interne `*.dev.localhost`** en local. Le Caddy custom
> serveur **n'a PAS sa place dans `setup-binaries.ts`** — c'est une **image Caddy custom
> multi-stage** construite **pendant le provisioning** (task du rôle `caddy` :
> `caddy:builder` → `xcaddy --with caddy-dns/*` → `caddy`, versions épinglées), référencée
> par l'unit Quadlet `.container`. `assets.rs` (`include_dir!`) embarque automatiquement le
> rôle + la task de fetch (seul le test `assets.rs:47` change).

**Config DNS-01 / ACME (rendu du Caddyfile)** : remplacer les `certificatesResolvers
letsencrypt-{provider}` de `traefik-static.yaml.j2:37-46` par de l'ACME global + des
directives **`tls { dns <provider> … }` par site** (on **ne peut pas** déclarer 2 providers
sous un seul `acme_dns` global ; multi-provider ⇒ obligatoirement par-site). Conserver :
le **gating `acme_email`** (`require_acme_for_existing_dns`, `provisioning/service.rs:394-399`)
et le **court-circuit serveur tunnelé** (pas de DNS-01 / pas de resolver quand
`has_cloudflare_tunnel`, `commands/provisioning.rs:189-195`). Wildcards = adresse de site
`*.example.com` (DNS-01 obligatoire). Persister **`/data` (certs/compte ACME/OCSP) ET
`/config`** sinon ré-émission à chaque restart (risque rate-limit) — équivalent de
`acme.json` Traefik.

**HTTP nu derrière tunnel** : préfixe **`http://`** sur l'adresse de site (force `:80` +
désactive l'auto-HTTPS) **ou** `auto_https off` **+ `http_port 80`**. **Piège** : `auto_https
off` seul laisse Caddy écouter `:443` alors que cloudflared vise `:80` → **502**. Garder
les hostnames ingress cloudflared et les blocs Caddy **synchronisés** (un hostname d'un seul
côté ⇒ 502 ou trafic jamais atteint). Derrière le tunnel, **aucun plugin caddy-dns requis**
(pas de certs origine) → l'**image stock `caddy` suffit** ; l'image custom (xcaddy + plugins)
n'est nécessaire qu'en **exposition directe** (DNS-01).

**Sources** : `https://github.com/caddyserver/xcaddy` · `https://caddyserver.com/docs/build`
· `https://github.com/orgs/caddy-dns/repositories` ·
`https://caddyserver.com/docs/caddyfile/directives/tls` ·
`https://caddyserver.com/docs/automatic-https`

### (e) Décisions Podman-6-spécifiques

> **Toutes tranchées** (cf. recap en tête de §10). Cible : **proxy conteneurisé rootless
> piloté par Quadlet/systemd** en prod, et ~~**`podman compose`**~~ **Quadlet également en
> dev** (🔄 révision du 2026-08-22, §11.1). Les `à valider` ci-dessous ont été éprouvés sur
> **6.0.2** pour tout ce que le §11 couvre.

1. **Ports privilégiés 80/443 (proxy conteneurisé)** — affaire **kernel**, inchangée par
   Podman 6. **Exposition directe** : `PublishPort=80`/`443` sur le `.container` Caddy +
   **`sysctl net.ipv4.ip_unprivileged_port_start=80`** (persisté `/etc/sysctl.d/`, one-time,
   abaisse la frontière pour tout le système — accepté car le proxy est le seul service à
   binder ces ports). **`setcap cap_net_bind_service` est PROSCRIT** : cassé sous
   `pasta`/userns en Podman 5/6 (le binaire tourne dans le user namespace du conteneur, la
   capability hôte ne s'applique pas) — **ne pas l'utiliser** _(à valider sur la 6.0.x)_.
   `AmbientCapabilities=CAP_NET_BIND_SERVICE` ne valait que pour la voie binaire-hôte
   **rejetée**. **Derrière un tunnel Cloudflare : aucun `PublishPort`** (cloudflared dial
   **sortant** vers le HTTP loopback de Caddy via le réseau proxy partagé) → le problème
   disparaît. Nouveau 6.0 : `containers.conf default_host_ips` (IP de bind des publications).

2. **pasta / IP source** — `pasta` est le **seul** stack rootless en 6.0 (déjà défaut en 5.x).
   Il **ne NAT pas par défaut** → **préserve l'IP source client** sur les ports publiés
   (vs slirp4netns qui montrait 127.0.0.1/10.0.2.x). **Derrière le tunnel**, la vraie IP
   arrive via **`CF-Connecting-IP`/`X-Forwarded-For`** injectés par cloudflared → **Caddy/app
   doit faire confiance aux en-têtes CF, pas à l'IP TCP** _(à valider pour tout port publié en
   direct)_. IPv6 : pasta + netavark 2.0 améliorent le dual-stack mais Quadlet IPv6 a eu des
   aspérités (issue #24580) → **tester AAAA/v6** _(à valider)_. Nouveau :
   `rootless_port_forwarder=pasta` (expérimental).

3. **Secrets — `podman secret` (driver `file`) + Quadlet `Secret=…,type=env`** (SOTA vérifiée).
   Un secret pour le **token d'API DNS** (par provider) **et** le **token de tunnel cloudflared**,
   référencés dans les `.container` via **`Secret=<nom>,type=env,target=<VAR>`** (mappe 1:1
   `podman run --secret`). **`type=env` est FORCÉ** car **Caddy ne lit que `{env.X}`** et
   **cloudflared** lit `TUNNEL_TOKEN` (sinon `type=mount`, défaut tmpfs `/run/secrets`, serait
   le plus sûr). **Driver `file`** (défaut) : adéquat pour un nœud unique de confiance — valeur
   **base64, NON chiffrée**, protégée par perms 0600 sous `~deploy/.local/share/containers/…` ;
   son intérêt est l'**hygiène opérationnelle** (hors unit/image/git/journal/`inspect`), pas le
   chiffrement au repos. **Provisioning** : `containers.podman.podman_secret` en
   `become_user: deploy` (+ `XDG_RUNTIME_DIR`), **`no_log: true` obligatoire**,
   `skip_existing: true` en régime établi, **matériel sourcé d'Ansible Vault / sops-age** (jamais
   un littéral). **Rotation** : play dédié `force: true` (rm+recreate, ou `podman secret create
--replace`) + handler `systemctl --user restart caddy.service` / `cloudflared.service` (le
   secret `type=env` est injecté à la **création** du conteneur → un reload ne suffit pas) ;
   s'intègre au chantier credential-rotation existant. **Plus lourd = surdimensionné** : `pass`/GPG
   (fragile en headless, clé co-localisée = aucun gain réel), Vault/OpenBAO (multi-nœud /
   credentials dynamiques), `systemd-creds`/`LoadCredentialEncrypted` (seul vrai chiffrement au
   repos TPM **mais** pas de driver podman natif en 6.0 — discussion #26762 — et livre des
   **fichiers**, inadapté à `{env.X}`). **sops-age** reste un complément léger utile pour chiffrer
   la **source de vérité dans git**. _(à valider : smoke-test 6.0.x — après crash-restart d'un
   conteneur `type=env,target=VAR`, vérifier que `VAR` persiste ; régression #28075 corrigée en
   6.0 selon le mainteneur.)_

4. **Build Caddy custom — image multi-stage immuable** (décision arrêtée). `FROM caddy:builder`
   → `xcaddy build --with github.com/caddy-dns/{cloudflare,digitalocean,hetzner,vultr,linode,
bunny}` → `FROM caddy` ; **version Caddy et chaque `@version` épinglées** (cf. §d). Volumes
   **`/data`** (certs/compte ACME/OCSP) **et `/config`** persistés (sinon ré-émission à chaque
   restart → risque rate-limit). **Image stock `caddy` suffisante derrière tunnel** (pas de
   certs origine, pas de plugin DNS) ; **image custom requise uniquement pour l'exposition
   directe** en DNS-01. L'image est construite/poussée **pendant le provisioning** (task rôle
   `caddy`), distincte du Caddy bundlé desktop (stock 2.11.4, CA `*.dev.localhost`).

5. **cloudflared — conteneur rootless Quadlet** (décision arrêtée). Remplace le service hôte
   apt (`cloudflared service install` + systemd hôte) par un `.container` sur le **réseau proxy
   partagé** avec Caddy ; token via `podman secret`/`Secret=…,type=env` (cf. #3). L'upstream
   est le **HTTP nu de Caddy** (même réseau/loopback) ; l'ingress reste config edge (API
   Cloudflare). Garder hostnames ingress cloudflared ↔ blocs Caddy **synchronisés** (un
   hostname d'un seul côté ⇒ 502).

6. **linger / subuid** — **inchangé en 6.0**. Rootless exige des plages `/etc/subuid` +
   `/etc/subgid` (ex. `deploy:100000:65536`) + `podman system migrate` si elles changent.
   Pour que les units `--user` (Quadlet) **démarrent au boot ET survivent à la déconnexion** :
   **`loginctl enable-linger deploy`** + `[Install] WantedBy=default.target`. L'élimination
   expérimentale du pause-process (kernel ≥ 6.18 via nsfs) **ne remplace PAS** linger. Ansible :
   `loginctl enable-linger` idempotent (`creates`/`loginctl show-user`), puis
   `systemd_service: scope: user` sous `become_user: deploy` + `XDG_RUNTIME_DIR`.

7. **Quadlet (prod) vs compose (dev)** — **🔄 RÉVISÉ LE 2026-08-22, VOIR §11.1.** Le constat
   « `podman compose` est un **shim mince** vers un provider externe (`docker-compose` préféré,
   sinon `podman-compose`) » était **exact et déjà écrit ici** ; ce qui manquait était d'en
   tirer la conséquence : **choisir compose en dev, c'est imposer une seconde dépendance
   système et, en pratique, faire passer le mode « Podman » par l'outil Docker.** Quant à
   « **Quadlet est server-only** », c'est **faux de la VM** : Quadlet y fonctionne, testé
   jusqu'au boot à froid (§11.2). L'API remote manque au **client Go**, pas au serveur, et
   l'issue #27119 ne parle pas de cela (§11.4). Reste vrai : **PROD =
   Quadlet/systemd** (lifecycle natif : `Restart=`, boot via linger, `journalctl`, `After=`/
   `Requires=`, `AutoUpdate=`, sdnotify) ; **DEV = Quadlet aussi**, livré par l'API REST
   `libpod/quadlets` ou par le montage `/etc/containers`. Ansible : génération Quadlet via modules ressources (`state: quadlet`, v1.13.0,
   Podman 4.4+) **ou** natifs (`podman_quadlet*`, v1.19+, **Podman 6 requis**) — les deux
   ouverts ; ressources = plus simple/portable.

8. **Traefik supprimé — local ET serveur** (décision #18). Le mode **Docker local** devient
   **Caddy + conteneurs podman par projet** ; `traefik/manager.rs` et `traefik/tunnel.rs` sont
   **`git rm`** (pas abstraits), la découverte par labels remplacée par la **lecture du
   Caddyfile généré** (réutilise `caddy::generate`, #16). Sur **Mac/Win, Podman = une VM**
   (`podman machine`, WSL2) → la sonde « running » considère **l'état de la machine**, pas
   seulement `podman info`. **macOS 6.0 bascule le provider par défaut sur `libkrun`** ;
   **Rosetta est incompatible avec libkrun** (Hypervisor.framework vs Virtualization.framework,
   discussion #28297) → builds amd64 accélérés perdus sauf `--provider applehv` _(à valider
   sur la 6.0.x ; dev-only, n'affecte pas le VPS)_.

9. **Firewall (#A, SOTA vérifiée)** — le **rootless Podman n'inscrit AUCUNE chaîne filter/NAT
   hôte** (pasta/rootlessport en userspace) : le problème « docker reprogramme iptables » est
   **rootful-only** → la task « Restart Docker to reprogram iptables » est **supprimée sans
   équivalent**. **Podman 6 a retiré le backend iptables ; netavark exige nftables** (table
   native `inet netavark`), mais cela ne **force pas** l'outil firewall hôte : sur noyau récent
   le shim **`iptables-nft`** fait tourner les outils iptables-style dans des tables **séparées**
   de `inet netavark` (un flush `geerlingguy.firewall` **ne touche pas** netavark). **Mais
   `geerlingguy.firewall` (iptables-direct) est désormais LEGACY** (Red Hat déconseille de mêler
   iptables-nft et nft natif ; iptables déprécié RHEL 9+). **SOTA** (rootless + souvent tunnel →
   le firewall n'a quasi rien à faire) : **petit ruleset `nftables` déclaratif** (`inet filter` :
   established/related + loopback + ssh accept, policy drop) poussé par Ansible — natif, ~10
   lignes ; **ou `firewalld` (backend nftables)** si on veut l'intégration podman (auto-trust des
   subnets + self-heal `netavark firewalld-reload`) et de la marge pour publier des ports / passer
   rootful. **Derrière tunnel** : default-deny inbound + **SSH seul** (ou **rien** si SSH passe
   aussi par le tunnel ; cloudflared dial **sortant** 7844). **Règles d'or** : garder les règles
   hôte dans **leur propre table**, **jamais `nft flush ruleset` global**, **jamais FORWARD policy
   DROP**. → **Décision** : remplacer `geerlingguy.firewall` par un **ruleset `nftables`
   déclaratif** (firewalld en option). _(à valider selon distro : firewalld natif RHEL/Fedora ;
   le fichier nftables est distro-agnostique.)_

**Matrice DEV / PROD (même moteur, orchestration différente) :**

| Aspect             | DEV (Mac / Win / Linux desktop)                                                                               | PROD (VPS Linux)                                                                   |
| ------------------ | ------------------------------------------------------------------------------------------------------------- | ---------------------------------------------------------------------------------- |
| Moteur             | Podman (VM sur Mac/Win)                                                                                       | Podman rootless (`deploy`)                                                         |
| Orchestration      | 🔄 **Quadlet** (dans la VM sur Mac/Win) — ~~`podman compose`~~, cf. §11.1                                     | **Quadlet** (`.container`/`.network`/`.volume`) + systemd user                     |
| Superviseur        | 🔄 **systemd de la VM** + service d'amorçage au boot (§11.2) — ~~aucun~~                                      | **systemd** (`Restart=`, boot via linger, journald, `After=`/`Requires=`)          |
| Caddy              | conteneur Quadlet, image stock                                                                                | conteneur rootless Quadlet, image **stock** (tunnel) **ou** custom xcaddy (direct) |
| cloudflared        | n/a (tunnels locaux gérés par l'app)                                                                          | conteneur rootless Quadlet sur le réseau proxy                                     |
| Ports 80/443       | mapping compose local                                                                                         | `PublishPort` + `sysctl …port_start=80` si direct ; **aucun** derrière tunnel      |
| Secrets            | env / `secrets:` compose                                                                                      | `podman secret` + `Secret=…,type=env`                                              |
| **Source commune** | **un seul modèle de déploiement Rust** → émet **compose (dev) + Quadlet (prod)** + `caddy::generate` (cf. §f) | idem                                                                               |

**Sources** : `https://docs.podman.io/en/latest/markdown/podman-systemd.unit.5.html` ·
`https://man.archlinux.org/man/podman-systemd.unit.5.en` ·
`https://github.com/containers/podman/discussions/27276` (Quadlet ≠ client distant, voir #27119) ·
`https://caddyserver.com/docs/build` · `https://github.com/caddyserver/xcaddy` ·
`https://oneuptime.com/blog/post/2026-03-18-use-loginctl-enable-linger-rootless-podman/view`

### (f) DRY : un seul modèle, deux cibles (Quadlet prod / compose dev)

> **Inquiétude légitime** : maintenir un Quadlet prod _et_ un compose dev ressemble à de la
> duplication. **Réponse : ce n'en est pas une** si les deux sont **générés depuis un seul
> modèle de déploiement interne**. L'app est **déjà un générateur** (Caddyfiles, compose,
> Dockerfiles, `.env` dérivés d'un modèle Rust) → ajouter un **second émetteur** qui parcourt
> la même struct est le **geste DRY canonique** : une source de vérité en Rust, **deux
> imprimeurs de backend**.

**Pourquoi cette stratégie pour CE codebase.** Le recouvrement de champs entre un service
compose et un `[Container]` Quadlet est **quasi 1:1** sur le sous-ensemble commun (vérifié
contre `podman-systemd.unit(5)` et plusieurs mappings compose→Quadlet) :

| compose                    | Quadlet                             | Note                                                |
| -------------------------- | ----------------------------------- | --------------------------------------------------- |
| `image`                    | `Image=`                            |                                                     |
| `ports`                    | `PublishPort=`                      | une entrée par mapping                              |
| `volumes` (nommés)         | `Volume=`                           | le volume nommé devient un fichier `.volume` séparé |
| `environment` / `env_file` | `Environment=` / `EnvironmentFile=` |                                                     |
| `networks`                 | `Network=`                          | chaque réseau devient un fichier `.network`         |
| `command`                  | `Exec=`                             |                                                     |
| `container_name`           | `ContainerName=`                    |                                                     |
| `healthcheck`              | `HealthCmd=`/`HealthInterval=`      | sémantique différente (voir ci-dessous)             |

**Les parties non-recouvrantes sont réelles mais bornées — et ce sont précisément celles que
l'on VEUT posséder par cible** plutôt que copier :

- **Lifecycle** : `restart:` compose = une ligne ; en Quadlet ça vit dans le groupe systemd
  `[Service]` (`Restart=always`) + `[Install] WantedBy=default.target` (+ linger). Le modèle
  porte une « politique de redémarrage » abstraite, chaque émetteur la rend idiomatiquement.
- **Secrets** : divergent dans les trois mondes (compose `secrets:` vs Quadlet `Secret=`
  ↔ `podman run --secret` vs k8s `Secret`). Le modèle tient une **référence** de secret et
  émet par cible (cf. §e #3).
- **Cas limites** que `podlet` lui-même laisse tomber (et qui mordraient aussi un émetteur
  maison) : `depends_on: condition: service_healthy` n'a pas d'équivalent Quadlet propre
  (utiliser `After=`/`Requires=` + healthcheck) ; l'IPAM réseau n'a pas de mapping Quadlet.
  → **Garder le modèle interne au plus petit dénominateur commun** (ou superset avec
  dégradation par cible) et ces cas restent gérables, **décidés par nous, pas silencieusement
  perdus**.

**`podlet` — bootstrap, pas source continue.** Mûr et **de nouveau activement maintenu**
(dernière release **v0.3.2, 2026-05-18**, ~10 releases, co-mainteneur ajouté). Convertit une
commande `podman run`/`kube play`/…, un **Compose**, ou un objet live en `.container`/`.pod`/
`.kube`/`.volume`/`.network`/`.build`/… (`--pod`, `--kube`). **Mais inutilisable comme
générateur permanent** : le README dit lui-même « files created with Podlet should always be
reviewed before starting the unit » ; ce n'est **pas** un validateur (options incompatibles
passent en silence) ; les options Compose non supportées provoquent des **erreurs dures** (une
nouvelle clé compose casse le build) ; pas d'interpolation de variables ; health-gates
`depends_on` et IPAM mal traduits ; **rejet rapporté du mapping de port long-form** (issue
#207 — or `podman compose config` émet justement la forme longue). **Verdict** : **one-shot**
pour dériver le jeu de directives/templates Quadlet initial depuis le compose existant, puis
**on reprend la main** sur l'émetteur. **Pas** dans la boucle de codegen (erreurs, revue
humaine, binaire externe à une app Rust qui template déjà). _(à valider : #207 corrigé ou non
en 0.3.2 — tester contre la sortie réelle `podman compose config`.)_

> **🔄 Note du 2026-08-22** : cette analyse reste valable comme **amorçage one-shot depuis le
> `compose.traefik.yaml` existant**, avant sa suppression. Elle perd tout objet ensuite,
> puisqu'il n'y aura plus aucun compose à convertir (§11.1).

**`.kube` + `podman kube play` — vrai artefact unique (fallback).** **Confirmé** : les deux
cibles consomment **le même YAML** — un `.kube` Quadlet nomme `Yaml=<f>.yml` et l'`ExecStart`
généré est littéralement `podman kube play <f>.yml` ; en dev on lance `podman kube play` à la
main sur **le même fichier**. C'est la **plus forte garantie single-source** des trois. **Mais**
il importe la forme Kubernetes avec des bords lossy/podman-spécifiques : `replicas` forcé à 1 ;
`limits`/`requests` **ignorés** (issue #7742) ; `restartPolicy` capricieux ; `fieldRef` non
supporté ; volumes **`hostPath`/`PVC` seulement** ; options podman-only **non exprimables** en
YAML k8s portable (à passer via `io.podman.annotations.*`). Pour un projet qui **rejette
explicitement la topologie Kubernetes** (mono-nœud par VPS, un tunnel, pas d'ingress/cluster),
`.kube` ne vaut que comme **format de packaging** (un artefact littéral au lieu de deux
émetteurs) → **fallback**, pas choix primaire.

**`compose` partout — REJETÉ** pour un serveur mono-nœud rootless : **aucun lifecycle systemd**
(la raison même de quitter Swarm). Pas de démarrage au boot ni de superviseur ; les conteneurs
rootless lancés depuis une session de login **meurent à la déconnexion** sauf `enable-linger`
**+** gestion en services systemd user (= Quadlet). `podman compose` est un shim mince vers un
provider externe (« doesn't let you use all features of systemd »).

> **🔄 RÉVISION DU 2026-08-22 — le split dev/prod tombe, voir §11.1 et §11.2.** La conclusion
> « le split dev/prod est justifié, pas accidentel » reposait sur deux prémisses désormais
> fausses. D'abord, **compose est abandonné partout**, y compris en dev : `podman compose` ne
> fournit aucun binaire et délègue à `docker-compose`. Ensuite, « Quadlet est
> Linux/systemd-only » est **vrai de l'hôte mais faux de la VM** : sur Mac et Windows, la VM
> `podman machine` **est** une Linux avec systemd, et Quadlet y a été **testé jusqu'au boot à
> froid**. Le reste du raisonnement ci-dessus tient et se renforce : le besoin d'un superviseur
> systemd vaut désormais **aussi pour le dev**, ce que le test confirme, l'autodémarrage exigeant
> un service d'amorçage dans la VM (§11.2).

**→ Recommandation : stratégie (1) — un seul modèle Rust émettant `.container` (+ `.network`/
`.volume`) pour la prod ET ~~un compose pour le dev~~ 🔄 **les mêmes unités Quadlet pour le
dev** (révision du 2026-08-22, §11.1) : l'émetteur est **unique**, seuls le **chemin de dépôt**
et le **canal de rechargement** diffèrent entre prod et dev (§11.7).** C'est le pattern déjà en place dans le
codebase (génération Caddyfiles/compose/Dockerfiles/`.env`) → on ajoute **un émetteur**, pas un
paradigme. Recouvrement quasi 1:1 → modèle partagé petit ; les divergences (restart→systemd,
secrets) sont exactement ce qu'on veut rendre **par cible** pour garder le contrôle total du
lifecycle systemd prod. **`podlet` en one-shot de bootstrap uniquement.** **Fallback** si on
préfère un artefact littéral unique : stratégie (3) `.kube`/`kube play` — seul vrai single-file,
mais on en accepte le coût (verbosité k8s, `replicas`/`limits` ignorés, volumes hostPath/PVC,
features podman via `io.podman.annotations.*`), à rebours du rejet de k8s → **backup, pas
primaire**.

**Sources** : `https://github.com/containers/podlet` ·
`https://github.com/containers/podlet/releases` ·
`https://github.com/containers/podlet/issues/207` ·
`https://oneuptime.com/blog/post/2026-03-17-convert-docker-compose-quadlet-files/view` ·
`https://javatask.dev/blog/intro-into-podman-quadlet-part-3-compose-to-quadlet-migration/` ·
`https://docs.podman.io/en/latest/markdown/podman-systemd.unit.5.html` ·
`https://man.archlinux.org/man/podman-systemd.unit.5.en` ·
`https://docs.podman.io/en/v5.5.1/markdown/podman-kube-play.1.html` ·
`https://github.com/containers/podman/issues/7742` ·
`https://major.io/p/quadlets-replace-docker-compose/` · `https://mo8it.com/blog/quadlet/` ·
`https://oneuptime.com/blog/post/2026-03-18-run-rootless-podman-containers-survive-logout/view` ·
`https://www.redhat.com/en/blog/multi-container-application-podman-quadlet`

_Incertitudes_ : (1) `podman-systemd.unit(5)` canonique en HTTP 429 sur ce run → directives
`[Container]`/`[Kube]` corroborées via le miroir Arch et articles secondaires, **spot-check sur
la 6.0.x déployée** ; (2) podlet #207 (port long-form) non confirmé corrigé en 0.3.2 ;
(3) la liste des champs k8s supportés par `kube play` évolue par release ; (4) « `podman
compose` inchangé en 6.0 » inféré ; (5) la voie secrets diffère par cible — **design + test
dédiés par cible requis** ; (6) « préférer `.container` en prod » est un jugement d'ingénierie
(fondé sur le lifecycle systemd + le mapping de champs), pas une directive vendeur.

### Ampleur estimée — mise à jour (cible Podman 6)

| Lot                                                                                                                                  | Taille  | Évolution vs §8               | Note                                                                                                                                                                                                                                                        |
| ------------------------------------------------------------------------------------------------------------------------------------ | ------- | ----------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| A. Ansible moteur — rôle `podman` (subuid/linger/Quadlet dir/réseau), retrait Swarm + SDK + task iptables, **remplacement firewall** | **M**   | =                             | firewall **résolu** (cf. §e #9) : rootless = aucune chaîne hôte → **`geerlingguy.firewall` → ruleset `nftables`** (ou firewalld) ; `passt` requis                                                                                                           |
| B. Proxy Traefik → Caddy — rôle `caddy`, Caddyfile généré, **build Caddy custom + 6 plugins DNS**, 80/443, ACME                      | **L**   | =                             | **cœur de risque** ; couverture DNS-01 = 0 trou, mais rendu **par-provider** (champs token ≠) + artefact Caddy custom séparé du bundle                                                                                                                      |
| C. Units Quadlet par projet                                                                                                          | **M**   | =                             | Quadlet natif Podman 6 ; génération `state: quadlet` (Ansible) ou natif `podman_quadlet*` (≥ v1.19)                                                                                                                                                         |
| D. Abstraction moteur app (Rust) + frontend                                                                                          | **M/L** | **non différable (déc. #18)** | Traefik retiré local+serveur → mode Docker local = **Caddy + conteneurs podman** ; **partage la couche génération** avec le serveur (modèle unique → Quadlet+compose, cf. §f). `bindings.ts`/i18n régénérés (jamais édités)                                 |
| E. Dev 3 OS (Podman VM Mac/Win, libkrun/Rosetta)                                                                                     | **M**   | **macOS validé (§11.2)**      | macOS éprouvé en réel sur `libkrun` **et** `applehv`, rootful **et** rootless ; **Windows/WSL2 non testé**. Rosetta absent des deux providers, mais les images **amd64 tournent quand même** via `qemu-user` (§11.5) : question de perf, pas de faisabilité |
| F. Rollout (cutover, re-provisioning)                                                                                                | **S**   | =                             | pré-prod, pas de migration ; install Podman 6 neuf → **pas de migration BoltDB→SQLite** à gérer                                                                                                                                                             |
| (option) Renommage `traefik_dns_providers` → `dns_providers`                                                                         | **M**   | nouveau                       | cosmétique mais touche model/repo/blob/sync/crdt + une migration ; cutover propre si désiré                                                                                                                                                                 |

→ **Inchangé : globalement L**, risque concentré sur **B (proxy)**. La cible **Podman 6
exclusive** simplifie F (install neuve, pas de migration de base) et ouvre les modules Quadlet
natifs (C), au prix d'un écosystème **très récent à épingler/éprouver** (§a). Le lot **D n'est
plus différable** : la déc. #18 (Traefik supprimé **local + serveur**) fait du mode Docker
local un **Caddy + conteneurs podman par projet** — mais il **partage la couche génération**
avec le serveur (un **seul modèle de déploiement** émettant **Quadlet _et_ compose**, plus
`caddy::generate`, déc. #16 ; cf. §f), donc reste **un seul chantier**. Les décisions du §7
sont **tranchées** (cf. recap en tête de §10) : **Caddy _et_ cloudflared en conteneurs rootless
Quadlet** (plus de binaire/service hôte) ; **80/443 via `PublishPort` + `sysctl
ip_unprivileged_port_start=80`** en exposition directe / **aucun port derrière tunnel**
(`setcap` **proscrit** sous pasta/userns) ; **image Caddy custom multi-stage** (6 plugins DNS,
`/data`+`/config` persistés) requise **uniquement en direct**, image **stock derrière tunnel** ;
**secrets via `podman secret` + `Secret=…,type=env`** (token DNS **et** token tunnel ; pas de
systemd-creds en 6.0) ; **Quadlet (systemd) en prod ET en dev** (🔄 révision du 2026-08-22 :
`podman compose` abandonné, Quadlet validé dans la VM `podman machine`, cf. §11).

---

## 11. Mise à jour factuelle du 2026-08-22 (sources primaires + tests réels)

> **Cette section fait foi sur tout ce qu'elle traite.** Elle corrige le corps du document
> ci-dessus, rédigé avant vérification. Chaque point renvoie au document compagnon qui le
> détaille. Les §F, §G et §H de `podman-orchestration-dev-local.md` sont des **observations
> directes sur la machine de Florian**, pas des lectures de documentation.

### 11.0. Périmètre de ce qui a été établi

| Question                             | Document                                  | Nature                                            |
| ------------------------------------ | ----------------------------------------- | ------------------------------------------------- |
| Disponibilité de Podman par OS       | `podman-disponibilite-os.md`              | sources amont                                     |
| Gestion du binaire Podman par Lerd   | `podman-lerd-integration.md`              | lecture du code de lerd                           |
| Orchestration dev local sans compose | `podman-orchestration-dev-local.md` §A–§E | code lerd + sources amont                         |
| Quadlet en dev : ça marche ou pas    | idem, **§F, §G, §H**                      | **tests réels, macOS 26.6.2 arm64, Podman 6.0.2** |

### 11.1. Décision #7 révisée : plus de `podman compose`

**Fait** : `podman compose` **ne fournit aucun binaire compose**. La page de manuel au tag
v6.1.0 est explicite, c'est « a thin wrapper around an external compose provider such as
`docker-compose` or `podman-compose` », et « if installed, `docker-compose` takes precedence ».

**Conséquences qui ont motivé l'abandon** :

- deux dépendances système à faire installer à l'utilisateur au lieu d'une ;
- sur le chemin le plus probable, un mode « Podman » qui s'exécute **via l'outil Docker** ;
- comportement du provider externe sur macOS et Windows **documenté nulle part**.

**Décision** : le projet **n'utilise plus aucun fichier compose**, mode dev local compris, et
**épouse les primitives natives** de Podman. `src-tauri/templates/compose.traefik.yaml`
disparaît, ce que la décision #18 imposait déjà pour sa partie Traefik.

### 11.2. Quadlet fonctionne en dev, y compris au boot à froid — testé

**Le mécanisme.** Depuis Podman 6, `~/.config/containers` sur macOS et `%APPDATA%\containers`
sur Windows sont montés **par défaut** sur `/etc/containers` dans la VM. Vérifié en réel :
`mount` dans l'invité montre bien `… on /etc/containers type virtiofs`, et le contenu est
identique à celui de l'hôte. Or `/etc/containers/systemd[/users/$UID]` sont des chemins de
recherche Quadlet : **écrire un `.container` sur l'hôte le dépose dans la VM sans commande**.

⚠️ **`podman machine inspect` ne montre pas ce montage** (`Mounts: (aucun)`), il ne liste que
les volumes utilisateur. Ne pas s'y fier pour diagnostiquer.

**Le piège, et sa résolution.** Au boot à froid, les generators systemd s'exécutent **avant**
le montage virtiofs, qui est `WantedBy=local-fs.target`. Mesuré : generators avant
`20:32:13.218`, montage à `20:32:14.257`. Le generator ne voit donc rien et **le service ne
démarre pas**. Ni l'API REST (qui dépose au même endroit) ni un simple `daemon-reload`
correctement séquencé n'y changent quoi que ce soit, la transaction de `multi-user.target`
étant déjà calculée.

**Ce qui marche** : un service oneshot dans la VM, `After=multi-user.target` +
`Requires=etc-containers.mount`, qui fait `daemon-reload` **puis démarre explicitement** les
unités filtrées sur `SourcePath=/etc/containers/systemd`, en `systemctl start --no-block`.
Recette complète au §G.2 du document compagnon.

**Résultats mesurés**, tous après redémarrage à froid de la VM :

| Cas                                                                               | Résultat                                                         |
| --------------------------------------------------------------------------------- | ---------------------------------------------------------------- |
| Quadlet écrit depuis macOS                                                        | service `active`, conteneur `Up`                                 |
| `curl http://localhost/` sans aucune intervention                                 | **`HTTP 200` en 3 s**                                            |
| Les 4 types : `.network`, `.volume`, `.container` avec `After=`, `.pod`           | tous `active`, réseau et volume créés, pod `Running`             |
| Unité à image inexistante                                                         | `failed` **seule**, les autres restent actives                   |
| 13 unités, 12 conteneurs, un pod                                                  | 0 échec, `HTTP 200` en 13 s boot compris                         |
| **rootless** (chemin `users/501`, `WantedBy=default.target`, trampoline `--user`) | identique, `HTTP 200` sur le port 80                             |
| **`applehv`** au lieu de `libkrun`                                                | identique, mais **73 s contre 13 s** jusqu'au premier `HTTP 200` |

**Le prix** : un service d'amorçage à poser **une fois par machine Podman**, dont l'app doit
assurer la pose, la mise à jour et le retrait. Pose idempotente et retrait sans résidu vérifiés.

**Aucun impact côté serveur** : Quadlet y est natif, sans virtiofs, les chemins de recherche
étant sur le système de fichiers racine, monté bien avant les generators.

### 11.3. Décision #1 confirmée empiriquement

En rootless, la publication du port 80 échoue avec un message qui **recommande exactement le
réglage retenu** :

```
Error: rootlessport cannot expose privileged port 80, you can add
'net.ipv4.ip_unprivileged_port_start=80' to /etc/sysctl.conf (currently 1024)
```

Après `sudo tee /etc/sysctl.d/99-spin-ports.conf` puis `sysctl -p`, les ports 80 et 8080
répondent depuis macOS, et **le réglage persiste au redémarrage** de la VM. En **rootful**, le
port 80 fonctionne **sans ce réglage**. Deux incertitudes tombent au passage : **`sudo` est
NOPASSWD** dans la VM, et le **linger de `core` est déjà actif**.

### 11.4. Écarts factuels relevés dans le corps de ce document

1. **L'issue #27119 ne dit pas ce qu'on lui fait dire.** Invoquée deux fois pour fonder
   « Quadlet est server-only », c'est en réalité une demande **Cockpit-podman** sur
   l'énumération des quadlets inactifs, **fermée `completed`**, et **sa résolution a _ajouté_
   les endpoints REST**. Détail au §B.9 du document compagnon, qui relève quatre écarts.
2. **Ce qui manque est le client Go, pas le serveur.** `pkg/domain/infra/tunnel/quadlet.go`
   renvoie `not implemented for the remote Podman client` — vérifié en réel : `podman quadlet
list` depuis macOS échoue bien ainsi. Mais **les six endpoints REST
   `/v{version}/libpod/quadlets*` existent** et **répondent dès 6.0.2**. Cycle complet testé
   depuis macOS : `POST` multipart (nom de champ indifférent), `?replace=true`,
   `?reload-systemd=true`, `GET …/json`, `DELETE …/{name}`. **Une app Rust parlant HTTP n'est
   donc pas bloquée par la PR #29088.** Seule réserve : **l'API n'a pas d'endpoint de
   démarrage**, le start passant par `podman machine ssh 'systemctl start'` (testé).
3. **Le dépôt amont a déménagé** : `containers/podman` → **`podman-container-tools/podman`**
   (CNCF Sandbox depuis le 21/01/2025), module Go `go.podman.io/podman/v6`. Les liens de ce
   document redirigent mais ne sont plus canoniques.
4. **Dernière stable** au moment de la revue : **`v6.1.0` du 12 août 2026**, la 5.x restant
   maintenue. Cadence de mineures en février, mai, août, novembre.

### 11.5. Cible macOS arrêtée, et le sujet Rosetta clos

**Décidé** : **arm64 uniquement** et **macOS 14+ minimum**. Podman 6.0 a retiré les Mac Intel,
la 6.1.0 ne publie qu'un `.pkg` arm64, et le provider par défaut `libkrun` exige macOS 14+ via
krunkit là où `applehv` se contente de 13+. Accepter ces deux réductions place le projet sur le
chemin par défaut d'amont, sans devoir forcer un provider.

**Rosetta n'est plus un critère de choix.** La documentation le réserve aux machines AppleHV,
ce qui laissait craindre l'impossibilité d'exécuter des images amd64 sous `libkrun`. **Testé :
`podman run --platform linux/amd64` renvoie `x86_64` sur les deux providers.** Aucune des deux
machines n'a `/run/rosetta`, mais **`qemu-x86_64` est enregistré dans `binfmt_misc`** sur les
deux. Ce qui change entre les providers est donc le **moteur d'émulation**, et la performance,
**pas la faisabilité**. La performance n'a pas été mesurée.

### 11.6. Distribution du binaire Podman : ne pas le fournir

**Fait amont** : il n'existe **aucun artefact Linux complet** publié, seulement un client
distant statique. Embarquer Podman est donc **impossible à faire de façon cohérente** sur les
trois OS.

**Le précédent Lerd conforte le choix** : Podman y est une **dépendance système** sur les trois
OS, jamais embarqué ni téléchargé, alors même que le projet **possède** une machinerie de
téléchargement épinglé avec sha256 pour composer, fnm et mkcert. Podman n'y figure pas : c'est
un refus délibéré. Règle associée, textuelle dans leur documentation : **ce qui a besoin de
`sudo` n'est jamais lancé à la place de l'utilisateur**, la commande exacte est affichée. Leur
effort va dans un **doctor** de dix contrôles, chacun classé `fail` ou `warn`, avec remédiation
automatique **uniquement** quand elle n'exige pas `sudo`.

**Différence assumée avec Lerd** : Lerd bloque si Podman manque (`die "podman is required"`).
Ici, le **mode natif** existe, donc l'absence de Podman **dégrade** au lieu de bloquer. La
dépendance système coûte donc bien moins cher à ce projet qu'à Lerd.

⚠️ **Piège à ne pas copier de Lerd** : sa VM macOS est initialisée avec **quatre `-v`
explicites**, et `--volume` étant un `stringArray`, cela **remplace tous les montages par
défaut**, celui de `/etc/containers` compris. Lerd s'est ainsi fermé la voie Quadlet **sans le
savoir**, et n'a jamais été en position de la tester : son hook darwin traduit les `.container`
en argv `podman run -d --restart=always` exécuté sur l'hôte. **Toute initialisation de machine
faite ici doit préserver les montages par défaut.**

### 11.7. Deux faits transverses à garder en tête

- **Le répertoire de config de l'hôte est partagé par toutes les machines Podman.** Les
  quadlets déposés dans `~/.config/containers/systemd` sont visibles à l'identique depuis
  chaque machine. Il n'y a **aucune isolation par machine** à cet emplacement.
- **Le chemin de dépôt diffère entre rootful et rootless** : `/etc/containers/systemd/` d'un
  côté, `/etc/containers/systemd/users/$UID/` de l'autre, avec un `$UID` **aligné sur celui de
  l'hôte macOS** (501), et un `[Install] WantedBy=` visant `default.target` au lieu de
  `multi-user.target`.

### 11.8. Ce qui reste ouvert

- **Windows et WSL2 : entièrement non testé**, faute de machine. C'est le seul volet de la
  campagne qui reste vierge. À noter que **Podman n'installe plus WSL** (`wsl --install` en
  invite admin, hors de portée de l'app) et que **Windows 10 est retiré en 6.0**. Le précédent
  Lerd invite à la prudence : leur plan de test de sortie liste sept invités, **aucun n'est
  WSL2**, ce qui rend leur mention « beta » littérale plutôt que rhétorique.
- **Performance de l'émulation qemu** face à Rosetta : fonctionnelle, jamais mesurée.
- L'écart **73 s / 13 s** entre `applehv` et `libkrun` repose sur **une mesure unique** par
  provider.
- **Reprise après arrêt brutal** de la VM (plutôt qu'un `machine stop` propre), et **mise à
  jour de Podman avec des quadlets en place** : non testées.
- Le **cycle de vie complet** du service d'amorçage dans l'app (pose, migration, retrait au
  désinstall) : la configuration a été validée, pas son pilotage par l'app.

---

**Sources de la recherche** : OneUptime (reverse proxy Podman Caddy/Traefik, ports
privilégiés rootless), BirJob « Post-Kubernetes Orchestrators 2026 », Uptrace « Podman vs
Docker 2025 », tech-insider « Docker vs Kubernetes 2026 ». _Détails et liens dans l'échange
de conception._
