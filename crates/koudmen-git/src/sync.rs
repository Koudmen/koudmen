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
    // Un worktree fixe a pu passer à une autre session : sa branche n'est pas celle-ci.
    if git(dir, &["branch", "--show-current"])? != branch {
        return Err(io::Error::other(format!(
            "{branch} n'est plus dans ce worktree"
        )));
    }
    let local = format!("refs/heads/{branch}");
    let tracking = format!("refs/remotes/origin/{branch}");
    let refspec = format!("+refs/heads/{branch}:{tracking}");
    git(dir, &["fetch", "--quiet", "origin", &refspec])?;
    if count(dir, &format!("{local}..{tracking}"))? > 0 {
        // Fusion, jamais de rebase. Un conflit est annulé : l'agent retrouve son dossier intact.
        if let Err(e) = git(dir, &["merge", "--quiet", "--no-edit", &tracking]) {
            let _ = git(dir, &["merge", "--abort"]);
            return Err(io::Error::other(format!(
                "la branche distante a divergé, fusion impossible : {e}"
            )));
        }
    }
    if count(dir, &format!("{tracking}..{local}"))? == 0 {
        return Ok(false);
    }
    git(
        dir,
        &["push", "--quiet", "origin", &format!("{local}:{local}")],
    )?;
    Ok(true)
}

/// Fichiers changés par la branche depuis sa base. Un renommage compte pour deux fichiers :
/// l'ancien chemin a bien disparu.
pub fn changed_files(dir: &Path, base_ref: &str) -> io::Result<Vec<String>> {
    let out = git(
        dir,
        &[
            "diff",
            "--name-only",
            "--no-renames",
            "-z",
            &format!("{base_ref}...HEAD"),
        ],
    )?;
    Ok(out
        .split('\0')
        .filter(|p| !p.is_empty())
        .map(str::to_owned)
        .collect())
}

/// Les mêmes changements, un par ligne, avec leur nature (`A`, `M`, `D`…), pour être lus. Ce que la
/// base a reçu depuis le départ de la branche n'y est pas.
pub fn changes(dir: &Path, base_ref: &str) -> io::Result<String> {
    git(
        dir,
        &["diff", "--name-status", &format!("{base_ref}...HEAD")],
    )
}

/// Point de départ commun de la branche et de sa base.
pub fn merge_base(dir: &Path, base_ref: &str) -> io::Result<String> {
    git(dir, &["merge-base", base_ref, "HEAD"])
}

/// `path` a changé dans la base depuis que la branche en est partie.
pub fn changed_in_base(dir: &Path, base_ref: &str, path: &str) -> io::Result<bool> {
    let range = format!("HEAD...{base_ref}");
    Ok(!git(dir, &["diff", "--name-only", &range, "--", path])?.is_empty())
}

/// Fusionne la base dans la branche en prenant sa version de `path`. Le travail pas encore
/// commité reste en place ; en cas de conflit ailleurs, tout est annulé.
pub fn merge_base_into(dir: &Path, base_ref: &str, path: &str) -> io::Result<()> {
    let merged = git(dir, &["merge", "--no-ff", "--no-commit", base_ref]);
    // Sans fusion commencée, git a refusé d'emblée : le dossier est intact.
    git(dir, &["rev-parse", "--verify", "--quiet", "MERGE_HEAD"]).map_err(|_| {
        merged
            .err()
            .unwrap_or_else(|| io::Error::other("rien à fusionner"))
    })?;
    let finish = || {
        git(dir, &["checkout", base_ref, "--", path])?;
        let left = git(dir, &["diff", "--name-only", "--diff-filter=U"])?;
        if !left.is_empty() {
            return Err(io::Error::other(format!(
                "conflit dans {}",
                left.replace('\n', ", ")
            )));
        }
        git(dir, &["commit", "--quiet", "--no-edit"]).map(drop)
    };
    finish().inspect_err(|_| {
        let _ = git(dir, &["merge", "--abort"]);
    })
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
    fn base_answers_reach_the_branch() {
        let repo = temp_repo("reponse");
        git(&repo, &["config", "user.name", "t"]).expect("nom");
        git(&repo, &["config", "user.email", "t@t"]).expect("email");
        git(&repo, &["config", "core.autocrlf", "false"]).expect("fins de ligne");
        let write = |f: &str, t: &str| std::fs::write(repo.join(f), t).expect("écriture");
        let read = |f: &str| std::fs::read_to_string(repo.join(f)).expect("lecture");
        let save = |m: &str| {
            git(&repo, &["add", "fiche", "code"]).expect("add");
            git(&repo, &["commit", "-qm", m]).expect("commit");
        };
        write("fiche", "a_faire\n");
        write("code", "1\n");
        save("départ");
        git(&repo, &["checkout", "-qb", "agent"]).expect("branche");
        write("fiche", "bloquee\nquestion\n");
        save("question");
        assert!(!changed_in_base(&repo, "main", "fiche").expect("rien de neuf"));
        git(&repo, &["checkout", "-q", "main"]).expect("main");
        write("fiche", "a_faire\nréponse\n");
        save("réponse");
        git(&repo, &["checkout", "-q", "agent"]).expect("agent");
        assert!(changed_in_base(&repo, "main", "fiche").expect("réponse"));

        // Le code commencé, pas commité, reste là.
        write("brouillon", "en cours");
        write("code", "2\n");
        merge_base_into(&repo, "main", "fiche").expect("fusion");
        assert_eq!(read("fiche"), "a_faire\nréponse\n");
        assert_eq!(
            (read("brouillon"), read("code")),
            ("en cours".into(), "2\n".into())
        );
        assert!(!changed_in_base(&repo, "main", "fiche").expect("à jour"));

        // Conflit ailleurs : rien ne change.
        save("code de l'agent");
        git(&repo, &["checkout", "-q", "main"]).expect("main");
        write("code", "3\n");
        write("fiche", "plus tard\n");
        save("autre code");
        git(&repo, &["checkout", "-q", "agent"]).expect("agent");
        let seen = changes(&repo, "main").expect("changements");
        assert!(
            seen.contains("M\tcode") && !seen.contains("fiche"),
            "{seen}"
        );
        let before = head(&repo).expect("tête");
        let e = merge_base_into(&repo, "main", "fiche").expect_err("conflit");
        assert!(e.to_string().contains("code"), "{e}");
        assert_eq!(
            (head(&repo).expect("tête"), read("code")),
            (before, "2\n".into())
        );

        // Un renommage montre aussi l'ancien chemin.
        git(&repo, &["mv", "code", "ailleurs"]).expect("mv");
        git(&repo, &["commit", "-qm", "renomme"]).expect("commit");
        assert_eq!(
            changed_files(&repo, "HEAD~1").expect("diff"),
            ["ailleurs", "code"]
        );
        let _ = std::fs::remove_dir_all(repo.parent().expect("parent"));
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
