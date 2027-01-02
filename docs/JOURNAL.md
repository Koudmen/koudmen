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

## 2026-12-19 (suite) — alignement sur la maquette

- Jessie a ajouté `docs/ARCHITECTURE.md` (source de vérité) et `docs/maquette/`.
- Interface alignée sur `session.html` : barre du haut (projet, « Abonnement · interactif »,
  sessions actives, « + Nouvelle session » ambre), colonne de 220 px (Sessions, sessions
  actives et terminées avec pastilles), en-tête de session (titre, pastilles état / branche /
  agent / durée, « Arrêter »), ligne « PTY · chemin », terminal `#0A0C0E`, barre d'état.
- Protocole : `SessionSummary` gagne `agent` et `started_at` (facultatifs, compatibles).
- Pas repris, faute de fonction derrière à l'étape 0 : sélecteur de projet, palette `Ctrl K`,
  Kanban, Conteneurs, Objectifs, panneau diff / journal, champ « message au worker ».
- Écart volontaire : interligne du terminal 18 px pour 12,5 px (la maquette montre 1,7) afin
  que les cadres dessinés par Claude Code restent jointifs.
- Problème : GPUI panique si `hover` est défini deux fois sur un élément. Corrigé.
- Test manuel sous macOS : Jessie confirme que le rendu est fidèle à la maquette.
- Écarts relevés entre le document et le code : daemon en TCP local sans jeton (prévu : socket
  Unix sous Linux, jeton sous WSL2) ; polices Inter / JetBrains Mono non embarquées.

## 2026-12-19 (suite) — sécurité des dépôts

- `main` de `koudmen` n'était pas protégée. Ruleset « Protection de main » : PR obligatoire,
  squash seulement, 3 vérifications de CI exigées et branche à jour, historique linéaire, ni
  force-push ni suppression ; contournable par les administrateurs de l'organisation (choix de
  Jessie). Pas d'approbation exigée : on ne peut pas approuver sa propre PR.
- Tags `v*` immuables (ni suppression ni déplacement).
- Sur les 3 dépôts : analyse des secrets avec blocage au push, alertes et correctifs Dependabot.
  `koudmen.github.io` et `.github` : ni force-push ni suppression de `main`.
- Dépôt `koudmen` : merge commit et rebase désactivés, branches supprimées après merge.
- Actions des workflows épinglées par SHA, Dependabot pour les tenir à jour, permissions des
  workflows en lecture seule explicites.
- Reste conseillé, hors de ma portée : exiger la double authentification dans l'organisation
  (Settings › Authentication security) une fois qu'elle est active sur ton compte.

## 2026-12-19 (suite) — étape 1 : MVP

- Feuille de route : étape 1 = Kanban et palette, N sessions parallèles, hooks → états,
  notifications ; critère « usage quotidien sur un projet perso ». Version 0.2.0 à la validation.
  Étape 2 = v1 (koudmen-box, orchestrateur, PR/CI, coûts) → 1.0.0.
- Nouvelles crates : `koudmen-store` (sqlx SQLite, sans macros), `koudmen-agents`
  (`AgentAdapter`, Claude Code, générique). Daemon réorganisé (`daemon`, `pty`, `hook`).
- Protocole v3 : jeton de session, projets, événements poussés, reprise, retrait, hooks.
- Hooks de Claude Code injectés par `claude --settings '<json>'`, conversation fixée par
  `--session-id` (reprise par `--resume`). Vérifié avec le vrai `claude` 2.1.351 :
  `UserPromptSubmit` arrive bien au daemon. `Stop` non observé : **le quota 5 h de
  l'abonnement de Jessie était épuisé** (« You've hit your 5-hour limit »). Essais réels arrêtés
  pour ne pas consommer son quota.
- Interface : Kanban, projets, palette, formulaires, notifications système, reprise et retrait.
- Problème : `sqlx` 0.9 exige `AssertSqlSafe` pour le SQL non littéral (migrations).

## 2026-12-19 (suite) — étape 2a : PR, CI, revue

- Test réel de l'étape 1 reporté par Jessie (paquet de test : `dist/Koudmen-etape1-test_aarch64.dmg`).
- Découpage validé de l'étape 2 : 0.3.0 PR/CI/diff, 0.4.0 coûts et quotas, 0.5.0 orchestrateur,
  1.0.0 koudmen-box.
- PR Dependabot (actions de release en Node 24) reprises en une PR (#13) : leurs branches ne se
  mettaient pas à jour sous la règle « branche à jour ».
- Échec intermittent du test de redémarrage sur le runner macOS : le daemon écoute désormais
  après avoir chargé son état ; les tests gardent le journal du daemon.
- Étape 2a : `koudmen-git` (worktrees déplacés, diff), `koudmen-scm` (`gh`, décision), migration 2
  du stockage (branche de base, PR), protocole v4. Test d'intégration de bout en bout avec un faux
  `gh` et un `origin` nu.
- Jessie absente pour le contrôle visuel : ajout de captures hors écran (`HeadlessAppContext`,
  rendu Metal sans fenêtre, `AppleTextSystem`) dans un test ignoré par défaut. Elles ont révélé
  deux défauts, corrigés : la 6e colonne du Kanban coupée à 1440 px, et une palette trop
  permissive (« rep » trouvait « filtre API Platform ») ; la recherche part maintenant d'un début
  de mot ou des initiales.

## 2026-12-19 (suite) — étape 2b : coûts et quotas

- Format du transcript vérifié sur un vrai fichier local (clés seulement) : `message.usage`
  (`input_tokens`, `output_tokens`, `cache_read_input_tokens`, `cache_creation_input_tokens`),
  jusqu'à 5 lignes par message : dédoublonnage par `message.id`.
- Migration 3 : table `usage`. Hook : `transcript_path` transmis. PTY : position de lecture pour
  la veille du quota (seule la nouvelle sortie est examinée, pas l'historique).
- Tests d'intégration : un faux agent qui affiche « Usage limit reached » passe en attente ; un
  faux transcript donne les bons totaux.

## 2026-12-19 (suite) — étape 2c : orchestrateur

- `koudmen-orchestrator` (`petgraph`) : consigne de découpage, lecture du plan (enveloppe de
  `claude -p --output-format json` ou JSON brut, éventuellement entouré de texte), validation
  (cycles, indices), ordonnancement pur et testé.
- Migration 4 : tables `goal` et `task`. Protocole v5 : objectifs.
- Daemon : découpage en tâche de fond, ordonnanceur dans la veille d'une seconde.
  `--planner` pour les tests. Test d'intégration : plan de 3 tâches, 1 et 3 en parallèle, 2
  après 1, objectif atteint.
- Interface : vue Objectifs (liste, détail, options d'exécution), en-tête du Kanban. Captures
  hors écran : panneau d'options rogné par un titre long, corrigé (`min_w(0)`).
- Pas testé en vrai : le découpage par `claude -p` (crédit Agent SDK de Jessie, à vérifier lors
  du test de l'étape).

## 2026-12-19 (suite) — étape 2d-1 : services de dev (koudmen-box)

- Labo Linux sur le Mac : conteneur Docker Desktop privilégié (arm64), utilisateur `dev` non
  root, `uidmap`, plage subordonnée, cgroup délégué. Koudmen n'utilise pas Docker ; seul le labo.
- Obstacles rencontrés et levés :
  - `libcontainer` crée ses processus par `clone` : `koudmend box-run` tourne avant tout runtime
    tokio, dans un processus mono-thread ;
  - en rootless, `libcontainer` passe par systemd sauf si le chemin de cgroup est absolu : le
    lanceur place le conteneur sous son propre cgroup (délégué par `systemd-run --user --scope
    -p Delegate=yes`, ou à la main dans le labo et la CI) ;
  - l'uid 0 doit être associé : root du conteneur sur un uid subordonné (`newuidmap`),
    utilisateur du service sur l'utilisateur de l'hôte (ses données lui appartiennent) ;
  - deux sessions qui tiraient la même image en même temps se marchaient dessus : tirages
    sérialisés.
- Vérifié dans le labo : Redis et PostgreSQL rootless, deux bases isolées pour deux sessions,
  `DATABASE_URL` reçu par l'agent, arrêt avec la session. Job CI `conteneurs` ajouté.

## 2026-12-19 (suite) — étape 2d-2 : bac à sable de l'agent

- Le PTY lance `koudmend box-run` ; le conteneur hérite du terminal. SIGWINCH ajouté aux signaux
  transmis (redimensionnement). Le `.git` du dépôt est monté (le worktree y renvoie).
- Vérifié dans le labo : l'agent tourne dans le conteneur (nom d'hôte `koudmen`), ne voit pas
  le dossier de données du daemon, voit son worktree, reçoit la saisie, et ce qu'il écrit
  appartient à l'utilisateur de l'hôte.
- Bogue trouvé par la CI x86_64 : `oci-client` rend les couches dans l'ordre de fin de
  téléchargement. Couches remises dans l'ordre du manifeste.
- Pas testé : le vrai `claude` dans un bac à sable (dépend de l'image et de WSL2) — au test de
  Jessie.

## 2026-12-19 (soir) — essais réels sur le Mac

- Vraie session `claude` pilotée par le protocole : question de confiance du dossier non signalée
  (corrigé, `trust_prompt`), tokens de la dernière réponse manqués (corrigé, second relevé).
  Fin de tour par hook, arrêt et reprise de la conversation (`--resume`) : OK.
- Vrai découpage d'objectif (`claude -p --permission-mode plan`) : brouillon avec ses tâches, OK.
- `.dmg` arm64 de la CI : l'app démarre son `koudmend` embarqué, base et jeton (0600) créés.
- Pas vérifié à l'œil : l'écran du Mac n'était pas accessible (captures hors écran à la place).

## 2026-12-19 (nuit) — test de la v1 sur Windows + WSL2

- `dist/v1-test/TESTER-LA-V1.md` absent de ce poste (`dist/` ignoré par Git, resté sur le Mac) :
  parcours reconstitué d'après le README et les points « pas testé » de ce journal.
- Environnement : userns, `/etc/subuid`, cgroup délégué (`systemd-run --user --scope`), `gh`
  connecté, `claude` 2.1.353, `koudmend` identique à l'archive du run 50530518080.
- Installeur NSIS du run : installé dans `%LOCALAPPDATA%\koudmen`, l'interface se lance ;
  port 47321 de WSL2 joignable depuis Windows. Il embarque un `koudmend.exe` jamais lancé.
- Vérifié par le protocole : projet, session `claude` réelle (hooks, tokens, message, diff,
  journal, arrêt, reprise), Postgres rootless (`DATABASE_URL`, réponse du serveur), découpage
  d'objectif par `claude -p`, agent dans le bac à sable (`debian:bookworm-slim`, hôte `koudmen`,
  uid de l'hôte, dossier de données invisible).
- Défauts trouvés et corrigés :
  - Claude Code 2.1.353 demande « Trust this repository? » : non reconnue, session affichée en
    cours alors qu'elle attendait. Formulation ajoutée, comparaison sans blancs ;
  - dialogue « Try the new fullscreen renderer? » au lancement et à la reprise, qui bloque
    l'agent sans hook : tout dialogue « enter to confirm » passe maintenant la session en attente ;
  - dans le bac à sable, « Auto-update failed » à chaque lancement : `DISABLE_AUTOUPDATER=1`.
- Vérifié avec le daemon corrigé : la question de confiance passe la session en attente ;
  `DISABLE_AUTOUPDATER=1` est dans le bundle de l'agent. Le dialogue du rendu plein écran ne
  s'est pas représenté (Claude Code ne le montre qu'un nombre limité de fois) : sa détection
  n'est couverte que par un test unitaire.
- Limite constatée : le `koudmend` monté dans le bac à sable doit pouvoir tourner avec la glibc
  de l'image. Compilé sur Ubuntu (glibc 2.43), ses hooks échouent dans `debian:bookworm-slim`
  (2.36) ; celui de la release passe. À documenter, ou à lier statiquement (musl) plus tard.
- Pas vérifié : contrôle visuel de l'interface, PR et CI (dépôt de test sans remote GitHub).

## 2026-12-19 — publication de la 1.0.0

- Validée par Jessie après les essais sur macOS et Windows + WSL2. Version 1.0.0, CHANGELOG
  regroupé, README mis à jour (liens `releases/latest`). Workflow Release : le `.msi` n'est
  renommé que pour une préversion (`mv` d'un fichier sur lui-même échouait).

## 2026-12-20 — 1.1 : agents et relecteur

- Feuille de route post-v1 inscrite dans `docs/ARCHITECTURE.md` (parité Orchestrator.inc ; pas de
  mobile ; cloud écarté, piste Kubernetes ; aperçu par le navigateur du système).
- Catalogue déclaratif d'agents (`agents.toml`), agent/modèle/effort par session et par tâche,
  `SwitchAgent`, relecteur `[review]`. Protocole v7, migration 5.
- Essai réel : session Gemini CLI (pas connecté sur le Mac : sa connexion est à faire par
  Jessie), question de confiance de Gemini signalée ; passage à Claude Code dans le même worktree
  avec la consigne de reprise. Défaut trouvé : l'heuristique d'inactivité repassait la session
  « en cours » pendant un dialogue (Gemini redessine son écran) ; un dialogue attend maintenant
  une saisie.

## 2026-12-19 (nuit) — test de la 1.1 sous Windows + WSL2

- Environnement : `uidmap`, `gh` et `claude` connectés, systemd utilisateur actif. Seul `claude`
  est installé parmi les agents du catalogue.
- Paquets du run Release 50544242267 (sur `cead10e`) installés : interface Windows, `koudmend`
  dans `~/.local/bin` (glibc 2.34 au plus : passe dans `debian:bookworm`).
- fmt, clippy, `cargo test --workspace`, tests de vrais conteneurs : OK.
- Par le protocole : `ListAgents` (seul `claude` installé), session `claude` en `haiku`/`low`
  (`--model haiku --effort low`, « Haiku 5.5 with low effort »), `SwitchAgent` vers `sonnet` :
  `--resume` du même identifiant, la conversation se souvient de son travail.
- Pas d'autre agent installé : passage à un faux agent sans hooks déclaré dans
  `<data_dir>/agents.toml`, qui pose une question de confiance. Défaut : la consigne de reprise,
  tapée après 1,5 s de silence, répondait à la question de confiance (et la session repassait
  « en cours »). Corrigé : si l'écran montre un dialogue, la consigne attend ta réponse. Test
  d'intégration `prompt_waits_for_the_answer_to_a_dialog`.
## 2026-12-19 (nuit) — test de la 1.1 : veille après relance

- Passage de `claude` à un agent sans hooks dans le même daemon : sa question de confiance n'était
  pas signalée (session « en cours »). La position de lecture de la veille restait celle de la
  sortie de `claude`, plus longue : le début de la nouvelle sortie était sauté. Remise à zéro à
  chaque lancement ; test `dialog_is_seen_after_switching_agent`.
## 2026-12-19 (nuit) — test de la 1.1 : consigne de reprise

- Trois changements d'agent de suite : la consigne reçue contenait trois fois « Tu reprends une
  tâche… Consigne d'origine : ». La consigne de reprise remplaçait la consigne de la session et
  était enveloppée à nouveau. Elle cite maintenant la consigne d'origine (`handoff_prompt`).

## 2026-12-19 (nuit) — test de la 1.1 : Gemini CLI

- Gemini CLI 0.74.1 installé dans WSL2 avec l'accord de Jessie (Node.js 22 dans
  `~/.local/opt/node`, sans sudo). `ListAgents` le voit sans redémarrer le daemon.
- `SwitchAgent` de `claude` vers `gemini` : consigne de reprise passée par `-i`, question de
  confiance de Gemini signalée et maintenue. Défaut : son choix suivant (méthode de connexion,
  « (Use Enter to select) ») repassait la session « en cours ». Reconnu par `pending_choice`.

## 2026-12-19 (nuit) — publication de la 1.1.0

- Test de la 1.1 sous Windows + WSL2 terminé ; correctifs #24 à #27 mergés.
- Gemini CLI : la connexion demande un compte que Jessie n'a pas. Testé jusqu'à l'écran de
  connexion ; Codex et les autres agents non testés. Décision : publier en l'état et demander à
  des collègues équipés de valider (les lignes de commande se corrigent dans `agents.toml`).
- Pas vérifié à l'écran : la pastille « Relecteur » (il faut une PR ; couvert par
  `reviewer_gates_the_merge`). Vu dans l'interface Windows : formulaire « Nouvelle session »
  (Agent, Modèle, Effort), « Changer d'agent », pastille « Claude Code · haiku ».
- Version 1.1.0, tag `v1.1.0`.

## 2026-12-20 — 1.2 : fenêtre de session

- Pendant que le poste Windows teste et publie la 1.1.0, la 1.2 avance sur sa branche ; rien n'est
  mergé sur main avant le tag `v1.1.0`.
- Terminal : sélection (alacritty `Selection`), copie, `EntityInputHandler` pour les touches mortes
  (GPUI ne les donne qu'à un gestionnaire de saisie). À vérifier à l'œil sous Windows (pas de
  double saisie, touches mortes du clavier français).
- Shells du worktree, fichiers, résumé ; épinglage ; sessions hors projet (projet réservé caché,
  la base impose un projet par session). Protocole v8, migration 6.
- Vérifié par le protocole avec le vrai daemon : shell dans le worktree, fichiers, lecture hors
  worktree refusée, session hors projet. Pas vérifié : la saisie réelle au clavier (pas d'accès
  à l'écran du Mac).

## 2026-12-20 — test de la 1.2 sous Windows + WSL2

- Paquets du run Release sur main installés (interface Windows, `koudmend` dans WSL2).
- Tests automatiques et vrais conteneurs : verts.
- Protocole v8 avec le vrai daemon : shell dans le worktree (ouvert, attaché, fermé), fichiers,
  lecture refusée hors du worktree (`..`, chemin absolu, liens symboliques vers l'extérieur),
  épinglage, session hors projet (dossier sous `libre/`, projet réservé caché).
- Session hors projet : le diff montrait l'erreur brute de Git et la tête de session une pastille
  de branche vide. Corrigé (diff vide, refus clair pour la PR, pastille et ligne masquées).

## 2026-12-20 — touches mortes sous Windows

- Saisie réelle (`SendInput`, clavier français) : « ^ e ¨ i » donnait « ^e¨i » dans le terminal et
  les champs, « êï » dans le Bloc-notes. Cause : sous Windows, GPUI n'appelle `TranslateMessage`
  que si l'écouteur de touches laisse passer la touche ; le terminal traitait tout.
- Correctif : une touche qui tape du texte (sans Ctrl ni Alt, ou que GPUI marque
  `prefer_character_input` : touche morte, AltGr) est laissée à la plateforme ; le caractère
  composé revient par `replace_text_in_range`, routé vers la palette, le formulaire ou le
  terminal. Sous Windows seulement : macOS et Linux ne changent pas.

## 2026-12-20 — terminal affiché en double

- Sous Windows, après Terminal 1 → Agent → Terminal 1, chaque caractère s'affichait deux fois
  (le shell, lui, ne recevait la commande qu'une fois). Le flux d'un attachement ne vérifiait
  l'identifiant du terminal qu'à l'arrivée d'octets : resté muet pendant le passage sur Agent,
  il reconnaissait au retour le même identifiant et alimentait l'écran avec le nouveau flux.
  Correctif : un numéro par attachement (`attach_seq`).

## 2026-12-20 — publication de la 1.2.0

- Test de la 1.2 sous Windows + WSL2 terminé ; correctifs #30 (hors projet sans Git), #31
  (touches mortes sous Windows) et #32 (terminal affiché en double) mergés.
- Vérifié dans l'interface Windows, par saisie réelle (`SendInput`) et captures : touches mortes
  (terminal, formulaire, palette), aucune lettre doublée, sélection à la souris puis Ctrl+Maj+C
  (presse-papiers Windows) et Ctrl+Maj+V, onglets « + Terminal », « Terminal N × », « Résumé »,
  « Fichiers », épinglage depuis la palette (★ en tête), « Hors projet » dans le formulaire.
- Pas vérifié : AltGr au vrai clavier, IME, macOS et Linux au clavier.
- Version 1.2.0, tag `v1.2.0`. La 1.3 du Mac (#29) attend le tag.

## 2026-12-20 — 1.3 : CLI, mises à jour, paquets

- CLI dans `koudmend` (les agents tournent avec lui, WSL2 compris) ; tests : client de bout en bout,
  et `task start --wait` avec le faux découpeur.
- Mise à jour par `curl` + SHA-256 (pas de pile TLS ajoutée) ; `koudmend update --check` vérifié
  contre GitHub. Le remplacement de `Koudmen.app` et de l'installeur Windows n'est vérifiable qu'avec
  une release plus récente que l'application installée : à tester à la sortie de la 1.3.
- `.rpm` par `cargo generate-rpm` ; cask Homebrew et manifestes winget générés par
  `packaging/manifests.sh` (testé sur la 1.0.0). Publication du tap et de la PR winget : décision
  de Jessie (nouveau dépôt public, PR chez Microsoft).

## 2026-12-20 — test de la 1.3 sous Windows + WSL2

- Paquets du run Release sur main (333e840) installés : interface Windows, `koudmend` dans WSL2.
  `cargo test --workspace`, vrais conteneurs (daemon, koudmen-box) : verts.
- CLI contre le vrai daemon : `help`, `status`, `agents`, `project add .` (et refus en double),
  `session new --prompt --wait`, `show`, `wait`, `stop`, `resume`, `remove`, `send`, `--json`,
  `task start . … --wait` (découpage, lancement). Sessions de la CLI visibles dans l'interface et
  inversement.
- `session wait --timeout 60` restait bloqué plus de 6 min : la lecture des événements n'avait
  pas d'échéance. Corrigé.

## 2026-12-20 — reprise au repos

- `koudmend session resume` d'une session Claude Code : état « running » alors que Claude attend
  au prompt (une conversation reprise ne repart pas seule, et aucun hook ne le dit avant le
  prochain tour). `session wait` ne revenait donc jamais. Une reprise d'agent à hooks passe en
  WaitingForUser (« Reprise : l'agent attend ta consigne ») ; les agents sans hooks gardent la
  détection d'inactivité.

## 2026-12-20 — message sur une question à choix

- `koudmend session new … --prompt` dans un nouveau dépôt : Claude Code demande la confiance,
  « No, exit » présélectionné. `koudmend send <id> 2` colle « 2 » puis Entrée : « No, exit » est
  validé, la session passe en Failed. Une flèche bas puis Entrée, tapées brutes, marchent.
- Correctif : `SendMessage` est refusé tant que l'annonce d'attente est celle d'un dialogue
  (`koudmen_agents::is_dialog_notice`). Répondre aux dialogues depuis la CLI reste à faire.

## 2026-12-20 — reprise : passer par Running

- Vérifié avec le daemon compilé après #35 : la reprise laissait la session « stopped » (le
  passage Stopped → WaitingForUser est refusé par `can_transition_to`, comme Preparing →
  WaitingForUser), et une seconde reprise lançait un second Claude. Le test de #35 ne couvrait
  que la fonction d'aide. Correctif : `mark_launched` passe par Running, puis au repos ; test
  `resumed_session_really_waits` sur une vraie session.

## 2026-12-20 — envoyer puis attendre

- `koudmend send <id> …` puis `koudmend session wait <id>` : le `wait` revenait en 0,04 s avec
  « attend ton action » du tour précédent (le hook `UserPromptSubmit` n'était pas encore passé).
  Un message envoyé à une session au repos la passe maintenant « en cours » ; le hook `Stop`, ou
  l'inactivité pour les agents sans hooks, la remet au repos.

## 2026-12-20 — dialogue déjà répondu

- Vu en vrai après #36 : session hors projet sans consigne, confiance répondue dans le terminal ;
  l'annonce « confiance » restait (aucun hook avant la première consigne) et `send` était refusé
  pour toujours. Le refus ne vaut plus que si rien n'a été tapé dans le terminal depuis
  l'annonce (`last_input` < `updated_at`, la règle de la veille d'inactivité).

## 2026-12-20 — 1.3.0 : bilan du test sous Windows + WSL2

- Vérifié avec le vrai daemon (paquets du run Release, puis daemon compilé avec les correctifs) :
  CLI complète (`help`, `status`, `agents`, `project add .`, `session new --prompt --wait`,
  `show`, `wait --timeout`, `stop`, `resume`, `remove`, `send`, `task start --wait` jusqu'au
  lancement, `--json`) ; sessions de la CLI dans l'interface et inversement ; `update --check`
  « à jour ».
- Correctifs #34 à #39 : délai de `wait`, reprise au repos (et sa transition), message refusé
  devant une question à choix (sauf réponse déjà tapée), « en cours » dès l'envoi d'un message.
- Pas vérifié : le remplacement réel du daemon par `koudmend update` et la mise à jour de
  l'application, faute de release plus récente (à tester avec la 1.3.1, sans fausse release) ;
  `pr open|merge` par la CLI (dépôt de test sans GitHub) ; `task start --wait` jusqu'à la fin
  (il attend les merges).
- Vu en passant : une session sans consigne ne se reprend pas après un redémarrage du daemon
  (`claude --resume` sans conversation) ; noté dans les limites.

## 2026-12-20 — publication de la 1.3.0

- Tag `v1.3.0`, release stable : 9 fichiers (les 8 habituels et
  `koudmen-1.3.0-1.x86_64.rpm`), toutes les empreintes de `SHA256SUMS.txt` vérifiées.
- `packaging/manifests.sh 1.3.0` : empreintes du cask Homebrew (arm, intel) et du manifeste
  winget (setup.exe) identiques aux fichiers de la release, URL en 200. Ni le tap ni la PR winget
  ne sont publiés : décision de Jessie.
- Paquets 1.3.0 installés sur le poste Windows + WSL2 : `koudmend update --check` dit « à jour »
  (1.3.0 contre 1.3.0), et la barre d'état de l'application n'annonçait rien quand la dernière
  release (1.2.0) était plus ancienne que la version installée.
- À tester avec la 1.3.1 : remplacement réel du daemon par `koudmend update`, mise à jour de
  l'application depuis la barre d'état.
- Page koudmen.github.io encore sur la 1.2.0 (pas demandé dans cette mission).

## 2026-12-20 — 1.4 : machines distantes

- SSH plutôt qu'un daemon ouvert au réseau : tunnel `-L` vers un port local libre, jeton lu par
  `ssh`. Vérifié contre un conteneur Debian avec sshd et `koudmend` (clé de test jetable,
  `KOUDMEN_SSH_CONFIG`) : abonnement, requêtes, tunnel fermé avec le client, hôte injoignable
  signalé. Test ignoré `remote_daemon_over_ssh`.
- `koudmend service install` : unité écrite ; `systemctl` absent du labo, à vérifier sous WSL2.

## 2026-12-20 — test de la 1.4 sous Windows + WSL2

- `moi@hôte:port` accepté par le formulaire mais passé tel quel à `ssh`, qui n'y lit pas de port
  (« Could not resolve hostname 127.0.0.1:2222 ») : le port part maintenant par `-p`
  (`hosts::split`, IPv6 entre crochets). Vérifié par `remote_daemon_over_ssh` avec
  `jessie@127.0.0.1:2222`.

## 2026-12-20 — SIGTERM : arrêt propre du daemon

- `koudmend` n'interceptait que Ctrl+C. `systemctl --user stop|restart koudmend` (service de la
  1.4) et `pkill -x koudmend` envoient SIGTERM : le daemon mourait sur-le-champ, et les services
  de dev (Redis, PostgreSQL), lancés dans leur propre scope systemd, restaient orphelins avec leur
  port. Constaté sous WSL2 avec un Redis de session. SIGTERM suit maintenant le même chemin que
  Ctrl+C : sessions « Arrêtée », services arrêtés, code 0.
- Tests : `sigterm_stops_sessions_cleanly`, et `postgres_per_session` finit par un SIGTERM (il
  laissait deux PostgreSQL derrière lui à chaque passage).

## 2026-12-20 — 1.4.0 : bilan du test sous Windows + WSL2

- Vérifié avec les paquets du run Release et le client OpenSSH de Windows :
  - service systemd : installation, `koudmend status`, retour du daemon après `wsl --shutdown`,
    un seul daemon une fois l'interface lancée, désinstallation sans reste ;
  - machine distante (sshd de test dans WSL2, clé jetable) : ajout par alias et par
    `moi@hôte:port`, pastille « Machine », projets et sessions distants, session créée et terminal
    utilisable, retour sur la machine locale ; hôte injoignable et clé refusée expliqués ; aucun
    `ssh` orphelin après fermeture ou arrêt brutal de l'interface ;
  - 1.2 et 1.3 : onglets, touches mortes, CLI.
- Correctifs #43 à #48 : port SSH, tunnel fermé avec l'interface, erreurs SSH expliquées, refus
  d'installer le service quand un koudmend tient le port, commande de redémarrage, SIGTERM.
- `cargo test --workspace`, vrais conteneurs et `remote_daemon_over_ssh` : verts.
- Pas vérifié : un vrai serveur distant (latence, coupures réseau), `loginctl enable-linger`,
  macOS et Linux comme poste de départ.

## 2026-12-20 — publication de la 1.4.0, mise à jour 1.3.0 → 1.4.0

- Tag `v1.4.0`, release stable : 9 fichiers, empreintes de `SHA256SUMS.txt` vérifiées.
  `packaging/manifests.sh 1.4.0` : empreintes du cask et du manifeste winget identiques aux
  fichiers publiés. Ni le tap ni la PR winget ne sont publiés.
- `koudmend update` (1.3.0 → 1.4.0) : binaire remplacé, identique à celui de la release.
- Interface 1.3.0 : la barre d'état annonce la 1.4.0 ; le clic met à jour le daemon de WSL2,
  télécharge et vérifie l'installeur, puis ouvre l'assistant NSIS complet, qui propose de
  désinstaller. La 1.4.0 finit installée et relancée, mais après sept écrans.
- Correctif : installeur lancé avec `/P /R /NS`. Vérifié avec l'installeur publié : 1.3.0 ouverte
  remplacée par la 1.4.0 et relancée sans question, raccourcis inchangés.

## 2026-12-20 — icône sous Windows

- Windows affichait l'icône système par défaut (fenêtre, barre des tâches, raccourci) : l'icône ne
  servait qu'à l'installeur, `koudmen.exe` n'en contenait pas. `build.rs` embarque
  `assets/icon.ico` (`winresource`) sous le n° 1, celui que GPUI charge pour la fenêtre.

## 2026-12-20 — essai de la 1.4.1 sous Windows

- Clic dans la barre d'état, avec un paquet d'essai numéroté 1.3.9 : 1.4.0 téléchargée, vérifiée,
  installée et relancée en quelques secondes, sans question.
- Icône visible dans la fenêtre et la barre des tâches.
- Piège du poste de test : une application empaquetée (Claude) voit une copie privée de `AppData`
  et de `HKCU`. Un installeur lancé depuis elle n'installe rien pour le reste de Windows ; le
  lancer depuis un terminal ordinaire.
- Avast (CyberCapture) met `setup.exe` et `koudmen.exe`, non signés, dans un bac à sable le temps
  de l'analyse : installeur figé une fois, interface « koudmend injoignable » une autre. Sans
  signature, rien à corriger côté Koudmen ; noté dans les limites.

## 2026-12-20 — 1.5 : aperçu et conversation

- Pas de mode chat headless (le brief impose `claude` interactif dans un PTY) : la vue
  « Conversation » lit le transcript, seulement les lignes `user` et `assistant`.
- Vérifié : adresse locale repérée dans la sortie d'un faux agent (test d'intégration), capture
  réelle d'une page locale par Chrome sur le Mac. Pas vérifié : Chromium dans WSL2.

## 2026-12-20 — publication de la 1.4.1

- 9 fichiers, empreintes vérifiées, manifestes conformes (ni le tap ni la PR winget ne sont publiés).
  Installée pour de bon sur le poste Windows ; daemon mis à jour par `koudmend update`. Site à jour.

## 2026-12-20 — 1.5 adaptée à Windows + WSL2

- Reprise du seul commit propre à la 1.5, écrit sur un Mac. Constats et correctifs sous Windows :
  - pas de navigateur dans WSL2 : l'interface capture avec Edge ou Chrome (`koudmen-capture`), WSL2
    relayant `localhost` (serveurs sur 127.0.0.1, ::1 et 0.0.0.0) ;
  - protocole v9 : après la mise à jour, le daemon 1.4 encore lancé refusait l'interface
    (« injoignable ») ; bouton de redémarrage et `koudmend restart` ;
  - conversation : longs messages coupés, ouverture sur le plus ancien, vide après un redémarrage
    du daemon (transcript retrouvé par l'identifiant de la conversation) ;
  - SSH sans PAM : `systemctl --user` sans `XDG_RUNTIME_DIR`, le daemon quittait son service.
- Vérifié à l'écran avec des paquets du run Release et de vraies sessions Claude Code : serveur
  lancé par l'agent et par un terminal, ouverture dans le navigateur Windows, capture, adresse
  éteinte expliquée, conversation suivie pendant un tour ; redémarrage d'un daemon 1.4.1 dans WSL2
  et sur une machine distante (sshd de test) ; aucun `ssh` orphelin. Vrais conteneurs et
  `remote_daemon_over_ssh` : verts.
- Pas vérifié : capture par Chromium ou Chrome sous Linux (le paquet snap de Chromium a son propre
  `/tmp`), un vrai serveur distant, la 1.5 sur macOS après ces changements.

## 2026-12-20 — publication de la 1.5.0, mise à jour 1.4.1 → 1.5.0

- Tag `v1.5.0`, release stable : 9 fichiers, empreintes vérifiées, manifestes conformes (ni le tap ni
  la PR winget ne sont publiés). Site à jour.
- Clic dans la barre d'état de la 1.4.1 : daemon de WSL2 remplacé (identique à celui de la release),
  installeur passé sans question, Koudmen relancé en 35 s. La 1.5.0 reconnaît l'ancien daemon encore
  lancé ; le bouton le redémarre et l'interface se connecte.
- Avast a de nouveau mis la nouvelle version dans son bac à sable : « koudmend injoignable » pendant
  une à deux minutes, puis relance normale. Seule une signature du binaire l'éviterait.

## 2026-12-20 — wiki

- Wiki utilisateur en français dans `docs/wiki/` (installation, premiers pas, agents, objectifs,
  services, PR/CI, machines distantes, CLI, mises à jour, dépannage, FAQ), recopié dans le wiki
  GitHub par le workflow `Wiki` à chaque merge sur `main` (choix de Jessie : sources relues par PR).
- Le wiki GitHub n'existe qu'après la création manuelle de sa première page ; le workflow échoue
  avec un message explicite tant que ce n'est pas fait.

## 2026-12-20 — feuille de route du mode projet (1.6 à 1.8)

- Cap fixé par Jessie : besoins, docs et maquettes en entrée ; Koudmen écrit plan et fiches, les
  agents développent seuls ; l'humain valide l'avancée et la publication.
- Feuille de route dans `docs/ARCHITECTURE.md` (« 1.6 à 1.8 : le mode projet ») : 1.6 bureau, 1.7
  pilote, 1.8 tableau de bord à distance et publication. Modèle et terrain d'essai : le trio
  bureau/atelier/pilote d'app-erp. Parcours utilisateur cible dans `docs/wiki/Mode-projet.md`.
- Première tâche de la 1.6 : relever le format exact des fiches d'app-erp (`docs/taches/`).

## 2026-12-20 — 1.6 Bureau : lecture des fiches et session bureau

- Relevé du format d'app-erp (`ouroboros-erp/app-erp`, `docs/taches/`) : 339 fiches rangées par
  lot (`<LOT>/NN-slug.md`), en-tête plat `clé: valeur` (`id`, `lot`, `titre`, `modele`, `statut`,
  `depend_de: [ids]`, `point_arret: oui|non`, `sensible`), statuts `a_faire`, `en_cours`,
  `bloquee`, `en_attente`, `faite`, `relue`, `validee`, `abandonnee`. Détail dans
  `docs/ARCHITECTURE.md` (« Format relevé sur app-erp »).
- Choix : ce format est lu tel quel, sans `[projet.format]` ni modification d'app-erp ; le lot
  sert de jalon ; dépendance satisfaite selon la règle du mode PR de son pilote.
- `koudmen_orchestrator::fiches` (lecture, états, consignes), `koudmen_git::tree` (lecture à une
  révision par `git cat-file --batch`), protocole v10, migration 7 (colonnes `fiche` et
  `planning` de `session` au lieu d'une table `fiche`), CLI `koudmend fiche`.
- Essai sur un clone d'app-erp : 338 fiches lues dans `origin/main` (une abandonnée masquée), 336
  faites, `PROD-01-12b` bloquée ; aucune fiche prête aujourd'hui, l'essai de la 1.6 passera donc
  par une session bureau qui publie de nouvelles fiches. L'agent `developpeur` d'app-erp refuse
  toute autre branche qu'`atelier` : les sessions Koudmen reçoivent leur consigne directement.

## 2026-12-20 — 1.6 Bureau : vue Plan et nouveau projet depuis un dossier

- PR #63 mergée (lecture des fiches, session bureau, CLI). Vue Plan en PR à part (#64).
- `koudmend project new` / palette « Nouveau projet depuis un dossier » : copie du dossier dans un
  dépôt neuf (`koudmen_git::init`), `koudmen.toml`, premier commit, `gh repo create --private`
  facultatif, puis session bureau. Essayé avec `exemples/mode-projet/` et un daemon local
  (`-- bash`) : dépôt créé, session « Plan » lancée, plan vide sans erreur.
- Captures de l'interface seulement sous macOS (texte Apple) : la vue Plan reste à regarder à
  l'écran pendant l'essai sur app-erp.

## 2026-12-20 — 1.6 Bureau : essai sur app-erp (Mac) et corrections

- PR #65 mergée. Essai sur le Mac de Jessie, daemon isolé (`KOUDMEN_DATA_DIR` et port à part) :
  338 fiches lues, `fiche start PROD-01-12b` refusé (bloquée), seconde session bureau refusée,
  captures propres (`16-plan.png`). Session bureau réelle (Opus, ~13 min) : une question, puis
  3 fiches M00-L02-26a/b/c et `docs/PLAN.md` ; PR « Plan » ouverte sur app-erp (#119), CI verte,
  non mergée (le superviseur autonome d'app-erp tourne : à mettre en pause avant le merge).
- Défauts trouvés et corrigés : état « attend ton action » figé avec une PR après le rappel
  d'inactivité (`Notification` non traité comme `Stop`, `refresh_pr` ignorait les sessions en
  attente) ; « prête à merger » avant l'enregistrement de la CI ; question vue comme permission ;
  corps de PR = consigne brute ; consigne bureau mal adaptée sans `koudmen.toml` ; décompte des
  abandonnées ; panique sur tube coupé ; `--help`.
- Restent : version affichée 1.5.0 (sera relevée à la publication) ; colonne « Terminé » coupée à
  la taille de fenêtre par défaut (à revoir) ; la vue Plan n'a pas encore été vue avec les vraies
  fiches.

## 2026-12-20 — 1.6 Bureau : fin de l'essai (fiche lancée)

- PR « Plan » #119 d'app-erp mergée par Jessie (superviseur en pause par `/pause`) : Koudmen l'a
  vue en 2 min, session `plan` Done, fiches relues, M00-L02-26a « prête ». Vue Plan regardée à
  l'écran avec les 341 fiches réelles ; « Relire » fonctionne.
- M00-L02-26a lancée (Sonnet, ~9 min, sans question) : commit de 16 fichiers, fiche passée à
  `faite` dans le même commit, rien poussé.
- Corrigé ensuite : état de PR masqué après une reprise (`RESUME_NOTICE` traité comme une
  inactivité), fiche commitée annoncée (`FICHE_DONE_NOTICE`), branche distante supprimée au
  nettoyage, journal « next=Failed » trompeur, titres de session de fiche raccourcis, jalons
  terminés compactés dans la vue Plan, notices en cours en gris.
- PR de la 26a ouverte depuis Koudmen (app-erp #120) : « CI en cours » dès l'ouverture, puis CI
  verte et « Prêt à merger ». Défauts corrigés ensuite : le résumé du connecteur Codex comptait
  comme un commentaire de revue (agent relancé pour rien), et la description reprenait les
  commits de la PR « Plan » (comparaison à `main` local en retard au lieu d'`origin/main`).
- PR #120 mergée par Jessie : Koudmen l'a vue en moins d'une minute, 26a faite, 26b « prête ».
  Bouton « Lancer » de la vue Plan essayé sur la 26b : session ouverte, consigne reçue ; session
  arrêtée et retirée aussitôt (la 26b reste à l'atelier d'app-erp). L'onglet Diff comparait encore
  à `main` local (en retard) : corrigé, comparaison à `origin/<base>`.

## 2026-12-20 — Publication de la 1.6.0 « Bureau »

- Essai sur app-erp réussi de bout en bout (Mac de Jessie, daemon isolé) : session bureau →
  PR « Plan » #119 mergée → fiche M00-L02-26a codée par un agent → PR #120 ouverte par Koudmen,
  CI verte, mergée ; bouton « Lancer » essayé sur la 26b. Défauts trouvés corrigés par #66 à #69.
- Feu vert de Jessie pour publier. Non essayé en vrai : la correction automatique d'une CI rouge.
- Site `koudmen.github.io` : la page affichait déjà la 1.6.0 (son script lit la dernière release
  au chargement), mais sa version et ses liens de secours en HTML restaient en 1.5.0 ; passés en
  1.6.0. Règle ajoutée à CLAUDE.md : le site se met à jour à chaque publication.

## 2026-12-22 — 1.7 « Pilote » : le moteur

- Demande de Jessie : continuer jusqu'à la version finale (fin de la feuille de route : 1.7, 1.8).
- Protocole v11, migration 8. Moteur `src/daemon/pilot.rs`, règles pures et testées dans
  `koudmen_orchestrator::pilote`, réglages `[agent]`, `[pilote]`, `[projet].validation|fusion`.
- Le daemon pousse à la place des agents, et choisit la méthode de merge du projet. `gh pr merge`
  sans `--delete-branch` : dans un worktree, `gh` échouait en voulant repasser sur la base.
- Test d'intégration `pilot_chains_the_fiches` (faux `claude`, faux `gh`, dépôt `origin` nu) : quatre
  fiches sans clic, dont une relance, une question, une CI rouge corrigée et deux jalons validés.
- À faire avant de publier : essai sur app-erp (trois fiches enchaînées, merge par commit de fusion,
  aucun `git push` d'agent). Limite d'usage réelle et dialogues de permission pas encore vus avec le
  vrai `claude`.
- Essai sur app-erp proposé le 22 décembre : Jessie a répondu « pas maintenant ». La 1.7 est mergée
  mais pas publiée tant que l'essai n'a pas eu lieu.
- PR 72 : le job macOS a été annulé trois fois par GitHub, faute de machine libre. Koudmen aurait pris
  cela pour une CI rouge et relancé l'agent pour rien : corrigé (`PullRequest.cancelled`).
  La CI macOS passe sur `macos-15-intel`, le nom du job reste ; la release compile toujours arm64.

## 2026-12-22 — Icône système et arrière-plan

- Demande de Jessie : Koudmen doit apparaître en icône système, pour l'usage en arrière-plan. Fermer
  la fenêtre garde l'application (même vue, abonnement aux événements conservé) ; icône avec résumé,
  « Ouvrir », « Quitter », point rouge quand un agent attend ; instance unique.
- Trouvé en testant : sous Linux, l'application n'affichait aucune fenêtre (`gpui_platform` compilé
  sans `x11` ni `wayland`), y compris le `.deb` publié de la 1.6.0. Corrigé ; la CI et le workflow
  Release installent `libfontconfig-dev`, `libxkbcommon-dev` et `libxkbcommon-x11-dev`.
- Essayé sous Linux (X11 virtuel, zone de notification et notifications simulées par D-Bus) :
  fermer, rouvrir par l'icône, relancer, session en attente annoncée fenêtre fermée, quitter ; sans
  zone de notification, fermer quitte.
- Pas vérifié : Windows et macOS à l'écran (compilés par la CI), Wayland, un vrai bureau KDE ou
  GNOME, la mise à jour en place avec le verrou d'instance.

## 2026-12-22 — Version 1.7.0 « Pilote »

- Jessie : « Continue et publie les versions jusqu'à la 1.8 ». La 1.7.0 part donc sans l'essai sur
  app-erp prévu par `docs/ARCHITECTURE.md` ; le CHANGELOG et le wiki disent que le pilote n'a tourné
  qu'avec un faux agent et un faux GitHub.
- Contenu : pilote (#72), icône système, arrière-plan et fenêtre sous Linux (#73).
- `release.yml` : les deux `.dmg` compilés sur `macos-15-intel` (plus de machine arm64 libre chez
  GitHub ; un tag dont la release échoue ne peut pas être reposé).

## 2026-12-22 — 1.8 « À distance » : tableau de bord et publication

- Issue GitHub par projet piloté, ordres par commentaires, fiche de publication (PR de version, tag
  et release après validation). Le test `pilot_chains_the_fiches` répond à une question et valide un
  jalon par commentaire, ignore celui d'un autre compte, et vérifie la release.
- Limite de GitHub : pas de notification pour ses propres commentaires (option par courriel
  seulement). À revoir si l'essai montre que c'est gênant.

## 2026-12-22 — Version 1.8.0 « À distance »

- Même demande de Jessie que pour la 1.7.0 : publiée sans essai sur app-erp. Testée avec un faux agent
  et un faux GitHub seulement ; aucune vraie issue ni release créée par Koudmen.
- Bandeau du pilote vu à l'écran sous Linux (X11 virtuel, vrai daemon, faux agent) : question,
  « Répondre », « Sur GitHub », « Pause » et « Arrêter » s'affichent bien.
- La CI macOS garde les captures de l'interface (artefact `captures`).

## 2026-12-22 — 1.9, point 1 : fiches sensibles

- Objectif de la 1.9 (Jessie) : remplacer le trio bureau / atelier / pilote d'app-erp. Six manques
  relevés par un audit de la 1.8.0, une PR chacun ; publication après un essai réel sur trois fiches.
- `sensible: oui` était ignoré : la PR d'une fiche de sécurité partait sans validation hors mode
  `chaque-fiche`. Elle est maintenant retenue dans tous les modes (`Fiche::gate`).
- Deux défauts voisins corrigés : le pilote ne demandait pas la validation d'une fiche faite dont
  d'autres dépendent, et valider un jalon validait aussi les fiches retenues d'un autre jalon.
- `pilot_chains_the_fiches` : A est sensible, retenue, puis validée par commentaire.

## 2026-12-23 — 1.9, point 2 : bureau automatique

- Décisions de Jessie : la PR « Plan » du bureau lancé par le pilote est mergée seule par défaut,
  avec un réglage pour l'éviter ; la question d'une fiche bloquée passe par la consigne du bureau.
- Modèle : `debloquer()`, `publier()` et `traiter_reponses()` du superviseur d'app-erp. Comme là-bas, le
  stock compte toutes les fiches à faire, pas seulement celles dont les dépendances sont prêtes.
- Trouvé en chemin : `changed_files` suivait les renommages, donc une PR qui renommait
  `koudmen.toml` n'était pas retenue. Corrigé.
- `pilot_chains_the_fiches` : C est bloquée, le bureau échoue une fois, puis laisse la décision ; la
  réponse par commentaire repasse par lui, arrive dans la branche de C avec son code commencé, et une
  PR du bureau qui sort du plan est retenue. Toujours avec un faux agent et un faux GitHub.
- Vu en CI : le jalon s'annonçait « à valider » pendant qu'une décision était ouverte, ou juste après
  sa réponse. Une décision ouverte retient maintenant son jalon, et un pas du pilote garde le même
  état du bureau du début à la fin.

## 2026-12-23 — 1.9, point 3 : reprise du bureau

- `note_quota` ignorait toute session sans fiche. Le bureau suit maintenant le même chemin que les
  fiches ; le test de bout en bout lui fait atteindre la limite pendant qu'il traite une décision.

## 2026-12-23 — 1.9, point 4 : worktrees

- Choix de Jessie : le dépôt principal et, autour, un worktree par acteur, réutilisé. Mêmes noms que
  dans app-erp (`app-erp-atelier` existe déjà, avec sa pile Docker et ses certificats).
- `sync` poussait `HEAD` : dans un worktree partagé, cela aurait pu être la branche d'une autre
  session. Il pousse maintenant la branche nommée et refuse un worktree qui en a changé.
- Test `fixed_worktree_serves_one_fiche_after_another` : PR retenue, fiche suivante dans le même
  dossier, CI cassée pendant l'attente, retour, validation. Pas encore essayé avec Docker.

## 2026-12-23 — 1.9, point 5 : modèle et effort

- `[agent].modele`, `[agent].effort` et `[projet].effort_bureau`. Les fiches d'app-erp ont toutes un
  modèle et aucune un effort : il suffira de `effort = "medium"`.

## 2026-12-23 — 1.9, point 6 : compte dédié

- Décision de Jessie : second compte gardé par `gh`. D'autres utiliseront GitLab ou Azure DevOps : le
  réglage est un nom de compte, et ce qui est propre à `gh` reste dans `koudmen-scm`.
- `gh auth login` rend actif le compte ajouté : Koudmen refuse de prendre le compte dédié pour le tien.
- Pas encore vu une vraie notification sur un téléphone.

## 2026-12-23 — 1.9 : répétition de l'essai sur app-erp

- Copie locale d'app-erp, daemon isolé, faux agent (`sleep`), aucun accès à GitHub. Vu : fiches lues,
  deux fiches sensibles déjà `faite` demandées avant leurs dépendantes, validation, fiche suivante
  lancée dans `app-erp-atelier`, question commitée, bureau lancé seul dans `app-erp-bureau`.
- Défaut trouvé : `[worktrees].preparation` tournait aussi pour le bureau. Corrigé (PR #79).
- Essai réel, **pas encore fait**, après accord de Jessie et pilote actuel en pause : `atelier` mergé
  et propre ; `koudmen.toml` sur `main` avec `validation = "publication"`, `fiches_par_jour = 3`,
  `bureau_par_jour = 3`, `seuil_fiches = 0`, `fixes = true`, sans `preparation` ; daemon isolé ;
  trois fiches, dont une sensible. Si aucune ne bloque d'elle-même, demander à l'agent d'écrire une
  vraie question. Avant de relancer l'ancien pilote : `main` local avancé sur `origin/main`.

## 2026-12-23 — 1.9, point 6 : le compte dédié ouvre et merge aussi les PR

- Remarque de Jessie pendant l'essai : avec un seul compte, on valide ses propres PR. Le réglage devient
  `[pilote].compte` et couvre les PR. Une application GitHub « Koudmen » (badge bot) serait plus propre
  pour d'autres utilisateurs ; elle demande une clé privée et une installation par organisation.

## 2026-12-23 — 1.9 : essai réel sur app-erp

- Vrai Claude Code, vrai GitHub, pilote d'app-erp en pause, daemon isolé. M00-L03-07b : faite en quatre
  minutes, CI verte, PR mergée seule. `/valider` lu sur le tableau de bord. M00-L02-26d4a : blocage
  demandé à l'agent, qui a trouvé une contradiction réelle dans sa fiche ; le bureau a tranché d'après
  `docs/`, sa PR a été mergée seule, la réponse est revenue à l'agent avec son code non commité intact.
- Défauts trouvés et corrigés : après un redémarrage du daemon, un agent bloqué recevait « Continue » et
  tranchait seul ; un encart de Claude Code (plugin de langage) passait pour une question ; le motif
  affiché demandait de commiter le brouillon d'une fiche qui attend sa réponse.
- `koudmen.toml` changé sur GitHub n'est vu qu'au `git fetch` suivant (cinq minutes au plus).
- Compte dédié : PR 141 ouverte par lui, retenue (sensible), notification reçue sur le téléphone de
  Jessie, `/valider` sur le tableau de bord, puis PR mergée par le compte dédié 50 secondes plus tard.

## 2026-12-23 — Ateliers parallèles

- Jessie veut paralléliser app-erp comme avec son atelier iOS. Une seconde pile Docker ne tient pas sur
  son Mac : le tri se fait donc par l'en-tête des fiches (`couche`, `pile`), avec un dossier par atelier.
- La fiche suivante n'attend plus la CI de la précédente : c'était le plus gros temps mort de l'essai.
- Défaut trouvé par le nouveau test : deux merges au même moment, le second refusé puis retenté dix
  minutes plus tard. Un verrou les met en file.

## 2026-12-23 — Services de dev sur Mac, sans Docker

- Demande de Jessie : lancer Koudmen sur Windows, Linux et macOS sans installer Docker. Linux et WSL2 n'en
  avaient déjà pas besoin ; sur Mac, les services étaient ignorés.
- Choix : le CLI `container` d'Apple plutôt que son paquet Swift (une aide Swift à compiler, signer et
  livrer, avec noyau et image de démarrage). L'installeur d'Apple s'extrait sans droits administrateur,
  et `container system start` accepte `--install-root` et `--app-root`.
- Laissé de côté : le bac à sable de l'agent sur Mac, qui demande un `claude` et un `koudmend` pour
  Linux arm64 et une connexion à part (celle du Mac est dans le trousseau, que Koudmen ne lit pas).
- Essai réel (M1 Pro, macOS 27.2.1, `container` 1.8.0) : moteur téléchargé et démarré par Koudmen, deux
  PostgreSQL et un Redis, données gardées d'un lancement à l'autre, arrêt avec le daemon. Premier service
  prêt en moins de 40 s, téléchargements compris ; un PostgreSQL occupe environ 500 Mo de mémoire.
- Défauts trouvés et corrigés : le moteur tirait l'image pour huit architectures (4 Go au lieu de 0,7) ;
  PostgreSQL ne s'arrêtait pas tant qu'un client restait connecté.

## 2026-12-23 — L'ancien daemon après une mise à jour

- Jessie installe la 1.11.0 et Koudmen semble rester en 1.10 : l'interface est à jour, le daemon non. Elle
  ne proposait de le redémarrer que si le protocole changeait, ce qui n'arrive pas à chaque version.
- Choix : comparer les versions et le signaler dans la barre d'état, sans redémarrer d'office, car cela
  interrompt les agents.
- `koudmend restart` sortait le daemon de son service launchd. Il passe maintenant par `launchctl
  kickstart -k`. Essai réel avec un service à part : même service, nouveau processus, anti-veille gardé.
- Laissé de côté : installer ce service depuis Koudmen (`koudmend service install` reste réservé à Linux).

## 2026-12-24 — Première nuit complète d'app-erp

- Neuf fiches mergées entre minuit et 5 h. Deux relances du bureau à la main ont été nécessaires : trois
  fiches iOS attendaient une décision de Jessie (Xcode) et comptaient dans le stock, au-dessus de
  `seuil_fiches`. Le pilote n'avait plus rien à lancer et ne demandait rien au bureau.
- Choix : `stock` écarte ce que retient une fiche bloquée, dépendances indirectes comprises. Une fiche à
  valider n'est pas « bloquée » : ses suivantes comptent encore, car un point d'arrêt est fait pour arrêter.
- La liste des fichiers d'une PR de plan comparait les deux têtes : une fiche mergée pendant la session du
  bureau y paraissait supprimée. Elle part maintenant du point de départ de la branche.

## 2026-12-26 — Vérification sous Windows et WSL2

- Windows 11 et Ubuntu 24.04 sous WSL2, Rust 1.101 : les défauts trouvés sont tous dans les tests (dossier
  de données partagé par deux tests SIGTERM, journaux du faux `gh` lus entre deux écritures, `sleep` et
  `cat` absents du PATH de Windows).
- Essais réels avec la 1.11.2 publiée : installeur Windows, daemon en service dans WSL2, conteneurs Redis et
  PostgreSQL, bac à sable de l'agent, PR ouverte et suivie par Koudmen sur un dépôt d'essai. Le vrai `claude`
  se lance et sa question de confiance est bien annoncée ; la suite de sa session n'a pas été essayée ici.
- Rust 1.99 est trop ancien pour compiler le projet : `rustup update` d'abord.

## 2026-12-27 — Nouvelle identité

- `assets/` suit maintenant l'arborescence du kit de marque ; une image dessinée par taille remplace la
  réduction d'une grande.
- L'ambre de l'application ne change pas : il veut dire « attend ton action », et le vert est déjà « prêt ».
- Linux garde la pastille en couleurs dans la zone de notification : rien ne dit la couleur de la barre.
- macOS : une image modèle est monochrome, le point rouge y disparaîtrait. L'icône passe donc à la
  pastille quand un agent attend.
- Vérifié : interface lancée sous Linux, code Windows compilé depuis Linux. Pas vu à l'écran : icône
  système sous Windows et macOS, assistants d'installation.

## 2026-12-28 — Démarrer koudmend dans WSL2 depuis l'interface

- Constaté sur un poste Windows : interface mise à jour, `koudmend` resté en 1.6.0 et arrêté, rien pour le
  relancer. Le bouton de mise à jour l'a ensuite remplacé.
- `wsl.rs` : un `wsl.exe` tenu par l'interface lance le daemon s'il ne tourne pas, puis garde WSL allumé.
- Vérifié : script sous Linux avec de faux programmes, code Windows compilé depuis Linux. Pas encore
  essayé sous Windows.

## 2026-12-28 — Rôles intégrés, d'après Ruflo

- Ruflo (3.88.1, code lu, pas essayé) enrichit Claude Code projet par projet. Koudmen fait déjà les équipes en
  parallèle, les worktrees, la relecture et les tokens ; il lui manquait des agents spécialisés.
- Écarté : embarquer Ruflo. Il demande Node.js, ajoute plus de 300 outils MCP, et range sa mémoire dans le
  dossier de travail, donc une par worktree.
- `--agents` plutôt que `--plugin-dir` : pas de fichier à extraire ni à monter dans le bac à sable.
- Pas de rôle relecteur : `[review]` relit déjà chaque PR.
- Essai avec Claude Code 2.1.353 dans WSL2, hors de Koudmen : `koudmen-debogueur` est bien appelé. Un premier
  `Stop` arrive pendant qu'il travaille, le second après son rapport. `SubagentStop` ne convient pas pour
  suivre la fin : Claude Code en envoie aussi pour ses propres agents internes. Pas vu : une demande de
  permission venant d'un rôle (session en mode auto).

## 2026-12-28 — Après une coupure d'internet et une mise à jour

- Coupure de huit heures sur le Mac de Jessie : le pilote a repris seul, sans essai ni quota perdu. Rien à
  changer là.
- Au passage en 1.11.5, l'application a relancé koudmend dans la seconde où `launchctl kickstart -k`
  l'arrêtait. Le service trouvait ensuite son port pris, chaque minute. Choix : l'application passe par le
  service quand il existe. `kickstart` sans `-k` ne touche pas un service déjà lancé (vérifié sur ce Mac).
- Fiche 29a d'app-erp, le 24 : trois essais usés avant la réponse du bureau, donc aucun pour l'erreur de lint
  qui a suivi. Une réponse du bureau vaut maintenant une réponse de Jessie.
- Fiche 29b : ses questions sont sous des sous-titres, que la lecture prenait pour la fin de la section.

## 2026-12-28 — Un plan refusé par le relecteur, oublié 54 minutes

- PR 202 d'app-erp : relecteur passé en une minute, corrections demandées. Le bureau les a faites et indexées,
  puis n'a pas commité, parce que la commande de test lui était refusée. Le pilote l'a cru au travail jusqu'au
  merge à la main. Ses fichiers ont ensuite empêché le bureau de repartir, et l'erreur ne s'affichait
  qu'un instant toutes les dix minutes.
- Le relecteur figé, autre piste envisagée, n'est pas en cause ici ; il a quand même un délai maximal.
- Une fiche refusée par le relecteur ne se valide pas malgré son avis : seulement le plan.
- Fiche 29b : bureau libéré, il a préparé de nouvelles fiches avant de répondre à la question. Le pilote la
  relisait toutes les dix minutes, et elle manquait à la liste pendant ce pas. Corrigé, sans test : il
  faudrait attendre ces dix minutes.

## 2026-12-29 : consigne de reprise perdue

- Après l'installation de la 1.12.0, trois agents repris sont restés immobiles : « Continue là où tu en étais. »
  était dans leur zone de saisie, sans que l'Entrée soit prise. Preuve : la consigne suivante, envoyée à l'un
  d'eux, est partie collée à la première.
- Koudmen redonne l'Entrée tant que le hook `UserPromptSubmit` n'est pas arrivé, cinq fois au plus.

## 2026-12-29 : échecs de CI passés en revue

- PR Dependabot 91 et 92 : deux tests du daemon instables, déjà corrigés par la PR 93. Leurs branches datent
  d'avant ; les mettre à jour suffit.
- Job `conteneurs` de `main`, le 28 : `redis_runs_rootless_and_stops_on_sigterm` a vu le lanceur tué par son
  SIGTERM. Vrai défaut : `box-run` ne bloquait les signaux qu'après `container.start()`, alors que Redis
  répondait déjà. Le conteneur restait orphelin. Ils sont bloqués avant `start()`, après la création.
- Reste possible : un SIGTERM transmis avant que le programme du conteneur ait posé son gestionnaire est
  ignoré par le noyau (processus 1 de son espace de noms). Pas vu, pas traité.

## 2027-01-02 — questions du pilote mises en page

- Captures de Jessie : Markdown brut dans le bandeau du pilote, et deux « Valider » dont on ne voyait pas la
  ligne. `src/markdown.rs` de l'interface (`pulldown-cmark`, sans ses fonctions par défaut), un trait par ligne.
- Le `line_clamp(4)` de ces questions est retiré : GPUI ne compte que les retours à la ligne automatiques, donc
  un long texte n'était pas limité à 4 lignes, mais un paragraphe de la fin pouvait être coupé.
- Même mise en page pour les réponses de l'agent dans la conversation ; les messages tapés et les outils
  restent tels quels. L'adresse d'un lien est écrite après son texte, qui n'est pas cliquable.
