# Journal

## 2026-12-19

- Mission : étape 0 (terminal GPUI ↔ daemon ↔ Claude Code dans un worktree) puis préversion
  v0.1.0-alpha.1.
- Environnement réel : la session tourne sur un **Mac arm64**, pas sous Windows/WSL2. Rust installé
  par rustup. Développement et tests en natif macOS ; Windows et Linux couverts par la CI. Le test
  manuel sous Windows (installeur + vraie session `claude`) reste à faire par Jessie.
- `CLAUDE.md` écrit.
- PR #2 : daemon (worktree, PTY, flux terminal, ListSessions/StopSession, agent configurable).
  Test d'intégration avec un faux agent bash : bonjour → saisie → `reçu:salut` → Done.
- PR #3 : interface GPUI 0.3.0 + `alacritty_terminal` 0.26. Le rendu passe par un `StyledText`
  par ligne (couleurs en surlignage), sans élément GPUI sur mesure. CI verte sur les 3 OS sans
  paquet apt supplémentaire.
- Problème : le build macOS exige le Metal Toolchain (`xcodebuild -downloadComponent
  MetalToolchain`). Contourné avec `gpui_platform/runtime_shaders`.
- **Test manuel réel sous macOS** (Mac arm64) : daemon avec le vrai `claude`, session créée sur
  un repo de démo, interface relancée qui retrouve la session ; Jessie a tapé une consigne,
  Claude Code a répondu, redimensionnement OK.
- Problème : lancé depuis le Finder, le daemon n'aurait pas trouvé `claude` (PATH minimal).
  Corrigé : PATH des agents complété.
- Reste : test manuel sous Windows (installeur + daemon dans WSL2 + vraie session), à faire
  par Jessie, l'agent tournant sur Mac.
- PR #4 : paquets (daemon embarqué, dépendances du `.deb`, `.msi` d'une préversion construit en
  version numérique 0.1.0 puis renommé : WiX refuse `alpha.1`), version 0.1.0-alpha.1,
  CHANGELOG, README.
- Workflow Release lancé à la main sur la branche puis sur `main` : 4 jobs verts. Tag
  `v0.1.0-alpha.1` poussé : release publiée, marquée préversion, 8 fichiers (setup.exe, msi,
  deb, AppImage, tarball du daemon, 2 dmg, SHA256SUMS.txt).
- Vérifié : `.dmg` arm64 contient `koudmen` et `koudmend` (0.1.0-alpha.1) ; le daemon livré,
  lancé avec un PATH minimal, trouve `claude` et crée une session ; `.deb` inspecté (control,
  dépendances, `/usr/bin/koudmen` et `/usr/bin/koudmend`) ; `koudmend --version` exécuté sur le
  runner Linux.
- Page `koudmen.github.io` : liens directs vers la préversion, mis à jour par l'API GitHub
  (préversions comprises). Les 8 liens répondent 200 avec une taille non nulle.

### Reste à faire

- **Test réel sous Windows** (installeur, daemon dans WSL2, vraie session Claude Code, fermeture
  et réouverture de l'interface) : à faire par Jessie, la session de développement tournant sur
  Mac. Procédure : section « Installer la préversion » du README.
