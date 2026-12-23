# Ligne de commande

`koudmend` est aussi un client du daemon : pratique dans un terminal, dans un script, ou pour
qu'**un agent pilote d'autres agents**. Il vit là où tourne le daemon (dans WSL2 sous Windows).

```text
koudmend status [--json]                     projets et sessions
koudmend agents [--json]                     agents connus, installés ou non
koudmend project add <dossier>               ajoute un dépôt Git
koudmend session new <projet> <titre> [--prompt P] [--agent A] [--model M] [--effort E]
                     [--base B] [--wait]     crée une session
koudmend session show|stop|resume|remove <id>
koudmend session wait <id> [--timeout S]     attend que l'agent ait besoin de toi ou finisse
koudmend send <id> <texte>                   tape un message dans le terminal de l'agent
koudmend pr open|merge <id>
koudmend task start <projet> <objectif> [--parallel N] [--wait]
koudmend project new <nom> --depuis <dossier> [--dans D] [--github]
                                             nouveau projet depuis tes besoins et maquettes
koudmend fiche list [--refresh]              fiches du projet et leur état (mode projet)
koudmend fiche show <id>                     texte d'une fiche
koudmend fiche start <id> [--wait]           lance une session sur une fiche prête
koudmend fiche plan [--note N] [--wait]      lance la session bureau (plan et fiches)
koudmend pilot on|pause|off [projet]         enchaîne les fiches prêtes, sans clic
koudmend pilot status [projet] [--wait]      où il en est ; --wait : jusqu'à ce qu'il t'attende
koudmend pilot valider [<jalon|fiche|plan>]  valide ce qui attend (la PR est mergée)
koudmend pilot corriger <texte>              demande de nouvelles fiches au bureau
koudmend pilot repondre <fiche> <texte>      répond à la question d'une fiche
koudmend update [--check]                    installe la dernière version du daemon (Linux, WSL2)
koudmend restart                             redémarre le daemon
koudmend service install|uninstall           démarre koudmend avec ta session (systemd --user)
```

Options communes : `--addr ADDR` (sinon `KOUDMEN_ADDR`, puis `127.0.0.1:47321`), `--json`.
`koudmend help` affiche cette aide.

## Projets

- `.` : le projet du dossier courant (dépôt ou un de ses worktrees).
- `libre` : hors projet (dossier vide, sans Git ni PR).

## Exemples

```sh
# Une session Codex, attendre qu'elle ait besoin de moi, en JSON
koudmend session new . "Corrige le test d'export" --agent codex --wait --json

# Répondre à l'agent
koudmend send <id> "Oui, garde l'ancien format aussi"

# Tout un objectif, deux workers à la fois
koudmend task start . "Export CSV des devis" --parallel 2 --wait
```

Les commandes `fiche` visent le projet du dossier courant, ou `--projet <id>` ; voir
[Mode projet](Mode-projet).

`session wait` et `--wait` rendent la main quand l'agent n'avance plus seul (il attend, a fini,
a échoué, PR prête…). `send` est refusé tant que l'agent attend un **choix** dans son terminal (permission
d'outil, confiance, réglage) : Entrée y validerait l'option par défaut ; réponds alors dans le
terminal. Une question de Claude (« L'agent te pose une question ») accepte une réponse par `send`.

## Options du daemon

```text
koudmend [--addr ADDR] [--max-sessions N] [--version] [-- commande args…]
```

`--max-sessions` (4 par défaut) limite les sessions actives. Après `--`, une commande imposée à
toutes les sessions, utile pour essayer sans agent : `koudmend -- bash`.
