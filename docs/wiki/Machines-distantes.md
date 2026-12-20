# Machines distantes

Les agents peuvent tourner sur un serveur Linux (plus de cœurs, machine allumée en permanence)
pendant que l'interface reste sur ton poste.

## Sur le serveur

1. Installe le daemon (archive `koudmend-x86_64-unknown-linux-gnu.tar.gz`, comme pour
   [WSL2](Installer#windows-interface-sous-windows-daemon-dans-wsl2)), ainsi que `git`, `gh` et
   Claude Code connecté à ton compte.
2. Fais-le démarrer avec ta session, et rester lancé quand tu te déconnectes :
   ```sh
   ~/.local/bin/koudmend service install
   ```
   (service systemd utilisateur ; la commande indique s'il faut `loginctl enable-linger`).

## Sur ton poste

Palette › « Ajouter une machine » › `moi@serveur` (ou `moi@serveur:2222` pour un autre port SSH).
Bascule ensuite entre les machines par la palette (« Machine : … ») ou la pastille « Machine ».

Il faut une **clé SSH acceptée par le serveur** (ou un agent SSH) : Koudmen se connecte en
`BatchMode`, jamais par mot de passe. Teste d'abord avec `ssh moi@serveur true`.
`KOUDMEN_SSH_CONFIG` désigne un fichier de configuration SSH à part si besoin.

## Comment ça marche

L'interface ouvre un tunnel `ssh -L` vers `127.0.0.1:47321` du serveur et lit le jeton par
`ssh … cat`. **Le daemon distant n'écoute toujours que sur 127.0.0.1** : il n'est jamais exposé au
réseau. Si la connexion tombe, Koudmen réessaie de plus en plus espacé (jusqu'à 30 s) ; une clé
refusée n'est pas réessayée seule.

## Limites

- L'« Aperçu › Ouvrir ↗ » vise `localhost` de **ton** poste : utilise « Capture » (qui demande
  Chromium ou Chrome sur le serveur) ou un tunnel SSH vers le port.
