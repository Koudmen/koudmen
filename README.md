<h1>
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/github/banniere-readme-sombre.svg">
    <img alt="Koudmen" src="assets/github/banniere-readme-clair.svg" width="1280">
  </picture>
</h1>

**Koudmen pilote plusieurs agents de code en parallèle, chacun dans son worktree Git et son conteneur, de la tâche jusqu'à la PR mergée.** Application de bureau 100 % Rust : pas d'Electron, pas de Docker.

> *Koudmen*, en créole antillais (de « coup de main ») : on se rassemble pour faire un travail ensemble.

**Version 1.12.3.** Mode projet (session bureau qui écrit le plan et les fiches et débloque les agents, vue Plan qui les lance, pilote qui les enchaîne sans clic, plusieurs de front dans des ateliers séparés, tableau de bord dans une issue GitHub, publication après validation), icône système et usage en arrière-plan, Kanban des sessions, orchestrateur qui découpe un objectif en tâches, terminaux intégrés, diff commenté, boucle PR/CI, suivi des tokens, services de dev et bac à sable rootless par session (Linux et WSL2), machines distantes par SSH, aperçu des serveurs de dev, conversation avec l'agent, rôles spécialisés pour Claude Code (architecte, testeur, sécurité, débogueur), ligne de commande.

## Installer

Télécharge le paquet de ton système sur [koudmen.github.io](https://koudmen.github.io) ou dans les [releases](https://github.com/Koudmen/koudmen/releases). Il te faut [Claude Code](https://claude.com/claude-code) installé (`claude` dans le PATH) et connecté à **ton** compte Claude, ainsi que `git`. Koudmen lance le binaire officiel `claude` : il ne touche jamais à tes identifiants.

**Windows** (l'interface sous Windows, le daemon dans WSL2) :

1. Installe `Koudmen_…_x64-setup.exe` (ou le `.msi`). SmartScreen avertit : « Informations complémentaires › Exécuter quand même ».
2. Dans WSL2 (Ubuntu), installe le daemon et Claude Code :
   ```sh
   curl -LO https://github.com/Koudmen/koudmen/releases/latest/download/koudmend-x86_64-unknown-linux-gnu.tar.gz
   mkdir -p ~/.local/bin && tar -xzf koudmend-x86_64-unknown-linux-gnu.tar.gz -C ~/.local/bin
   ~/.local/bin/koudmend
   ```
3. Lance Koudmen depuis le menu Démarrer. Le chemin du repo se saisit côté WSL (`/home/toi/code/projet`).

**Ubuntu / Debian** : `sudo apt install ./koudmen_…_amd64.deb`, puis lance Koudmen. Le daemon livré avec l'application démarre tout seul.

**macOS** : ouvre le `.dmg` (`aarch64` pour Apple Silicon, `x64` pour Intel), glisse Koudmen dans Applications, puis clic droit › Ouvrir la première fois (application non signée). Le daemon démarre tout seul.

**Services de dev (Linux, WSL2 et Mac à puce Apple sous macOS 26 ou plus)** : déclare-les dans un `koudmen.toml` versionné à la racine
du dépôt ; chaque session aura sa base, sans Docker :

```toml
[services.postgres]
image = "postgres:16"
port = 5432          # Koudmen choisit un port libre et donne DATABASE_URL à l'agent
```

Et pour que l'agent ne voie que son worktree, un bac à sable (image à base glibc) :

```toml
[sandbox]
image = "php:8.4-cli"
mounts = ["~/.composer/cache:/root/.composer/cache"]
```

Il faut `uidmap` et une plage d'identifiants subordonnés (souvent déjà là) :
`sudo apt install uidmap`, et si `grep $USER /etc/subuid` ne renvoie rien,
`sudo usermod --add-subuids 100000-165535 --add-subgids 100000-165535 $USER`.

**Agents** : Claude Code par défaut ; Codex, Gemini CLI, Aider, opencode, Cursor, Copilot, Qwen
Code, Goose, Amp et Crush sont connus. Choisis l'agent, le modèle et l'effort à la création d'une
session ou d'une tâche, ou change-les en cours de route. Pour un autre agent, ou pour corriger
une ligne de commande, ajoute un `agents.toml` dans le dossier de données de Koudmen :

```toml
[mon-agent]
name = "Mon agent"
program = "mon-agent"
prompt = ["--prompt", "{}"]   # sans prompt, Koudmen tape la consigne dans le terminal
model = ["--model", "{}"]
resume = ["--continue"]
```

**Relecteur** : ajoute `[review]` à `koudmen.toml` (avec `instructions = "…"` si tu veux) ; chaque
nouveau commit d'une PR est relu par Claude Code avant d'être prêt à merger.

**Sur un serveur** : installe le daemon dessus (comme pour WSL2), lance
`koudmend service install`, puis dans Koudmen : palette › « Ajouter une machine » ›
`moi@serveur`. Il faut une clé SSH acceptée par le serveur ; le daemon n'est jamais exposé au
réseau.

**En ligne de commande** (et pour tes agents) : `koudmend help`. Par exemple
`koudmend task start . "Export CSV des devis" --wait`, ou
`koudmend session new . "Corrige le test" --agent codex --wait --json`.

Raccourcis : `Cmd+N` (macOS) ou `Ctrl+Maj+N` pour une nouvelle session, `Cmd+V` ou `Ctrl+Maj+V` pour coller dans le terminal.

Guides détaillés, dépannage et FAQ : [wiki](https://github.com/Koudmen/koudmen/wiki).

## Ce que fait Koudmen

- Un **agent orchestrateur** découpe un objectif en tâches et lance un worker par tâche, dans la limite du parallélisme choisi.
- Un **tableau Kanban** dont les colonnes suivent l'état réel : en cours, attend ton action, à corriger, en revue, prêt à merger.
- Des **terminaux intégrés**, et un diff avec commentaires renvoyés au worker.
- Des **conteneurs OCI rootless** (bibliothèque du runtime youki) : PostgreSQL, Redis… par worktree, et l'agent dans un bac à sable qui ne voit que son worktree, sans Docker (Linux et WSL2). Sur les Mac à puce Apple (macOS 26 ou plus), les services tournent par le moteur de conteneurs d'Apple.
- La **boucle CI/PR** : échecs de CI, commentaires de revue et conflits renvoyés au worker propriétaire de la branche.
- Le **suivi des tokens** par session et l'alerte quand le quota de l'abonnement est atteint.

## Architecture

| Crate | Rôle |
| --- | --- |
| `koudmen-proto` | Messages entre l'interface et le daemon (JSON, une ligne par message) |
| `koudmen-daemon` | `koudmend` : pilote agents, worktrees, conteneurs (Linux natif ou WSL2) |
| `koudmen-app` | `koudmen` : l'application de bureau (GPUI, terminal `alacritty_terminal`) |

## Développer

```sh
cargo run -p koudmen-daemon                  # terminal 1 : koudmend, agent claude
cargo run -p koudmen-daemon -- -- bash       # ou avec bash comme agent, pour essayer
cargo run -p koudmen-app                     # terminal 2 : l'application joint le daemon
cargo test --workspace
```

## Publier une version

Pousser un tag `vX.Y.Z` (ou `vX.Y.Z-alpha.N` pour une préversion) déclenche `.github/workflows/release.yml`, qui produit :

| Plateforme | Fichiers |
| --- | --- |
| Windows x86_64 | `*-setup.exe` (NSIS), `.msi` |
| Ubuntu / Debian x86_64 | `.deb`, `.AppImage`, `.rpm`, `koudmend-*.tar.gz` |
| macOS (Apple Silicon et Intel) | `.dmg` |

Les installeurs ne sont pas encore signés : macOS demandera un clic droit › Ouvrir, et Windows SmartScreen affichera un avertissement.

## Licence

Au choix, [MIT](LICENSE-MIT) ou [Apache 2.0](LICENSE-APACHE).
