# Projet d'exemple du mode projet : « Courses »

Un petit dossier de besoins et une maquette, pour essayer le mode projet de Koudmen de bout en
bout (wiki : « Mode projet de bout en bout »).

```sh
koudmend project new courses --depuis exemples/mode-projet --dans ~/code
```

Koudmen crée le dépôt `~/code/courses`, copie `besoins.md` sous `docs/besoins/` et la maquette
sous `docs/maquette/`, ajoute un `koudmen.toml`, puis lance la session bureau qui écrit
`docs/PLAN.md` et les fiches de `docs/taches/`. Ajoute `--github` pour créer aussi le dépôt privé
sur GitHub (indispensable pour les PR).

Ce dossier n'est jamais modifié : tout est copié.
