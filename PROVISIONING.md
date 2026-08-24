# Provisioning VPS : état, reste à faire & pièges

Document de passation pour la fonctionnalité de **provisioning de serveurs** (développée sur `feat/provisioning-ssh`, fusionnée dans `main` via la PR #1 le 2026-08-21).
Dernière mise à jour : 2026-08-24, **cutover Podman rootless** (spec #8, lots #9 à #13) **+ cloudflared en Unit rootless** (#14, ADR 0005, validé E2E sur OrbStack + vrai tunnel). Le serveur provisionné ne porte plus ni Docker, ni Swarm, ni Traefik, ni aucun service hôte cloudflared. Le provisioning livre la pile d'infrastructure seule : durcissement, firewall **nftables** déclaratif, **Podman rootless** pour `deploy` (plancher ≥ 5.4, ADR 0004, Debian 13 minimum), connecteur Cloudflare en **Unit Quadlet rootless** sous `deploy` (image épinglée pilotée par l'app, token en `podman secret`, `Notify=true`). Aucun proxy, aucune Unit déposée, aucun port HTTP ouvert : Caddy de prod, ACME et DNS-01 arrivent avec le déploiement de sites. La plomberie DNS provider est renommée (`Server.dns_providers`) et sa commande désactivée (erreur typée `dnsProviderUnavailable`). L'état d'avant-cutover (Docker/Swarm/Traefik, validations associées) reste consultable dans l'historique git de ce fichier.

---

## 1. Décision d'architecture : exécution _sur la cible_

Ansible n'a **pas de control node natif sur Windows** (dépend de `fork()` POSIX). On a donc abandonné le modèle « control node local » du Fadogen Swift (qui bundlait Python+Ansible dans le `.app`) au profit d'un modèle **on-target** :

> Depuis Rust, on SSH dans la machine → on installe `uv` + `ansible-core` **sur la machine** → on pousse les playbooks en SFTP → on lance `ansible-playbook -i 'localhost,' -c local`.

**Conséquences** : marche sur les 3 OS (débloque Windows), bundle app allégé, robuste aux coupures réseau, et **plus aucun aller-retour réseau par tâche** Ansible (tout s'exécute en local sur la cible). Une seule connexion SSH par run (russh, multi-channels).

---

## 2. Architecture du code

```
src-tauri/
├── ansible/                              # bundle embarqué via include_dir (compile-time)
│   ├── ansible.cfg                       # roles_path = roles:galaxy_roles ; interpreter_python = auto_silent
│   ├── requirements.yml                  # collections (community.general) + rôles geerlingguy pip/security/ntp, épinglés
│   ├── playbooks/                        # provision-server, prepare-ssh, cloudflare-tunnel, rotate-keys, test-*
│   └── roles/                            # custom : preflight, firewall, podman, cloudflared
│
└── src/
    ├── infra/ssh.rs                      # client russh + auth ssh-agent + connect_via (tunnel) + generate_ed25519_keypair()
    ├── commands/provisioning.rs          # provision_server / reprovision_server / cancel / rotations
    │                                     # configure_server_dns_provider : DÉSACTIVÉE (erreur typée) jusqu'au déploiement de sites
    ├── domain/servers/providers/         # DO/Hetzner/Vultr/Linode ; sélection d'image Debian par version MAJEURE
    │                                     # (≥ 13, fonctions pures debian_major/pick_newest_debian, testées)
    ├── domain/servers/service.rs         # add_*_server, resolve_server_ip, set_server_status, mark_provisioned
    ├── domain/teams/model.rs             # Server : creds INITIAUX vs MANAGÉS ; dns_providers (conservé pour le déploiement de sites)
    └── domain/servers/provisioning/
        ├── assets.rs                     # include_dir! → bundle() ; tests : podman/firewall/preflight présents, traefik absent
        ├── bootstrap.rs                  # ensure_ansible() (uv+ansible-core+python3) + ensure_roles() (galaxy)
        ├── transfer.rs / runner.rs       # upload SFTP ; ansible-playbook -c local + streaming + annulation
        ├── output.rs                     # LineAssembler + parsing TASK/PLAY RECAP
        ├── post_provision.rs             # connect_admin() (direct OU connect_via tunnel) + run_playbooks_as_admin()
        └── service.rs                    # provision() / reprovision() + provisioning_vars (plus de dns/acme/is_reprovision)
```

**Rôles du bundle** :

- **`preflight`** : gardes fail-fast, importées en tête de `prepare-ssh.yml` **et** `provision-server.yml` (avant tout changement) : refus si la distribution n'est pas **Debian ≥ 13** (message actionnable), refus si un **Docker/Swarm** est présent, refus si un **cloudflared hôte** est présent (binaire, service systemd ou dépôt apt Cloudflare) — même règle partout : « recréer le serveur », cutover propre, pas de migration.
- **`firewall`** : ruleset **nftables** déclaratif dans **sa propre table `inet spin`** (template + `nft -f` atomique appliqué immédiatement quand le rendu change ou que la table manque, jamais de flush global, jamais de restart du service pendant le run). Entrée en policy **drop** ; loopback, établi/relié, ICMP/ICMPv6 acceptés ; **SSH accepté sans tunnel, tout fermé avec tunnel**. Aucune chaîne FORWARD : netavark (rootless) gère ses propres tables, jamais touchées. Chargé au boot via include dans `/etc/nftables.conf` + service `nftables` enabled.
- **`podman`** : Podman + `uidmap` + `passt` + `crun` (+ `acl` pour le `become_user`) depuis les **paquets de la distribution** (aucun dépôt tiers, aucun build, pas de shim `podman-docker`) ; assert **`podman --version` ≥ 5.4** ; vérif **cgroups v2** (échec sinon) et signalement du réglage noyau Raspberry Pi si le memory cgroup manque (`cgroup_enable=memory cgroup_memory=1` + reboot, non bloquant) ; plages **subuid/subgid** pour `deploy` (idempotent), **`loginctl enable-linger deploy`**, répertoire **Quadlet** `~/.config/containers/systemd` (chaque niveau appartenant à `deploy`), `podman system migrate` si les plages ont changé. Rien de postérieur à Podman 5.4.
- **`cloudflared`** : connecteur en **Unit Quadlet rootless** sous `deploy` (#14, ADR 0005), avec le template exact validé par le spike #15 : image `docker.io/cloudflare/cloudflared` **épinglée par tag** (jamais `latest`, pas d'AutoUpdate, pas de replica ; tag piloté par l'app via `cloudflared_image_tag`), token dans le **podman secret `cloudflared-token`** injecté en `TUNNEL_TOKEN` (création idempotente : comparaison via `podman secret inspect --showsecret`, un token inchangé ne redémarre rien), **`Notify=true`** (l'Unit n'est active qu'une fois la connexion Cloudflare enregistrée), `Restart=always`, `WantedBy=default.target` (boot via le linger de `deploy`, garanti par le rôle `podman`). `cloudflare-tunnel.yml` **importe le rôle `podman`** avant `cloudflared` : au premier run il s'exécute avant `provision-server.yml`, le runtime rootless est donc garanti sur place (rôles idempotents). En mode différé (`cloudflared_deferred_restart=true`, re-provisioning tunnelé), un restart nécessaire part dans une **transient unit détachée** (`systemd-run`, grâce 15 s) au lieu de couper la session que le play emprunte.

**Ordre des rôles** (`provision-server.yml`) : `geerlingguy.pip` (liste **vidée**, plus aucun paquet pip) → `geerlingguy.security` → `geerlingguy.ntp` → `firewall` → `podman`.

**Frontend** : `provision-server-dialog.tsx` (logs live), `provider-server-dialog.tsx`, `custom-server-dialog.tsx`, `server-card.tsx`, `server-info-card.tsx` (les fournisseurs DNS déjà enregistrés restent affichés, avec la mention « disponible avec le déploiement de sites » ; plus de dialogue de configuration).

### Modèle à trois identités (clef de voûte)

On **distingue en tout temps la première connexion des suivantes**. Chaque serveur porte des jeux de creds **séparés** dans le blob, jamais confondus :

- **Initiaux** (première connexion uniquement) : `username` + (`initial_agent_public_key` **ou** `initial_private_key` **ou** `password`).
  - _Manuel_ : une **identité du ssh-agent** (clé publique choisie ; la clé privée reste dans l'agent) **ou** un password.
  - _Cloud_ : une keypair **bootstrap** générée par l'app et injectée chez le provider (accès root), stockée en `initial_private_key`.
- **Managé / `deploy`** (exécution des conteneurs) : `managed_username` + `managed_private_key`/`managed_public_key`, keypair app **dédiée**. `deploy` n'a **aucun groupe privilégié et pas de sudo** : ses seules capacités sont **Podman rootless** et son **systemd utilisateur** (subuid/subgid, linger, répertoire Quadlet, posés par le rôle `podman`). La compromission de sa clé ne donne plus root sur l'infra.
- **`admin`** (gestion privilégiée) : `admin_private_key`/`admin_public_key`, keypair app **dédiée**, user **clé seule + NOPASSWD sudo, jamais root** (constante `ADMIN_USER`). Pattern automation standard, créé sur **tous** les serveurs. Sert aux ops que `deploy` ne peut pas faire : **fermer le port SSH derrière un tunnel**, et le **re-provisioning**.

Les **deux keypairs managées** (`deploy` + `admin`) sont générées **à la création** (manuel _et_ cloud) et déployées au provisioning. Critère « provisionné » = `managed_username.is_some()`. À `mark_provisioned`, on **efface** `password` + `initial_private_key` (morts après durcissement) ; les keypairs managées ne sont **pas** touchées.

> **Pourquoi `admin` séparé de `deploy` ?** L'ancien monde donnait à `deploy` le groupe `docker` (root-équivalent par évasion de bind-mount). Le monde Podman rootless n'a plus **aucun** groupe privilégié à donner : `deploy` est un utilisateur ordinaire à qui le noyau prête des plages subuid/subgid. Le privilège vit exclusivement chez `admin`.

### Flux `provision()` (service.rs)

Users gérés **toujours** `deploy` (`MANAGED_USER`) + `admin` (`ADMIN_USER`), noms non configurables.

1. `connect` avec les creds **initiaux** (`initial_config` → `select_auth` : **agent > clé > password**)
2. `upload_files` (bundle → `~/.spin/ansible`, relatif au home, pas de sudo)
3. si un **mot de passe sudo** existe : fichier **0600** (SFTP) → bootstrap **et** playbooks (`--become-password-file`), supprimé à la fin
4. `ensure_ansible` (uv + ansible-core + python3/python3-apt)
5. `ensure_roles` (galaxy : rôles + collections)
6. `prepare-ssh.yml` (`become: true`), **preflight d'abord** (refus Debian < 13, refus Docker/Swarm, avant tout changement), crée **`deploy`** (sans privilège) **et `admin`** (NOPASSWD sudo, clé) + déploie leurs clés
7. **validation fail-safe** : reconnexion **en direct** (port 22) en tant que `deploy` **et** `admin`, par leurs clés, **avant** durcissement (sinon lockout)
8. **[tunnel uniquement]** `cloudflare-tunnel.yml` (`become`) : rôle `podman` (runtime rootless en place avant le durcissement) puis rôle `cloudflared` (secret + Unit, démarrage bloquant sous `Notify=true`) → ingress `ssh://host.containers.internal:22` (dans le conteneur, `localhost` est le conteneur ; pasta joint le sshd hôte)
9. **[tunnel uniquement]** **vérif anti-lockout** : `connect_via` en tant qu'`admin` (`cloudflared access ssh --hostname …`) **avant** la fermeture du 22
10. `provision-server.yml` (`-c local`) : preflight (re-garde) → durcissement (`root SSH off`, password off, fail2ban) → **firewall nftables** → **rôle podman**. **Avec tunnel** : la table `spin` n'ouvre **aucun** port (SSH compris) ; le run tourne **sur le port 22** : la connexion **établie survit** (`ct state established,related accept`) et le retour du connecteur vers le sshd hôte (via `host.containers.internal`) revient par loopback, accepté → le tunnel SSH continue de marcher. **Sans tunnel** : seul le **22** est ouvert, **plus aucun port HTTP** tant qu'aucun site n'est déployé.
11. nettoyage du fichier sudo + `mark_provisioned` : pose `managed_username=deploy` + Ready, **efface** les creds initiaux.

La **matérialisation du tunnel** (API Cloudflare) se fait **dans la commande `provision_server`** (`materialize_tunnel_if_needed`), **avant** d'appeler `provision()`. Idempotent. `provision()` ne consomme que `tunnel_token`/`tunnel_id`/`ssh_hostname`.

**Re-provisioning** (`reprovision`) : reconnexion en **`admin`** (direct OU `connect_via` tunnel), re-upload du bundle dans son home, re-jeu **prepare-ssh.yml → provision-server.yml → [cloudflare-tunnel.yml]** (tous idempotents). Sur un serveur tunnelé, le playbook connecteur passe **en dernier** : le run emprunte le connecteur qu'il gère, donc un restart nécessaire (bump du tag d'image) est **différé** dans une transient unit détachée, et l'app attend `DEFERRED_RESTART_SETTLE` (30 s) puis **revérifie le tunnel** (`verify_admin_via_tunnel`, deadline 180 s, couvre la coupure mesurée de ~90–96 s) avant de conclure. Le rôle `podman`, le firewall et le connecteur doivent être **sans `changed`** au second passage (reprovision sans changement = zéro coupure, mesuré). Un serveur provisionné avec l'ancienne stack Docker/Swarm ou un cloudflared hôte est **refusé par le preflight** avec un message demandant de recréer le serveur.

**Extra-vars** (`provisioning_vars`) : users/clés + `has_cloudflare_tunnel` (+ `tunnel_id`/`tunnel_token`/`ssh_hostname`/`cloudflared_image_tag` si tunnel ; + `cloudflared_deferred_restart=true` posé par `reprovision` seul). **Plus de** `is_reprovision` (le restart Docker n'existe plus), **plus de** `dns_providers`/`acme_email` (aucun rôle ne les consomme), **plus de** `ansible_user` (plus aucun consommateur en `-c local`).

### Sélection d'image cloud : Debian par version majeure

Les quatre fournisseurs choisissent l'image par **version majeure** (`≥ 13`, la plus récente disponible), via les fonctions pures communes `debian_major` (parse `debian-13-x64` / `debian-13` / `linode/debian13` / `Debian 13 x64 (trixie)`) et `pick_newest_debian` (max par majeure, premier candidat à égalité ; Hetzner liste `created:desc`, donc sa plus récente gagne). Jamais « le dernier élément renvoyé par l'API ». Aucune Debian ≥ 13 → erreur explicite à la création. Hetzner garde sa contrainte d'architecture (x86/arm selon le server type, sinon HTTP 412).

### Provider DNS (ACME DNS-01), différé au déploiement de sites

Le modèle mental reste : pour un cert Let's Encrypt en **DNS-01**, le provider du challenge **doit être l'hébergeur DNS réel du domaine** ; il sera **dérivé du domaine au moment où on lie un site** et **s'accumulera** sur le serveur. **Tunnel = aucun ACME côté serveur** (TLS terminé au edge).

État actuel (cutover) :

- `Server.dns_providers` (ex-`traefik_dns_providers`) : **conservé** dans le blob (les fournisseurs déjà enregistrés ne sont pas perdus), mais **rien ne le consomme**.
- La commande `configure_server_dns_provider` **reste déclarée** et renvoie l'erreur typée `dnsProviderUnavailable` (« disponible avec le déploiement de sites ») ; l'UI affiche la raison à la place de l'action.
- Le **mapping `IntegrationType` → code lego** est conservé tel quel (`lego_dns_provider`, désormais source de la capability `Dns`) : `cloudflare`→`CF_DNS_API_TOKEN`, `digitalocean`→`DO_AUTH_TOKEN`, `HetznerDns`→lego `hetzner`→`HETZNER_API_TOKEN`, `vultr`→`VULTR_API_KEY`, `linode`→`LINODE_TOKEN`, `bunny`→`BUNNY_API_KEY`.
- L'e-mail ACME (réglage global `acme_email`) reste, et `reprovision` garde le garde `require_acme_for_existing_dns` pour le futur flux.
- Le playbook `add-dns-provider.yml` et le rôle `traefik` sont **retirés du bundle** (assert de test).

### Auth Cloudflare = API Token (Bearer)

Inchangé : `IntegrationType::Cloudflare` → `AuthMethod::BearerToken`, token **account-owned** recommandé, permissions `Account · Cloudflare One Connector: cloudflared · Edit` + `Zone · DNS · Edit` + `Zone · Zone · Read` (scope All zones). `validate()` sonde les groupes requis par des appels lecture. Séquence tunnel (create + ingress + token + CNAME proxied + teardown) validée contre le vrai Cloudflare.

---

## 3. État

Le socle pré-cutover est **validé bout-en-bout** (historique complet dans git) : matrice OrbStack auth × escalade, 4 providers cloud réels, tunnel Cloudflare + user `admin` (avec fermeture du port 22 et survie de la session), re-provisioning en `admin`, rotations de clés. Le cutover Podman rootless (2026-08-24) remplace la charge utile serveur (Docker/Swarm/Traefik → firewall nftables + Podman rootless) sans toucher à l'orchestration SSH/bootstrap/anti-lockout, qui reste celle validée.

**Validé après cutover** : `cargo test` (bundle, extra-vars, sélection d'image par provider, commande DNS désactivée, `task_label`), clippy strict, tsc/lint/i18n.

**Recette OrbStack (#13, § 7) exécutée et consignée le 2026-08-24** (sorties brutes en commentaire de l'issue) : provisioning initial Debian 13, re-provisioning idempotent (zéro `changed` sur l'ensemble du playbook), script de vérification en `deploy`, conteneur rootless joignable, refus Debian 12 avant tout changement, refus d'un hôte Docker, table `spin` et linger revenus après reboot. Le scénario tunnel (tout fermé, accès `admin` via le tunnel après durcissement, revérifié par l'app) est couvert par la validation E2E de #14, avec un vrai tunnel Cloudflare et le vrai code de provisioning. Résiduel assumé : le refus Swarm est prouvé sur l'artefact que détecte le garde (`/var/lib/docker`), pas sur une VM réellement provisionnée avec l'ancienne stack.

## 4. Reste à faire 🚧

1. ✅ **Fait (2026-08-24)** : recette OrbStack du cutover (#13) exécutée, sorties brutes consignées en commentaire de l'issue ; le scénario tunnel est couvert par la validation E2E de #14.
2. ✅ **Fait (2026-08-24)** — spike #15 positif puis #14 livré : cloudflared en Unit rootless sous `deploy` (ADR 0005), revalidé E2E sur OrbStack + vrai tunnel (provisioning, reboots, mise à jour pilotée par tag, teardown).
3. **Déploiement de sites → serveur** : Caddy de prod, ACME HTTP-01/DNS-01, rendu des Units par l'émetteur Rust du lot 1, réactivation de la commande DNS provider. C'est lui qui consommera `Server.dns_providers`.
4. **Accès humain : CA SSH** (user + host certs). Gros sujet, à cadrer. En attendant : console provider/hyperviseur.
5. **(faible priorité) Smoke test provider cloud + tunnel** sur un vrai VPS (timing boot-frais cloud-init/dpkg, seul combo jamais exercé en réel).

---

## 5. Pièges 🪤

Les pièges liés à la stack Docker retirée (`ansible_user` pour le rôle traefik, restart Docker au re-provisioning, `docker_config` immuable, erreur BPF OrbStack) sont **caducs** ; voir l'historique git au besoin. Restent valables :

1. **uv ≠ Python des modules.** `uv tool install ansible-core` fournit le Python du _controller_. Les **modules** s'exécutent avec un Python **sur la cible**, requis même en `-c local` : **python3 système + python3-apt** (module `apt`). → `bootstrap.rs` les installe si absents.

2. **`ansible-core` n'embarque AUCUNE collection.** Les rôles geerlingguy utilisent `community.general` (`timezone`). → `requirements.yml` a une section `collections:` + `ensure_roles` fait `ansible-galaxy collection install`.

3. **Ordre anti-lockout.** Le durcissement désactive root SSH + password auth ; après ça, seuls `deploy`/`admin` par clé passent. → `validate_user` (deploy **et** admin) **avant** `provision-server.yml`, pendant que l'accès initial marche encore. Avec tunnel : vérif `connect_via` en `admin` **avant** la fermeture du 22.

4. **Fermer le port SSH sans se lockout.** Deux faits rendent la fermeture sûre **pendant** le run : (1) la table `spin` accepte `ct state established,related` → une connexion **déjà établie** sur le 22 survit à l'application du ruleset (seules les _nouvelles_ sont bloquées) ; (2) `iif "lo" accept` → le retour du connecteur (Unit rootless → `host.containers.internal` → sshd hôte) passe par loopback, donc le tunnel marche après lockdown. La fermeture est **intégrée à `provision-server.yml`** (exécuté par l'utilisateur initial, qui a le bundle), pas un playbook séparé joué par `admin`.

5. **nftables : jamais de flush global, jamais de restart du service pendant un run.** Le ruleset `spin.nft` s'applique par `nft -f` **atomique** (declare + delete + redefine de la seule table `spin`). Un `systemctl restart nftables` rejouerait `/etc/nftables.conf`, qui commence par `flush ruleset` sur Debian, et **détruirait les tables netavark** du rootless (ports publiés morts). Le boot est sain (le service se lance avant tout conteneur) ; à chaud, seul le `nft -f` ciblé du rôle est autorisé.

6. **`become_user: deploy` exige `acl`.** Ansible transmet ses fichiers temporaires à un `become_user` non privilégié via `setfacl` ; sans le paquet `acl`, la tâche échoue. Installé par le rôle `podman` (utilisé pour `podman system migrate`).

7. **Quadlet : créer chaque niveau de répertoire avec le bon owner.** `file: state=directory` ne pose l'ownership que sur la feuille : `~/.config` appartiendrait à root. → boucle sur `.config`, `.config/containers`, `.config/containers/systemd`.

8. **OrbStack : SSH proxy vs sshd propre.** Le SSH par défaut d'OrbStack est un **proxy** (`localhost:32222`, sa propre clé). Il **casse notre validation**. → installer le **sshd propre** de la machine et la joindre par son **IP** (`orb list`).

9. **Erreur frontend affichée en brut (`{{detail}}`).** Tout nouveau `kind` d'`AppError` doit être mappé dans `translateAppError` (`src/lib/utils.ts`) ; fait pour `dnsProviderUnavailable`.

10. **Clé SSH provider : 4 conventions différentes.** Linode inline la clé brute (`authorized_keys`) ; DO/Hetzner/Vultr enregistrent d'abord (id). DO et Hetzner attendent l'id en **entier JSON** (helper `ssh_key_value`).

11. **Deux clés app pour le cloud (bootstrap éphémère, managée durable).** La bootstrap (root, première connexion) est effacée à `mark_provisioned` ; la managée reste. La clé provider (`provider_ssh_key_id`) est nettoyée à la suppression.

12. **`Box<dyn AgentStream>` casse l'inférence `Send` (rustc #102211).** Garder le **type concret par plateforme** ; aucun `dyn` retenu à travers un `await` ; arguments **possédés** dans les futures des commandes.

13. **VPS frais : IP avant `sshd`, cloud-init tient le verrou apt.** → retry borné + timeout de la connexion initiale (annulable) ; `cloud-init status --wait` dans `prepare-ssh.yml` ; attente `fuser` du verrou dpkg dans `provision-server.yml`. `wait_for_connection` est un **no-op en `-c local`**.

14. **`deb822_repository` exige `python3-debian`.** Plus aucun consommateur depuis #14 (le dépôt apt Cloudflare a disparu avec le service hôte) ; à retenir si un dépôt tiers revient un jour — le bootstrap n'installe pas `python3-debian`.

15. **Secret en extra-var = fuite argv.** Le runner stage les extra-vars dans un fichier 0600 référencé par `-e @file`, jamais sur l'argv distant ; les secrets volumineux ou binaires passent par `SecretFile` de `post_provision` (fichier 0600 + chemin absolu en extra-var), et le sudo par `--become-password-file`.

16. **WebKit (Tauri macOS) + flex + ScrollArea.** Scroll natif `overflow-y-auto` sur le flex-item + `max-h`, pas de ScrollArea Base UI.

---

## 6. Points d'attention pour la suite ⚠️

- **`bindings.ts` / `routeTree.gen.ts` auto-générés** : ne jamais éditer à la main (régénération : test `typescript_export_terminates`, cf. AGENTS.md).
- **`include_dir` embarque à la compilation** : modifier `src-tauri/ansible/` nécessite un rebuild Rust (`build.rs` tracke le dossier).
- **i18n** : jamais de clé à la main ; `t("…")` puis `vp run i18n:check` + `vp exec i18next-cli types`.
- **clippy strict** : pas de `#[allow(clippy::…)]`.
- **Cible Debian 13+ uniquement** (preflight). La cible doit avoir accès internet (PyPI/Galaxy/installeur uv, paquets apt).
- **Privilèges de `deploy`** : aucun groupe privilégié, pas de sudo. Podman rootless + systemd user (linger). Les futures Units (déploiement de sites) vivront dans `~/.config/containers/systemd`.
- **`admin` = identité de gestion privilégiée** (tous les serveurs) : clé app, NOPASSWD sudo, jamais root. C'est une clé **app**, pas une clé humaine (accès humain = console / CA SSH à venir).
- **App → serveur à tunnel = toujours `connect_via` + cloudflared bundlé** (`paths::cloudflared_binary_path()`), jamais TCP direct une fois le 22 fermé.
- **Firewall** : la table `spin` est la seule que l'app gère. Sans tunnel : SSH seul ouvert (**plus de 80/443** tant qu'aucun site n'est déployé). Avec tunnel : tout fermé. FORWARD jamais en drop ; netavark intact.
- **Après provisioning, on bascule sur les creds managés** : `mark_provisioned` efface tous les secrets initiaux.
- **ssh-agent doit être dispo au provisioning** (serveurs manuels) ; liste vide → l'UI bascule sur le password.
- **On crée TOUJOURS `deploy` et `admin`** ; le `sudo` initial est satisfait par NOPASSWD ou par le mot de passe sudo saisi (fichier 0600).
- **Re-auditer les vars de playbook** à chaque nouveau flux : distinguer vars gardées (`{% if %}`) des vars non gardées avant de fournir/patcher.

---

## 7. Comment tester en local (OrbStack) : recette du cutover

orb ne couvre que les **serveurs custom** (le cloud exige un vrai VPS). Prérequis host : `ssh-add ~/.ssh/id_ed25519` ; IPs via `orb list` ; **sshd propre** installé dans la VM (piège #8).

**Matrice auth × escalade** (inchangée, une VM Debian **13** par cas, `orb create debian:trixie <vm>`) :

| VM                           | Setup                                                                                                                                     | App : Add custom server                                   |
| ---------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------- | --------------------------------------------------------- |
| **agent + NOPASSWD**         | clé agent dans `~florian/.ssh/authorized_keys` ; NOPASSWD (défaut orb)                                                                    | `florian`, **SSH agent**, sudo password vide              |
| **agent + sudo password**    | + `chpasswd florian:<pw>` ; remplacer `/etc/sudoers.d/orbstack` par `florian ALL=(ALL:ALL) ALL` (**en dernier**, sinon `orb sudo` casse)  | `florian`, **SSH agent**, **Sudo password=`<pw>`**        |
| **password + NOPASSWD**      | `chpasswd florian:<pw>` ; **pas** de clé ; password auth `yes` par défaut                                                                 | `florian`, **Password=`<pw>`**, sudo password vide        |
| **password + sudo password** | `chpasswd florian:<pw>` ; retirer NOPASSWD                                                                                                | `florian`, **Password=`<pw>`** + **Sudo password=`<pw>`** |
| **root**                     | clé agent dans `/root/.ssh/authorized_keys` ; `PermitRootLogin prohibit-password` (défaut)                                                | **`root`**, **SSH agent**, sudo password vide             |

**Scénarios du cutover** (critères d'acceptation #11/#12/#13) :

1. **Provisioning initial** (Debian 13, sans tunnel) → script de vérification ci-dessous.
2. **Re-provisioning** de la même VM → le run passe, et le second passage est **sans `changed`** sur les rôles `podman` et `firewall` (lire le PLAY RECAP).
3. **Conteneur rootless joignable** : depuis la VM, un `podman run` publiant un port > 1024 répond (le firewall ne casse pas netavark).
4. **Tunnel** (API Cloudflare réelle) : provisioning avec tunnel → tout l'entrant fermé, accès `admin` via le tunnel fonctionnel après durcissement, re-vérifié par l'app.
5. **Refus Debian 12** : VM bookworm → le preflight échoue **avant tout changement**, message « Debian 13 or newer » remonté dans l'UI.
6. **Refus VM Swarm** : VM provisionnée avec l'ancienne stack (Docker présent) → re-provisioning refusé, message « recréer le serveur ».

> Recette exécutée et consignée le 2026-08-24 (commentaires de #13), avec deux adaptations : le scénario 4 est couvert par la validation E2E de #14 (vrai tunnel Cloudflare, vrai code de l'app), et le scénario 6 est prouvé sur l'artefact que détecte le garde (`/var/lib/docker`), pas sur une VM réellement provisionnée en Swarm. En sus de la recette : reboot de la VM vérifié (table `spin` rechargée, linger actif au retour).

**Vérif post-provisioning** (sans privilège, via `deploy`) :

```bash
orb -m <vm> -u deploy sh -c 'echo "groupes: $(id -nG)"; sudo -n true 2>/dev/null && echo SUDO_KO || echo "sudo: NON (ok)"; \
  grep -rhiE "^(permitrootlogin|passwordauthentication)" /etc/ssh/sshd_config /etc/ssh/sshd_config.d/ 2>/dev/null; \
  command -v docker >/dev/null && echo DOCKER_KO || echo "docker: absent (ok)"; \
  podman --version; podman info --format "rootless: {{.Host.Security.Rootless}}"; \
  grep "^deploy:" /etc/subuid /etc/subgid; ls /var/lib/systemd/linger/; \
  command -v passt >/dev/null && echo "passt: présent"; \
  test -d "$HOME/.config/containers/systemd" && echo "quadlet: présent"'
# attendu : groupes "deploy" (aucun groupe docker) | sudo NON | permitrootlogin no | passwordauthentication no |
#           docker absent | podman ≥ 5.4 | rootless: true | plages deploy:100000:65536 dans subuid ET subgid |
#           linger deploy | passt présent | quadlet présent
```

**Vérif firewall** (via `admin`, seul à avoir sudo) :

```bash
orb -m <vm> -u admin sudo nft list table inet spin
# attendu : chain input policy drop ; ct state established,related accept ; iif "lo" accept ;
#           sans tunnel : tcp dport 22 accept ; avec tunnel : aucun port ouvert
```

**Vérif conteneur rootless** (depuis la VM) :

```bash
orb -m <vm> -u deploy sh -c 'podman run -d --rm -p 8080:80 --name spin-check docker.io/library/nginx:alpine && sleep 2 && curl -sf http://localhost:8080 >/dev/null && echo "port publié: OK"; podman stop spin-check'
```

> Note : ne **pas** ajouter de drop-in `sshd_config.d` activant le password auth, il **masquerait** le `no` du durcissement. Le défaut Debian est déjà `yes`, suffisant pour la 1ʳᵉ connexion.
