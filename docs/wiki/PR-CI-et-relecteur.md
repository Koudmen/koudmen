# PR, CI et relecteur

Koudmen passe par le CLI [`gh`](https://cli.github.com) : connecte-le (`gh auth login`) là où tourne
le daemon. Il ne manipule aucun jeton lui-même. GitHub seulement pour l'instant.

## La boucle PR/CI

1. « Ouvrir la PR » : la branche `koudmen/<slug>` est poussée et la PR ouverte.
2. Toutes les 60 s, et à chaque fin de tour de l'agent, Koudmen relève les PR ouvertes :
   - **CI rouge, conflit ou nouveaux commentaires de revue** → « À corriger », et une consigne est
     tapée dans le terminal du worker (une seule fois par problème) ;
   - **vérification annulée** (aucune machine libre, arrêt à la main) → « Attend ton action » :
     relance-la sur GitHub (1.7, à paraître) ;
   - **CI verte** → « Prêt à merger » ;
   - **mergée** → « Terminé », worktree et branche locale nettoyés.
   - **approbation exigée** par le dépôt (`CODEOWNERS`, règle de branche) → « Attend ton action »
     (1.7, à paraître).
3. « Merger et nettoyer » merge la PR depuis Koudmen : en squash, ou selon `fusion` dans la section
   `[projet]` de `koudmen.toml` (`squash`, `merge`, `rebase` ; 1.7, à paraître).

À partir de la 1.7, l'agent commite et **Koudmen pousse** à la fin de chaque tour, jamais de force.

Les consignes ne partent que si l'agent est au repos : il n'est jamais interrompu en plein travail.

Les commentaires ajoutés sur le **Diff** de la session partent aussi au worker, avant même la PR.

## Relecteur automatique

Ajoute `[review]` à `koudmen.toml` :

```toml
[review]
model = "opus"                                     # facultatif
instructions = "Vérifie les migrations et les tests."  # facultatif
```

À chaque nouveau commit de tête d'une PR, Claude Code relit le diff en mode plan (lecture seule) et
rend un verdict. Tant que la relecture tourne, la PR n'est pas « prête » ; des corrections passent
la session en « À corriger » et partent au worker.

La relecture tourne par `claude -p` (crédit Agent SDK de ton compte).
