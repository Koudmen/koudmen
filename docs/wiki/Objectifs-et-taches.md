# Objectifs et tâches

Un **objectif** est un travail trop gros pour une seule session (« Export CSV des devis avec
filtres et tests »). L'orchestrateur le découpe en tâches, puis lance un worker par tâche dans
l'ordre de leurs dépendances.

## Dans l'interface

1. Palette › « Nouvel objectif » (ou « + Nouvel objectif » dans la vue des objectifs) : choisis le
   projet et décris ce que tu veux obtenir.
2. **Découpage** : Claude Code lit le dépôt en mode plan (lecture seule) et propose des tâches avec
   leurs dépendances. Tu peux modifier, ajouter (« + Ajouter une tâche ») ou retirer des tâches,
   choisir l'agent, le modèle et l'effort de chacune, ou « Redécouper ».
3. Règle le **parallélisme** (nombre de workers simultanés), puis « Lancer N workers ».
4. Chaque tâche devient une session normale du Kanban. Une tâche ne démarre que lorsque celles dont
   elle dépend sont **mergées** ; l'objectif est atteint quand toutes ses PR le sont.

Le parallélisme de l'objectif reste plafonné par `--max-sessions` du daemon (4 par défaut).

## En ligne de commande

```sh
koudmend task start . "Export CSV des devis" --parallel 2 --wait
```

`--wait` découpe, lance et attend la fin de l'objectif. Voir [Ligne de commande](Ligne-de-commande).

## Coût

Le découpage (comme le [relecteur](PR-CI-et-relecteur)) tourne par `claude -p` : il consomme le
crédit Agent SDK de ton compte, pas le quota interactif. Les workers, eux, tournent en mode
interactif et utilisent ton abonnement.

## Et pour un projet entier ?

Le [mode projet](Mode-projet), prévu pour les versions 1.6 à 1.8, part de tes besoins et
maquettes, écrit un plan et des fiches, et enchaîne les tâches seul jusqu'à la publication.
