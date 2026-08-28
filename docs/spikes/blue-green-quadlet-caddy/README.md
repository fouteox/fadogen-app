# Spike #76 — blue-green Quadlet + Caddy sans coupure

Prototype jetable qui prouve la mécanique de bascule décidée par l'ADR 0019 et gravée par l'ADR 0020. Rien ici n'est du code de production : c'est la preuve, conservée comme source primaire.

## Banc d'essai

VM OrbStack Debian trixie (`orb create debian:trixie spike-bg`), Podman 5.4.2 (dépôt Debian, plancher ADR 0004 respecté), Caddy 2.11.4 (dépôt apt officiel Caddy, celui de Debian date de 2022). Modèle d'identité de la prod : user `deploy` non-sudo avec linger, Quadlets user dans `~/.config/containers/systemd/`, Caddy en service système avec config JSON rendue depuis les fichiers déposés (`/etc/caddy/base.json` + `/etc/caddy/sites/*.json`, fragments déposables par `deploy`), re-rendue au boot par `ExecStartPre`.

App de test : serveur Python instrumenté (couleur et tag dans chaque réponse, `/healthz` avec warmup 2 s, `/inflight`, POST lents, SIGTERM gracieux borné aux requêtes en vol), quatre images : `v1`, `v2`, `v3-bad` (migration exit 1), `v4-sick` (healthz toujours 503).

Trafic : `loadgen.py`, ~110 req/s, 4 workers keep-alive + 2 workers connexion neuve, à travers Caddy. Une erreur sur connexion keep-alive réutilisée est retentée une fois sur connexion neuve, comme tout client HTTP conforme ; succès au retry = « course récupérée », échec = perte dure.

## Rejouer

```
orb create debian:trixie spike-bg
orb -m spike-bg -u root bash vm-provision.sh <ce_répertoire>
# construire les images (voir README, section banc), déposer demo-blue.container v1 avec [Install]
# puis : spin-deploy <tag> sous python3 loadgen.py <durée> out.csv
```

## Séquence prouvée (spin-deploy)

pull → migrate one-shot du nouveau tag (échec = abandon, l'actif jamais touché) → dépôt de l'Unit de la couleur passive sans `[Install]` + restart → health gate borné (échec = stop + abandon) → **couverture reboot : `[Install]` posé sur les deux couleurs + daemon-reload** → réécriture du fragment Caddy + bascule → drain borné sur `/inflight` de l'ancienne → stop de l'ancienne + retrait de son `[Install]`.

La couleur active se lit dans le fragment Caddy déposé (le port du `dial`), jamais dans `[Install]` : pendant la fenêtre de bascule les deux couleurs portent `[Install]`, seule le fragment dit qui sert.

## Mesures (2026-08-28)

| Épreuve | Trafic | Résultat |
|---|---|---|
| E1 baseline 15 s, sans déploiement | 1 715 req | 0 perte |
| E2 v1→v2, reload complet, POST 20 s en vol | 4 427 req | 0 perte ; bascule 28 ms ; le POST entamé sur blue finit sur blue ; drain attendu avant stop |
| E3 rollback v2→v1, PATCH ciblé, POST 20 s en vol | 4 459 req | bascule 12 ms ; 1 course keep-alive (loadgen sans retry à ce stade) |
| E-stat reload : 5 bascules successives | 8 397 req | 0 perte dure, 3 courses récupérées ; gestes 21-34 ms |
| E-stat PATCH : 5 bascules successives | 8 344 req | 0 perte dure, 3 courses récupérées ; gestes 11-15 ms |
| E4 migration cassée (v3-bad) | 6 089 req (E4+E5) | abandon avant tout geste, actif intact, 0 perte, 0 course |
| E5 health jamais vert (v4-sick) | idem | abandon après gate 30 s, couleur neuve stoppée, actif intact |
| E6 daemon-reload | — | PID inchangé ; le lien `default.target.wants` du générateur suit la section `[Install]` du fichier à chaque reload, sans start/stop induit (motif ADR 0017 confirmé côté serveur) |
| E7 reboot après bascule PATCH | — | seule la couleur active revient ; Caddy re-rend sa config depuis les fichiers déposés et sert la bonne couleur dès le boot |
| E8 bascule vers couleur éteinte | — | 502 immédiat : aucun failover passif dans Caddy, le health gate avant bascule est structurel |
| E9 reboot brutal en pleine fenêtre de drain | — | les deux couleurs reviennent (double `[Install]`), le fragment fait servir la nouvelle, aucun 502 |
| E10 convergence : relance du déploiement après le crash E9 | 2 817 req | séquence complète, 0 perte, état final propre (un seul `[Install]`) |

Total : ~36 000 requêtes mesurées à travers 13 bascules, 2 échecs orchestrés, 2 reboots. Pertes dures : 0.

## Enseignements au-delà du verdict

- **PATCH et reload sont le même geste pour le trafic.** Tout changement de config par l'admin API déclenche l'échange complet de config interne de Caddy ; la course keep-alive apparaît à l'identique dans les deux modes (~1 requête par bascule à 110 req/s). Le PATCH ne gagne que ~15 ms sur le geste.
- **La course keep-alive est le seul résidu.** À l'échange de config, Caddy ferme les connexions client oisives ; une requête envoyée exactement dans cette fenêtre voit sa connexion fermée. Tout client conforme la rejoue sur connexion neuve (mesuré : 100 % récupérées). C'est l'ambiguïté keep-alive de n'importe quel timeout de serveur, pas un défaut du montage.
- **Le port publié précède l'écoute.** Entre `podman run` et l'app qui écoute, la connexion est refusée ou reset : « démarré » ne vaut jamais « prêt », seul le health gate autorise la bascule.
- **Mon premier ordre était crash-inconsistant.** Transférer `[Install]` après le drain laissait une fenêtre (potentiellement longue : le drain attend les requêtes en vol) où un reboot relançait la seule ancienne couleur avec un fragment pointant la nouvelle → 502 au boot. D'où la couverture reboot par double `[Install]` et la lecture de l'actif dans le fragment.
- **L'admin API TCP localhost est ouverte à tout user local.** À l'exécution réelle, la borner (socket unix + permissions de groupe) ou assumer le modèle single-tenant du VPS.
