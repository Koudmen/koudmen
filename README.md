<p align="center"><img src="assets/icon-128.png" width="96" alt=""></p>

# Koudmen

**Koudmen pilote plusieurs agents de code en parallèle, chacun dans son worktree Git et son conteneur, de la tâche jusqu'à la PR mergée.** Application de bureau 100 % Rust : pas d'Electron, pas de Docker.

> *Koudmen*, en créole antillais (de « coup de main ») : on se rassemble pour faire un travail ensemble.

**Projet en cours de développement.** Le dépôt contient pour l'instant le squelette (protocole, daemon, application) et la chaîne de publication. Rien n'est encore utilisable au quotidien.

## Ce que Koudmen fera

- Un **agent orchestrateur** découpe un objectif en tâches et lance un worker par tâche (Claude Code, Codex, Aider…).
- Un **tableau Kanban** dont les colonnes suivent l'état réel : en cours, attend ton action, à corriger, en revue, prêt à merger.
- Des **terminaux intégrés** rendus par le GPU, et un diff avec commentaires renvoyés au worker.
- Des **conteneurs OCI rootless** (bibliothèque du runtime youki) pour isoler chaque agent et lancer PostgreSQL, Redis… par worktree, sans Docker.
- La **boucle CI/PR** : échecs de CI, commentaires de revue et conflits renvoyés au worker propriétaire de la branche.

## Architecture

| Crate | Rôle |
| --- | --- |
| `koudmen-proto` | Messages entre l'interface et le daemon (JSON, une ligne par message) |
| `koudmen-daemon` | `koudmend` : pilote agents, worktrees, conteneurs (Linux natif ou WSL2) |
| `koudmen-app` | `koudmen` : l'application de bureau (interface GPUI à venir) |

## Développer

```sh
cargo run -p koudmen-daemon   # terminal 1 : lance koudmend
cargo run -p koudmen-app      # terminal 2 : l'application joint le daemon
cargo test --workspace
```

## Publier une version

Pousser un tag `vX.Y.Z` déclenche `.github/workflows/release.yml`, qui produit :

| Plateforme | Fichiers |
| --- | --- |
| Windows x86_64 | `*-setup.exe` (NSIS), `.msi` |
| Ubuntu / Debian x86_64 | `.deb`, `.AppImage`, `koudmend-*.tar.gz` |
| macOS (Apple Silicon et Intel) | `.dmg` |

Les installeurs ne sont pas encore signés : macOS demandera un clic droit › Ouvrir, et Windows SmartScreen affichera un avertissement.

## Licence

Au choix, [MIT](LICENSE-MIT) ou [Apache 2.0](LICENSE-APACHE).
