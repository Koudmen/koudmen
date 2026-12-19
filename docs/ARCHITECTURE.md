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
- **macOS** : pas de noyau Linux ; v1 sans conteneurs, v2 via une VM légère (framework Virtualization d’Apple).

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

### Décisions

- **Interface : GPUI.** Iced est écarté.
- **Daemon : WSL2 sous Windows, natif sous macOS et Linux.** Sous macOS, le daemon tourne nativement ; seuls les conteneurs demandent une VM Linux légère (étape 3).
- **Décompte : quota de l’abonnement Claude.** Le mode interactif est le mode par défaut ; le mode headless (crédit Agent SDK) reste réservé à l’orchestrateur et au relecteur, désactivable.
- **Distribution : usage personnel, au travail et chez les collègues.** Chaque utilisateur se connecte avec son propre compte Claude ; une clé API par projet reste possible pour un usage d’équipe. La signature des installeurs devient utile dès la diffusion aux collègues (alertes SmartScreen et Gatekeeper).
