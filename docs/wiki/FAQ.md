# FAQ

## Koudmen utilise-t-il mon abonnement Claude ?

Oui, et seulement le tien. Koudmen lance le binaire officiel `claude` en mode interactif dans un
terminal, exactement comme si tu le lançais toi-même : les sessions consomment le quota de ton
abonnement. Koudmen ne lit, ne copie ni ne réutilise **jamais** le jeton de Claude Code ; il lit
seulement le transcript (pour compter les tokens et montrer la conversation).

Le découpage d'objectifs et le relecteur, eux, passent par `claude -p` (crédit Agent SDK).

## Faut-il Docker ?

Non, sur aucun système. Koudmen lance lui-même ses conteneurs : rootless sous Linux et WSL2, par le
moteur d'Apple sur les Mac à puce Apple (macOS 26 ou plus, à partir de la 1.11). Voir
[Services et bac à sable](Services-et-bac-a-sable).

Si **ton projet** se lance avec `docker compose`, il a toujours besoin de Docker : Koudmen ne le
remplace pas.

## Pourquoi WSL2 sous Windows ?

Les agents de code, les worktrees et les conteneurs fonctionnent mieux sous Linux. L'interface
reste native sous Windows ; seul le daemon tourne dans WSL2.

## Mes sessions survivent-elles à la fermeture de l'interface ?

Oui : le daemon garde les sessions, leurs terminaux et leur historique. Rouvre Koudmen, tout est
là. Un redémarrage du daemon arrête les sessions, qui se reprennent ensuite.

## Où sont mes données ?

Dans le dossier de données du daemon (`~/.local/share/koudmen` sous Linux et WSL2,
`~/Library/Application Support/Koudmen` sous macOS) : base SQLite, jeton d'accès (lisible par toi
seul), `agents.toml`. Les worktrees sont à côté de chaque dépôt, dans `.koudmen-worktrees/`.

## Le daemon est-il exposé au réseau ?

Non. Il n'écoute que sur `127.0.0.1`, et chaque connexion présente un jeton. Les machines
distantes passent par un tunnel SSH.

## GitLab, Azure DevOps ?

Pas encore : la boucle PR/CI passe par le CLI `gh` (GitHub).

## Quelle licence ?

Au choix, MIT ou Apache 2.0.
