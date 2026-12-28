# Mode projet de bout en bout

> **Nouveau, à essayer avec prudence.** Le parcours complet est disponible : étapes 1 à 4 depuis la
> 1.6, étapes 5 et 6 (enchaînement sans clic) depuis la 1.7, étapes 7 et 8 (tableau de bord sur
> GitHub, publication) depuis la 1.8 ; le bureau débloque seul les agents depuis la **1.9**.
>
> Le pilote et le tableau de bord ont tourné avec le vrai Claude Code sur un projet réel, pour quelques
> fiches seulement ; la publication n'a été testée qu'avec un faux GitHub. Commence avec des plafonds
> bas et `validation = "chaque-fiche"`.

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
`effort_bureau = "high"` (1.9, son effort),
`[projet.format]` (voir plus bas). Depuis la 1.7 : `validation` et `fusion`
(étape 5).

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
`true`/`oui`), `sensible` (`oui`), `agent`, `modele`, `effort`. Statuts : `brouillon`, `prete` (ou `a_faire`),
`en-cours`, `bloquee`, `en_attente`, `faite`, `relue`, `validee`, `abandonnee`. Une fiche rangée
dans un sous-dossier (`docs/taches/M1/004-liste.md`) prend le nom du dossier pour jalon. Si ton
dépôt utilise d'autres noms :

```toml
[projet.format]
statut = "etat"                    # nom du champ
statuts = { ok = "faite", todo = "a_faire" }
```

Une dépendance est satisfaite quand sa fiche est faite (ou relue, validée). Une fiche faite avec un
point d'arrêt, ou sensible, est **à valider** : ses dépendantes attendent que tu
passes son statut à `validee`, ou que tu la valides dans Koudmen (1.7).

**Fiches sensibles** (1.9). `sensible: oui` marque une fiche qui touche à la sécurité, aux droits ou à
des données critiques. Le pilote ne merge jamais sa PR sans ta validation, même avec `validation =
"publication"`. Toute valeur autre que `non` (ou `false`, ou vide) compte pour un oui.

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

Règle d'abord, dans `koudmen.toml`, ce que tu valides, ce qu'un agent peut faire sans te demander,
et tes plafonds. Tout est facultatif ; voici un exemple complet :

```toml
[projet]
validation = "jalons"                   # ou "chaque-fiche", ou "publication"
fusion = "squash"                       # ou "merge", ou "rebase"

[agent]
permission_mode = "acceptEdits"         # ou "bypassPermissions", seulement avec [sandbox]
commandes = ["npm test", "npm run lint"]
modele = "sonnet"                       # 1.9 : fiches sans `modele`
effort = "medium"                       # 1.9 : fiches sans `effort`
roles = true                            # rôles donnés à Claude Code, voir la page « Agents » (oui par défaut)

[pilote]
parallelisme = 1                        # fiches menées en même temps
fiches_par_jour = 10
tokens_par_jour = 5_000_000             # sans compter les lectures de cache
essais_par_fiche = 3                    # corrections demandées à l'agent avant de t'appeler (à zéro après une réponse)
test = "npm test"                       # lancé par Koudmen avant d'ouvrir la PR
tableau = true                          # 1.8 : tableau de bord sur GitHub (étape 7)
compte = "mon-pilote"                   # 1.9 : compte GitHub de Koudmen (étape 7)
seuil_fiches = 2                        # 1.9 : moins de fiches à faire, le bureau en écrit (0 : jamais)
bureau_par_jour = 10                    # 1.9 : sessions bureau lancées par le pilote (0 : aucune)
plan_auto = true                        # 1.9 : merge seul la PR « Plan » de ces sessions
```

Ces réglages sont lus dans la **branche de base** : un agent ne peut pas les changer depuis sa
branche. `git add`, `commit`, `merge` et la lecture de l'historique sont toujours permis à l'agent ;
`git push`, `rebase` et `gh pr merge` toujours refusés. Une commande qui n'est pas permise est
refusée au lieu d'ouvrir un dialogue : ajoute à `commandes` celles dont les fiches ont besoin
(tests, linter, générateurs). Chaque ligne permet la commande avec tous ses arguments.

`modele` et `effort` s'appliquent aux fiches dont l'en-tête n'en dit rien, si elles utilisent l'agent du
projet. Sans eux, c'est le réglage global de l'agent qui compte, par exemple l'effort choisi dans
Claude Code pour tout ton poste.

Puis « Piloter » dans la vue Plan, ou `koudmend pilot on`. Koudmen :

1. démarre les fiches prêtes, dans la limite du parallélisme et jalon après jalon ;
2. relance l'agent s'il s'arrête avant la fin, lance `test`, puis ouvre la PR ; c'est **Koudmen**
   qui pousse, jamais l'agent ;
3. renvoie à l'agent les échecs de CI, les conflits et les remarques du relecteur, et le relance s'il
   corrige sans commiter ;
4. merge selon `fusion` quand la CI est verte et la relecture bonne ; si le dépôt exige que la
   branche soit à jour, il la met à jour d'abord ; il ne contourne jamais une règle du dépôt ;
5. passe aux fiches débloquées.

Il t'attend, et te le dit par une notification et dans la vue Plan :

- à la dernière fiche d'un jalon, et sur une fiche marquée `arret: true` ou `sensible: oui` ;
- sur une fiche déjà faite mais pas validée, quand d'autres l'attendent ;
- quand une fiche demande une décision que le bureau ne peut pas prendre (voir plus bas) ;
- quand un agent pose une question que le bureau n'a pas su traiter : « Répondre » ouvre sa session ;
- quand un agent finit son tour sans corriger sa PR. Si c'est le plan que le relecteur refuse, tu peux
  aussi le valider malgré son avis ;
- quand du travail non commité dans le worktree du bureau l'empêche de repartir : commite-le ou annule-le ;
- quand une fiche a épuisé ses essais, ou quand le dépôt exige une approbation (`CODEOWNERS`) ;
- quand une PR touche à ce qui protège le pilote : `koudmen.toml`, `.github/`, `.claude/`,
  `CODEOWNERS` ;
- quand rien ne vérifie la PR : ni CI, ni `test`.

Une question n'arrête pas les autres fiches prêtes. Un plafond atteint suspend les lancements
jusqu'au lendemain. Si ton abonnement Claude atteint sa limite d'usage, Koudmen attend l'heure de
reprise annoncée et relance l'agent seul (la session bureau aussi, depuis la 1.9). « Pause » laisse finir les tours en cours, puis n'ouvre,
ne merge et ne lance plus rien ; « Reprendre » repart où il en était. Le pilote survit à un
redémarrage du daemon.

```sh
koudmend pilot on                    # projet du dossier courant (ou son id)
koudmend pilot status --wait         # rend la main quand le pilote t'attend
koudmend pilot pause                 # « on » pour reprendre, « off » pour arrêter
```

`test` est ignoré avec un bac à sable : Koudmen le lancerait hors du bac, avec du code écrit par
l'agent. La CI décide alors.

### Préparer les worktrees — 1.9

Un worktree neuf n'a pas les fichiers ignorés par Git (`.env`, certificats de développement).
Facultatif, dans `koudmen.toml` :

```toml
[worktrees]
copier = [".env", "docker/.pki"]        # fichiers ou dossiers ignorés par Git
preparation = "./dev up"                # lancée avant l'agent d'une nouvelle session
fixes = true                            # un worktree par acteur, réutilisé
```

- **`copier`** : copiés depuis le dépôt principal, seulement s'ils manquent. Un chemin que Git
  n'ignore pas est refusé : un agent pourrait le commiter.
- **`preparation`** : lancée hors du bac à sable, sur la branche de base, avant que l'agent écrive
  quoi que ce soit. Si elle échoue, la session s'arrête et montre la fin de sa sortie. Jamais pour le
  bureau, qui n'écrit que des fiches ; avec `fixes`, seulement pour les sessions de fiche.
- **`fixes`** : les fiches travaillent toutes dans `<dépôt>-atelier` et le bureau dans
  `<dépôt>-bureau`, à côté du dépôt. Ces dossiers ne sont jamais supprimés : une pile Docker qui les
  monte, les dépendances installées et les `.env` restent en place. Un worktree de ce nom qui existe
  déjà est repris, s'il n'a pas de travail non commité.

Avec `fixes`, une seule fiche avance à la fois dans chaque atelier (`parallelisme` est ignoré). Une
fiche dont la PR est en CI, ou attend ta validation, laisse la place à la suivante ; si son agent doit y retravailler, il revient
dans le worktree fixe dès qu'il est libre, avant toute fiche neuve. Les fichiers ignorés par Git
passent d'une fiche à l'autre, avec ce qu'un agent a pu y écrire, `.claude/settings.local.json`
compris. Les sessions hors fiches gardent leur propre worktree.

Pour mener plusieurs fiches en même temps, ajoute des ateliers (1.10) :

```toml
[worktrees]
fixes = true

[worktrees.ateliers.ios]                # dossier <dépôt>-atelier-ios
si = { couche = "ios" }                 # champs que l'en-tête de la fiche doit tous avoir
sauf = { pile = "oui" }                 # un seul de ceux-ci suffit à l'écarter
```

Chaque fiche va dans le premier atelier (par ordre alphabétique) qui lui correspond, sinon dans
l'atelier principal. Elle y reste jusqu'au bout, même si son en-tête change ensuite : la conversation
de l'agent ne reprend que là où elle a commencé. `preparation` ne tourne que dans l'atelier principal,
le seul à qui confier une pile Docker partagée. Sans protection de branche qui exige une PR à jour,
deux PR vertes chacune de leur côté peuvent se gêner une fois réunies : garde une CI sur la branche de
base. Au-delà de quatre agents en même temps, augmente `koudmend --max-sessions`.

### Le bureau automatique — 1.9

Le pilote lance lui-même la session bureau, une à la fois et à côté des fiches en cours :

- **quand un agent est bloqué** (fiche passée à `bloquee`) : le bureau reçoit sa question et le nom de
  sa branche, tranche d'après tes sources et écrit la réponse dans la fiche. Koudmen amène ensuite cette
  réponse dans la branche de l'agent et relance la même session : le code commencé est gardé ;
- **quand il reste moins de `seuil_fiches` fiches à faire** (prêtes ou en attente de leurs
  dépendances) : il écrit les suivantes, dans l'ordre du plan. Les fiches qui dépendent d'une fiche
  bloquée ou en attente de ta décision ne comptent pas : le travail continue ailleurs. S'il n'a rien à
  publier, le pilote attend que le plan avance avant de lui redemander.

Personne n'est devant son terminal : une décision qui te revient passe la fiche à `en_attente`, avec les
options et une recommandation. Réponds par « Répondre… » dans la vue Plan, `/repondre <fiche> <texte>`
sur le tableau de bord, ou `koudmend pilot repondre <fiche> "<texte>"`. Le bureau reporte ta réponse, et
l'agent repart.

La PR « Plan » de ces sessions est mergée seule si la CI est verte et si elle :

- ne touche que le plan, les fiches et les chemins que tu ajoutes, par exemple
  `chemins_bureau = ["docs/decisions"]` dans `[projet]` ;
- ne retire ni `sensible`, ni un point d'arrêt, ni une dépendance que tu dois encore valider ;
- ne passe aucune fiche à `faite`, `relue` ou `validee`, et n'en retire aucune déjà faite.

Sinon, elle t'attend (`koudmend pilot valider plan`). Avec `plan_auto = false`, elle t'attend toujours.
Sans CI, aussi : rien ne l'a vérifiée.

Contre les boucles : au plus `bureau_par_jour` lancements par jour, et deux essais pour la même question
ou pour de nouvelles fiches ; ensuite, la question te revient. « Piloter » ou « Reprendre » remet les
essais à zéro. Ta propre réponse passe toujours, même le plafond atteint.

## 6. Valider les jalons — 1.7

À la fin d'un jalon, la vue Plan montre ses PR, leurs tokens et les questions en suspens. La
dernière PR est prête mais **pas encore mergée** : lance l'application depuis sa session pour la
voir ([Premiers pas](Premiers-pas)). Puis :

- **Valider** : la PR est mergée et le jalon suivant démarre (`koudmend pilot valider`) ;
- **Corriger…** : décris ce qui ne va pas ; le bureau en fait de nouvelles fiches dans une PR
  « Plan », mergée comme ci-dessus si le pilote est en marche (`koudmend pilot corriger "l'export oublie les archivés"`) ;
- **Pause** ou **Arrêter** : tu reprends la main.

Avec `validation = "chaque-fiche"`, chaque PR t'attend ; avec `"publication"`, seules les fiches
à point d'arrêt ou sensibles t'attendent. Valider un jalon valide aussi ses fiches retenues.

## 7. Suivre depuis ton téléphone — 1.8

Avec `tableau = true` dans la section `[pilote]`, Koudmen crée une issue « Tableau de bord »
épinglée dans le dépôt et la tient à jour : état du pilote, jalon, fiches en cours, compteurs,
questions. Chaque question et chaque jalon à valider devient un commentaire. Réponds depuis
l'application GitHub :

| Commentaire | Effet |
| --- | --- |
| `/pause`, `/reprise`, `/stop` | Met le pilote en pause, le relance, l'arrête |
| `/valider`, `/valider <jalon ou fiche>` | Valide ce qui attend (la PR est mergée) |
| `/corriger <texte>` | Demande des corrections (nouvelles fiches, PR « Plan ») |
| texte libre | Réponse à la question ou à la décision en attente |
| `/repondre <fiche> <texte>` | Réponse à une question précise, s'il y en a plusieurs |

Les commentaires sont relevés chaque minute. Un 👍 dit que l'ordre est suivi ; sinon Koudmen répond
ce qui ne va pas. Seuls comptent les commentaires du compte connecté à `gh`, et jamais un
commentaire modifié après coup.

À savoir :

- Sans autre réglage, Koudmen écrit avec **ton** compte, et GitHub ne te notifie pas de tes propres
  actions. Pour être notifié sur ton téléphone, donne-lui un compte dédié (ci-dessous).
- Dans un dépôt public, l'issue est publique, avec les titres des fiches et les questions des
  agents.
- La machine qui fait tourner le daemon doit rester allumée.

### Un compte GitHub dédié — 1.9

Sans lui, tout ce que fait Koudmen porte ton nom : GitHub ne te notifie pas, et tu ne peux pas approuver
ses PR, puisque ce sont les tiennes.

1. Crée un second compte GitHub et invite-le sur le dépôt avec le rôle **Write**.
2. Sur la machine du daemon, ajoute-le à `gh`, puis **reviens à ton compte**, car `gh` rend actif celui
   qu'on vient d'ajouter :

   ```sh
   gh auth login
   gh auth switch --user <ton-compte>
   ```

3. Dans `koudmen.toml`, sur la branche de base : `compte = "<le second compte>"` dans `[pilote]`.

Ce compte écrit l'issue et ses commentaires, où il te mentionne ; il ouvre et merge aussi les PR. Les
commits, les push et les releases gardent ton compte, et seuls tes commentaires donnent des ordres : une
approbation sur GitHub ne remplace pas `/valider`. Son jeton reste dans `gh` : Koudmen le
lui demande à chaque écriture et ne l'enregistre nulle part. Si ce compte ne marche plus, le pilote
l'affiche dans la vue Plan ; il n'écrit jamais avec le tien à la place.

## 8. Publier — 1.8

Une fiche marquée `publication: oui` prépare la version. Koudmen calcule le numéro d'après le
dernier tag (partie mineure par défaut ; `version = "majeure"` ou `"corrective"` dans `[projet]`),
ou prend celui de la fiche (`publication: 1.2.0`). L'agent change le numéro dans le dépôt et écrit la
section du `CHANGELOG`.

Sa PR t'attend toujours, quelle que soit la `validation` choisie. Quand tu la valides (« Valider »
ou `/valider`), Koudmen la merge, crée le tag et la release GitHub sur ce commit, avec cette section
pour notes. Rien n'est publié sans ta validation : si la PR est mergée autrement, la fiche reste
« à valider » et la release attend. Le déploiement reste celui de ta CI.

## Bonnes pratiques

- Commence par une ou deux fiches lancées à la main avant d'activer le pilote.
- Des fiches petites (une PR relisible) avec des critères vérifiables par la CI.
- Garde des plafonds bas les premiers jours ; regarde les coûts par fiche dans la vue Plan.
- Le bac à sable ([Services et bac à sable](Services-et-bac-a-sable), Linux et WSL2) est le seul
  endroit où laisser un agent tout accepter.
