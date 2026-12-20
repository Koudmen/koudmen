# Mode projet de bout en bout

> **En préparation (versions 1.6 à 1.8).** Cette page décrit le parcours visé et sera complétée à
> chaque version (repères **1.6**, **1.7**, **1.8**). La prochaine version (1.6) apporte déjà la
> lecture des fiches, leur lancement et la session bureau (`koudmend fiche`). Aujourd'hui (1.5),
> utilise [Objectifs et tâches](Objectifs-et-taches) pour confier un travail découpé à plusieurs
> agents.

Le mode projet confie un **projet entier** à Koudmen. Tu fournis tes besoins, tes documents et tes
maquettes ; Koudmen en tire un plan et des **fiches** de tâches, des agents les développent un par
un ou en parallèle, et toi tu **valides** : le plan, chaque jalon, puis la publication.

```
besoins + docs + maquettes ──► bureau ──► plan + fiches ──► pilote ──► PR mergées ──► publication
                                  ▲          (tu valides)     │  (jalons : tu valides)   (tu valides)
                                  └──── questions, replanification ◄┘
```

## Ce qu'il faut

- Koudmen installé et un daemon qui tourne ([Installer](Installer)).
- Claude Code connecté à ton compte là où tourne le daemon, et le CLI `gh` connecté
  ([PR, CI et relecteur](PR-CI-et-relecteur)).
- Un dépôt GitHub pour le projet (Koudmen peut le créer, privé).

Pour suivre cette page pas à pas, le dépôt Koudmen contient un projet d'exemple,
`exemples/mode-projet/` : une petite application de liste de courses, avec ses besoins et une
maquette.

## 1. Préparer le dossier de projet — 1.6

Range ce que tu as dans un dossier, peu importe la forme :

```
mon-projet/
├── besoins.md          # ce que doit faire l'outil, pour qui, ce qui compte
├── maquette/           # HTML, images, captures
└── docs/               # existant : notes, spécifications, contraintes
```

Écris les besoins comme pour un collègue : le problème, les utilisateurs, les écrans, ce qui est
hors périmètre, les contraintes techniques (langage, hébergement). Plus c'est précis, moins le
bureau posera de questions.

## 2. Créer le projet — 1.6

Palette › « Nouveau projet depuis un dossier », ou :

```sh
koudmend project new mon-projet --depuis ~/mon-projet --github   # --github : dépôt privé sur GitHub
```

Koudmen crée le dépôt `mon-projet` à côté de ton dossier (ou dans celui de `--dans`), copie tes
maquettes (dossiers `maquette*`, `mockup*`, `design*`) sous `docs/maquette` et tout le reste sous
`docs/besoins`, fait le premier commit et lance la session bureau. Ton dossier d'origine n'est pas
modifié. Avec `--github` (ou « oui » dans le formulaire), il crée aussi le dépôt **privé** sur
GitHub par `gh` et le pousse : indispensable pour les PR. Le `koudmen.toml` ajouté :

```toml
[projet]
sources = ["docs/besoins", "docs/maquette"]
plan = "docs/PLAN.md"
fiches = "docs/taches"
```

Réglages facultatifs : `modele_bureau = "fable"` (modèle de la session bureau, Opus par défaut),
`[projet.format]` (voir plus bas). Les clés `validation` et `fusion` arrivent avec la 1.7.

Pour essayer avec le projet d'exemple :

```sh
koudmend project new courses --depuis exemples/mode-projet --dans ~/code --github
```

Projet existant : ajoute simplement la section `[projet]` à son `koudmen.toml`.

## 3. Le bureau écrit le plan — 1.6

Koudmen lance la **session bureau** (Claude Code, modèle le plus fort de ton catalogue). Elle lit
tes sources, te pose ses questions (la carte passe dans « Attend ton action » ; réponds dans son
terminal), puis écrit :

- `docs/PLAN.md` : architecture, jalons, ordre de construction ;
- `docs/taches/*.md` : une fiche par tâche, avec ses dépendances et ses critères d'acceptation.

Une fiche ressemble à ceci :

```markdown
---
id: 004
titre: "feat(liste): ajouter et cocher des articles"
statut: prete
depend_de: [002, 003]
jalon: M1
---

## À faire
Écran « Ma liste » d'après docs/maquette/liste.html …

## Critères d'acceptation
- Un article ajouté apparaît en tête de liste.
- Les tests de l'écran passent en CI.
```

Le bureau ne code pas. Quand il a fini, ouvre sa PR « Plan » : **relis-la et merge-la pour valider
le plan** ; Koudmen relit aussitôt les fiches. Tu peux aussi corriger les fiches à la main : ce sont
de simples fichiers du dépôt.

```sh
koudmend fiche plan --note "ajoute l'export PDF"   # lance (ou relance) la session bureau
```

Une seule session bureau à la fois par projet. Pour replanifier, lance-la de nouveau avec une
note : elle reçoit la liste des fiches existantes et en ajoute plutôt que de réécrire une fiche
faite ou en cours.

**Format des fiches.** L'en-tête est une suite de lignes `clé: valeur`. Koudmen reconnaît `id`
(obligatoire), `titre`, `statut`, `depend_de`, `jalon` (ou `lot`), `arret` (ou `point_arret`,
`true`/`oui`), `agent`, `modele`, `effort`. Statuts : `brouillon`, `prete` (ou `a_faire`),
`en-cours`, `bloquee`, `en_attente`, `faite`, `relue`, `validee`, `abandonnee`. Une fiche rangée
dans un sous-dossier (`docs/taches/M1/004-liste.md`) prend le nom du dossier pour jalon. Si ton
dépôt utilise d'autres noms :

```toml
[projet.format]
statut = "etat"                    # nom du champ
statuts = { ok = "faite", todo = "a_faire" }
```

Une dépendance est satisfaite quand sa fiche est faite (ou relue, validée). Une fiche faite avec un
point d'arrêt est **à valider** : ses dépendantes attendent que tu passes son statut à `validee`.

## 4. Lancer une fiche à la main — 1.6

La vue **Plan** (colonne latérale, ou palette › « Afficher le plan ») montre les fiches du projet
filtré : une colonne par jalon, une carte par fiche avec son état (prête, attend ses dépendances,
en cours, bloquée, à valider, faite), ses dépendances manquantes et son point d'arrêt (⏸). Les
fiches faites sont cachées, et les jalons terminés regroupés dans une colonne « Jalons terminés »
à la fin : « Montrer les faites » les affiche. Quand l'agent a passé sa fiche à « faite » et
commité, la session l'annonce : ouvre alors sa PR. « Lancer » démarre une session sur une fiche prête, avec la fiche pour consigne ;
« Session » ouvre celle qui la porte. « Relire » rapatrie la branche de base et relit les fiches
(Koudmen le fait aussi après chaque merge), « Session bureau » lance ou rouvre le bureau. La suite est
la boucle habituelle ([PR, CI et relecteur](PR-CI-et-relecteur)) ; la PR passe la fiche à `faite`.

```sh
koudmend fiche list                 # fiches du projet du dossier courant, par jalon
koudmend fiche show 004             # texte de la fiche
koudmend fiche start 004 --wait     # session sur la fiche, attend qu'elle ait besoin de toi
```

Ajoute `--projet <id>` hors du dossier du projet, `--refresh` à `list` pour rapatrier la branche de
base d'abord. Koudmen refuse de lancer une fiche qui n'est pas prête et dit quelles dépendances
manquent. L'agent reçoit la fiche pour consigne : il la suit, commite le code avec la fiche passée
à `faite`, et ne pousse pas (Koudmen ouvre la PR).

C'est le bon moyen de vérifier que tes fiches sont assez précises avant de laisser Koudmen enchaîner.

## 5. Laisser Koudmen enchaîner — 1.7

Règle d'abord ce qu'un agent peut faire sans te demander, et tes plafonds :

```toml
[agent]
permission_mode = "acceptEdits"         # ou "bypassPermissions", seulement avec [sandbox]
commandes = ["npm test", "npm run lint", "git commit"]

[pilote]
parallelisme = 2
fiches_par_jour = 10
tokens_par_jour = 5_000_000
essais_par_fiche = 3
```

Puis « Piloter » dans la vue Plan, ou `koudmend pilot on .`. Koudmen :

1. démarre les fiches prêtes (dans la limite du parallélisme) ;
2. ouvre la PR quand l'agent a fini et commité ; c'est **Koudmen** qui pousse, jamais l'agent ;
3. renvoie à l'agent les échecs de CI, les conflits et les remarques du relecteur ;
4. merge selon `fusion` quand la CI est verte et la relecture bonne, sauf si le dépôt exige ton
   approbation (`CODEOWNERS`) ;
5. passe aux fiches débloquées.

Il s'arrête de lui-même à la fin d'un jalon, sur une fiche marquée `arret: true`, quand un plafond
est atteint, ou quand un agent te pose une question. Si ton abonnement Claude atteint sa limite
d'usage, il attend l'heure de reprise et repart seul. « Pause » laisse finir les tours en cours.

## 6. Valider les jalons — 1.7

À la fin d'un jalon, Koudmen te présente : les PR mergées, les aperçus de l'application
(captures), le coût, les questions en suspens. Trois choix :

- **Valider** : le jalon suivant démarre ;
- **Corriger** : décris ce qui ne va pas ; le bureau en fait de nouvelles fiches (PR « Plan ») ;
- **Arrêter** : le pilote se met en pause.

## 7. Suivre depuis ton téléphone — 1.8

Koudmen tient une issue « Tableau de bord » épinglée dans le dépôt : jalon en cours, fiches, coûts,
questions. Dans l'application GitHub, réponds par un commentaire :

| Commande | Effet |
| --- | --- |
| `/pause`, `/reprise` | Met le pilote en pause, le relance |
| `/valider` | Valide le jalon ou la publication en attente |
| `/corriger <texte>` | Demande des corrections (nouvelles fiches) |
| texte libre | Réponse à la question de l'agent |

Seuls tes commentaires sont pris en compte.

## 8. Publier — 1.8

Le dernier jalon prépare une PR de version : numéro, `CHANGELOG`, notes tirées des fiches faites.
Tu la valides (clic ou `/valider`) ; Koudmen merge, crée le tag et la release. Rien n'est publié
sans ta validation. Le déploiement reste celui de ta CI.

## Bonnes pratiques

- Commence par une ou deux fiches lancées à la main avant d'activer le pilote.
- Des fiches petites (une PR relisible) avec des critères vérifiables par la CI.
- Garde des plafonds bas les premiers jours ; regarde les coûts par fiche dans la vue Plan.
- Le bac à sable ([Services et bac à sable](Services-et-bac-a-sable), Linux et WSL2) est le seul
  endroit où laisser un agent tout accepter.
