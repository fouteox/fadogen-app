# Provisioning VPS — État, reste à faire & pièges

Document de passation pour la fonctionnalité de **provisioning de serveurs** (branche `feat/provisioning-ssh`).
Dernière mise à jour : 2026-05-25 (session : **provider DNS Traefik** + **flux de re-provisioning en `admin`** + **réglage e-mail ACME global** ; code complet, `cargo check/clippy/fmt` clean, **197 tests**, `tsc` clean. **Validé end-to-end sur OrbStack** : (a) **bookworm** custom sans tunnel → provisioning → DNS Cloudflare (resolver `letsencrypt-cloudflare` + secret `cloudflare_token` + env `CF_DNS_API_TOKEN_FILE`, Traefik `1/1`) → **re-provisioning** (config DNS préservée, Traefik `1/1`) ; (b) **trixie / Debian 13** : premier provisioning OK, Traefik `1/1`, durcissement + `deploy`/`admin` corrects. **Piège #6 réfuté empiriquement** : noyau fourni par OrbStack, identique bookworm/trixie ; l'erreur BPF venait d'un vieux noyau OrbStack, pas de Debian).

---

## 1. Décision d'architecture : exécution _sur la cible_

Ansible n'a **pas de control node natif sur Windows** (dépend de `fork()` POSIX) et Docker est **optionnel** dans l'app. On a donc abandonné le modèle « control node local » du Fadogen Swift (qui bundlait Python+Ansible dans le `.app`) au profit d'un modèle **on-target** :

> Depuis Rust, on SSH dans la machine → on installe `uv` + `ansible-core` **sur la machine** → on pousse les playbooks en SFTP → on lance `ansible-playbook -i 'localhost,' -c local`.

**Conséquences** : marche sur les 3 OS (débloque Windows), bundle app allégé, robuste aux coupures réseau, et **plus aucun aller-retour réseau par tâche** Ansible (tout s'exécute en local sur la cible). Une seule connexion SSH par run (russh, multi-channels).

Référence d'origine (playbooks/orchestration Swift) : `../app/Fadogen/Resources/Ansible/` et `../app/Fadogen/macOS/Services/ProvisioningService.swift`.

---

## 2. Architecture du code

```
src-tauri/
├── ansible/                              # bundle embarqué via include_dir (compile-time)
│   ├── ansible.cfg                       # roles_path = roles:galaxy_roles ; interpreter_python = auto_silent
│   ├── requirements.yml                  # collections (community.general, community.docker) + rôles geerlingguy
│   ├── playbooks/                        # provision-server, prepare-ssh, cloudflare-tunnel, add-dns-provider, test-*
│   └── roles/                            # custom : traefik, cloudflared
│
└── src/
    ├── infra/ssh.rs                      # client russh + auth ssh-agent (SshAuth::Agent, list_agent_identities,
    │                                     # connexion concrète par plateforme — piège #12) + generate_ed25519_keypair()
    ├── infra/error.rs                    # InfraError::Ssh(String)
    ├── error.rs                          # ErrorInfo : kind "ssh" → "SSH error: {{detail}}"
    ├── state.rs                          # state.provisioning = Arc<RwLock<HashMap<ServerId, CancellationToken>>>
    ├── shared/constants/events.rs        # PROVISIONING_PROGRESS / PROVISIONING_LOG ("provisioning:progress|log")
    ├── shared/events.rs                  # ev::ProvisioningProgress / ProvisioningLog (specta)
    ├── commands/provisioning.rs          # provision_server (statut Provisioning/Failed broadcastés) / cancel
    ├── commands/servers.rs               # add_custom_server (verify_custom_server avant persistance) / list_ssh_agent_identities
    │                                     # / add_provider_server / refresh_server_ip / delete_server
    ├── commands/teams/mod.rs             # broadcast_and_notify() : maybe_broadcast + émission team:blob-updated locale
    ├── domain/servers/providers/         # DO/Hetzner/Vultr/Linode : register_ssh_key / get_server_ip / delete_ssh_key
    ├── domain/servers/service.rs         # add_*_server (génèrent la keypair managée), resolve_server_ip, set_server_status, mark_provisioned
    ├── domain/servers/model.rs           # AddCustomServerParams, SshKeyRef { create_value, registered_id }, CreateServerParams.ssh_key_ref
    ├── domain/teams/model.rs             # Server : creds INITIAUX (username/password/initial_private_key) vs MANAGÉS (managed_username/private/public)
    └── domain/servers/provisioning/
        ├── mod.rs                        # shell_quote() (anti-injection)
        ├── assets.rs                     # include_dir! → bundle() -> Vec<RemoteFile>
        ├── bootstrap.rs                  # ensure_ansible() (uv+ansible-core+python3) + ensure_roles() (galaxy)
        ├── transfer.rs                   # upload_files() (mkdir -p + SFTP)
        ├── runner.rs                     # run_playbook() : ansible-playbook -c local + streaming + tokio::select! cancel
        ├── output.rs                     # LineAssembler + parsing TASK/PLAY RECAP
        ├── model.rs                      # ProvisioningEvent { Progress, Log }
        ├── post_provision.rs             # connect_admin() (direct OU connect_via tunnel) + run_playbook_as_admin()
        │                                 # (re-upload bundle dans home admin + ensure_ansible/roles NOPASSWD + SecretFile 0600)
        │                                 # → FONDATION partagée DNS + re-provisioning
        └── service.rs                    # provision() : crée TOUJOURS le user deploy (sudo) + validation fail-safe
```

**Frontend** : `src/components/servers/provision-server-dialog.tsx` (logs live ; plus de champ « user », `deploy` codé en dur), `provider-server-dialog.tsx` (création cloud), `custom-server-dialog.tsx` (sélecteur d'identité **ssh-agent** ou password ; `Select.Value` compact pour rester dans la largeur de modale), `server-card.tsx` (polling IP + gating du bouton), `hooks/queries/use-servers.ts` (`useProvisionServer`/`useCancelProvisioning`/`useResolveServerIp`/`useSshAgentIdentities`), `lib/api.ts` (wrappers).

### Modèle à trois identités (clef de voûte)

On **distingue en tout temps la première connexion des suivantes**. Chaque serveur porte des jeux de creds **séparés** dans le blob, jamais confondus :

- **Initiaux** (première connexion uniquement) : `username` + (`initial_agent_public_key` **ou** `initial_private_key` **ou** `password`).
  - _Manuel_ : une **identité du ssh-agent** (clé publique choisie ; la clé privée reste dans l'agent) **ou** un password. **Plus de clé privée collée.**
  - _Cloud_ : une keypair **bootstrap** générée par l'app et injectée chez le provider (accès root), stockée en `initial_private_key`.
- **Managé / `deploy`** (déploiement de conteneurs) : `managed_username` + `managed_private_key`/`managed_public_key` — keypair app **dédiée**, **docker-only, pas de sudo**.
- **`admin`** (gestion privilégiée) : `admin_private_key`/`admin_public_key` — keypair app **dédiée**, user **clé seule + NOPASSWD sudo, jamais root** (constante `ADMIN_USER`). C'est le **pattern automation standard** (cf. recherche best-practices de la session). Créé sur **tous** les serveurs. Sert aux ops que `deploy` ne peut pas faire : **fermer le port SSH derrière un tunnel**, et le **re-provisioning** (priorité 3 désormais débloquée — l'identité existe).

Les **deux keypairs managées** (`deploy` + `admin`) sont générées **à la création** (manuel _et_ cloud) et déployées au provisioning. Critère « provisionné » = `managed_username.is_some()`. À `mark_provisioned`, on **efface** `password` + `initial_private_key` (morts après durcissement) ; les keypairs managées (deploy **et** admin), déjà stockées, ne sont **pas** touchées.

> **Pourquoi `admin` séparé de `deploy` ?** Le Swift faisait de `deploy` un sudoer (`groups: sudo` + `NOPASSWD:ALL`). Le port Rust sépare : `deploy` est docker-only (moindre privilège pour l'identité de déploiement — le groupe docker est déjà root-équivalent, ajouter sudo serait redondant), et `admin` porte le privilège. Fermer le 22 est une op **privilégiée** : elle ne peut donc pas appartenir à `deploy`, d'où `admin`.

### Flux `provision()` (service.rs)

Users gérés **toujours** `deploy` (`MANAGED_USER`) + `admin` (`ADMIN_USER`), noms non configurables.

1. `connect` avec les creds **initiaux** (`initial_config` → `select_auth` : **agent > clé > password**)
2. `upload_files` (bundle → `~/.spin/ansible`, relatif au home, pas de sudo)
3. si un **mot de passe sudo** existe : fichier **0600** (SFTP) → bootstrap **et** playbooks (`--become-password-file`), supprimé à la fin
4. `ensure_ansible` (uv + ansible-core + python3/python3-apt)
5. `ensure_roles` (galaxy : rôles + collections)
6. `prepare-ssh.yml` (`become: true`) crée **`deploy`** (docker-only) **et `admin`** (NOPASSWD sudo, clé) + déploie leurs clés
7. **validation fail-safe** : reconnexion **en direct** (port 22) en tant que `deploy` **et** `admin`, par leurs clés, **avant** durcissement (sinon lockout)
8. **[tunnel uniquement]** `cloudflare-tunnel.yml` (`become`) installe le connecteur cloudflared (token) → ingress `ssh://localhost:22`
9. **[tunnel uniquement]** **vérif anti-lockout** : `connect_via` en tant qu'`admin` (`cloudflared access ssh --hostname …`) **avant** la fermeture du 22 — prouve le tunnel de bout en bout (edge + DNS + daemon + loopback) ET qu'un accès privilégié distant subsistera
10. `provision-server.yml` (`-c local`, durcissement [**root SSH off**, password off, fail2ban] + Docker/Swarm + Traefik). **Avec tunnel** : `has_cloudflare_tunnel=true` → `firewall_allowed_tcp_ports: []` ferme **tout** l'entrant (22 inclus). Le run tourne **sur le port 22** : la connexion **établie survit** (`ESTABLISHED,RELATED` accepté avant le `DROP` final) et `localhost:22` reste joignable (loopback toujours autorisé) → le tunnel SSH continue de marcher
11. nettoyage du fichier sudo + `mark_provisioned` : pose `managed_username=deploy` + Ready, **efface** les creds initiaux ; les keypairs `deploy` **et** `admin` restent.

La **matérialisation du tunnel** (API Cloudflare : create tunnel + ingress + token + DNS CNAME proxied) se fait **dans la commande `provision_server`** (`materialize_tunnel_if_needed`, qui a accès aux creds CF via `tunnel.integration_id`), **avant** d'appeler `provision()`. Idempotent (no-op si `tunnel_id` déjà posé) → un re-run réutilise le tunnel. `provision()` ne consomme que `tunnel_token`/`tunnel_id`/`ssh_hostname`.

**Cas sans tunnel** : étapes 8-9 sautées ; `provision-server.yml` ouvre `22/80/443`. `admin` est quand même créé (chemin privilégié distant + futur re-provisioning), joignable en direct par clé.

### Provider DNS Traefik (ACME DNS-01) — modèle mental

**Distinction clé** (vérifiée : app Swift + docs lego/Traefik/Cloudflare) entre **hébergeur DNS du domaine** et **challenge ACME** :

- Pour un cert Let's Encrypt en **DNS-01**, lego crée un TXT `_acme-challenge.<domaine>` **via l'API du DNS autoritaire** de ce domaine. Donc **le provider du challenge DOIT être l'hébergeur DNS réel du domaine** (impossible de valider un domaine Cloudflare avec l'API DigitalOcean).
- **Le provider DNS n'est PAS choisi à la création du serveur** : il est **dérivé du domaine au moment où on lie un site**, et **s'accumule** sur le serveur (un resolver `letsencrypt-<provider>` par hébergeur DNS rencontré). C'est pourquoi `add-dns-provider.yml` prend une **liste** `dns_providers` et reconstruit toute la config Traefik. (Swift : `Server.traefikDNSIntegrations` ; ici : `Server.traefik_dns_providers: Vec<String>` de codes lego.)
- **Tunnel = AUCUN ACME côté serveur** : un site tunnelé a forcément son DNS chez Cloudflare ET le TLS est terminé au edge (Universal SSL) ; Traefik sert du HTTP nu. Les templates le gardent déjà par `not has_cloudflare_tunnel`. La commande DNS **rejette** donc les serveurs à tunnel.
- **Multi-resolvers** : Traefik supporte N resolvers ; chaque routeur projet choisit le sien via `traefik.http.routers.X.tls.certresolver=letsencrypt-<provider>` (consommé plus tard par le déploiement de sites, non encore construit).

**Mapping `IntegrationType` → code lego → env var** (corrige les bugs du bundle hérité) : `cloudflare`→`CF_DNS_API_TOKEN` (**token scopé, plus le Global API Key** — cohérent avec la migration Bearer), `digitalocean`→`DO_AUTH_TOKEN`, **`HetznerDns`→lego `hetzner`→`HETZNER_API_TOKEN`** (≠ `HETZNER_API_KEY`, ≠ Hetzner Cloud), `vultr`→`VULTR_API_KEY`, `linode`→`LINODE_TOKEN`, `bunny`→`BUNNY_API_KEY`. Le token transite par un **fichier 0600** (SecretFile) lu par `docker_secret: data_src` + env `<VAR>_FILE` — **jamais en argv** (le runner passe les extra-vars en `-e` argv). E-mail ACME = **réglage global** (settings `acme_email`).

**Flux `configure_server_dns_provider` (commande)** : garde (provisionné + pas de tunnel + ACME défini) → résout `(code lego, token)` depuis l'intégration → liste désirée = existants ∪ nouveau → `run_playbook_as_admin(add-dns-provider.yml, ansible_user=deploy)` (les fichiers Traefik vivent dans le home de `deploy`, même si la connexion/escalade est en `admin`) → succès : persiste le code dans `server.traefik_dns_providers` + broadcast.

### Auth Cloudflare = API Token (Bearer)

L'intégration Cloudflare utilise un **API token** (`Authorization: Bearer`), **plus** le Global API Key (`X-Auth-Email`/`X-Auth-Key`, legacy). Concrètement : `IntegrationType::Cloudflare` → `AuthMethod::BearerToken` (comme les providers VPS), creds stockés en `IntegrationCredentials::BearerToken { token }` ; la variante `CloudflareAuth` et `AuthMethod::EmailAndApiKey` ont été **supprimées**. Tous les appels CF passent par `cf_req(... .bearer_auth(token))`.

- **Token recommandé** : _account-owned_ (Manage Account → Account API Tokens) — service principal non lié à un utilisateur, adapté au blob d'équipe partagé.
- **Permissions** : `Account · Cloudflare One Connector: cloudflared · Edit` (tunnel) + `Zone · DNS · Edit` (CNAME) + `Zone · Zone · Read` (lister les domaines), scope **All zones**. ⚠️ Le nom « Cloudflare Tunnel » apparaît comme « Argo Tunnel (Legacy) » — ne pas l'utiliser.
- **R2 retiré** : le minting R2 (`create_r2_token` via l'endpoint **user-level**) est impossible avec un token account-owned et n'était **consommé nulle part** → supprimé. La feature backup gérera ses creds R2 (S3 : access_key = id du token, secret = SHA-256 de la valeur) quand elle sera implémentée.
- **Vérification des droits à l'ajout** : pas d'endpoint d'introspection côté CF (`tokens/verify` ne renvoie que le statut). `validate()` **sonde** donc les groupes requis par des appels lecture : `GET /accounts/{id}/cfd_tunnel` (tunnel), `list_zones` (Zone:Read), `GET /zones/{zone}/dns_records` (DNS). Un groupe manquant → **403 à l'ajout** avec message clair (« Token is missing the '…' permission ») au lieu d'un échec opaque au provisioning. Les probes confirment que le **groupe** est accordé (pas Read vs Edit — le guide couvre Edit). Le chemin succès des 3 probes + `GET /accounts` est **validé contre le vrai Cloudflare** avec un token account-owned correctement scopé.
- **Validé contre le vrai Cloudflare** (curl Bearer, token account-owned) : `POST cfd_tunnel` + ingress `ssh://localhost:22` + token + CNAME proxied + teardown — tout en `success`. La séquence est identique à notre code Rust.
- **`list_zones` corrigé** : `status=active` retiré (les domaines _pending_ étaient masqués) + pagination → tous les domaines remontent.

> ⚠️ **Migration du blob** : une intégration Cloudflare ajoutée avant ce changement (variante `CloudflareAuth`) ne se parsera plus → erreur localisée à l'usage. La **supprimer et la re-créer** avec un API token. (Conforme à la règle « pas de code de migration ».)

---

## 3. Tâches accomplies ✅

- [x] Décision modèle on-target + recherche (uv, alternatives Windows)
- [x] `infra/ssh.rs` : client russh (pure Rust, async, pas de dépendance native)
- [x] Génération keypair ed25519 (`getrandom` + `ssh-key`) + normalisation/validation de clé collée
- [x] Bundle Ansible embarqué (`include_dir`) — playbooks + rôles portés depuis le Swift
- [x] Bootstrap on-target : uv → ansible-core → python3/python3-apt + galaxy (rôles **et** collections)
- [x] Transfer SFTP, runner streamé avec annulation (`CancellationToken` + `tokio::select!`)
- [x] Parsing sortie Ansible (TASK / PLAY RECAP / erreurs)
- [x] Orchestrateur **unifié** : crée **toujours** `deploy` via `sudo` (root / NOPASSWD / mot de passe sudo) + validation anti-lockout
- [x] **Modèle à deux identifiants** : creds **initiaux** (première connexion) vs keypair **managée** dédiée (connexions suivantes), séparés en tout temps ; clé managée **toujours** générée à la création (manuel + cloud) ; creds initiaux **effacés** à `mark_provisioned`
- [x] **Auth ssh-agent** pour serveurs perso (1ʳᵉ connexion) : sélecteur d'identités de l'agent (`list_ssh_agent_identities`) + password ; la clé privée **ne quitte jamais l'agent** (russh `Signer`/`authenticate_publickey_with`). Multiplateforme : socket `$SSH_AUTH_SOCK` (Linux/macOS), named pipe OpenSSH + Pageant (Windows). Plus aucune clé privée collée.
- [x] **Validation avant persistance** (serveurs custom) : `verify_custom_server` teste joignabilité + auth + accès root (root / NOPASSWD / mot de passe sudo via fichier 0600) au clic « Ajouter » ; le serveur n'est créé **que si OK** (sinon erreur dans la modale). Évite les serveurs « bloqués » aux creds invalides. Calqué sur le `testConnection` du Swift.
- [x] Commandes Tauri + events typés + slot AppState, enregistrés dans l'`invoke_handler`
- [x] UI : bouton « Provisionner » + dialogue avec logs live + annulation
- [x] i18n (clés extraites + FR traduit)
- [x] **`deploy` = moindre privilège** : groupe `docker` uniquement, **jamais sudo / NOPASSWD** (déploiement de conteneurs). Nom **codé en dur** (`deploy`, plus de choix UI ni de param `target_user`).
- [x] **Durcissement final** : **root SSH désactivé** (`PermitRootLogin no`), password auth off, fail2ban ; break-glass = **console** provider/hyperviseur.
- [x] **`build.rs` tracke `ansible/`** (`cargo:rerun-if-changed=ansible`) → éditer un playbook re-déclenche le ré-embarquement `include_dir` (sinon il ne détecte pas les changements sur stable).
- [x] **Validé bout-en-bout sur la matrice complète** (5 VM OrbStack fraîches) : auth **agent**/**password**/**root** × escalade **NOPASSWD**/**mot de passe sudo**/root. Sur chaque : `deploy` docker-only (pas de sudo), clé managée déployée, `PermitRootLogin no` + password off **effectifs**, Swarm + fail2ban + Docker actifs, **Traefik `1/1` (running)** sur ces VM bookworm.
- [x] **Injection de la clé publique à la création chez les providers** (DO/Hetzner/Vultr/Linode) :
      `add_provider_server` génère une keypair **bootstrap** (enregistrée via `register_ssh_key` ou inline Linode, injectée → accès root)
      **et** une keypair **managée** dédiée ; crée la VPS avec `ssh_key_ref` ; stocke la bootstrap en `initial_private_key` + `provider_ssh_key_id`.
      DO/Hetzner injectent l'id en **nombre** (voir piège #10), Linode passe la clé brute dans `authorized_keys`.
- [x] **Résolution de l'IP** des VPS `WaitingForIp` : `get_server_ip` par provider + commande `refresh_server_ip` ;
      le frontend (admin) poll toutes les 5 s via `useResolveServerIp` jusqu'au passage `Created` ; les pairs reçoivent par sync.
- [x] **Lifecycle de statut dans le blob** : `Provisioning` au début du run + `Failed` à l'échec (broadcastés et émis localement
      via `broadcast_and_notify`) ; bouton « Provisionner » gardé pendant `WaitingForIp`/`Provisioning`.
- [x] **Cleanup best-effort** de la clé SSH provider à la suppression du serveur (`delete_ssh_key`, sauf Linode).
- [x] **Fiabilisation VPS frais (pré-requis du test cloud réel)** : retry borné de la **première connexion** (`connect_initial_with_retry` dans `service.rs` — deadline 180 s, backoff 5 s, **annulable** via le `CancellationToken`) + **timeout par tentative** (`CONNECT_TIMEOUT` 20 s dans `ssh.rs`, profite aussi à `verify_custom_server`/`validate_managed_user` : plus de hang sur IP morte) — un VPS attribue souvent son IP **avant** que `sshd` accepte. **Attente cloud-init** (`cloud-init status --wait`, gardée par détection → no-op custom) dans `prepare-ssh.yml` + **attente du verrou dpkg** (`fuser`, no-op si absent) dans `provision-server.yml` (les `wait_for_connection` étaient des **no-op en `-c local`** — piège #13). Messages de **progression** ajoutés pour les étapes auparavant muettes (upload, bootstrap, roles, validation) → modale plus figée.
- [x] **Libellés de statut i18n** (`server-card.tsx`) : mapping de clés **statiques** (`t("Created")`, `t("Waiting for IP")`…) au lieu de `t(server.status)` dynamique (non extrait) — les statuts cloud s'affichent désormais traduits.
- [x] **Tunnel Cloudflare (zero-trust SSH)** — code complet :
  - **`connect_via`** (`infra/ssh.rs`) : transport russh sur la stdio de `cloudflared access ssh` (`client::connect_stream` + `tokio::io::join(stdout, stdin)` ; child `kill_on_drop`, feature tokio `process` ajoutée).
  - **Client API CF tunnel** (`integrations/providers/cloudflare.rs`) : `setup_tunnel_for_server` (create tunnel `config_src:cloudflare` + ingress `ssh://localhost:22` + token + DNS CNAME proxied, rollback si échec DNS), `teardown_tunnel`, `list_zones`.
  - **Modèle** : `ServerTunnel` (config désirée + matérialisé `tunnel_id/token/dns_record_id`) + keypair `admin_*` sur `Server`. `strip_sensitive` masque token + clés.
  - **Orchestration** : matérialisation du tunnel dans la commande, install connecteur, **vérif `admin` via tunnel avant fermeture du 22**, durcissement+fermeture sur port 22 (survie `ESTABLISHED,RELATED` + loopback).
  - **UI** : toggle tunnel + select compte CF + select domaine (`list_cloudflare_zones`) + sous-domaine, **dans les dialogs provider ET custom** (composant partagé `CloudflareTunnelField`) ; teardown CF à la suppression.
- [x] **Utilisateur `admin` sur tous les serveurs** : clé app dédiée, **NOPASSWD sudo, jamais root** (pattern automation standard). Créé en `prepare-ssh.yml` (à côté de `deploy`), validé avant durcissement, conservé à `mark_provisioned`. Débloque le re-provisioning (identité persistante).
- [x] **Tunnel validé bout-en-bout sur OrbStack** (serveur custom, **avec ET sans** tunnel) : `connect_via` OK, matérialisation CF (tunnel + DNS CNAME proxied), `cloudflared active`, **port 22 public fermé** (loopback `-i lo` + `ESTABLISHED,RELATED` survivent — pièges #14/#15 confirmés en réel), `deploy docker`/`admin` NOPASSWD, root+password off, Swarm + Traefik `1/1` + fail2ban, **teardown** CF (tunnel+DNS) à la suppression. **API Cloudflare validée en réel** (curl Bearer : accounts/zones/cfd_tunnel/ingress/token/DNS/teardown). Fix **`python3-debian`** (piège #16).

- [x] **Provider DNS Traefik (ACME DNS-01)** — code complet (cette session) :
  - **Fondation `post_provision.rs`** : `connect_admin` (direct par clé `admin` OU `connect_via` cloudflared bundlé si tunnel) + `run_playbook_as_admin` (re-upload bundle dans le home d'`admin`, `ensure_ansible`/`ensure_roles` en NOPASSWD, `SecretFile` 0600 → chemin absolu injecté en extra-var). **Réutilisable tel quel pour le re-provisioning (prio 3).**
  - **Bundle Ansible corrigé** : `vars/main.yml` (mapping token unique, `CF_DNS_API_TOKEN`, `HETZNER_API_TOKEN`), `dns-provider.yml` (un `docker_secret data_src` par provider, ordre add+rotation), `traefik-compose.yaml.j2` (env/secrets uniformes, plus de cas spécial CF email/key), `add-dns-provider.yml` (validation token-fichier).
  - **`IntegrationType::lego_dns_provider()`** + `ProviderInfo.capabilities` exposé à l'UI ; `Server.traefik_dns_providers: Vec<String>` (`#[serde(default)]`).
  - **Réglage e-mail ACME global** : colonne settings `acme_email` (migration `20260525000000`) + modèle/repo + `AcmeEmailCard` (page Settings).
  - **Commande `configure_server_dns_provider`** (events provisioning réutilisés) + `ServerService::{dns_provider_token, add_traefik_dns_provider}` + hook/api + `ConfigureDnsDialog` + bouton carte serveur (provisionné, **sans tunnel** : `managedUsername != null && tunnel === null`).
  - **i18n** : 14 clés extraites + traduites FR.
  - ✅ **Validé end-to-end sur OrbStack** (serveur custom **sans tunnel**, auth password + NOPASSWD) : provisioning OK puis « Configurer le fournisseur DNS » → Cloudflare. Vérifié dans la VM : config statique Traefik avec `certificatesResolvers.letsencrypt-cloudflare` (`email` = réglage global, `storage: …/cloudflare.json`, `dnsChallenge.provider: cloudflare`), `docker secret cloudflare_token` créé + monté, env `CF_DNS_API_TOKEN_FILE=/run/secrets/cloudflare_token`, volume `/home/deploy/traefik/acme` (donc `ansible_user=deploy` correct), Traefik **`1/1`**. ⚠️ Le `data_src` côté `dns-provider.yml` requiert le **`#[serde(default)]`** sur `Server.traefik_dns_providers` (sinon specta le génère optionnel → gérer `?? []` côté UI, fait).

Vérif systématique : `cargo check`/`clippy`/`fmt` clean, **197 tests** ; `tsc`/`lint`/`format` clean (mes sources). **Reste non validé : provider cloud + tunnel** combinés (timing boot-frais, piège #13). Le provider DNS est validé sur OrbStack custom-sans-tunnel.

---

## 4. Reste à faire 🚧

> ✅ **Cloud validé bout-en-bout sur les 4 providers** (DigitalOcean, Hetzner, Vultr, Linode), sans tunnel. ✅ **Tunnel Cloudflare + user `admin`** : validés **bout-en-bout sur OrbStack** (serveur custom, avec/sans tunnel) + **API Cloudflare réelle**. Reste un **smoke test provider cloud + tunnel** (faible risque : seul le timing boot-frais cloud-init/dpkg n'est pas reproduit par OrbStack).

### 🎯 Prochaine session — priorités (dans l'ordre)

1. **Flux de re-provisioning** — **IMPLÉMENTÉ** (commande `reprovision_server` + `provisioning::service::reprovision` + `post_provision::run_playbooks_as_admin`). Reconnecte en `admin` (direct OU `connect_via` tunnel), re-upload le bundle, `ensure_ansible`/`ensure_roles` NOPASSWD, re-joue **prepare-ssh.yml → [cloudflare-tunnel.yml] → provision-server.yml** (tous idempotents ; durcissement en dernier pour que la session admin survive sur serveur à tunnel). Le bouton de la carte serveur devient **« Re-provisionner »** dès que `managedUsername != null` (corrige le piège : « Provisionner » re-jouait le flux first-run → `select_auth(None,None,None)` car `mark_provisioned` efface les creds initiaux). Statut → `Provisioning` pendant le run, restauré à `Ready` (jamais `Failed`). **Reste à valider** : (a) le re-provisioning **direct** sur OrbStack (VM `spin-dns` dispo) ; (b) le chemin **`connect_via` tunnel** de l'exécuteur (non encore exercé, à faire sur un serveur à tunnel).
2. **(faible priorité) Smoke test provider cloud + tunnel** sur un vrai VPS : seule combinaison non couverte. Timing boot-frais (cloud-init/dpkg, piège #13) + install apt du connecteur (`python3-debian`, #16). Le tunnel est prouvé sur OrbStack.
3. **Accès humain : CA SSH** (user + host certs). Gros sujet, à cadrer.
4. **Petits** : vérification de la clé d'hôte (remplacer `AcceptAnyKey`), suppression de `scroll-area.tsx`.
5. **(plus tard) Déploiement de sites → serveur** : c'est lui qui **déclenchera réellement** `configure_server_dns_provider` (provider dérivé du domaine lié) et consommera le `certresolver` par projet. La commande DNS manuelle actuelle est le bloc de base testable en attendant.

> Avant de coder : `bindings.ts` se régénère au `tauri dev` (**à relancer** — pas tourné cette session ; les types `acmeEmail`/`capabilities`/`traefikDnsProviders`/`configureServerDnsProvider` en dépendent). Toute édition de playbook nécessite un rebuild Rust (tracké par `build.rs`).

### À valider

- [x] **Cloud bout-en-bout sur un vrai provider** (sans tunnel) : validé sur **DO, Hetzner, Vultr et Linode**.
- [x] **Tunnel Cloudflare bout-en-bout sur OrbStack** (serveur custom) : matérialisation (tunnel + DNS CNAME proxied), `admin` via `connect_via`, **port 22 public fermé**, `deploy`/`admin` via tunnel, Traefik `1/1`, teardown CF à la suppression. + API CF réelle (curl).
- [x] **Provider DNS Traefik bout-en-bout sur OrbStack** (serveur custom **sans tunnel**) : provisioning → `configure_server_dns_provider` (Cloudflare) → resolver `letsencrypt-cloudflare` + secret `cloudflare_token` + env `CF_DNS_API_TOKEN_FILE` + e-mail ACME global, Traefik `1/1`. Éprouve aussi `post_provision::run_playbooks_as_admin` (reconnexion `admin` **directe**).
- [x] **Re-provisioning bout-en-bout sur OrbStack** (bookworm, sans tunnel) : bouton « Re-provisionner » → reconnexion `admin` → re-jeu prepare-ssh + provision-server (restart Docker, pièges #18/#19) → **config DNS préservée**, Traefik `1/1`.
- [x] **Premier provisioning sur trixie (Debian 13)** : `deploy`/`admin`, durcissement (root off, password off), Swarm + Traefik `1/1` + fail2ban — pas d'erreur BPF (cf. piège #6 réfuté).
- [ ] **Provider cloud + tunnel** (vrai VPS) : seul combo restant — surtout pour le timing boot-frais (cloud-init/dpkg) vs l'install apt du connecteur. Non bloquant.
- [ ] **Chemin d'échec anti-lockout** (tunnel KO → vérif `admin` échoue → 22 **reste ouvert**, retryable) : non testé (seul le happy path l'a été).
- [ ] **`run_playbook_as_admin` via `connect_via` tunnel** : la commande DNS l'a exercé en **direct** (sans tunnel) ; le chemin tunnel (`connect_via` + cloudflared bundlé) de l'exécuteur reste à valider (un provider DNS n'a aucun sens sur un serveur à tunnel, donc à exercer via le futur re-provisioning).

### Features séparées (playbooks déjà bundlés, commandes à câbler)

- [x] **DNS provider Traefik** (`add-dns-provider.yml`) — câblé via `post_provision::run_playbook_as_admin` ; vars `acme_email` (réglage global) / `provider_name` / `dns_providers` / `provider_token_file` (0600) / `ansible_user=deploy`. **Code complet, validation end-to-end en attente** (priorité 0 ci-dessus).

### Modèle d'identités & accès (état)

`deploy` (groupe `docker`, **pas de sudo**) = déploiement ; **`admin`** (clé app, NOPASSWD sudo, **jamais root**) = gestion privilégiée, **sur tous les serveurs** ; **root SSH désactivé** + **password auth off**. Break-glass privilégié = **`admin` (via tunnel si lockdown, sinon direct par clé)** + **console** du provider/hyperviseur.

| Besoin                    | Identité                                                  | Clé détenue par     | État                                                                  |
| ------------------------- | --------------------------------------------------------- | ------------------- | --------------------------------------------------------------------- |
| Déploiement (containers)  | `deploy` (docker, pas sudo)                               | l'app (clé managée) | ✅ fait                                                               |
| Gestion / re-provisioning | `admin` (clé uniquement + NOPASSWD sudo, **jamais root**) | l'app               | ✅ **identité créée** ; flux de re-provisioning à câbler (priorité 3) |
| **Accès humain** (équipe) | —                                                         | toi / les membres   | 🚧 **console** pour l'instant ; cible = **CA SSH**                    |

- [ ] **Accès humain via CA SSH** (best practice équipe) : l'équipe (déjà identité crypto age+iroh) agit comme **CA SSH** ; le provisioning ajoute la CA en `TrustedUserCAKeys` ; chaque membre obtient un **certificat court** pour se connecter. Remplace les `authorized_keys` par membre (sprawl). _Interim possible_ : autoriser optionnellement la clé publique du membre à la création (solo/petite équipe), à remplacer par la CA ensuite. **Décision : on reste sur la console pour l'instant ; pas d'accès SSH humain bricolé via les clés de l'app.**

### Améliorations

- [x] **become password sécurisé** : le mot de passe sudo (champ UI) est écrit dans un fichier **0600** via SFTP (jamais en argv), utilisé **(1)** par le bootstrap pour l'`apt install python3/python3-apt` (`sudo -S < fichier`, seul step privilégié hors Ansible) **et (2)** par les playbooks via `--become-password-file` ; supprimé après le run. Permet de créer `deploy` sur un serveur sans NOPASSWD.
- [ ] Supprimer `src/components/ui/scroll-area.tsx` (ajouté via CLI mais finalement inutilisé — voir piège #9).
- [x] **Libellés de statut i18n** : `ServerCard` rendait `t(server.status)` avec une clé **dynamique** (`waiting_for_ip`, `created`…) que l'extracteur ne voyait pas → affichage brut. Résolu par un mapping de clés **statiques** (`t("Created")`…) + traductions FR.
- [x] **Pagination régions/tailles/images** (4 providers) : `per_page`/`page_size` au max + suivi des pages en filet de sécurité (trait `ListPage` + helper `fetch_all` dans `providers/mod.rs`). Corrige la troncature DO (20/page) et fiabilise tout. Validé contre l'API Linode réelle.
- [x] **Hetzner : image consciente de l'architecture** : on résout l'archi du `server_type` choisi (x86/arm) puis on prend une image Debian compatible — corrige le HTTP 412 sur les types CAX (arm).
- [x] **Linode : `region_prices` ≠ disponibilité** : ce champ ne liste que les _overrides de prix_ (0–2 régions), pas la disponibilité → on mettait `available_regions` à tort, masquant les types abordables. Corrigé en laissant `available_regions` vide (dispo partout).
- [ ] **Sélection d'image cloud** : DO/Vultr/Linode prennent le **dernier** Debian renvoyé par l'API (`next_back`/`rfind`, ordre non strictement garanti) ; Hetzner est correct (arch + `sort=created:desc`). Fonctionne en pratique ; à fiabiliser un jour en parsant la version majeure. **Non bloquant.**
- [ ] **Vérification de la clé d'hôte** : `infra/ssh.rs` accepte actuellement n'importe quelle clé serveur (`AcceptAnyKey`, équivalent `StrictHostKeyChecking=no`) — acceptable pour une VPS fraîche dont la clé est inconnue, mais ouvre au MITM. Cible : **host certificates** signés par la CA host (cf. CA SSH) → confiance via `@cert-authority` au lieu du TOFU. À traiter avec la CA SSH.

---

## 5. Pièges rencontrés 🪤 (et leur résolution)

1. **uv ≠ Python des modules.** `uv tool install ansible-core` fournit le Python du _controller_ (qui exécute `ansible-playbook`). Mais Ansible exécute ses **modules** avec un Python **sur la cible**, requis même en `-c local`. Côté Debian, ce doit être le **python3 système + python3-apt** (le module `apt` a besoin des bindings natifs, impossibles à mettre dans l'env isolé d'uv). → `bootstrap.rs` installe `python3 python3-apt` si absent. (No-op sur une image cloud qui les a déjà.)

2. **`ansible-core` n'embarque AUCUNE collection** (seulement `ansible.builtin`). Les rôles geerlingguy utilisent `community.general` (`timezone`, `ufw`) et le rôle traefik `community.docker`. → `requirements.yml` a une section `collections:` + `ensure_roles` fait `ansible-galaxy collection install`. (Le Swift installait le paquet `ansible` complet = ~70 collections bundlées.)

3. **`ansible_user` indéfini en `-c local`.** C'est une variable de _connexion SSH_ ; sans inventaire (modèle push), elle n'existe pas. Le rôle traefik l'utilise (`owner: {{ ansible_user }}`). → fournie en extra-var = utilisateur géré (dans `service.rs`). Beaucoup d'autres vars du rôle traefik (`acme_email`, `providers`…) sont **gardées** par `{% if providers is defined and length>0 %}` → sautées dans le cas de base, donc PAS un problème (vérifier les guards avant de patcher !).

4. **~~Ne PAS persister la keypair app avant succès.~~ (Résolu par le modèle à deux identifiants.)** Anciennement, un seul champ clé était réutilisé : persister la clé managée trop tôt faisait que `select_auth` la préférait au password pour la connexion _initiale_ (alors qu'elle n'était pas encore autorisée). → Désormais la clé managée vit dans des champs **séparés** (`managed_*`) et n'est **jamais** sélectionnée pour la première connexion (`initial_config` ne lit que `initial_private_key`/`password`). Elle peut donc être générée et stockée dès la création, sans risque.

5. **Ordre anti-lockout.** Le durcissement désactive root SSH (`PermitRootLogin no`) + password auth ; après ça, le seul accès SSH est `deploy` par clé managée (+ console en secours). Si la clé de `deploy` est mal déployée, on est enfermé dehors. → `validate_managed_user` (reconnexion par clé en tant que `deploy`) **avant** `provision-server.yml`, pendant que l'accès initial marche encore.

6. **OrbStack : erreur BPF historique = noyau OrbStack ancien, PAS Debian/trixie.** Sur des VM **antérieures**, traefik échouait (`bpf_prog_query(BPF_CGROUP_DEVICE) operation not permitted`) → `0/1`. Le doc l'attribuait à « trixie » — **réfuté empiriquement** : le **noyau est fourni par OrbStack** (`uname -r` → `*-orbstack`) et **partagé par toutes les machines**, donc indépendant de la version Debian. Sous cgroup v2, le contrôle d'accès aux devices se fait par un programme **eBPF `BPF_PROG_TYPE_CGROUP_DEVICE`** que runc attache ; au démarrage il appelle `BPF_PROG_QUERY` (exige `CAP_SYS_ADMIN`/`CAP_BPF`), refusé sur un noyau au BPF restreint → EPERM. **Test (cette session) sur le noyau OrbStack actuel `7.0.5-orbstack`** : bookworm ET trixie, même noyau, cgroup v2 ; `docker run`, conteneur avec port, **et service Swarm `--publish mode=host` (scénario Traefik)** → tous **`1/1`/OK**, aucune erreur BPF (Docker 26.1.5, runc 1.1.15, containerd 1.7.24). ⇒ L'échec venait d'un **noyau OrbStack plus ancien** (les « VM antérieures »), corrigé depuis. Ce n'est ni notre code, ni Debian, ni reproductible aujourd'hui. (À ne pas confondre avec le piège #19 : `iptables: No chain/target/match`, réseau, bien réel.)

7. **OrbStack : SSH proxy vs sshd propre.** Le SSH par défaut d'OrbStack est un **proxy** (`localhost:32222`, sa propre clé, username `user@machine`). Il **casse notre validation** (qui se reconnecte avec la clé déposée dans la machine, que le proxy ignore). → pour tester, installer le **sshd propre** de la machine et la joindre par son **IP** (les machines OrbStack ont une IP routable depuis le host, ex. `192.168.139.116`).

8. **WebKit (Tauri macOS) + flex + ScrollArea.** Le `Viewport` de Base UI ScrollArea est en `height:100%`, qui ne se résout pas contre un flex-item sur WebKit → le contenu débordait. **shadcn lui-même n'utilise pas ScrollArea pour ses dialogs scrollables** : il utilise `overflow-y-auto` natif **sur le flex-item** + `max-h`. → c'est ce qu'on a retenu (le scroll natif sur le flex-item ne nécessite aucune résolution de `%`).

9. **Erreur frontend affichée en brut (`{{detail}}`).** Tout nouveau `kind` d'`AppError` doit être mappé dans `translateAppError` (`src/lib/utils.ts`) sinon le template i18n n'est pas interpolé. (Le kind `"ssh"` manquait.)

10. **Clé SSH provider : 4 conventions différentes.** Linode prend la **clé publique brute** dans `authorized_keys` à la création de l'instance (pas d'enregistrement préalable — `register_ssh_key` renvoie la clé telle quelle, `registered_id: None`). DO/Hetzner/Vultr **enregistrent** d'abord la clé (`/account/keys`, `/ssh_keys`, `/ssh-keys`) → id. **Subtilité** : DO et Hetzner attendent l'id en **entier JSON** dans `ssh_keys` (un id passé en chaîne serait interprété comme fingerprint/nom et échouerait) ; d'où le helper `ssh_key_value` qui parse en `u64` → nombre, sinon chaîne. Vultr accepte des ids string. Le champ unifié `CreateServerParams.ssh_key_ref` porte « id ou clé brute » selon le provider.

11. **Deux clés app pour le cloud (bootstrap éphémère, managée durable).** Un serveur cloud génère **deux** keypairs app distinctes : la **bootstrap** (publique injectée chez le provider → root pour la première connexion, stockée en `initial_private_key`) et la **managée** (déployée sur `deploy`, pour le déploiement). La bootstrap est **éphémère** : `mark_provisioned` l'efface, car le durcissement coupe **root SSH** (`PermitRootLogin no`) et password auth → elle ne sert plus à rien. Côté provider, sa clé enregistrée (`provider_ssh_key_id`) est nettoyée à la suppression du serveur.

12. **`Box<dyn AgentStream>` casse l'inférence `Send` (rustc #102211).** Le client agent russh est générique sur le stream. Le typer en trait object boxé (`.dynamic()`) puis le retenir à travers un `await` fait échouer la preuve `Send` du futur jusqu'à la commande Tauri (« implementation of Send is not general enough » / « higher-ranked lifetime error »), peu importe la référence retenue (`&Server`, `state.provisioning`…). → On garde le **type concret par plateforme** (`UnixStream` ; named pipe / Pageant) et on factorise via des fns **génériques sur `S` concret** (`auth_via_agent`, `agent_identities`). Aucun `dyn` retenu à travers un `await`. (Corollaire : passer `provision()` en arguments **possédés** plutôt que `&Server`/`&str` évite aussi de capturer des références externes dans le futur de la commande.)

13. **VPS frais : IP avant `sshd`, et cloud-init tient le verrou apt.** Un VPS cloud attribue souvent son IP (statut `Created`, bouton actif) **avant** que `sshd` accepte → 1ʳᵉ connexion « refused ». Et cloud-init lance apt au 1ᵉʳ boot → contention dpkg avec nos rôles apt. OrbStack ne le montrait pas (VM déjà bootées/settled). → **retry borné + timeout** de la connexion initiale (Rust, annulable) ; `cloud-init status --wait` dans `prepare-ssh.yml` ; attente du verrou `fuser` dans `provision-server.yml`. **Piège dans le piège** : `wait_for_connection` est un **no-op en `-c local`** (il teste la connexion _locale_, toujours up — pas le vrai `sshd` ni cloud-init), d'où l'attente cloud-init explicite. russh n'a pas de timeout de connexion intégré → `tokio::time::timeout` autour de `client::connect`.

14. **Fermer le port SSH sans se lockout (le cœur du tunnel).** Tension : `deploy` n'a **pas** de sudo, et après durcissement il n'existe **aucun** login SSH privilégié (root off, password off) → fermer le 22 est une op privilégiée qui ne peut pas appartenir à `deploy`. **Deux faits** (vérifiés sur le template `geerlingguy.firewall`) débloquent tout sans gymnastique : (1) le script accepte `ESTABLISHED,RELATED` **avant** le `DROP` final et garde la policy `ACCEPT` pendant le rebuild → une connexion **déjà établie** sur le 22 **survit** à la fermeture (seules les _nouvelles_ sont bloquées) ; (2) `-i lo -j ACCEPT` → `localhost:22` reste joignable, donc le tunnel (cloudflared → loopback) marche après lockdown. Conséquence : `provision-server.yml` ferme le 22 (`firewall_allowed_tcp_ports: []`) **sur le port 22** sans tuer son propre run, et **pas besoin** de faire passer le durcissement par le tunnel ni d'un playbook de fermeture séparé. La voie **UFW** héritée du rôle cloudflared était un **no-op** chez nous (`firewall_disable_ufw: true`, on est en iptables) → retirée.

15. **`admin` (et pas `deploy`) doit posséder le bundle pour les ops privilégiées post-lockdown.** Le bundle Ansible + le runtime uv vivent dans le home de l'utilisateur **initial** (connexion d'origine). Après lockdown, seul `admin` est joignable (via tunnel), mais son home n'a pas le bundle. C'est pourquoi la fermeture du 22 est **intégrée au run `provision-server.yml`** (exécuté par l'utilisateur initial, qui a le bundle, avant que sa session ne disparaisse), pas faite séparément par `admin`. `admin` reste pour les ops **futures** (re-provisioning) qui re-uploaderont le bundle dans son home. La vérif tunnel se fait en tant qu'`admin` (`connect_via`) juste pour prouver le chemin privilégié, sans rien exécuter de lourd.

19. **Re-provisioning : le flush iptables casse le réseau Docker → restart Docker requis.** `provision-server.yml` (pre_tasks) flush iptables + `geerlingguy.firewall` reconstruit la table filter → **efface les chaînes Docker** (`DOCKER`/`docker_gwbridge`). Au 1ᵉʳ provisioning Docker est installé **après** le firewall (il programme ses chaînes alors) ; au re-provisioning Docker tourne déjà et n'est pas redémarré → nouveaux conteneurs en échec : `iptables: No chain/target/match by that name` (publication de port impossible) → service à **`0/1`**. → `reprovision` passe `is_reprovision=true` ; `provision-server.yml` **redémarre Docker** (avant le déploiement Traefik) pour reprogrammer ses chaînes. **À ne pas confondre avec le piège #6** (OrbStack trixie, erreur **BPF/cgroup**, Traefik ne démarre jamais) : ici l'erreur est `No chain/target/match` (≠ BPF), Traefik tournait `1/1` avant le re-provisioning, et un `systemctl restart docker` répare — preuve que c'est bien le réseau iptables, pas une limite noyau.

18. **Re-provisioning : re-rendre les providers DNS existants, sinon `docker_config` casse + perte de resolver.** Le rôle traefik a un chemin **base** (`provider_name is not defined`, via `provision-server.yml`) qui fait `docker_config: state: present`. Les configs Docker sont **immuables** : si le contenu **diffère**, le module **supprime** l'ancienne config — impossible si elle est **en usage par le service en cours** (`400 ... config is in use`). Au re-provisioning d'un serveur ayant un provider DNS, `provision-server.yml` re-rendait la config **de base (sans resolver)** ≠ config courante (avec resolver) → suppression de config en usage → échec, ET aurait **écrasé le resolver**. → `reprovision` réinjecte `dns_providers` (= `server.traefik_dns_providers`) + `acme_email` dans `provision-server.yml` (le rôle traefik dérive `providers` de `dns_providers`) : la config re-rendue est **byte-identique** (même hash `ansible_key`) → `docker_config` **no-op**, resolver préservé. Le chemin **`dns-provider.yml`** (`provider_name` défini), lui, gère déjà le remplacement en arrêtant le stack d'abord — c'est pourquoi `configure_server_dns_provider` n'a jamais ce souci.

17. **Secret en extra-var = fuite argv ; `docker_secret data_src` veut un chemin ABSOLU.** Le runner passe les extra-vars en `-e '<json>'` sur l'**argv** du `ansible-playbook` distant (visible en `ps`) — exactement ce que le fichier become-pass évite. Un token DNS ne doit donc **jamais** y transiter : on l'écrit dans un **fichier 0600** (SFTP) et `docker_secret: data_src` le lit, en ne passant que le **chemin** en extra-var (non secret). **Sous-piège** : les modules Ansible s'exécutent dans un tmp dir, donc un `data_src` **relatif** ne résout pas contre le cwd du playbook → `run_playbook_as_admin` résout `$HOME` distant (`echo "$HOME"`) et injecte un **chemin absolu** dans la var. (lego accepte aussi le suffixe `_FILE` côté Traefik, d'où env `<VAR>_FILE=/run/secrets/<provider>_token`.)

16. **`deb822_repository` exige `python3-debian` sur la cible.** Le rôle `cloudflared` ajoute le dépôt Cloudflare via le module `deb822_repository`, qui requiert le paquet **`python3-debian`** (≠ `python3-apt` posé par le bootstrap). Sur une Debian fraîche il est absent → `python3-debian is not installed, and install_python_debian is False`. → ajouté aux deps apt de `cloudflare-tunnel.yml` (pre_tasks, avant le rôle). **Découvert au 1ᵉʳ run réel du rôle cloudflared** : le tunnel n'avait jamais été exécuté end-to-end avant cette session (la validation cloud des 4 providers était sans tunnel).

---

## 6. Points d'attention pour la suite ⚠️

- **`bindings.ts` est auto-généré** par tauri-specta au `tauri dev` — ne jamais l'éditer à la main ; après un changement de signature Rust, relancer le dev pour régénérer.
- **`include_dir` embarque à la compilation** — modifier un fichier de `src-tauri/ansible/` nécessite un **rebuild Rust** pour être pris en compte.
- **i18n** : jamais de clé ajoutée à la main. Utiliser `t("…")` puis `vp run i18n:check` (extraction). Les nouvelles clés FR sont **vides** → à traduire ensuite.
- **CLI vp** : `vp dlx <pkg>` (équivalent npx/bunx), `vp exec <bin-local>`, `vp run <script>`, `vp fmt`, `vp run lint`, `vp exec tsc --noEmit`. **Ne jamais lancer `vp dev`/`tauri dev`/`tauri build`.**
- **clippy strict** : pas de `#[allow(clippy::…)]` ; corriger le code. (Les warnings `dead_code` sont normaux et transitoires en construction bottom-up, jusqu'à ce que la commande Tauri consomme la chaîne.)
- **Re-auditer les vars de playbook** à chaque nouveau flux activé (tunnel, DNS) : distinguer vars **gardées** (`{% if … %}`) des vars **non-gardées** avant de fournir/patcher.
- **Privilèges de `deploy`** : compte **moindre privilège** — uniquement le groupe `docker` (ajouté par `geerlingguy.docker`), **pas de sudo, pas de NOPASSWD**. Son seul rôle est de déployer des conteneurs. NB : le groupe `docker` est root-équivalent (escape via bind-mount), inhérent à Swarm (rootless non supporté) — d'où la séparation avec `admin`.
- **`admin` = identité de gestion privilégiée** (sur **tous** les serveurs) : clé app dédiée, **NOPASSWD sudo, jamais root** (pattern automation standard ; `admin ALL=(ALL) NOPASSWD:ALL` dans `sudoers.d/admin`). Joignable par clé en direct (pas de tunnel) ou via `connect_via` (lockdown tunnel). `mark_provisioned` le **conserve** (contrairement aux creds initiaux). C'est une clé **app**, pas une clé humaine (accès humain = console / **CA SSH** à venir).
- **App → serveur à tunnel = toujours via `connect_via` + cloudflared bundlé.** Une fois le 22 fermé, **toute** connexion de l'app au serveur (re-provisioning `admin`, futur déploiement `deploy`) doit passer par `connect_via` (`cloudflared access ssh --hostname ssh.<zone>`) avec le binaire **bundlé** (`paths::cloudflared_binary_path()`) — jamais en TCP direct. Le binaire doit donc être extrait/présent, sinon « cloudflared binary not found ». Brancher sur `server.tunnel.is_some()` : direct vs tunnel.
- **Break-glass / accès admin** : **root SSH désactivé** (`PermitRootLogin no`, CIS). Break-glass privilégié = **`admin`** (clé app) + **console** du provider/hyperviseur. Custom + agent : l'utilisateur d'origine (sudo + clé agent humaine) reste un accès humain. **Accès humain équipe** : toujours **console / CA SSH à venir** — `admin` est une clé **app**, pas une clé membre.
- **Tunnel = lockdown total** : avec un tunnel, `firewall_allowed_tcp_ports: []` ferme **80/443 ET 22** ; tout l'ingress (SSH + futur HTTP par projet) passe par cloudflared (sortant, port 7844). Sans tunnel : `22/80/443` ouverts. Le tunnel est proposé pour les serveurs **provider ET custom** (champ partagé `CloudflareTunnelField` + `useCloudflareTunnelField`, DRY entre les deux dialogs ; `AddCustomServerParams.tunnel`/`AddProviderServerParams.tunnel`).
- **Après provisioning, on bascule sur les creds managés** : `mark_provisioned` pose `managed_username` et **efface tous** les secrets initiaux (`password`, `initial_private_key`, `initial_agent_public_key`) — root SSH + password auth coupés les rendent inutiles. Le déploiement futur se connecte via `managed_username` + `managed_private_key` (= `deploy`/docker). Critère « provisionné » = `managed_username.is_some()`.
- **ssh-agent doit être dispo au provisioning** : on ne stocke que la clé **publique** choisie ; au provisioning on re-signe via l'agent. Si l'agent a oublié la clé → erreur claire (`ssh-add` + réessayer). Disponibilité : macOS OK (launchd), Linux selon la session (gnome-keyring/systemd), **Windows : service `ssh-agent` désactivé par défaut** (ou Pageant). `list_ssh_agent_identities` renvoie une liste **vide** si pas d'agent → l'UI bascule sur le password.
- **Cible Debian/Ubuntu uniquement** (apt, iptables, rôles geerlingguy). La cible doit avoir **accès internet** (PyPI/Galaxy/installeur uv).
- **On crée TOUJOURS un user `deploy`** (jamais « gérer l'utilisateur existant »). Il n'y a pas de « serveur non-root » : on se connecte (root, ou user + sudo) et on crée `deploy` via `sudo`. Le `sudo` est satisfait soit par **NOPASSWD** (défaut Raspberry Pi OS / OrbStack), soit par le **mot de passe sudo** saisi dans l'UI (passé via `--become-password-file`). Sans l'un des deux → `prepare-ssh` échoue à `become`.

---

## 7. Comment tester en local (OrbStack) — matrice serveur custom

orb ne couvre que les **serveurs custom** (le cloud exige un vrai VPS). La matrice **auth × escalade sudo** se monte avec une VM par cas. Recette par VM (toutes : `orb create debian <vm>` puis installer openssh-server) :

| VM                           | Setup                                                                                                                                    | App : Add custom server                                   |
| ---------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------- | --------------------------------------------------------- |
| **agent + NOPASSWD**         | clé agent dans `~florian/.ssh/authorized_keys` ; NOPASSWD (défaut orb)                                                                   | `florian`, **SSH agent**, sudo password vide              |
| **agent + sudo password**    | + `chpasswd florian:<pw>` ; remplacer `/etc/sudoers.d/orbstack` par `florian ALL=(ALL:ALL) ALL` (**en dernier**, sinon `orb sudo` casse) | `florian`, **SSH agent**, **Sudo password=`<pw>`**        |
| **password + NOPASSWD**      | `chpasswd florian:<pw>` ; **pas** de clé ; password auth `yes` par défaut                                                                | `florian`, **Password=`<pw>`**, sudo password vide        |
| **password + sudo password** | `chpasswd florian:<pw>` ; retirer NOPASSWD                                                                                               | `florian`, **Password=`<pw>`** + **Sudo password=`<pw>`** |
| **root**                     | clé agent dans `/root/.ssh/authorized_keys` ; `PermitRootLogin prohibit-password` (défaut)                                               | **`root`**, **SSH agent**, sudo password vide             |

Prérequis host : `ssh-add ~/.ssh/id_ed25519` (charger la clé dans l'agent, sinon absente du sélecteur). IPs en DHCP → `orb list`.

**Vérif post-provisioning** (sans privilège, via `deploy`) :

```bash
orb -m <vm> -u deploy sh -c 'echo "groupes: $(id -nG)"; sudo -n true 2>/dev/null && echo SUDO_KO || echo "sudo: NON (ok)"; \
  grep -rhiE "^(permitrootlogin|passwordauthentication)" /etc/ssh/sshd_config /etc/ssh/sshd_config.d/ 2>/dev/null; \
  docker info 2>/dev/null | grep Swarm:; docker service ls'
# attendu : groupes "deploy docker" | sudo NON | permitrootlogin no | passwordauthentication no | Swarm active | traefik 1/1
```

> Note : ne **pas** ajouter de drop-in `sshd_config.d` activant le password auth — il **masquerait** le `no` du durcissement (les drop-ins l'emportent). Le défaut bookworm est déjà `yes`, suffisant pour la 1ʳᵉ connexion ; le durcissement le coupe ensuite proprement.
