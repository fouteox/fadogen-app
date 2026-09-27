# Relevé du quoting shell, 2026-09-27

Relevé demandé par #167, sur `main` à 02a73036. Il dit où une valeur entre dans un texte qu'un
shell relira, d'où vient cette valeur et ce qui la protège aujourd'hui, puis ce que coûterait
chacune des quatre pistes du ticket. Il ne choisit aucune piste : le choix revient au mainteneur.
Aucun fichier de `src-tauri/src` ni de `src/` ne change avec lui.

Le relevé a trouvé trois défauts, chacun ouvert à part : #290, #291 et #292. Ils sont décrits à la
fin, avec les autres sites douteux.

## Méthode

Chaque chiffre sort d'une commande rejouable depuis la racine du dépôt. Le code de test est exclu
par un filtre `awk` qui coupe un fichier au premier `#[cfg(test)]` suivi, après d'éventuels autres
attributs, d'une ligne `mod … {`. Les fichiers `*tests.rs` et `infra/podman/fake.rs`, compilés sous
`#[cfg(test)]` seulement, sont écartés par `find`. Le filtre se pose une fois par session :

```bash
PROD='FNR==1{skip=0;t=0} skip{next} /^#\[cfg\(test\)\]/ {t=1; next} t && /^#\[/ {next} t && /^(pub )?mod [a-z_]+ \{/ {skip=1; next} {t=0}'
```

Le compte de départ, sans filtre, tient à 02a73036 :

```bash
grep -rn shell_quote --include='*.rs' src-tauri/src | wc -l
grep -rln shell_quote --include='*.rs' src-tauri/src | wc -l
```

Sortie : 151 lignes dans 20 fichiers. Le triage du 2026-09-21 en comptait 131 dans 19. Sur ces 151
lignes, 112 sont du code de production, définition comprise, et 39 du code de test :

```bash
find src-tauri/src -name '*.rs' ! -name '*tests.rs' ! -name fake.rs | sort | xargs awk "$PROD"' /shell_quote/ {n++} END{print n}'
```

Les valeurs sont classées selon leur origine, suivie jusqu'à sa source :

- **constante** : écrite dans le code, ou choisie par le code dans une table fermée ;
- **dérivée** : produite par l'app, comme un UUID, un port `u16`, un slug validé, un chemin sous
  le dossier de données ;
- **`.env`** : lue dans le `.env` d'un projet, que le développeur n'a pas toujours écrit lui-même ;
- **saisie** : tapée dans l'UI de Fadogen ;
- **tiers** : réponse d'un autre programme ou d'un autre hôte, sortie d'une commande, blob d'équipe
  écrit par un autre appareil, script téléchargé ;
- **environnement** : variable d'environnement du processus, `$HOME` ou `$XDG_DATA_HOME`.

## Synthèse par contrat

| Contrat                                                   | Sites de production                                                                 | Origines non constantes                | Charge imbriquée dans le littéral shell                   | Défauts |
| --------------------------------------------------------- | ----------------------------------------------------------------------------------- | -------------------------------------- | --------------------------------------------------------- | ------- |
| A. argv joint puis redécoupé par `PodmanPort::ssh`        | 30 appels du domaine, 5 méthodes par défaut du port                                 | `.env`, saisie, tiers, slug dérivé     | aucune dans l'argv                                        | aucun   |
| B. script sur l'entrée standard d'un shell ou d'un client | 3 puits, 4 constructeurs de scripts                                                 | `.env`, tiers, secret généré par l'app | SQL, commandes Redis, fichiers Quadlet en heredoc         | #290    |
| C. commande composée pour SSH vers un serveur, ou Ansible | 37 appels à `SshClient`, 2 scripts déposés par SFTP, 8 tâches Ansible               | saisie validée, tiers, blob d'équipe   | propriété systemd, ligne `authorized_keys`, Jinja en YAML | #292    |
| D. shell local                                            | 4 lancements de shell, dont 2 sur un script téléchargé, 3 fichiers lus par un shell | environnement, tiers                   | aucune                                                    | #291    |

Le détail de chaque groupe suit.

## A. argv joint puis redécoupé par `PodmanPort::ssh`

`PodmanPort::ssh` joint son argv par des espaces, puis un shell le redécoupe : celui de la Machine
par `podman machine ssh`, ou celui de l'hôte par `sh -c` sous Linux. Ses voisins `exec`,
`exec_with_input`, `systemctl_user`, `journalctl_user` et `network_options` passent tous par lui.
La doc de `ssh` et d'`exec` écrit le contrat : l'appelant quote chaque mot qui doit survivre.

```bash
find src-tauri/src/domain/services/mode src-tauri/src/infra/podman -name '*.rs' ! -name fake.rs | sort | xargs awk "$PROD"' /\.(ssh|exec|exec_with_input|systemctl_user|journalctl_user|network_options)\(/ {print FILENAME":"FNR}' | wc -l
```

Sortie : 35, soit 30 appels dans `domain/services/mode` et les 5 méthodes par défaut de
`infra/podman/mod.rs`. Le même motif sur le code de test en trouve 16. Aucun appel au port n'existe hors
de ces deux dossiers.

| Sites                                                                                                             | Valeurs et origine                                                      | Parade actuelle                                                                                                                                                                                                  |
| ----------------------------------------------------------------------------------------------------------------- | ----------------------------------------------------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `units.rs` 419, 537, 555, 572, 846, 941 ; `data_copy.rs` 645, 652, 668 ; `member_wait.rs:53` ; `projects.rs:2278` | noms de services `fadogen-<slug>-…`, slug dérivé                        | slug limité à `[a-z0-9-]` par `slug_from_local_url`, `projects.rs:1284`, revérifié par `assert_shell_safe_slug`, `catalog.rs:545`, et `is_shell_safe_stem`, `projects.rs:1714`, pour un nom relu dans un fichier |
| `units.rs:1002`                                                                                                   | service nommé par l'UI, saisie                                          | liste blanche exacte des services observés, `units.rs:994`                                                                                                                                                       |
| `units.rs` 781 ; `projects.rs:2295`                                                                               | noms de fichiers Quadlet, slug et clé dérivés, ou constantes            | `shell_quote` dans `quadlet_target`, `units.rs:35`                                                                                                                                                               |
| `units.rs` 708, 745, 972, 1140 ; `images.rs` 85, 130 ; `network_online.rs` 49, 70                                 | réseau, répertoire Quadlet, images épinglées                            | constantes                                                                                                                                                                                                       |
| `garage_member.rs:143`                                                                                            | nom de bucket du `.env`, identifiants de clé rendus par `garage`, tiers | `shell_quote` sur chaque argument, `garage_member.rs:138`, testé par un bucket `my app; rm -rf /`                                                                                                                |
| `garage_member.rs:95`                                                                                             | volume dérivé du slug, script constant                                  | `shell_quote` du script ; la configuration TOML passe sur l'entrée standard de `cat`, jamais relue par un shell                                                                                                  |
| `octane.rs:186`                                                                                                   | chemin du projet, saisie                                                | `shell_quote`, `octane.rs:184`                                                                                                                                                                                   |
| `probe.rs:109`                                                                                                    | chemin du projet, saisie ; jeton numérique dérivé                       | `shell_quote` du volume et de la cible ; le jeton passe sur l'entrée standard de `tee`                                                                                                                           |
| `linger.rs:79`                                                                                                    | utilisateur rendu par `id -un`, tiers                                   | `shell_quote`, `linger.rs:40`                                                                                                                                                                                    |
| `data_copy.rs:727` ; `database.rs:313` ; `units.rs:1070`                                                          | nom du conteneur, slug dérivé ; le script est traité au groupe B        | `shell_quote` du conteneur                                                                                                                                                                                       |

Aucune valeur externe n'atteint un argv sans quote. Deux textes du groupe sont faits pour être
collés par un humain dans un shell root, et l'app ne les exécute pas : `sudo loginctl
enable-linger` en `linger.rs:44`, avec l'utilisateur quoté, et la commande de `network_online.rs`
19-29, qui n'interpole qu'un uid `u32`.

## B. script sur l'entrée standard d'un shell ou d'un client

Le script part sur l'entrée standard de `sh -s` ou de `sh` : rien ne le redécoupe en argv, mais le
shell le relit en entier. C'est ici que vivait #166, une charge SQL interpolée dans un littéral
shell.

```bash
find src-tauri/src/domain/services/mode src-tauri/src/infra/podman -name '*.rs' ! -name fake.rs | sort | xargs awk "$PROD"' /\["sh", "-s"\]|ssh\(&\["sh"\], Some/ {print FILENAME":"FNR}'
```

Sortie : `data_copy.rs:729`, `database.rs:313`, `units.rs:1070`. Les quatre constructeurs qui les
nourrissent portent 100 lignes `format!` de production :

```bash
for f in data_copy cache_copy database units; do printf '%s ' $f; awk "$PROD"' /format!/ {n++} END{print n}' src-tauri/src/domain/services/mode/$f.rs; done
```

Sortie : 32, 35, 21 et 12. Le compte de `units.rs` englobe des `format!` qui ne font pas de script.

| Constructeur                                                                 | Valeurs et origine                                                                                                | Parade actuelle                                                                                                                                                             | Charge imbriquée                                                            |
| ---------------------------------------------------------------------------- | ----------------------------------------------------------------------------------------------------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | --------------------------------------------------------------------------- |
| `reconciliation_script`, `database.rs:436`                                   | `DB_DATABASE`, `DB_USERNAME`, `DB_PASSWORD` du `.env` ; mot de passe administrateur généré par l'app ; port `u16` | chaque mot shell par `shell_quote` ; la charge SQL, échappée par `literal` et les fonctions d'identifiant, quotée **entière** en `database.rs:485`                          | SQL, quoté d'un bloc                                                        |
| `engine_script`, `data_copy.rs:525`, par `mysql_script` et `postgres_script` | nom de base et identifiants du `.env` ; passerelle dérivée ; sauvegarde base64                                    | `shell_quote` des mots ; `sql_statement`, `data_copy.rs:875`, quote la charge SQL entière : c'est le correctif de #166 ; base64 validé par `decode_base64` avant le heredoc | SQL, quoté d'un bloc ; base64 en heredoc                                    |
| `cache_script`, `cache_copy.rs:532`                                          | `REDIS_PASSWORD`, `REDIS_USERNAME` ou `REDIS_URL` du `.env` ; préfixes du `.env`                                  | `shell_quote` des mots dans `client`, `cache_copy.rs:269` ; **sauf `replicate`, `cache_copy.rs:480`, qui réinterpole le client quoté dans le littéral d'un `trap` : #290**  | commandes Redis                                                             |
| `deposit_script`, `units.rs:1031`                                            | fichiers Quadlet rendus, qui portent des valeurs du `.env` par `Environment=`                                     | nom de fichier par `shell_quote` ; contenu en heredoc à délimiteur quoté, rallongé tant qu'une ligne le percute, `units.rs:1014-1023`                                       | Quadlet en heredoc, `%` et `$` échappés pour systemd par `quadlet.rs:37-48` |

`garage_member.rs:95` et `probe.rs:109` poussent aussi une entrée standard, mais vers `cat` et
`tee` : aucun shell ne la relit.

## C. commande composée pour SSH vers un serveur, ou pour Ansible

`SshClient::exec`, `exec_streaming` et `SessionChannel::exec_with_stdin` envoient une chaîne que le
shell de login du serveur relit. Le contrat est celui de la doc de `shell_quote` : chaque valeur
interpolée est quotée.

```bash
find src-tauri/src/domain/servers -name '*.rs' ! -name '*tests.rs' | sort | xargs awk "$PROD"' /\.exec(_streaming|_with_stdin)?\(/ {print FILENAME":"FNR}' | wc -l
grep -nE 'checked_exec\(&|[^_]checked\(' src-tauri/src/domain/servers/provisioning/post_provision.rs src-tauri/src/domain/servers/deployment/service.rs
grep -nE 'ssh\.upload\(.*(run\.sh|script_path)' src-tauri/src/domain/servers/provisioning/*.rs
```

Sorties : 37 appels ; 10 lignes pour les enveloppes, dont 2 définitions, soit 8 appels passés par
`checked_exec` et `checked` ; 2 scripts déposés par SFTP puis lancés par `/bin/sh`. `commands/`
n'en contient aucun.

| Sites                                                                                                              | Valeurs et origine                                                                | Parade actuelle                                                                                                        | Charge imbriquée                                                                     |
| ------------------------------------------------------------------------------------------------------------------ | --------------------------------------------------------------------------------- | ---------------------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------ |
| `runner.rs` 59, 76, 84, 123, 127 ; `bootstrap.rs` 63, 82 ; `transfer.rs:22` ; `service.rs` 212, 495, 711, 714, 720 | racine distante constante ; chemins des playbooks compilés dans le binaire ; UUID | `shell_quote` ; les extra-vars JSON et le mot de passe sudo, saisi, passent par SFTP                                   | aucune, le JSON reste hors du shell                                                  |
| `tunnel_rotation.rs` 192, 203, 215, 234 et son script déposé en 227                                                | `$HOME` rendu par le serveur, tiers ; UUID ; jetons Cloudflare, tiers             | `shell_quote` des chemins ; les jetons passent par SFTP puis `"$1"` ; l'UUID de `--unit`, en 235, reste nu, prouvé sûr | aucune                                                                               |
| `post_provision.rs` 106, 151, 156, 166, 186, 207, 268 et `run.sh` en 158                                           | `$HOME` du serveur, tiers ; UUID ; jeton DNS-01 saisi                             | `shell_quote` ; `systemd_word`, `post_provision.rs:302-311` ; le jeton passe par SFTP                                  | propriété systemd `ExecStopPost`, échappée pour systemd puis quotée                  |
| `bootstrap_rotation.rs` 78, 139, 191 ; `key_rotation.rs:206`                                                       | clés publiques générées, ou relues du blob d'équipe, tiers                        | `shell_quote`                                                                                                          | valeur passée à `awk -v`, qui lit les antislashs ; programme awk constant            |
| `deployment/service.rs` 74, 82, 90, 91, 114, 115, 123, 176, 191, 202                                               | identifiant de site validé ; image saisie ; clé de déploiement saisie             | `shell_quote` ; `site_id` limité à `[a-z0-9-]{1,48}` en 155-162 ; clé ré-sérialisée par russh en 167-169               | ligne `authorized_keys` à commande forcée, que sshd fait relire au shell de `deploy` |
| `deployment/secrets/remote.rs` 115, 135, 145                                                                       | chemins UUID ; `boot_id` validé ; entier `u64`                                    | `shell_quote`, sauf l'entier ; les secrets passent en JSON sur l'entrée standard de `python3`                          | aucune                                                                               |

Côté Ansible, les valeurs de Rust arrivent par un fichier JSON d'extra-vars déposé par SFTP. Les
tâches qui les relisent dans un shell :

```bash
grep -rnE '^\s*(ansible\.builtin\.)?shell\s*:' src-tauri/ansible/playbooks src-tauri/ansible/roles | grep -v 'shell: /bin/bash'
grep -rnE '^\s*-\s+/bin/sh' src-tauri/ansible/roles/*/tasks
grep -rn '| *quote' src-tauri/ansible | wc -l
```

Sorties : 7 tâches `shell:`, plus un `/bin/sh -c` en argv dans `roles/cloudflared/tasks/main.yml:121` ;
aucun filtre `| quote` dans tout `src-tauri/ansible`. Cinq de ces tâches n'interpolent aucune
variable. `prepare-ssh.yml:76` et `cloudflared:121` n'interpolent que l'utilisateur constant
`deploy` et un uid numérique. La dernière, `rotate-keys.yml:66`, interpole deux clés publiques du
blob d'équipe entre guillemets doubles, dans un shell root : #292.

`deployment/workflow.rs:14-17` remplit un gabarit YAML de GitHub Actions. Le nom du site et le
dépôt y entrent sans jamais atteindre une ligne `run:`, et `SiteRequest::validate`,
`deployment/mod.rs:39-81`, les valide avant.

## D. shell local

Le shell local est lancé quatre fois en production, et trois fichiers écrits par l'app sont lus par
un shell :

```bash
find src-tauri/src -name '*.rs' ! -name '*tests.rs' ! -name fake.rs | sort | xargs awk "$PROD"' /"-ilc"|"-Command"|"sh", "-c"|(silent_cmd|Command::new)\("(ba|z|fi)?sh"\)/ {print FILENAME":"FNR}'
grep -rnE 'fn (sh|fish)_quote' --include='*.rs' src-tauri/src
```

La première commande rend `pki/linux.rs:106`, `vp/service.rs:452` et `:486`, `shell/login.rs:49`.
Tous les autres lancements de programme passent leurs valeurs en argv, sans shell ; les `-c` de
`git`, `php-fpm` et `garage` y sont des options de configuration. La seconde trouve deux fonctions
de quotage qui ne sont pas `shell_quote` : `sh_quote` et `fish_quote`, `domain/shell/integration.rs`
130 et 136.

| Site                                                          | Valeurs et origine                                                                                                      | Parade actuelle                                           |
| ------------------------------------------------------------- | ----------------------------------------------------------------------------------------------------------------------- | --------------------------------------------------------- |
| `caddy/pki/linux.rs:90` et `:100-102`, `pkexec sh -c` en root | chemin du certificat et du binaire Caddy, sous `app_local_data_dir()`, donc `$HOME` ou `$XDG_DATA_HOME` : environnement | **apostrophes posées à la main, sans échappement : #291** |
| `shell/login.rs:51`, `$SHELL -ilc`                            | `MARKER` et le nom de variable, `ZDOTDIR` ou `PATH` : constantes                                                        | aucune, tout est constant                                 |
| `shell/integration.rs` 152, 165, 178, 201                     | dossier `bin` et script d'environnement sous le dossier de données, environnement                                       | `sh_quote` pour bash, zsh et sh ; `fish_quote` pour fish  |
| `vp/service.rs:447-458`, `bash <fichier>`                     | script entier téléchargé de `viteplus.dev`, tiers ; rien n'y est interpolé                                              | HTTPS seul, sans somme de contrôle                        |
| `vp/service.rs:481-488`, `powershell -Command`                | commande constante qui exécute par `iex` un script téléchargé, tiers                                                    | HTTPS seul                                                |

Hors contrat shell mais relu au passage : `projects/generation/steps/database.rs` 152, 170 et 185
passent du SQL en argument d'un client, sans shell, et `ensure_bare_identifier`,
`database.rs:109`, limite le nom de base à `[a-z0-9_]` avant. Les lignes `Exec=` des Quadlet vont
au découpeur de systemd, pas à un shell, et `quadlet.rs` les quote par `quote_word`.

## Valeurs externes qui entrent dans un texte de shell

Chaque site où une valeur venue d'un `.env`, d'un tiers ou de l'environnement entre dans un texte
de shell, avec sa parade :

| Site                                               | Valeur                                           | Origine       | Parade                                                          |
| -------------------------------------------------- | ------------------------------------------------ | ------------- | --------------------------------------------------------------- |
| `database.rs:436`                                  | `DB_DATABASE`, `DB_USERNAME`, `DB_PASSWORD`      | `.env`        | `shell_quote` des mots, charge SQL quotée entière               |
| `data_copy.rs:525` et suivants                     | `DB_DATABASE`, `DB_USERNAME`, `DB_PASSWORD`      | `.env`        | `shell_quote` des mots, `sql_statement` quote la charge entière |
| `cache_copy.rs:269`, `client`                      | `REDIS_PASSWORD`, `REDIS_USERNAME`, `REDIS_URL`  | `.env`        | `shell_quote`                                                   |
| `cache_copy.rs:480`, `replicate`                   | les mêmes, à travers le client déjà quoté        | `.env`        | **aucune, le littéral du `trap` retourne le quoting : #290**    |
| `cache_copy.rs`, `scan_pattern` et `case_patterns` | préfixes de cache                                | `.env`        | `shell_quote`                                                   |
| `units.rs:1031`, `deposit_script`                  | valeurs portées par `Environment=`               | `.env`        | heredoc à délimiteur quoté                                      |
| `garage_member.rs:143`                             | nom du bucket ; identifiants rendus par `garage` | `.env`, tiers | `shell_quote` de chaque argument                                |
| `linger.rs:40`                                     | utilisateur rendu par `id -un`                   | tiers         | `shell_quote`                                                   |
| `tunnel_rotation.rs:203`, `post_provision.rs:144`  | `$HOME` rendu par le serveur                     | tiers         | `shell_quote`                                                   |
| `tunnel_rotation.rs:120-156`                       | jetons Cloudflare                                | tiers         | hors du texte : SFTP puis `"$1"`                                |
| `bootstrap_rotation.rs:139`                        | ancienne clé publique relue du blob d'équipe     | tiers         | `shell_quote`                                                   |
| `rotate-keys.yml:70` et `:72`                      | clés publiques relues du blob d'équipe           | tiers         | **guillemets doubles seuls : #292**                             |
| `caddy/pki/linux.rs:90` et `:101`                  | chemins sous `$HOME` ou `$XDG_DATA_HOME`         | environnement | **apostrophes sans échappement : #291**                         |
| `shell/integration.rs` 152, 165, 178               | chemins sous le dossier de données               | environnement | `sh_quote`, `fish_quote`                                        |
| `vp/service.rs:447` et `:481`                      | script d'installation téléchargé                 | tiers         | HTTPS seul                                                      |

Les saisies de l'UI qui atteignent un texte de shell sont toutes quotées ou validées : chemin du
projet, `octane.rs:184` et `probe.rs`, image et clé de déploiement, `deployment/service.rs`, service
consulté, `units.rs:994`. Les secrets saisis, mot de passe sudo et jeton DNS-01, passent par SFTP
et n'entrent jamais dans une commande.

## Coût de chaque piste

**Un type que seul `shell_quote` produit, `ssh(&[ShellWord])`.** Sur le seul port Podman : les
30 appels du groupe A, les 5 méthodes par défaut, l'implémentation de `cli.rs`, `fake.rs` et les 16
appels de test ; les 46 lignes `shell_quote` de production de `domain/services/mode` rendraient un
`ShellWord`, et les mots constants demandent un constructeur `const`. Étendu à `SshClient`, il
ajoute les 37 appels et les 8 appels par enveloppe du groupe C, dont la commande est une seule
chaîne et appellerait un second type, une commande et non un mot. Il ne couvre ni le groupe B, où
le script est un texte et non un argv, ni le groupe D. Aucun des trois défauts de ce relevé ni
celui de #166 ne passait par l'argv du port.

```bash
find src-tauri/src/domain/services/mode -name '*.rs' | sort | xargs awk "$PROD"' /shell_quote/ {n++} END{print n}'
```

Sortie : 46.

**Un constructeur de script plutôt qu'un `format!`.** Les quatre constructeurs du groupe B, soit
100 lignes `format!` de production dans `data_copy.rs`, `cache_copy.rs`, `database.rs` et
`units.rs`, dont une part de `units.rs` hors script. Étendu au groupe C : les 2 scripts déposés et
les chaînes des 37 appels à `SshClient`, réparties dans 10 fichiers. C'est la piste qui porte sur
la forme de #166 et de #290 : une valeur déjà quotée remise dans un littéral.

**Une garde textuelle dans `make check`.** Le motif d'une interpolation ouverte juste après une
apostrophe, dans le code Rust de production :

```bash
find src-tauri/src -name '*.rs' ! -name '*tests.rs' ! -name fake.rs | sort | xargs awk "$PROD"" /'\\{[A-Za-z_]/ && !/^ *\\/\\// {print FILENAME\":\"FNR}" | wc -l
```

Sortie : 17 lignes. Huit sont des messages de journal ou d'erreur, trois du SQL. Six sont du texte
shell de production : trois défauts, `cache_copy.rs:480`, `pki/linux.rs:90` et `:101`, et trois
lignes légitimes à exempter, `login.rs:51`, `units.rs:1038` et `integration.rs:142`, le corps de
`fish_quote`. Ce motif voit #290 et #291, mais pas #166 : dans `printf 'CREATE DATABASE {quoted}`,
l'interpolation ne suit pas l'apostrophe. Élargi à toute interpolation entre deux apostrophes, il
attrape aussi chaque message qui cite une valeur. Il ne voit pas non plus #292, écrit en Jinja dans
du YAML : il faudrait une seconde règle sur les 8 tâches shell d'Ansible. C'est la limite que le
ticket annonçait, une garde qui cherche le motif et non la propriété.

**Ne rien faire et s'en remettre à la revue.** Aucun site à toucher. Le relevé apporte un fait à
cette option : #290 est entré par la PR #174, fusionnée le 2026-09-17, après l'ouverture de #167 et
à travers la revue ; #291 date au plus tard de 102d7912 et #292 de 5d1ff112.

## Sites douteux

| Site                                        | Doute                                                                                                                                                                                                 | Suite      |
| ------------------------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ---------- |
| `cache_copy.rs:480`                         | mot de passe et utilisateur Redis du `.env` sortis de leurs guillemets par un `trap`, reproduit sous `/bin/sh`                                                                                        | #290       |
| `caddy/pki/linux.rs:90` et `:101`           | chemins sous `$HOME` entre apostrophes sans échappement, dans un `sh -c` root                                                                                                                         | #291       |
| `rotate-keys.yml:70` et `:72`               | clés du blob d'équipe entre guillemets doubles dans un shell root, sans `\| quote`                                                                                                                    | #292       |
| `vp/service.rs:447-458`                     | script tiers écrit sous un nom fixe dans `std::env::temp_dir()`, `/tmp` sous Linux, puis lancé par `bash`, sans somme de contrôle. Ce n'est pas un défaut de quoting et le relevé n'ouvre pas d'issue | à trancher |
| `deployment/service.rs:187-189`             | commande forcée d'`authorized_keys` relue par un shell à chaque connexion ; valeurs validées et ré-sérialisées, pas de faille                                                                         | aucune     |
| `bootstrap_rotation.rs:234`                 | valeur du blob passée à `awk -v`, qui interprète les antislashs ; n'affecte qu'une comparaison                                                                                                        | aucune     |
| `post_provision.rs:302-311`, `systemd_word` | échappe `\ " % $` mais pas le saut de ligne ; la valeur est le `$HOME` du serveur visé lui-même                                                                                                       | aucune     |
| `shell/integration.rs:371-374`, Windows     | `bin_dir` écrit en `REG_EXPAND_SZ` sans échapper `%` ; ce n'est pas un shell                                                                                                                          | aucune     |
