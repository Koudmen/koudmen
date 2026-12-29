# Agents

Claude Code est l'agent par défaut. Koudmen connaît aussi **Codex**, **Gemini CLI**, **Aider**,
**opencode**, **Cursor**, **GitHub Copilot**, **Qwen Code**, **Goose**, **Amp** et **Crush**.
`koudmend agents` liste ceux qui sont installés là où tourne le daemon (dans WSL2 sous Windows).

Seuls Claude Code et Gemini CLI sont vérifiés avec leur vrai binaire ; les autres suivent leur
documentation.

## Choisir l'agent, le modèle, l'effort

À la création d'une session ou d'une tâche d'objectif. En cours de route, « Changer d'agent » :

- **même agent** (autre modèle ou effort) : il s'arrête et reprend la même conversation avec les
  nouveaux réglages ;
- **autre agent** : il est lancé dans le même worktree avec une consigne de reprise (« voici ce qui
  a été fait, continue »).

## Les rôles de Claude Code

Koudmen donne quatre rôles à chaque session Claude Code, dans tous les projets, sans y écrire de fichier.
Claude leur délègue une partie du travail quand c'est utile ; tu peux aussi le lui demander (« fais
relire ce changement par koudmen-securite »).

| Rôle | Ce qu'il fait | Modifie des fichiers |
| --- | --- | --- |
| `koudmen-architecte` | Propose une conception avant un changement étendu | non |
| `koudmen-testeur` | Écrit et lance les tests d'un changement | tests seulement |
| `koudmen-securite` | Cherche les failles d'un changement | non |
| `koudmen-debogueur` | Trouve la cause d'un bug ou d'un test en échec | non |

Ce que chaque rôle peut modifier est une consigne, pas une barrière : tous gardent Bash. Ils suivent les
permissions de la session et prennent son modèle ; leurs tokens sont comptés avec les siens. Tes propres
agents (`.claude/agents/` du projet, `~/.claude/agents/`) restent disponibles à côté.

Pour s'en passer dans un projet, dans son `koudmen.toml` :

```toml
[agent]
roles = false
```

Une session déjà ouverte les reçoit à sa prochaine reprise. Les autres agents (Codex, Gemini CLI…) n'ont
pas ces rôles.

## Comment Koudmen suit l'agent

- **Claude Code** est lancé avec des hooks (`--settings`) : Koudmen sait exactement quand il
  travaille, attend une permission ou a fini son tour. Il lit aussi le transcript pour compter les
  tokens et afficher la conversation.
- **Les autres agents** : Koudmen se fie à l'inactivité (plus de 30 s sans sortie) et reconnaît
  les dialogues (question de confiance, choix) dans la sortie ; la session reste alors « Attend ton
  action » jusqu'à ta réponse.
- Une annonce de **limite d'usage** dans la sortie passe la session en attente avec le message.

## Ajouter ou corriger un agent

Crée `agents.toml` dans le [dossier de données](Installer#dossier-de-données) du daemon. Il
complète le catalogue livré (une entrée de même nom le remplace) :

```toml
[mon-agent]
name = "Mon agent"
program = "mon-agent"
prompt = ["--prompt", "{}"]   # sans prompt, Koudmen tape la consigne dans le terminal
model = ["--model", "{}"]
effort = ["--effort", "{}"]
models = ["rapide", "costaud"]  # proposés dans l'interface
efforts = ["low", "high"]
resume = ["--continue"]        # sans resume, l'agent repart sans historique
```

`{}` est remplacé par la valeur. Sans argument de consigne, Koudmen la tape une fois l'agent prêt
(1,5 s sans sortie), et attend ta réponse si un dialogue est à l'écran.

## PATH

Lancé depuis un menu, le daemon n'hérite que d'un PATH minimal : il ajoute `~/.local/bin`,
`/opt/homebrew/bin` et les dossiers habituels. Si un agent installé ailleurs n'est pas trouvé,
indique son chemin complet dans `program`.
