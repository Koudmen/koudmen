# Changelog

Format inspiré de [Keep a Changelog](https://keepachangelog.com/fr/1.1.0/). Versions selon
[SemVer](https://semver.org/lang/fr/).

## [0.1.0-alpha.1] — 2026-12-19

Première préversion : l'étape 0, une session Claude Code pilotée dans un terminal intégré.

### Ajouté

- **Daemon `koudmend`** : crée une session dans un worktree Git (`koudmen/<slug>`), y lance
  l'agent (`claude` par défaut, configurable après `--`) dans un PTY, diffuse le terminal à
  plusieurs clients avec l'historique rejoué. La session survit à la fermeture de l'interface.
  États Running, Done, Failed, Stopped. Arrêt propre sur Ctrl+C.
- **Application `koudmen` (GPUI)** : liste des sessions avec leur état, terminal intégré
  (couleurs ANSI et 24 bits, curseur, historique à la molette, clavier, collage,
  redimensionnement), formulaire « Nouvelle session », bouton « Arrêter », message clair quand
  le daemon est injoignable.
- Sous macOS et Linux, l'application lance le daemon livré avec elle s'il ne répond pas.
- Paquets : Windows `-setup.exe` et `.msi`, Linux `.deb`, AppImage et
  `koudmend-x86_64-unknown-linux-gnu.tar.gz` (pour WSL2), macOS `.dmg` arm64 et x86_64.

### Limites connues

- Installeurs non signés.
- Pas de touches mortes ni d'IME dans le terminal (ê, ï… par touche morte) : coller le texte.
- Pas de sélection à la souris ni de copie depuis le terminal.
- La liste des sessions est interrogée chaque seconde ; elle n'est pas conservée au redémarrage
  du daemon.

[0.1.0-alpha.1]: https://github.com/Koudmen/koudmen/releases/tag/v0.1.0-alpha.1
