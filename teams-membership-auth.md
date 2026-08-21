# Refonte du control-plane d'autorité des équipes — correctif #4 (eclipse / anti-rollback)

Document de **conception** (à valider avant tout code crypto). Cible le **défaut #4** de la
revue de sécurité des teams (memory `project_teams_security_review`), requalifié **bloquant
prod** par la revue 2026-06-29 et **prouvé par un test RED** (`envelope.rs::eclipse_4_…`,
`#[ignore]`).

Connexe : `loro-migration.md` (data-plane CRDT), `credential-rotation.md` (modèle à
générations — réutilisé tel quel ici).

> **TL;DR** — Aujourd'hui la nouvelle clé de signature d'équipe est **certifiée par la clé
> qu'on révoque** (key-chain auto-signée), et l'ancre TOFU **avance inconditionnellement**.
> Un admin retiré, qui détient encore l'ancienne clé partagée, forge donc une rotation
> qu'un pair éclipsé accepte — et la capture devient **permanente**. Le correctif sépare le
> **data-plane** (confidentialité, inchangé : age + Loro) du **control-plane** (autorité :
> qui est membre/admin, quelle est la clé de données courante), et fait porter l'autorité
> par un **journal d'opérations authentifié par auteur** (op-DAG signé), où chaque opération
> est signée par la **clé d'identité individuelle** de l'admin qui l'émet — du matériel
> qu'un admin retiré **ne possède pas**. La capture permanente devient une divergence
> **transitoire et auto-réparable** à la reconnexion.

---

## 1. Le problème (rappel précis)

Chemin de l'attaque, tel que le code l'autorise aujourd'hui :

1. La rotation certifie la nouvelle clé `vk_new` en la **signant avec l'ancienne clé de
   signature `sk_old`** (`KeyChainEntry::rotation`, `envelope.rs:38-48` ; appelée par
   `resolve_signing_material`, `service.rs:657-678`).
2. `sk_old` est **partagée à tous les admins** via `admin_envelope` (`envelope.rs:205-206`),
   donc un admin tout juste **retiré la détient encore**.
3. `verify_key_chain` (`envelope.rs:386-431`) n'a **aucun garde anti-fork** : il localise
   l'ancre, parcourt la chaîne, vérifie `last == current`. Une chaîne forgée
   `[vk_old, rotation(evil_vk, sk_old)]` ancrée à `vk_old` **passe**.
4. `write_blob` / `apply_remote_blob` (`repository.rs:160-181`, `:211-218`) avancent l'ancre
   `trusted_verifying_key` **inconditionnellement** vers la clé du dernier blob accepté.

Conséquence : un pair **hors-ligne pendant la rotation légitime** est encore ancré à
`vk_old`. Il accepte le blob forgé (l'admin retiré s'y ré-injecte), avance son ancre vers
`evil_vk`, puis **rejette définitivement** la chaîne légitime `[…, vk_old, vk_new]` (qui ne
contient pas `evil_vk`). Forgerie silencieuse → **capture/partition permanente**.
`merge_signing_material` (« longest chain wins », `listener.rs:389-403`) préfère même le
fork étendu de l'attaquant.

> Le `version=u64::MAX` du write-up d'origine est **obsolète** post-Loro : l'acceptation est
> décidée par les version-vectors (`crdt::compare`), pas par le `u64`. La cause décisive est
> **l'ancre périmée + l'auto-certification de la clé**.

---

## 2. Cible de sécurité (honnête)

Ce qui est **inéliminable** : un pair hors-ligne **ne peut pas** apprendre un retrait dont
il n'a jamais reçu la preuve. Donc le **rejet immédiat** par un pair jamais informé est
**impossible** — toute conception qui le promet est fausse. _(C'est précisément ce que le
test RED `eclipse_4_…` sur-spécifie aujourd'hui ; voir §10.)\_

Ce qui **est** atteignable, et qui est la vraie cible :

- **C1 — Pas de capture permanente.** Un pair qui a transitoirement adopté une branche
  forgée **re-converge déterministiquement** vers la branche légitime dès qu'il reçoit la
  preuve du retrait. La fenêtre se referme à la reconnexion.
- **C2 — Confinement immédiat pour les pairs informés.** Tout pair qui a déjà vu le retrait
  rejette **immédiatement** toute opération ultérieure signée par l'admin retiré.
- **C3 — Le retrait gagne toujours** le fork (remove-wins, déjà la doctrine du code :
  `unmergeable_winner_is_remote` `listener.rs:459-471`, `build_remove_wins_blob` `:609-650`).
- **C4 — Attribution.** Toute opération de control-plane est rattachable à l'admin qui l'a
  émise (audit trail, aujourd'hui inexistant — cf. clé de signature partagée).

---

## 3. Principe : séparer data-plane et control-plane

| Plan        | Contenu                                             | Aujourd'hui                                                                         | Après                                                                                                                |
| ----------- | --------------------------------------------------- | ----------------------------------------------------------------------------------- | -------------------------------------------------------------------------------------------------------------------- |
| **Data**    | servers, integrations, meta, `rotation_generation`  | Loro snapshot, age outer pour tous les membres, signé par la clé d'équipe partagée  | **inchangé** (age + Loro), mais la **clé qui le signe** et **le jeu de destinataires** sont dérivés du control-plane |
| **Control** | qui est membre/admin, rôle, clé de données courante | key-chain auto-signée + member-list **dans** le payload data + ancre TOFU avançante | **op-DAG signé par auteur**, **non compacté**, autorité de l'appartenance et des rotations                           |

L'autorité ne doit plus vivre **dans** le payload data (compactable, signé en bloc par une
clé partagée auto-certifiée). Elle vit dans un journal séparé dont **chaque opération porte
sa propre preuve d'autorité**.

---

## 4. Identité de signature par membre

Chaque membre possède une **clé d'identité Ed25519 stable**, dérivée du **même mnémonique
BIP-39** que sa clé age, via HKDF avec un `info` distinct (domain separation), exactement
comme `derive_keypair_from_mnemonic` (`identity/service.rs:55-89`, `HKDF_INFO =
"age-identity-v1"`) :

```
seed (BIP-39) → HKDF-SHA256(salt="spin", info="member-signing-identity-v1") → 32 o
              → Ed25519 SigningKey
```

- **Stable, déterministe, restaurable** depuis le mnémonique (comme la clé age) → zéro
  stockage supplémentaire, suit l'identité sur tous les devices de l'utilisateur.
- La **clé publique** d'identité entre dans `TeamMember` (nouveau champ
  `signing_identity: String`, base64) — `model.rs:149-160`.
- **Pinning au invite** : l'invité envoie sa clé publique d'identité dans `JoinRequest`,
  l'admin la pin dans l'entrée membre ; l'invité pin l'identité du genesis/founder reçue
  dans `JoinResponse` (`invite.rs:51-71`). Le **SAS d'invitation (#7) doit couvrir cette
  clé** — voir §9 et le correctif SAS séparé.

> **Décision D1.** Réutiliser le mnémonique pour dériver l'identité de signature (recommandé,
> KISS) **vs** générer une keypair de signature indépendante stockée au keychain. Recommandé :
> dérivée du mnémonique — pas de nouveau secret à sauvegarder, cohérent avec la clé age.

---

## 5. Le control-plane : op-log authentifié par auteur (op-DAG)

### 5.1 Structure d'une opération

```text
ControlOp {
  op:        AddMember{pk, identity, role} | RemoveMember{pk} | ChangeRole{pk, role}
             | RotateDataKey{new_team_vk}    // remplace KeyChainEntry::rotation
  parents:   [hash(parent_op), …]            // contexte causal (hash-link → DAG)
  author:    <member signing-identity pubkey>
  signature: Ed25519(author_identity_sk, H(op || parents || author))
}
```

- **Hash-linké** : `parents` référence les ops précédentes par hash → un DAG (comme
  Loro/Automerge côté data, mais ici **chaque op est signée individuellement**). Pattern
  _blocklace_ / _BFT-CRDT_ (Kleppmann PaPoC'22 — cf. recherche de la revue).
- **Genesis** : op racine `AddMember{founder}` auto-référente (parents vides), signée par le
  founder. C'est l'**ancre TOFU** (on pin `hash(genesis)` + identité du founder, pas une clé
  d'équipe avançante).

### 5.2 Politique d'autorisation

L'état courant (member-set, rôles, clé de données courante) = **fold déterministe** du DAG.
Une op est **valide** ssi :

1. sa signature vérifie contre `author` ;
2. toutes ses `parents` sont connues (sinon : bufferiser + demander) ;
3. dans l'**état calculé à partir de ses parents**, `author` est **Admin** ;
4. l'op est bien formée (ex. `RemoveMember` ne vide pas le dernier admin — déjà
   `guard_last_admin`).

**C'est (3) qui ferme #4** : la `RotateDataKey` forgée par l'admin retiré est signée par
**sa** clé d'identité ; un pair qui a déjà appliqué le `RemoveMember(attacker)` ne le voit
plus admin → **rejet immédiat** (C2). Un pair éclipsé l'accepte transitoirement (il a encore
l'attaquant comme admin dans son fold) → réparé en §7 (C1).

### 5.3 Anti-rollback & résolution de fork (déterministe)

- Le pair **n'oublie jamais** une op appliquée (set de hashes connus). Pas d'« avancement
  d'ancre » destructif : l'autorité est le **fold du DAG**, ré-évaluable.
- Deux ops sœurs en conflit (même cause, effets incompatibles : deux `RotateDataKey`, ou un
  `RemoveMember(X)` vs une op signée par `X`) sont résolues par le **fold déterministe et
  symétrique** de `control/fold.rs` avec **remove-wins**. Les deux pairs calculent le même
  gagnant → pas d'oscillation. Le **retrait domine** (C3) : une op signée par un membre
  retiré sur la branche sœur est invalidée.
- **Départage des retraits en conflit** (`remove_wins_next_strike`) : les retraits sont
  **settlés un à un**, dans l'ordre `(séniorité de l'auteur, identité de l'auteur, hash)`.
  - La **séniorité** ([`seniority_ranks`], rang du fondateur = 1, +1 par profondeur
    d'admission, épinglée à la **première** admission — règle Keyhive earliest-add, schéma de
    rang Kleppmann PaPoC'25) prime. Elle n'est **pas grindable** : un attaquant ne peut pas
    abaisser sa propre profondeur d'admission.
  - À **séniorité égale** (deux admins admis par le même sponsor), le départage tombe sur
    l'**identité de signature de l'auteur** — une valeur **fixée au join, avant tout
    conflit** — et **non l'op id** (grindable au moment du conflit : le tombstone remet même
    au retiré le hash du retrait légitime à grinder). Résidu documenté : un attaquant peut
    grinder son **identité au join** (pré-engagement, borné et beaucoup plus coûteux) ; c'est
    le résidu inhérent à tout départage déterministe sans coordination.
  - Un retrait settlé effectif est **immunisé** : un retrait plus junior ne peut pas le
    frapper en retour. C'est ce qui rend cohérent un **cycle frustré** de retraits mutuels
    (F retire B, B retire X, X retire F — cycle impair, sans point fixe booléen) : la
    séniorité le brise, l'immunité garantit qu'un op frappé `RemovedAuthor` a bien son auteur
    retiré dans l'état final (plus de « faux RemovedAuthor » d'un membre présent).
- `rotation_generation` (compteur CRDT, `crdt.rs:43-47`) **reste** le pivot du modèle de
  credential-rotation et s'incrémente sur chaque `RemoveMember` — **aucun changement** côté
  `credential-rotation.md` (générations, exposition dérivée, tâches de fond).

---

## 6. Format d'enveloppe (avant → après)

**Aujourd'hui** (`TeamBlobInner`, `envelope.rs:52-70`) : `signature, version,
team_verifying_key, key_chain, raw_payload (Loro), admin_envelope`.

**Après** :

- **Supprimé** : `key_chain` (remplacé par les ops `RotateDataKey` du control-log).
- **Ajouté** : `control_log` — la liste des `ControlOp` (ou un snapshot authentifié de
  l'op-DAG), **jamais compactée** (≠ le payload data shallow-compacté). Bornée par le nombre
  d'opérations de membership (faible : pas une op par mutation de données).
- `raw_payload` (Loro data) : **inchangé**, mais signé par la **clé de données courante**
  établie par le dernier `RotateDataKey` du log (au lieu d'une clé auto-certifiée).
- `admin_envelope` : **conservé** — il livre la clé de **données** (qui signe le payload) aux
  admins courants. Mais cette clé n'est plus la racine de confiance ; sa légitimité vient du
  `RotateDataKey` signé par un admin individuel.
- Le **jeu de destinataires age** (outer) = membres courants **dérivés du fold du log**
  (au lieu de la member-list intra-payload).

> **Décision D2.** Le `control_log` voyage-t-il **dans** le même blob (un champ de plus,
> simple) ou comme **frame de gossip séparée** (le data-plane se compacte indépendamment) ?
> Recommandé : **même blob** au début (KISS, atomicité de l'autorité+données), séparation
> possible plus tard si la taille du log le justifie.

> **Décision D3.** `version: u64` : la **garder** comme hint anti-replay pré-déchiffrement
> (déjà ce rôle, `protocol.rs`) — l'autorité réelle est le DAG. Pas de `u64::MAX` exploitable
> car il ne gate plus l'acceptation.

---

## 7. Récupération sur reconnexion (le cœur du gain)

Scénario de l'attaque, déroulé avec le nouveau modèle :

1. `base` : log `[genesis(A1,A2 admins), … , addMember(victim)]`. Victim pin
   `hash(genesis)` + identité de A1 (founder), va hors-ligne.
2. **Rotation légitime** (A2 retire A1) : A2 émet `RemoveMember(A1)` + `RotateDataKey(vk_new)`,
   **signées par l'identité de A2**, parents = head courant.
3. **Attaque** : A1 (retiré, a son identité) émet `RotateDataKey(evil_vk)` +
   `AddMember(A1, admin)` **signées par l'identité de A1**, parents = head **pré-retrait**.
4. Victim hors-ligne reçoit **seulement** la branche de A1 → l'accepte transitoirement (dans
   son fold, A1 est encore admin). **Fenêtre d'eclipse — inévitable.**
5. Victim **se reconnecte** et reçoit la branche de A2. Il a maintenant **deux branches
   sœurs** depuis le même parent. Fold + résolution déterministe (§5.3) : la branche qui
   **retire A1** a `rotation_generation` supérieure et applique remove-wins → **gagne**. Les
   ops signées par A1 **après son retrait causal** sont **invalidées**. Victim re-converge
   sur `vk_new`, A1 n'est plus admin. **Capture résorbée (C1).**

Aucun pair n'avance plus une ancre de façon irréversible : l'autorité est recalculée à chaque
réception. C'est la différence structurelle avec la key-chain + ancre avançante actuelle.

---

## 8. Ce que ça résout — et ce que ça ne résout pas

**Résolu**

- **#4 eclipse** → C1/C2/C3 (capture permanente → transitoire auto-réparable).
- **#8 double rotation concurrente** (`listener.rs:387-388`) : deux `RotateDataKey`
  concurrentes sont deux ops sœurs résolues déterministiquement → **mergent** au lieu de
  partitionner la chaîne.
- **Attribution / audit** (C4) : chaque op porte son `author`.
- **Perte de tombstone sous shallow-root** : les `RemoveMember` vivent dans le log **non
  compacté**, plus dans le payload data shallow-droppé → la cause structurelle disparaît.

**Non résolu (hors périmètre, à documenter)**

- **Eclipse transitoire** : inéliminable (§2). On borne le dégât, pas la fenêtre.
- **#6 redelivery de tombstone** à un membre jamais reconnecté : reste un problème de
  _delivery_ store-and-forward (orthogonal ; MLS lui-même le présuppose).
- **Confidentialité « membre = tous les secrets »** (#8 de la revue) : **autre axe**
  (least-privilege / data-keys per-resource) — pas traité ici.
- **FS/PCS au niveau données** : inhérent au coffre partagé (cf. revue) — non visé.
- **Clé d'identité de fondateur fuitée = irrévocable en ligne** (revue P2.4 #8). Le
  fondateur est rang 1, strictement plus senior que tout survivant ; combiné au départage
  séniorité-d'abord (§5.3), un fondateur voyou/compromis qui reste **en ligne** défait
  indéfiniment toute tentative d'éviction par un contre-retrait concurrent forgé (son retrait
  est traité en premier et frappe le retrait du challenger). C'est l'instance maximale du
  résidu « un admin senior à tout survivant peut contester son propre retrait », inhérent à
  tout départage déterministe sans coordination/quorum (rejeté par le design). **Récupération
  hors-bande uniquement** : re-fondation de l'équipe. À traiter opérationnellement (guidance),
  pas en code.
- **Porte d'éviction & soft-eviction** (revue P2.4 #1). L'éviction est décidée sur le fold
  `SelfAbsent` **avant** le gate `fork_authority` : un admin retiré, détenant encore
  l'ancienne clé de données, peut forger un tombstone qui évince un pair **éclipsé** (le
  victime ne peut pas le distinguer d'un vrai retrait — §2). Une **suppression dure**
  immédiate rendait cette forgerie **permanente** (blob jeté + désabonnement du topic → la
  branche légitime du survivant, qui frappe le retrait forgé par remove-wins, ne pouvait plus
  jamais l'atteindre). **Correctif appliqué** : `handle_eviction` fait désormais une
  **soft-eviction** — marque `teams.evicted_at`, **conserve** le blob (qui nous liste encore,
  on n'a jamais adopté le tombstone) **et l'abonnement gossip**, cache l'équipe de la liste
  UI. La réception ultérieure de la branche légitime (`persist_and_emit`) **efface la marque**
  (récupération, C1). Une éviction réelle jamais récupérée est **purgée** après la fenêtre de
  grâce (`EVICTION_GRACE_DAYS`, balayage au démarrage + à chaque éviction). Convertit la
  partition **permanente** en partition **transitoire**. Résidu : un membre jamais reconnecté
  pendant la fenêtre reste évincé (= #6 redelivery, différé).

---

## 9. Interaction avec l'existant

- **Loro data-plane** : inchangé (snapshot, merge, shallow-compaction). Le control-log est
  **à côté**, non compacté.
- **`credential-rotation.md`** : **zéro changement** — `rotation_generation` reste le pivot,
  incrémenté sur `RemoveMember` ; exposition dérivée, tâches de fond, ancres de purge :
  intactes.
- **`admin_envelope`** : conservé (livre la clé de données aux admins). Sa clé n'est plus la
  racine de confiance.
- **Invite (`invite.rs`)** : `JoinRequest` porte la clé d'identité de l'invité ;
  `JoinResponse` porte `hash(genesis)` + identité founder + le log courant. **Le SAS (#7)
  doit couvrir l'identité** — fait dans le correctif SAS séparé.
- **`reconcile_locked` / `classify_remote_frame` (`listener.rs`)** : la décision passe du
  couple (key-chain, version) au **fold du control-log** ; l'éviction (`Evicted`) devient
  « mon pk n'est pas dans le member-set du fold » — même invariant fail-closed, source
  d'autorité plus robuste. Ajouter le **garde anti-replay d'éviction** (un vieux retrait ne
  ré-évince pas un membre ré-ajouté : l'op de ré-ajout est causalement postérieure).

---

## 10. Plan de test (RED d'abord)

1. **Reframe `eclipse_4_…`** (`envelope.rs`) : il sur-spécifie (rejet immédiat par un pair
   jamais informé = impossible, §2). Le **scinder** :
   - _(envelope/control-plane, RED)_ une `RotateDataKey` signée par une identité **non-admin
     dans son contexte causal** est **rejetée** (ferme la forgerie côté pair informé, C2).
   - _(listener, RED)_ **récupération** : un pair qui a adopté la branche forgée, après
     réception de la branche légitime (RemoveMember + RotateDataKey), **re-converge** sur la
     branche légitime ; l'admin ré-injecté **disparaît** et la clé de données = `vk_new`
     (C1/C3). C'est le test de régression central de #4.
2. **#8** (RED) : deux `RotateDataKey` concurrentes **mergent** (plus de partition).
3. **Attribution** : chaque op fold-ée expose son `author`.
4. **Anti-replay éviction** : un `RemoveMember` antérieur à un `AddMember` du même pk
   n'évince pas.
5. **Round-trip** : dérivation identité depuis mnémonique (déterministe, multi-device),
   genesis pin, fold = state attendu.
6. Conserver vert tout l'existant (`credential-rotation` rotation_tests, Loro crdt tests).

---

## 11. Migration

App **pas en prod** (CLAUDE.md : « pas de migration/fallback »). → **format de blob frais** :
on supprime `key_chain`, on introduit `control_log` et `TeamMember.signing_identity` sans
code de compat. Les blobs existants de dev sont jetables.

---

## 12. Phasage proposé

1. **P0 — Identité par membre** : dérivation HKDF + champ `TeamMember.signing_identity` +
   pin à l'invite (+ brancher le SAS #7). Tests round-trip. _Aucun changement d'autorité
   encore._
2. **P1 — Control-log en lecture** : structure `ControlOp`, signature, fold déterministe,
   politique d'autorisation, à côté du blob (autorité encore dérivée de l'ancien chemin →
   comparaison/parité en test).
3. **P2 — Bascule d'autorité** : member-set + clé de données + éviction dérivés du fold ;
   suppression de `key_chain` ; reconcile sur le DAG ; résolution de fork (réutilise
   remove-wins). **Un-ignore + reframe `eclipse_4_…`.**
4. **P3 — #8 & attribution** : rotations concurrentes mergent ; exposer l'auteur.

---

## 13. Décisions à trancher (avant P0)

- **D1** Identité dérivée du mnémonique (recommandé) vs keypair indépendante au keychain.
- **D2** `control_log` dans le blob (recommandé) vs frame gossip séparée.
- **D3** Garder `version:u64` comme simple hint anti-replay (recommandé).
- **D4** Périmètre : op-DAG complet (P0→P3, ferme #4+#8+attribution+tombstones) **vs**
  variante minimale « rotation co-signée par une identité d'admin + résolution par génération »
  (ferme #4 seul, plus légère, mais redevient un op-log dégénéré — peu d'économie réelle).
  Recommandé : **op-DAG complet** (le coût marginal du DAG est faible et il dissout tout le
  cluster de résidus).
