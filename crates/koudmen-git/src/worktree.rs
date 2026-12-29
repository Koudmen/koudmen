//! Worktrees Git, par le CLI `git` en sous-processus.

use std::io;
use std::path::{Component, Path, PathBuf};
use std::process::Command;

use crate::git;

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

/// Dossier des worktrees jetables, à côté du dépôt.
const DIR: &str = ".koudmen-worktrees";
/// Son sous-dossier pour les sessions qui ont laissé leur worktree fixe.
const PARKED: &str = "retenues";

fn sibling(repo: &Path, name: &str) -> io::Result<PathBuf> {
    let parent = repo
        .parent()
        .ok_or_else(|| io::Error::other("le repo n'a pas de dossier parent"))?;
    Ok(parent.join(name))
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
    let root = toplevel(repo)?;
    let parent = sibling(&root, DIR)?;
    let (slug, branch) = free_slug(&root, &parent, title, taken);
    std::fs::create_dir_all(&parent)?;
    let path = parent.join(&slug);
    let path_str = path.to_string_lossy().into_owned();
    git(&root, &["worktree", "add", "-b", &branch, &path_str, base])?;
    Ok(Worktree { slug, branch, path })
}

/// Premier slug libre pour `title`, et sa branche.
fn free_slug(
    root: &Path,
    parent: &Path,
    title: &str,
    taken: impl Fn(&str) -> bool,
) -> (String, String) {
    let base_slug = slugify(title);
    for n in 1.. {
        let slug = if n == 1 {
            base_slug.clone()
        } else {
            format!("{base_slug}-{n}")
        };
        let branch = format!("koudmen/{slug}");
        let taken = taken(&slug)
            || parent.join(&slug).exists()
            || git(
                root,
                &[
                    "rev-parse",
                    "--verify",
                    "--quiet",
                    &format!("refs/heads/{branch}"),
                ],
            )
            .is_ok();
        if !taken {
            return (slug, branch);
        }
    }
    unreachable!("la boucle ne se termine qu'en trouvant un slug libre")
}

/// Worktree fixe d'un acteur : `<repo>-<acteur>`, à côté du dépôt.
pub fn fixed_path(repo: &Path, actor: &str) -> io::Result<PathBuf> {
    let name = repo.file_name().unwrap_or_default().to_string_lossy();
    sibling(repo, &format!("{name}-{actor}"))
}

/// Worktree d'une session mise de côté.
pub fn is_parked(path: &Path) -> bool {
    parked_from(path).is_some()
}

/// Acteur dont une session mise de côté a quitté le worktree fixe : « ios » pour
/// `<repo>-atelier-ios`, vide pour l'atelier principal et le bureau. `None` : pas mise de côté.
pub fn parked_from(path: &Path) -> Option<&str> {
    let dir = path.parent()?;
    if !dir.parent()?.ends_with(DIR) {
        return None;
    }
    let rest = dir.file_name()?.to_str()?.strip_prefix(PARKED)?;
    if rest.is_empty() {
        return Some("");
    }
    rest.strip_prefix('-')
}

/// Les worktrees jetables sont tous dans `.koudmen-worktrees` ; un autre est fixe.
fn is_fixed(path: &Path) -> bool {
    !path.components().any(|c| c.as_os_str() == DIR)
}

/// Ce que dit le refus d'un worktree où il reste du travail.
pub const DIRTY: &str = "contient du travail non commité";

/// Refuse un worktree où il reste du travail non commité : on ne le recouvre jamais.
pub fn ensure_clean(dir: &Path) -> io::Result<()> {
    if !dir.exists() || git(dir, &["status", "--porcelain"])?.is_empty() {
        return Ok(());
    }
    Err(io::Error::other(format!(
        "{} {DIRTY} : commite-le ou annule-le d'abord",
        dir.display()
    )))
}

/// Nouvelle branche `koudmen/<slug>` dans le worktree fixe `path`, créé au besoin. Ses fichiers
/// ignorés par Git (dépendances, `.env`) restent en place.
pub fn take(
    repo: &Path,
    path: &Path,
    base: &str,
    title: &str,
    taken: impl Fn(&str) -> bool,
) -> io::Result<Worktree> {
    if path.exists() {
        let common = |dir: &Path| {
            git(
                dir,
                &["rev-parse", "--path-format=absolute", "--git-common-dir"],
            )
        };
        if toplevel(path)?.canonicalize()? != path.canonicalize()? || common(path)? != common(repo)?
        {
            return Err(io::Error::other(format!(
                "{} existe déjà et n'est pas un worktree de ce dépôt",
                path.display()
            )));
        }
        ensure_clean(path)?;
    } else {
        // Dossier effacé à la main : Git le croit encore là.
        git(repo, &["worktree", "prune"])?;
        let p = path.to_string_lossy();
        git(repo, &["worktree", "add", "--detach", &p, base])?;
    }
    let (slug, branch) = free_slug(repo, &sibling(repo, DIR)?, title, taken);
    git(path, &["switch", "--no-track", "-c", &branch, base])?;
    Ok(Worktree {
        slug,
        branch,
        path: path.to_owned(),
    })
}

/// Quitte `branch` sans toucher aux fichiers, si elle est encore celle du worktree fixe.
fn leave(path: &Path, branch: &str) -> io::Result<()> {
    if git(path, &["branch", "--show-current"])? != branch {
        return Ok(());
    }
    ensure_clean(path)?;
    git(path, &["switch", "--detach"]).map(drop)
}

/// Déplace `branch` du worktree fixe vers un worktree d'attente. Renvoie son chemin.
pub fn park(repo: &Path, fixed: &Path, branch: &str, slug: &str) -> io::Result<PathBuf> {
    leave(fixed, branch)?;
    // Le dossier retient d'où elle vient : sa conversation ne reprend que là.
    let main = fixed_path(repo, "atelier")?;
    let from = fixed
        .to_string_lossy()
        .strip_prefix(&*main.to_string_lossy())
        .unwrap_or_default()
        .to_owned();
    let path = sibling(repo, DIR)?
        .join(format!("{PARKED}{from}"))
        .join(slug);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    git(repo, &["worktree", "add", &path.to_string_lossy(), branch])?;
    Ok(path)
}

/// Ramène `branch` de son worktree d'attente dans le worktree fixe.
pub fn unpark(repo: &Path, parked: &Path, fixed: &Path, branch: &str) -> io::Result<()> {
    ensure_clean(fixed)?;
    remove(repo, parked, branch)?;
    git(fixed, &["switch", branch]).map(drop)
}

/// Copie du dépôt vers le worktree les fichiers de `list`, ignorés par Git, qui n'y sont pas
/// encore. Renvoie ceux que ni l'un ni l'autre n'a.
pub fn copy_ignored(repo: &Path, worktree: &Path, list: &[String]) -> io::Result<Vec<String>> {
    let refuse = |p: &str, why: &str| {
        Err(io::Error::other(format!(
            "koudmen.toml : [worktrees].copier « {p} » {why}"
        )))
    };
    let mut missing = Vec::new();
    for p in list {
        let rel = Path::new(p);
        if p.is_empty() || !rel.components().all(|c| matches!(c, Component::Normal(_))) {
            return refuse(p, "n'est pas un chemin relatif au dépôt");
        }
        let (from, to) = (repo.join(rel), worktree.join(rel));
        if !from.exists() {
            if !to.exists() {
                missing.push(p.clone());
            }
            continue;
        }
        if git(repo, &["check-ignore", "-q", "--", p]).is_err() {
            return refuse(
                p,
                "n'est pas ignoré par Git : un agent pourrait le commiter",
            );
        }
        copy_missing(&from, &to, &worktree.canonicalize()?)?;
    }
    Ok(missing)
}

/// Copie récursive qui ne remplace rien et n'écrit pas hors de `root` par un lien symbolique.
fn copy_missing(from: &Path, to: &Path, root: &Path) -> io::Result<()> {
    if from.is_dir() {
        for entry in std::fs::read_dir(from)? {
            let entry = entry?;
            // Un lien vers un dossier peut boucler.
            if !(entry.file_type()?.is_symlink() && entry.path().is_dir()) {
                copy_missing(&entry.path(), &to.join(entry.file_name()), root)?;
            }
        }
        return Ok(());
    }
    if to.symlink_metadata().is_ok() {
        return Ok(());
    }
    if let Some(parent) = to.parent() {
        std::fs::create_dir_all(parent)?;
        if !parent.canonicalize()?.starts_with(root) {
            return Err(io::Error::other(format!(
                "{} sort du worktree",
                to.display()
            )));
        }
    }
    std::fs::copy(from, to).map(drop)
}

/// Retire le worktree en gardant sa branche ; un worktree fixe reste, et quitte la branche.
/// Refuse s'il contient des modifications non commitées : on ne perd jamais de travail.
pub fn remove(repo: &Path, path: &Path, branch: &str) -> io::Result<()> {
    if is_fixed(path) && path.exists() {
        return leave(path, branch);
    }
    if !path.exists() {
        // Déjà supprimé à la main : on nettoie seulement la référence de Git.
        return git(repo, &["worktree", "prune"]).map(drop);
    }
    git(repo, &["worktree", "remove", &path.to_string_lossy()]).map(drop)
}

/// Retire un worktree qui vient d'être créé, et sa branche (échec du lancement de l'agent).
pub fn discard(repo: &Path, wt: &Worktree) -> io::Result<()> {
    if is_fixed(&wt.path) {
        leave(&wt.path, &wt.branch)?;
    } else {
        git(
            repo,
            &["worktree", "remove", "--force", &wt.path.to_string_lossy()],
        )?;
    }
    git(repo, &["branch", "-D", &wt.branch]).map(drop)
}

/// Dépôt Git jetable pour les tests (dans un dossier temporaire unique).
#[doc(hidden)]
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
        remove(&repo, &a.path, &a.branch).expect("remove");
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
        assert!(remove(&repo, &b.path, &b.branch).is_err());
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

    #[test]
    fn a_fixed_worktree_is_shared_in_turn() {
        let repo = temp_repo("fixe");
        let slot = fixed_path(&repo, "atelier").expect("chemin");
        assert!(slot.ends_with("repo-atelier"));
        std::fs::write(repo.join(".git/info/exclude"), ".env\npki/\n").expect("exclude");
        std::fs::write(repo.join(".env"), "A=1").expect("env");
        std::fs::create_dir_all(repo.join("pki/ca")).expect("pki");
        std::fs::write(repo.join("pki/ca/clef"), "k").expect("clef");
        std::fs::write(repo.join("suivi"), "x").expect("suivi");
        let list = |l: &[&str]| l.iter().map(|s| s.to_string()).collect::<Vec<_>>();

        let a = take(&repo, &slot, "main", "A", |_| false).expect("A");
        assert_eq!((a.path.as_path(), a.branch.as_str()), (&*slot, "koudmen/a"));
        let missing = copy_ignored(&repo, &slot, &list(&[".env", "pki", "absent"]));
        assert_eq!(missing.expect("copie"), ["absent"]);
        assert!(slot.join("pki/ca/clef").exists());
        // Un fichier déjà là garde sa version ; rien ne sort du dépôt ni ne finit dans une PR.
        std::fs::write(slot.join(".env"), "A=2").expect("env");
        copy_ignored(&repo, &slot, &list(&[".env"])).expect("copie");
        assert_eq!(
            std::fs::read_to_string(slot.join(".env")).expect("env"),
            "A=2"
        );
        for bad in ["../ailleurs", "/etc/hosts", "", "suivi"] {
            assert!(copy_ignored(&repo, &slot, &list(&[bad])).is_err(), "{bad}");
        }

        // Du travail non commité n'est jamais recouvert.
        std::fs::write(slot.join("travail"), "x").expect("travail");
        assert!(park(&repo, &slot, &a.branch, "a").is_err());
        assert!(take(&repo, &slot, "main", "B", |_| false).is_err());
        std::fs::remove_file(slot.join("travail")).expect("rm");

        // A laisse la place à B, puis revient. Les fichiers ignorés restent.
        let parked = park(&repo, &slot, &a.branch, "a").expect("mise de côté");
        assert!(is_parked(&parked) && !is_parked(&slot));
        let b = take(&repo, &slot, "main", "B", |_| false).expect("B");
        assert!(slot.join(".env").exists());
        remove(&repo, &slot, &a.branch).expect("autre branche : sans effet");
        assert_eq!(
            git(&slot, &["branch", "--show-current"]).expect("b"),
            b.branch
        );
        remove(&repo, &slot, &b.branch).expect("B finie");
        unpark(&repo, &parked, &slot, &a.branch).expect("retour");
        assert_eq!(
            git(&slot, &["branch", "--show-current"]).expect("a"),
            a.branch
        );
        assert!(!parked.exists());
        discard(&repo, &a).expect("abandon");
        assert!(slot.exists());

        // Mise de côté depuis un atelier nommé, elle sait où revenir.
        assert_eq!((parked_from(&parked), parked_from(&slot)), (Some(""), None));
        let ios = fixed_path(&repo, "atelier-ios").expect("chemin");
        let i = take(&repo, &ios, "main", "I", |_| false).expect("I");
        let parked = park(&repo, &ios, &i.branch, "i").expect("mise de côté");
        assert_eq!(parked_from(&parked), Some("ios"));

        // Un dossier qui n'est pas à ce dépôt n'est pas pris.
        let other = fixed_path(&repo, "bureau").expect("chemin");
        std::fs::create_dir_all(&other).expect("dossier");
        assert!(take(&repo, &other, "main", "C", |_| false).is_err());
        let _ = std::fs::remove_dir_all(repo.parent().expect("parent"));
    }
}
