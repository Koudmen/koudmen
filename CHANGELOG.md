# Changelog

Format inspiré de [Keep a Changelog](https://keepachangelog.com/fr/1.1.0/). Versions selon
[SemVer](https://semver.org/lang/fr/).

## [Non publié] — étape 1 (MVP)

### Ajouté

- **Kanban** (`docs/maquette/index.html`) : colonnes En cours, Attend ton action, À corriger,
  En revue, Prêt à merger, Terminé ; cartes avec agent, branche, durée ; actions Ouvrir,
  Arrêter, Reprendre, Retirer.
- **Projets** : un dépôt Git par projet, branche de base détectée ; filtre par projet.
- **N sessions en parallèle**, au plus 4 actives par défaut (`koudmend --max-sessions N`).
- **Hooks de Claude Code → états** : la session passe en « Attend ton action » sur une demande
  de permission ou en fin de tour, avec le message de l'agent ; retour à « En cours » dès qu'il
  reprend. Agents sans hooks : inactivité de 30 s.
- **Notifications système** quand une session attend ton action ; un clic l'ouvre.
- **Palette de commandes** (`⌘K` / `Ctrl+K`) : nouvelle session, projets, ouvrir, arrêter,
  reprendre, retirer.
- **Consigne initiale** transmise à l'agent à la création d'une session.
- **Persistance** (SQLite, `koudmen-store`) : projets et sessions survivent au redémarrage du
  daemon ; les sessions interrompues se reprennent (`claude --resume`).
- **Jeton de session** : le daemon refuse toute connexion sans le jeton de son dossier de données.

### Modifié

- Protocole v3 : l'interface est notifiée par un flux d'événements (fini le sondage).
- Retirer une session supprime son worktree mais garde sa branche, et refuse s'il reste des
  modifications non commitées.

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
