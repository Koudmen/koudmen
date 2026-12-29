<picture>
  <source media="(prefers-color-scheme: dark)" srcset="https://raw.githubusercontent.com/Koudmen/koudmen/main/assets/github/banniere-readme-sombre.svg">
  <img alt="Koudmen" src="https://raw.githubusercontent.com/Koudmen/koudmen/main/assets/github/banniere-readme-clair.svg" width="1280">
</picture>

**Koudmen pilote plusieurs agents de code en parallèle, chacun dans son worktree Git (et, sous Linux
et WSL2, son conteneur), de la tâche jusqu'à la PR mergée.** Application de bureau 100 % Rust :
pas d'Electron, pas de Docker.

> *Koudmen*, en créole antillais (de « coup de main ») : on se rassemble pour faire un travail
> ensemble.

## Par où commencer

1. [Installer](Installer) Koudmen sur ton système (Windows + WSL2, macOS, Linux).
2. Suivre les [Premiers pas](Premiers-pas) : un projet, une session, une PR.
3. Confier un objectif entier à l'orchestrateur : [Objectifs et tâches](Objectifs-et-taches).

## Guides

| Page | Pour quoi faire |
| --- | --- |
| [Mode projet](Mode-projet) | Depuis la 1.6 : des besoins au plan et aux fiches, lancées depuis la vue Plan (1.6) ou enchaînées par le pilote (1.7), suivies depuis GitHub (1.8) |
| [Agents](Agents) | Claude Code, Codex, Gemini CLI, Aider… ; modèle et effort ; ajouter un agent |
| [Services et bac à sable](Services-et-bac-a-sable) | PostgreSQL, Redis… par worktree, agent isolé (Linux, WSL2) |
| [PR, CI et relecteur](PR-CI-et-relecteur) | La boucle PR/CI et la relecture automatique |
| [Machines distantes](Machines-distantes) | Faire tourner les agents sur un serveur par SSH |
| [Ligne de commande](Ligne-de-commande) | `koudmend` depuis un terminal ou depuis un agent |
| [Mises à jour](Mises-a-jour) | Interface et daemon |
| [Dépannage](Depannage) | SmartScreen, Avast, macOS, daemon injoignable… |
| [FAQ](FAQ) | Abonnement Claude, données, sécurité |

## En deux mots

- L'**interface** (`koudmen`) est une application native, sous Windows, macOS et Linux.
- Le **daemon** (`koudmend`) est la seule source de vérité : il lance les agents, garde les
  sessions et leurs terminaux. Il tourne dans **WSL2** sous Windows, en natif ailleurs. L'interface
  peut se fermer ou planter : les sessions continuent.
- Koudmen lance toujours le binaire officiel `claude` en mode interactif, avec **ton** compte. Il
  ne lit ni ne copie jamais tes identifiants.

Pour aller plus loin : [document de conception](https://github.com/Koudmen/koudmen/blob/main/docs/ARCHITECTURE.md),
[journal des versions](https://github.com/Koudmen/koudmen/blob/main/CHANGELOG.md).

---

*Ce wiki est généré depuis [`docs/wiki/`](https://github.com/Koudmen/koudmen/tree/main/docs/wiki)
du dépôt : pour le corriger, ouvre une PR sur ces fichiers (une modification faite directement ici
serait écrasée au prochain merge).*
