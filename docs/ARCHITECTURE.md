# Koudmen — orchestrateur d’agents de code en Rust

Document de conception, 19 décembre 2026. Source de vérité : ce fichier. Les schémas (images) portent encore l'ancien nom de travail « Forge ».

## Vision et objectifs

Koudmen est une application de bureau 100 % Rust qui pilote plusieurs agents de code en parallèle, chacun dans son worktree Git et, si besoin, dans son conteneur, de la tâche jusqu’à la PR mergée. Elle reprend le modèle d’[Orchestrator.inc](https://github.com/OrchestratorInc/agent-orchestrator) (daemon Go + interface JS) sans Electron, sans Chromium embarqué et sans Docker.

Objectifs mesurables :

- **Empreinte** : moins de 150 Mo de RAM pour l’interface et le daemon avec 10 sessions ouvertes (hors agents eux-mêmes).
- **Démarrage** : fenêtre affichée en moins de 500 ms.
- **Un seul binaire** par plateforme, plus un daemon Linux qui tourne dans WSL2 sous Windows.
- **Conteneurs sans Docker** : isolation des agents et services de dev (PostgreSQL, Redis) via un runtime OCI en Rust, sans démon root.
- **Local d’abord** : le code ne quitte jamais la machine ; pas de mode cloud en v1.

Hors périmètre v1 : applis mobiles, workers hébergés, construction d’images OCI (on consomme des images existantes).

## Fonctionnalités détaillées

Koudmen reprend les six fonctions cœur d’Orchestrator.inc et en ajoute deux : les conteneurs et le suivi des coûts.

| Fonction | Ce que fait Koudmen | Version |
| --- | --- | --- |
| Projets | Dépôt Git local, branche de base, commande de test, agent par défaut, fichier `koudmen.toml` versionné | MVP |
| Agent orchestrateur | Reçoit un objectif, le découpe en tâches avec dépendances, lance un worker par tâche, ne sollicite l’humain qu’aux points de décision | v1 |
| Workers | Un agent (Claude Code par défaut, Codex, Aider, opencode) par tâche, dans son worktree `koudmen/<tâche>`, dans un PTY | MVP |
| Terminaux intégrés | Terminal par session rendu par le GPU, saisie directe, prise de contrôle manuelle à tout moment | MVP |
| Tableau Kanban | Colonnes calculées : En cours, Attend ton action, En revue, CI en échec, Prêt à merger, Terminé | MVP |
| Diff et revue | Diff par worktree, commentaires ligne à ligne renvoyés au worker, agent relecteur optionnel | v1 |
| Boucle CI et PR | Création de PR (GitHub, Azure DevOps), échecs CI, commentaires de revue et conflits renvoyés au worker propriétaire de la branche | v1 |
| Conteneurs | Bac à sable par worker et services de dev déclarés dans `koudmen.toml`, sans Docker (section suivante) | v1 |
| Notifications | Notification système et icône de barre des tâches quand un agent attend une validation | MVP |
| Coûts et quotas | Tokens et durée par session, alerte avant d’épuiser le quota de l’abonnement ou le crédit Agent SDK | v1 |
| Palette de commandes | `Ctrl+K` pour tout : nouvelle tâche, basculer de session, merger, arrêter un agent | MVP |

### Parcours type

1. Tu écris un objectif : « Ajouter un endpoint d’export CSV des devis ».
2. L’orchestrateur propose 3 tâches (entité + migration, endpoint, tests) ; tu valides ou tu ajustes.
3. Koudmen crée 3 worktrees, démarre leurs conteneurs, lance 3 workers Claude Code.
4. Un worker demande une permission : la carte passe dans « Attend ton action », tu réponds depuis la carte ou le terminal.
5. Chaque worker pousse sa branche et ouvre sa PR ; si la CI échoue, le log est renvoyé au worker, qui corrige.
6. Tu relis le diff, tu merges ; Koudmen supprime le worktree et arrête le conteneur.

## Conteneurs sans Docker

Koudmen embarque son propre moteur de conteneurs, `koudmen-box`, bâti sur [libcontainer](https://github.com/youki-dev/youki) (la bibliothèque du runtime OCI youki, écrit en Rust). Pas de démon root, pas de Docker Desktop : chaque conteneur est un processus enfant du daemon Koudmen, en mode rootless.

### Briques

| Besoin | Solution | Crate ou outil |
| --- | --- | --- |
| Lancer un conteneur OCI | Namespaces + cgroups v2 + seccomp, rootless | `libcontainer` (youki) |
| Récupérer des images | Pull depuis Docker Hub, GHCR ou un registre privé (Harbor, ACR) | `oci-client` |
| Système de fichiers | Couches décompressées en cache, montage overlay rootless (noyau ≥ 5.11) | `tar`, `flate2`, `zstd`, appels `mount` |
| Réseau | Réseau utilisateur sans root, ports publiés sur l’hôte | `pasta` (passt) en sous-processus |
| Volumes | Le worktree monté en lecture/écriture, caches partagés (cargo, composer, npm) | bind mounts |
| Description | Section `[services]` et `[sandbox]` de `koudmen.toml`, proche de Compose | `serde` + `toml` |

### Deux usages

- **Bac à sable d’agent** : le worker Claude Code tourne dans un conteneur qui ne voit que son worktree. Un `rm -rf` ou un `composer install` malveillant ne touche pas le reste de la machine.
- **Services de dev** : PostgreSQL 16, Redis, Mailpit… démarrés à la demande, un jeu par worktree, avec ports attribués automatiquement. Utile pour l’api master : chaque worker a sa base et ses migrations isolées.

Exemple de `koudmen.toml` :

```toml
[sandbox]
image = "ghcr.io/koudmen/dev-php:8.4"
mounts = ["~/.composer/cache:/root/.composer/cache"]
network = "restricted"   # sortie limitée aux registres et à l'API Anthropic

[services.postgres]
image = "postgres:16"
env = { POSTGRES_PASSWORD = "dev" }
port = 5432               # Koudmen publie un port libre et l'injecte en DATABASE_URL

[services.redis]
image = "redis:7"
```

### Plateformes

- **Linux** : natif.
- **Windows** : le daemon tourne dans WSL2, qui fournit le noyau Linux ; l’interface Windows lui parle en TCP local. C’est déjà là que vivent tes projets, donc aucun aller-retour de fichiers.
- **macOS** : pas de noyau Linux ; services de dev par le moteur de conteneurs d’Apple (`container`, une VM légère par conteneur), téléchargé au premier service ; puce Apple et macOS 26 requis. Bac à sable de l’agent : pas encore (il faut un `claude` et un `koudmend` pour Linux, et la connexion de Claude Code est dans le trousseau du Mac).

### Limites assumées

- Pas de `build` d’image en v1 : on utilise des images existantes, plus un script `setup` lancé au premier démarrage.
- Pas de compatibilité totale avec `docker-compose.yml` : un import des champs courants (image, env, ports, volumes) suffit.
- Un service qui exige `--privileged` ne tournera pas en rootless.

## Architecture

Koudmen sépare une interface GPUI légère d’un daemon `koudmend` qui fait tout le travail ; fermer la fenêtre n’arrête pas les agents.

![Architecture](img/architecture.png)

Les cadres pointillés sont des processus ou services externes ; `koudmen-box` est la brique qui remplace Docker.

### Crates du workspace

| Crate | Rôle | Dépendances clés |
| --- | --- | --- |
| `koudmen-app` | Application de bureau : Kanban, terminaux, diff, palette | `gpui`, `alacritty_terminal` |
| `koudmen-proto` | Messages typés entre interface et daemon, versionnés | `serde`, `tokio-util` |
| `koudmend` | Binaire du daemon, boucle événementielle, API locale | `tokio`, `tracing` |
| `koudmen-agents` | Trait `AgentAdapter` + un adaptateur par agent (Claude Code, Codex, Aider) | `portable-pty` |
| `koudmen-orchestrator` | Découpage en tâches, graphe de dépendances, planification | `petgraph` |
| `koudmen-git` | Worktrees, branches, diff, détection de conflits | `gix` |
| `koudmen-box` | Runtime de conteneurs rootless, images, réseau, services | `libcontainer`, `oci-client` |
| `koudmen-scm` | PR, statuts CI, commentaires de revue | `octocrab`, `reqwest` (Azure DevOps) |
| `koudmen-store` | Projets, tâches, sessions, événements, coûts | `sqlx` (SQLite) |

### Protocole interface ↔ daemon

- **Commandes** (requête/réponse) : créer une tâche, démarrer ou arrêter un worker, merger, envoyer une saisie.
- **Flux d’événements** : changements d’état, nouveaux commentaires, résultats CI ; l’interface s’abonne par projet.
- **Flux terminal** : octets bruts du PTY sur un canal séparé, pour ne pas bloquer les événements.
- Le daemon est la seule source de vérité : l’interface peut planter ou redémarrer sans perte.

## Machine à états et modèle de données

Chaque session suit une machine à états tenue par le daemon ; les colonnes du Kanban en sont une simple projection.

![Machine à états](img/machine-a-etats.png)

Depuis n’importe quel état, une session peut passer en Arrêtée (action manuelle) ou en Erreur (agent ou conteneur planté), puis reprendre là où elle s’était arrêtée.

### Détection de l’état

- **Claude Code** : hooks `Notification`, `Stop` et `PreToolUse` configurés par Koudmen dans le worktree, qui écrivent sur la socket du daemon.
- **Mode headless** : événements `stream-json`, lus ligne à ligne.
- **Autres agents** : heuristiques sur la sortie du PTY (invite d’approbation, inactivité > 30 s).
- **PR et CI** : webhooks si disponibles, sinon interrogation toutes les 60 s.

### Modèle de données (SQLite)

| Table | Champs principaux |
| --- | --- |
| `project` | id, nom, chemin du dépôt, branche de base, agent par défaut, forge distante |
| `goal` | id, projet, texte, statut, créé le |
| `task` | id, objectif, titre, consigne, dépend de, ordre |
| `session` | id, tâche, agent, mode, état, worktree, branche, PR, conteneur, démarrée le |
| `event` | id, session, type, contenu JSON, horodatage |
| `container` | id, session ou projet, image, rôle (sandbox/service), ports, état |
| `usage` | session, tokens entrée/sortie, durée, décompte (abonnement, crédit SDK, API) |

## Sécurité, abonnement Claude et coûts

Koudmen lance toujours le binaire officiel `claude` connecté à ton compte ; il ne lit ni ne réutilise jamais le jeton OAuth, ce qu’interdisent les [conditions de Claude Code](https://code.claude.com/docs/en/legal-and-compliance).

### Deux modes de pilotage

| Mode | Comment | Décompte | Usage |
| --- | --- | --- | --- |
| Interactif | `claude` dans un PTY, état lu via les hooks de Claude Code | Quota de l’abonnement (à confirmer à l’usage) | Par défaut, sessions que tu suis |
| Headless | `claude -p --output-format stream-json` | Crédit mensuel Agent SDK (depuis le 15 juin 2026) | Orchestrateur, relecteur, tâches de fond |
| Clé API | Variable `ANTHROPIC_API_KEY` par projet | Facturation Console | Projets Dentego partagés |

### Règles de sécurité

- **Secrets** : clés API et jetons GitHub/Azure DevOps dans le trousseau du système (crate `keyring`), jamais dans `koudmen.toml`.
- **Réseau des bacs à sable** : sortie limitée par défaut aux registres de paquets, à GitHub et à l’API Anthropic.
- **Permissions des agents** : Koudmen transmet les demandes d’autorisation de Claude Code à l’interface ; aucun mode « tout accepter » par défaut.
- **Projets Dentego** : pas de données patients dans les conteneurs de dev ; jeux de données anonymisés uniquement.
- **Daemon** : écoute sur socket Unix (Linux) ou `127.0.0.1` avec jeton de session (WSL2), jamais sur le réseau.

### Coûts

Koudmen affiche par session les tokens consommés, la durée et le mode de décompte. Une limite de sessions simultanées (4 par défaut) évite d’épuiser le quota en une heure.

## Feuille de route

Koudmen se construit en quatre étapes ; chacune ne démarre que lorsque la précédente passe son critère (le losange sous la bande).

![Feuille de route](img/feuille-de-route.png)

L’étape 0 est le vrai test technique : si GPUI et `alacritty_terminal` donnent un terminal fluide dans WSL2, le reste est de la logique métier.

### Après la v1 : au niveau d’Orchestrator.inc

Décidé le 19 décembre 2026, après la 1.0.0 : Koudmen rejoint au moins les fonctions d’Orchestrator.inc, une version publiée et testée (Mac, puis Windows + WSL2) par étape.

| Version | Contenu |
| --- | --- |
| 1.1 | Catalogue d’agents déclaratif (Claude Code, Codex, Gemini CLI, Aider, opencode, Cursor, Copilot…, complété par `<data_dir>/agents.toml`) ; agent, modèle et effort par tâche, changement en cours de session ; agent relecteur de PR |
| 1.2 | Fenêtre de session : onglets de terminaux, fichiers, résumé ; copie, sélection et touches mortes dans le terminal ; épinglage ; sessions hors projet |
| 1.3 | CLI `koudmen` pilotable par un agent ; mise à jour automatique ; brew, winget, `.rpm` |
| 1.4 | Hôtes distants : `koudmend` sur une machine Linux à soi, joint depuis l’application |
| 1.5 | Aperçu de l’appli du worker (navigateur du système, captures sans fenêtre) ; mode chat structuré |

Choix associés :

- **Pas d’applications mobiles.**
- **Pas de service cloud hébergé.** Piste retenue pour plus tard : lancer les workers sur un cluster Kubernetes (développement sur le Kubernetes de Docker Desktop, puis le cluster du travail).
- **Aperçu sans webview** : navigateur du système et captures ; la décision « pas de webview » tient.

### 1.6 à 1.8 : le mode projet

Décidé le 20 décembre 2026, après la 1.5.0. **Cap** : tu imagines un projet, tu déposes tes besoins,
tes documents et tes maquettes ; Koudmen en tire un plan et des fiches de tâches, des agents les
développent seuls, et toi tu ne fais que **valider l'avancée et la publication**. Koudmen couvre déjà
l'exécution suivie (sessions, PR, CI, relecteur, objectifs) ; il lui manque l'amont, qui transforme
la documentation en fiches, et l'enchaînement sans clics, avec des points de validation.

Modèle : le trio « bureau / atelier / pilote » d'app-erp (`ouroboros-erp/app-erp`), qui le fait déjà
à la main et par scripts. Le bureau (Opus ou Fable) écrit plans et fiches dans `docs/taches/`, ne code
pas ; l'atelier (Sonnet) exécute une fiche à la fois ; le pilote (`tools/pilote/superviseur.sh`,
lancé par launchd, `claude -p`) choisit la prochaine fiche prête, pose ses questions dans des issues
GitHub, applique les réponses, tient des plafonds par jour, attend la fin des limites d'usage et
obéit à `/pause` et `/reprise` depuis le téléphone. **app-erp sert de terrain d'essai à chaque
version** : une version n'est publiée qu'après avoir tenu son critère sur app-erp, en plus des tests.

| Version | Nom | Contenu | Critère sur app-erp |
| --- | --- | --- | --- |
| 1.6 | Bureau | Dossier de projet (besoins, docs, maquettes) ; fiches lues depuis le dépôt ; session « bureau » qui écrit plan et fiches, validés par une PR ; nouveau projet à partir d'un dossier | Koudmen affiche les fiches existantes d'app-erp avec leurs dépendances et en exécute une, lancée d'un clic |
| 1.7 | Pilote | Mode autonome : prise de la fiche prête suivante, PR ouverte et mergée sans clic (sauf jalons) ; push des corrections par le daemon ; mode de fusion et approbations requises respectés ; permissions sans dialogue ; plafonds et reprise après limite d'usage ; pause | Koudmen enchaîne trois fiches d'app-erp sans clic, merge par commit de fusion, sans aucun `git push` des agents ; le pilote launchd est en pause pendant l'essai |
| 1.8 | À distance et publication | Tableau de bord dans une issue GitHub (questions, jalons, `/pause`, `/reprise`, `/valider`) ; notifications ; jalon de publication (version, notes, tag) préparé par Koudmen, validé par toi | Le pilote launchd d'app-erp est retiré ; un lot de fiches et une publication validés depuis le téléphone |

Chaque version livre aussi sa part de la page wiki [« Mode projet de bout en bout »](wiki/Mode-projet.md),
suivie sur un **projet d'exemple** du dépôt (`exemples/mode-projet/` : besoins, une maquette,
`koudmen.toml`), petit et public, pour que d'autres puissent refaire le parcours ; app-erp reste
privé.

#### Notions

- **Dossier de projet** : ce que tu fournis, versionné dans le dépôt. `koudmen.toml` gagne une
  section `[projet]` :

  ```toml
  [projet]
  sources = ["docs/besoins", "docs/maquette"]  # entrée du bureau (texte, Markdown, HTML, images)
  plan = "docs/PLAN.md"                        # écrit par le bureau
  fiches = "docs/taches"                       # une fiche = un fichier Markdown
  validation = "jalons"                        # "chaque-fiche" | "jalons" | "publication"
  fusion = "merge"                             # "squash" (défaut actuel) | "merge" | "rebase"
  ```

- **Fiche** : un fichier `docs/taches/<id>-<slug>.md` avec un en-tête YAML, puis le travail à faire
  et les critères d'acceptation en Markdown. Le dépôt est la source de vérité du *plan* ; la base du
  daemon, celle de l'*exécution* (sessions, essais, tokens).

  ```yaml
  ---
  id: 012
  titre: "feat(devis): export CSV filtré"
  statut: prete            # brouillon | prete | en-cours | faite | bloquee
  depend_de: [010, 011]
  jalon: M2                # facultatif : un jalon groupe des fiches à valider ensemble
  arret: false             # true : point d'arrêt, Koudmen attend ta validation avant la PR
  agent: claude            # facultatif, comme pour une tâche (agent, modele, effort)
  modele: sonnet
  ---
  ```

  Le format d'app-erp est lu tel quel quand il diffère (noms de champs et valeurs de statut associés
  dans `[projet.format]`) : relever son format exact est la première tâche de la 1.6. Une fiche passe
  à `faite` **dans la PR qui la réalise** (consigne du worker) : merger la PR, c'est terminer la
  fiche, dans le dépôt comme dans Koudmen.

- **Jalon** : un groupe de fiches (une étape visible du produit). En validation `jalons`, Koudmen
  enchaîne les fiches d'un jalon seul, puis s'arrête et te présente le jalon : PR mergées, aperçus
  (1.5), coûts, questions en suspens. Tu valides, tu demandes des corrections (nouvelles fiches) ou
  tu arrêtes.

- **Publication** : toujours validée par toi, quel que soit le mode. Koudmen prépare une PR de
  version (numéro, `CHANGELOG`, notes) ; une fois mergée sur ta validation, il crée le tag et la
  release par `gh`. Jamais de publication sans `/valider` ou un clic.

#### 1.6 — Bureau : de la documentation aux fiches

- **Lecture des fiches** : le daemon lit `[projet].fiches` dans la branche de base (relu à chaque
  merge et à la demande), en tire le graphe (`petgraph`, comme les objectifs) et l'état de chaque
  fiche : prête (statut `prete`, dépendances `faite`), bloquée, en cours (une session porte la
  fiche), faite. Nouvelle vue « Plan » dans l'interface (jalons en colonnes, fiches en cartes, lien
  vers la session) ; « Lancer » démarre une session sur la fiche, avec la fiche comme consigne et
  agent, modèle et effort de la fiche. CLI : `koudmend fiche list|show|start`.
- **Session bureau** : une session interactive (quota de l'abonnement, `claude` dans son PTY comme
  toutes les sessions) dans un worktree `koudmen/plan-<n>`, consigne `koudmen_orchestrator::bureau_prompt` :
  lire `[projet].sources`, poser ses questions (la session passe « Attend ton action »), écrire
  `docs/PLAN.md` et les fiches, sans coder. Elle ouvre une PR « Plan » : **merger cette PR, c'est
  valider le plan**. La même session sert à replanifier (fiches ajoutées, découpées, réordonnées)
  après un jalon ou une question. Modèle par défaut : le plus fort du catalogue (Opus ou Fable),
  réglable dans `[projet]`.
- **Nouveau projet** : palette « Nouveau projet depuis un dossier » et `koudmend project new <nom>
  --depuis <dossier>` : `git init` (ou `gh repo create --private` si demandé), copie des besoins et
  maquettes sous `docs/`, `koudmen.toml` minimal, premier commit, puis session bureau.
- **Objectifs** : un objectif reste le chemin court pour un travail ponctuel ; ses tâches peuvent
  être enregistrées comme fiches (« Garder comme fiches ») pour entrer dans le plan.
- Protocole v10 : `ListFiches`, `GetFiche`, `StartFiche`, `StartPlanning` ; événement `Plan`.
  Migration 7 : colonnes `fiche` et `planning` de `session` (le contenu des fiches vit dans le
  dépôt, la base ne garde que le lien entre une session et sa fiche ; pas de table `fiche`).

##### Format relevé sur app-erp (20 décembre 2026)

- **Rangement** : `docs/taches/<LOT>/NN-slug.md` (lots `LOT0`, `M00-L01`… `PROD-01`), 339 fiches.
  Chaque lot a aussi `00-plan.md` (en-tête `lot`, `titre`, `statut: publie`, `publication`), parfois
  `bilans.md`, et des dossiers `preuves/` et `captures/`. Une fiche est un `.md` dont l'en-tête a
  un `id` ; `README.md` donne le gabarit.
- **En-tête** : lignes `clé: valeur` sans commentaire (les scripts du pilote lisent `^statut:
  <valeur>$`) : `id` (`M00-L01-06`), `lot`, `titre`, `couche`, `modele` (`sonnet`), `statut`,
  `depend_de: [A, B]`, `point_arret: oui|non`, `sensible: oui|non`, `auteur` (`opus`|`fable`).
- **Statuts** : `a_faire`, `en_cours`, `bloquee` (question écrite dans la fiche), `en_attente`
  (décision du porteur), `faite`, `relue`, `validee`, `abandonnee`.
- **Dépendances** : citées par `id` ; le pilote accepte aussi le nom du fichier, `lot/fichier`,
  `lot/NN` et `lot-NN`. En mode PR, une dépendance est satisfaite si elle est `relue` ou `validee`,
  ou `faite` sans `point_arret: oui` ; `abandonnee` ne l'est jamais.
- **Exécutant** : `.claude/agents/developpeur.md` (Sonnet) ne travaille que sur la branche
  `atelier` ; il commite la prise (`en_cours`), puis code et fiche `faite` en un commit, sans jamais
  pousser (le superviseur pousse et ouvre les PR).
- **Conséquences pour Koudmen** : ce format est lu tel quel (`lot` tient lieu de `jalon`,
  `point_arret` d'`arret`, les deux vocabulaires de statut sont reconnus), sans `[projet.format]`
  ni changement d'app-erp. Une fiche `faite` à point d'arrêt est « à valider ». Les sessions
  Koudmen reçoivent une consigne directe plutôt que l'agent `developpeur`, qui refuserait leur
  branche.

#### 1.7 — Pilote : enchaîner sans clic

- **Mode autonome par projet** (`PilotProject { on }`, `koudmend pilot on|off|status`) :
  l'ordonnanceur des objectifs, étendu aux fiches, démarre les fiches prêtes dans la limite du
  parallélisme du projet et de `--max-sessions`, **ouvre la PR** quand l'agent a fini son tour avec
  des commits (et que la commande de test du projet passe, si elle est déclarée), et **merge** quand
  la CI est verte, la relecture `OK` et qu'aucune approbation humaine n'est exigée. Une fiche
  `arret: true` ou la dernière fiche d'un jalon s'arrêtent avant le merge et attendent ta
  validation.
- **Push par le daemon** : l'agent commite, il ne pousse plus. Après un tour de correction
  (NeedsFix) sans commit, il est relancé si son worktree n'est pas propre, sinon la question te revient.
  Avec des commits, le daemon pousse lui-même la branche (`git push` sans `--force`, avec les identifiants
  Git de l'utilisateur, comme pour `OpenPr`). Règle compatible avec les projets qui interdisent
  `git push` et `git rebase` aux agents (app-erp). Conflit : consigne de fusion de la base (`git
  merge`, jamais `rebase`) au worker, puis push par le daemon.
- **Règles de fusion du dépôt** : `[projet].fusion` choisit `gh pr merge --squash|--merge|--rebase`.
  Les approbations requises (`CODEOWNERS`, ruleset, `reviewDecision` de `gh pr view`) retiennent la
  PR en « Attend ton action » au lieu de « Prêt à merger ». Jamais `--admin`.
- **Permissions sans dialogue** : en mode autonome, une session ne peut pas attendre un clic sur
  une permission. Le projet déclare la politique de l'agent : `permission_mode = "acceptEdits"`
  avec une liste de commandes autorisées (passée par `--settings`), ou `bypassPermissions` **seulement
  dans un bac à sable** (`[sandbox]`, Linux et WSL2). Tout dialogue restant devient une question au
  tableau de bord (1.8) ou une notification, et la fiche suivante démarre en attendant.
- **Plafonds** (`[pilote]` de `koudmen.toml`, réglables dans l'interface) : fiches par jour, sessions
  par jour, tokens par jour (table `usage`), essais de correction par fiche (au-delà : fiche
  `bloquee`, question posée). Plafond atteint : le pilote se met en pause et le dit.
- **Limites d'usage** : `quota_notice` lit l'heure de reprise annoncée par l'agent ; le pilote met
  en pause les sessions concernées et les relance à l'heure dite (« continue »), sans intervention.
- **Pause et reprise** : bouton dans la vue Plan, `koudmend pilot pause|resume` ; la pause laisse
  finir les tours en cours, puis n'en démarre plus.
- **Bureau en boucle** : une question bloquante ou une fiche `bloquee` peut relancer la session
  bureau pour replanifier ; sa PR « Plan » est toujours validée par toi.

Réalisé dans la 1.7, avec ces précisions :

- Les réglages sont lus dans la branche de base, jamais dans le worktree : un agent ne peut pas
  élargir ses permissions. Une PR qui touche `koudmen.toml`, `.github/`, `.claude/` ou `CODEOWNERS`
  attend ta validation.
- Les validations (fiches, jalons) sont gardées dans la base du daemon, pas écrites dans les fiches.
- Un dialogue de permission est refusé d'office (`denyInsteadOfPrompting`) : l'agent continue sans
  la commande ou pose sa question dans la fiche.
- Merge avec `--match-head-commit` : ce qui a été vérifié est ce qui est mergé.
- Fiche `sensible: oui` (1.9) : même règle que le point d'arrêt, dans tous les modes. Sa PR attend ta
  validation avant le merge, ses dépendantes aussi. `relue` et `validee` la satisfont. Une valeur
  inconnue compte pour un oui. `CODEOWNERS` ne suffit pas : GitHub Free n'applique pas de protection
  de branche sur un dépôt privé.
- Pas fait : plafond de sessions par jour (redondant avec les fiches), réglages dans l'interface,
  replanification automatique sur une fiche bloquée (« Corriger… » lance le bureau à la demande),
  captures automatiques en fin de jalon.

#### 1.8 — À distance et publication

- **Tableau de bord GitHub** : une issue épinglée par projet (créée par `gh`), tenue à jour par le
  daemon : jalon en cours, fiches faites et en cours, plafonds, coûts du jour. Chaque question d'un
  agent et chaque jalon à valider devient un commentaire (ou une issue liée, comme le pilote
  d'app-erp). Tes réponses depuis l'application GitHub du téléphone sont relevées toutes les 60 s :
  `/pause`, `/reprise`, `/valider`, `/corriger <texte>` (nouvelle fiche ou consigne), `/stop`, ou un
  texte libre transmis à l'agent qui a posé la question. Seuls les commentaires de l'auteur du projet
  (login `gh`) sont pris en compte. Pas d'application mobile : la décision « pas d'applis mobiles »
  tient.
- **Notifications** : notification système et icône de la barre des tâches (déjà prévues au MVP)
  pour les jalons et questions ; le tableau de bord couvre l'absence.
- **Publication** : la fiche de jalon `publication` prépare la PR de version (numéro selon
  `[projet].version`, `CHANGELOG`, notes tirées des fiches faites) ; tu la valides (`/valider` ou
  clic), Koudmen merge, tague et crée la release par `gh`. Le déploiement reste celui du projet (sa
  CI), Koudmen ne déploie rien lui-même.
- **Retrait du pilote d'app-erp** : `tools/pilote/` est remplacé par `koudmen.toml` ; les fiches et
  le tableau de bord restent.

Réalisé dans la 1.8, avec ces précisions :

- Le tableau de bord est à activer (`[pilote].tableau`) : il écrit dans le dépôt, qui peut être public.
- Koudmen commente avec le compte de l'utilisateur : ses messages portent une marque pour ne pas
  être lus comme des ordres, et GitHub ne notifie pas l'utilisateur de ses propres commentaires.
- Un commentaire est noté lu avant d'être exécuté, jamais exécuté deux fois ; un commentaire modifié
  est refusé (une autre personne du dépôt a pu le changer).
- La fiche de publication est à point d'arrêt d'office ; la release n'est créée que si la fiche est
  validée dans Koudmen ou par `/valider`, pas par un simple merge.

#### 1.9 — Remplacer le pilote d'app-erp

- **Fiches sensibles** : voir la 1.7, retenues dans tous les modes.
- **Bureau automatique** (`pilot.rs`, « Bureau » ; règles dans `koudmen_orchestrator::fiches` : `Need`,
  `weakened`, `bureau_writes`, `stock`). Trois demandes, dans cet ordre : ta réponse à une décision, la
  question d'une fiche bloquée, le stock de fiches sous `seuil_fiches` (sans celles
  que retient, même de loin, une fiche bloquée). La session est marquée dans
  `PilotState.bureau` avant son lancement, car ses permissions en dépendent ; un tour sans commit la
  termine. Les essais sont comptés au lancement, par objet : la même question reposée est le même
  objet, une nouvelle question en est un autre, et le plafond du jour borne le reste.
- **Aller-retour d'une question** : elle est écrite dans la branche de la fiche, que le bureau ne voit pas
  puisqu'il part de la base. Koudmen la met dans sa consigne avec le nom de la branche, lisible car les
  worktrees partagent le dépôt local. La réponse est repérée dans Git (la base a changé la fiche depuis
  le départ de la branche) : une fiche corrigée à la main débloque donc aussi l'agent. Koudmen fusionne
  la base dans la branche en prenant sa version de la fiche ; en cas de conflit ailleurs, l'agent fait
  la fusion.
- **PR « Plan » mergée seule** (`[pilote].plan_auto`, oui par défaut) : seulement pour une session lancée
  par le pilote, CI verte, chemins permis, aucun garde-fou affaibli. La comparaison se fait entre le
  point de départ de la branche et sa tête, avec le format de la branche de base. Une session bureau à
  laquelle tu écris redevient la tienne : sa PR t'attend.
- **Limite d'usage** : la session bureau, lancée par toi ou par le pilote, attend l'heure de reprise et
  repart comme une session de fiche (`quota_wait`). Tant qu'elle attend, rien d'autre n'est lancé.
- **Worktrees** (`[worktrees]`, `src/daemon/slots.rs`) : avec `fixes`, un worktree par acteur
  (`<dépôt>-atelier`, `<dépôt>-bureau`), jamais supprimé : une pile Docker au nom fixe peut le monter.
  Une session qui t'attend (PR retenue, question d'une fiche bloquée) libère la place : agent arrêté,
  branche déplacée dans `.koudmen-worktrees/retenues/<slug>`, où sa PR reste suivie et mergeable. Une
  correction la ramène d'abord, parce que Claude Code ne reprend une conversation que depuis son
  dossier d'origine. Du travail non commité n'est jamais déplacé ni recouvert : le pilote attend.
- **Ateliers** (1.10, `[worktrees.ateliers]`) : d'autres worktrees fixes, choisis par l'en-tête de la
  fiche dans la branche de base (`atelier_of`, `fiches::header_matches`). La limite n'est plus un nombre
  de fiches mais la place : `pilot_step` note les worktrees pris (`taken`) ou attendus par une
  correction (`returning`). Une session en CI libère le sien une fois ses commits poussés et sa
  relecture finie. Son atelier d'origine est retenu par le dossier d'attente
  (`retenues-<nom>/<slug>`), sans rien ajouter à la base. Les merges passent un par un.
- **Modèle et effort** : en-tête de la fiche, sinon `[agent]` de la branche de base (pour l'agent du
  projet seulement), sinon réglage de l'agent. Bureau : `modele_bureau`, `effort_bureau`.
- **Compte dédié** (`[pilote].compte`, `koudmen_scm::gh_as`) : le jeton est demandé à
  `gh auth token --user` à chaque écriture et ne passe que par `GH_TOKEN`, dans l'environnement de cette
  commande. Il sert à l'issue et aux PR (ouverture, mise à jour, merge) ; lecture des ordres, push et
  releases gardent le compte actif. Une
  erreur arrête l'écriture, sans repli sur ton compte. Une autre forge aurait son équivalent dans
  `koudmen-scm` : le reste ne connaît qu'un nom de compte.
- **Limite connue** : rien ne détecte une fiche que le bureau aurait dû marquer `sensible` et qui ne l'est
  pas ; sa consigne le lui demande.

#### Règles qui tiennent

- Les workers restent interactifs dans leur PTY (quota de l'abonnement) ; seuls le découpage et le
  relecteur passent par `claude -p`. Le bureau est une session interactive. Koudmen ne lit jamais
  les identifiants de Claude Code.
- Rien d'irréversible sans toi : publication, suppression de données, changement des réglages du
  dépôt (rulesets, secrets). Le mode autonome merge des PR, il ne contourne aucune protection.
- Le daemon reste la seule source de vérité de l'exécution ; l'interface et le tableau de bord n'en
  sont que des vues.

### Décisions

- **Interface : GPUI.** Iced est écarté.
- **Daemon : WSL2 sous Windows, natif sous macOS et Linux.** Sous macOS, le daemon tourne nativement ; seuls les conteneurs demandent une VM Linux légère (étape 3).
- **Décompte : quota de l’abonnement Claude.** Le mode interactif est le mode par défaut ; le mode headless (crédit Agent SDK) reste réservé à l’orchestrateur et au relecteur, désactivable.
- **Distribution : usage personnel, au travail et chez les collègues.** Chaque utilisateur se connecte avec son propre compte Claude ; une clé API par projet reste possible pour un usage d’équipe. La signature des installeurs devient utile dès la diffusion aux collègues (alertes SmartScreen et Gatekeeper).
