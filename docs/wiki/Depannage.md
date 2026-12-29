# Dépannage

## « Daemon koudmend injoignable »

L'interface réessaie chaque seconde. Vérifie que le daemon tourne :

- **Windows** : l'interface le lance dans la distribution WSL par défaut (`wsl -l -v` la montre, avec une
  étoile) et affiche la raison d'un échec. Sinon, dans un terminal WSL2, `~/.local/bin/koudmend` pour
  voir l'erreur.
- **macOS, Linux** : l'interface le lance elle-même ; sinon, `koudmend` dans un terminal pour voir
  l'erreur.
- **Après une mise à jour** : l'ancien daemon tourne peut-être encore ; utilise le bouton
  « Mettre à jour et redémarrer koudmend » ou `koudmend restart`.
- Un autre programme occupe le port 47321 ? Change-le des deux côtés avec `KOUDMEN_ADDR`.

## Linux : pas d'icône système, et fermer la fenêtre quitte Koudmen

GNOME n'a pas de zone de notification d'origine : installe l'extension « AppIndicator and
KStatusNotifierItem Support » (déjà là sous Ubuntu). Sans elle, Koudmen quitte à la fermeture de la
fenêtre, pour ne pas tourner sans que tu le voies ; les agents continuent dans le daemon.

## Windows : SmartScreen bloque l'installeur

Les installeurs ne sont pas encore signés. « Informations complémentaires › Exécuter quand même ».

## Windows : installeur figé, ou Koudmen « injoignable » juste après l'installation (Avast)

Avast (CyberCapture) met `setup.exe` et `koudmen.exe`, non signés, dans un bac à sable le temps de
les analyser. Attends la fin de l'analyse, ou ajoute une exception pour Koudmen dans Avast, puis
relance.

## Windows : l'installeur ne semble rien installer

Une application empaquetée (comme certaines applications du Store) voit une copie privée de
`AppData` : un installeur lancé depuis elle n'installe rien pour le reste de Windows. Lance-le depuis
l'Explorateur ou un terminal ordinaire.

## macOS : « Koudmen est endommagé »

L'application n'est pas signée et macOS la met en quarantaine après le téléchargement. Clic droit ›
Ouvrir ; si macOS refuse encore :

```sh
xattr -dr com.apple.quarantine /Applications/Koudmen.app
```

## La session reste « En cours » alors que l'agent attend

Pour les agents sans hooks, Koudmen reconnaît les dialogues dans la sortie (confiance, choix…).
Une formulation nouvelle peut lui échapper : réponds dans le terminal de l'agent, et signale-la
dans une [issue](https://github.com/Koudmen/koudmen/issues).

## `send` refusé : « l'agent attend un choix »

Normal : Entrée validerait l'option par défaut. Réponds dans le terminal de l'agent.

## Services ou bac à sable qui ne démarrent pas (Linux, WSL2)

- `uidmap` installé et ton utilisateur dans `/etc/subuid` et `/etc/subgid` ? Voir
  [Services et bac à sable](Services-et-bac-a-sable#prérequis).
- Sous WSL2, systemd activé (pour le cgroup délégué) ?
- Hooks en échec dans le bac à sable : l'image doit être à base glibc, assez récente pour le
  `koudmend` livré (Debian bookworm convient).

## « Retirer » refuse de supprimer la session

Le worktree contient des modifications non commitées : commite-les (ou jette-les) dans un terminal
de la session, puis réessaie. La branche est toujours gardée.

## Limite d'usage de l'abonnement atteinte

La session passe en « Attend ton action » avec le message de Claude Code. Reprends-la quand le
quota est revenu, ou change de modèle (« Changer d'agent »).

## Rien ne marche ?

Ouvre une [issue](https://github.com/Koudmen/koudmen/issues) avec ton système, la version
(`koudmend --version`) et la sortie du daemon lancé dans un terminal.
