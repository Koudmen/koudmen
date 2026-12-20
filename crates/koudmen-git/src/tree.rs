//! Lecture de fichiers à une révision, sans worktree : les fiches du mode projet sont lues dans
//! la branche de base, quel que soit l'état du dossier principal.

use std::io::{self, BufRead, BufReader, Read, Write};
use std::path::Path;
use std::process::{Command, Stdio};

use crate::git;

/// Taille au-delà de laquelle un fichier est ignoré.
pub const MAX_FILE: u64 = 512 * 1024;

/// Référence à lire pour la branche `base` : `origin/<base>` s'il existe (ce qui est mergé sur
/// GitHub), sinon la branche locale.
pub fn base_ref(repo: &Path, base: &str) -> String {
    let remote = format!("refs/remotes/origin/{base}");
    if git(repo, &["rev-parse", "--verify", "--quiet", &remote]).is_ok() {
        format!("origin/{base}")
    } else {
        base.to_owned()
    }
}

/// Rapatrie `base` depuis `origin` (sans toucher au dossier de travail). Erreur s'il n'y a pas
/// de remote ou s'il ne répond pas.
pub fn fetch(repo: &Path, base: &str) -> io::Result<()> {
    git(repo, &["fetch", "--quiet", "origin", base]).map(drop)
}

/// Fichiers de `dir` (récursivement) à la révision `rev` dont le nom finit par `suffix`, avec
/// leur texte. Les fichiers de plus de [`MAX_FILE`] octets sont ignorés.
pub fn read_files(
    repo: &Path,
    rev: &str,
    dir: &str,
    suffix: &str,
) -> io::Result<Vec<(String, String)>> {
    let dir = dir.trim_matches('/');
    let listing = git(repo, &["ls-tree", "-r", "-z", "--long", rev, "--", dir])?;
    // `<mode> blob <objet> <taille>\t<chemin>`
    let mut wanted: Vec<(String, String)> = Vec::new();
    for entry in listing.split('\0').filter(|e| !e.is_empty()) {
        let Some((meta, path)) = entry.split_once('\t') else {
            continue;
        };
        let mut parts = meta.split_whitespace();
        let (_, kind, object, size) = (parts.next(), parts.next(), parts.next(), parts.next());
        let size: u64 = size.and_then(|s| s.parse().ok()).unwrap_or(u64::MAX);
        if kind == Some("blob")
            && path.ends_with(suffix)
            && size <= MAX_FILE
            && let Some(object) = object
        {
            wanted.push((path.to_owned(), object.to_owned()));
        }
    }
    if wanted.is_empty() {
        return Ok(Vec::new());
    }
    let mut child = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(["cat-file", "--batch"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let mut stdin = child
        .stdin
        .take()
        .ok_or_else(|| io::Error::other("stdin"))?;
    let objects: String = wanted.iter().map(|(_, o)| format!("{o}\n")).collect();
    // Écriture dans un fil à part : git répond pendant qu'on lui écrit.
    let writer = std::thread::spawn(move || stdin.write_all(objects.as_bytes()));
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| io::Error::other("stdout"))?;
    let mut out = BufReader::new(stdout);
    let mut files = Vec::with_capacity(wanted.len());
    for (path, _) in &wanted {
        let mut header = String::new();
        out.read_line(&mut header)?;
        // `<objet> blob <taille>`
        let size: usize = header
            .split_whitespace()
            .nth(2)
            .and_then(|s| s.parse().ok())
            .ok_or_else(|| io::Error::other(format!("git cat-file : {}", header.trim())))?;
        let mut body = vec![0; size + 1];
        out.read_exact(&mut body)?;
        body.truncate(size);
        files.push((path.clone(), String::from_utf8_lossy(&body).into_owned()));
    }
    writer
        .join()
        .map_err(|_| io::Error::other("git cat-file : écriture"))??;
    child.wait()?;
    Ok(files)
}

/// Texte d'un fichier à une révision.
pub fn read_file(repo: &Path, rev: &str, path: &str) -> io::Result<String> {
    git(repo, &["show", &format!("{rev}:{path}")])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::worktree::temp_repo;

    #[test]
    fn reads_markdown_files_at_a_revision() {
        let repo = temp_repo("tree");
        let dir = repo.join("docs/taches/LOT0");
        std::fs::create_dir_all(&dir).expect("mkdir");
        std::fs::write(dir.join("01-a.md"), "---\nid: A\n---\n").expect("a");
        std::fs::write(repo.join("docs/taches/notes.txt"), "x").expect("txt");
        let c = |args: &[&str]| {
            let mut all = vec!["-c", "user.name=t", "-c", "user.email=t@t"];
            all.extend_from_slice(args);
            git(&repo, &all).expect("git")
        };
        c(&["add", "."]);
        c(&["commit", "-q", "-m", "fiches"]);
        // Modification non commitée : ignorée, on lit la révision.
        std::fs::write(dir.join("01-a.md"), "modifié").expect("modif");
        std::fs::write(dir.join("02-b.md"), "nouveau").expect("b");
        let rev = base_ref(&repo, "main");
        assert_eq!(rev, "main", "pas de remote");
        let files = read_files(&repo, &rev, "docs/taches/", ".md").expect("lecture");
        assert_eq!(
            files,
            [(
                "docs/taches/LOT0/01-a.md".to_owned(),
                "---\nid: A\n---\n".to_owned()
            )]
        );
        assert_eq!(
            read_file(&repo, "main", "docs/taches/notes.txt").expect("show"),
            "x"
        );
        assert!(
            read_files(&repo, "main", "absent", ".md")
                .expect("vide")
                .is_empty()
        );
        assert!(read_files(&repo, "nope", "docs", ".md").is_err());
        assert!(fetch(&repo, "main").is_err(), "pas de remote");
    }
}
