# Provisioning serveur : invariants et pièges

Le code porte le quoi ; ce fichier porte ce qu'aucune config ne confesse.

## Invariants

- **Trois identités par serveur, jamais confondues** : creds **initiaux** (première connexion uniquement, effacés à `mark_provisioned`), **`deploy`** (exécution des conteneurs : aucun groupe privilégié, pas de sudo, seulement Podman rootless + systemd user via linger), **`admin`** (clé app dédiée, NOPASSWD sudo, jamais root ; sert au re-provisioning et à fermer le 22 derrière un tunnel). Le privilège vit exclusivement chez `admin`. Critère « provisionné » = `managed_username.is_some()`.
- **Ordre anti-lockout** : valider la reconnexion en `deploy` et `admin` par leurs clés **avant** le durcissement ; avec tunnel, vérifier `connect_via` en `admin` **avant** la fermeture du 22. Le durcissement coupe root SSH et le password auth : après lui, seules ces clés passent.
- **App → serveur tunnelé = toujours `connect_via` + cloudflared bundlé**, jamais TCP direct une fois le 22 fermé.
- **Re-provisioning** : reconnexion en `admin`, playbooks idempotents ; le second passage doit être sans `changed` sur `podman`, `firewall` et le connecteur (zéro coupure). Un hôte portant l'ancienne stack Docker/Swarm ou un cloudflared hôte est refusé par le preflight : recréer le serveur, pas de migration.
- **Re-auditer les extra-vars à chaque nouveau flux** : distinguer les vars gardées par `{% if %}` des vars non gardées avant d'en fournir ou d'en retirer.

## Pièges

1. **uv ≠ Python des modules.** `uv tool install ansible-core` fournit le Python du controller ; les modules exigent un Python sur la cible même en `-c local` (python3 + python3-apt pour le module `apt`), que `bootstrap.rs` installe.
2. **`ansible-core` n'embarque aucune collection** : `requirements.yml` a une section `collections:` et `ensure_roles` fait `ansible-galaxy collection install`.
3. **Fermeture du 22 sûre pendant le run** : la table nftables `spin` accepte `ct state established,related` (la connexion en cours survit) et `iif "lo"` (le retour du connecteur vers le sshd hôte passe par loopback). La fermeture est intégrée à `provision-server.yml`, pas un playbook séparé.
4. **nftables : jamais de flush global, jamais de restart du service pendant un run.** `systemctl restart nftables` rejouerait `/etc/nftables.conf` qui commence par `flush ruleset` sur Debian et détruirait les tables netavark du rootless. Seul le `nft -f` atomique ciblé sur la table `spin` est autorisé à chaud ; FORWARD jamais touché.
5. **`become_user: deploy` exige le paquet `acl`** (Ansible transmet ses fichiers temporaires via `setfacl`), installé par le rôle `podman`.
6. **Quadlet : créer chaque niveau de répertoire avec le bon owner.** `file: state=directory` ne pose l'ownership que sur la feuille : boucler sur `.config`, `.config/containers`, `.config/containers/systemd`.
7. **OrbStack : le SSH par défaut est un proxy** (`localhost:32222`, sa propre clé) qui casse la validation ; installer le sshd propre de la VM et la joindre par son IP (`orb list`). Ne pas ajouter de drop-in `sshd_config.d` activant le password auth : il masquerait le `no` du durcissement.
8. **Clé SSH provider : 4 conventions.** Linode inline la clé brute ; DO/Hetzner/Vultr enregistrent d'abord un id ; DO et Hetzner attendent l'id en entier JSON.
9. **`Box<dyn AgentStream>` casse l'inférence `Send`** (rustc #102211) : garder le type concret par plateforme, aucun `dyn` retenu à travers un `await`, arguments possédés dans les futures des commandes.
10. **VPS frais : l'IP arrive avant `sshd`, cloud-init tient le verrou apt** : retry borné sur la connexion initiale, `cloud-init status --wait`, attente `fuser` du verrou dpkg. `wait_for_connection` est un no-op en `-c local`.
11. **`deb822_repository` exige `python3-debian`**, que le bootstrap n'installe pas ; plus aucun consommateur aujourd'hui, à retenir si un dépôt apt tiers revient.
12. **Secret en extra-var = fuite argv** : extra-vars dans un fichier 0600 référencé par `-e @file`, secrets volumineux via `SecretFile`, sudo via `--become-password-file`. Jamais sur l'argv distant.
13. **`include_dir` embarque `src-tauri/ansible/` à la compilation** : modifier le bundle exige un rebuild Rust.
14. **Supprimer un secret Podman référencé est une bombe à retardement.** `podman secret rm` est accepté pendant que la Unit tourne et le conteneur continue de servir ; le **démarrage suivant** échoue en `status=125`, donc la panne ne se déclare qu'au prochain reboot ou déploiement. La page de manuel qui dit que c'est sûr ne vaut que pour un conteneur `type=mount` déjà créé. Corollaire : créer les secrets **avant** le premier démarrage, il n'existe pas de type de Unit `.secret`.
15. **Rafraîchissement des secrets : la doc Podman l'énonce à l'envers.** `podman restart` rafraîchit `type=env` mais **pas** `type=mount`. Seule la re-création du conteneur rafraîchit les deux, ce que la Unit Quadlet fait par son `podman run --replace --rm`. Ne jamais déboguer une rotation avec `podman restart`.
16. **Authfile de registry : `XDG_RUNTIME_DIR` est un tmpfs.** L'authfile par défaut de Podman rootless disparaît au redémarrage, mesuré ; seul `~/.config/containers/auth.json` survit. Et `[Container]` n'a **pas** de clé `AuthFile=` : passer par une Unit `[Image]` qui la porte, référencée par `Image=<nom>.image`.
17. **`podman secret create --replace` efface les labels** s'ils ne sont pas repassés, et l'opération est un delete-puis-store non atomique.
18. **La protection réelle du magasin de secrets est le mode du home.** Podman crée `secrets/` en `0700` et `secretsdata.json` en `0600`, mais la spec OCI porte les valeurs de `type=env` en `0644`. Le module `user` d'Ansible ne pose pas de mode explicite : affirmer `0700` sur `/home/<user>` au provisioning plutôt que d'hériter du défaut de la distribution, qui vaut `0755` sur bookworm.
19. **Debian 12 n'a pas Quadlet.** Podman 4.3.1 y précède son introduction en 4.4.0, et il n'existe aucun backport. Le plancher serveur est Debian 13.
