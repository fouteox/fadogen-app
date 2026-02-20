# Synchronisation d'équipe P2P — Architecture complète

## Vue d'ensemble

Système de synchronisation de petits blobs d'équipe (quelques Ko, borne haute ~64 Ko) entre membres d'une équipe, sans backend obligatoire. Les données sont chiffrées de bout en bout. Seuls les admins peuvent modifier les données d'équipe. Les membres reçoivent les mises à jour automatiquement.

**Stack technique** : Tauri (multiplateforme), Rust, iroh (réseau P2P), AGE (chiffrement), Ed25519 (signature).

---

## Transport réseau — iroh

iroh est une bibliothèque Rust de réseau P2P basée sur QUIC (UDP). Chaque device possède une identité réseau (clé Ed25519 iroh) et communique via des connexions chiffrées TLS 1.3.

La connexion entre deux devices s'établit automatiquement : connexion directe QUIC/UDP via NAT traversal (STUN + hole-punching), ou fallback par les relays publics de n0 (forwarding de trafic chiffré, transparent pour l'utilisateur).

### Pourquoi iroh

| Critère                   | iroh           | libp2p          | WebRTC                 | WebSocket central |
| ------------------------- | -------------- | --------------- | ---------------------- | ----------------- |
| Simplicité d'intégration  | Excellente     | Complexe        | Moyenne                | Excellente        |
| P2P natif + hole-punching | Oui            | Oui             | Oui (STUN/TURN requis) | Non               |
| Gossip intégré            | Oui (PlumTree) | Oui (gossipsub) | Non                    | N/A               |
| E2E natif                 | Oui (TLS 1.3)  | Partiel         | Oui (DTLS)             | Non               |
| Maturité                  | Jeune          | Très mature     | Standard               | Standard          |

**Risque principal** : projet jeune, petite équipe (n0), API encore instable. Abstraire le transport derrière une interface propre pour pouvoir migrer vers libp2p si nécessaire, sans toucher à la logique métier.

### Écosystème iroh

```
iroh-docs / iroh-willow  → KV distribué     ✗ non retenu (modèle de confiance inadapté, pas d'E2E, lourd)
iroh-blobs               → transfert fichiers ✗ non retenu v1 (overkill pour quelques Ko)
iroh-gossip              → pub/sub PlumTree   ✓ retenu
iroh                     → QUIC, relays       ✓ retenu
```

iroh-docs est rejeté : son modèle de confiance est « quiconque possède la clé de namespace peut écrire » — pas de différenciation admin/membre. Il n'intègre pas d'E2E, et sa dépendance (iroh-blobs + redb + réconciliation) est disproportionnée pour un blob de quelques Ko. Son successeur iroh-willow n'est pas encore publié.

iroh-blobs est inutile pour la v1, mais extension naturelle si l'app évolue vers du partage de fichiers volumineux : le gossip notifie le hash, iroh-blobs transfère les données.

### Gossip — iroh-gossip (PlumTree)

Diffusion par protocole PlumTree (epidemic broadcast) : les nœuds s'organisent en arbre (pas de full mesh N²). Liens eager (propagation immédiate) et lazy (notification par hash, pull si besoin). Auto-réparation si un nœud disparaît. Propagation en O(log N) sauts.

Chaque équipe possède un **TopicId** unique (32 octets). Les membres souscrivent au topic pour recevoir les mises à jour.

**Limite de taille** : iroh-gossip est conçu pour des messages courts. Un blob de ~64 Ko passe sans problème. Au-delà, iroh-blobs serait plus approprié. En pratique, un blob d'équipe avec 200 membres, du padding à 4 Ko, et les métadonnées associées reste bien en dessous de cette limite.

### Connexion directe vs relay

Le relay iroh n'est qu'un tremplin. Les premiers octets transitent par le relay pendant que le hole-punching s'établit (~dizaines de ms). Dès que la connexion directe est établie, tout le trafic bascule dessus. Les adresses directes sont mémorisées pour les connexions suivantes.

Le relay ne sert que pour : le rendezvous initial, le hole-punching qui échoue (~10 % des cas, NAT symétrique strict), et le discovery (connexion WebSocket de fond).

### Résilience réseau

**Coupure courte** : QUIC survit aux micro-coupures grâce aux connection IDs (indépendants de l'IP/port) et aux idle timeouts (30-60s). **Changement de réseau** (WiFi → 4G) : QUIC supporte le connection migration nativement. **Coupure longue** (> 60s) : reconnexion automatique au relay, re-souscription gossip. **Mobile en arrière-plan** : iOS/Android tuent les connexions background. Reconnexion automatique au retour au premier plan. Pas de push natif sans serveur APNs/FCM.

### Visibilité réseau

La connexion au relay est une connexion HTTPS (TLS 443) upgradée en WebSocket — indistinguable d'un onglet avec du temps réel (Slack, WhatsApp Web). Le trafic P2P direct (UDP) a le même profil qu'un appel vidéo. Les keepalives WebSocket (~30s, quelques octets) sont noyés dans le bruit de fond.

**Limitation** : UDP parfois bloqué en entreprise (proxy avec inspection TLS profonde). La connexion échoue — seul un relay accessible en HTTPS permettrait de contourner ce blocage.

---

## Infrastructure — Roadmap en deux phases

Les deux phases sont compatibles. Le pair headless participe au même gossip que les membres humains.

### Phase 1 — Pure P2P, relays publics n0 (v1)

Aucune infrastructure à déployer. L'app utilise les relays publics de n0 pour le hole-punching et le fallback réseau.

**Périmètre** : tout le cœur cryptographique (AGE, Ed25519, rotation de clés, key chain), le gossip (PlumTree), la vérification des blobs, la seed phrase, le multi-device.

**Contrainte principale** : la sync ne fonctionne qu'entre membres en ligne simultanément. Les relays publics de n0 limitent le trafic, sans garantie de disponibilité. Acceptable pour un lancement initial.

### Phase 2 — Pair headless auto-hébergé par l'équipe

Image Docker embarquant un **pair headless** (membre fantôme) et un **relay iroh dédié** à l'équipe.

**Le pair headless** est un nœud iroh headless (sans GUI), abonné au gossip de l'équipe. Il reçoit les blobs via gossip, les stocke sur disque, et les retransmet aux membres qui se reconnectent. Il résout la contrainte majeure de la Phase 1 : sans lui, les membres doivent être en ligne simultanément.

Le pair headless stocke les blobs **à l'aveugle** : il n'a pas de clé AGE, ne peut pas déchiffrer ni vérifier la signature (qui est à l'intérieur de l'enveloppe AGE). Il conserve les **N derniers blobs distincts reçus** (par défaut 5) et les sert tous aux membres qui se reconnectent. C'est le client qui vérifie, déchiffre, et sélectionne le blob valide avec la version la plus haute. Si un attaquant spam le gossip avec du garbage, le pair headless le stockera aussi, mais les clients le rejetteront systématiquement (échec déchiffrement AGE ou signature invalide).

**Le relay intégré** remplace les relays publics de n0 : rendezvous, hole-punching, fallback réseau. Stateless, extrêmement léger (~10-50 Ko RAM par connexion idle, CPU quasi nul). Un VPS 1 vCPU / 2 Go RAM supporte plusieurs milliers d'utilisateurs.

**Ce que l'image Docker contient** : le binaire Rust headless (pas de Tauri), un Endpoint iroh, un relay iroh, une souscription gossip, le stockage des derniers blobs sur disque.

**Ce qu'elle ne contient PAS** : aucune clé AGE, aucune signing key. Zero knowledge.

**Ce que le pair headless ne fait PAS** : il ne participe pas au flux d'invitation. L'ajout d'un nouveau membre nécessite toujours la présence simultanée de l'admin et de l'invité. Le pair headless ne peut ni recevoir un `JoinRequest`, ni confirmer un code, ni modifier le blob.

**Limites** : Docker nécessite un serveur allumé en permanence (VPS recommandé, IP publique nécessaire pour le relay). La fiabilité dépend de chaque équipe.

**Setup** : l'app génère une commande `docker run` prête à copier-coller, exactement comme les runners auto-hébergés GitHub ou GitLab. La commande contient un token d'enregistrement qui inclut le TopicId, l'identité iroh du headless, et l'URL du relay. L'admin copie la commande, l'exécute sur son VPS, et le pair headless rejoint automatiquement le gossip. Aucune configuration manuelle.

**Impact côté app** : configuration du relay de l'équipe. Failover automatique sur les relays publics n0 si le relay dédié est indisponible.

### Comparaison des phases

| Critère                        | Phase 1 | Phase 2                 |
| ------------------------------ | ------- | ----------------------- |
| Coût éditeur                   | 0 €     | 0 €                     |
| Coût utilisateur               | 0 €     | ~5 €/mois (VPS)         |
| Dépendance aux relays n0       | Oui     | Non (failover possible) |
| Sync sans pair en ligne        | Non     | Oui                     |
| Invitation sans admin en ligne | Non     | Non                     |
| Zero knowledge                 | Oui     | Oui                     |

---

## Mécanisme de connexion

### Discovery

Chaque device se connecte à un relay iroh au démarrage. iroh publie le NodeId dans un service de découverte DNS (annuaire NodeId → relay domicile + adresses directes). Pour contacter un pair, on résout son NodeId via le discovery.

### Cycle de vie

**Premier lancement (nouveau membre)** : voir _Invitation d'un membre_. L'admin et l'invité doivent être en ligne simultanément.

**Lancement suivant** : connexion au relay → souscription gossip → tentative de contact des derniers pairs connus → sync automatique ou attente. _(Phase 2 : le pair headless répond.)_

**Mise à jour par un admin** : signe, chiffre, broadcast gossip. _(Phase 2 : le pair headless reçoit et persiste.)_

### Architecture réseau

```
┌─────────────────┐
│  Relay iroh n0  │  • Relays publics n0
│  (Phase 1)      │  • Stateless, trafic E2E opaque
└────────┬────────┘
         │  QUIC chiffré
    ┌────▼────┐          ┌─────────┐
    │ Device A│◄────────►│ Device B│    Connexion directe (UDP)
    │ (admin) │  gossip  │(membre) │    après hole-punching
    └────┬────┘          └────┬────┘
         │                    │                               ─── Phase 1
   ──────┼────────────────────┼──────────────────────────────────────────
         │  gossip            │  gossip                       ─── Phase 2
    ┌────▼────────────────────▼────────────────────────┐
    │  Image Docker (VPS, auto-hébergé)                │
    │                                                  │
    │  ┌────────────────┐  ┌────────────────────────┐  │
    │  │ Relay iroh     │  │ Pair headless          │  │
    │  │ dédié à        │  │ • Stocke N derniers    │  │
    │  │ l'équipe       │  │   blobs chiffrés       │  │
    │  │                │  │ • Même gossip           │  │
    │  │ Remplace les   │  │ • Zero knowledge       │  │
    │  │ relays n0      │  │                        │  │
    │  └────────────────┘  └────────────────────────┘  │
    └──────────────────────────────────────────────────┘
```

### Présence et détection de partition

Il n'y a pas de mécanisme de heartbeat entre membres. Si un membre ne reçoit plus de mises à jour, il ne sait pas si c'est parce qu'il n'y en a pas eu ou parce qu'il est déconnecté du gossip.

L'app expose deux informations complémentaires : le nombre de pairs actuellement connectés au gossip topic (disponible via iroh) et l'ancienneté du dernier blob reçu. Si le nombre de pairs est 0, l'interface affiche "en attente de pairs...". Si des pairs sont connectés mais que le blob date de longtemps, c'est simplement qu'il n'y a pas eu de modification. La combinaison des deux donne une image fiable de l'état de sync sans protocole de présence dédié.

---

## Identité et clés cryptographiques

### Inventaire des clés

| Clé                | Type               | Détenteur                            | Notes                                                                               |
| ------------------ | ------------------ | ------------------------------------ | ----------------------------------------------------------------------------------- |
| Clé iroh           | Ed25519            | Device                               | Identité réseau. Regénérable sans conséquence.                                      |
| Clé AGE            | X25519             | Membre (device + seed)               | Identité cryptographique. 1 par membre, dérivée d'une seed phrase 12 mots (BIP-39). |
| Team signing key   | Ed25519 (privée)   | Admins (via couche AGE interne)      | Tourne à chaque retrait d'admin.                                                    |
| Team verifying key | Ed25519 (publique) | Tous les membres + lien d'invitation | Dernière connue, avec key chain pour rattrapage.                                    |

### Stockage

Clé AGE privée dans le **keychain natif de l'OS** (macOS Keychain, Windows Credential Manager, libsecret). Clé iroh en fichier local ou keychain. Blob déchiffré : sécurité de l'OS (full disk encryption, session verrouillée). Même approche que Signal.

### Seed phrase (backup)

Au premier lancement : génération du seed → dérivation de la clé AGE → affichage de 12 mots → stockage dans le keychain.

Récupération sur un nouveau device : import du fichier de profil exporté (voir _Multi-device et export de profil_) ou, en dernier recours, saisie des 12 mots + nouveaux liens d'invitation pour chaque équipe.

---

## Structure du blob d'équipe

### Double enveloppe

```
┌────────────────────────────────────────────────────────┐
│  Enveloppe AGE externe                                 │
│  Chiffrée pour TOUS les membres (multi-destinataire)   │
│                                                        │
│  ┌────────────────────────────────────────────────┐    │
│  │  signature           [64 octets, Ed25519]      │    │
│  │  version             [u64, incrémentale]       │    │
│  │  team_verifying_key  [32 octets]               │    │
│  │  key_chain           [chaîne de rotation]      │    │
│  │                                                │    │
│  │  payload : {                                   │    │
│  │    name, members[], admins[], settings          │    │
│  │  }                                             │    │
│  │                                                │    │
│  │  ┌────────────────────────────────────────┐    │    │
│  │  │  Enveloppe AGE interne                 │    │    │
│  │  │  Chiffrée UNIQUEMENT pour les admins   │    │    │
│  │  │                                        │    │    │
│  │  │  team_signing_key [32 octets, Ed25519] │    │    │
│  │  └────────────────────────────────────────┘    │    │
│  └────────────────────────────────────────────────┘    │
│                                                        │
│  Padding à paliers de 4 Ko                             │
└────────────────────────────────────────────────────────┘
```

**Couche externe (AGE, multi-destinataire X25519)** : chaque membre est destinataire via sa clé AGE publique. Tous les membres déchiffrent → accès au payload, à la signature, à la verifying key. **Couche interne (AGE)** : seuls les admins déchiffrent → accès à la signing key d'équipe. **Padding** : arrondi à des paliers de 4 Ko pour empêcher l'inférence du nombre de membres par la taille.

### Team signing key

Une **clé de signature unique par équipe** partagée entre tous les admins via la couche AGE interne. N'importe quel admin signe au nom de l'équipe. Les membres vérifient avec une seule clé publique (team verifying key).

---

## Signature et vérification

### Écriture (tout admin)

1. Déchiffre la couche interne → obtient la team signing key.
2. Modifie le payload, incrémente la version.
3. Signe (version + payload sérialisé) avec la team signing key.
4. Re-chiffre la signing key pour les admins courants (couche interne AGE).
5. Chiffre le tout pour tous les membres (couche externe AGE, multi-destinataire).
6. Diffuse via gossip.

### Vérification (tout membre)

1. Déchiffrement couche externe AGE → échec si non-membre.
2. Désérialisation → échec si format invalide.
3. `team_verifying_key` du blob == clé de confiance locale → échec si clé inconnue (sauf rotation, voir key chain).
4. Vérification signature Ed25519 → échec si non signé par la team signing key.
5. `version > version_locale` → échec si version inférieure ou égale (anti-replay).
6. Toutes les étapes passent → adoption du blob.

---

## Rotation de clé (retrait d'admin)

Quand un admin est révoqué (suppression ou rétrogradation en membre), il connaît toujours la signing key en mémoire. Il faut la faire tourner :

1. L'admin qui révoque génère une **nouvelle paire** team signing/verifying key.
2. Il **signe les bytes de la nouvelle verifying key** avec l'**ancienne signing key** → preuve cryptographique de transition légitime (Ed25519).
3. Le blob est signé avec la **nouvelle** signing key.
4. La key chain est étendue avec l'entrée de rotation (nouvelle verifying key + signature de transition).
5. La nouvelle signing key est chiffrée pour les admins restants uniquement (couche AGE interne).
6. Le blob est chiffré pour les membres restants uniquement (couche AGE externe — l'admin révoqué est exclu des destinataires).

**Garde dernier admin** : la rotation est refusée (`LastAdmin`) s'il ne reste plus aucun admin après l'opération. L'équipe doit toujours avoir au moins un admin.

**Sécurité** : seul un admin possédant l'ancienne signing key peut produire la signature de transition. Un membre non-admin ne peut pas forger une rotation — sa signature sera invalide par rapport à la verifying key précédente dans la chaîne.

### Key chain (rattrapage pour membres offline)

Si un membre était offline pendant une ou plusieurs rotations, il ne connaît que son ancienne verifying key (sa `trusted_verifying_key` en DB). Le blob contient une chaîne de rotation avec des **signatures Ed25519 cryptographiques** :

```
key_chain: [
  { verifying_key: <originale>,        signature: null },
  { verifying_key: <après rotation 1>, signature: Ed25519(vk1_bytes, sk0) },
  { verifying_key: <après rotation 2>, signature: Ed25519(vk2_bytes, sk1) },
]
```

Chaque entrée de rotation contient la signature Ed25519 des bytes de sa verifying key, faite par la signing key de l'entrée précédente. C'est une preuve cryptographique que la transition a été autorisée par le détenteur de la clé précédente.

**Vérification** : le membre cherche sa `trusted_verifying_key` dans la chaîne (elle peut être à n'importe quelle position — pas uniquement le root). À partir de cette position, il vérifie chaque transition Ed25519 jusqu'au dernier élément. Si la chaîne est valide et que le dernier élément correspond à la `team_verifying_key` du blob, il accepte et met à jour sa `trusted_verifying_key` en DB.

**Exemple** : chaîne [A, B, C, D, E], membre trust B → vérifie B→C, C→D, D→E, E == current_key ✓

Le membre offline déchiffre le blob normalement : sa clé AGE publique est toujours dans les destinataires (tant qu'il n'a pas été retiré). C'est uniquement la verifying key qui a changé — la key chain lui permet de valider cette transition sans intervention humaine.

Élagage : une fois tous les membres synchronisés, les anciennes entrées sont supprimables (~96 octets chacune, négligeable même après 100 rotations).

---

## Résolution de conflits

Avec admin-only writes, les vrais conflits sont rares. Mais deux admins peuvent écrire simultanément (même version source → deux version N+1 concurrentes, toutes deux valides).

**Tiebreaker déterministe** : à version égale, le blob avec le hash SHA-256 le plus élevé gagne. Tous les membres appliquent la même règle → convergence garantie. L'admin « perdant » est notifié et peut refaire sa modification.

**Anti-boucle** : l'admin perdant ajoute un jitter aléatoire (200-500 ms) avant de republier, pour éviter que deux admins entrent en boucle de conflits symétriques. Cas de figure quasi impossible avec des petites équipes, mais la protection est triviale.

**Multi-device** : un admin avec deux devices peut entrer en conflit contre lui-même (les deux devices signent indépendamment). Le tiebreaker résout le cas normalement. L'UX doit traiter ce scénario sans message d'erreur alarmant.

---

## Flux principaux

### Création d'équipe

1. L'admin crée l'équipe localement.
2. Génère un TopicId aléatoire (32 octets via CSPRNG `OsRng` — unicité statistiquement garantie, même raisonnement que les adresses Bitcoin ou les identifiants de groupe Signal).
3. Génère la paire team signing/verifying key.
4. Chiffre le blob (AGE pour lui-même comme seul membre et admin).
5. Souscrit au topic gossip.

### Invitation d'un membre

L'admin et l'invité doivent être en ligne simultanément. Le lien ne contient aucun secret — la sécurité repose sur un code de vérification qui authentifie l'échange et empêche un attaquant ayant intercepté le lien de se faire passer pour l'invité.

En Phase 2, le pair headless résout la contrainte de sync pour les membres existants, mais ne change pas le flux d'invitation : l'admin doit toujours être en ligne pour confirmer le code.

**Côté admin** :

1. Génère un `invite_id` aléatoire (16 octets).
2. Encode le lien d'invitation (métadonnées de connexion uniquement, pas de secret).
3. Envoie le lien à l'invité (iMessage, Signal, Slack, QR code en personne…).
4. Reste en ligne en attendant le `JoinRequest`.

**Côté invité** :

1. Parse le lien → extrait `TopicId`, `team_verifying_key`, `invite_id`, NodeId de l'admin.
2. Se connecte via iroh à l'admin (directement ou via relay).
3. Génère (ou a déjà) sa clé AGE personnelle.
4. Envoie un `JoinRequest` via connexion iroh directe (point-à-point, pas gossip) contenant : sa clé AGE publique, l'`invite_id`, et un `display_name`.
5. L'app affiche un code de vérification à 4 chiffres : `SHA-256(AGE_pubkey_invité || invite_id)` tronqué à 4 chiffres. L'invité communique ce code à l'admin (de vive voix, par téléphone, par message).

**Routage du JoinRequest** : le lien contient uniquement le NodeId de l'admin invitant. L'invité établit une connexion iroh directe vers cet admin pour envoyer le `JoinRequest`. Si l'admin n'est pas joignable directement, la connexion passe par le relay.

**Côté admin (confirmation)** :

1. L'app reçoit le `JoinRequest`, affiche : « Alice veut rejoindre. Demandez-lui son code. »
2. L'admin saisit le code communiqué par l'invité.
3. L'app vérifie le code (recalculé localement). Code incorrect → `JoinRequest` rejeté. Un attaquant ayant intercepté le lien aurait une clé AGE différente et donc un code différent.
4. **Pas de second essai** : après un code incorrect, l'invitation est invalidée. L'admin doit en générer une nouvelle. Cela empêche un attaquant qui contrôle le canal de bloquer l'invité légitime et d'itérer sur des clés AGE jusqu'à trouver le bon code (10 000 combinaisons).
5. Code correct → ajoute la clé AGE de l'invité aux destinataires de la couche externe, ajoute l'invité dans `members[]`.
6. Incrémente la version, signe, chiffre, broadcast via gossip.
7. L'invité reçoit le blob → déchiffre avec sa clé AGE → membre permanent.

**Protocole** :

```
Admin                                    Invité
  │                                        │
  │  1. Génère lien (pas de secret):       │
  │     TopicId, team_verifying_key,       │
  │     invite_id, NodeId de l'admin       │
  │                                        │
  │  ──── lien (iMessage, Signal…) ────►   │
  │                                        │
  │  ┄┄ les deux doivent être online ┄┄   │
  │                                        │  2. Parse le lien
  │                                        │  3. Se connecte à l'admin via iroh
  │                                        │  4. Génère sa clé AGE
  │                                        │  5. Envoie JoinRequest
  │                                        │     (iroh direct → admin)
  │                                        │  6. Affiche code: "7 2 4 1"
  │                                        │
  │  7. Reçoit JoinRequest                │
  │  8. Affiche: "Alice veut rejoindre.    │
  │      Demandez-lui son code."           │
  │  9. Admin saisit le code               │
  │  10. Code vérifié ✓                    │
  │      (si incorrect → invitation       │
  │       invalidée, pas de second essai)  │
  │  11. Ajoute AGE pubkey aux membres     │
  │  12. Signe, chiffre, broadcast         │
  │                                        │
  │  ──── blob (gossip) ────►              │
  │                                        │
  │                                        │  13. Déchiffre avec sa clé AGE
  │                                        │  ✓ Membre permanent
```

### Sécurité du lien d'invitation

Le lien ne contient aucun secret. Un attaquant qui intercepte le lien peut tenter un `JoinRequest`, mais il produira un code de vérification différent (dérivé de sa propre clé AGE). L'admin rejettera le code incorrect et l'invitation sera invalidée.

**Révocation** : l'admin ignore le `JoinRequest` ou ne confirme pas le code.

### Format du lien d'invitation

```
teamapp://join/<base64url(CBOR({
  v: 1,
  t: <32 bytes TopicId>,
  k: <32 bytes team_verifying_key>,
  i: <16 bytes invite_id>,
  n: <NodeId admin invitant>,
}))>
```

~120-150 octets CBOR, ~200 caractères base64url. Compatible QR code et deep link.

### Mise à jour du blob

1. Un admin modifie les données, incrémente la version, signe, chiffre.
2. Broadcast via gossip. _(Phase 2 : le pair headless reçoit et persiste.)_
3. Les membres offline rattrapent à leur retour (dès qu'un pair avec le blob à jour est en ligne).

### Retrait d'un membre

1. L'admin re-chiffre le blob pour les membres restants uniquement (la clé AGE publique du membre retiré est supprimée des destinataires de la couche externe).
2. Signe, incrémente la version, diffuse.
3. Le membre révoqué ne peut plus déchiffrer les futurs blobs.
4. Il conserve en local le dernier blob qu'il avait déchiffré (comportement identique à Signal ou Slack).

### Retrait d'un admin

Comme le retrait d'un membre, plus la rotation automatique de la team signing key (voir section Rotation). L'admin révoqué est exclu des deux couches AGE (externe + interne). Il ne peut plus déchiffrer les futurs blobs ni signer avec la nouvelle clé. De même, la rétrogradation d'un admin en membre déclenche une rotation (il perd l'accès à la couche interne contenant la signing key).

### Migration de TopicId

Si le TopicId est leaké (par un ancien membre malveillant qui spam le gossip), il faut migrer :

1. Un admin génère un nouveau TopicId.
2. L'ancien blob est re-signé avec un champ `migrated_to: <nouveau TopicId>`.
3. Broadcast sur l'ancien topic. Les membres en ligne basculent sur le nouveau topic.
4. Les membres offline voient la directive à leur retour (servie par un pair ou le pair headless).
5. L'ancien topic est abandonné après un délai raisonnable (ex. 30 jours).

**Risque** : un membre offline très longtemps pourrait revenir après l'abandon de l'ancien topic. Mitigation : les membres migrés conservent le nouveau TopicId localement. Si un pair détecte un membre sur l'ancien topic (via discovery), il le notifie directement. En dernier recours, l'admin envoie un nouveau lien d'invitation.

---

## Modèle de sécurité

### Matrice des attaques

| Attaque                                 | Défense                                                     | Résultat                                    |
| --------------------------------------- | ----------------------------------------------------------- | ------------------------------------------- |
| Inconnu injecte du garbage via gossip   | Échec déchiffrement AGE                                     | Blob rejeté                                 |
| Inconnu chiffre un faux blob AGE        | Signature Ed25519 invalide                                  | Blob rejeté                                 |
| Membre non-admin forge un blob          | Pas d'accès à la signing key (couche interne)               | Rejeté                                      |
| Membre non-admin forge une rotation     | Signature Ed25519 invalide (n'a pas l'ancienne signing key) | Rejeté                                      |
| Ancien admin signe avec l'ancienne clé  | Clé tournée, verifying key ne correspond plus               | Rejeté                                      |
| Retrait/rétrogradation du dernier admin | Garde `LastAdmin` empêche l'opération                       | Refusé                                      |
| Replay d'un ancien blob légitime        | Version ≤ version locale                                    | Rejeté                                      |
| Deux admins écrivent simultanément      | Tiebreaker hash + jitter                                    | Convergence                                 |
| Membre offline pendant rotation         | Key chain dans le blob                                      | Rattrapage                                  |
| Interception du lien d'invitation       | Code de vérification dérivé de la clé AGE de l'invité       | Rejeté (le lien seul est inutile)           |
| Spam gossip ciblant le pair headless    | Le headless stocke aveuglément, les clients vérifient       | Bande passante gaspillée, aucune corruption |

### Propriétés garanties

- **Zero knowledge** : relays et pair headless ne peuvent pas lire le contenu.
- **Contrôle d'accès cryptographique** : l'appartenance est déterminée par la présence de la clé AGE publique dans les destinataires.
- **Invitation sécurisée** : aucun secret dans le lien, code de vérification, invitation invalidée après erreur.
- **Clés privées jamais transmises** : restent sur le device ou recalculées depuis la seed phrase.
- **Intégrité garantie** : tout blob non signé par la team signing key est ignoré.

### Risques résiduels acceptés

- **Admin compromis** : peut signer des blobs malveillants. Le modèle de confiance repose sur les admins.
- **Perte de tous les admins** : la team signing key est perdue. L'équipe est gelée. Aucune récupération possible. Mitigation : export de profil régulier + minimum deux admins.
- **Données locales en clair** : sécurité locale déléguée à l'OS (chiffrement disque, session verrouillée).
- **Membre révoqué conserve l'historique** : les données pré-révocation restent accessibles localement.
- **TopicId leaké** : spam gossip possible après révocation. Mitigation : migration de TopicId.
- **Pérennité d'iroh** : si n0 disparaît, les relays publics deviennent indisponibles (Phase 1 uniquement — en Phase 2, chaque équipe possède son relay). Mitigation : abstraction du transport.

---

## Recommandations UX

- **Minimum deux admins par équipe** : à promouvoir dans l'interface.
- **Invitation** : l'admin génère un lien, reste en ligne. L'invité clique, communique son code. Les deux doivent être en ligne simultanément, y compris en Phase 2.
- **État de sync** : afficher le nombre de pairs connectés et l'ancienneté du dernier blob. "En attente de pairs..." si 0 pairs. Pas de bouton "reconnecter".
- **Limitation de sync (Phase 1)** : documenter que la sync nécessite des pairs en ligne simultanément. Le pair headless (Phase 2) résout ce problème.
- **Perte de device** : documenter que sans le fichier d'export, la seed phrase seule ne suffit pas à retrouver ses équipes (nouveaux liens d'invitation nécessaires). Encourager l'export régulier du profil.

---

## Multi-device et export de profil

### Export de profil

L'app permet d'exporter le profil complet de l'utilisateur dans un fichier chiffré avec sa clé AGE publique. Ce fichier est le mécanisme pour configurer un nouveau device ou sauvegarder son compte.

**Contenu du profil exporté** : les blobs chiffrés de chaque équipe (tels qu'en cache local), pour chaque équipe les métadonnées de reconnexion (TopicId, team verifying key, URL relay si Phase 2), et les NodeIds des autres devices de l'utilisateur.

**Chiffrement** : le fichier est chiffré avec la clé AGE publique de l'utilisateur. Il est inutile sans la seed phrase.

**Import sur un nouveau device** : l'utilisateur entre ses 12 mots → dérivation de la clé AGE privée → déchiffrement du profil → souscription aux topics gossip des équipes + au topic personnel (voir ci-dessous) → opérationnel immédiatement avec les données en cache. Les mises à jour survenues entre l'export et l'import arriveront via gossip dès qu'un pair est en ligne.

Ce mécanisme résout le problème du membre seul dans sa team : sans export, un nouveau device avec la seed phrase seule ne pourrait pas retrouver les TopicIds de ses équipes. Avec l'export, toutes les données sont dans le fichier.

### Synchronisation des équipes entre devices — Topic personnel

L'export de profil donne l'état initial au nouveau device, mais ne résout pas la suite : si le device A rejoint une nouvelle équipe après l'export, le device B ne l'apprend pas.

**Solution** : un topic gossip personnel dérivé de la seed, dédié à la synchronisation de la liste des équipes entre les devices d'un même utilisateur.

**TopicId personnel** : `SHA-256("teamapp:sync:" || seed)`. Calculable par n'importe quel device qui possède la seed, sans échange de secret supplémentaire.

**Contenu** : un blob personnel chiffré avec la clé AGE publique de l'utilisateur, contenant la liste des équipes (TopicId, team verifying key, URL relay) et les NodeIds des devices connus.

**Bootstrap** : pour rejoindre un topic gossip, il faut connaître au moins un pair déjà abonné. Le profil exporté contient les NodeIds des autres devices — le nouveau device les utilise comme bootstrap peers pour le topic personnel. Même flux pour le 2e, 3e, ou Ne device.

**Flux** :

1. Le device A rejoint une nouvelle équipe.
2. A met à jour son blob personnel (ajout du TopicId + verifying key + URL relay).
3. A broadcast sur le topic personnel.
4. Le device B reçoit la mise à jour, souscrit au nouveau topic d'équipe, reçoit le blob via gossip.

**Contrainte de simultanéité** : les deux devices doivent être en ligne en même temps pour que le topic personnel se synchronise. C'est un cas courant (téléphone + laptop pendant les heures de travail), et la sync d'un nouveau TopicId n'est pas urgente à la seconde.

**Sécurité** : si la seed fuite, un attaquant peut calculer le TopicId personnel. Mais si la seed fuite, il possède aussi la clé AGE et peut tout déchiffrer de toute façon. Le topic personnel n'aggrave pas la surface d'attaque.

### Multi-device

Après import du profil, les devices partagent la même clé AGE mais possèdent chacun leur propre clé iroh (nœuds distincts sur le gossip). Les deux déchiffrent les blobs normalement. Le topic personnel maintient la liste des équipes synchronisée.

Avec admin-only writes, deux devices d'un même admin peuvent produire des blobs concurrents. Le tiebreaker résout le conflit normalement. L'UX doit traiter ce cas sans message d'erreur alarmant (ex. "Vos modifications depuis un autre device ont été synchronisées").

À réévaluer si des fonctionnalités d'écriture par les membres sont ajoutées ultérieurement.

### Dernier recours : seed phrase seule

Si l'utilisateur n'a pas de fichier d'export (device perdu sans backup), la seed phrase permet de recalculer la clé AGE et le TopicId personnel, mais sans NodeId de bootstrap, le topic personnel est injoignable. L'utilisateur doit recevoir un nouveau lien d'invitation pour chaque équipe. Les pairs le reconnaissent par sa clé AGE publique inchangée — pas besoin de le retirer et ré-ajouter.

---

## Coûts

| Composant             | Phase 1                 | Phase 2                          |
| --------------------- | ----------------------- | -------------------------------- |
| Relay iroh            | 0 € (relays publics n0) | 0 € (image Docker)               |
| Pair headless         | —                       | 0 € (image Docker)               |
| VPS                   | —                       | ~5 €/mois (hébergé par l'équipe) |
| **Total éditeur**     | **0 €**                 | **0 €**                          |
| **Total utilisateur** | **0 €**                 | **~5 €/mois (optionnel)**        |

---

## Debugging et observabilité

Le P2P est notoirement difficile à debugger. Intégrer dès le départ : télémétrie et logging détaillé (état de connexion, type direct vs relay, latence, version du blob, nombre de pairs), exploitation des événements structurés iroh (tracing), et un mode "diagnostic" dans les settings (état réseau, pairs connus, type de connexion à chaque pair).

---

## Dépendances Rust

| Crate                              | Usage                                                       |
| ---------------------------------- | ----------------------------------------------------------- |
| `iroh`                             | Transport P2P QUIC, endpoint, relays                        |
| `iroh-gossip`                      | Diffusion par gossip (PlumTree)                             |
| `age`                              | Chiffrement multi-destinataire (X25519 + ChaCha20-Poly1305) |
| `ed25519-dalek`                    | Signature de la team signing key                            |
| `tokio`                            | Runtime async                                               |
| `serde` / `serde_json` / `bincode` | Sérialisation du blob                                       |

---

## Évolutions futures possibles

| Besoin                              | Solution                                                       |
| ----------------------------------- | -------------------------------------------------------------- |
| Partage de fichiers volumineux      | `iroh-blobs` : gossip notifie le hash, blobs transfère         |
| Notifications mobile (background)   | Serveur de push (APNs/FCM)                                     |
| Édition collaborative multi-auteurs | CRDTs (Automerge/Loro) + iroh comme transport                  |
| Sync sophistiquée                   | Surveiller `iroh-willow` (protocole Willow, pas encore publié) |
| Migration hors iroh                 | L'abstraction du transport permet de swapper vers libp2p       |
