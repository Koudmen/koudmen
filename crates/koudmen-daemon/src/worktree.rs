//! Worktrees Git, par le CLI `git` en sous-processus.

use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;

/// Transforme un titre en identifiant de branche : `Corrige le bug #12` → `corrige-le-bug-12`.
pub fn slugify(title: &str) -> String {
    let mut slug = String::new();
    for c in title.chars().flat_map(char::to_lowercase) {
        let c = match c {
            'à' | 'â' | 'ä' | 'á' => 'a',
            'é' | 'è' | 'ê' | 'ë' => 'e',
            'î' | 'ï' | 'í' => 'i',
            'ô' | 'ö' | 'ó' => 'o',
            'ù' | 'û' | 'ü' | 'ú' => 'u',
            'ç' => 'c',
            c => c,
        };
        if c.is_ascii_alphanumeric() {
            slug.push(c);
        } else if !slug.is_empty() && !slug.ends_with('-') {
            slug.push('-');
        }
    }
    let slug = slug.trim_end_matches('-');
    let slug: String = slug.chars().take(48).collect();
    if slug.is_empty() {
        "session".to_owned()
    } else {
        slug
    }
}

fn git(repo: &Path, args: &[&str]) -> io::Result<String> {
    let out = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(args)
        .output()?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
    } else {
        Err(io::Error::other(format!(
            "git {} : {}",
            args.join(" "),
            String::from_utf8_lossy(&out.stderr).trim()
        )))
    }
}

/// Un worktree créé pour une session.
#[derive(Debug, Clone)]
pub struct Worktree {
    pub slug: String,
    pub branch: String,
    pub path: PathBuf,
}

/// Racine du dépôt Git qui contient `path`.
pub fn toplevel(path: &Path) -> io::Result<PathBuf> {
    git(path, &["rev-parse", "--show-toplevel"]).map(PathBuf::from)
}

/// Branche de base d'un dépôt : celle d'`origin/HEAD`, sinon la branche courante, sinon `main`.
pub fn default_branch(repo: &Path) -> String {
    if let Ok(head) = git(
        repo,
        &["symbolic-ref", "--short", "refs/remotes/origin/HEAD"],
    ) && let Some(branch) = head.strip_prefix("origin/")
    {
        return branch.to_owned();
    }
    git(repo, &["branch", "--show-current"])
        .ok()
        .filter(|b| !b.is_empty())
        .unwrap_or_else(|| "main".to_owned())
}

/// Crée `<repo>/../.koudmen-worktrees/<slug>` sur une nouvelle branche `koudmen/<slug>`
/// partant de `base`. Ajoute `-2`, `-3`… si le slug est déjà pris (dans le dépôt, ou par
/// `taken`, qui connaît les sessions des autres projets).
pub fn create(
    repo: &Path,
    base: &str,
    title: &str,
    taken: impl Fn(&str) -> bool,
) -> io::Result<Worktree> {
    let root = PathBuf::from(git(repo, &["rev-parse", "--show-toplevel"])?);
    let parent = root
        .parent()
        .ok_or_else(|| io::Error::other("le repo n'a pas de dossier parent"))?
        .join(".koudmen-worktrees");
    let base_slug = slugify(title);
    for n in 1.. {
        let slug = if n == 1 {
            base_slug.clone()
        } else {
            format!("{base_slug}-{n}")
        };
        let branch = format!("koudmen/{slug}");
        let path = parent.join(&slug);
        let taken = taken(&slug)
            || path.exists()
            || git(
                &root,
                &[
                    "rev-parse",
                    "--verify",
                    "--quiet",
                    &format!("refs/heads/{branch}"),
                ],
            )
            .is_ok();
        if taken {
            continue;
        }
        std::fs::create_dir_all(&parent)?;
        let path_str = path.to_string_lossy().into_owned();
        git(&root, &["worktree", "add", "-b", &branch, &path_str, base])?;
        return Ok(Worktree { slug, branch, path });
    }
    unreachable!("la boucle ne se termine qu'en trouvant un slug libre")
}

/// Retire le worktree en gardant sa branche. Refuse s'il contient des modifications non
/// commitées : on ne perd jamais de travail.
pub fn remove(repo: &Path, path: &Path) -> io::Result<()> {
    if !path.exists() {
        // Déjà supprimé à la main : on nettoie seulement la référence de Git.
        return git(repo, &["worktree", "prune"]).map(drop);
    }
    git(repo, &["worktree", "remove", &path.to_string_lossy()]).map(drop)
}

/// Retire un worktree qui vient d'être créé, et sa branche (échec du lancement de l'agent).
pub fn discard(repo: &Path, wt: &Worktree) -> io::Result<()> {
    git(
        repo,
        &["worktree", "remove", "--force", &wt.path.to_string_lossy()],
    )?;
    git(repo, &["branch", "-D", &wt.branch]).map(drop)
}

/// Dépôt Git jetable pour les tests (dans un dossier temporaire unique).
#[cfg(test)]
pub fn temp_repo(name: &str) -> PathBuf {
    let dir = std::env::temp_dir()
        .join(format!("koudmen-test-{name}-{}", std::process::id()))
        .join("repo");
    let _ = std::fs::remove_dir_all(dir.parent().expect("parent"));
    std::fs::create_dir_all(&dir).expect("mkdir");
    let run = |args: &[&str]| {
        let ok = Command::new("git")
            .arg("-C")
            .arg(&dir)
            .args(["-c", "user.name=t", "-c", "user.email=t@t"])
            .args(args)
            .status()
            .expect("git")
            .success();
        assert!(ok, "git {args:?}");
    };
    run(&["init", "-q", "-b", "main"]);
    run(&["commit", "-q", "--allow-empty", "-m", "init"]);
    dir
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slugs() {
        assert_eq!(slugify("Corrige le bug #12 !"), "corrige-le-bug-12");
        assert_eq!(slugify("  ---  "), "session");
        assert_eq!(slugify("Éclair à côté"), "eclair-a-cote");
    }

    #[test]
    fn create_then_remove() {
        let repo = temp_repo("worktree");
        let a = create(&repo, "main", "Ma tâche", |_| false).expect("create");
        assert_eq!(a.branch, "koudmen/ma-tache");
        assert!(a.path.join(".git").exists());
        assert!(a.path.ends_with(".koudmen-worktrees/ma-tache"));

        let b = create(&repo, "main", "Ma tâche", |_| false).expect("create bis");
        assert_eq!(b.slug, "ma-tache-2");

        let c = create(&repo, "main", "Ma tâche", |slug| slug == "ma-tache-3").expect("create ter");
        assert_eq!(c.slug, "ma-tache-4", "slug pris par une autre session");

        // Retrait : la branche reste.
        remove(&repo, &a.path).expect("remove");
        assert!(!a.path.exists());
        let branch = |b: &str| {
            git(
                &repo,
                &[
                    "rev-parse",
                    "--verify",
                    "--quiet",
                    &format!("refs/heads/{b}"),
                ],
            )
        };
        assert!(branch("koudmen/ma-tache").is_ok());

        // Modifications non commitées : refus.
        std::fs::write(b.path.join("travail.txt"), "en cours").expect("écriture");
        assert!(remove(&repo, &b.path).is_err());
        assert!(b.path.exists());

        // Abandon après un lancement raté : worktree et branche supprimés.
        discard(&repo, &c).expect("discard");
        assert!(!c.path.exists());
        assert!(branch("koudmen/ma-tache-4").is_err());
    }

    #[test]
    fn project_detection() {
        let repo = temp_repo("detect");
        let sub = repo.join("src");
        std::fs::create_dir_all(&sub).expect("mkdir");
        assert_eq!(
            toplevel(&sub).expect("toplevel").canonicalize().ok(),
            repo.canonicalize().ok()
        );
        assert_eq!(default_branch(&repo), "main");
        assert!(
            toplevel(&std::env::temp_dir()).is_err() || std::env::temp_dir().join(".git").exists()
        );
    }

    #[test]
    fn unknown_base_branch_is_an_error() {
        let repo = temp_repo("badbase");
        let err = create(&repo, "nope", "x", |_| false).expect_err("base inconnue");
        assert!(err.to_string().contains("git worktree add"));
    }
}
