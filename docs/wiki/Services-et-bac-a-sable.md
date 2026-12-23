# Services et bac à sable

Koudmen lance lui-même des conteneurs OCI, **sans Docker** :

| Système | Services de dev | Bac à sable de l'agent |
| --- | --- | --- |
| Linux, Windows (WSL2) | oui, rootless (bibliothèque du runtime youki) | oui |
| Mac à puce Apple, macOS 26 ou plus | oui (à partir de la 1.11), par le moteur de conteneurs d'Apple | pas encore |
| Mac Intel, ou macOS plus ancien | non | non |

Là où un réglage n'est pas pris en charge, il est ignoré avec un message, et l'agent démarre.

Tout se déclare dans un `koudmen.toml` **versionné à la racine du dépôt**.

## Prérequis

### Mac

Rien à installer. Au premier service, Koudmen télécharge le
[moteur de conteneurs d'Apple](https://github.com/apple/container) (environ 170 Mo), vérifie son
empreinte et le range dans son dossier de données, sans mot de passe administrateur. Le moteur
télécharge ensuite un noyau Linux. Compte environ 500 Mo de disque pour le moteur, plus les images. S'il est déjà installé sur ton Mac, Koudmen se sert de celui-là.

Chaque service tourne dans sa propre petite machine virtuelle (1 Go de mémoire au plus), et n'est
publié que sur `127.0.0.1`. Le moteur reste en veille quand les services sont arrêtés ; il s'arrête
avec le Mac.

### Linux et WSL2

```sh
sudo apt install uidmap
grep $USER /etc/subuid || sudo usermod --add-subuids 100000-165535 --add-subgids 100000-165535 $USER
```

Le conteneur est placé dans un cgroup délégué : quand systemd est présent, Koudmen passe par
`systemd-run --user --scope -p Delegate=yes`. Sous WSL2, active systemd (`[boot] systemd=true`
dans `/etc/wsl.conf`, puis `wsl --shutdown`).

## Services de dev

Chaque session reçoit sa propre base de données, sur un port libre :

```toml
[services.postgres]
image = "postgres:16"
env = { POSTGRES_PASSWORD = "dev" }
port = 5432          # port habituel ; Koudmen en choisit un libre et donne DATABASE_URL à l'agent

[services.redis]
image = "redis:7"
scope = "projet"     # un seul Redis partagé par toutes les sessions du projet
```

| Clé | Rôle |
| --- | --- |
| `image` | image OCI (Docker Hub, ghcr.io…) |
| `port` | port d'écoute habituel du service |
| `env` | variables du conteneur |
| `scope` | `"worktree"` (défaut, un par session) ou `"projet"` (partagé) |
| `user` | utilisateur du conteneur, sinon celui de l'image |
| `command` | remplace l'entrée et la commande de l'image |

La session démarre en « Préparation » : images tirées (en cache sous
`<data_dir>/box/images`), services lancés et attendus sur leur port. L'agent part ensuite avec
`DATABASE_URL`, `REDIS_URL` et `<NOM>_PORT`. Les terminaux de la session reçoivent les mêmes
variables. Les données vivent dans `<data_dir>/box/volumes/` (sur Mac, dans un volume du moteur) ; les services s'arrêtent quand la
session se termine.

## Bac à sable de l'agent

**Linux et WSL2 seulement.** Pour que l'agent ne voie que son worktree :

```toml
[sandbox]
image = "php:8.4-cli"
mounts = ["~/.composer/cache:/root/.composer/cache"]   # "source:destination[:ro]"
```

L'agent tourne dans le conteneur avec ton uid. Y sont montés : le worktree et le `.git` du dépôt,
`~/.claude`, `~/.claude.json`, `~/.gitconfig`, et en lecture seule le binaire `claude` de l'hôte et
`koudmend` (pour les hooks). Le reste de ta machine est invisible.

**L'image doit être à base glibc** (Debian, Ubuntu…, pas Alpine) pour exécuter ces binaires.

Les terminaux « Terminal N » de la session, eux, restent sur l'hôte.

## Limites actuelles

- Linux et WSL2 : réseau de l'hôte (pas encore de réseau isolé par `pasta`), pas de seccomp, couches
  d'image aplaties, sans overlay.
- Mac : pas de bac à sable pour l'agent. Il lui faut un `claude` pour Linux et sa propre connexion.
