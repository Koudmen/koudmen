# Changelog

Format inspiré de [Keep a Changelog](https://keepachangelog.com/fr/1.1.0/). Versions selon
[SemVer](https://semver.org/lang/fr/).

## [Non publié]

## [1.12.3] — 2027-01-02

Les questions et les réponses des agents se lisent mises en page, sans leur Markdown brut.

### Corrigé

- Vue Plan : les questions des agents sont mises en page (gras, listes, code) au lieu de montrer leur
  Markdown brut, et ne sont plus coupées. Un trait sépare les lignes du bandeau du pilote : on voit à
  quelle fiche va chaque bouton. La notification du système perd aussi les marques Markdown.
- Conversation d'une session : les réponses de l'agent sont mises en page de la même façon.

## [1.12.2] — 2026-12-29

Un conteneur arrêté dès son démarrage ne reste plus orphelin. macOS n'est pas concerné.

### Corrigé

- Linux et WSL2 : un service ou un bac à sable arrêté juste après son démarrage ne laisse plus son conteneur
  tourner seul.

## [1.12.1] — 2026-12-29

Les agents repartent bien après une mise à jour, et le pilote ne laisse plus une PR sans suite quand un agent
n'a pas fait les corrections demandées.

### Corrigé

- Un agent repris après une mise à jour ou un redémarrage ne reste plus immobile : sa consigne pouvait rester
  dans sa zone de saisie, sans être envoyée.
- Mode pilote : quand un agent finit son tour sans corriger ce qui lui était demandé sur sa PR (relecteur, CI,
  conflit), le pilote le relance s'il a oublié de commiter, sinon te pose la question avec l'avis du
  relecteur. La PR restait en attente sans rien dire. Un plan refusé par le relecteur peut être validé
  quand même.
- Mode pilote : si du travail non commité dans le worktree du bureau l'empêche de repartir, la vue Plan et le
  tableau de bord le disent tant que ça dure.
- Mode pilote : la question d'une fiche bloquée passe toujours avant la préparation de nouvelles fiches. Le
  pilote l'oubliait un instant toutes les dix minutes.
- Un relecteur qui ne rend pas d'avis en 30 minutes est arrêté, et sa relecture comptée en échec.

## [1.12.0] — 2026-12-28

Claude Code reçoit des rôles spécialisés dans chaque session, et le pilote débloque mieux ses fiches.

**À savoir** : les rôles ont été essayés avec le vrai Claude Code sur un Mac et dans WSL2. Le démarrage par le
service après une mise à jour a été testé avec de faux services, pas encore lors d'une vraie mise à jour.

### Ajouté

- Claude Code reçoit quatre rôles dans chaque session, sans rien installer dans les projets : architecte,
  testeur, sécurité et débogueur. Il leur délègue une partie du travail quand c'est utile.
  `[agent] roles = false` dans `koudmen.toml` les retire.

### Corrigé

- Une session n'est plus annoncée « à toi de répondre », ni sa PR relevée, tant qu'un sous-agent de
  Claude Code travaille encore en arrière-plan.
- Les tokens des sous-agents de Claude Code sont comptés, y compris dans les plafonds du pilote.
- macOS et Linux : si koudmend est installé comme service, l'application le démarre par ce service. Elle
  pouvait le lancer elle-même pendant un redémarrage : il tournait alors sans anti-veille ni relance
  automatique.
- Mode pilote : quand le bureau répond à une fiche bloquée, ses essais (`essais_par_fiche`) repartent de
  zéro. L'agent ne recevait plus l'erreur des vérifications du projet, et la fiche t'attendait.
- Mode pilote : une question écrite sous un sous-titre de la section « Questions » d'une fiche est lue. La
  fiche passait pour bloquée « sans question écrite ».

## [1.11.5] — 2026-12-28

Sous Windows, Koudmen démarre lui-même son daemon dans WSL2.

**À savoir** : ce démarrage a été testé avec un faux daemon sous Linux et compilé pour Windows, pas encore
essayé sur un poste Windows.

### Ajouté

- Windows : Koudmen lance lui-même `koudmend` dans WSL2 quand il ne répond pas, par son service s'il est
  installé, et garde WSL allumé tant qu'il est ouvert. Si le lancement échoue, l'écran dit pourquoi.

### Corrigé

- Un second `koudmend` lancé par erreur s'arrête avant d'ouvrir la base : il y marquait arrêtées les
  sessions du premier.

## [1.11.4] — 2026-12-27

Koudmen a un nouveau logo. Le daemon ne change pas.

### Modifié

- Nouveau logo : quatre pièces autour d'un carré vide, dans l'application, ses icônes, la zone de
  notification, les installeurs Windows et les paquets macOS et Linux.
- Windows : l'icône de la zone de notification s'accorde au thème, clair ou sombre, de la barre des tâches.
- macOS : l'icône de la barre des menus prend la couleur de la barre. Quand un agent attend, elle devient
  la pastille verte de Koudmen avec son point rouge.
- Les paquets Linux contiennent l'icône à toutes les tailles, de 16 à 512 px.

## [1.11.3] — 2026-12-26

Koudmen vérifié sur un poste Windows avec WSL2. L'application et le daemon ne changent pas.

### Corrigé

- Tests seulement : ceux du daemon passent sous Windows sans les outils Unix de Git, et deux tests qui
  échouaient par intermittence sous WSL2, Linux et macOS sont fiables.

## [1.11.2] — 2026-12-24

Le pilote ne s'arrête plus quand les fiches restantes attendent une fiche bloquée.

### Corrigé

- Mode pilote : les fiches retenues par une fiche bloquée ou en attente de ta décision ne comptent plus
  comme du travail d'avance. Le bureau écrit donc d'autres fiches au lieu de laisser le pilote s'arrêter.
- La description d'une PR de plan ne liste plus comme supprimés des fichiers arrivés sur la branche
  principale pendant la session.

## [1.11.1] — 2026-12-23

Les mises à jour vont jusqu'au bout : l'ancien daemon est signalé et se remplace d'un clic.

### Ajouté

- Koudmen cherche une nouvelle version toutes les heures, et plus seulement à son lancement.

### Corrigé

- Après une mise à jour, l'ancien koudmend pouvait rester en place sans rien signaler. La barre d'état
  propose de le redémarrer dès que sa version est plus ancienne que celle de Koudmen.
- Sur Mac, `koudmend restart` passe par le service launchd `io.github.koudmen.koudmend` quand il existe,
  au lieu de lancer un daemon hors du service.

## [1.11.0] — 2026-12-23

Les services de dev d'un projet tournent sur Mac sans Docker, et les mises à jour remplacent bien
l'ancien daemon.

### Ajouté

- **Services de dev sur Mac, sans Docker** : PostgreSQL, Redis… de `koudmen.toml` tournent sur les Mac à
  puce Apple (macOS 26 ou plus) par le moteur de conteneurs d'Apple, que Koudmen télécharge et vérifie au
  premier service. Les autres Mac gardent un message clair. Le bac à sable de l'agent reste réservé à
  Linux et WSL2.

### Corrigé

- Pilote en pause : une fiche finie entre-temps n'est plus signalée comme une question. Sa PR s'ouvre
  à la reprise.
- Un daemon lancé par l'application pouvait ignorer la demande d'arrêt : après une mise à jour,
  l'ancien restait en place. Il l'accepte toujours, et `koudmend restart` force l'arrêt d'un ancien
  daemon qui ne répond pas après 20 secondes.

## [1.10.0] — 2026-12-23

Mode projet, 1.10 : plusieurs fiches de front, chacune dans son atelier, sans attendre la CI.

**À savoir** : les ateliers parallèles ont été testés de bout en bout avec un faux agent et un faux
GitHub, pas encore sur un projet réel.

### Ajouté

- **Ateliers parallèles** : avec `[worktrees].fixes`, `[worktrees.ateliers.<nom>]` ajoute un worktree
  fixe `<dépôt>-atelier-<nom>` pour les fiches dont l'en-tête correspond (`si`, `sauf`). Une fiche iOS
  avance ainsi à côté d'une fiche backend, chacune dans son dossier.

### Changé

- Avec `[worktrees].fixes`, la fiche suivante démarre dès que la PR de la précédente est en CI, sans
  attendre son merge. Si la CI échoue, l'agent revient dans son atelier avant toute fiche neuve.

### Corrigé

- Deux PR prêtes en même temps sont mergées l'une après l'autre : GitHub pouvait refuser la seconde,
  retentée seulement dix minutes plus tard.

## [1.9.0] — 2026-12-23

Mode projet, 1.9 : le pilote débloque les agents avec le bureau, retient les fiches sensibles et parle
sur GitHub avec son propre compte.

**À savoir** : le pilote a tourné pour la première fois avec le vrai Claude Code et le vrai GitHub, sur
un projet réel : fiches enchaînées, fiche sensible retenue puis validée depuis GitHub, blocage tranché
par le bureau. La publication d'une version par Koudmen n'a, elle, été testée qu'avec un faux GitHub.

### Ajouté

- **Bureau automatique** : le pilote lance seul la session bureau quand l'agent d'une fiche est bloqué,
  avec sa question, et quand il reste moins de `[pilote].seuil_fiches` fiches à faire (2 par défaut ;
  0 : jamais). Le bureau tranche ce que les sources permettent ; Koudmen amène la réponse dans la
  branche de l'agent bloqué et relance la même session, avec le code commencé. Au plus
  `bureau_par_jour` sessions (10 par défaut ; 0 : aucune), et deux essais pour la même question.
- **Décisions** : ce que le bureau ne peut pas trancher passe `en_attente` et t'est demandé. Réponds
  par « Répondre… » dans la vue Plan, `/repondre` sur le tableau de bord ou `koudmend pilot repondre` :
  le bureau reporte ta décision dans le plan.
- **Compte GitHub dédié** : `[pilote].compte` nomme un second compte, connu de `gh`, qui écrit le tableau
  de bord, te mentionne (donc te notifie), et ouvre et merge les PR, que tu peux alors approuver. Seuls
  tes commentaires donnent des ordres. Un tableau de bord en panne s'affiche maintenant dans la vue Plan.
- **Modèle et effort par défaut** : `modele` et `effort` dans `[agent]` pour les fiches, `effort_bureau`
  dans `[projet]` pour le bureau (à côté de `modele_bureau`). L'en-tête d'une fiche l'emporte.
- **Préparation des worktrees** (`[worktrees]` de `koudmen.toml`, lu dans la branche de base) :
  `copier` (fichiers ignorés par Git, comme `.env`), `preparation` (commande lancée avant l'agent) et
  `fixes` (un worktree réutilisé pour les fiches, un pour le bureau, à côté du dépôt). Une PR qui
  attend ta validation laisse la place à la fiche suivante.

### Changé

- **La PR « Plan » du bureau lancé par le pilote est mergée seule** quand la CI est verte, qu'elle ne
  touche que le plan, les fiches et `[projet].chemins_bureau`, et n'affaiblit aucun garde-fou.
  `plan_auto = false` dans `[pilote]` te la fait valider, comme avant. La PR d'une session bureau que
  tu lances toi-même t'attend toujours.

### Sécurité

- **Fiches sensibles** : la PR d'une fiche `sensible: oui` n'est plus jamais mergée par le pilote sans
  ta validation, quel que soit `[projet].validation`, et ses dépendantes attendent. Le champ était
  ignoré jusqu'ici. Le motif s'affiche dans la vue Plan, le CLI et le tableau de bord. Une fiche déjà
  `relue` ou `validee` ne redemande rien.

### Corrigé

- **Limite d'usage** : une session bureau arrêtée par la limite d'usage est relancée à l'heure de
  reprise quand le pilote est en marche, comme une session de fiche. Elle restait arrêtée.
- Après un redémarrage du daemon, un agent qui attend la réponse à sa question n'est plus relancé par
  « Continue » : il tranchait seul.
- Un agent relancé par le pilote et qui finit dans la même seconde n'attend plus dix minutes avant que
  sa PR soit ouverte.
- Un plugin de langage proposé par Claude Code n'est plus pris pour une question : l'agent continue
  pendant ce temps.
- Une PR qui **renomme** un fichier protégé (`koudmen.toml`, `.github/`…) attend maintenant ta
  validation, comme celle qui le modifie : le pilote ne voyait que le nouveau nom.
- Une fiche faite mais à valider, dont d'autres dépendent, est maintenant demandée par le pilote : il
  annonçait « plus de fiche prête » sans dire ce qu'il attendait.
- Valider un jalon ne valide plus une fiche retenue d'un autre jalon.

## [1.8.0] — 2026-12-22

Mode projet, 1.8 « À distance » : suivre et commander le pilote depuis GitHub, puis publier une
version après ta validation.

**À savoir** : le tableau de bord et la publication ont été testés de bout en bout avec un faux agent
et un faux GitHub, pas encore avec de vraies issues ni une vraie release. Le pilote n'a pas non plus
encore tourné avec le vrai Claude Code sur un projet réel. GitHub ne te notifie pas des commentaires
que Koudmen écrit avec ton propre compte, sauf si tu actives l'option par courriel.

### Ajouté

- **Tableau de bord GitHub** (`[pilote] tableau = true`) : une issue épinglée montre où en est le
  pilote ; tes commentaires le commandent depuis le téléphone (`/pause`, `/reprise`, `/stop`,
  `/valider`, `/corriger`, `/repondre`, ou un texte libre pour répondre à un agent). Seuls comptent
  les commentaires du compte connecté à `gh`.
- **Publication d'une version** : une fiche `publication: oui` (ou un numéro) prépare la PR de
  version et le CHANGELOG ; une fois validée par toi, Koudmen merge, crée le tag et la release.

## [1.7.0] — 2026-12-22

Mode projet, 1.7 « Pilote » : Koudmen enchaîne les fiches sans clic, et vit en arrière-plan avec son
icône système.

**À savoir** : le pilote a été testé de bout en bout avec un faux agent et un faux GitHub, pas encore
avec le vrai Claude Code sur un projet réel. Pour un premier essai, garde des plafonds bas
(`[pilote]`) et `validation = "chaque-fiche"`. L'icône système a été essayée sous Linux (X11, zone de
notification simulée) ; sous Windows et macOS elle est compilée, mais n'a pas encore été vue à
l'écran.

### Ajouté

- **Pilote** (« Piloter » dans la vue Plan, `koudmend pilot on|pause|off|status|valider|corriger`) :
  Koudmen enchaîne les fiches prêtes sans clic. Il lance l'agent, le relance s'il s'arrête avant la
  fin, ouvre la PR, renvoie les échecs de CI et les remarques du relecteur, merge, puis passe à la
  fiche suivante. Il t'attend à la fin de chaque jalon, sur les points d'arrêt et sur les questions
  des agents, avec une notification.
- **Réglages du pilote** dans `koudmen.toml`, lus dans la branche de base : `[projet].validation`
  (`jalons`, `chaque-fiche`, `publication`), `[projet].fusion` (`squash`, `merge`, `rebase`),
  `[agent]` (mode de permission et commandes permises), `[pilote]` (parallélisme, plafonds de
  fiches et de tokens par jour, essais par fiche, commande de test).
- **Limite d'usage** : le pilote attend l'heure de reprise annoncée par Claude Code et relance
  l'agent seul.
- Une PR qui exige une approbation (`CODEOWNERS`, règle du dépôt) attend ton action au lieu d'être
  annoncée « prête à merger ».
- **Koudmen en arrière-plan** : une icône dans la zone de notification (Windows, Linux) ou la barre
  des menus (macOS). Fermer la fenêtre ne quitte plus : Koudmen reste abonné au daemon et continue
  d'annoncer les agents qui attendent. L'icône porte un point rouge quand l'un d'eux attend, résume
  les sessions, rouvre la fenêtre là où elle en était, ou quitte. Sur un bureau Linux sans zone de
  notification, fermer la fenêtre quitte, comme avant.
- **Une seule application à la fois** : relancer Koudmen rouvre la fenêtre de celui qui tourne.

### Modifié

- **L'agent ne pousse plus** : Koudmen pousse ses commits à la fin de chaque tour (jamais de force),
  y compris pour les corrections. Un conflit se résout en mergeant la base, plus par un rebase.
- Une vérification de CI **annulée** (aucune machine libre, arrêt à la main) n'est plus traitée
  comme un échec : l'agent n'est pas relancé, la session te demande de la relancer sur GitHub.
- « Merger » suit `[projet].fusion` (toujours squash par défaut).
- `[review]` est lu dans la branche de base du projet, sinon dans le worktree.

### Corrigé

- **Linux** : l'application ne montrait aucune fenêtre (affichages X11 et Wayland absents de la
  compilation, dans les paquets de la 1.6.0 aussi).
- Une session affichée au moment de fermer la fenêtre est annoncée comme les autres quand elle
  attend.

## [1.6.0] — 2026-12-20

Mode projet, 1.6 « Bureau » : des besoins au plan et aux fiches, puis chaque fiche lancée depuis
la vue Plan. Essayé de bout en bout sur app-erp (plan écrit par la session bureau et mergé, fiche
codée par un agent, PR ouverte par Koudmen, CI verte, mergée).

### Ajouté

- **Fiches de tâche** : Koudmen lit les fiches d'un projet (`docs/taches/`, ou `[projet].fiches`
  de `koudmen.toml`) dans sa branche de base, avec leurs dépendances, jalons et points d'arrêt, et
  en tire l'état de chacune (prête, en attente, en cours, bloquée, à valider, faite). Le format
  d'app-erp (lots en sous-dossiers, `statut: a_faire`, `point_arret: oui`) est lu tel quel ;
  `[projet.format]` adapte les noms de champs et les statuts d'un autre dépôt.
- **Lancer une fiche** : `koudmend fiche start <id>` crée une session dont la consigne est la
  fiche (agent, modèle et effort de la fiche) ; la fiche passe « en cours » dans le plan.
- **Session bureau** : `koudmend fiche plan [--note …]` lance Claude Code (Opus par défaut,
  `[projet].modele_bureau`) pour lire les sources du projet, poser ses questions et écrire le plan
  et les fiches, sans coder ; merger sa PR « Plan » valide le plan, relu aussitôt.
- `koudmend fiche list [--refresh]` et `koudmend fiche show <id>`.
- **Nouveau projet depuis un dossier** (palette, ou `koudmend project new <nom> --depuis
  <dossier> [--dans D] [--github]`) : dépôt Git neuf où besoins et maquettes sont copiés sous
  `docs/besoins` et `docs/maquette`, `koudmen.toml` avec `[projet]`, premier commit ; avec
  `--github`, dépôt privé créé et poussé par `gh` ; la session bureau démarre aussitôt. Le dossier
  d'origine n'est pas modifié.
- **Projet d'exemple** `exemples/mode-projet/` (« Courses » : besoins et une maquette) pour
  refaire le parcours.
- **Vue Plan** (colonne latérale, palette « Afficher le plan ») : les fiches du projet en cartes,
  une colonne par jalon (les jalons terminés repliés à la fin, « Montrer les faites » pour tout
  voir), avec leur état, leurs dépendances manquantes et leurs points d'arrêt. « Lancer » démarre
  une fiche prête, « Session » ouvre celle qui la porte, « Session bureau » ouvre ou lance le
  bureau, « Relire » rapatrie la branche de base et relit les fiches.

### Corrigé

Défauts relevés pendant l'essai sur app-erp :

- Une session avec une PR ne reste plus bloquée sur « attend ton action » après le rappel
  d'inactivité de Claude Code : le relevé de la PR reprend la main.
- Une PR qui vient d'être ouverte n'est plus « prête à merger · pas de CI » avant que GitHub ait
  enregistré sa CI : elle reste « CI en cours » pendant ses 3 premières minutes.
- Une question de Claude s'affiche « L'agent te pose une question » et non comme une demande de
  permission ; `send` est refusé sur une vraie demande de permission (Entrée l'accepterait).
- Le corps d'une PR ouverte par Koudmen reprend les messages de commit (la fiche traitée, et pour
  la PR « Plan » la liste des fichiers du plan) au lieu de la consigne de l'agent.
- La consigne du bureau ne cite plus de dossiers de sources absents du dépôt et résume les fiches
  existantes (décompte par jalon, fiches ouvertes, dernières faites) au lieu des 60 premières.
- `koudmend fiche list` signale les fiches abandonnées qu'il ne liste pas ; `koudmend … | head`
  ne panique plus ; `--help` et `-h` affichent l'aide de toutes les commandes.
- Une session reprise qui a une PR retrouve son état de PR (prête à merger, à corriger…) au
  lieu de rester « Reprise : l'agent attend ta consigne ».
- Une fiche que l'agent a passée à « faite » et commitée s'annonce « Fiche faite et commitée :
  ouvre la PR ».
- Après le merge d'une PR sur GitHub, la branche distante est supprimée avec la branche locale ;
  le journal du daemon ne parle plus d'échec pendant ce nettoyage.
- Les commentaires de robots (résumé automatique de Codex, `[bot]`, applications sans lien avec
  le dépôt) ne relancent plus l'agent comme une revue à traiter.
- La description d'une PR ne reprend plus des commits déjà mergés quand la branche de base locale
  est en retard : Koudmen compare à `origin/<base>`.
- La liste des fichiers de l'onglet Diff défile au lieu de déborder sur le contenu du diff.
- L'onglet Diff d'une session compare aussi à `origin/<base>` quand elle existe, et ne montre
  plus le travail déjà mergé sur GitHub.
- Vue Plan : les jalons terminés tiennent dans une colonne compacte « Jalons terminés » ; le
  titre d'une session de fiche est raccourci, celui d'une carte de fiche tient sur 3 lignes ; le
  résumé compte aussi les fiches en attente, en brouillon et abandonnées ; les noms coupés de la
  colonne latérale finissent par « … » ; « Relecture des fiches… » et les autres actions en
  cours ne s'affichent plus en rouge.

### Modifié

- Protocole v10 (`ListFiches`, `GetFiche`, `StartFiche`, `StartPlanning`, `NewProject`,
  événement `Plan`) :
  l'interface et le daemon se mettent à jour ensemble.

## [1.5.0] — 2026-12-20

Aperçu et conversation.

### Ajouté

- **Aperçu** : quand l'agent (ou un terminal) lance un serveur de dev, son adresse locale
  apparaît dans l'onglet « Aperçu » ; « Ouvrir ↗ » l'ouvre dans ton navigateur, « Capture » en
  montre une image (Chromium ou Chrome sans fenêtre, là où tourne koudmend ; sous Windows, Edge ou
  Chrome, sans rien installer dans WSL2).
- **Redémarrage du daemon** : quand une mise à jour change le protocole, Koudmen le dit et un bouton
  met à jour et redémarre koudmend (WSL2, machine distante, ou celui de l'application) ; en ligne
  de commande, `koudmend restart`.
- **Conversation** : onglet à côté du terminal de l'agent, qui montre tes messages, ses réponses
  et ses appels d'outils, lus dans le transcript de Claude Code ; Claude Code reste en mode
  interactif (abonnement), tu lui réponds par le champ de message ou dans le terminal.

### Limites

- La conversation n'existe que pour Claude Code (les autres agents n'ont pas de transcript lu).
- Sur une machine distante, « Ouvrir ↗ » vise localhost de ton poste : passe par la capture, ou
  un tunnel SSH vers le port. La capture demande alors Chromium ou Chrome sur cette machine.
- La mise à jour depuis la 1.4 laisse tourner l'ancien daemon : Koudmen s'ouvre sur le bouton qui
  le redémarre.

## [1.4.1] — 2026-12-20

### Corrigé

- Windows : la mise à jour depuis la barre d'état ouvrait l'assistant d'installation complet
  (sept écrans, dont une désinstallation). Un clic suffit maintenant : Koudmen se met à jour et se
  relance.
- Windows : Koudmen a son icône (fenêtre, barre des tâches, raccourcis) au lieu de l'icône système
  par défaut.

### Limites

- La mise à jour **vers** la 1.4.1 depuis une version antérieure passe encore par l'assistant :
  c'est la version installée qui lance l'installeur.
- Koudmen n'est pas signé : un antivirus peut l'analyser au premier lancement. Avast le met alors
  dans un bac à sable ; l'installeur paraît figé, ou l'interface dit « koudmend injoignable ».

## [1.4.0] — 2026-12-20

### Ajouté

- **Machines distantes** : Koudmen pilote le daemon d'un serveur Linux à toi, par SSH. Palette ›
  « Ajouter une machine » (`moi@serveur`, `moi@serveur:2222` ou un alias de `~/.ssh/config`), puis « Machine : … »
  pour passer de l'une à l'autre ; la pastille « Machine » de la barre du haut dit où tu es. Le
  daemon distant reste fermé au réseau : tout passe par un tunnel SSH et tes clés.
- `koudmend service install` : koudmend démarre avec ta session (systemd utilisateur), sur un
  serveur comme dans WSL2.

### Corrigé

- Arrêter `koudmend` par `pkill` ou par systemd (`systemctl --user restart koudmend`) laissait
  tourner les services de dev des sessions (PostgreSQL, Redis). L'arrêt est maintenant propre,
  comme avec Ctrl+C.

### Limites

- Clé SSH (ou agent) obligatoire : pas de mot de passe demandé. La première connexion à une
  machine se fait d'abord à la main (`ssh moi@serveur`) pour accepter sa clé d'hôte.
- Sous Windows, il faut le client OpenSSH (livré avec Windows 10 et 11).

## [1.3.0] — 2026-12-20

### Ajouté

- **CLI** pour toi et pour tes agents : `koudmend status`, `agents`, `project add`, `session new`
  (`--prompt`, `--agent`, `--model`, `--effort`, `--wait`), `session show|wait|stop|resume|remove`,
  `send`, `pr open|merge`, `task start <projet> <objectif> --wait`, `--json` partout.
  `koudmend help` les liste.
- **Mise à jour** : Koudmen signale une nouvelle version dans la barre d'état ; un clic la
  télécharge (empreinte SHA-256 vérifiée) et l'installe. `koudmend update` met à jour le daemon
  dans WSL2.
- **Paquet .rpm** (Fedora, RHEL) dans les releases ; cask Homebrew et manifestes winget prêts à
  publier (`packaging/`).

### Corrigé

- `koudmend session wait --timeout S` attendait indéfiniment quand la session ne changeait pas
  d'état : l'échéance n'était vérifiée qu'à l'arrivée d'un événement.
- Une session reprise (`koudmend session resume`, bouton Reprendre, changement de modèle) restait
  « en cours » alors que Claude Code attendait une consigne : `session wait` n'en revenait pas.
  Elle passe en « attend ton action » (par « en cours » : le passage direct depuis « arrêtée »
  est refusé, et la session restait arrêtée tout en relançant l'agent).
- `koudmend send` (et « Envoyer » dans l'interface) sur un agent arrêté devant une question à
  choix validait l'option par défaut : pour la confiance de Claude Code, « No, exit », et l'agent
  s'arrêtait en erreur. Le message est maintenant refusé avec une explication, tant que rien
  n'a été tapé dans le terminal depuis la question.
- `koudmend send` suivi de `koudmend session wait` : le `wait` revenait aussitôt avec l'état du
  tour précédent, avant le hook du nouveau tour. Un message envoyé passe la session « en cours ».

### Limites

- Les questions à choix d'un agent (confiance, réglages) se répondent dans l'interface, pas par
  la CLI.
- Installeurs toujours non signés : l'empreinte protège d'un fichier abîmé, pas d'une release
  compromise.
- Après `koudmend update`, le daemon est à redémarrer (les sessions en cours se reprennent).
- `koudmend task start … --wait` attend que toutes les tâches soient mergées : sans PR (dépôt
  sans GitHub), il ne rend pas la main.
- Une session Claude Code qui n'a jamais reçu de consigne ne se reprend pas après un redémarrage
  du daemon (pas de conversation à reprendre) : elle passe en erreur.

## [1.2.0] — 2026-12-20

### Ajouté

- **Onglets de terminaux** : « + Terminal » ouvre un shell dans le worktree de la session (avec
  l'accès aux services de dev), à côté de l'agent.
- **Résumé** (consigne, agent et modèle, état, branche, PR, avis du relecteur, tokens, services)
  et **Fichiers** (arborescence et lecture du worktree) dans le panneau de droite.
- **Terminal** : sélection à la souris, copie (`Cmd+C`, `Ctrl+Maj+C`), touches mortes (ê, ï…) et
  méthodes de saisie.
- **Épingler** un projet ou une session (palette) : en tête de la colonne latérale, ★.
- **Sessions hors projet** : « Hors projet » dans la nouvelle session ; l'agent travaille dans un
  dossier vide, sans Git ni PR.

### Corrigé

- Session hors projet : l'onglet Diff affichait l'erreur brute de Git (« not a git repository »),
  il est maintenant vide ; « Ouvrir la PR » par le protocole donne un refus clair ; plus de
  pastille de branche vide ni de ligne « Branche ← » dans le résumé.
- Windows : les touches mortes du clavier français (^ puis e → ê, ¨ puis i → ï) ne se composaient
  pas : le terminal recevait « ^e ». Elles passent maintenant par le gestionnaire de saisie, dans
  le terminal, les formulaires et la palette.
- Terminal affiché en double (« eecchhoo ») après un aller-retour entre onglets (Terminal 1 →
  Agent → Terminal 1) : l'ancien flux se réveillait. Chaque attachement a maintenant son numéro.

### Limites

- Les terminaux ajoutés tournent sur l'hôte, même quand l'agent est dans un bac à sable.
- La sélection s'efface quand la fenêtre change de taille.
- Saisie vérifiée au vrai clavier sous Windows seulement (clavier français : touches mortes,
  sélection, Ctrl+Maj+C et Ctrl+Maj+V) ; pas sous macOS ni Linux, ni avec un IME.

## [1.1.0] — 2026-12-19

### Ajouté

- **Catalogue d'agents** : Claude Code, Codex, Gemini CLI, Aider, opencode, Cursor, GitHub
  Copilot, Qwen Code, Goose, Amp, Crush, décrits dans un fichier ; `agents.toml` dans le dossier
  de données en ajoute ou en corrige, sans recompiler. Les agents installés sont proposés dans
  les formulaires.
- **Agent, modèle et effort** par session et par tâche d'un objectif.
- **Changer d'agent** en cours de session (bouton et palette) : même agent, la conversation
  reprend avec le nouveau modèle ou effort ; autre agent, il reprend le travail du worktree.
- **Agent relecteur** (`[review]` dans `koudmen.toml`) : chaque nouveau commit d'une PR est relu ;
  la PR n'est prête à merger qu'une fois approuvée, les corrections demandées partent au worker.
  Pastille « Relecteur » dans la session, « Relire la PR » dans la palette.

### Corrigé

- Les questions de confiance et les choix des agents sans hooks (Gemini CLI…) gardent la
  session « Attend ton action » jusqu'à ta réponse.
- La consigne d'un agent qui la reçoit au clavier (Aider, opencode…, ou l'agent repreneur après
  « Changer d'agent ») n'est plus tapée dans sa question de confiance : elle part une fois que
  tu y as répondu.
- Après « Changer d'agent » ou une reprise, la question de confiance ou l'annonce de quota du
  nouvel agent est signalée : la veille ne repart plus de la position atteinte dans la sortie de
  l'agent précédent.
- Après plusieurs « Changer d'agent », la consigne de reprise cite la consigne d'origine, et non
  la consigne de reprise précédente, enveloppée une fois de plus à chaque changement.
- Les choix de Gemini CLI (« (Use Enter to select) », par exemple la méthode de connexion)
  gardent la session « Attend ton action », comme ceux de Claude Code.

### Limites

- Seul Claude Code est vérifié de bout en bout avec le vrai binaire. Gemini CLI l'est jusqu'à sa
  connexion (lancement, consigne, question de confiance, choix de connexion), pas en travail réel
  faute de compte. Codex et les autres ne sont pas testés : leurs lignes de commande suivent leur
  documentation et se corrigent dans `agents.toml`, sans nouvelle version. Retours bienvenus de
  ceux qui ont un compte.
- Le relecteur est Claude Code (headless, crédit Agent SDK).

## [1.0.0] — 2026-12-19

Première version stable : tout le périmètre v1 de `docs/ARCHITECTURE.md`. Testée en conditions
réelles sur macOS (Apple Silicon) et sur Windows 11 + WSL2 (Ubuntu 26.04), avec le vrai
Claude Code.

### Essais réels sous Windows + WSL2

#### Corrigé

- « Trust this repository? » (Claude Code 2.1.353) reconnue : la session passe en « Attend ton
  action ».
- Tout dialogue « enter to confirm » de Claude Code (qui bloque l'agent sans hook) passe la
  session en attente.
- Bac à sable : plus d'« Auto-update failed » à chaque lancement (`DISABLE_AUTOUPDATER=1`, le
  binaire `claude` y est en lecture seule).

#### Limites

- Dans le bac à sable, `koudmend` (hooks) doit tourner avec la glibc de l'image : celui des
  releases (compilé sur Ubuntu 22.04) passe dans `debian:bookworm` ; un `koudmend` compilé sur
  une distribution plus récente, non.
- L'ouverture de PR et le suivi de CI n'ont pas été rejoués sur un vrai dépôt GitHub depuis les
  tests automatiques.

### Essais réels sur macOS

#### Corrigé

- Premier lancement dans un dépôt : la question de confiance de Claude Code passe la session en
  « Attend ton action » (avant, rien ne la signalait et l'agent finissait en échec si on
  refusait).
- Les tokens de la dernière réponse sont comptés (Claude Code l'écrit juste après le hook de fin
  de tour : second relevé 3 s plus tard).

### Étape 2d-2 : bac à sable de l'agent

#### Ajouté

- **Bac à sable** (`[sandbox]` de `koudmen.toml`) : l'agent tourne dans un conteneur rootless
  qui ne voit que son worktree, sa configuration Claude et les dossiers déclarés dans
  `mounts`. Un `rm -rf` malheureux ne touche pas le reste de la machine. Le terminal, la
  saisie, le redimensionnement et les hooks marchent comme avant ; les fichiers écrits restent
  à ton nom. Le binaire `claude` de l'hôte est monté : l'image doit être à base glibc (Debian,
  Ubuntu…).
- Vue Conteneurs : bacs à sable et services ; pastille « bac à sable » sur les sessions.

#### Limites

- Pas encore de réseau restreint pour le bac à sable (le réseau est celui de l'hôte).

### Étape 2d-1 : services de dev (koudmen-box)

#### Ajouté

- **koudmen-box** : conteneurs rootless sans Docker ni démon root (`libcontainer`, la
  bibliothèque de youki), Linux et WSL2. Images tirées depuis Docker Hub, GHCR ou un registre
  privé, gardées en cache.
- **Services par session** déclarés dans `koudmen.toml` (`[services.postgres]`,
  `[services.redis]`…) : une base PostgreSQL isolée par session, ou un service partagé par le
  projet (`scope = "projet"`). Koudmen choisit un port libre et donne à l'agent
  `DATABASE_URL`, `REDIS_URL` et `<NOM>_PORT`. Les services s'arrêtent avec la session et
  repartent à la reprise. Les données restent à toi (fichiers à ton nom).
- État « Préparation » le temps de tirer les images et de démarrer les services.
- **Vue Conteneurs** (`docs/maquette/conteneurs.html`) : runtime, hôte, services en marche,
  `koudmen.toml` du projet ; pastilles « box · postgres :54321 » sur les sessions.

#### Limites

- Services sur le réseau de l'hôte (chacun sur un port libre) ; isolation réseau à venir.
- Prérequis : `uidmap` et une plage dans `/etc/subuid` (présente par défaut pour le premier
  utilisateur d'Ubuntu), systemd utilisateur (actif par défaut dans WSL2 récent).

### Étape 2c : orchestrateur

#### Ajouté

- **Objectifs** (`docs/maquette/objectif.html`) : décris ce que tu veux obtenir, l'orchestrateur
  le découpe en tâches avec leurs dépendances (Claude Code en mode headless, lecture seule du
  dépôt ; décompte sur le crédit Agent SDK). Tu relis, retires ou ajoutes des tâches, règles le
  parallélisme, puis « Lancer N workers ».
- **Ordonnancement** : les tâches indépendantes partent en parallèle ; une tâche dépendante
  démarre quand la PR de la précédente est mergée. L'objectif est « Atteint » quand tout est
  mergé.
- **Kanban** : « Objectif en cours » et avancement (« 1 PR mergée sur 3 »), comme la maquette.
- Sans orchestrateur (crédit épuisé, ou par choix) : les tâches s'ajoutent à la main.

### Étape 2b : coûts et quotas

#### Ajouté

- **Tokens par session**, lus dans le transcript local de Claude Code à chaque fin de tour :
  sur les cartes, dans l'en-tête de session (« 7 min · 41 k tokens ») et en total dans la barre
  d'état. Décompte : quota de l'abonnement (mode interactif). Table `usage` du document.
- **Alerte de quota** : quand l'agent annonce une limite d'usage de l'abonnement (« You've hit
  your 5-hour limit », « Usage limit reached », « Approaching usage limit »), la session passe
  en « Attend ton action » avec ce message, et une notification système part.

### Étape 2a : PR, CI et revue

#### Ajouté

- **Diff de la session** (panneau Diff de la maquette) : commits, modifications en cours et
  nouveaux fichiers par rapport à la branche de base. Un clic sur une ligne la commente : le
  commentaire part au worker.
- **Message au worker** : la boîte sous le terminal tape le texte dans la session et valide.
- **Ouvrir la PR** : vérifie qu'il y a des commits et rien de non commité, pousse la branche et
  ouvre la PR avec le CLI GitHub (`gh`, déjà authentifié : Koudmen ne manipule aucun jeton).
- **Boucle CI** : relevé de la PR toutes les minutes et à chaque fin de tour de l'agent. CI en
  échec, conflit avec la base ou nouveaux commentaires de revue → « À corriger », et la consigne
  (avec les commandes `gh` utiles) est renvoyée au worker ; CI verte → « Prêt à merger ».
- **Merger et nettoyer** : merge en squash (les règles du dépôt s'appliquent), puis worktree et
  branche locale supprimés, session « Terminé ».
- **Journal** de la session : hooks, changements d'état, messages, PR.
- Nouvelles crates `koudmen-git` (worktrees, diff) et `koudmen-scm` (PR, CI).

#### Limites

- GitHub seulement (Azure DevOps à venir).

### Étape 1 (MVP)

#### Ajouté

- **Kanban** (`docs/maquette/index.html`) : colonnes En cours, Attend ton action, À corriger,
  En revue, Prêt à merger, Terminé ; cartes avec agent, branche, durée ; actions Ouvrir,
  Arrêter, Reprendre, Retirer.
- **Projets** : un dépôt Git par projet, branche de base détectée ; filtre par projet.
- **N sessions en parallèle**, au plus 4 actives par défaut (`koudmend --max-sessions N`).
- **Hooks de Claude Code → états** : la session passe en « Attend ton action » sur une demande
  de permission ou en fin de tour, avec le message de l'agent ; retour à « En cours » dès qu'il
  reprend. Agents sans hooks : inactivité de 30 s.
- **Notifications système** quand une session attend ton action ; un clic l'ouvre.
- **Palette de commandes** (`⌘K` / `Ctrl+K`) : nouvelle session, projets, ouvrir, arrêter,
  reprendre, retirer.
- **Consigne initiale** transmise à l'agent à la création d'une session.
- **Persistance** (SQLite, `koudmen-store`) : projets et sessions survivent au redémarrage du
  daemon ; les sessions interrompues se reprennent (`claude --resume`).
- **Jeton de session** : le daemon refuse toute connexion sans le jeton de son dossier de données.

#### Modifié

- Protocole v3 : l'interface est notifiée par un flux d'événements (fini le sondage).
- Retirer une session supprime son worktree mais garde sa branche, et refuse s'il reste des
  modifications non commitées.

## [0.1.0-alpha.1] — 2026-12-19

Première préversion : l'étape 0, une session Claude Code pilotée dans un terminal intégré.

### Ajouté

- **Daemon `koudmend`** : crée une session dans un worktree Git (`koudmen/<slug>`), y lance
  l'agent (`claude` par défaut, configurable après `--`) dans un PTY, diffuse le terminal à
  plusieurs clients avec l'historique rejoué. La session survit à la fermeture de l'interface.
  États Running, Done, Failed, Stopped. Arrêt propre sur Ctrl+C.
- **Application `koudmen` (GPUI)** : liste des sessions avec leur état, terminal intégré
  (couleurs ANSI et 24 bits, curseur, historique à la molette, clavier, collage,
  redimensionnement), formulaire « Nouvelle session », bouton « Arrêter », message clair quand
  le daemon est injoignable.
- Sous macOS et Linux, l'application lance le daemon livré avec elle s'il ne répond pas.
- Paquets : Windows `-setup.exe` et `.msi`, Linux `.deb`, AppImage et
  `koudmend-x86_64-unknown-linux-gnu.tar.gz` (pour WSL2), macOS `.dmg` arm64 et x86_64.

### Limites connues

- Installeurs non signés.
- Pas de touches mortes ni d'IME dans le terminal (ê, ï… par touche morte) : coller le texte.
- Pas de sélection à la souris ni de copie depuis le terminal.
- La liste des sessions est interrogée chaque seconde ; elle n'est pas conservée au redémarrage
  du daemon.

[1.6.0]: https://github.com/Koudmen/koudmen/releases/tag/v1.6.0
[1.5.0]: https://github.com/Koudmen/koudmen/releases/tag/v1.5.0
[1.4.1]: https://github.com/Koudmen/koudmen/releases/tag/v1.4.1
[1.4.0]: https://github.com/Koudmen/koudmen/releases/tag/v1.4.0
[1.3.0]: https://github.com/Koudmen/koudmen/releases/tag/v1.3.0
[1.2.0]: https://github.com/Koudmen/koudmen/releases/tag/v1.2.0
[1.1.0]: https://github.com/Koudmen/koudmen/releases/tag/v1.1.0
[1.0.0]: https://github.com/Koudmen/koudmen/releases/tag/v1.0.0
[0.1.0-alpha.1]: https://github.com/Koudmen/koudmen/releases/tag/v0.1.0-alpha.1
