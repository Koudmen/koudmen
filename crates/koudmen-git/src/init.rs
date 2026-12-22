//! Nouveau projet depuis un dossier (mode projet) : un dépôt Git neuf où les besoins et les
//! maquettes de l'utilisateur sont copiés sous `docs/`, avec un `koudmen.toml` minimal.
//!
//! Le dossier d'origine n'est jamais modifié : tout est copié.

use std::io;
use std::path::Path;

use crate::git;

/// `koudmen.toml` d'un projet créé par Koudmen.
pub const KOUDMEN_TOML: &str = "\
# Mode projet de Koudmen : le bureau lit les sources, écrit le plan et les fiches.
[projet]
sources = [\"docs/besoins\", \"docs/maquette\"]
plan = \"docs/PLAN.md\"
fiches = \"docs/taches\"

# Pilote : ce que l'agent peut lancer sans demander, et tes plafonds.
# [agent]
# commandes = [\"npm test\"]
#
# [pilote]
# fiches_par_jour = 10
";

/// Dossiers jamais copiés (dépendances, sorties de build).
const SKIPPED: &[&str] = &["node_modules", "target", "vendor", "dist", "build"];

/// Un dossier de maquettes : copié sous `docs/maquette`, le reste sous `docs/besoins`.
fn is_mockup(name: &str) -> bool {
    let n = name.to_lowercase();
    ["maquette", "mockup", "design", "wireframe"]
        .iter()
        .any(|p| n.starts_with(p))
}

fn copy_tree(from: &Path, to: &Path) -> io::Result<()> {
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if name_str.starts_with('.') || SKIPPED.contains(&name_str.as_ref()) {
            continue;
        }
        let kind = entry.file_type()?;
        if kind.is_dir() {
            copy_tree(&entry.path(), &to.join(&name))?;
        } else if kind.is_file() {
            std::fs::copy(entry.path(), to.join(&name))?;
        }
        // Liens symboliques ignorés : ils pointeraient hors du dépôt.
    }
    Ok(())
}

/// Crée le dépôt `dest` (qui ne doit pas exister) à partir du dossier `source` : maquettes
/// (`maquette*`, `mockup*`, `design*`, `wireframe*`) sous `docs/maquette`, contenu d'un dossier
/// `docs` et tout le reste sous `docs/besoins`, `koudmen.toml`, `README.md`, premier commit sur
/// `main`. Fichiers cachés, `node_modules`, `target`… ignorés.
pub fn create_project(source: &Path, dest: &Path, name: &str) -> io::Result<()> {
    create_project_with(source, dest, name, &[])
}

/// Comme [`create_project`], avec des options Git pour le commit (identité des tests).
fn create_project_with(source: &Path, dest: &Path, name: &str, config: &[&str]) -> io::Result<()> {
    if !source.is_dir() {
        return Err(io::Error::other(format!(
            "{} n'est pas un dossier",
            source.display()
        )));
    }
    if dest.exists() {
        return Err(io::Error::other(format!(
            "{} existe déjà : choisis un autre nom ou un autre dossier",
            dest.display()
        )));
    }
    let (besoins, maquette) = (dest.join("docs/besoins"), dest.join("docs/maquette"));
    std::fs::create_dir_all(&besoins)?;
    for entry in std::fs::read_dir(source)? {
        let entry = entry?;
        let file_name = entry.file_name();
        let n = file_name.to_string_lossy();
        if n.starts_with('.') || SKIPPED.contains(&n.as_ref()) {
            continue;
        }
        let kind = entry.file_type()?;
        if kind.is_dir() && is_mockup(&n) {
            copy_tree(&entry.path(), &maquette)?;
        } else if kind.is_dir() && n == "docs" {
            copy_tree(&entry.path(), &besoins)?;
        } else if kind.is_dir() {
            copy_tree(&entry.path(), &besoins.join(&file_name))?;
        } else if kind.is_file() {
            std::fs::copy(entry.path(), besoins.join(&file_name))?;
        }
    }
    std::fs::write(dest.join("koudmen.toml"), KOUDMEN_TOML)?;
    std::fs::write(
        dest.join("README.md"),
        format!(
            "# {name}\n\nProjet piloté par Koudmen (mode projet) : besoins dans `docs/besoins`, \
             maquettes dans `docs/maquette`, plan dans `docs/PLAN.md`, fiches dans `docs/taches`.\n"
        ),
    )?;
    git(dest, &["init", "-q", "-b", "main"])?;
    git(dest, &["add", "-A"])?;
    let message = format!("Créer le projet {name}");
    let mut commit: Vec<&str> = config.to_vec();
    commit.extend(["commit", "-q", "-m", &message]);
    git(dest, &commit).map_err(|e| {
        io::Error::other(format!(
            "premier commit impossible (identité Git configurée ? `git config --global \
             user.name` et `user.email`) : {e}"
        ))
    })?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copies_needs_and_mockups_into_a_new_repo() {
        let root = std::env::temp_dir().join(format!("koudmen-test-init-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let src = root.join("idee");
        std::fs::create_dir_all(src.join("maquette")).expect("mkdir");
        std::fs::create_dir_all(src.join("docs/notes")).expect("mkdir");
        std::fs::create_dir_all(src.join("node_modules/x")).expect("mkdir");
        std::fs::write(src.join("besoins.md"), "# Besoins").expect("besoins");
        std::fs::write(src.join(".DS_Store"), "x").expect("caché");
        std::fs::write(src.join("maquette/liste.html"), "<html>").expect("maquette");
        std::fs::write(src.join("docs/notes/a.md"), "a").expect("notes");
        let dest = root.join("courses");
        let id = ["-c", "user.name=t", "-c", "user.email=t@t"];
        create_project_with(&src, &dest, "courses", &id).expect("projet");
        let files = git(&dest, &["ls-files"]).expect("ls-files");
        let files: Vec<&str> = files.lines().collect();
        assert_eq!(
            files,
            [
                "README.md",
                "docs/besoins/besoins.md",
                "docs/besoins/notes/a.md",
                "docs/maquette/liste.html",
                "koudmen.toml",
            ]
        );
        assert!(src.join("besoins.md").exists(), "source intacte");
        assert!(
            create_project_with(&src, &dest, "courses", &id)
                .unwrap_err()
                .to_string()
                .contains("existe déjà")
        );
        assert!(create_project(&root.join("absent"), &root.join("x"), "x").is_err());
        let _ = std::fs::remove_dir_all(&root);
    }
}
