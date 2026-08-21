# Rotation des credentials au retrait d'un membre — Cadrage

Document de conception pour le **défaut #1** de la revue de sécurité des teams
(« credential-revocation gap », priorité produit n°1, à régler avant production).
Dernière mise à jour : 2026-06-28 (cadrage complet ; **Phases A–D implémentées** —
voir §7, §8, §9 et §10 ; résidus documentés en §4).

> **TL;DR** — Quand un membre est retiré d'une team, la rotation de la clé de
> signature crypto ne révoque **rien** sur l'infra réelle : le membre a déjà
> déchiffré tous les secrets. Il faut faire tourner les **vrais** credentials
> chez les providers et sur les serveurs. L'exposition la plus grave (tokens API
> cloud) **n'est pas automatisable** (aucun provider n'expose la gestion de ses
> tokens par API) → la fonctionnalité est d'abord une **UX honnête** (avertir +
> guider la rotation manuelle), puis l'automatisation de ce qui peut l'être
> (clés SSH serveur, tunnel Cloudflare).

---

## 1. L'exposition (modèle de menace)

L'enveloppe **externe** du blob d'équipe est chiffrée pour **tous** les membres
(admins ET simples membres) — seule la clé de signature (enveloppe interne
`admin_envelope`) est réservée aux admins. Donc **tout** membre a déchiffré
l'intégralité du payload, secrets compris. **Conséquence majeure : la rotation
infra doit se déclencher à CHAQUE retrait de membre**, pas seulement au retrait
d'un admin (la rotation de clé de signature, elle, ne concerne que les admins).

Ce qu'un membre retiré conserve (et que la crypto ne révoque pas) :

| Secret                                      | Portée                                                                | Présence                              |
| ------------------------------------------- | --------------------------------------------------------------------- | ------------------------------------- |
| `Integration.credentials` (token API cloud) | **compte provider entier** (créer/détruire serveurs, DNS, etc.)       | toujours                              |
| `Server.admin_private_key`                  | accès `admin` (sudo NOPASSWD ≈ root)                                  | toujours (jamais effacé)              |
| `Server.managed_private_key`                | accès `deploy`                                                        | toujours                              |
| `ServerTunnel.tunnel_token`                 | accès SSH via le tunnel Cloudflare                                    | si tunnel                             |
| `Server.sudo_password`                      | become Ansible — **serveurs manuels uniquement** (None pour le cloud) | serveurs manuels                      |
| `Server.initial_private_key` / `password`   | bootstrap                                                             | **déjà effacé** au `mark_provisioned` |
| `provider_ssh_key_id` (clé bootstrap)       | clé enregistrée chez le provider                                      | si cloud                              |

**Honnêteté du modèle** : la rotation révoque l'accès **futur**. Le membre a pu
déjà exfiltrer ou utiliser les secrets ; l'UI doit le dire clairement.

## 2. Matrice de rotation : automatisable vs manuel

C'est le résultat structurant de l'analyse du code (providers + Cloudflare).

| Credential                                                                                                     | Action                                                                     | Auto ?                                                                                                                      | Mécanisme                                                                                       |
| -------------------------------------------------------------------------------------------------------------- | -------------------------------------------------------------------------- | --------------------------------------------------------------------------------------------------------------------------- | ----------------------------------------------------------------------------------------------- |
| **Token API cloud** — DO, Hetzner, HetznerDns, Vultr, Linode, Bunny, Scaleway, **et Cloudflare account token** | régénérer/révoquer                                                         | ❌ **MANUEL** : aucun provider n'expose la gestion de ses tokens par API (seulement des endpoints de validation en lecture) | UI : avertir + lien dashboard + champ « coller le nouveau token » → `update_integration`        |
| **Clés SSH serveur** (`admin` + `deploy`)                                                                      | déployer de nouvelles clés + **purger** les anciennes de `authorized_keys` | ✅ **AUTO**                                                                                                                 | nouveau playbook via `post_provision::run_playbooks_as_admin`                                   |
| **Tunnel Cloudflare** (`tunnel_token`)                                                                         | delete+recreate le tunnel → nouveau token → redéployer le connecteur       | ⚠️ **SEMI-AUTO**                                                                                                            | API CF (`DELETE`/`POST /cfd_tunnel`) + reprovision du serveur ; **dépend** d'un token CF valide |
| **sudo_password** (serveurs manuels)                                                                           | `chpasswd`/`passwd`                                                        | ⚠️ partiel                                                                                                                  | nouveau task playbook (ou manuel)                                                               |
| **Clé bootstrap provider**                                                                                     | supprimer chez le provider                                                 | ✅ AUTO (risque faible)                                                                                                     | `delete_ssh_key` (déjà implémenté)                                                              |

## 3. Décisions de conception

1. **Déclenchement** : à **chaque** `remove_member` (admin ou membre).
2. **Exécution = tâche de fond + état par ressource** _(décidé)_. Le retrait
   reste instantané (mutation de blob). La rotation tourne en arrière-plan, avec
   un statut **par serveur / par intégration** (`pending` / `in_progress` /
   `done` / `failed`), **reprenable** et **idempotent**. Résiste aux serveurs
   hors-ligne et aux échecs partiels ; ne bloque jamais le retrait.
3. **Ordre SSH** : on se connecte avec **l'ancienne** clé `admin` (notre seul
   accès) → déployer la nouvelle clé → **vérifier** la nouvelle → **puis** purger
   l'ancienne. (Une session SSH déjà ouverte survit au changement
   d'`authorized_keys` — l'auth n'est vérifiée qu'à la connexion.) Le playbook
   doit purger les anciennes clés (option `exclusive`/suppression explicite) ;
   aujourd'hui `prepare-ssh.yml` redéploie les **mêmes** clés sans purge.
4. **Dépendances d'ordre** : tourner un tunnel CF nécessite un token CF valide ;
   si ce token est lui-même à tourner (manuel), la rotation tunnel **attend** que
   l'utilisateur l'ait fait (l'état par ressource gère cette attente).
5. **Qui exécute** : un admin (détient les secrets + peut muter le blob). Si son
   device tombe en cours de route, un autre admin reprend (la rotation lit l'état
   par ressource depuis le blob et continue les `pending`/`failed`).
6. **Race** : le membre retiré a la même ancienne clé `admin` et peut se
   connecter en parallèle pendant la fenêtre de rotation. Inévitable ; la
   rotation minimise la fenêtre, elle ne l'élimine pas.

## 4. Plan par phases (plus petite tranche utile d'abord)

- **Phase A — UI + suivi (aucun impact infra). ✅ FAIT (2026-06-27).** Au
  retrait : marquer la team « rotation requise », lister précisément les
  credentials exposés, afficher un **guide de rotation manuelle** (liens
  dashboards par provider + champ pour coller le nouveau token →
  `update_integration`). Couvre l'exposition la plus grave (tokens API) ;
  livrable sans risque. Détail de l'implémentation en §7.
- **Phase B — Rotation SSH automatisée. ✅ FAIT (2026-06-28).** Détail en §8.
- **Phase C — Rotation tunnel Cloudflare. ✅ FAIT (2026-06-28).** delete+recreate
  tunnel via API CF, nouveaux `tunnel_token`/`tunnel_id`/`dns_record_id`, swap du
  connecteur ; couplée au modèle à générations ; conditionnée à un token CF valide.
  Détail en §9.
- **Phase D — bords. ✅ FAIT (2026-06-28).** Rotation SSH réelle de la **clé
  bootstrap** (root) d'un serveur cloud non provisionné + nettoyage de la clé chez
  le provider ; effacement de `sudo_password` au `mark_provisioned`. Détail en §10.

## 5. Fondations réutilisables (déjà présentes)

- `domain/servers/provisioning/post_provision.rs::run_playbooks_as_admin` —
  connexion `admin` (directe ou via tunnel), upload du bundle, run de playbook
  idempotent. **Vecteur des phases B/C.**
- `commands/provisioning.rs::reprovision_server` + `provisioning::service::reprovision`
  — modèle de tâche longue avec events de progression (à imiter pour la rotation).
- `infra/ssh.rs` — `SshClient::connect`/`connect_via`, `exec`, `upload`, TOFU.
- `domain/integrations/providers/cloudflare.rs` — create/delete tunnel, get token
  (phase C).
- `domain/integrations/service.rs::update_integration` (phase A) ;
  `delete_ssh_key` des providers (phase D).
- `ansible/playbooks/prepare-ssh.yml` — base à dériver pour `rotate-keys.yml`
  (ajouter la purge des anciennes clés).

## 6. Points d'entrée pour l'implémentation

- `domain/teams/service.rs::remove_member` / `rebuild_blob_for_removal` — point
  de déclenchement.
- `domain/teams/model.rs` — `Server` / `Integration` / `ServerTunnel` (où vivent
  les secrets + où ajouter un éventuel état de rotation par ressource dans le blob).
- `commands/teams/member.rs` — commande de retrait (où brancher le lancement de
  la tâche de fond).

## 7. Phase A — implémentation livrée (2026-06-27)

État dans le blob (source de vérité unique, aucune table SQLite) :

- `TeamPayload.rotation_required: bool` ↔ feuille meta CRDT `rotationRequired`
  (`domain/teams/crdt.rs`), exposée sur le `Team` côté IPC (`model.rs`).
- `Integration.rotation: Option<RotationStatus>` (`Pending` / `Done`) — porté par
  le chemin serde générique du CRDT (aucune logique de merge dédiée). L'enum est
  volontairement limité à `Pending`/`Done` ; `InProgress`/`Failed` arriveront avec
  l'automatisation (Phases B/C) — extension non-breaking (pré-prod, blob frais).

Déclenchement & suivi (`domain/teams/service.rs`) :

- `mark_credential_rotation_required` est appelé **inconditionnellement** dans
  `remove_member` (admin **ou** simple membre) : passe la team `rotation_required`
  et chaque token d'intégration `Pending`. Un nouveau retrait re-flague même un
  token déjà `Done` (il est ré-exposé).
- `update_integration` (`domain/integrations/service.rs`) passe l'intégration
  `Done` pendant une fenêtre de rotation (le token vient d'être re-validé contre
  l'API du provider).
- `acknowledge_credential_rotation` (service + commande Tauri
  `commands/teams/team.rs`) efface le flag et réinitialise les états par
  ressource — repart propre au prochain retrait. **C'est l'admin** qui acquitte,
  pas un auto-effacement : honnête vis-à-vis des clés SSH serveur encore non
  automatisables.

UI (`src/components/teams/credential-rotation-notice.tsx`, montée dans
`routes/teams/$id.tsx` pour les admins) : bannière d'avertissement honnête (le
membre a déjà déchiffré tous les secrets), liste des tokens avec badge
**À roter / Roté**, lien **Dashboard** par provider (`PROVIDER_TOKEN_URLS` dans
`lib/integrations.ts`), bouton **Roter le token** réutilisant `IntegrationDialog`
(paste → `update_integration`), note informative sur les clés SSH/tunnels des
serveurs, bouton **Marquer comme terminé** (→ `acknowledge_credential_rotation`).
`useUpdateIntegration` invalide aussi les queries d'équipe pour un basculement de
badge en direct.

Tests : roundtrip CRDT du flag + statut (`crdt.rs`), 2 tests RED-first sur le
déclenchement (`service.rs::rotation_tests`).

**Deux états non redondants** : le flag team-level couvre le cas « serveurs
exposés sans intégration » et porte l'acquittement explicite ; le statut
par-intégration est le suivi réel des tokens. La résolution (`acknowledge`) reste
manuelle tant que les Phases B–D ne couvrent pas SSH/tunnel.

## 8. Phase B — implémentation livrée (2026-06-28)

### Modèle à **générations** (source de vérité du blob)

Après une revue adversariale multi-agents (énumération exhaustive des courses
CRDT/hors-ligne), le suivi par flag booléen + enum LWW a été remplacé par un
**modèle à générations**, qui élimine par construction toute une classe de courses :

- `TeamPayload.rotation_generation: u64` — **compteur CRDT** (`LoroCounter`,
  `domain/teams/crdt.rs`), incrémenté à **chaque** retrait. Un compteur (pas une
  feuille scalaire) pour que deux retraits concurrents **s'accumulent** (1 + 1 = 2)
  au lieu de se télescoper en LWW.
- Chaque `Server`/`Integration` porte `rotated_generation: u64` — la génération à
  laquelle son credential a été (re)posé. **Exposé ⟺ `rotated_generation < génération
d'équipe`.** Un credential **« naît » à la génération courante** (`add_*`), donc un
  ajout _postérieur_ au retrait n'est jamais exposé, et un enregistrement fusionné
  _antérieur_ l'est automatiquement.
- `RotationStatus` (`Pending`/`InProgress`/`Done`/`Failed`) et `rotation_required`
  sont **dérivés** au passage IPC (`into_team`) à partir des générations + des indices
  serveur `rotation_in_progress`/`rotation_error` ; **jamais stockés** dans le CRDT
  (champ `rotation` exclu de `record_object`). Le frontend est donc **inchangé**.

Déclenchement (`service.rs::record_member_removal`) : incrémente la génération (tout
credential en retard devient exposé) ; les serveurs **non provisionnés** exposés sont
**régénérés en blob** sur-le-champ (sans SSH) via
`regenerate_exposed_unprovisioned_servers` (relancé aussi à chaque merge admin).

Cœur SSH (`key_rotation.rs`) en **ordre anti-lockout** : `deploy_new_keys` (ancienne
clé `admin` → dépôt **additif** → **vérification** par reconnexion directe/tunnel),
puis persistance des nouvelles clés dans le blob, puis `purge_old_keys` (nouvelle clé
`admin` → suppression des **anciennes clés nommées**). Playbook
`ansible/playbooks/rotate-keys.yml` (`lineinfile present`/`absent`).

> **Durci en Phase D (ancre de purge).** La revue de Phase D a trouvé que ce cœur
> orphelinait la clé **originale** si la purge échouait après le persist puis
> retry (la « vieille » re-dérivée devenait la nouvelle). Corrigé par les ancres
> `Server.previous_managed_public`/`previous_admin_public` (posées au persist,
> purgées **en premier** au retry, effacées au settle). Détail en §10 « Revue
> adversariale ».

Tâche de fond (`commands/provisioning.rs`) : `rotate_server_inner` capture la
génération cible, pose `rotation_in_progress`, déploie/vérifie/purge, puis
`complete_rotation(target_gen)` → avance `rotated_generation`; si la génération a
avancé entre-temps, le serveur reste exposé et la rotation **se relance**. Pilotes :
`remove_member`, `resume_pending_rotations` (démarrage), `retry_server_rotation`, et —
nouveau — un **listener `team:blob-updated`** (`bootstrap.rs` → `resume_team_rotations`)
qui relance les rotations exposées découvertes par un **merge** (sans redémarrage).
Single-flight via `ProvisioningGuard` (partagé avec provision/reprovision).

### Invariants de sûreté (12 scénarios de la revue)

- **Pas de lockout par crash** : nouvelles clés persistées **avant** la purge.
- **Pas de lockout cross-device** : purge **non-exclusive** (clés anciennes nommées,
  jamais de réécriture totale) → deux rotations concurrentes laissent chacune la clé
  de l'autre ; la clé gagnante (LWW) du blob reste toujours autorisée.
- **Re-rotation fiable** (`#1`/`#2`/`#3`/`#7`/`#10`) : l'exposition est une comparaison
  de générations, pas un flag LWW. Un nouveau retrait ré-expose même un credential
  `Done` (le compteur n'est jamais un no-op) ; `acknowledge` ne peut pas court-circuiter
  un retrait concurrent ; un credential ajouté _après_ le retrait n'est jamais
  sur-roté.
- **Course provisioning** (`#4`) : la régénération ignore un serveur en statut
  `Provisioning` (les clés du blob ne peuvent diverger de celles déployées).
- **Moteur sur merge** (`#5`) : le listener `team:blob-updated` relance les rotations.
- **Re-paste du même token** (`#9`) : `Integration::record_reissue` n'avance la
  génération que si les credentials **changent** réellement.

### Limites résiduelles (documentées, non corrigées)

- **`#6` (→ Phase D, désormais traité — voir §10)** : pour un serveur cloud **non
  provisionné**, la clé **bootstrap** (`initial_private_key`, = root chez le provider)
  n'était pas rotée (seules les paires `admin`/`deploy` managées l'étaient) — un membre
  retiré gardait root sur la VPS jusqu'au provisioning+durcissement (ou destruction).
  **Phase D rote maintenant la bootstrap** (rotation réelle de `authorized_keys` root).
  Reste un résidu documenté : le `password`/`sudo_password` d'un serveur **manuel**
  (credential propre du membre) n'est pas roté automatiquement — voir §10.
- **`#8`** : double rotation **concurrente** de la clé de **signature** (deux retraits
  d'admin simultanés) peut forker la chaîne de clés → partition de sync. Défaut
  pré-existant, indépendant de la rotation des credentials (cf. mémoire
  `project_crdt_migration_loro`).
- **`#11`** : suppression d'un serveur **manuel** concurrente à un retrait → le merge
  fait gagner la suppression ; l'hôte (toujours vivant) garde la clé du membre retiré,
  sans trace côté équipe. Edge à faible impact.
- **Course micro provisioning/régénération** (résiduel de `#4`) : si un retrait régénère
  un serveur `Created` au moment exact où un autre device démarre son provisioning et
  lit les anciennes clés, le blob et l'hôte peuvent diverger (fenêtre étroite,
  cross-device). Minimisée par le saut des serveurs `Provisioning`.

---

## 9. Phase C — implémentation livrée (2026-06-28)

### Ce qu'on rote et pourquoi

Un membre retiré a déchiffré le `tunnel_token` (credential du **connecteur**). Avec
lui, il peut enregistrer un connecteur sur ce tunnel et **router/intercepter** le
trafic `ssh.<zone>`. On rote donc le token en **remplaçant tout le tunnel** :
créer un tunnel neuf (id + token) → basculer le connecteur cible sur le nouveau
token → repointer le DNS du hostname (stable) vers le nouveau tunnel → vérifier →
supprimer l'ancien tunnel. Conception vérouillée par une revue multi-agents
(panel de 3 designs + énumération adversariale de 23 scénarios) **avant** de coder,
puis l'implémentation **adversarialement revue** (5 défauts réels trouvés et
corrigés, dont 2 lockouts et 1 trou de sécurité — voir « Revue » ci-dessous).

### Couplage au modèle à générations (pas de génération séparée)

Pour un serveur **provisionné à tunnel**, la rotation fait SSH (Phase B) **et**
tunnel ; `complete_rotation(target_gen)` reste l'**unique** point de settle, atteint
**seulement** après que les **deux** ont réussi. Un échec tunnel → `mark_rotation_failed`
(`rotation_error`), génération **non avancée** → reste exposé → retry (mêmes pilotes
que Phase B : `resume_pending_rotations`, listener `team:blob-updated`,
`retry_server_rotation`). `complete_rotation` est désormais **monotone**
(`rotated_generation = max(courant, target)`) pour qu'un settle périmé (après un
retrait concurrent) ne **régresse** jamais un serveur de réglé → exposé.

### L'ordre anti-lockout (le port 22 est fermé : le tunnel EST le chemin d'accès)

`tunnel_rotation::tunnel_rotation_steps()` encode l'ordre comme **donnée** (testée,
façon `first_run_steps`), et `commands/provisioning.rs::rotate_tunnel_phase` le
pilote :

1. **CreateNewTunnel** (API CF, additif) — `cloudflare::create_replacement_tunnel` :
   find-or-create d'un tunnel nommé `spin-<srv>-g<gen>` (déterministe → idempotent
   sur retry, pas de doublon) + ingress `ssh://localhost:22` + token ; rollback si
   échec post-create.
2. **PersistNewTunnel** (écriture blob, **ancre crash**) — `persist_rotated_tunnel` :
   l'ancien `tunnel_id`/`tunnel_token` → `previous_tunnel_id`/`previous_tunnel_token`,
   les nouveaux prennent la place, `dns_record_id` conservé, génération **non**
   avancée. `previous_tunnel_id.is_some()` ⟹ « mi-cutover » pour une reprise.
3. **SwapConnector** (cible, **détaché**) — `swap_connector_detached` : `connect_as`
   admin **via l'ancien tunnel** → upload des fichiers token (0600) + script →
   `sudo systemd-run --no-block` d'un script shell (enfant de PID 1, survit à la mort
   de la session SSH que `cloudflared service uninstall` provoque) qui **uninstall →
   install nouveau token**, avec **rollback in-script** vers l'ancien token si le
   nouveau ne devient pas actif (≤ 60 s) + `flock` (sérialise). L'hôte finit toujours
   avec exactement **un** connecteur vivant.
4. **AwaitNewConnector** (poll API CF) — `await_new_connector` +
   `cloudflare::tunnel_has_active_connection` : on **confirme** que le nouveau
   connecteur est enregistré au edge **avant** de bouger le trafic (jamais repointer
   le DNS vers un tunnel sans connecteur). Parse correctement le schéma CF imbriqué
   (`result[].conns[].is_pending_reconnect`, snake_case) → ignore les « ghosts » de
   reconnexion.
5. **RepointDns** (API CF, in-place) — `repoint_tunnel_dns` (PATCH du CNAME existant) :
   le **cutover de sécurité**. Hostname et `dns_record_id` stables.
6. **VerifyNewTunnel** (`connect_via`) — `verify_tunnel` (réutilise
   `verify_admin_via_tunnel`) : prouve DNS → nouveau tunnel → nouveau connecteur →
   `localhost:22` **avant** toute destruction.
7. **DeleteOldTunnel** (API CF, best-effort) — `delete_tunnel_by_id` (404-tolérant),
   gardé contre la suppression du tunnel **vivant** (`old_id == current_id`). Une fois
   le DNS repointé, l'ancien token est déjà neutralisé (plus de trafic vers l'ancien
   tunnel) ; la suppression invalide définitivement.

Le **settle** (avancée de la génération, par l'appelant) n'intervient qu'**après**
ce plan, donc un settle réussi **implique** un cutover vérifié.

### Reprise (crash/échec mi-cutover) — `previous_tunnel_id` posé

`rotate_tunnel_phase` réconcilie depuis l'état **réel** des connecteurs CF (jamais
un 3ᵉ tunnel) : `new` vivant → finir le cutover (repoint DNS → verify → delete old) ;
sinon `old` vivant → repointer DNS sur l'ancien (rejoignable), re-swap vers le nouveau
(persisté), await, repoint, verify, delete ; sinon **aucun vivant** → hôte injoignable
par tunnel → échec → break-glass **console** (résidu documenté).

**Sûreté centrale (corrigée en revue)** : sur une **reprise**, l'ordre des phases
**s'inverse** — `rotate_server_inner` fait la **réconciliation tunnel D'ABORD** (qui
restaure la joignabilité via le repoint DNS), **puis** la phase SSH (`run_ssh_rotation`,
qui révoque **aussi** toute clé exposée par un retrait survenu depuis le début du
cutover), **puis** settle. Ne **jamais sauter** SSH sur reprise : un saut avancerait la
génération sans purger la clé qu'un membre retiré mi-cutover détient (trou de sécurité
identifié et fermé). Sur un flux **frais** : SSH d'abord (hôte joignable), puis tunnel.
Dans les deux cas, le settle n'arrive qu'après SSH **purge** ET cutover tunnel
vérifié.

### Serveur à tunnel **non provisionné** (matérialisé) — `dematerialize_tunnel`

Un tunnel peut être **matérialisé** (`materialize_tunnel_if_needed` au début du
provisioning) sur un serveur dont le provisioning n'a pas abouti : son `tunnel_token`
est exposé mais il n'y a **pas d'hôte** où basculer un connecteur. La tâche de fond le
**dématérialise** : `teardown_tunnel` (tunnel **+** record DNS) puis, **atomiquement
sous le verrou**, efface les ids/token matérialisés **et** règle le serveur à la
génération **courante** (lue sous le verrou, monotone) — sûr face à un retrait
concurrent pendant le teardown lent (le token est déjà mort, et le serveur redevient
un simple non-provisionné sans tunnel, repris par le chemin in-blob). Le prochain
provisioning re-matérialise un tunnel frais né à la génération courante.
`servers_needing_rotation` inclut donc aussi ces serveurs (non-provisionnés à tunnel
matérialisé, hors statut `Provisioning`) ; `regenerate_exposed_unprovisioned_servers`
ne **règle pas** un serveur à tunnel matérialisé (il le laisse exposé pour cette tâche).

### Implémentation (carte)

- **Modèle** (`teams/model.rs`) : `ServerTunnel.previous_tunnel_id/previous_tunnel_token`
  (`#[serde(default)]`, BLOB-only, masqués par `strip_sensitive`),
  `Server::has_materialized_tunnel()`.
- **API CF** (`integrations/providers/cloudflare.rs`) : `create_replacement_tunnel`
  (+ `find_tunnel_by_name`, `tunnel_name_for_rotation`), `repoint_tunnel_dns`
  (+ `update_proxied_cname` PATCH), `tunnel_has_active_connection`
  (`CfTunnelClient`/`CfTunnelConn`), `delete_tunnel_by_id` (404-tolérant).
- **Primitives** (`servers/provisioning/tunnel_rotation.rs`, frère de `key_rotation.rs`) :
  `TunnelRotationStep`/`tunnel_rotation_steps()`, `swap_connector_detached` +
  `swap_script` (pur), `await_new_connector`, `verify_tunnel`. `verify_admin_via_tunnel`
  passé `pub(crate)`.
- **`ServerService`** : `cloudflare_creds_for_tunnel`, `persist_rotated_tunnel`,
  `dematerialize_tunnel` (settle atomique), `complete_rotation` (monotone + efface
  `previous_*`), `servers_needing_rotation` (filtre étendu).
- **Orchestration** (`commands/provisioning.rs`) : `rotate_server_inner` (garde
  d'exposition → in_progress → branche dématérialisation OU [reprise: tunnel→SSH /
  frais: SSH→tunnel] → settle), `rotate_tunnel_phase`, `run_ssh_rotation`,
  `settle_rotation`, `best_effort_delete_old_tunnel`.
- **Frontend** : la notice (`credential-rotation-notice.tsx`) — statut dérivé inchangé
  (le serveur à tunnel couvre SSH+tunnel) ; seul le libellé corrigé (« clés SSH **et**
  jetons de tunnel Cloudflare rotés automatiquement »). Pas de changement de bindings
  côté types IPC hors les 2 champs `previous_*`.

### Revue adversariale (5 défauts trouvés → corrigés)

Une revue multi-agents de l'implémentation a trouvé **5 défauts réels** (0 réfuté),
tous corrigés et testés (RED quand possible) :

- **[lockout] Reprise injoignable** : la phase SSH tournait **avant** la réconciliation
  tunnel → impossible de joindre un hôte mi-swap. → SSH **différé** après la
  réconciliation sur reprise.
- **[lockout] Parse CF erroné** : `tunnel_has_active_connection` lisait un champ
  top-level camelCase inexistant → tout `None` → tunnel à « ghosts » lu comme vivant →
  DNS repointé vers un tunnel sans connecteur. → parse imbriqué snake_case correct.
- **[security] Settle sans purge (introduit par le 1ᵉʳ correctif)** : **sauter** SSH sur
  reprise pouvait avancer la génération sans révoquer la clé d'un membre retiré
  mi-cutover. → SSH **toujours exécuté** (différé, jamais sauté) avant le settle.
- **[correctness] Génération périmée à la dématérialisation** : settle à une génération
  capturée avant le teardown lent + `complete_rotation` non-monotone → serveur coincé
  exposé, bloquant l'acquittement. → settle **atomique à la génération courante** +
  `complete_rotation` **monotone** (`max`).
- **[minor] Échec de settle silencieux** : laissait le serveur coincé `InProgress`. →
  route via `mark_rotation_failed` (efface in_progress + rebroadcast).

### Limites résiduelles (documentées, non corrigées)

- **Fuite de tunnel orphelin cross-génération** (sécurité-neutre) : crash entre
  CreateNewTunnel et PersistNewTunnel **+** avancée de génération pendant l'arrêt →
  la reprise (chemin frais à la nouvelle génération) crée un autre tunnel, laissant
  le `…-g<ancienne>` orphelin chez CF. Sans connecteur, sans DNS, token jamais persisté
  → aucun membre retiré ne l'a détenu. Nettoyable par un balayage best-effort par préfixe.
- **« Aucun connecteur vivant » sur reprise** : si l'hôte meurt pendant le swap, le
  tunnel est le seul accès → injoignable → break-glass **console** + reprovisioning.
- ~~**`teardown_tunnel` non 404-idempotent**~~ **→ CORRIGÉ (2026-06-28).** `delete_tunnel`
  (le helper partagé) tolère désormais le 404 (comme `delete_tunnel_by_id`, qui y délègue
  maintenant), donc un retry de `dematerialize_tunnel` après un teardown réussi mais un
  échec d'écriture blob local ne re-échoue plus.
- **Non validé END-TO-END sur un vrai serveur à tunnel** : comme Phase B et le
  reprovisioning-via-tunnel (cf. `PROVISIONING.md`), ce chemin (swap détaché
  `systemd-run`, schéma de l'API CF `connections`, timing de mort de session) reste à
  éprouver sur OrbStack/VPS réel. La logique pure + le couplage générations sont
  couverts par des tests RED.

---

## 10. Phase D — implémentation livrée (2026-06-28)

### Ce qu'on rote et pourquoi

Deux résidus que A–C ne couvraient pas (résidu `#6`) :

1. **Clé bootstrap (root) d'un serveur cloud non provisionné.** À la création, le
   provider injecte la **clé publique bootstrap** dans le compte **root** de la VPS ;
   sa privée vit en `Server.initial_private_key`. Un membre retiré l'a déchiffrée → il
   a **root** sur une VPS créée-mais-pas-encore-durcie (port 22 ouvert, root SSH on).
   Phase B ne régénérait que les paires managées (non encore déployées) d'un tel
   serveur ; la bootstrap, **déjà sur l'hôte**, ne peut être révoquée que par une vraie
   rotation de `/root/.ssh/authorized_keys`. C'est **l'exposition la plus sérieuse** de
   Phase D.
2. **`sudo_password` (serveurs manuels).** Effacé désormais au `mark_provisioned`
   (comme `password`/`initial_private_key`) : après durcissement, `admin` est NOPASSWD
   par clé, l'app n'en a plus besoin — et l'effacer empêche un futur retrait de le
   ré-exposer. Le `password`/`sudo_password` d'un serveur manuel **non provisionné**
   reste un **résidu documenté** (voir « Limites »).

### Couplage au modèle à générations (le patron Phase C, réutilisé)

Comme la **dématérialisation tunnel** de Phase C, un serveur cloud non provisionné à
**bootstrap exposée** n'est **pas réglé en blob** : `Server::has_exposed_bootstrap()`
(`!is_provisioned() && initial_private_key.is_some()`) est le pendant de
`has_materialized_tunnel()`. `regenerate_exposed_unprovisioned_servers` régénère bien
ses paires managées/admin (le membre les a déchiffrées) mais **ne le règle pas** ; il
devient une **tâche réseau** (`servers_needing_rotation` l'inclut, **une fois qu'il a
une IP** à joindre). Le settle reste `complete_rotation` (monotone, `needs_rerun`),
unique point d'avancée de génération.

### L'ordre anti-lockout (port 22 ouvert, root direct — pas de tunnel/admin)

Une VPS non provisionnée n'est pas durcie : la rotation se fait par **SSH root direct
sur le port 22** avec l'ancienne clé bootstrap (`known_hosts::connect_with_tofu` en
root) — le chemin même que `provision()` utilise pour sa première connexion. L'ordre
calque `key_rotation.rs` (`domain/servers/provisioning/bootstrap_rotation.rs`) :

1. **deploy** (`deploy_new_bootstrap_key`) : connexion root par l'**ancienne** clé →
   ajout **additif** de la nouvelle clé à `authorized_keys` → **vérification** par une
   reconnexion root avec la nouvelle clé. L'ancienne marche encore : un échec de
   vérif n'a rien supprimé.
2. **persist** (`persist_rotated_bootstrap`) : nouvelle privée → `initial_private_key`,
   génération **non** avancée. **Ancre crash** : l'hôte ne perd jamais l'ancienne clé
   tant que le blob ne porte pas une nouvelle clé connectable — donc `provision()` (qui
   lit `initial_private_key` via `select_auth`) et la purge ont **toujours** une clé
   bootstrap utilisable, jamais de lockout.
3. **purge** (`purge_old_bootstrap_key`) : connexion root par la **nouvelle** clé →
   suppression de l'**ancienne** clé de `authorized_keys`. La purge cible le **blob de
   clé** (champ base64), pas une ligne exacte : la ligne a été **injectée par le
   provider** (commentaire/format possiblement différents des nôtres) ; matcher le blob
   est robuste tout en ne retirant **que** la clé nommée (jamais la nouvelle clé d'un
   pair concurrent — la sûreté cross-device de la purge nommée de Phase B). Vérifie
   ensuite que la nouvelle clé est **toujours présente** (échec bruyant sinon).
4. **provider hygiène** (`rotate_provider_bootstrap_key`, best-effort) : enregistre la
   nouvelle clé publique chez le provider → bascule `provider_ssh_key_id` → supprime
   l'ancienne clé enregistrée. No-op pour Linode (clé inline, `provider_ssh_key_id`
   None) et les serveurs manuels. Non bloquant : la rotation de l'hôte est la vraie
   révocation ; la clé enregistrée est publique, gardée pour le seul teardown.
5. **settle** : `settle_rotation(target_generation)` (monotone, `needs_rerun`).

Le settle n'arrive qu'**après** la purge (et la dématérialisation tunnel éventuelle),
donc un settle réussi **implique** que l'ancienne clé root a été retirée de l'hôte.

### Serveur cloud non provisionné **à tunnel matérialisé** (combiné)

Un provisioning qui matérialise le tunnel puis **échoue avant durcissement** laisse un
serveur `Failed` : non provisionné, bootstrap **et** tunnel exposés (port 22 toujours
ouvert). `rotate_server_inner` (branche `!provisioned`) traite les deux puis **règle
une seule fois** : tunnel démantelé **sans settle** (`teardown_materialized_tunnel`,
jumeau de `dematerialize_tunnel` sans le settle) **d'abord** (pour qu'un échec bootstrap
au retry ne re-démantèle pas), **puis** rotation bootstrap, **puis**
`settle_rotation(target_gen)`. Le settle partagé (≠ le settle-à-la-génération-courante
de `dematerialize_tunnel`) préserve la sémantique `needs_rerun` : un retrait avançant la
génération en cours de route relance tout, plutôt que de marquer réglé un serveur dont
un membre tout juste retiré détiendrait la clé root fraîche. Un serveur **custom** à
tunnel (sans bootstrap) garde le chemin Phase C inchangé (`dematerialize_tunnel`, settle
atomique).

### Pilotes & sûreté

Mêmes pilotes que B/C (`resume_pending_rotations`, listener `team:blob-updated`,
`retry_server_rotation`), même single-flight `ProvisioningGuard` (partagé avec
provision/reprovision → jamais de rotation bootstrap **pendant** un provisioning sur le
même device ; `servers_needing_rotation` saute aussi le statut `Provisioning`).

### Implémentation (carte)

- **Modèle** (`teams/model.rs`) : `Server::has_exposed_bootstrap()` ;
  `Server.previous_initial_public` (**ancre de purge**, jumeau de
  `previous_tunnel_id` — voir « Ancre de purge » plus bas), masquée par
  `strip_sensitive`.
- **Cœur SSH** (`servers/provisioning/bootstrap_rotation.rs`, frère de
  `key_rotation.rs`) : `deploy_new_bootstrap_key`, `purge_old_bootstrap_key`,
  `connect_root` (root direct port 22), `verify_root_key`, `key_blob`, et les builders
  purs **testés** `deploy_root_key_cmd` / `purge_root_key_cmd`.
- **`ServerService`** : `persist_rotated_bootstrap` (ancre crash **+ ancre de purge**,
  sans settle), `rotate_provider_bootstrap_key` (hygiène provider best-effort),
  `teardown_materialized_tunnel` (jumeau sans-settle de `dematerialize_tunnel`),
  `servers_needing_rotation` (filtre étendu : `has_exposed_bootstrap && ip`),
  `mark_provisioned` (efface aussi `sudo_password`), `complete_rotation` (efface les
  ancres de purge au settle).
- **`TeamService`** : `regenerate_exposed_unprovisioned_servers` ne règle plus un
  serveur à bootstrap exposée (laissé à la tâche réseau).
- **`infra/ssh.rs`** : `public_key_from_private` (dériver l'ancienne publique à purger).
- **Orchestration** (`commands/provisioning.rs`) : branche `!provisioned` de
  `rotate_server_inner` (custom-tunnel → dématérialisation ; cloud → [teardown tunnel
  sans settle] → `rotate_bootstrap_phase` → settle), `rotate_bootstrap_phase` (reprise :
  purge de l'ancre antérieure **d'abord**, puis rotation fraîche).
- **Frontend** : inchangé — le statut dérivé (`Pending`/`InProgress`/`Failed`/`Done`)
  est le même ; un serveur cloud à bootstrap exposée apparaît simplement dans la liste
  « clés SSH des serveurs » de la notice, comme un serveur provisionné. (`bindings.ts`
  régénéré pour les champs d'ancre, masqués → toujours `null` côté frontend.)

### Tests (RED par scénario, sans réseau)

`has_exposed_bootstrap` (cloud non provisionné oui / manuel non / provisionné non) ;
`regenerate` **ne règle pas** un serveur à bootstrap exposée mais **règle** un manuel ;
`servers_needing_rotation` inclut le cloud exposé **avec IP** seulement (saute
WaitingForIp et le manuel) ; `persist_rotated_bootstrap` pose la clé **sans** avancer la
génération ; `public_key_from_private` roundtrip ; builders shell `deploy_root_key_cmd`
/ `purge_root_key_cmd` (idempotence, purge par blob, garde anti-lockout de la nouvelle
clé). Le cœur réseau (deploy/verify/purge root) reste à éprouver **end-to-end sur un
vrai VPS cloud** (OrbStack ne couvre pas le cloud — cf. `PROVISIONING.md`).

### Revue adversariale → l'ancre de purge (1 défaut de sécurité trouvé, corrigé)

Une revue multi-agents de l'implémentation (4 lentilles → vérification sceptique 2/3 →
synthèse) a trouvé **1 défaut de sécurité réel** :

- **[security] Purge sans ancre — orphelin de la clé originale.** `rotate_bootstrap_phase`
  dérivait la clé à purger depuis `initial_private_key` **courant**, puis le persist
  l'écrasait par la nouvelle (l'**originale** devenait irrécupérable du blob). Si la purge
  échouait **après** le persist (échec SSH transitoire **ou** crash), le retry re-dérivait
  « l'ancienne » = la **nouvelle** clé → il purgeait la nouvelle, laissant l'**originale**
  (que le membre retiré détient) **pour toujours** dans `/root/.ssh/authorized_keys`, alors
  que le serveur passait `Done`. Un cas plus profond (génération avançant pendant
  l'interruption) est atteignable même **mono-device**.
- **Correctif — l'ancre de purge** (`Server.previous_initial_public`, jumeau de
  `previous_tunnel_id`) : le persist **pose** la publique de la clé à purger dans la même
  écriture blob ; une reprise purge **d'abord** cette ancre (en se connectant par la clé
  courante déjà déployée), **avant** de la réécraser par une rotation fraîche — donc un
  retry ne ré-dérive jamais « l'ancienne » de la clé tournée et n'orpheline jamais la clé
  d'un membre retiré ; le settle (`complete_rotation`) efface l'ancre. RED test :
  `persist_rotated_bootstrap` pose l'ancre, `complete_rotation` l'efface.

**Défaut jumeau en Phase B (rotation des clés `deploy`/`admin`)** : la revue a constaté
le **même** défaut structurel dans `run_ssh_rotation`/`persist_rotated_keys`/
`purge_old_keys` (déjà livré en Phase B). Corrigé **symétriquement** (avec accord
explicite, hors périmètre D strict) par les mêmes ancres `previous_managed_public` /
`previous_admin_public` (posées au persist, purgées en premier au retry, effacées au
settle) ; RED test `persist_rotated_keys_anchors_old_keys_then_settle_clears_them`. La
**reprise tunnel de Phase C** (qui réutilise `run_ssh_rotation`) reste correcte : sur un
flux frais les ancres valent `None` (comportement identique), sur une reprise avec ancre
elle purge en plus la clé orpheline (strictement meilleur).

### Limites résiduelles (documentées, non corrigées)

- **`password`/`sudo_password` d'un serveur manuel non provisionné** : c'est le
  credential **propre** du membre (saisi par lui) ; le changer (`passwd`/`chpasswd`)
  casserait l'accès légitime du client. Décision **(a)** : on **documente** que la
  valeur reste connue du membre côté hôte ; le serveur est réglé en blob (ses clés
  app `admin`/`deploy` régénérées). Un **task playbook chpasswd** (option **(b)**)
  reste possible mais **non implémenté** (risque produit). L'auth **agent** ne met
  jamais de clé privée dans le blob → **rien à roter** (confirmé par
  `has_exposed_bootstrap` faux).
- **Course cross-device provisioning ↔ rotation bootstrap** : sur deux devices, un
  provisioning et une rotation bootstrap peuvent se chevaucher (single-flight
  per-device). Sans lockout (les clés managées déployées par le provisioning restent
  joignables) ni trou (le durcissement coupe root SSH, neutralisant toute clé root) —
  même classe que la micro-course provisioning/régénération documentée en Phase B.
- **Non validé END-TO-END sur un vrai serveur cloud** : comme Phase B/C, la logique
  pure + le couplage générations sont couverts par des tests RED ; le chemin réseau
  root-direct n'a pas tourné sur une vraie VPS.

---

**État** : **Phases A, B, C & D livrées** (modèle à générations, sûr cross-device et
reprenable, conçu + implémenté + adversarialement revu, validé par une suite de tests
RED par scénario ; **non encore validé end-to-end** sur un vrai serveur à tunnel ni sur
la rotation bootstrap d'une vraie VPS cloud). Résidus documentés : `password`/
`sudo_password` d'un serveur manuel (credential propre du membre, non auto-rotable),
tokens API cloud (aucun provider n'expose la gestion par API — UX manuelle de Phase A).
