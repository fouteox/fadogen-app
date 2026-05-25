# Provisioning VPS — État, reste à faire & pièges

Document de passation pour la fonctionnalité de **provisioning de serveurs** (branche `feat/provisioning-ssh`).
Dernière mise à jour : 2026-05-25.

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
        └── service.rs                    # provision() : crée TOUJOURS le user deploy (sudo) + validation fail-safe
```

**Frontend** : `src/components/servers/provision-server-dialog.tsx` (logs live ; plus de champ « user », `deploy` codé en dur), `provider-server-dialog.tsx` (création cloud), `custom-server-dialog.tsx` (sélecteur d'identité **ssh-agent** ou password ; `Select.Value` compact pour rester dans la largeur de modale), `server-card.tsx` (polling IP + gating du bouton), `hooks/queries/use-servers.ts` (`useProvisionServer`/`useCancelProvisioning`/`useResolveServerIp`/`useSshAgentIdentities`), `lib/api.ts` (wrappers).

### Modèle à deux identifiants (clef de voûte)

On **distingue en tout temps la première connexion des suivantes**. Chaque serveur porte deux jeux de creds **séparés** dans le blob, jamais confondus :

- **Initiaux** (première connexion uniquement) : `username` + (`initial_agent_public_key` **ou** `initial_private_key` **ou** `password`).
  - _Manuel_ : une **identité du ssh-agent** (clé publique choisie ; la clé privée reste dans l'agent) **ou** un password. **Plus de clé privée collée.**
  - _Cloud_ : une keypair **bootstrap** générée par l'app et injectée chez le provider (accès root), stockée en `initial_private_key`.
- **Managés** (toutes les connexions suivantes) : `managed_username` + `managed_private_key`/`managed_public_key` — une keypair app **dédiée, unique par serveur, toujours générée à la création** (manuel _et_ cloud), déployée au provisioning.

Sélection d'auth explicite : `initial_config()` (première) vs la connexion managée (suivantes). Critère « provisionné » = `managed_username.is_some()`. À `mark_provisioned`, on **efface** `password` + `initial_private_key` (morts après durcissement) ; la keypair managée, déjà stockée, n'est pas touchée.

### Flux `provision()` (service.rs)

L'utilisateur géré est **toujours `deploy`** (nom non configurable, constante `MANAGED_USER`).

1. `connect` avec les creds **initiaux** (`initial_config` → `select_auth` : **agent > clé > password**)
2. `upload_files` (bundle → `~/.spin/ansible`, relatif au home, pas de sudo)
3. si un **mot de passe sudo** existe : l'écrire dans un fichier **0600** (SFTP) → réutilisé par le bootstrap **et** les playbooks (`--become-password-file`), supprimé à la fin
4. `ensure_ansible` (uv + ansible-core + python3/python3-apt ; l'`apt` privilégié passe par `sudo -S < fichier` / NOPASSWD / root)
5. `ensure_roles` (galaxy : rôles + collections)
6. `prepare-ssh.yml` (`become: true`) crée **toujours** `deploy` + déploie la clé **managée**. La création passe par `sudo` : no-op si root, sinon mot de passe sudo ou NOPASSWD. **Pas de cas « non-root sans création de user ».**
7. **validation fail-safe** : reconnexion en tant que `deploy`, par la clé **managée**, **avant** le durcissement (sinon lockout)
8. `provision-server.yml` (`-c local`, durcissement [**root SSH off**, password off, fail2ban] + Docker/Swarm + Traefik)
9. nettoyage du fichier sudo + `mark_provisioned` : pose `managed_username=deploy` + Ready, **efface tous** les creds initiaux (`password`, `initial_private_key`, `initial_agent_public_key`)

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

Vérif systématique : `cargo check`/`clippy`/`fmt` clean, **195 tests** ; `tsc`/`lint`/`format` clean (bindings régénérés au `tauri dev`).

---

## 4. Reste à faire 🚧

> ✅ **Cloud validé bout-en-bout sur les 4 providers** (DigitalOcean, Hetzner, Vultr, Linode) : création VM → résolution IP → provisioning `failed=0` → `deploy` docker-only + root SSH off + Traefik. Fait. _(Correctifs de la session : Hetzner 412 = image consciente de l'architecture ; Linode « que des chers » = `region_prices` ≠ disponibilité → `available_regions` vide ; **pagination** des régions/tailles/images pour les 4 providers ; corps d'erreur API remonté. Voir Tâches accomplies.)_

### 🎯 Prochaine session — priorités (dans l'ordre)

1. **Tunnel Cloudflare** (`cloudflare-tunnel.yml` + `close_ssh_port`) — réintroduire `connect_via` (transport russh sur `cloudflared access ssh`). Voir « Features séparées ».
2. **DNS provider Traefik** (`add-dns-provider.yml`) + réglage e-mail ACME côté app.
3. **Flux de re-provisioning + `admin` user** (voir « Modèle d'identités ») — actuellement on **ne peut pas** re-provisionner (creds initiaux effacés). C'est le prérequis pour toute gestion ultérieure.
4. **Accès humain : CA SSH** (user + host certs) — voir « Modèle d'identités ». Gros sujet, à cadrer.
5. **Petits** : vérification de la clé d'hôte (remplacer `AcceptAnyKey`), suppression de `scroll-area.tsx`. _(Libellés de statut i18n + sélection d'image cloud : faits.)_

> Avant de coder : relancer `tauri dev` une fois (régénère `bindings.ts`), et garder à l'esprit que toute édition de playbook nécessite un rebuild Rust (tracké par `build.rs`).

### À valider

- [x] **Cloud bout-en-bout sur un vrai provider** : validé sur **DO, Hetzner, Vultr et Linode** (création + injection clé + résolution IP + provisioning OK).

### Features séparées (playbooks déjà bundlés, commandes à câbler)

- [ ] **Tunnel Cloudflare** (`cloudflare-tunnel.yml`) + `close_ssh_port` — nécessite de **réintroduire `connect_via`** (transport custom russh branché sur `cloudflared access ssh`, retiré car inutilisé). Mémo : `infra/ssh.rs` exposait déjà ce hook ; russh accepte un `AsyncRead+AsyncWrite` arbitraire comme transport.
- [ ] **DNS provider Traefik** (`add-dns-provider.yml`) — vars : `acme_email`, `provider_name`, `dns_providers`, creds. Réglage e-mail ACME à ajouter côté app.

### Modèle d'identités & accès (décision + roadmap)

État actuel : `deploy` (groupe `docker`, **pas de sudo**) = identité de déploiement de l'app ; **root SSH désactivé** + **password auth off** ; break-glass = **console** du provider/hyperviseur. Ce sont **trois préoccupations distinctes**, à ne pas confondre :

| Besoin | Identité | Clé détenue par | État |
|---|---|---|---|
| Déploiement (containers) | `deploy` (docker, pas sudo) | l'app (clé managée) | ✅ fait |
| Gestion / re-provisioning | `admin` (clé uniquement + sudo sans mot de passe, audité — **jamais root**) | l'app | 🚧 à ajouter **quand** le re-provisioning sera implémenté (pattern automation standard) |
| **Accès humain** (équipe) | — | toi / les membres | 🚧 **console** pour l'instant ; cible = **CA SSH** |

- [ ] **Utilisateur `admin` dédié** : à créer **uniquement** quand l'app aura besoin de re-jouer des playbooks sur un serveur existant. Clé app, clé uniquement, `NOPASSWD` **sur ce compte dédié** (pas sur `deploy`). N'utilise PAS root. Ne **règle pas** l'accès humain (clé app, pas clé membre).
  - **Gap actuel à connaître** : re-provisionner un serveur **déjà** provisionné est **impossible** aujourd'hui — `mark_provisioned` efface les creds initiaux et `deploy` n'a pas sudo, donc plus aucun chemin privilégié contrôlé par l'app. L'`admin` user (déployé pendant le 1ᵉʳ provisioning, clé app conservée) est précisément ce qui débloquera ce flux. Tant qu'il n'existe pas, « Provisionner à nouveau » ne fonctionne que sur un serveur encore en échec (creds initiaux intacts).
- [ ] **Accès humain via CA SSH** (best practice équipe) : l'équipe (déjà identité crypto age+iroh) agit comme **CA SSH** ; le provisioning ajoute la CA en `TrustedUserCAKeys` ; chaque membre obtient un **certificat court** pour se connecter. Remplace les `authorized_keys` par membre (sprawl). _Interim possible_ : autoriser optionnellement la clé publique du membre à la création (solo/petite équipe), à remplacer par la CA ensuite. **Décision : on reste sur la console pour l'instant ; pas d'accès SSH humain bricolé via les clés de l'app.**

### Améliorations

- [x] **become password sécurisé** : le mot de passe sudo (champ UI) est écrit dans un fichier **0600** via SFTP (jamais en argv), utilisé **(1)** par le bootstrap pour l'`apt install python3/python3-apt` (`sudo -S < fichier`, seul step privilégié hors Ansible) **et (2)** par les playbooks via `--become-password-file` ; supprimé après le run. Permet de créer `deploy` sur un serveur sans NOPASSWD.
- [ ] Supprimer `src/components/ui/scroll-area.tsx` (ajouté via CLI mais finalement inutilisé — voir piège #9).
- [x] **Libellés de statut i18n** : `ServerCard` rendait `t(server.status)` avec une clé **dynamique** (`waiting_for_ip`, `created`…) que l'extracteur ne voyait pas → affichage brut. Résolu par un mapping de clés **statiques** (`t("Created")`…) + traductions FR.
- [x] **Pagination régions/tailles/images** (4 providers) : `per_page`/`page_size` au max + suivi des pages en filet de sécurité (trait `ListPage` + helper `fetch_all` dans `providers/mod.rs`). Corrige la troncature DO (20/page) et fiabilise tout. Validé contre l'API Linode réelle.
- [x] **Hetzner : image consciente de l'architecture** : on résout l'archi du `server_type` choisi (x86/arm) puis on prend une image Debian compatible — corrige le HTTP 412 sur les types CAX (arm).
- [x] **Linode : `region_prices` ≠ disponibilité** : ce champ ne liste que les *overrides de prix* (0–2 régions), pas la disponibilité → on mettait `available_regions` à tort, masquant les types abordables. Corrigé en laissant `available_regions` vide (dispo partout).
- [ ] **Sélection d'image cloud** : DO/Vultr/Linode prennent le **dernier** Debian renvoyé par l'API (`next_back`/`rfind`, ordre non strictement garanti) ; Hetzner est correct (arch + `sort=created:desc`). Fonctionne en pratique ; à fiabiliser un jour en parsant la version majeure. **Non bloquant.**
- [ ] **Vérification de la clé d'hôte** : `infra/ssh.rs` accepte actuellement n'importe quelle clé serveur (`AcceptAnyKey`, équivalent `StrictHostKeyChecking=no`) — acceptable pour une VPS fraîche dont la clé est inconnue, mais ouvre au MITM. Cible : **host certificates** signés par la CA host (cf. CA SSH) → confiance via `@cert-authority` au lieu du TOFU. À traiter avec la CA SSH.

---

## 5. Pièges rencontrés 🪤 (et leur résolution)

1. **uv ≠ Python des modules.** `uv tool install ansible-core` fournit le Python du _controller_ (qui exécute `ansible-playbook`). Mais Ansible exécute ses **modules** avec un Python **sur la cible**, requis même en `-c local`. Côté Debian, ce doit être le **python3 système + python3-apt** (le module `apt` a besoin des bindings natifs, impossibles à mettre dans l'env isolé d'uv). → `bootstrap.rs` installe `python3 python3-apt` si absent. (No-op sur une image cloud qui les a déjà.)

2. **`ansible-core` n'embarque AUCUNE collection** (seulement `ansible.builtin`). Les rôles geerlingguy utilisent `community.general` (`timezone`, `ufw`) et le rôle traefik `community.docker`. → `requirements.yml` a une section `collections:` + `ensure_roles` fait `ansible-galaxy collection install`. (Le Swift installait le paquet `ansible` complet = ~70 collections bundlées.)

3. **`ansible_user` indéfini en `-c local`.** C'est une variable de _connexion SSH_ ; sans inventaire (modèle push), elle n'existe pas. Le rôle traefik l'utilise (`owner: {{ ansible_user }}`). → fournie en extra-var = utilisateur géré (dans `service.rs`). Beaucoup d'autres vars du rôle traefik (`acme_email`, `providers`…) sont **gardées** par `{% if providers is defined and length>0 %}` → sautées dans le cas de base, donc PAS un problème (vérifier les guards avant de patcher !).

4. **~~Ne PAS persister la keypair app avant succès.~~ (Résolu par le modèle à deux identifiants.)** Anciennement, un seul champ clé était réutilisé : persister la clé managée trop tôt faisait que `select_auth` la préférait au password pour la connexion _initiale_ (alors qu'elle n'était pas encore autorisée). → Désormais la clé managée vit dans des champs **séparés** (`managed_*`) et n'est **jamais** sélectionnée pour la première connexion (`initial_config` ne lit que `initial_private_key`/`password`). Elle peut donc être générée et stockée dès la création, sans risque.

5. **Ordre anti-lockout.** Le durcissement désactive root SSH (`PermitRootLogin no`) + password auth ; après ça, le seul accès SSH est `deploy` par clé managée (+ console en secours). Si la clé de `deploy` est mal déployée, on est enfermé dehors. → `validate_managed_user` (reconnexion par clé en tant que `deploy`) **avant** `provision-server.yml`, pendant que l'accès initial marche encore.

6. **OrbStack : Docker imbriqué — variable.** Sur des VM antérieures (trixie), le conteneur traefik échouait (`bpf_prog_query(BPF_CGROUP_DEVICE) operation not permitted` — cgroup/BPF restreint, **pas notre code**) → `0/1`. Mais sur les **VM bookworm fraîches** de cette session, traefik tourne **`1/1`**. Donc OrbStack **peut** faire tourner le runtime (dépend du noyau/version) ; le _provisioning_ (déploiement du stack) réussit dans tous les cas. Un vrai VPS reste la référence pour valider le runtime à 100 %.

7. **OrbStack : SSH proxy vs sshd propre.** Le SSH par défaut d'OrbStack est un **proxy** (`localhost:32222`, sa propre clé, username `user@machine`). Il **casse notre validation** (qui se reconnecte avec la clé déposée dans la machine, que le proxy ignore). → pour tester, installer le **sshd propre** de la machine et la joindre par son **IP** (les machines OrbStack ont une IP routable depuis le host, ex. `192.168.139.116`).

8. **WebKit (Tauri macOS) + flex + ScrollArea.** Le `Viewport` de Base UI ScrollArea est en `height:100%`, qui ne se résout pas contre un flex-item sur WebKit → le contenu débordait. **shadcn lui-même n'utilise pas ScrollArea pour ses dialogs scrollables** : il utilise `overflow-y-auto` natif **sur le flex-item** + `max-h`. → c'est ce qu'on a retenu (le scroll natif sur le flex-item ne nécessite aucune résolution de `%`).

9. **Erreur frontend affichée en brut (`{{detail}}`).** Tout nouveau `kind` d'`AppError` doit être mappé dans `translateAppError` (`src/lib/utils.ts`) sinon le template i18n n'est pas interpolé. (Le kind `"ssh"` manquait.)

10. **Clé SSH provider : 4 conventions différentes.** Linode prend la **clé publique brute** dans `authorized_keys` à la création de l'instance (pas d'enregistrement préalable — `register_ssh_key` renvoie la clé telle quelle, `registered_id: None`). DO/Hetzner/Vultr **enregistrent** d'abord la clé (`/account/keys`, `/ssh_keys`, `/ssh-keys`) → id. **Subtilité** : DO et Hetzner attendent l'id en **entier JSON** dans `ssh_keys` (un id passé en chaîne serait interprété comme fingerprint/nom et échouerait) ; d'où le helper `ssh_key_value` qui parse en `u64` → nombre, sinon chaîne. Vultr accepte des ids string. Le champ unifié `CreateServerParams.ssh_key_ref` porte « id ou clé brute » selon le provider.

11. **Deux clés app pour le cloud (bootstrap éphémère, managée durable).** Un serveur cloud génère **deux** keypairs app distinctes : la **bootstrap** (publique injectée chez le provider → root pour la première connexion, stockée en `initial_private_key`) et la **managée** (déployée sur `deploy`, pour le déploiement). La bootstrap est **éphémère** : `mark_provisioned` l'efface, car le durcissement coupe **root SSH** (`PermitRootLogin no`) et password auth → elle ne sert plus à rien. Côté provider, sa clé enregistrée (`provider_ssh_key_id`) est nettoyée à la suppression du serveur.

12. **`Box<dyn AgentStream>` casse l'inférence `Send` (rustc #102211).** Le client agent russh est générique sur le stream. Le typer en trait object boxé (`.dynamic()`) puis le retenir à travers un `await` fait échouer la preuve `Send` du futur jusqu'à la commande Tauri (« implementation of Send is not general enough » / « higher-ranked lifetime error »), peu importe la référence retenue (`&Server`, `state.provisioning`…). → On garde le **type concret par plateforme** (`UnixStream` ; named pipe / Pageant) et on factorise via des fns **génériques sur `S` concret** (`auth_via_agent`, `agent_identities`). Aucun `dyn` retenu à travers un `await`. (Corollaire : passer `provision()` en arguments **possédés** plutôt que `&Server`/`&str` évite aussi de capturer des références externes dans le futur de la commande.)

13. **VPS frais : IP avant `sshd`, et cloud-init tient le verrou apt.** Un VPS cloud attribue souvent son IP (statut `Created`, bouton actif) **avant** que `sshd` accepte → 1ʳᵉ connexion « refused ». Et cloud-init lance apt au 1ᵉʳ boot → contention dpkg avec nos rôles apt. OrbStack ne le montrait pas (VM déjà bootées/settled). → **retry borné + timeout** de la connexion initiale (Rust, annulable) ; `cloud-init status --wait` dans `prepare-ssh.yml` ; attente du verrou `fuser` dans `provision-server.yml`. **Piège dans le piège** : `wait_for_connection` est un **no-op en `-c local`** (il teste la connexion *locale*, toujours up — pas le vrai `sshd` ni cloud-init), d'où l'attente cloud-init explicite. russh n'a pas de timeout de connexion intégré → `tokio::time::timeout` autour de `client::connect`.

---

## 6. Points d'attention pour la suite ⚠️

- **`bindings.ts` est auto-généré** par tauri-specta au `tauri dev` — ne jamais l'éditer à la main ; après un changement de signature Rust, relancer le dev pour régénérer.
- **`include_dir` embarque à la compilation** — modifier un fichier de `src-tauri/ansible/` nécessite un **rebuild Rust** pour être pris en compte.
- **i18n** : jamais de clé ajoutée à la main. Utiliser `t("…")` puis `vp run i18n:check` (extraction). Les nouvelles clés FR sont **vides** → à traduire ensuite.
- **CLI vp** : `vp dlx <pkg>` (équivalent npx/bunx), `vp exec <bin-local>`, `vp run <script>`, `vp fmt`, `vp run lint`, `vp exec tsc --noEmit`. **Ne jamais lancer `vp dev`/`tauri dev`/`tauri build`.**
- **clippy strict** : pas de `#[allow(clippy::…)]` ; corriger le code. (Les warnings `dead_code` sont normaux et transitoires en construction bottom-up, jusqu'à ce que la commande Tauri consomme la chaîne.)
- **Re-auditer les vars de playbook** à chaque nouveau flux activé (tunnel, DNS) : distinguer vars **gardées** (`{% if … %}`) des vars **non-gardées** avant de fournir/patcher.
- **Privilèges de `deploy`** : compte **moindre privilège** — uniquement le groupe `docker` (ajouté par `geerlingguy.docker`), **pas de sudo, pas de NOPASSWD**. Son seul rôle est de déployer des conteneurs. NB : le groupe `docker` est root-équivalent (escape via bind-mount), inhérent à Swarm (rootless non supporté) — d'où l'intérêt de garder un **break-glass séparé**.
- **Break-glass / accès admin** : **root SSH désactivé** (`PermitRootLogin no`) — best practice (on évite le login root ; cf. CIS + pattern automation). Le break-glass privilégié est la **console** du provider/hyperviseur. Custom + agent : l'utilisateur d'origine (sudo + clé agent humaine) reste un accès admin côté humain. **À venir** (quand le re-provisioning sera implémenté) : un **utilisateur `admin` dédié, clé uniquement + sudo sans mot de passe** (pattern Ansible), comme identité de gestion de l'app — pas root.
- **Après provisioning, on bascule sur les creds managés** : `mark_provisioned` pose `managed_username` et **efface tous** les secrets initiaux (`password`, `initial_private_key`, `initial_agent_public_key`) — root SSH + password auth coupés les rendent inutiles. Le déploiement futur se connecte via `managed_username` + `managed_private_key` (= `deploy`/docker). Critère « provisionné » = `managed_username.is_some()`.
- **ssh-agent doit être dispo au provisioning** : on ne stocke que la clé **publique** choisie ; au provisioning on re-signe via l'agent. Si l'agent a oublié la clé → erreur claire (`ssh-add` + réessayer). Disponibilité : macOS OK (launchd), Linux selon la session (gnome-keyring/systemd), **Windows : service `ssh-agent` désactivé par défaut** (ou Pageant). `list_ssh_agent_identities` renvoie une liste **vide** si pas d'agent → l'UI bascule sur le password.
- **Cible Debian/Ubuntu uniquement** (apt, iptables, rôles geerlingguy). La cible doit avoir **accès internet** (PyPI/Galaxy/installeur uv).
- **On crée TOUJOURS un user `deploy`** (jamais « gérer l'utilisateur existant »). Il n'y a pas de « serveur non-root » : on se connecte (root, ou user + sudo) et on crée `deploy` via `sudo`. Le `sudo` est satisfait soit par **NOPASSWD** (défaut Raspberry Pi OS / OrbStack), soit par le **mot de passe sudo** saisi dans l'UI (passé via `--become-password-file`). Sans l'un des deux → `prepare-ssh` échoue à `become`.

---

## 7. Comment tester en local (OrbStack) — matrice serveur custom

orb ne couvre que les **serveurs custom** (le cloud exige un vrai VPS). La matrice **auth × escalade sudo** se monte avec une VM par cas. Recette par VM (toutes : `orb create debian <vm>` puis installer openssh-server) :

| VM | Setup | App : Add custom server |
|---|---|---|
| **agent + NOPASSWD** | clé agent dans `~florian/.ssh/authorized_keys` ; NOPASSWD (défaut orb) | `florian`, **SSH agent**, sudo password vide |
| **agent + sudo password** | + `chpasswd florian:<pw>` ; remplacer `/etc/sudoers.d/orbstack` par `florian ALL=(ALL:ALL) ALL` (**en dernier**, sinon `orb sudo` casse) | `florian`, **SSH agent**, **Sudo password=`<pw>`** |
| **password + NOPASSWD** | `chpasswd florian:<pw>` ; **pas** de clé ; password auth `yes` par défaut | `florian`, **Password=`<pw>`**, sudo password vide |
| **password + sudo password** | `chpasswd florian:<pw>` ; retirer NOPASSWD | `florian`, **Password=`<pw>`** + **Sudo password=`<pw>`** |
| **root** | clé agent dans `/root/.ssh/authorized_keys` ; `PermitRootLogin prohibit-password` (défaut) | **`root`**, **SSH agent**, sudo password vide |

Prérequis host : `ssh-add ~/.ssh/id_ed25519` (charger la clé dans l'agent, sinon absente du sélecteur). IPs en DHCP → `orb list`.

**Vérif post-provisioning** (sans privilège, via `deploy`) :
```bash
orb -m <vm> -u deploy sh -c 'echo "groupes: $(id -nG)"; sudo -n true 2>/dev/null && echo SUDO_KO || echo "sudo: NON (ok)"; \
  grep -rhiE "^(permitrootlogin|passwordauthentication)" /etc/ssh/sshd_config /etc/ssh/sshd_config.d/ 2>/dev/null; \
  docker info 2>/dev/null | grep Swarm:; docker service ls'
# attendu : groupes "deploy docker" | sudo NON | permitrootlogin no | passwordauthentication no | Swarm active | traefik 1/1
```

> Note : ne **pas** ajouter de drop-in `sshd_config.d` activant le password auth — il **masquerait** le `no` du durcissement (les drop-ins l'emportent). Le défaut bookworm est déjà `yes`, suffisant pour la 1ʳᵉ connexion ; le durcissement le coupe ensuite proprement.
