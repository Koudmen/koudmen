# Installer

Télécharge le paquet de ton système sur [koudmen.github.io](https://koudmen.github.io) ou dans les
[releases](https://github.com/Koudmen/koudmen/releases/latest).

## Prérequis, partout

- [Claude Code](https://claude.com/claude-code) installé (`claude` dans le PATH) et connecté à
  **ton** compte Claude. Sous Windows, il s'installe **dans WSL2**, là où tourne le daemon.
- `git`, et pour la boucle PR/CI le CLI [`gh`](https://cli.github.com) connecté (`gh auth login`).

## Windows (interface sous Windows, daemon dans WSL2)

1. Il te faut WSL2 avec une distribution Ubuntu (`wsl --install` dans un PowerShell administrateur
   si ce n'est pas déjà fait).
2. Installe `Koudmen_…_x64-setup.exe` (ou le `.msi`). L'installeur n'est pas signé : SmartScreen
   avertit, clique sur « Informations complémentaires › Exécuter quand même ».
3. Dans WSL2, installe le daemon :
   ```sh
   curl -LO https://github.com/Koudmen/koudmen/releases/latest/download/koudmend-x86_64-unknown-linux-gnu.tar.gz
   mkdir -p ~/.local/bin && tar -xzf koudmend-x86_64-unknown-linux-gnu.tar.gz -C ~/.local/bin
   ~/.local/bin/koudmend
   ```
   Pour qu'il démarre tout seul avec WSL2 (systemd activé) : `~/.local/bin/koudmend service install`.
4. Dans WSL2 toujours, installe Claude Code et connecte-le (`claude`, puis `/login`), ainsi que
   `git` et `gh`.
5. Lance Koudmen depuis le menu Démarrer. Les chemins de dépôt se saisissent **côté WSL**
   (`/home/toi/code/projet`), pas `C:\…`.

L'interface joint le daemon sur `127.0.0.1:47321` (WSL2 relaie le port) et lit son jeton par
`wsl.exe`. Rien n'est exposé au réseau.

## macOS

Ouvre le `.dmg` (`aarch64` pour Apple Silicon, `x64` pour Intel) et glisse Koudmen dans
Applications. L'application n'est pas signée : la première fois, **clic droit › Ouvrir**. Si macOS
dit que l'application est « endommagée », voir [Dépannage](Depannage).

Le daemon est livré avec l'application et démarre tout seul.

## Linux

- **Ubuntu / Debian** : `sudo apt install ./koudmen_…_amd64.deb`
- **Fedora / openSUSE** : `sudo dnf install ./koudmen-….x86_64.rpm`
- **Autres** : l'`.AppImage` (`chmod +x`, puis lance-la).

Le daemon est livré avec l'application et démarre tout seul. Pour les
[services et le bac à sable](Services-et-bac-a-sable), installe aussi `uidmap`.

## Serveur sans écran

Seul le daemon est utile : installe-le comme pour WSL2 (archive `koudmend-…tar.gz`), puis suis
[Machines distantes](Machines-distantes).

## Dossier de données

Projets, sessions, jeton et réglages sont dans le dossier de données du daemon :

| Système | Dossier |
| --- | --- |
| Linux, WSL2 | `~/.local/share/koudmen` |
| macOS | `~/Library/Application Support/Koudmen` |

`KOUDMEN_DATA_DIR` le remplace, `KOUDMEN_ADDR` change l'adresse d'écoute (`127.0.0.1:47321`).
