//! Diff d'un worktree par rapport à sa branche de base, modifications non commitées et
//! fichiers non suivis compris.

use std::io;
use std::path::Path;

use koudmen_proto::{DiffFile, DiffLine, Hunk, LineKind};

use crate::git;

/// Au-delà, un fichier non suivi est montré sans son contenu.
const UNTRACKED_MAX_LINES: usize = 400;

/// Lit les numéros de départ d'un en-tête `@@ -a,b +c,d @@`.
fn hunk_starts(header: &str) -> Option<(u32, u32)> {
    let mut parts = header.split_whitespace().skip(1);
    let old = parts.next()?.strip_prefix('-')?;
    let new = parts.next()?.strip_prefix('+')?;
    let start = |r: &str| r.split(',').next()?.parse().ok();
    Some((start(old)?, start(new)?))
}

/// Analyse la sortie de `git diff` (format unifié).
pub fn parse(text: &str) -> Vec<DiffFile> {
    let mut files: Vec<DiffFile> = Vec::new();
    let (mut old, mut new) = (0u32, 0u32);
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("diff --git ") {
            // `a/chemin b/chemin` : le chemin de droite est la nouvelle version.
            let path = rest.split_once(" b/").map_or(rest, |(_, b)| b).to_owned();
            files.push(DiffFile {
                path,
                added: 0,
                removed: 0,
                binary: false,
                hunks: Vec::new(),
            });
            continue;
        }
        let Some(file) = files.last_mut() else {
            continue;
        };
        if line.starts_with("Binary files ") {
            file.binary = true;
        } else if let Some(path) = line.strip_prefix("+++ b/") {
            file.path = path.to_owned();
        } else if line.starts_with("@@") {
            if let Some((o, n)) = hunk_starts(line) {
                (old, new) = (o, n);
            }
            file.hunks.push(Hunk {
                header: line.to_owned(),
                lines: Vec::new(),
            });
        } else if let Some(hunk) = file.hunks.last_mut() {
            let (kind, text) = match line.chars().next() {
                Some('+') => (LineKind::Added, &line[1..]),
                Some('-') => (LineKind::Removed, &line[1..]),
                Some(' ') => (LineKind::Context, &line[1..]),
                // « \ No newline at end of file » et lignes inattendues : ignorées.
                _ => continue,
            };
            let (o, n) = match kind {
                LineKind::Added => {
                    file.added += 1;
                    new += 1;
                    (None, Some(new - 1))
                }
                LineKind::Removed => {
                    file.removed += 1;
                    old += 1;
                    (Some(old - 1), None)
                }
                LineKind::Context => {
                    old += 1;
                    new += 1;
                    (Some(old - 1), Some(new - 1))
                }
            };
            hunk.lines.push(DiffLine {
                kind,
                old: o,
                new: n,
                text: text.to_owned(),
            });
        }
    }
    files
}

/// Un fichier non suivi, montré comme entièrement ajouté.
fn untracked(worktree: &Path, path: &str) -> DiffFile {
    let content = std::fs::read(worktree.join(path)).unwrap_or_default();
    let text = std::str::from_utf8(&content).ok();
    let mut file = DiffFile {
        path: path.to_owned(),
        added: 0,
        removed: 0,
        binary: text.is_none(),
        hunks: Vec::new(),
    };
    if let Some(text) = text {
        let lines: Vec<_> = text.lines().collect();
        file.added = lines.len() as u32;
        if lines.len() <= UNTRACKED_MAX_LINES {
            file.hunks.push(Hunk {
                header: format!("@@ -0,0 +1,{} @@ (nouveau fichier)", lines.len()),
                lines: lines
                    .iter()
                    .enumerate()
                    .map(|(i, l)| DiffLine {
                        kind: LineKind::Added,
                        old: None,
                        new: Some(i as u32 + 1),
                        text: (*l).to_owned(),
                    })
                    .collect(),
            });
        }
    }
    file
}

/// Tout ce que la session a changé depuis `base` : commits, modifications en cours, nouveaux
/// fichiers.
pub fn worktree_diff(worktree: &Path, base: &str) -> io::Result<Vec<DiffFile>> {
    // La base distante quand elle existe : la branche locale peut être en retard (travail mergé
    // depuis sur GitHub), et le diff montrerait alors des changements qui ne sont pas les siens.
    let remote = format!("origin/{base}");
    let base = if git(worktree, &["rev-parse", "--verify", "--quiet", &remote]).is_ok() {
        remote.as_str()
    } else {
        base
    };
    let fork = git(worktree, &["merge-base", base, "HEAD"])?;
    let text = git(
        worktree,
        &["diff", "--no-color", "--no-ext-diff", "--no-renames", &fork],
    )?;
    let mut files = parse(&text);
    let others = git(
        worktree,
        &["ls-files", "--others", "--exclude-standard", "-z"],
    )?;
    files.extend(
        others
            .split('\0')
            .filter(|p| !p.is_empty())
            .map(|p| untracked(worktree, p)),
    );
    files.sort_by(|a, b| a.path.cmp(&b.path));
    Ok(files)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::worktree;

    const SAMPLE: &str = "\
diff --git a/src/a.rs b/src/a.rs
index 1..2 100644
--- a/src/a.rs
+++ b/src/a.rs
@@ -1,3 +1,4 @@ fn main
 un
-deux
+DEUX
+trois
 quatre
\\ No newline at end of file
diff --git a/img.png b/img.png
Binary files a/img.png and b/img.png differ
";

    #[test]
    fn parses_unified_diff() {
        let files = parse(SAMPLE);
        assert_eq!(files.len(), 2);
        let a = &files[0];
        assert_eq!((a.path.as_str(), a.added, a.removed), ("src/a.rs", 2, 1));
        let lines = &a.hunks[0].lines;
        assert_eq!(lines.len(), 5);
        assert_eq!((lines[0].old, lines[0].new), (Some(1), Some(1)));
        assert_eq!(
            (lines[1].kind, lines[1].old, lines[1].new),
            (LineKind::Removed, Some(2), None)
        );
        assert_eq!((lines[2].kind, lines[2].new), (LineKind::Added, Some(2)));
        assert_eq!((lines[3].text.as_str(), lines[3].new), ("trois", Some(3)));
        assert_eq!((lines[4].old, lines[4].new), (Some(3), Some(4)));
        assert!(files[1].binary);
    }

    #[test]
    fn worktree_changes_are_all_shown() {
        let repo = worktree::temp_repo("diff");
        std::fs::write(repo.join("suivi.txt"), "a\nb\n").expect("écriture");
        git(&repo, &["add", "."]).expect("add");
        git(
            &repo,
            &[
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@t",
                "commit",
                "-qm",
                "base",
            ],
        )
        .expect("commit");
        let wt = worktree::create(&repo, "main", "Diff", |_| false).expect("worktree");
        // Un commit dans la session, une modification en cours, un nouveau fichier.
        std::fs::write(wt.path.join("suivi.txt"), "a\nB\n").expect("écriture");
        git(
            &wt.path,
            &[
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@t",
                "commit",
                "-qam",
                "session",
            ],
        )
        .expect("commit");
        std::fs::write(wt.path.join("suivi.txt"), "a\nB\nc\n").expect("écriture");
        std::fs::write(wt.path.join("nouveau.rs"), "fn x() {}\n").expect("écriture");

        let files = worktree_diff(&wt.path, "main").expect("diff");
        let paths: Vec<_> = files.iter().map(|f| f.path.as_str()).collect();
        assert_eq!(paths, ["nouveau.rs", "suivi.txt"]);
        assert_eq!(
            (files[0].added, files[0].hunks[0].lines[0].text.as_str()),
            (1, "fn x() {}")
        );
        assert_eq!((files[1].added, files[1].removed), (2, 1));
    }
}
