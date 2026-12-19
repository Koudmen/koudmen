# Koudmen — notes pour Claude Code

Koudmen est un orchestrateur d'agents de code 100 % Rust : une application de bureau qui pilote
plusieurs agents (Claude Code, Codex, Aider…) en parallèle, chacun dans son worktree Git (et plus
tard son conteneur), de la tâche jusqu'à la PR mergée. Pas d'Electron, pas de Docker.

## Décisions prises (ne pas rediscuter)

- **Interface : GPUI** (framework de Zed), épinglé à `gpui = "=0.3.0"` (crates.io, Apache-2.0).
  Pas d'Iced, de Tauri ni de webview.
- **Daemon `koudmend`** : seule source de vérité. Tourne dans WSL2 sous Windows, en natif sous
  Linux et macOS. L'interface peut planter ou redémarrer sans perte.
- **Interface native** sur Windows, Linux, macOS. Elle joint le daemon en TCP local
  (`koudmen_proto::DEFAULT_ADDR` = `127.0.0.1:47321`, surchargeable par `KOUDMEN_ADDR`).
- **Quota de l'abonnement Claude** : Koudmen lance toujours le binaire officiel `claude` en mode
  interactif dans un PTY. Il ne lit, ne copie ni ne réutilise **jamais** le jeton OAuth de Claude Code.
- Usage personnel (travail, collègues), chacun avec son compte Claude.
- Monorepo Cargo. Licence MIT OR Apache-2.0. Installeurs non signés pour l'instant.

## Architecture

| Crate | Rôle |
| --- | --- |
| `koudmen-proto` | Messages typés interface ↔ daemon (JSON, une ligne par message) |
| `koudmen-daemon` | binaire `koudmend` (tokio) : sessions, worktrees, PTY |
| `koudmen-app` | binaire `koudmen` : interface GPUI, terminal (`alacritty_terminal`) |

Protocole, sur une seule adresse TCP :

- **Connexion de commandes** : `Hello`, puis requêtes/réponses JSON ligne à ligne
  (`CreateSession`, `ListSessions`, `StopSession`).
- **Connexion terminal** (une par session affichée) : `Hello`, `AttachTerminal { id }`, réponse
  `Attached`, puis le daemon envoie les **octets bruts du PTY** (historique rejoué d'abord) ;
  le client envoie des lignes JSON `TerminalInput` / `Resize`. Plusieurs clients peuvent
  s'attacher ; la session survit à la fermeture de l'interface.

Session : `git worktree add -b koudmen/<slug> <repo>/../.koudmen-worktrees/<slug> <base>`, puis
l'agent dans un PTY (`portable-pty`). États : Running tant que le process vit, Done (code 0) ou
Failed sinon, Stopped après `StopSession`. Machine complète dans `SessionState`.

L'agent est configurable : `koudmend [--addr ADDR] [--version] [-- commande args…]` (défaut :
`claude`). Le daemon complète le PATH des agents (`~/.local/bin`, `/opt/homebrew/bin`…) car,
lancé depuis un menu, il n'hérite que d'un PATH minimal.

Paquets (cargo-packager, config dans `crates/koudmen-app/Cargo.toml`) : `koudmend` est livré avec
`koudmen` ; sous macOS et Linux l'interface le lance s'il ne répond pas. Sous Windows, le daemon
tourne dans WSL2 (archive `koudmend-x86_64-unknown-linux-gnu.tar.gz`).

À venir (ne pas implémenter avant l'étape concernée) : `koudmen-agents` (trait `AgentAdapter`),
`koudmen-git`, `koudmen-store` (SQLite), `koudmen-box` (conteneurs rootless youki),
`koudmen-scm` (PR, CI), orchestrateur, Kanban.

Look : thème sombre dense. Fond `#0E1013`, panneaux `#15181D`, bordures `#262A31`, texte
`#E6E8EB`, secondaire `#9BA3AE`, accent `#F5A524`. États : bleu `#5B9DFF` en cours, ambre attend
ton action, rouge `#F26D6D` à corriger, vert `#3FB950` prêt.

## Commandes

```sh
cargo fmt --all
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo run -p koudmen-daemon                     # daemon (WSL2 ou natif)
cargo run -p koudmen-daemon -- -- bash          # daemon avec bash comme agent
cargo run -p koudmen-app                        # interface
```

- **Windows** : interface compilée côté Windows (chaîne MSVC : rustup + Visual Studio Build Tools,
  charge « Développement Desktop en C++ »). Daemon compilé et lancé dans WSL2.
- **Linux** : GPUI demande les paquets listés dans `.github/workflows/ci.yml`.
- **macOS** : Xcode suffit. `gpui_platform` a la fonctionnalité `runtime_shaders` : les shaders
  Metal sont compilés au lancement, pas besoin du Metal Toolchain au build (ni en CI).

## Conventions

- Commits en français, à l'impératif. Une branche et une PR par incrément, merge en squash quand
  la CI est verte.
- fmt, clippy `-D warnings` et tests passent avant chaque push.
- Pas d'`unwrap()` hors tests sur un chemin faillible ; tout `unsafe` est justifié en commentaire.
- Aucun secret dans le repo.
- Journal de bord : `docs/JOURNAL.md` (à reprendre en cas d'interruption).
