# Services et bac à sable

**Linux et WSL2 seulement.** Koudmen lance des conteneurs OCI rootless lui-même (bibliothèque du
runtime youki), sans Docker. Sous macOS, ces réglages sont ignorés avec un message.

Tout se déclare dans un `koudmen.toml` **versionné à la racine du dépôt**.

## Prérequis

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
variables. Les données vivent dans `<data_dir>/box/volumes/` ; les services s'arrêtent quand la
session se termine.

## Bac à sable de l'agent

Pour que l'agent ne voie que son worktree :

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

- Réseau de l'hôte (pas encore de réseau isolé par `pasta`) ; pas de seccomp.
- Couches d'image aplaties, sans overlay.
