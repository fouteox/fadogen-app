# Banc du mode conteneur sous Windows via WSL

Banc de l'issue [#148](https://github.com/fouteox/tauri-fadogen/issues/148), qui ouvre le milestone « Mode conteneur Windows ». Rien n'y est encore mesuré : cette note décrit la première passe et la façon de la lancer, et recevra ses résultats.

## Lancer

Le banc tourne sur un runner GitHub `windows-2025`, par `workflow_dispatch` seulement. Le dépôt est privé, donc chaque minute de ce runner est facturée, et GitHub ne garantit pas la virtualisation imbriquée dont la machine WSL a besoin. Le lancement reste un geste du mainteneur.

```bash
gh workflow run windows-wsl-bench.yml --ref main -f podman_version=5.4.2 -f user_mode_networking=true
```

`--ref` accepte une branche une fois le workflow présent sur `main` : le banc s'itère alors sans fusion. Le journal complet et le résumé sortent en artefact, `bench.log` et `summary.md`, et le résumé s'affiche sur la page du run.

Quatre lancements couvrent la première passe : Podman `5.4.2`, plancher de [#146](https://github.com/fouteox/tauri-fadogen/issues/146), et la dernière version, chacun avec et sans `--user-mode-networking`.

## Ce que mesure la première passe

`scripts/testing/windows-wsl-bench/bench.ps1` journalise chaque mesure avec son code de sortie et poursuit après un refus : un échec est un résultat, et ne doit pas cacher les mesures suivantes. Le script sort toujours en 0.

| Mesure                              | Question de #148                                                                 |
| ----------------------------------- | -------------------------------------------------------------------------------- |
| Hôte                                | Version de Windows et de WSL du runner                                           |
| Podman depuis l'archive             | L'archive `podman-remote-release-windows_amd64.zip` suffit-elle, sans installeur |
| `machine init` et `machine start`   | La virtualisation imbriquée du runner porte-t-elle la machine WSL                |
| Dans la machine                     | Utilisateur rootless, systemd, linger, dossier Quadlet, générateur               |
| Pod avec `[Install]`                | Un `.pod` déposé dans `~/.config/containers/systemd` démarre-t-il                |
| Passerelle, conteneur et pod        | `192.168.127.254`, `192.168.127.1` et `host.containers.internal`                 |
| Montage du projet                   | Chemin traduit, lecture, écriture et propriétaire vus du conteneur               |
| Pod après un redémarrage de machine | Le pod revient-il, et le linger tient-il                                         |

La passerelle se mesure contre deux serveurs de l'hôte, l'un sur `127.0.0.1:18080`, l'autre sur `0.0.0.0:18081`. Le second distingue un loopback hors d'atteinte d'un hôte hors d'atteinte.

## Non joué

Tout. Ni le workflow ni `bench.ps1` n'ont tourné : ils ont été écrits sous macOS, sans PowerShell pour les analyser. `actionlint` valide le workflow et `shellcheck` le script joué dans la machine, rien de plus. Le premier lancement mesurera d'abord le banc lui-même.

Restent hors de cette première passe, pour les suivantes : la tenue du pod face à l'arrêt d'une instance WSL inactive, la latence d'une requête Laravel à travers le montage, la sonde d'écriture de l'ADR 0014, les images de Typesense et de Garage, et la question de Windows 10.
