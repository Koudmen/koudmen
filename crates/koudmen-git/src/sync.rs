//! Branche d'une session et sa copie sur `origin` : c'est Koudmen qui pousse, jamais l'agent.

use std::io;
use std::path::Path;

use crate::git;

pub fn head(dir: &Path) -> io::Result<String> {
    git(dir, &["rev-parse", "HEAD"])
}

fn count(dir: &Path, range: &str) -> io::Result<u32> {
    git(dir, &["rev-list", "--count", range])?
        .parse()
        .map_err(io::Error::other)
}

/// Réunit la branche locale et `origin/<branch>` : récupère les commits distants (mise à jour de
/// la branche par GitHub, correction faite ailleurs), puis pousse les commits locaux, sans jamais
/// forcer. `true` si des commits ont été poussés.
pub fn sync(dir: &Path, branch: &str) -> io::Result<bool> {
    let tracking = format!("refs/remotes/origin/{branch}");
    let refspec = format!("+refs/heads/{branch}:{tracking}");
    git(dir, &["fetch", "--quiet", "origin", &refspec])?;
    if count(dir, &format!("HEAD..{tracking}"))? > 0 {
        // Fusion, jamais de rebase. Un conflit est annulé : l'agent retrouve son dossier intact.
        if let Err(e) = git(dir, &["merge", "--quiet", "--no-edit", &tracking]) {
            let _ = git(dir, &["merge", "--abort"]);
            return Err(io::Error::other(format!(
                "la branche distante a divergé, fusion impossible : {e}"
            )));
        }
    }
    if count(dir, &format!("{tracking}..HEAD"))? == 0 {
        return Ok(false);
    }
    git(
        dir,
        &[
            "push",
            "--quiet",
            "origin",
            &format!("HEAD:refs/heads/{branch}"),
        ],
    )?;
    Ok(true)
}

/// Fichiers changés par la branche depuis sa base.
pub fn changed_files(dir: &Path, base_ref: &str) -> io::Result<Vec<String>> {
    let out = git(
        dir,
        &["diff", "--name-only", "-z", &format!("{base_ref}...HEAD")],
    )?;
    Ok(out
        .split('\0')
        .filter(|p| !p.is_empty())
        .map(str::to_owned)
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::worktree::temp_repo;

    fn commit(dir: &Path, file: &str) {
        std::fs::write(dir.join(file), file).expect("écriture");
        git(dir, &["add", "."]).expect("add");
        git(
            dir,
            &[
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@t",
                "commit",
                "-qm",
                file,
            ],
        )
        .expect("commit");
    }

    #[test]
    fn pushes_local_commits_and_takes_remote_ones() {
        let repo = temp_repo("sync");
        let root = repo.parent().expect("parent").to_path_buf();
        let origin = root.join("origin.git");
        let url = origin.to_string_lossy().into_owned();
        git(&root, &["init", "-q", "--bare", "origin.git"]).expect("origin");
        git(&repo, &["remote", "add", "origin", &url]).expect("remote");
        git(&repo, &["push", "-q", "origin", "main"]).expect("push");
        assert!(!sync(&repo, "main").expect("à jour"));

        commit(&repo, "a");
        assert!(sync(&repo, "main").expect("poussée"));
        assert_eq!(
            git(&origin, &["rev-parse", "main"]).expect("tête"),
            head(&repo).expect("tête")
        );
        assert_eq!(changed_files(&repo, "HEAD~1").expect("diff"), ["a"]);

        // Un commit fait ailleurs est repris, sans rien pousser.
        git(&root, &["clone", "-q", "-b", "main", &url, "autre"]).expect("clone");
        let other = root.join("autre");
        commit(&other, "b");
        git(&other, &["push", "-q", "origin", "HEAD:main"]).expect("push");
        assert!(!sync(&repo, "main").expect("reprise"));
        assert!(repo.join("b").exists());
        let _ = std::fs::remove_dir_all(root);
    }
}
