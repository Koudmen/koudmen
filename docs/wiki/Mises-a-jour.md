# Mises à jour

## L'interface

Au lancement, puis toutes les heures, Koudmen regarde la dernière release. Quand une version est disponible, un clic dans
la barre d'état la télécharge, vérifie son empreinte (`SHA256SUMS.txt`) et l'installe :

| Système | Ce qui se passe |
| --- | --- |
| Windows | `koudmend update` dans WSL2, puis l'installeur se lance sans question et relance Koudmen |
| macOS | `Koudmen.app` est remplacée |
| Linux (AppImage) | l'AppImage est remplacée |
| Autres paquets (`.deb`, `.rpm`) | la page de la release s'ouvre |

## Le daemon

Là où il est installé à part (WSL2, serveur) :

```sh
koudmend update      # télécharge et vérifie la dernière version (Linux x86_64)
koudmend restart     # redémarre le daemon ; les sessions en cours se reprennent ensuite
```

`koudmend update --check` dit seulement si une version est disponible. Sous macOS et Linux, quand
le daemon est livré avec l'application, il se met à jour avec elle.

Sur Mac, si koudmend tourne comme service launchd sous le nom `io.github.koudmen.koudmend`,
`koudmend restart` passe par ce service, et l'application le démarre par lui. Sous Linux, il en va de même
du service systemd installé par `koudmend service install`.

## Quand l'ancien daemon tourne encore

Après une mise à jour, l'ancien daemon continue tant qu'on ne le redémarre pas. La barre d'état le
signale : un clic sur **« koudmend … est ancien : redémarrer »** lance le nouveau. Les agents en cours
sont interrompus, puis se reprennent.

Si les deux versions ne se comprennent plus, l'interface le reconnaît et propose
**« Mettre à jour et redémarrer koudmend »** (WSL2, machine distante ou daemon de l'application).
