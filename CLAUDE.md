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

**Source de vérité : [`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md)** (document de conception). Cible
visuelle : [`docs/maquette/`](docs/maquette/) (HTML statique ; `session.html` pour l'écran actuel,
`index.html` pour le Kanban de l'étape 1). En cas d'écart, le document l'emporte sur ce fichier.

| Crate | Rôle |
| --- | --- |
| `koudmen-proto` | Messages typés interface ↔ daemon (JSON, une ligne par message), dossier de données, jeton |
| `koudmen-store` | SQLite (`sqlx`, sans macros) : projets, sessions, événements ; migrations par `PRAGMA user_version` |
| `koudmen-agents` | Trait `AgentAdapter` : Claude Code (hooks via `--settings`), catalogue déclaratif `agents.toml` (Codex, Gemini CLI, Aider…), commande générique |
| `koudmen-git` | Worktrees, diff, lecture de fichiers à une révision (CLI `git` ; `gix` plus tard) |
| `koudmen-scm` | PR et CI par le CLI `gh` (aucun jeton manipulé), décision d'état testée |
| `koudmen-orchestrator` | Découpage d'un objectif (consigne, lecture du plan), graphe `petgraph`, ordonnancement ; fiches du mode projet (`fiches`) |
| `koudmen-box` | Conteneurs rootless : `koudmen.toml`, images OCI (`oci-client`), bundles, lanceur `libcontainer` (Linux) |
| `koudmen-daemon` | binaire `koudmend` (tokio) : projets, sessions, worktrees, PTY, hooks, événements |
| `koudmen-app` | binaire `koudmen` : interface GPUI (Kanban, palette, terminal `alacritty_terminal`) |
| `koudmen-capture` | Capture PNG d'une page locale par un navigateur sans fenêtre, profil jetable |
| `koudmen-update` | Dernière release GitHub, téléchargement par `curl`, empreintes `SHA256SUMS.txt` |

Protocole v11, sur une seule adresse TCP locale. Chaque connexion commence par
`Hello { protocol, token }` : le jeton est dans `<data_dir>/token` (0600), créé par le daemon.
`data_dir` : `KOUDMEN_DATA_DIR`, sinon `~/Library/Application Support/Koudmen` (macOS),
`~/.local/share/koudmen` (Linux, WSL2). Sous Windows, l'interface lit le jeton par `wsl.exe`.

- **Commandes** (requête/réponse) : projets (`AddProject`, `NewProject`, `ListProjects`, `RemoveProject`),
  sessions (`CreateSession`, `StopSession`, `ResumeSession`, `RemoveSession`, `ListSessions`).
- **Événements** (`Subscribe`) : `Snapshot`, puis `Session`, `SessionRemoved`, `Projects`.
- **Terminal** (`AttachTerminal`) : octets bruts du PTY (historique rejoué d'abord) ;
  `TerminalInput` / `Resize` en retour. Plusieurs clients ; la session survit à l'interface.
- **PR et CI** (`OpenPr`, `MergePr`, `GetDiff`, `SendMessage`, `GetJournal`) : la branche est
  poussée et la PR ouverte par `gh` ; le daemon relève les PR ouvertes toutes les 60 s et à chaque
  fin de tour, et applique `koudmen_scm::decide` : CI rouge, conflit ou nouveaux commentaires →
  NeedsFix et consigne tapée dans le terminal du worker (une fois par problème) ; CI verte →
  ReadyToMerge ; mergée → Done, worktree et branche locale nettoyés. Les consignes ne partent que
  si l'agent est au repos (PrOpen, ReadyToMerge, NeedsFix).
- **Objectifs** (`CreateGoal`, `PlanGoal`, `UpdateGoal`, `LaunchGoal`, `RemoveGoal`) : le
  découpage tourne en tâche de fond par `claude --output-format json --permission-mode plan -p`
  dans le dépôt (lecture seule, crédit Agent SDK) ; `koudmend --planner CMD` le remplace (tests).
  Une fois lancé, l'ordonnanceur (veille d'une seconde) démarre les tâches dont les dépendances
  sont mergées (session Done), dans la limite du parallélisme de l'objectif et de
  `--max-sessions`. Tables `goal` et `task` (migration 4).
- **Mode projet, 1.6 Bureau** (`ListFiches`, `GetFiche`, `StartFiche`, `StartPlanning`,
  événement `Plan`, `src/daemon/plan.rs`) : fiches = fichiers `.md` de `[projet].fiches`
  (`docs/taches` par défaut) dont l'en-tête YAML plat a un `id`, lues dans `origin/<base>` (sinon
  `<base>`) par `koudmen_git::tree`, au démarrage, à l'ajout du projet, sur `refresh` (après
  `git fetch`) et après chaque merge. Format d'app-erp lu tel quel (lot = jalon, `point_arret`,
  statuts `a_faire`…`validee`, dépendances citées par id, `lot/NN`…) ; `[projet.format]` pour
  d'autres noms. Dépendance satisfaite : `relue`, `validee`, ou `faite` sans `Fiche::gate`. La base
  ne garde que le lien session → fiche (colonnes `fiche`, `planning` de `session`, migration 7).
  `StartFiche` refuse une fiche qui n'est pas prête ; worktree tiré de la référence lue, consigne
  `fiches::fiche_prompt` (l'agent commite sans pousser, passe la fiche à `faite` dans le même
  commit). `StartPlanning` : une session bureau à la fois, titre « Plan », consigne
  `fiches::bureau_prompt` (sources, plan, fiches existantes, sans coder), modèle
  `[projet].modele_bureau` ou `opus` pour Claude Code. CLI `koudmend fiche list|show|start|plan`.
  Interface : vue Plan (`View::Plan`, regroupement dans `src/plan.rs`), projet filtré sinon le
  premier qui a un plan ; jalons en colonnes, faites cachées par défaut. `NewProject` /
  `koudmend project new <nom> --depuis D [--dans P] [--github]` : `koudmen_git::init` copie le
  dossier (maquettes `maquette*`, `mockup*`, `design*` → `docs/maquette`, le reste →
  `docs/besoins` ; cachés, `node_modules`, `target`… ignorés) dans `<P>/<nom>` neuf, écrit
  `koudmen.toml`, `git init -b main` et premier commit ; `gh repo create --private --source
  --push` si demandé ; puis session bureau. Exemple : `exemples/mode-projet/`.
- **Pilote, 1.7** (`Pilot { project_id, action }`, état dans `Plan.pilot`, `src/daemon/pilot.rs`,
  règles pures dans `koudmen_orchestrator::pilote`) : une veille de 2 s enchaîne les fiches des
  projets pilotés (session, `[pilote].test`, PR, corrections, merge). Politique lue dans la branche
  de base (`PlanCache.config`), **jamais dans le worktree** : l'agent pourrait la changer. État en
  JSON dans la table `pilot` (migration 8) : marche, pause, validations, compteurs du jour. Le
  merge exige CI verte ou `test`, relecture bonne si `[review]`, tête locale = tête de la PR
  (`--match-head-commit`), aucun fichier sensible (`pilote::sensitive`), aucune retenue
  (`pilote::hold` ; `Fiche::gate` : point d'arrêt ou `sensible: oui`, retenue dans tous les modes) ;
  valider une fiche lève les retenues. `bypassPermissions` seulement avec un
  bac à sable ; `test` ignoré avec un bac à sable (il tournerait sur l'hôte). `act` garde une seule
  action à la fois par session et ne répète pas une situation déjà traitée (10 min).
- **Tableau de bord et publication, 1.8** (`src/daemon/tableau.rs`, `koudmen_scm::issues`, règles
  pures dans `koudmen_orchestrator::{tableau, publication}`) : `[pilote].tableau` crée une issue par
  projet, relevée toutes les 60 s (`KOUDMEN_TABLEAU_SECS` pour les tests). Tout message de Koudmen
  porte `tableau::MARK` ; un commentaire est enregistré comme lu avant d'être exécuté ; ceux d'un
  autre compte ou modifiés sont ignorés. Fiche `publication:` : point d'arrêt d'office, tag calculé
  au lancement (`PilotState.versions`), release créée seulement si la fiche est dans les fiches
  **validées** de l'état du pilote.
- **Bureau automatique, 1.9** (`pilot.rs`, « Bureau » ; `fiches::{Need, weakened, bureau_writes}`) : le
  pilote lance `start_planning` avec un `Need` (réponse à une décision, question d'une fiche bloquée,
  stock sous `seuil_fiches`), marqué dans `PilotState.bureau`. Essais comptés par objet
  (`PilotState.tries`, deux au plus), plafond `bureau_par_jour`. Sa PR est mergée seule (`plan_auto`)
  si `merge_plan` n'y trouve rien. La réponse arrive dans la branche bloquée par
  `sync::merge_base_into`. Une décision (`PilotQuestion.decision`) se répond par `PilotAction::Answer`.
- **Compte dédié, 1.9** (`[pilote].compte`, `gh_account`) : tableau de bord et PR (ouverture, merge) par
  `koudmen_scm::gh_as` ; jamais de repli sur le compte de l'utilisateur, jamais de jeton en argument
  ni dans un journal. Trois relevés en échec de suite : question « tableau » dans la vue Plan.
- **Worktrees, 1.9** (`[worktrees]`, `src/daemon/slots.rs`, `koudmen_git::worktree::{take, park,
  unpark, copy_ignored}`) : fichiers copiés et commande de préparation avant l'agent ; `fixes` : un
  worktree par acteur, une fiche à la fois ; `[worktrees.ateliers.<nom>]` (1.10) en ajoute, choisis par
  l'en-tête de la fiche (`atelier_of`, `home`). Une session mise de côté (`is_parked`) n'a pas d'agent :
  lui écrire par `tell`, qui la ramène, jamais par `send_message`.
- **Push par le daemon** (`koudmen_git::sync`) : au début de `refresh_pr`, si l'agent est au repos et
  que sa tête locale n'est pas celle de la PR, fetch, merge des commits distants, push sans force.
  Les consignes aux agents disent de commiter sans pousser.
- **Services de dev** (koudmen-box, Linux et WSL2) : `koudmen.toml` du worktree déclare
  `[services.<nom>]` (image, port, env, `scope = "worktree" | "projet"`). La session naît en
  Preparing : images tirées (`oci-client`, plateforme Linux, couches aplaties en cache sous
  `<data_dir>/box/images`), chaque service lancé par `koudmend box-run <bundle> <id> <état>`
  (processus mono-thread, avant tout runtime tokio : `libcontainer` l'exige), attendu sur son
  port, puis l'agent part avec `DATABASE_URL`, `REDIS_URL`, `<NOM>_PORT`. Racine en lecture seule,
  `/tmp` `/run` en tmpfs, données dans `<data_dir>/box/volumes/<conteneur>`. L'utilisateur du
  service (postgres…) est associé à l'utilisateur de l'hôte, le root du conteneur à un uid de
  `/etc/subuid` (`newuidmap`). Réseau de l'hôte, port libre par service. Le conteneur est placé
  dans un sous-cgroup du lanceur, qui doit être délégué : `systemd-run --user --scope
  -p Delegate=yes` quand systemd est là. Services arrêtés (SIGTERM au lanceur) dès que la session
  est terminale. Ailleurs : services ignorés avec un message (`koudmen_box::UNSUPPORTED`).
- **Services de dev sur Mac** (`koudmen-box/src/apple.rs`, puce Apple et macOS 26) : le CLI `container`
  d'Apple, celui du Mac s'il y est, sinon l'installeur d'Apple (version et empreinte épinglées ensemble)
  extrait dans `<data_dir>/box/apple` sans droits administrateur. `container run` au premier plan,
  suivi comme `box-run`, mais arrêté par `container stop` (SIGINT pour PostgreSQL, que ses clients
  retiendraient sinon). Images tirées pour `linux/arm64` seulement : le moteur les prend toutes sinon. Un seul moteur par utilisateur (service launchd
  `com.apple.container.apiserver`), qui survit au daemon. Son relais accepte les connexions avant que le
  service écoute : `apple::answers`. Bac à sable : Linux seulement (`sandbox_supported`).
- **Bac à sable de l'agent** (`[sandbox] image = "…"`, `mounts = ["src:dst[:ro]"]`) : le PTY
  de la session lance `koudmend box-run`, qui lance l'agent dans le conteneur (il hérite du
  terminal ; SIGWINCH, SIGINT, SIGHUP transmis). Montés : worktree et `.git` du dépôt (même
  chemin), `~/.claude`, `~/.claude.json`, `~/.gitconfig`, le binaire `claude` de l'hôte et
  `koudmend` (hooks) en lecture seule sous `/koudmen/bin`, le jeton sous `/koudmen/data`.
  L'agent garde l'uid de l'hôte. Image à base glibc pour exécuter ces binaires.
- **Coûts et quotas** : chaque hook transmet le chemin du transcript de Claude Code ; à chaque
  fin de tour ou notification, le daemon y additionne les tokens (un message par identifiant,
  dernière ligne retenue) et les range dans la table `usage` (décompte « abonnement »). La sortie
  de chaque agent est surveillée : une annonce de limite d'usage passe la session en
  WaitingForUser avec le message (`koudmen_agents::quota_notice`). Koudmen lit le transcript,
  jamais les identifiants.
- **Agents** (`ListAgents`, `SwitchAgent`) : catalogue `crates/koudmen-agents/src/agents.toml`
  (programme, arguments de consigne, de modèle, d'effort, de reprise ; `{}` remplacé par la
  valeur), complété ou remplacé par `<data_dir>/agents.toml`. Sans argument de consigne, le daemon
  la tape une fois l'agent prêt (1,5 s sans sortie). Agent, modèle et effort par session
  (`CreateSession`) et par tâche (`Task`), migration 5. `SwitchAgent` : même agent → arrêt et
  reprise de la conversation avec les nouveaux réglages ; autre agent → relancé dans le même
  worktree avec une consigne de reprise. Seuls `claude` et `gemini` sont vérifiés avec le vrai
  binaire (`verified`). Les agents sans hooks : inactivité, et dialogues (confiance, choix)
  détectés dans la sortie, qui restent en attente jusqu'à une saisie.
- **Rôles** (`koudmen-agents/src/roles.toml`) : sous-agents passés à Claude Code par `--agents` (JSON,
  valable en bac à sable sans rien monter), au lancement comme à la reprise ; `[agent].roles = false` du
  worktree les retire. Un sous-agent tourne en arrière-plan : `koudmend hook` tait un `Stop` tant que
  `background_tasks` en contient un. Ses tokens sont dans `<transcript>/subagents/*.jsonl`.
- **Fenêtre de session** : `OpenShell`/`CloseShell` ouvrent des shells (`$SHELL -l`, dans le
  worktree, avec les variables des services) d'identifiant `<session>:<n>`, joints par
  `AttachTerminal` ; tués quand la session est Done ou retirée (shell sur l'hôte, même avec un bac
  à sable). `ListFiles` (`git ls-files -co --exclude-standard`, sinon parcours du dossier) et
  `ReadFile` (chemin relatif sans `..`, dans le worktree, 512 Kio, texte). L'interface : onglets
  Agent / Terminal N au-dessus du terminal ; Résumé, Diff, Fichiers, Journal à droite. Terminal :
  sélection à la souris (alacritty), copie Cmd+C ou Ctrl+Maj+C, saisie composée (touches mortes,
  IME) par `EntityInputHandler` de GPUI.
- **Épinglage et hors projet** : `PinProject`, `PinSession` (migration 6). Sessions hors projet :
  projet réservé `FREE_PROJECT` (`_libre`, caché de `projects()`), créé au premier usage ; chaque
  session a son dossier vide `<data_dir>/libre/<slug>`, sans Git ni PR ; retirée, son dossier
  reste s'il n'est pas vide.
- **CLI** (`koudmend status|agents|project|session|send|pr|task|fiche|pilot|update`, `src/cli.rs`) : client
  du daemon par le même protocole (jeton du dossier de données), `--json`, `--addr`. Projet « . » :
  celui du dossier courant (dépôt ou worktree), « libre » : hors projet. `session new --wait` et
  `session wait` suivent les événements jusqu'à un état où l'agent n'avance plus seul ;
  `task start --wait` découpe, lance et attend la fin de l'objectif. Vit dans `koudmend` parce que
  les agents tournent là où il tourne (WSL2 sous Windows).
  `session wait --timeout S` rend la main à l'échéance. `SendMessage` (donc `send`) est refusé
  tant que l'agent attend un choix dans son terminal (`koudmen_agents::is_dialog_notice`, demandes
  de permission comprises) : Entrée y validerait l'option par défaut. Une question
  (`AskUserQuestion`) s'annonce `QUESTION_NOTICE` et accepte une réponse. Avec une PR, la fin de
  tour comme le rappel d'inactivité de Claude Code et l'attente après reprise (`is_idle_notice`)
  relancent le relevé de la PR ; une fiche passée à `faite` dans HEAD s'annonce
  `FICHE_DONE_NOTICE` ; la branche distante est supprimée au nettoyage d'une PR mergée ; une PR neuve sans vérification reste « CI en cours » `koudmen_scm::CI_GRACE_SECS` (3 min).
- **Aperçu et conversation** : la sortie de l'agent et des shells est examinée
  (`koudmen_agents::local_urls`) ; les adresses locales (localhost, 127.0.0.1, 0.0.0.0) vont dans
  `SessionSummary.previews` (5 dernières). `Screenshot` : capture PNG (base64) par Chromium ou
  Chrome sans fenêtre, côté daemon, adresses locales seulement. Sous Windows, pour le daemon de
  WSL2, l'interface capture elle-même avec Edge ou Chrome (`koudmen_capture::windows_browser`) :
  WSL2 relaie `localhost`, et n'a en général pas de navigateur. `GetConversation` : messages
  `user`/`assistant`/outils lus dans le transcript de Claude Code (`transcript_messages`), sans
  changer de mode : `claude` reste interactif dans son PTY (pas de `stream-json`).
- **Arrière-plan** (`src/background.rs`, `tray.rs`, `instance.rs` de l'interface) : la vue
  `Koudmen` survit à sa fenêtre (`QuitMode::Explicit`) ; `background::show` la remet dans une
  nouvelle. Icône système : `tray-icon` (Windows, macOS, sur le fil de l'interface), `ksni` (Linux,
  D-Bus, sans GTK). Image : symbole clair ou foncé selon la barre des tâches (Windows, registre relu
  toutes les 5 s), image modèle ou pastille avec point rouge (macOS), pastille (Linux, barre de
  couleur inconnue). Sans icône visible, fermer la fenêtre quitte. Instance unique par adresse de
  daemon : verrou `interface*.lock` et port local `interface*.port` du dossier de données ; une
  interface de développement lancée pendant que l'installée tourne montre donc l'installée (la
  quitter, ou changer `KOUDMEN_ADDR` ou `KOUDMEN_DATA_DIR`). La mise à jour rend le verrou avant de
  relancer.
- **Hôtes distants** : l'interface joint le daemon d'une autre machine Linux par SSH
  (`Client::ssh`) : tunnel `ssh -T -L <port libre>:127.0.0.1:47321 … 'cat > /dev/null'` (entrée
  standard en tube : ssh s'arrête avec l'interface, même plantée ; `Client::close` au changement
  de machine ; échec expliqué par la dernière ligne d'erreur de ssh, clé refusée jamais réessayée
  seule, autres échecs réessayés de plus en plus espacés jusqu'à 30 s), jeton lu par `ssh … cat`,
  `BatchMode=yes` (clé ou agent SSH, jamais de mot de passe), port de `moi@hôte:port` passé par
  `-p` (`hosts::split`), `KOUDMEN_SSH_CONFIG` pour un
  fichier de configuration à part. Le daemon distant n'écoute toujours que sur `127.0.0.1`.
  Machines connues et machine courante dans le dossier de données de l'interface (`hosts`,
  `host`), choix par la palette ou la pastille « Machine ». `koudmend service install` : service
  systemd utilisateur (plus `loginctl enable-linger` sur un serveur).
- **Mises à jour** : l'interface lit `releases/latest` au lancement ; un clic télécharge
  l'installeur (empreinte vérifiée), remplace `Koudmen.app` (macOS) ou l'AppImage, ou lance le
  `setup.exe /P /R /NS` (sans question, relance) après `koudmend update` dans WSL2 ; sinon, ouvre la page de la release.
  `koudmend update` remplace le binaire du daemon (Linux x86_64), à redémarrer par
  `koudmend restart` (service systemd, sinon SIGTERM au daemon trouvé par `ps` puis relance avec
  les mêmes arguments ; ne passe pas par le protocole). Quand le protocole change, l'interface
  reconnaît l'ancien daemon à son refus du salut (`client::protocol_gap`, ne pas changer ce
  message) et propose un bouton qui lance `koudmend update` puis `koudmend restart`.
- **Paquets** : `.rpm` par `cargo generate-rpm` (métadonnées dans `crates/koudmen-app/Cargo.toml`) ;
  `packaging/manifests.sh <version>` remplit le cask Homebrew et les manifestes winget depuis
  `SHA256SUMS.txt` d'une release (à publier dans `Koudmen/homebrew-tap` et `microsoft/winget-pkgs`).
- **Relecteur** (`[review]` de `koudmen.toml`, `ReviewSession`) : à chaque nouveau commit de tête
  d'une PR, `claude --output-format json --permission-mode plan -p` relit le diff (consigne
  `koudmen_orchestrator::review_prompt`, verdict `VERDICT: OK|CORRECTIONS`). Tant que la
  relecture tourne, la PR n'est pas « prête » ; des corrections passent la session en NeedsFix et
  partent au worker. `koudmend --reviewer CMD` le remplace (tests).
- **Hooks** : Claude Code est lancé avec `--settings` (hooks `UserPromptSubmit`, `PreToolUse`,
  `PostToolUse`, `Notification`, `Stop`) qui appellent `koudmend hook --addr A <session>` ; le
  daemon passe la session en Running ⇄ WaitingForUser. Agents sans hooks : inactivité > 30 s.

Session : `git worktree add -b koudmen/<slug> <repo>/../.koudmen-worktrees/<slug> <base>`, agent
dans un PTY (`portable-pty`), conversation Claude identifiée par `--session-id` et reprise par
`--resume`. Done (code 0), Failed (sinon), Stopped (à la demande ou au redémarrage du daemon,
reprenable ; reprise d'un agent à hooks : WaitingForUser, il attend une consigne). `RemoveSession` retire le worktree sans `--force` (refus si modifications non
commitées) et garde la branche. Au plus `--max-sessions` (4) sessions actives.

L'agent est celui du projet (`claude` par défaut). `koudmend [--addr ADDR] [--max-sessions N]
[--version] [-- commande args…]` : après `--`, une commande imposée à toutes les sessions (tests). Le daemon complète le PATH des agents (`~/.local/bin`, `/opt/homebrew/bin`…) car,
lancé depuis un menu, il n'hérite que d'un PATH minimal.

Paquets (cargo-packager, config dans `crates/koudmen-app/Cargo.toml`) : `koudmend` est livré avec
`koudmen` ; sous macOS et Linux l'interface le lance s'il ne répond pas. Sous Windows, le daemon
tourne dans WSL2 (archive `koudmend-x86_64-unknown-linux-gnu.tar.gz`) ; l'interface l'y lance par
`wsl.exe` (`src/wsl.rs`) et garde ce processus ouvert, sans quoi WSL s'éteint.

À venir, d'après `docs/ARCHITECTURE.md` (ne pas implémenter avant l'étape concernée) :
mode projet (1.6 bureau publiée ; 1.7 pilote, 1.8 tableau de bord et publication, 1.9 bureau
automatique ; essayées sur app-erp avec le vrai `claude` et le vrai GitHub, sauf la publication) ;
réseau isolé par `pasta` (sortie restreinte du bac à sable), `koudmen-scm` (`octocrab`,
Azure DevOps), agent relecteur avant PR. Le document nomme la crate
du daemon `koudmend` ; ici c'est `koudmen-daemon`, binaire `koudmend`.

Écarts connus avec le document : TCP local avec jeton partout (pas de socket Unix sous Linux) ;
conteneurs sur le réseau de l'hôte (pas encore `pasta`), couches aplaties sans overlay, pas de
seccomp ;
GitHub par le CLI `gh` (pas `octocrab`), Azure DevOps pas encore pris en charge ;
Inter et JetBrains Mono ne sont pas embarquées (polices du système) ; `koudmen-git` (`gix`) pas
encore extrait, le CLI `git` suffit aux worktrees.

Look (maquette) : thème sombre dense, texte de base 13 px. Fond `#0E1013`, barres et colonne
`#111317`, panneaux `#15181D`, bordures `#262A31`, contrôles `#1B1F25` bordés de `#2E333B`,
sélection `#1F242B`, terminal `#0A0C0E`, texte `#E6E8EB`, secondaire `#9BA3AE`, accent `#F5A524`.
Constantes dans `crates/koudmen-app/src/theme.rs`. Logo et icônes : `assets/` (voir son README et la
charte) ; l'ambre reste la couleur des actions dans l'application, le vert de la charte celle du logo. États : bleu `#5B9DFF` en cours, ambre attend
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
- **Labo Linux pour koudmen-box** (depuis un Mac) : un conteneur Docker Desktop privilégié sert
  seulement de machine Linux de test, en utilisateur non root, avec `uidmap`, une plage
  subordonnée et un cgroup délégué (voir le job `conteneurs` de la CI pour la recette). Les tests
  de vrais conteneurs sont ignorés par défaut : `KOUDMEND=target/debug/koudmend cargo test -p
  koudmen-box --test linux -- --ignored` et `cargo test -p koudmen-daemon --test daemon --
  --ignored`.
- **Captures de l'interface** (sans écran, sans daemon, état de démonstration) :
  `cargo test -p koudmen-app snapshots -- --ignored` écrit des PNG dans `target/snapshots/`
  (macOS : rendu Metal hors écran). À regarder après toute modification visuelle.
- **Linux** : GPUI demande les paquets listés dans `.github/workflows/ci.yml`, et ses fonctionnalités
  `x11` et `wayland` : sans elles, l'application compile et tourne, mais sans fenêtre.
- **macOS** : Xcode suffit. `gpui_platform` a la fonctionnalité `runtime_shaders` : les shaders
  Metal sont compilés au lancement, pas besoin du Metal Toolchain au build (ni en CI).

## Sécurité du dépôt (réglages GitHub, à ne pas défaire)

- **`main` protégée** (ruleset « Protection de main ») : PR obligatoire, merge en squash
  seulement, CI verte sur les 3 OS et branche à jour (`gh pr update-branch`), discussions résolues,
  historique linéaire, ni force-push ni suppression. Aucune approbation exigée (développeur seul).
  Les administrateurs de l'organisation peuvent contourner la règle : ne pas s'en servir pour
  pousser directement, et ne jamais merger avec `--admin`.
- **Tags `v*` immuables** : un tag de release ne se supprime ni ne se déplace. Pour corriger une
  release, publier une nouvelle version.
- Analyse des secrets avec blocage au push, alertes et correctifs Dependabot (3 dépôts).
- Actions des workflows **épinglées par SHA** (`@<sha> # vN`), mises à jour par Dependabot
  (`.github/dependabot.yml`). Une nouvelle action s'ajoute épinglée. Workflows en lecture seule
  par défaut (`permissions: contents: read`).
- `koudmen.github.io` et `.github` : ni force-push ni suppression de `main` (pushes directs permis).
- Si le nom d'un job de CI change, mettre à jour les vérifications exigées du ruleset, sinon plus
  aucune PR ne peut être mergée.

## Conventions

- Commits en français, à l'impératif. Une branche et une PR par incrément, merge en squash quand
  la CI est verte.
- fmt, clippy `-D warnings` et tests passent avant chaque push.
- Pas d'`unwrap()` hors tests sur un chemin faillible ; tout `unsafe` est justifié en commentaire.
- Aucun secret dans le repo.
- Journal de bord : `docs/JOURNAL.md` (à reprendre en cas d'interruption).
- **Publication d'une version** : PR de version (Cargo, CHANGELOG, README, wiki, CLAUDE.md), tag
  `v*` posé par Jessie, workflow Release, puis **site `koudmen.github.io` mis à jour dans la
  foulée** : version et liens de secours de `index.html` (le script de la page les remplace au
  chargement par ceux de la dernière release, mais pas si l'API GitHub échoue), et texte des
  fonctionnalités si la version en ajoute. Site, téléchargements et wiki montrent la même version.
- Wiki utilisateur : source dans `docs/wiki/` (pages en français, liens `[texte](Nom-de-page)`),
  recopiée dans le wiki GitHub par `.github/workflows/wiki.yml` au merge sur `main`. Ne pas
  éditer le wiki en ligne (écrasé) ; mettre à jour la page concernée avec chaque changement visible.
