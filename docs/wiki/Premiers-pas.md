# Premiers pas

## 1. Ajouter un projet

Ouvre la palette (**Cmd+K** sur macOS, **Ctrl+K** ailleurs) › « Ajouter un projet », puis donne le
dossier d'un dépôt Git (côté WSL sous Windows). En ligne de commande :
`koudmend project add ~/code/mon-projet`.

## 2. Créer une session

**Cmd+N** (macOS) ou **Ctrl+Maj+N** : choisis le projet, la branche de base, l'agent (Claude Code
par défaut), le modèle, l'effort, et écris la consigne.

Koudmen crée une branche `koudmen/<slug>` dans un worktree à part
(`<dépôt>/../.koudmen-worktrees/<slug>`) et y lance l'agent dans un terminal. Ton dossier de
travail n'est jamais touché, et plusieurs sessions avancent en parallèle (4 actives au plus par
défaut, `koudmend --max-sessions N`).

Besoin d'un agent sans dépôt ? Choisis « Hors projet » : la session reçoit un dossier vide, sans
Git ni PR.

## 3. Suivre le Kanban

Les colonnes suivent l'état réel des sessions :

| Colonne | Couleur | Signification |
| --- | --- | --- |
| En cours | bleu | l'agent travaille |
| Attend ton action | ambre | il pose une question, demande une permission ou a fini son tour |
| À corriger | rouge | échec, CI rouge, conflit ou commentaires de revue |
| En revue | | PR ouverte, CI en cours |
| Prêt à merger | vert | CI verte (et relecture OK si activée) |
| Terminé | | mergée, arrêtée ou finie |

## 4. Travailler dans une session

Clique sur une carte pour ouvrir la session :

- **Agent** : le terminal de l'agent ; tu peux y taper directement. **Terminal N** : des shells
  dans le worktree (bouton +).
- **Conversation** (Claude Code) : tes messages, ses réponses et ses appels d'outils, lus dans le
  transcript. Le champ en bas envoie un message à l'agent.
- À droite : **Résumé**, **Diff** (commente une ligne : le commentaire part au worker),
  **Fichiers**, **Journal**, **Aperçu** (serveurs de dev repérés, « Ouvrir ↗ » ou « Capture »).

Raccourcis du terminal : copier **Cmd+C** ou **Ctrl+Maj+C**, coller **Cmd+V** ou **Ctrl+Maj+V**.

## 5. Ouvrir la PR

Quand le travail te convient : « Ouvrir la PR ». Koudmen pousse la branche et ouvre la PR par `gh`,
puis suit la CI et les commentaires : voir [PR, CI et relecteur](PR-CI-et-relecteur). Une fois
mergée, la session passe en Terminé et le worktree est nettoyé.

## Laisser Koudmen en arrière-plan

Ferme la fenêtre : les agents continuent et Koudmen reste dans la zone de notification (Windows,
Linux) ou la barre des menus (macOS). Son icône :

- porte un **point rouge** quand un agent attend ta réponse, en plus de la notification.
  Sous macOS, elle passe alors du symbole monochrome à la pastille verte ;
- résume les sessions (« 1 en attente de toi, 2 en cours ») dans son infobulle et son menu ;
- **rouvre la fenêtre** : clic gauche sous Windows et Linux, « Ouvrir Koudmen » dans le menu partout.
  Relancer Koudmen fait de même ;
- **quitte** l'application par « Quitter Koudmen ». Les agents, eux, continuent dans le daemon.

Sous Windows, l'icône peut être rangée derrière la flèche ^ de la barre des tâches : fais-la glisser
à côté de l'heure pour la garder visible. Bureau Linux sans zone de notification : voir
[Dépannage](Depannage).

## Arrêter, reprendre, retirer

- **Arrêter** : l'agent s'arrête, la session est reprenable (la conversation Claude Code reprend
  par `--resume`). Un redémarrage du daemon arrête aussi les sessions de cette façon.
- **Retirer** : supprime le worktree (refusé s'il reste des modifications non commitées) et garde
  la branche.
- **Épingler** un projet ou une session (palette) le garde en haut de la colonne latérale.
