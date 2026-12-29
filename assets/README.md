# Identité visuelle

Règles d'usage (palette, zone de protection, tailles minimales) : [`charte-koudmen.pdf`](charte-koudmen.pdf).

| Dossier | Contenu | Utilisé par |
| --- | --- | --- |
| `symbole/` | SVG maîtres : symbole, logo horizontal, logo empilé | barre du haut de l'application (`koudmen-symbole-16-…`) |
| `windows/` | `koudmen.ico`, images des installeurs NSIS et MSI | `build.rs`, cargo-packager |
| `macos/` | `koudmen.icns` et son dessin | cargo-packager |
| `linux/hicolor/` | une image par taille | `.deb`, AppImage, `.rpm`, icône système |
| `tray/` | symbole seul pour la barre des menus et la barre des tâches | `src/tray.rs` |
| `github/` | bannières du README, avatar et aperçu social | README ; réglages GitHub, à la main |

Sous 64 px, chaque taille a son propre dessin : prendre le fichier à la bonne taille plutôt que réduire
un grand. Les favicons et l'image de partage sont dans le dépôt `koudmen.github.io`.
